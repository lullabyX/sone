use serde::Deserialize;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;
use tauri::State;

use crate::tidal_api::{StreamInfo, TidalVideo, VideoStreamInfo};
use crate::tidal_connect::manifest_server::QueueEntry;
use crate::tidal_connect::{encode_display_name, PrefetchedStream, SETTLE_BEFORE_PUSH_S};
use crate::AppState;
use crate::SoneError;

/// How many upcoming queue tracks ride along in one native playlist push.
///
/// The receiver reads the `.m3u8` once and preloads each entry ~90 s before
/// the boundary, so every entry has to be resolved and served before the push;
/// that resolution is a TIDAL round-trip per track and lands in the FIRST
/// track's start latency. Twelve covers an album side and costs ~1-2 s once,
/// instead of a ~10 s gap at every track boundary. Tracks past the cap fall
/// back to the classic push-advance.
const CAST_QUEUE_LOOKAHEAD: usize = 12;

/// Stream metadata for UI republishing: the manifest XML has already been
/// served to the receiver and would bloat every event payload.
fn strip_stream_manifests(mut info: StreamInfo) -> StreamInfo {
    info.manifest = None;
    info.manifest_b64 = None;
    info
}

/// Resolve the upcoming queue tracks into playlist entries, in play order.
///
/// A track that fails to resolve is dropped from the playlist (the rest keeps
/// playing); the head track is never duplicated. Resolution is sequential on
/// purpose: `resolve_play_uri` holds the shared TIDAL client lock across its
/// quality cascade, so parallel calls would only queue on that mutex.
async fn resolve_queue_entries(
    state: &AppState,
    track_id: u64,
    ids: &[u64],
    titles: Option<&[String]>,
    use_track_gain: bool,
) -> (Vec<QueueEntry>, Vec<u64>, Vec<StreamInfo>, Vec<String>) {
    let started = std::time::Instant::now();
    let mut entries = Vec::new();
    let mut kept_ids = Vec::new();
    let mut streams = Vec::new();
    let mut kept_titles = Vec::new();
    for (idx, &id) in ids.iter().enumerate().take(CAST_QUEUE_LOOKAHEAD) {
        if id == track_id || kept_ids.contains(&id) {
            continue;
        }
        match resolve_play_uri(state, id, use_track_gain).await {
            Ok((info, _uri, _gain, _rg, _peak, dash)) => {
                let entry = if dash {
                    match info.manifest.clone() {
                        Some(xml) => QueueEntry::Manifest(xml),
                        None => continue,
                    }
                } else if info.url.is_empty() {
                    continue;
                } else {
                    QueueEntry::Direct(info.url.clone())
                };
                let title = titles
                    .and_then(|t| t.get(idx))
                    .cloned()
                    .unwrap_or_else(|| format!("track-{}", id));
                entries.push(entry);
                kept_ids.push(id);
                streams.push(strip_stream_manifests(info));
                kept_titles.push(title);
            }
            Err(e) => log::warn!(
                "[play_tidal_track] playlist entry {} unresolved, dropped: {}",
                id,
                e
            ),
        }
    }
    log::info!(
        "[latency] play_tidal_track {}: playlist resolved {}/{} entries in {} ms",
        track_id,
        entries.len(),
        ids.len().min(CAST_QUEUE_LOOKAHEAD),
        started.elapsed().as_millis()
    );
    (entries, kept_ids, streams, kept_titles)
}

/// Tidal-correct normalization: 0.8 * min(10^((rg + 4) / 20), 1 / peak)
pub fn compute_norm_gain(replay_gain: Option<f64>, peak_amplitude: Option<f64>) -> f64 {
    match replay_gain {
        Some(rg) => {
            let pre_amp = 4.0;
            let linear = 10.0_f64.powf((rg + pre_amp) / 20.0);
            let peak = peak_amplitude.filter(|&p| p > 0.0).unwrap_or(1.0);
            let sf = linear.min(1.0 / peak);
            0.8 * sf
        }
        None => 1.0,
    }
}

/// Resolved stream slot: everything a caller needs to arm/play a track.
/// `replay_gain`/`peak_amplitude` are `f64::NAN` when absent.
pub type ResolvedStream = (StreamInfo, String, f64, f64, f64, bool);

/// Tidal quality tiers to attempt, highest→lowest, given the user's quality
/// `ceiling` and whether confidential credentials (`client_secret`) are present.
/// Tiers above the ceiling are dropped; the two Hi-Res tiers require a secret
/// and are dropped without one. An unknown ceiling is treated as "max". The
/// result always includes "HIGH", so it is never empty.
fn quality_tiers(ceiling: &str, has_secret: bool) -> Vec<&'static str> {
    const ORDER: [&str; 4] = ["HI_RES_LOSSLESS", "HI_RES", "LOSSLESS", "HIGH"];
    let ceiling_idx = ORDER.iter().position(|&t| t == ceiling).unwrap_or(0);
    ORDER
        .iter()
        .enumerate()
        .filter(|(i, _)| *i >= ceiling_idx)
        .filter(|(_, &t)| has_secret || (t != "HI_RES_LOSSLESS" && t != "HI_RES"))
        .map(|(_, &t)| t)
        .collect()
}

/// Shared resolver: runs the quality cascade, builds the DASH/BTS URI, selects
/// replay-gain/peak per playback context, and computes the normalization gain.
/// Returns `(stream_info, uri, norm_gain, replay_gain, peak_amplitude, is_dash)`.
/// Does NOT touch `last_replay_gain`/`last_track_id` or start playback.
pub async fn resolve_play_uri(
    state: &AppState,
    track_id: u64,
    use_track_gain: bool,
) -> Result<ResolvedStream, SoneError> {
    // Try quality tiers from highest to lowest.
    // Without client_secret, skip Hi-Res (those credentials typically return
    // encrypted DASH streams that require Widevine). With a secret, the
    // confidential PKCE credentials may return unencrypted Hi-Res BTS streams.
    let stream_info = {
        let mut client = state.tidal_client.lock().await;
        let has_secret = !client.client_secret.is_empty();
        // SONE_QUALITY_CEILING: test override for the quality ceiling
        // (mirrors SONE_MAX_VOLUME). Brings a whole app run down one tier so
        // cast cold-start latency can be A/B'd without touching saved
        // settings. Unknown values fall through to the saved ceiling.
        let ceiling = match std::env::var("SONE_QUALITY_CEILING") {
            Ok(v) if ["HI_RES_LOSSLESS", "HI_RES", "LOSSLESS", "HIGH"].contains(&v.trim()) => {
                v.trim().to_string()
            }
            _ => state.max_quality.lock().unwrap().clone(),
        };
        let tiers = quality_tiers(&ceiling, has_secret);

        let mut result: Option<StreamInfo> = None;
        let mut last_err: Option<SoneError> = None;
        for &tier in &tiers {
            match client.get_stream_url(track_id, tier).await {
                Ok(info) => {
                    result = Some(info);
                    break;
                }
                Err(e) if e.is_network() => return Err(e),
                // A rate-limit or a terminal-unplayable answer will not change
                // at a lower tier — over-requesting quality returns 200 with a
                // downgraded audioQuality, never an error. Walking the rest of
                // the cascade only multiplies the request count by 4.
                Err(e) if e.is_rate_limited() || e.is_terminal_unplayable() => return Err(e),
                Err(e) => last_err = Some(e),
            }
        }
        match result {
            Some(info) => info,
            // `quality_tiers` always yields at least "HIGH", so the loop runs
            // at least once and `last_err` is set on total failure.
            None => return Err(last_err.expect("quality_tiers always yields HIGH")),
        }
    };

    log::debug!(
        "[resolve_play_uri]: track_id={} — quality={:?}, bitDepth={:?}, sampleRate={:?}, codec={:?}, dash={}, presentation={:?}, previewReason={:?}",
        track_id, stream_info.audio_quality, stream_info.bit_depth, stream_info.sample_rate,
        stream_info.codec, stream_info.manifest.is_some(), stream_info.asset_presentation,
        stream_info.preview_reason
    );

    Ok(finish_resolved(state, track_id, stream_info, use_track_gain).await)
}

/// Single-use take of the prefetch stream slot: exact (track_id,
/// use_track_gain) match and a 10-minute expiry (TIDAL signed stream URLs and
/// manifests live far longer, but the exact TTL is undocumented, so stay well
/// inside it). The whole read-decide-clear runs under one write guard with no
/// awaits inside, so the take is atomic against a racing prefetch write and
/// introduces no starvation window.
async fn take_prefetched(
    state: &AppState,
    track_id: u64,
    use_track_gain: bool,
) -> Option<PrefetchedStream> {
    const MAX_AGE: Duration = Duration::from_secs(600);
    let mut guard = state.tidal_connect.prefetch_stream.write().await;
    let hit = guard
        .as_ref()
        .is_some_and(|p| {
            p.track_id == track_id
                && p.use_track_gain == use_track_gain
                && p.fetched_at.elapsed() <= MAX_AGE
        });
    if hit {
        guard.take()
    } else {
        None
    }
}

/// Shared tail of the resolver: notes the served attributes for TIDAL
/// play-reporting, builds the DASH/BTS URI and selects the replay gain.
/// Used by both the fetch path and the prefetch-hit path so the reporter
/// never loses the stream metadata, no matter where the resolution came from.
async fn finish_resolved(
    state: &AppState,
    track_id: u64,
    stream_info: StreamInfo,
    use_track_gain: bool,
) -> ResolvedStream {
    state
        .tidal_reporter
        .note_stream_resolved(
            track_id,
            crate::tidal_report::StreamMeta {
                actual_product_id: stream_info.track_id,
                quality: stream_info
                    .audio_quality
                    .clone()
                    .unwrap_or_else(|| "LOSSLESS".into()),
                audio_mode: stream_info
                    .audio_mode
                    .clone()
                    .unwrap_or_else(|| "STEREO".into()),
                presentation: stream_info
                    .asset_presentation
                    .clone()
                    .unwrap_or_else(|| "FULL".into()),
                at_ms: (crate::now_secs() as i64) * 1000,
            },
        )
        .await;

    let is_dash = stream_info.manifest.is_some();
    let uri = if let Some(ref mpd) = stream_info.manifest {
        // DASH: pass MPD manifest as a data URI for GStreamer's dashdemux.
        let b64 = if let Some(ref cached_b64) = stream_info.manifest_b64 {
            cached_b64.clone()
        } else {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD.encode(mpd.as_bytes())
        };
        format!("data:application/dash+xml;base64,{}", b64)
    } else {
        // BTS: direct URL.
        stream_info.url.clone()
    };

    if stream_info
        .asset_presentation
        .as_deref()
        .is_some_and(|p| p != "FULL")
    {
        crate::audio::note_partial_stream(&uri);
    }

    // Select replay gain + peak based on playback context (album vs mixed queue)
    let (selected_rg, selected_peak) = if use_track_gain {
        (
            stream_info
                .track_replay_gain
                .or(stream_info.album_replay_gain),
            stream_info
                .track_peak_amplitude
                .or(stream_info.album_peak_amplitude),
        )
    } else {
        (
            stream_info
                .album_replay_gain
                .or(stream_info.track_replay_gain),
            stream_info
                .album_peak_amplitude
                .or(stream_info.track_peak_amplitude),
        )
    };

    let norm_gain = if state.volume_normalization.load(Ordering::Relaxed) {
        compute_norm_gain(selected_rg, selected_peak)
    } else {
        1.0
    };
    log::debug!(
        "[resolve_play_uri]: normalization gain={:.3} (use_track_gain={}, rg={:?}, peak={:?})",
        norm_gain,
        use_track_gain,
        selected_rg,
        selected_peak
    );

    (
        stream_info,
        uri,
        norm_gain,
        selected_rg.unwrap_or(f64::NAN),
        selected_peak.unwrap_or(f64::NAN),
        is_dash,
    )
}

/// Report why a tier will be refused, so the user sees the proxy named rather
/// than a bare playback failure.
///
/// Advisory only. The audio thread refuses independently at every pipeline
/// build; this runs earlier purely so the message is a good one.
fn explain_block(
    settings: &crate::ProxySettings,
    caps: &crate::proxy::HostCaps,
    is_dash: bool,
) -> Result<(), SoneError> {
    let capability = if is_dash {
        crate::proxy::Capability::Dash
    } else {
        crate::proxy::Capability::Lossy
    };
    let plan = crate::proxy::plan(settings, caps).map_err(|e| SoneError::ProxyBlocked {
        reason: e.to_string(),
    })?;
    plan.route(capability, caps)
        .map_err(|e| SoneError::ProxyBlocked { reason: e.cause })?;
    Ok(())
}

/// The single entry point for starting, switching, or auto-advancing
/// playback of a TIDAL track. [Maintainer walkthrough]
///
/// Control flow, in the order everything depends on it:
///
/// 1. *Stream resolution* (`resolve_play_uri` quality cascade, or the
///    one-shot `set_next_track` prefetch slot when a native cast advance
///    already resolved the incoming track). The prefetch slot is cast-only
///    by design: the local gapless pipeline consumes the SAME slot via
///    audio worker bookkeeping, so taking it for local plays would double.
/// 2. *Route decision:* `active_device` set means a remote receiver is the
///    output, never a local decode; the WS session may not be alive (idle
///    closes are routine), so it is re-established on demand before the WS
///    handshake's optional richer events are re-armed. All transport
///    commands then go through `cast_host` httpapi, never the session.
/// 3. *Cast push:* with a non-empty `queue_track_ids` and a queue capable of
///    it, entries up to `CAST_QUEUE_LOOKAHEAD` are pre-resolved and pushed
///    as ONE native `.m3u8` playlist so the receiver preloads every entry
///    (that is the gap between tracks gone - the receiver preloads ~20-90 s
///    early and advances itself). Without a queue, or past the lookahead
///    cap, the classic single-URL push runs and `playNext`/the poller's
///    `tidal-connect:track-ended` event drives the next advance.
/// 4. *Local push:* otherwise the resolved stream goes to the audio worker
///    for a local pipeline (see `audio.rs`; cold-start buffering and
///    latency markers live there).
///
/// Timing invariants: a stop followed by a push must settle ~3 s (`A98`
/// wedges otherwise); pushes are bounded everywhere, transactional
/// `cast_status` writes are bounded everywhere (3 s), and every step in the
/// cast path logs `[latency]`/`[play_tidal_track]`/`[cast-poller]` markers to
/// `sone_r*.log` so a cast can be narrated after the fact. This function is
/// the ground truth for "what landed on the receiver" - the renderer may
/// desync, the receiver may lie, but the push markers here are what was
/// actually issued.
#[tauri::command(rename_all = "camelCase")]
pub async fn play_tidal_track(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    track_id: u64,
    use_track_gain: bool,
    start_secs: Option<f32>,
    queue_track_ids: Option<Vec<u64>>,
    queue_track_titles: Option<Vec<String>>,
    // camelCase: startPositionSecs. Mid-song handoff (selecting a TIDAL
    // Connect device partway through the playing track): native TIDAL
    // Connect transfers the playback position to the receiver
    // (loadLocalQueue "position", protocol spec 4.2); on the LinkPlay
    // push-URL path that maps to serving a manifest trimmed to the same
    // offset the cast seek uses. The local path feeds it to
    // `play_url(start_secs)` so a switch BACK from a cast also resumes at
    // the wall position instead of restarting.
    start_position_secs: Option<f64>,
    // camelCase: startPaused. Paused handoff (receiver only): the receiver
    // starts the push PLAYING and a pause sent during priming reads as a
    // jam to the watchdog, so the backend waits for the first confirmed
    // play and hands the pause to the renderer (see the waiter below).
    start_paused: Option<bool>,
    // camelCase: queueRepeat. Sone's repeat atom ("off"|"all"|"one"), applied
    // to the cloud queue at create time (mapped to OFF/ALL/ONE; WiiM silently
    // ignores "SINGLE", so ONE is the wire value). Local playback handles
    // repeat itself; only the cast consumes this.
    queue_repeat: Option<String>,
    // camelCase: queueShuffled. Applied via the receiver's setShuffle command
    // after the queue loads (queueInfo.shuffled stays false, matching the
    // desktop client). Local playback shuffles its own queue order.
    queue_shuffled: Option<bool>,
) -> Result<StreamInfo, SoneError> {
    let t0 = std::time::Instant::now();
    // Prefetch consumption (cast only): the gapless prefetch resolves the
    // predicted next track ahead of time (set_next_track), and a cast advance
    // re-resolving it at push time adds a full TIDAL API round-trip to the
    // dead air between album tracks. Read the device state into a `let`
    // first; an `if let` scrutinee clone would hold the guard across the
    // awaits below (standing rule, AGENTS 5.3).
    let device_early = state.tidal_connect.active_device.read().await.clone();
    if device_early.is_some() {
        // A play intent restarts the idle-release countdown.
        crate::tidal_connect::touch_cast_activity(&state.tidal_connect).await;
    }
    let prefetched = if device_early.is_some() {
        take_prefetched(state.inner(), track_id, use_track_gain).await
    } else {
        None
    };
    let prefetch_display_name = prefetched
        .as_ref()
        .and_then(|p| p.display_name.clone());
    let (stream_info, uri, norm_gain, rg, peak, is_dash) = match prefetched {
        Some(p) => {
            log::info!(
                "[latency] play_tidal_track {}: prefetch hit, {:.1} s old",
                track_id,
                p.fetched_at.elapsed().as_secs_f64()
            );
            // Same resolver tail as a fresh fetch: URI build, gain selection,
            // and the play-reporter note are all recreated from the stashed
            // StreamInfo, so a prefetch hit differs from a fresh fetch only
            // in the absence of network calls.
            finish_resolved(state.inner(), track_id, p.stream_info, use_track_gain).await
        }
        None => resolve_play_uri(state.inner(), track_id, use_track_gain).await?,
    };
    log::info!(
        "[latency] play_tidal_track {}: source resolved {} ms (dash={})",
        track_id,
        t0.elapsed().as_millis(),
        is_dash
    );

    // Advisory only, and deliberately fail-open: `load_settings()` returns
    // `None` on a read, decrypt, UTF-8 or JSON failure, and the default has
    // `enabled: false`, so a corrupt settings file passes this check silently.
    // That is fine ONLY because the containment boundary is elsewhere — the
    // audio thread reads the settings the worker actually holds and refuses at
    // every pipeline build regardless of what happens here. Never treat this
    // as authoritative, and never drop the audio thread's refusals because
    // this exists.
    let proxy_settings = state.load_settings().unwrap_or_default().proxy;
    explain_block(&proxy_settings, &state.host_caps(), is_dash)?;

    // Store selected values for live toggle
    state.last_replay_gain.store(rg.to_bits(), Ordering::Relaxed);
    state
        .last_peak_amplitude
        .store(peak.to_bits(), Ordering::Relaxed);

    // Check if remote TIDAL Connect speaker is active
    let active_device_opt = state.tidal_connect.active_device.read().await.clone();
    let is_remote = if let Some(ref dev) = active_device_opt {
        if !state.tidal_connect.client.is_connected().await {
            log::info!("[play_tidal_track] Reconnecting to TIDAL Connect device {} ({}:{})", dev.name, dev.host, dev.port);
            let target_host = dev
                .addresses
                .iter()
                .find(|a| !a.contains(':'))
                .unwrap_or(&dev.host);
            let session_credential = state
                .tidal_client
                .lock()
                .await
                .tokens
                .as_ref()
                .and_then(|t| t.user_id)
                .map(|id| id.to_string());
            state
                .tidal_connect
                .client
                .connect(&dev.id, target_host, dev.port, None, session_credential)
                .await
                .is_ok()
        } else {
            true
        }
    } else {
        false
    };
    if is_remote {
        let dev = active_device_opt
            .as_ref()
            .expect("is_remote implies active device");
        let target_host = dev
            .addresses
            .iter()
            .find(|a| !a.contains(':'))
            .unwrap_or(&dev.host)
            .clone();
        // The push-URL fallback exists only for receivers whose LinkPlay
        // httpapi answered the selection probe. Anything else (Samsung
        // HW-Q990H: no httpapi on 443, HexPandaa report) never gets an
        // httpapi attempt.
        let is_linkplay_capable = state
            .tidal_connect
            .linkplay_capable
            .read()
            .await
            .contains(&dev.id);

        // Stop local GStreamer audio so user's headphones don't play
        // simultaneously (needed for BOTH transports, before either starts).
        {
            let player = state.audio_player.clone();
            match tokio::time::timeout(
                std::time::Duration::from_secs(11),
                tokio::task::spawn_blocking(move || player.stop()),
            )
            .await
            {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => log::warn!("[play_tidal_track] local audio stop failed: {}", e),
                // stop() bounds itself at 10 s; 11 s here covers only its send
                // overhead and means the worker never scheduled the reply.
                Err(_) => log::error!(
                    "[play_tidal_track] local audio worker never answered stop within 11s (wedged worker)"
                ),
            }
        }

        // === Primary transport: standard TIDAL Connect cloud queue ===
        // (Tideway #443/#444 parity): create the queue on
        // connectqueue.tidal.com and hand it to the receiver with
        // loadCloudQueue. Works on ANY `_tidalconnect._tcp` receiver, resumes
        // at the wall position via the native ms `position`, and lets the
        // receiver advance its own queue gaplessly - no local manifest
        // server, no httpapi, no LinkPlay settle window.
        match load_cloud_cast(
            state.inner(),
            &app,
            track_id,
            queue_track_ids.as_ref(),
            queue_repeat.as_deref(),
            queue_shuffled.unwrap_or(false),
            start_position_secs,
        )
        .await
        {
            Ok(()) => {
                log::info!(
                    "[play_tidal_track] Cast track {} to {} via loadCloudQueue (receiver pulls from TIDAL CDN; no local manifest server)",
                    track_id,
                    target_host
                );
                // Paused handoff: same handshake semantics as the push path,
                // but confirmed from the receiver's WS player state instead of
                // the LinkPlay poller. The renderer pauses through its normal
                // path so reporters and MPRIS stay in sync.
                if start_paused.unwrap_or(false) {
                    let tc = state.tidal_connect.clone();
                    let app_for_pause = app.clone();
                    tauri::async_runtime::spawn(async move {
                        use tauri::Emitter;
                        for _ in 0..24 {
                            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                            let confirmed = tc
                                .client
                                .receiver_state()
                                .await
                                .map(|rs| rs.player_state == "PLAYING")
                                .unwrap_or(false);
                            if confirmed {
                                log::info!(
                                    "[play_tidal_track] paused handoff: receiver playing; handing pause to the renderer"
                                );
                                let _ = app_for_pause.emit("tidal-connect:cast-play-confirmed", true);
                                return;
                            }
                        }
                        log::warn!(
                            "[play_tidal_track] paused handoff: receiver never confirmed play within 6s; leaving it playing"
                        );
                        let _ = app_for_pause.emit("tidal-connect:cast-play-confirmed", false);
                    });
                }
                return Ok(stream_info);
            }
            Err(e) if !is_linkplay_capable => {
                return Err(SoneError::Audio(format!(
                    "TIDAL Connect cloud queue failed on {}: {}. This receiver did not answer the LinkPlay httpapi probe, so no push-URL fallback is available.",
                    target_host, e
                )));
            }
            Err(e) => {
                log::warn!(
                    "[play_tidal_track] cloud-queue cast failed ({}); falling back to the LinkPlay push-URL transport",
                    e
                );
            }
        }

        // === Fallback transport: LinkPlay push-URL ===
        // The receiver's loadLocalQueue route crashes its process on any
        // payload (findings/tidal_connect_protocol_spec.md section 6), so
        // never build that envelope again. Instead, resolve a concrete URL
        // and hand it to the receiver's LinkPlay player:
        // - DASH: the resolved manifest is XML with ABSOLUTE segment URLs on
        //   the TIDAL CDN; serve it locally so the receiver can fetch it.
        // - BTS: the resolved URL is a plain stream URL; push it directly.
        let mut cast_manifest: Option<String> = None;
        // Mid-song handoff state, committed into `CastStatus` after the push
        // (0.0 when the cast starts at the top, i.e. every normal play).
        let mut handoff_start_ms = 0.0;
        let mut handoff_orig_len_ms = 0.0;
        // Native playlist state, committed into `CastStatus` after the push:
        // entries (served bodies), parallel track ids, and per-entry stream
        // metadata for UI republishing on a native advance.
        let mut cast_queue: Option<(Vec<QueueEntry>, Vec<u64>, Vec<StreamInfo>, Vec<String>)> = None;
        let push_url = if is_dash {
            let mpd_xml = stream_info
                .manifest
                .clone()
                .ok_or_else(|| SoneError::Audio("TIDAL Connect DASH manifest missing".into()))?;
            cast_manifest = Some(mpd_xml.clone());
            let base = state
                .tidal_connect
                .manifest_server
                .ensure_started(&target_host)
                .await
                .map_err(SoneError::Audio)?;
            // The receiver names the push after the URL it was handed, so put
            // the track in the path: the WiiM Home app shows the decoded URL
            // as the now-playing title. This firmware ignores every metadata
            // write channel (setPlayerCmd:setMetaInfo?*, stream tags, ICY
            // headers - verified 2026-10-17), so the named path is the only
            // user-visible track identification for push-URL casts. The
            // prefetch path carries the name pre-resolved (see
            // set_next_track), so the advance push makes zero TIDAL calls.
            let display_name = if let Some(name) = prefetch_display_name {
                name
            } else {
                let mut client = state.tidal_client.lock().await;
                match client.get_track(track_id).await {
                    Ok(track_val) => push_display_name_from(&track_val),
                    Err(_) => format!("track-{}", track_id),
                }
            };
            // Mid-song handoff: serve the manifest trimmed to the transfer
            // position so the receiver starts where Sone was (native
            // TIDAL Connect parity; the receiver's quantized segment grid
            // rounds slightly earlier). Falls back to start-at-zero when
            // the shape does not trim or the offset is past the end -
            // the same fail-open the cast seek uses.
            let handoff_secs = start_position_secs.unwrap_or(0.0);
            let handoff = if handoff_secs > 0.5 {
                crate::tidal_connect::manifest_server::trim_mpd(&mpd_xml, handoff_secs)
            } else {
                None
            };
            let (served_xml, orig_len_ms) = match &handoff {
                Some((trimmed, remaining)) => {
                    (trimmed.clone(), (handoff_secs + remaining) * 1000.0)
                }
                None => (mpd_xml.clone(), 0.0),
            };
            if handoff.is_some() {
                handoff_start_ms = handoff_secs * 1000.0;
                handoff_orig_len_ms = orig_len_ms;
            }
            // -sN busts the receiver's by-URL manifest cache, the same
            // convention as a trimmed cast seek.
            let pushed_name = match &handoff {
                Some(_) => format!(
                    "{}-s{}",
                    encode_display_name(&display_name),
                    handoff_secs as u64
                ),
                None => encode_display_name(&display_name),
            };
            let upcoming = queue_track_ids.as_deref().unwrap_or(&[]);
            let upcoming_titles = queue_track_titles.as_deref();
            if upcoming.is_empty() {
                state
                    .tidal_connect
                    .manifest_server
                    .set(&served_xml)
                    .await
                    .map_err(SoneError::Audio)?;
                format!("{}/{}.mpd", base, pushed_name)
            } else {
                // Native queue: one `.m3u8` the receiver plays through on its
                // own, entry to entry, with no push and no audible gap
                // (verified 2026-11-01 on the A98). The head entry is the
                // track the user picked, so playback still starts where the
                // click landed.
                let (entries, mut ids, mut streams, mut kept_titles) =
                    resolve_queue_entries(state.inner(), track_id, upcoming, upcoming_titles, use_track_gain).await;
                if entries.is_empty() {
                    state
                        .tidal_connect
                        .manifest_server
                        .set(&served_xml)
                        .await
                        .map_err(SoneError::Audio)?;
                    format!("{}/{}.mpd", base, pushed_name)
                } else {
                    let mut all = Vec::with_capacity(entries.len() + 1);
                    all.push(QueueEntry::Manifest(served_xml.clone()));
                    all.extend(entries);
                    ids.insert(0, track_id);
                    streams.insert(0, strip_stream_manifests(stream_info.clone()));
                    let mut all_titles = Vec::with_capacity(kept_titles.len() + 1);
                    all_titles.push(display_name.clone());
                    all_titles.append(&mut kept_titles);
                    let url = state
                        .tidal_connect
                        .manifest_server
                        .set_queue(&pushed_name, all.clone())
                        .await
                        .map_err(SoneError::Audio)?;
                    log::info!(
                        "[play_tidal_track] native playlist push: {} entries (head {})",
                        all.len(),
                        track_id
                    );
                    cast_queue = Some((all, ids, streams, all_titles));
                    url
                }
            }
        } else {
            if stream_info.url.is_empty() {
                return Err(SoneError::Audio(
                    "TIDAL Connect: no stream URL for non-DASH track".into(),
                ));
            }
            stream_info.url.clone()
        };

        // A98 fresh-stop rule: a push into a PLAYING engine supersedes
        // cleanly, but a push into an engine that just left the play state
        // wedges in pause/load with no play at all (2026-10-24: 4/4
        // deterministic on natural album advances once the prefetch cut
        // removed the old resolve delay; pre-prefetch advances walked past
        // this window by a second or two of TIDAL API latency). The jam
        // watchdog's own recovery sequence - stop, settle, push - reaches
        // play in ~6 s, which is the proof the engine needs roughly this
        // settle after a stop. Settle here instead of paying the
        // detect-(12 s grace)-re-push-plus-(11 s) jam cycle, which costs
        // ~28 s of dead air on every album advance.
        //
        // Signal: the poller DROPS cast_status on the natural-end path, so
        // the "stop" status read below only wakes for commanded/operator
        // stops; the stamped `last_natural_end` covers the album-advance
        // case the dedup-free prefetch made common.
        let (last_engine_status, engine_stop_age) = {
            let guard = state.tidal_connect.cast_status.read().await;
            let s = guard.as_ref();
            (
                s.map(|s| s.status.clone()),
                s.filter(|s| s.status == "stop")
                    .map(|s| s.status_changed_at.elapsed().as_secs_f64()),
            )
        };
        let natural_end_age = {
            let guard = state.tidal_connect.last_natural_end.read().await;
            guard.map(|t| t.elapsed().as_secs_f64())
        };
        // COMMANDED stop stamp: stop_playback clears cast_status (the
        // position is meaningless after a stop), so the status read below
        // cannot see it. `last_cast_stop` is exactly the time the engine
        // left play, so settle only the REMAINDER of the 3 s window rather
        // than paying the full settle on top of work that already passed.
        let commanded_stop_age = {
            let guard = state.tidal_connect.last_cast_stop.read().await;
            guard.map(|t| t.elapsed().as_secs_f64())
        };
        const FRESH_STOP_WINDOW_S: f64 = 15.0;
        // One uniform settle. A 2026-11-08 attempt shaved this to 0.8 s for
        // every stop that Sone did not command itself, which also covered the
        // natural-end advance - the exact case the 3 s window was introduced
        // for (4/4 deterministic jams on album advances, 2026-10-24). The
        // native playlist already removed the per-boundary push, so there is
        // no dead air left to win here, and 2.2 s is not worth a 28 s jam
        // cycle on every lookahead boundary.
        let fresh_stop = commanded_stop_age
            .map(|age| age <= SETTLE_BEFORE_PUSH_S)
            .unwrap_or(false)
            // Bounded: an operator stop observed long ago does not wedge a
            // push, and paying the full settle for it taxed every cold cast
            // (nothing preloaded) that followed a stopped receiver.
            || engine_stop_age
                .map(|age| age <= FRESH_STOP_WINDOW_S)
                .unwrap_or(false)
            || natural_end_age
                .map(|age| age <= FRESH_STOP_WINDOW_S)
                .unwrap_or(false);
        if fresh_stop {
            // Settle only the REMAINDER of the window when a timestamp says
            // the engine already left play a while ago; a fresh signal (no age
            // information) pays the whole window.
            let remaining_s = commanded_stop_age
                .filter(|age| *age <= SETTLE_BEFORE_PUSH_S)
                .or_else(|| natural_end_age.filter(|age| *age <= SETTLE_BEFORE_PUSH_S))
                .map(|age| SETTLE_BEFORE_PUSH_S - age)
                .unwrap_or(SETTLE_BEFORE_PUSH_S);
            log::info!(
                "[play_tidal_track] engine freshly stopped ({}, last_cast_stop {:?}); settling {:.1}s before push (A98 fresh-stop jam rule)",
                natural_end_age
                    .map(|age| format!("natural end {:.1} s ago", age))
                    .unwrap_or_else(|| format!("status {:?}", last_engine_status.unwrap_or_default())),
                commanded_stop_age,
                remaining_s
            );
            tokio::time::sleep(std::time::Duration::from_secs_f64(remaining_s)).await;
        }

        // Outer bound beyond the per-request 4 s httpapi timeout: the wedges
        // pinned the command right around a confirmed push, so the play
        // command must fail loudly instead of lingering with no answer.
        let push_result = match tokio::time::timeout(
            std::time::Duration::from_secs(10),
            state
                .tidal_connect
                .linkplay
                .push_url(&target_host, &push_url, &state.tidal_connect.cast_status),
        )
        .await
        {
            Ok(r) => r,
            Err(_) => Err("LinkPlay push timed out after 10s (no completion from request)".to_string()),
        };
        push_result
            .map_err(|e| SoneError::Audio(format!("LinkPlay push-URL cast failed: {}", e)))?;

        // Stash the ORIGINAL (untrimmed) manifest and a zero start offset so
        // a later seek can trim this manifest instead of restarting the
        // track (A98 firmware cannot seek its own player). A playlist push
        // additionally records the entry list, so the poller can follow the
        // receiver across entries and a seek can rebuild the playlist.
        if cast_manifest.is_some() || cast_queue.is_some() {
            let mut slot = state.tidal_connect.cast_status.write().await;
            if let Some(cur) = slot.as_mut() {
                if let Some(ref xml) = cast_manifest {
                    cur.manifest_xml = Some(xml.clone());
                    // Wall position = start_offset + receiver clock; the
                    // stashed manifest stays the ORIGINAL untrimmed one so a
                    // later seek trims from the top of the track. The full
                    // length reference is captured here for a trimmed push
                    // (the device reports the remainder); a playlist cast
                    // keeps its per-entry reference instead.
                    cur.start_offset_ms = handoff_start_ms;
                    if handoff_orig_len_ms > 0.0 && cast_queue.is_none() {
                        cur.orig_totlen_ms = handoff_orig_len_ms as u64;
                    }
                }
                if let Some((entries, ids, streams, titles)) = cast_queue.take() {
                    cur.queue = ids;
                    cur.queue_entries = entries;
                    cur.queue_streams = streams;
                    cur.queue_titles = titles;
                    cur.queue_index = 0;
                    cur.queue_entry_anchor_ms = 0.0;
                    cur.queue_entry_anchor_at = None;
                    cur.queue_entry_totlen_ms = 0;
                }
            }
        }

        // Step markers: the 2026-10-22 wedges stalled the command after a
        // receiver-confirmed push and before this exact span logged anything,
        // and every marker below is deliberately cheap (no possible side
        // effect) so the stalled site shows up as the last printed one.
        log::debug!("[play_tidal_track] push accepted, committing cast state");
        // Bounded write: tokio RwLock is write-preferring, so a foreign
        // cast_host reader holding its guard across an await starves this
        // writer - the played push completed but the cast would stay
        // unmanaged (2026-10-24: resume replay stalled 25 s between this
        // line and the commit INFO with no writer in sight). Fail loudly
        // instead of leaving a pushed-but-unmanaged cast.
        match tokio::time::timeout(
            std::time::Duration::from_secs(3),
            state.tidal_connect.cast_host.write(),
        )
        .await
        {
            Ok(mut guard) => *guard = Some(target_host.clone()),
            Err(_) => {
                log::error!(
                    "[play_tidal_track] cast_host write lock not granted within 3s; failing cast"
                );
                return Err(SoneError::Audio(
                    "cast commit timed out acquiring cast_host".into(),
                ));
            }
        }
        state.tidal_connect.client.set_cast_active(true);
        crate::tidal_connect::ensure_cast_poller(app.clone(), &state.tidal_connect).await;
        log::debug!("[play_tidal_track] cast state committed for {}", target_host);
        log::info!(
            "[play_tidal_track] Cast track {} to {} via LinkPlay push-URL",
            track_id,
            target_host
        );
        // Paused handoff: wait for the receiver's first confirmed play, then
        // tell the renderer to pause through its normal path (the command
        // itself stays in `pause_track` so reporters and MPRIS stay in sync).
        // Pausing during priming instead would leave status pause + totlen 0,
        // which the jam watchdog re-pushes after 12 s. Timeout fails open to
        // playing - the end state the user can flip with one tap.
        if start_paused.unwrap_or(false) {
            let tc = state.tidal_connect.clone();
            let app_for_pause = app.clone();
            tauri::async_runtime::spawn(async move {
                use tauri::Emitter;
                for _ in 0..24 {
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    let confirmed = tc
                        .cast_status
                        .read()
                        .await
                        .as_ref()
                        .map(|s| s.play_confirmed && s.status == "play")
                        .unwrap_or(false);
                    if confirmed {
                        log::info!(
                            "[play_tidal_track] paused handoff: receiver playing; handing pause to the renderer"
                        );
                        let _ = app_for_pause.emit("tidal-connect:cast-play-confirmed", true);
                        return;
                    }
                }
                log::warn!(
                    "[play_tidal_track] paused handoff: receiver never confirmed play within 6s; leaving it playing"
                );
                let _ = app_for_pause.emit("tidal-connect:cast-play-confirmed", false);
            });
        }
    } else {
        // Apply normalization gain BEFORE play_url so the pipeline builds with
        // the correct current_norm_gain — prevents volume spike on track start.
        let player = state.audio_player.clone();
        // Mid-song handoff both ways: a switch back from a cast resumes local
        // playback at the wall position the receiver was playing (the
        // position transfer native TIDAL Connect does; `play_url` seeks after
        // preroll off-thread).
        let start_secs = start_position_secs
            .filter(|s| *s > 0.5)
            .map(|s| s as f32);
        tokio::task::spawn_blocking(move || {
            player.set_normalization_gain(norm_gain)?;
            player.play_url(&uri, start_secs)
        })
            .await
            .map_err(|e| SoneError::Audio(e.to_string()))?
            .map_err(SoneError::Audio)?;
    }

    // Save last played track
    if let Err(e) = state.update_settings(|s| s.last_track_id = Some(track_id)) {
        log::warn!("Failed to save the last played track: {e}");
    }

    Ok(stream_info)
}

/// Build and send the cloud-queue cast (Tideway #443/#444 parity).
///
/// Creates the queue on `connectqueue.tidal.com` (batched to 100-item calls
/// by `cloud_queue.rs`), then hands it to the receiver with `loadCloudQueue`
/// over the WSS session. The receiver fetches audio from TIDAL's CDN itself
/// and advances its own queue. `position_ms` carries a mid-song handoff (the
/// native ms resume the LinkPlay push-URL path could only approximate with a
/// trimmed manifest). Tokens ride ONLY inside the encrypted WSS payload.
async fn load_cloud_cast(
    state: &AppState,
    app: &tauri::AppHandle,
    track_id: u64,
    upcoming_track_ids: Option<&Vec<u64>>,
    queue_repeat: Option<&str>,
    queue_shuffled: bool,
    start_position_secs: Option<f64>,
) -> Result<(), String> {
    // One lock pass for the HTTP cell + tokens; the queue HTTP calls run
    // WITHOUT holding the TIDAL client lock so normal API traffic keeps
    // flowing while the (potentially multi-batch) queue upload runs.
    let (http, tokens, locale) = {
        let client = state.tidal_client.lock().await;
        let http = client
            .raw_client()
            .map_err(|e| format!("proxy blocked: {}", e.cause))?;
        let locale = client.country_code.clone();
        (http, client.tokens.clone(), locale)
    };
    let tokens = tokens.ok_or("not logged in to TIDAL (cloud queue needs an active session)")?;

    let mut track_ids = Vec::with_capacity(1 + upcoming_track_ids.map(|v| v.len()).unwrap_or(0));
    track_ids.push(track_id);
    track_ids.extend(upcoming_track_ids.map(|v| v.as_slice()).unwrap_or(&[]).iter().copied());

    // Metadata for the CURRENT item only (the receiver fetches the rest
    // itself from the cloud queue).
    let current_track = {
        let mut client = state.tidal_client.lock().await;
        match client.get_track(track_id).await {
            Ok(v) => v,
            Err(e) => return Err(format!("track metadata fetch failed: {}", e)),
        }
    };

    let quality = state
        .load_settings()
        .map(|s| s.max_quality)
        .unwrap_or_else(|| "HI_RES_LOSSLESS".to_string());
    let spec = crate::tidal_connect::cloud_queue::QueueSpec {
        track_ids,
        start_index: 0,
        position_ms: (start_position_secs.unwrap_or(0.0).max(0.0) * 1000.0) as u64,
        repeat_mode: queue_repeat.unwrap_or("off").to_string(),
        shuffled: queue_shuffled,
        quality,
    };

    let load = {
        let access = tokens.access_token.clone();
        let refresh = tokens.refresh_token.clone();
        match crate::tidal_connect::cloud_queue::create_playback_queue(
            &http, &access, &refresh, &locale, &spec, &current_track,
        )
        .await
        {
            Ok(load) => load,
            Err(crate::tidal_connect::cloud_queue::CloudQueueError::Unauthorized) => {
                // Refresh once and retry: the auto-refresh-on-401 path may
                // not have run for this token yet.
                log::info!("[cloud-queue] 401 from connectqueue; refreshing tokens and retrying once");
                let refreshed = {
                    let mut client = state.tidal_client.lock().await;
                    client.refresh_token().await.map_err(|e| format!("token refresh failed: {}", e))?;
                    client.tokens.clone().ok_or("tokens vanished after refresh")?
                };
                crate::tidal_connect::cloud_queue::create_playback_queue(
                    &http,
                    &refreshed.access_token,
                    &refreshed.refresh_token,
                    &locale,
                    &spec,
                    &current_track,
                )
                .await
                .map_err(|e| e.to_string())?
            }
            Err(e) => return Err(e.to_string()),
        }
    };

    // Session may have idle-closed since the play path reconnected it.
    if !state.tidal_connect.client.is_connected().await {
        let dev = state
            .tidal_connect
            .active_device
            .read()
            .await
            .clone()
            .ok_or("no active device for cloud queue")?;
        let target_host = dev
            .addresses
            .iter()
            .find(|a| !a.contains(':'))
            .unwrap_or(&dev.host)
            .clone();
        let session_credential = {
            let client = state.tidal_client.lock().await;
            client.tokens.as_ref().and_then(|t| t.user_id).map(|id| id.to_string())
        };
        state
            .tidal_connect
            .client
            .connect(&dev.id, &target_host, dev.port, Some(app.clone()), session_credential)
            .await?;
    }

    state
        .tidal_connect
        .client
        .load_cloud_queue(load.payload().clone())
        .await?;

    // Apply shuffle via the receiver command (queueInfo.shuffled stays false,
    // matching the desktop client's create; the receiver then shuffles its
    // own walk order).
    if queue_shuffled {
        let _ = state.tidal_connect.client.set_shuffle(true).await;
    }

    *state.tidal_connect.cloud_queue.write().await = Some(crate::tidal_connect::CloudCastState {
        queue_id: load.queue_id,
        item_ids: load.item_ids,
        track_ids: load.track_ids,
        repeat_mode: spec.repeat_mode.clone(),
        shuffled: queue_shuffled,
    });
    state.tidal_connect.client.set_cast_active(true);
    // The push-URL poller keys on cast_host, which stays None for cloud
    // casts - spawning it here is a no-op and keeps both transports on the
    // same bookkeeping (and re-arms it for a later fallback cast).
    crate::tidal_connect::ensure_cast_poller(app.clone(), &state.tidal_connect).await;
    Ok(())
}

/// `Artist - Title` from a TIDAL track payload, used verbatim in the served
/// manifest path. The receiver names the push after the URL it was handed,
/// and this firmware ignores every metadata write channel
/// (setPlayerCmd:setMetaInfo?*, stream tags, ICY headers - verified
/// 2026-10-17), so the named path is the only user-visible track
/// identification for push-URL casts.
fn push_display_name_from(track_val: &serde_json::Value) -> String {
    let title = track_val
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("Title unknown");
    let artist = track_val
        .get("artist")
        .or_else(|| track_val.get("artists").and_then(|v| v.get(0)))
        .and_then(|a| a.get("name"))
        .and_then(|n| n.as_str())
        .unwrap_or("Artist unknown");
    format!("{} - {}", artist, title)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn set_next_track(
    state: State<'_, AppState>,
    track_id: u64,
    qid: String,
    use_track_gain: bool,
) -> Result<StreamInfo, SoneError> {
    let (info, uri, gain, rg, peak, is_dash) =
        resolve_play_uri(state.inner(), track_id, use_track_gain).await?;

    // Stash the resolved stream for the predicted next track. While casting
    // this used to be the last step before the early return threw it away;
    // now the cast advance consumes it exactly once (see play_tidal_track)
    // and skips the TIDAL API round-trip inside the dead-air window. The
    // display name is resolved here deliberately: it happens mid-album, off
    // the advance critical path, so the push needs no get_track call of its
    // own. Hoisted read clone (standing `if let` guard rule, AGENTS 5.3).
    let device_active = state.tidal_connect.active_device.read().await.is_some();
    let display_name = if device_active && is_dash {
        let mut client = state.tidal_client.lock().await;
        match client.get_track(track_id).await {
            Ok(track_val) => Some(push_display_name_from(&track_val)),
            Err(_) => None,
        }
    } else {
        None
    };
    {
        let mut slot = state.tidal_connect.prefetch_stream.write().await;
        *slot = Some(crate::tidal_connect::PrefetchedStream {
            track_id,
            use_track_gain,
            stream_info: info.clone(),
            fetched_at: std::time::Instant::now(),
            display_name,
        });
    }

    if device_active {
        return Ok(info);
    }

    // Advisory only, same fail-open caveat as `play_tidal_track`: a corrupt
    // settings file makes this pass silently. The audio thread is the
    // boundary; it refuses at pipeline build with the settings it holds.
    let proxy_settings = state.load_settings().unwrap_or_default().proxy;
    explain_block(&proxy_settings, &state.host_caps(), is_dash)?;

    state
        .audio_player
        .set_next_track(uri, gain, track_id, qid, rg, peak, is_dash)
        .map_err(SoneError::Audio)?;
    Ok(info)
}

#[tauri::command]
pub fn clear_next_track(state: State<'_, AppState>) -> Result<(), SoneError> {
    if state.tidal_connect.active_device.blocking_read().is_some() {
        return Ok(());
    }
    state.audio_player.clear_next_track().map_err(SoneError::Audio)
}

/// Pure resolver: returns `StreamInfo` WITHOUT arming the gapless slot or
/// starting playback. Used by the frontend's rare track-advanced stash-miss
/// recovery to adopt an already-playing track. Must NOT call
/// `audio_player.set_next_track` / `play_url`.
#[tauri::command(rename_all = "camelCase")]
pub async fn get_stream_info(
    state: State<'_, AppState>,
    track_id: u64,
    use_track_gain: bool,
) -> Result<StreamInfo, SoneError> {
    let (info, _uri, _gain, _rg, _peak, _is_dash) =
        resolve_play_uri(state.inner(), track_id, use_track_gain).await?;
    Ok(info)
}

/// Resolve a music video's HLS master playlist URL. Pure resolver — video
/// plays in the WebView, so this never touches the audio pipeline.
#[tauri::command(rename_all = "camelCase")]
pub async fn get_video_stream_info(
    state: State<'_, AppState>,
    video_id: u64,
    video_quality: Option<String>,
) -> Result<VideoStreamInfo, SoneError> {
    let quality = video_quality.unwrap_or_else(|| "HIGH".to_string());
    let mut client = state.tidal_client.lock().await;
    client.get_video_stream_url(video_id, &quality).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_video_metadata(
    state: State<'_, AppState>,
    video_id: u64,
) -> Result<TidalVideo, SoneError> {
    let mut client = state.tidal_client.lock().await;
    client.get_video(video_id).await
}

#[tauri::command]
pub async fn pause_track(state: State<'_, AppState>) -> Result<(), SoneError> {
    log::debug!("[pause_track]");
    if state.tidal_connect.active_device.read().await.is_some() {
        crate::tidal_connect::touch_cast_activity(&state.tidal_connect).await;
        // Hoisted clone: an `if let` scrutinee keeps the read guard alive
        // for the whole block, so the LinkPlay command await below would
        // hold cast_host.read() for seconds and (tokio RwLock is
        // write-preferring) starve the play path's writer behind it.
        let cast_host = state.tidal_connect.cast_host.read().await.clone();
        if let Some(host) = cast_host {
            let _ = state.tidal_connect.linkplay.pause(&host).await;
        } else {
            let _ = state.tidal_connect.client.pause().await;
        }
        state.tidal_reporter.on_pause().await;
        state.scrobble_manager.on_pause().await;
        return Ok(());
    }
    let result = state.audio_player.pause().map_err(SoneError::Audio);
    state.tidal_reporter.on_pause().await;
    state.scrobble_manager.on_pause().await;
    result
}

#[tauri::command]
pub async fn resume_track(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<(), SoneError> {
    log::debug!("[resume_track]");
    if state.tidal_connect.active_device.read().await.is_some() {
        crate::tidal_connect::touch_cast_activity(&state.tidal_connect).await;
        // Hoisted clone (same guard-lifetime rule as pause_track): the read
        // guard must not span the LinkPlay command await.
        let cast_host = state.tidal_connect.cast_host.read().await.clone();
        if let Some(host) = cast_host {
            let _ = state.tidal_connect.linkplay.resume(&host).await;
        } else if state.tidal_connect.cloud_queue.read().await.is_some() {
            // Cloud-queue cast: the receiver owns the queue; resume its own
            // playback over the session. Replaying last_track_id here would
            // create a NEW cloud queue starting at 0.
            let _ = state.tidal_connect.client.play().await;
        } else if let Some(track_id) = state.load_settings().and_then(|s| s.last_track_id) {
            // Watchdog: a stalled push path (2026-10-22 wedges) must release
            // the command instead of hanging the transport gate; the camera
            // rolls back to a stopped UI and the retry is a fresh command.
            match tokio::time::timeout(
                std::time::Duration::from_secs(25),
                play_tidal_track(app, state.clone(), track_id, true, None, None, None, None, None, None, None),
            )
            .await
            {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => log::warn!("[resume_track] replay attempt failed: {}", e),
                Err(_) => {
                    log::error!("[resume_track] replay attempt stalled beyond 25s; releasing command");
                    return Err(SoneError::Audio(
                        "resume: replay attempt did not complete within 25s".into(),
                    ));
                }
            }
        }
        state.tidal_reporter.on_resume().await;
        state.scrobble_manager.on_resume().await;
        return Ok(());
    }
    let result = state.audio_player.resume().map_err(SoneError::Audio);
    state.tidal_reporter.on_resume().await;
    state.scrobble_manager.on_resume().await;
    result
}

/// Tear down playback: stop the audio pipeline, clear the MPRIS/Discord
/// now-playing surfaces, and notify the scrobble manager. Shared by the
/// `stop_track` command and `logout`.
pub(crate) async fn stop_playback(state: &AppState) -> Result<(), SoneError> {
    if state.tidal_connect.active_device.read().await.is_some() {
        // A stop is user intent: the idle-release countdown starts here, not
        // from the last play.
        crate::tidal_connect::touch_cast_activity(&state.tidal_connect).await;
        // Hoist the clone out of the `if let` scrutinee: Rust keeps if-let
        // temporaries (here the cast_host read guard) alive for the whole
        // block, so writing cast_host inside that block would hold readers
        // forever and self-deadlock the write below.
        let cast_host: Option<String> = state.tidal_connect.cast_host.read().await.clone();
        if let Some(host) = cast_host {
            log::debug!("[stop_playback] cast branch: stopping media on {}", host);
            // Drop the push-URL stream context, then stamp the stop for the
            // fresh-stop jam rule: the stop path clears `cast_status` (the
            // position is meaningless afterwards), so `play_tidal_track`
            // cannot read the engine's state; a skip issued right after this
            // stop pushed ~1 s later and wedged the receiver every time
            // (2026-11-03 soak: skips recovered only through the 22 s poller
            // jam cycle). `stop_verified` returns once the engine has
            // actually left play, so stamping here anchors the 3 s settle.
            if state
                .tidal_connect
                .linkplay
                .stop_verified(&host, &state.tidal_connect.cast_status)
                .await
                .is_ok()
            {
                *state.tidal_connect.last_cast_stop.write().await = Some(Instant::now());
            } else {
                log::debug!("[stop_playback] stop not receiver-verified; not stamping fresh-stop");
            }
            *state.tidal_connect.cast_host.write().await = None;
            *state.tidal_connect.cast_status.write().await = None;
        } else if state.tidal_connect.cloud_queue.read().await.is_some() {
            // Cloud-queue cast: the receiver owns playback. Flag the stop
            // BEFORE dispatching so end-of-queue detection never mistakes it
            // for a natural end, then tear the bookkeeping down.
            state.tidal_connect.client.set_stop_requested().await;
            let _ = state.tidal_connect.client.stop().await;
            state.tidal_connect.client.clear_media().await;
            *state.tidal_connect.cloud_queue.write().await = None;
            state.tidal_connect.client.set_cast_active(false);
        } else {
            let _ = state.tidal_connect.client.stop().await;
        }
        #[cfg(target_os = "linux")]
        state.mpris.send(crate::mpris::MprisCommand::Stop);
        state.discord.send(crate::discord::DiscordCommand::Stop);
        state.tidal_reporter.on_track_stopped().await;
        state.scrobble_manager.on_track_stopped().await;
        let _ = state.audio_player.stop();
        return Ok(());
    }
    let result = state.audio_player.stop().map_err(SoneError::Audio);
    #[cfg(target_os = "linux")]
    state.mpris.send(crate::mpris::MprisCommand::Stop);
    state.discord.send(crate::discord::DiscordCommand::Stop);
    state.tidal_reporter.on_track_stopped().await;
    state.scrobble_manager.on_track_stopped().await;
    result
}

#[tauri::command]
pub async fn stop_track(state: State<'_, AppState>) -> Result<(), SoneError> {
    log::debug!("[stop_track]");
    stop_playback(state.inner()).await
}

#[tauri::command]
pub async fn set_volume(state: State<'_, AppState>, level: f32) -> Result<(), SoneError> {
    let active_opt = state.tidal_connect.active_device.read().await.clone();
    if let Some(dev) = active_opt {
        crate::tidal_connect::touch_cast_activity(&state.tidal_connect).await;
        let cloud_cast = state.tidal_connect.cloud_queue.read().await.is_some();
        // Test-harness cap: SONE_MAX_VOLUME=<0-100> clamps receiver volume on
        // every transport so automated runs cannot blast the speakers.
        // Normal installs never inherit the env var.
        let clamped_level = {
            let mut target = level as f64;
            if let Some(cap) = std::env::var("SONE_MAX_VOLUME")
                .ok()
                .and_then(|v| v.parse::<f64>().ok())
                .map(|c| c.clamp(0.0, 100.0))
            {
                let capped = target.min(cap / 100.0);
                if capped < target {
                    log::debug!("[set_volume] capping receiver volume {:.2} -> {:.2} (SONE_MAX_VOLUME)", target, capped);
                    target = capped;
                }
            }
            target
        };
        if cloud_cast {
            // Cloud-queue cast: the receiver's tisoc app owns playback, so the
            // session's setVolume is the control channel (the httpapi register
            // is not consulted at all - and a non-LinkPlay receiver like the
            // Samsung HW-Q990H has no httpapi to consult).
            if !state.tidal_connect.client.is_connected().await {
                let target_host = dev
                    .addresses
                    .iter()
                    .find(|a| !a.contains(':'))
                    .unwrap_or(&dev.host)
                    .clone();
                let session_credential = state
                    .tidal_client
                    .lock()
                    .await
                    .tokens
                    .as_ref()
                    .and_then(|t| t.user_id)
                    .map(|id| id.to_string());
                let _ = state
                    .tidal_connect
                    .client
                    .connect(&dev.id, &target_host, dev.port, None, session_credential)
                    .await;
            }
            match state
                .tidal_connect
                .client
                .set_volume(clamped_level)
                .await
            {
                Ok(()) => log::info!(
                    "[set_volume] cloud-cast WS level={:.3} (clamped {:.3})",
                    level,
                    clamped_level
                ),
                Err(e) => log::warn!("[set_volume] cloud-cast WS setVolume failed: {}", e),
            }
        } else {
            // Preferred channel: LinkPlay httpapi (device DAC). The TIDAL
            // Connect WS setVolume command acks with resultCode 0 but does not
            // move the hardware volume on A98 firmware, so it is only a
            // fallback for when httpapi is unreachable. While a push-URL cast
            // is live, cast_host carries the confirmed host; otherwise fall
            // back to the selected device's IPv4 address.
            let host = state
                .tidal_connect
                .cast_host
                .read()
                .await
                .clone()
                .or_else(|| {
                    dev.addresses
                        .iter()
                        .find(|a| !a.contains(':'))
                        .cloned()
                });
            if let Some(host) = host {
                match state
                    .tidal_connect
                    .linkplay
                    .set_volume(&host, clamped_level * 100.0)
                    .await
                {
                    Ok(()) => log::info!(
                        "[set_volume] receiver push level={:.3} target={:.3} -> {} via {}",
                        level,
                        clamped_level,
                        (clamped_level * 100.0).round() as i64,
                        host
                    ),
                    Err(e) => {
                        // httpapi unreachable: fall back to the WS command for
                        // non-LinkPlay receivers (A98 acks but applies nothing).
                        log::warn!(
                            "[set_volume] LinkPlay volume push to {} failed: {}; trying WS setVolume",
                            host,
                            e
                        );
                        if !state.tidal_connect.client.is_connected().await {
                            let target_host = dev
                                .addresses
                                .iter()
                                .find(|a| !a.contains(':'))
                                .unwrap_or(&dev.host)
                                .clone();
                            let session_credential = state
                                .tidal_client
                                .lock()
                                .await
                                .tokens
                                .as_ref()
                                .and_then(|t| t.user_id)
                                .map(|id| id.to_string());
                            let _ = state
                                .tidal_connect
                                .client
                                .connect(&dev.id, &target_host, dev.port, None, session_credential)
                                .await;
                        }
                        let _ = state
                            .tidal_connect
                            .client
                            .set_volume(clamped_level)
                            .await;
                    }
                }
            }
        }
    }

    state
        .audio_player
        .set_volume(level)
        .map_err(SoneError::Audio)?;

    #[cfg(target_os = "linux")]
    state.mpris.send(crate::mpris::MprisCommand::SetVolume {
        volume: level as f64,
    });

    // Not saved here: the frontend persists the volume and restores it on launch.
    Ok(())
}

// Off the main thread: a sync command runs there, and a wait on a stalled
// audio thread froze the whole window.
#[tauri::command]
pub async fn get_playback_position(state: State<'_, AppState>) -> Result<f32, SoneError> {
    if state.tidal_connect.active_device.read().await.is_some() {
        if state.tidal_connect.cast_host.read().await.is_some() {
            // Wall position on the ORIGINAL track timeline: the receiver
            // counts from the trimmed-seek start offset, so a seek to 90 s
            // reports ~90 s immediately after the trimmed push.
            return Ok(state
                .tidal_connect
                .cast_status
                .read()
                .await
                .as_ref()
                .map(|s| ((s.start_offset_ms + s.pos_ms) / 1000.0) as f32)
                .unwrap_or(0.0));
        }
        return Ok(state.tidal_connect.client.get_position().await);
    }
    let player = state.audio_player.clone();
    tokio::task::spawn_blocking(move || player.get_position())
        .await
        .map_err(|e| SoneError::Audio(e.to_string()))?
        .map_err(SoneError::Audio)
}

// Lets a reloaded webview pick up audio that kept playing in the backend.
#[tauri::command]
pub async fn is_audio_playing(state: State<'_, AppState>) -> Result<bool, SoneError> {
    let player = state.audio_player.clone();
    tokio::task::spawn_blocking(move || player.is_playing())
        .await
        .map_err(|e| SoneError::Audio(e.to_string()))?
        .map_err(SoneError::Audio)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn seek_track(state: State<'_, AppState>, position_secs: f32) -> Result<(), SoneError> {
    log::debug!("[seek_track]: position_secs={:.1}", position_secs);
    if state.tidal_connect.active_device.read().await.is_some() {
        crate::tidal_connect::touch_cast_activity(&state.tidal_connect).await;
        // Hoisted clone: this block spans the trim, the stop-verify, the 3 s
        // settle and a bounded push - holding the read guard across all of
        // it starves the remaining cast_host writers (tokio RwLock is
        // write-preferring) for the whole span.
        let cast_host = state.tidal_connect.cast_host.read().await.clone();
        if let Some(host) = cast_host {
            // A98 firmware cannot seek a push-URL cast: setPlayerCmd:seek
            // returns OK and then wedges the player in a permanent "stop"
            // (curpos frozen on the microsecond scale, receiver never
            // resumes; observed 2026-10-23, see AGENTS.md 5.3 and the
            // protocol spec caveat). Genuine seek instead: trim the
            // ORIGINAL track manifest so playback starts at the requested
            // offset and push that variant (receiver-verified 2026-10-24:
            // it starts playing instantly and reports the trimmed length
            // as totlen). Falls back to a restart-from-top re-push when
            // the manifest is missing or not trimmable.
            let (manifest_xml, cast_url, orig_len_ms, cast_queue) = {
                let slot = state.tidal_connect.cast_status.read().await;
                let s = slot.as_ref();
                (
                    s.and_then(|x| x.manifest_xml.clone()),
                    s.and_then(|x| x.cast_url.clone()),
                    s.map(|x| if x.orig_totlen_ms > 0 { x.orig_totlen_ms } else { x.totlen_ms })
                        .unwrap_or(0),
                    // Native playlist cast: (ids, entries, streams, titles, index) so
                    // the seek can rebuild the playlist from the entry playing
                    // now instead of dropping the queue.
                    s.filter(|x| x.is_queue()).map(|x| {
                        (
                            x.queue.clone(),
                            x.queue_entries.clone(),
                            x.queue_streams.clone(),
                            x.queue_titles.clone(),
                            x.queue_index,
                        )
                    }),
                )
            };
            let trim_result = match (&manifest_xml, &cast_url) {
                (Some(xml), Some(url)) => {
                    let trimmed = crate::tidal_connect::manifest_server::trim_mpd(
                        xml,
                        position_secs as f64,
                    );
                    trimmed.map(|(trimmed_xml, _remaining)| (trimmed_xml, url.clone()))
                }
                _ => None,
            };
            let mut rebuilt_queue: Option<(Vec<QueueEntry>, Vec<u64>, Vec<StreamInfo>, Vec<String>)> = None;
            let outcome = match trim_result {
                Some((trimmed_xml, base_url)) => {
                    let _ = state
                        .tidal_connect
                        .manifest_server
                        .ensure_started(&host)
                        .await
                        .map_err(SoneError::Audio)?;
                    // Playlist cast: rebuild the `.m3u8` with the trimmed entry
                    // as its head, so the rest of the album keeps flowing
                    // gaplessly after the seek. A plain cast keeps the
                    // cache-busted `.mpd` path (a repeated fetch of the same
                    // path must not serve a stale cached manifest).
                    let playlist = cast_queue.as_ref().and_then(|(ids, entries, streams, titles, index)| {
                        let index = *index;
                        if index >= entries.len() {
                            return None;
                        }
                        let mut all = Vec::with_capacity(entries.len() - index);
                        all.push(QueueEntry::Manifest(trimmed_xml.clone()));
                        all.extend(entries[index + 1..].iter().cloned());
                        let remaining_titles = if index < titles.len() {
                            titles[index..].to_vec()
                        } else {
                            Vec::new()
                        };
                        let stem = remaining_titles.first().map(|t| encode_display_name(t)).unwrap_or_else(|| {
                            base_url
                                .rsplit('/')
                                .next()
                                .unwrap_or("queue")
                                .strip_suffix(".m3u8")
                                .unwrap_or("queue")
                                .to_string()
                        });
                        let name = format!("{}-s{}", stem, position_secs as u64);
                        Some((
                            name,
                            all,
                            ids[index..].to_vec(),
                            streams[index..].to_vec(),
                            remaining_titles,
                        ))
                    });
                    let seek_url = match playlist {
                        Some((name, all, ids, streams, titles)) => {
                            let url = state
                                .tidal_connect
                                .manifest_server
                                .set_queue(&name, all.clone())
                                .await
                                .map_err(SoneError::Audio)?;
                            rebuilt_queue = Some((all, ids, streams, titles));
                            url
                        }
                        None => {
                            let seek_url = format!(
                                "{}-s{}.mpd",
                                base_url
                                    .strip_suffix(".mpd")
                                    .unwrap_or(base_url.as_str()),
                                position_secs as u64
                            );
                            state
                                .tidal_connect
                                .manifest_server
                                .set(&trimmed_xml)
                                .await
                                .map_err(SoneError::Audio)?;
                            seek_url
                        }
                    };
                    // Stop-first: an A98 engine ignores a play command that
                    // cuts into an active stream and jams until a full
                    // stop/reload cycle (verified 2026-10-24; every working
                    // push - normal play and queue advance - runs stop then
                    // push). push_url resets the slot right after, so the
                    // commanded-stop flag set here never suppresses the new
                    // session's transitions.
                    if let Err(e) = state
                        .tidal_connect
                        .linkplay
                        .stop_verified(&host, &state.tidal_connect.cast_status)
                        .await
                    {
                        log::debug!("[seek_track] pre-push stop not accepted: {}", e);
                    }
                    // Settle window: a push issued immediately after the stop
                    // still jams the A98 engine (stop is asynchronous inside
                    // the receiver); the working skip flow spends 1-2 s here
                    // re-establishing its WS session, so give the same head-
                    // room. Stop -> ~3 s -> push is the only sequence verified
                    // to play a trimmed manifest reliably (2026-10-24).
                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                    match tokio::time::timeout(
                        std::time::Duration::from_secs(10),
                        state
                            .tidal_connect
                            .linkplay
                            .push_url(&host, &seek_url, &state.tidal_connect.cast_status),
                    )
                    .await
                    {
                        Ok(Ok(())) => {
                            // Re-stash the original manifest and the seek
                            // offset after push_url reset the slot: wall
                            // position = start_offset + receiver clock. The
                            // pre-push full-length reference carries over so
                            // natural-end detection still sees the ORIGINAL
                            // track length.
                            let mut slot = state.tidal_connect.cast_status.write().await;
                            if let Some(cur) = slot.as_mut() {
                                cur.manifest_xml = manifest_xml.clone();
                                cur.start_offset_ms = position_secs as f64 * 1000.0;
                                // Full-length reference for natural-end detection:
                                // a playlist reports per-entry lengths, which would
                                // poison it, so only a plain cast stamps it.
                                if orig_len_ms > 0 && cast_queue.is_none() {
                                    cur.orig_totlen_ms = orig_len_ms;
                                }
                                if let Some((entries, ids, streams, titles)) = rebuilt_queue.take() {
                                    cur.queue = ids;
                                    cur.queue_entries = entries;
                                    cur.queue_streams = streams;
                                    cur.queue_titles = titles;
                                    cur.queue_index = 0;
                                    cur.queue_entry_anchor_ms = 0.0;
                                    cur.queue_entry_anchor_at = None;
                                    cur.queue_entry_totlen_ms = 0;
                                }
                            }
                            drop(slot);
                            Ok(seek_url)
                        }
                        Ok(Err(e)) => Err(format!("trimmed seek push failed: {}", e)),
                        Err(_) => Err("trimmed seek push timed out after 10s".into()),
                    }
                }
                None => {
                    // Restart fallback: the old restart-at-zero behavior.
                    // Same A98 rule as the trimmed path above: a push issued
                    // into a just-stopped engine wedges it, so the settle is
                    // not optional here either.
                    match cast_url {
                        Some(ref url) => {
                            state
                                .tidal_connect
                                .linkplay
                                .stop(&host, &state.tidal_connect.cast_status)
                                .await
                                .ok();
                            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                            state
                                .tidal_connect
                                .linkplay
                                .push_url(&host, url, &state.tidal_connect.cast_status)
                                .await
                                .map(|_| url.clone())
                                .map_err(|e| format!("restart fallback push failed: {}", e))
                        }
                        None => {
                            log::warn!(
                                "[seek_track] cast seek requested but no cast state is known; ignoring"
                            );
                            Err("no cast state to seek".into())
                        }
                    }
                }
            };
            match &outcome {
                Ok(url) => log::info!(
                    "[seek_track] re-pushed {} on {} (cast seek via manifest trim)",
                    url,
                    host
                ),
                Err(e) => log::warn!("[seek_track] cast seek failed: {}", e),
            }
        } else {
            // Cloud-queue cast (or session-only device): native ms seek over
            // the session - the receiver's decoder seeks itself, no manifest
            // trim and no re-push needed.
            let _ = state
                .tidal_connect
                .client
                .seek((position_secs.max(0.0) * 1000.0) as u64)
                .await;
        }
        #[cfg(target_os = "linux")]
        state.mpris.send(crate::mpris::MprisCommand::Seeked {
            position_secs: position_secs as f64,
        });
        state.discord.send(crate::discord::DiscordCommand::Seeked {
            position_secs: position_secs as f64,
        });
        state.tidal_reporter.on_seek().await;
        state.scrobble_manager.on_seek().await;
        return Ok(());
    }
    let result = state
        .audio_player
        .seek(position_secs)
        .map_err(SoneError::Audio);
    #[cfg(target_os = "linux")]
    state.mpris.send(crate::mpris::MprisCommand::Seeked {
        position_secs: position_secs as f64,
    });
    state.discord.send(crate::discord::DiscordCommand::Seeked {
        position_secs: position_secs as f64,
    });
    state.tidal_reporter.on_seek().await;
    state.scrobble_manager.on_seek().await;
    result
}

#[tauri::command]
pub async fn is_track_finished(state: State<'_, AppState>) -> Result<bool, SoneError> {
    if state.tidal_connect.active_device.read().await.is_some() {
        if state.tidal_connect.cast_host.read().await.is_some() {
            // Push-URL cast: "stop" after the receiver played the track to
            // its end is a finished track (not a user stop). Wall position
            // vs the ORIGINAL length so a seek-trimmed push (receiver clock
            // renumbered from the trim offset) still lands here.
            let slot = state.tidal_connect.cast_status.read().await;
            if let Some(s) = slot.as_ref() {
                if s.is_queue() {
                    // Playlist cast: entry boundaries never stop the engine, so
                    // only the end of the LAST entry is a finished cast.
                    return Ok(s.status == "stop"
                        && s.on_last_entry()
                        && s.totlen_ms > 0
                        && s.pos_ms >= s.totlen_ms as f64 - 1500.0);
                }
                let full_len = if s.orig_totlen_ms > 0 {
                    s.orig_totlen_ms as f64
                } else {
                    s.totlen_ms as f64
                };
                return Ok(
                    s.status == "stop"
                        && full_len > 0.0
                        && s.start_offset_ms + s.pos_ms >= full_len - 1500.0,
                );
            }
            return Ok(false);
        }
        return Ok(state.tidal_connect.client.is_finished().await);
    }
    let player = state.audio_player.clone();
    tokio::task::spawn_blocking(move || player.is_finished())
        .await
        .map_err(|e| SoneError::Audio(e.to_string()))?
        .map_err(SoneError::Audio)
}

#[tauri::command(rename_all = "camelCase")]
pub fn save_playback_queue(
    state: State<'_, AppState>,
    snapshot_json: String,
) -> Result<(), SoneError> {
    state.write_state_file("queue.json", &snapshot_json)?;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub fn load_playback_queue(state: State<'_, AppState>) -> Result<Option<String>, SoneError> {
    Ok(state.read_state_file("queue.json"))
}

// ---- MPRIS metadata/status commands ----

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MprisMetadata {
    pub track_id: u64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub art_url: String,
    pub duration_secs: f64,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub quality_text: String,
    #[serde(default)]
    pub album_artist: Option<String>,
    #[serde(default)]
    pub track_number: Option<u32>,
    #[serde(default)]
    pub disc_number: Option<u32>,
    #[serde(default)]
    pub content_created: Option<String>,
    #[serde(default)]
    pub user_rating: Option<f64>,
}

#[tauri::command(rename_all = "camelCase")]
#[allow(unused_variables)]
pub fn update_mpris_metadata(
    state: State<'_, AppState>,
    metadata: MprisMetadata,
) -> Result<(), SoneError> {
    #[cfg(target_os = "linux")]
    state.mpris.send(crate::mpris::MprisCommand::SetMetadata {
        track_id: metadata.track_id,
        title: metadata.title.clone(),
        artist: metadata.artist.clone(),
        album: metadata.album.clone(),
        art_url: metadata.art_url.clone(),
        duration_secs: metadata.duration_secs,
        url: if metadata.url.is_empty() {
            None
        } else {
            Some(metadata.url.clone())
        },
        album_artist: metadata.album_artist.clone(),
        track_number: metadata.track_number,
        disc_number: metadata.disc_number,
        content_created: metadata.content_created.clone(),
        user_rating: metadata.user_rating,
    });
    state
        .discord
        .send(crate::discord::DiscordCommand::SetMetadata {
            title: metadata.title,
            artist: metadata.artist,
            album: metadata.album,
            art_url: metadata.art_url,
            duration_secs: metadata.duration_secs,
            url: metadata.url,
            quality_text: metadata.quality_text,
        });
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
#[allow(unused_variables)]
pub fn update_mpris_playback_status(
    state: State<'_, AppState>,
    is_playing: bool,
    position_secs: Option<f64>,
) -> Result<(), SoneError> {
    #[cfg(target_os = "linux")]
    state
        .mpris
        .send(crate::mpris::MprisCommand::SetPlaybackStatus { is_playing });
    state
        .discord
        .send(crate::discord::DiscordCommand::SetPlaying {
            is_playing,
            position_secs: position_secs.unwrap_or(0.0),
        });
    Ok(())
}

#[tauri::command]
#[allow(unused_variables)]
pub fn update_mpris_shuffle(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), SoneError> {
    #[cfg(target_os = "linux")]
    state
        .mpris
        .send(crate::mpris::MprisCommand::SetShuffle { enabled });
    Ok(())
}

#[tauri::command]
#[allow(unused_variables)]
pub fn update_mpris_fullscreen(
    state: State<'_, AppState>,
    fullscreen: bool,
) -> Result<(), SoneError> {
    #[cfg(target_os = "linux")]
    state
        .mpris
        .send(crate::mpris::MprisCommand::SetFullscreen { fullscreen });
    Ok(())
}

#[tauri::command]
#[allow(unused_variables)]
pub fn update_mpris_loop_status(
    state: State<'_, AppState>,
    mode: u8,
) -> Result<(), SoneError> {
    #[cfg(target_os = "linux")]
    state
        .mpris
        .send(crate::mpris::MprisCommand::SetLoopStatus { mode });
    Ok(())
}



#[cfg(test)]
mod tests {
    use super::quality_tiers;
    use crate::SoneError;

    #[test]
    fn ceiling_max_with_secret_is_full_cascade() {
        assert_eq!(
            quality_tiers("HI_RES_LOSSLESS", true),
            vec!["HI_RES_LOSSLESS", "HI_RES", "LOSSLESS", "HIGH"]
        );
    }

    #[test]
    fn ceiling_max_without_secret_drops_hires() {
        // Reproduces the legacy no-secret branch exactly.
        assert_eq!(quality_tiers("HI_RES_LOSSLESS", false), vec!["LOSSLESS", "HIGH"]);
    }

    #[test]
    fn ceiling_lossless_caps_below_hires() {
        assert_eq!(quality_tiers("LOSSLESS", true), vec!["LOSSLESS", "HIGH"]);
        assert_eq!(quality_tiers("LOSSLESS", false), vec!["LOSSLESS", "HIGH"]);
    }

    #[test]
    fn ceiling_high_is_only_high() {
        assert_eq!(quality_tiers("HIGH", true), vec!["HIGH"]);
        assert_eq!(quality_tiers("HIGH", false), vec!["HIGH"]);
    }

    #[test]
    fn unknown_ceiling_falls_back_to_max() {
        assert_eq!(
            quality_tiers("GARBAGE", true),
            vec!["HI_RES_LOSSLESS", "HI_RES", "LOSSLESS", "HIGH"]
        );
    }

    #[test]
    fn always_includes_high_so_never_empty() {
        for ceiling in ["HI_RES_LOSSLESS", "LOSSLESS", "HIGH", "GARBAGE"] {
            for has_secret in [true, false] {
                let tiers = quality_tiers(ceiling, has_secret);
                assert!(tiers.contains(&"HIGH"), "ceiling={ceiling} secret={has_secret}");
            }
        }
    }

    #[test]
    fn terminal_and_rate_limited_errors_are_classified() {
        let rl = SoneError::Api {
            status: 429,
            body: String::new(),
        };
        assert!(rl.is_rate_limited());
        assert!(!rl.is_terminal_unplayable());

        let missing = SoneError::Api {
            status: 404,
            body: String::new(),
        };
        assert!(missing.is_terminal_unplayable());
        assert!(!missing.is_rate_limited());

        let gone = SoneError::Api {
            status: 410,
            body: String::new(),
        };
        assert!(gone.is_terminal_unplayable());
        assert!(!gone.is_rate_limited());

        let blocked = SoneError::Api {
            status: 451,
            body: String::new(),
        };
        assert!(blocked.is_terminal_unplayable());
        assert!(!blocked.is_rate_limited());

        let asset = SoneError::Api {
            status: 401,
            body: r#"{"status":401,"subStatus":4005}"#.into(),
        };
        assert!(asset.is_terminal_unplayable());

        let expired = SoneError::Api {
            status: 401,
            body: r#"{"status":401,"subStatus":11003}"#.into(),
        };
        assert!(!expired.is_terminal_unplayable());

        let bare_401 = SoneError::Api {
            status: 401,
            body: String::new(),
        };
        assert!(!bare_401.is_terminal_unplayable());

        let server = SoneError::Api {
            status: 500,
            body: String::new(),
        };
        assert!(!server.is_rate_limited());
        assert!(!server.is_terminal_unplayable());
    }
}

#[cfg(test)]
mod proxy_message_tests {
    use super::*;
    use crate::proxy::HostCaps;

    fn enabled() -> crate::ProxySettings {
        crate::ProxySettings {
            enabled: true,
            proxy_type: crate::ProxyType::Http,
            host: "proxy.example".into(),
            port: 3128,
            username: None,
            password: None,
        }
    }

    #[test]
    fn a_refused_tier_is_named_as_a_proxy_problem() {
        let mut caps = HostCaps::assume_all_present();
        caps.has_dashdemux = false;
        let err = explain_block(&enabled(), &caps, true)
            .expect_err("dash is refused without the legacy demuxer");
        assert!(matches!(err, SoneError::ProxyBlocked { .. }));
        assert!(explain_block(&enabled(), &caps, false).is_ok());
    }

    #[test]
    fn settings_that_form_no_plan_are_refused_not_waved_through() {
        let mut bad = enabled();
        bad.port = 0;
        assert!(matches!(
            explain_block(&bad, &HostCaps::assume_all_present(), false),
            Err(SoneError::ProxyBlocked { .. })
        ));
    }

    /// `port = 0` is what makes this test able to fail. Every other field here
    /// routes `Ok` with the flag *on* as well, so without it the assertion
    /// holds whether or not `enabled` is honoured at all. `plan()` returns
    /// `Ok(Direct)` on the `!enabled` early return, which sits above the
    /// `port == 0` check — so these settings pass only while the flag is
    /// genuinely read, and `settings_that_form_no_plan_are_refused_not_waved_through`
    /// above proves the same port reds once it is on.
    #[test]
    fn the_check_is_inert_when_the_proxy_is_off() {
        let mut off = enabled();
        off.enabled = false;
        off.port = 0;
        for is_dash in [true, false] {
            assert!(explain_block(&off, &HostCaps::assume_all_present(), is_dash).is_ok());
        }
    }
}
