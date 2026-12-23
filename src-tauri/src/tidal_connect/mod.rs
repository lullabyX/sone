//! TIDAL Connect: local cast subsystem.
//!
//! [Maintainer walkthrough] Casting to a certified receiver (e.g. WiiM Amp)
//! does NOT stream audio from Sone. The receiver pulls audio from TIDAL's
//! CDN itself using tokens Sone supplies. Sone processes are:
//!
//! 1. discovery (`discovery.rs`) finds `_tidalconnect._tcp` devices on the LAN.
//! 2. `client.rs` keeps a TIDAL Connect TLS WebSocket session. Since the
//!    `loadCloudQueue` transport (Tideway #443/#444 parity) this session IS
//!    the media control path: Sone creates a queue on
//!    `connectqueue.tidal.com` (`cloud_queue.rs`) and loads it with
//!    `loadCloudQueue`; the receiver then fetches/advances by itself. NEVER
//!    send `loadLocalQueue` here (it crashes the receiver's process).
//! 3. The FALLBACK transport (`linkplay.rs`, `cast_host`) is the receiver's
//!    own httpapi: `setPlayerCmd:play:<url>` with a URL Sone serves. Gated on
//!    `linkplay_capable` (devices whose httpapi answered a probe); a
//!    non-LinkPlay receiver never gets an httpapi attempt.
//! 4. `manifest_server.rs` serves the DASH manifests the fallback path
//!    HTML-fetches; fallback casts push either a single `.mpd` (trimmed or
//!    full) or a native playlist `.m3u8` so the receiver preloads the album.
//! 5. The 1-second poller (`ensure_cast_poller`, below) reads the fallback
//!    cast's receiver status, emits volume/advance/track-ended events to the
//!    frontend, and re-pushes when a push jams. Cloud-queue casts don't
//!    poll: their events come from the WS session notifications in
//!    `client.rs`.
//!
//! Invariants that carry over from production debugging (full history:
//! `AGENTS.md` section 5.3 at the repository root):
//! - All `RwLock` guards may not be held across an `.await` (otherwise the
//!   in-`if let` scrutinee pattern starves the poller and user workflows).
//! - Push timing: after any stop there must be a ~3-second settle before a
//!   push pushes; a push into a busy receiver wedges it (A98).
//! - The receiver's position clock is unreliable across track boundaries; the
//!   wall clock in `CastStatus` (anchored at entry start) is the source of
//!   truth, and the receiver's numbers are a refinement only when they agree.
//! - Receiver volume authority: a physical knob is the source of truth, so
//!   never write saved desktop volume on connect; mirror receiver reports
//!   (`tidal-connect:volume` event) up into the UI with no write-back.
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::RwLock;

use crate::tidal_api::StreamInfo;

pub mod client;
pub mod cloud_queue;
pub mod discovery;
pub mod linkplay;
pub mod manifest_server;
pub mod models;
pub mod protocol;

pub use client::{ReceiverState, TidalConnectClient};
pub use discovery::DiscoveryEngine;
pub use linkplay::{CastStatus, LinkPlayClient, PlayerStatusRaw, PollOutcome};
pub use manifest_server::ManifestServer;
pub use models::{ConnectDevice, PlaybackCommand, PlaybackState, ReceiverNowPlaying};

/// Percent-encode a track title for use as a URL path segment. The receiver
/// displays the hex-decoded push URL as its now-playing title, so keep it
/// human-readable: alphanumerics and `-_.()` untouched, everything else
/// percent-encoded.
pub fn encode_display_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' | '.' | '(' | ')' => out.push(c),
            ' ' => out.push_str("%20"),
            _ => {
                let mut buf = [0u8; 4];
                for b in c.encode_utf8(&mut buf).as_bytes() {
                    out.push_str(&format!("%{:02X}", b));
                }
            }
        }
    }
    out
}

/// A98 settle window before ANY push that follows a stop (2026-10-24,
/// deterministic 4/4): a push that lands while the engine has just left
/// "play" wedges it in pause/load with no play at all, and only the 12 s jam
/// watchdog brings it back. Skips, seek recovery and jam recovery all wait
/// this long; `play_tidal_track` uses the remainder of the same window when
/// the stop is already older than this.
pub const SETTLE_BEFORE_PUSH_S: f64 = 3.0;

/// Payload of `tidal-connect:track-advanced`: the receiver moved to the next
/// entry of the native playlist (`.m3u8` queue) by itself, with no push and no
/// audible gap. The renderer only updates its own bookkeeping - it must not
/// invoke playback, because the audio is already playing.
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CastAdvance {
    pub index: usize,
    pub track_id: u64,
    pub stream_info: Option<StreamInfo>,
}

/// A fully resolved stream, stashed by the gapless prefetch for the track it
/// predicts next. While casting, `set_next_track` used to run the full TIDAL
/// quality cascade and then throw the result away; the resolver consumes this
/// slot exactly once so the cast auto-advance push skips the API round-trip
/// entirely (one of the dead-air chunks of the album-flow gap, 2026-10-24).
pub struct PrefetchedStream {
    pub track_id: u64,
    pub use_track_gain: bool,
    pub stream_info: StreamInfo,
    pub fetched_at: Instant,
    /// Ready-made push display name (`Artist - Title`) pre-resolved at
    /// prefetch time, so the cast push needs no `get_track` call of its own.
    pub display_name: Option<String>,
}

pub type TidalConnectStateRef = Arc<TidalConnectState>;

/// LinkPlay-side cast context: the receiver host we push to, plus the
/// resurrected poller handle and the last polled status.
pub struct TidalConnectState {
    pub discovery: RwLock<DiscoveryEngine>,
    pub active_device: RwLock<Option<ConnectDevice>>,
    pub client: Arc<TidalConnectClient>,
    /// Push-URL transport (LinkPlay httpapi). FALLBACK ONLY since the
    /// `loadCloudQueue` transport: used when the cloud path fails on a
    /// LinkPlay-capable receiver. The TIDAL Connect WebSocket session stays
    /// up for its richer events (cloud casts ride the session itself).
    pub linkplay: Arc<LinkPlayClient>,
    /// Host (`ip:port` style host-only, e.g. `192.168.1.68`) of the receiver
    /// we are currently casting to via LinkPlay, if any.
    pub cast_host: RwLock<Option<String>>,
    /// Local manifest server used to serve DASH XML to the receiver.
    pub manifest_server: ManifestServer,
    /// Last polled receiver status; drives position/track-end reporting.
    pub cast_status: RwLock<Option<CastStatus>>,
    /// 1 s poller task handle for the active cast, for abort on select(local).
    pub poller: RwLock<Option<tokio::task::JoinHandle<()>>>,
    /// Single-use resolved-stream slot for the predicted next track (see
    /// `PrefetchedStream`). Replaced on every prefetch write, consumed once.
    pub prefetch_stream: RwLock<Option<PrefetchedStream>>,
    /// When the poller last reported a NATURAL track end. The poller clears
    /// `cast_status` on that path (the cast position is dropped), so the
    /// fresh-stop jam rule in `play_tidal_track` reads this instead: pushes
    /// landing within the freshness window get the settle-before-push the
    /// A98's just-stopped engine needs.
    pub last_natural_end: RwLock<Option<Instant>>,
    /// When a COMMANDED stop last actually left the play state
    /// (`stop_playback`'s cast branch / `stop_verified`). The stop path ALSO
    /// clears `cast_status`, so the fresh-stop check can no longer see the
    /// engine state; without this stamp a skip's immediate re-push lands
    /// ~1 s after the stop, wedges the A98 in pause/load ("no play within
    /// 12 s"), and only the poller's 22 s jam recovery plays again
    /// (soak-observed 2026-11-03: every skip, deterministic).
    pub last_cast_stop: RwLock<Option<Instant>>,
    /// Last time the cast path saw real intent or real playback: a cast
    /// command from the UI, a device selection, or a poll that observed the
    /// receiver actually playing. The idle watchdog uses it to hand the
    /// receiver back (see `spawn_cast_idle_watchdog`). Deliberately NOT
    /// stamped by the poller's own recovery pushes: a receiver that refuses
    /// every push would otherwise keep itself selected forever, and each push
    /// yanks the amp off whatever input the user is actually watching.
    pub last_cast_activity: RwLock<Instant>,
    /// Bookkeeping for the active cloud-queue cast (`loadCloudQueue`): the
    /// queue/item ids the receiver is walking, plus repeat/shuffle context.
    /// `None` for push-URL (LinkPlay fallback) casts.
    pub cloud_queue: RwLock<Option<CloudCastState>>,
    /// Device ids whose LinkPlay httpapi answered a probe at selection time.
    /// The push-URL fallback (and everything httpapi touches: volume pushes,
    /// status polls) is gated on this, so a non-LinkPlay receiver (Samsung
    /// HW-Q990H, no httpapi on 443) NEVER gets an httpapi attempt.
    pub linkplay_capable: RwLock<std::collections::HashSet<String>>,
}

/// Cloud-queue cast bookkeeping. The receiver owns playback (it advances its
/// own queue and fetches audio from TIDAL's CDN); Sone tracks the opaque
/// server-assigned ids it handed over so a later queue edit or item selection
/// can address the right instances (duplicate track ids need opaque ids).
#[derive(Clone, Debug)]
pub struct CloudCastState {
    pub queue_id: String,
    pub item_ids: Vec<String>,
    pub track_ids: Vec<u64>,
    pub repeat_mode: String,
    pub shuffled: bool,
}

pub fn new_state(device_http: reqwest::Client) -> TidalConnectStateRef {
    Arc::new(TidalConnectState {
        discovery: RwLock::new(DiscoveryEngine::new()),
        active_device: RwLock::new(None),
        client: Arc::new(TidalConnectClient::new()),
        linkplay: Arc::new(LinkPlayClient::new(device_http)),
        cast_host: RwLock::new(None),
        manifest_server: ManifestServer::new(),
        cast_status: RwLock::new(None),
        poller: RwLock::new(None),
        prefetch_stream: RwLock::new(None),
        last_natural_end: RwLock::new(None),
        last_cast_stop: RwLock::new(None),
        last_cast_activity: RwLock::new(Instant::now()),
        cloud_queue: RwLock::new(None),
        linkplay_capable: RwLock::new(std::collections::HashSet::new()),
    })
}

/// How long a selected receiver may sit without cast activity before Sone
/// lets go of it.
///
/// A selected receiver is not passive: every push Sone issues (including the
/// poller's jam/advance recovery) switches the amp to its network input, so an
/// idle-but-selected Sone fights the user for the amplifier. Real-world report
/// (2026-11-11): the PC kept flipping a WiiM Amp off HDMI ARC while a show was
/// playing, because a stale cast from the previous night kept the poller
/// advancing and re-pushing. Ten minutes is well past any track-to-track gap
/// and short enough that the amp stays put for a whole sitting.
pub const CAST_IDLE_RELEASE_S: u64 = 600;

/// Stamp cast activity. Called from user-facing cast commands (play, pause,
/// resume, stop, seek, volume, device select) and from the poller when the
/// receiver reports a real `play`. The poller's own recovery pushes must not
/// call this.
pub async fn touch_cast_activity(state: &TidalConnectState) {
    *state.last_cast_activity.write().await = Instant::now();
}

/// Idle window, overridable for tests and soak runs
/// (`SONE_CAST_IDLE_RELEASE_S`, seconds).
fn idle_release_window() -> std::time::Duration {
    std::env::var("SONE_CAST_IDLE_RELEASE_S")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|s| *s > 0)
        .map(std::time::Duration::from_secs)
        .unwrap_or(std::time::Duration::from_secs(CAST_IDLE_RELEASE_S))
}

/// Release the receiver once the cast path has been idle for the release
/// window, so Sone stops competing with the amp's own input selection.
///
/// Checks every 15 s. The release is a full hand-back: abort the poller, drop
/// the cast context, clear the selection and end the WS session. Clearing
/// `active_device` first is what makes the renderer's disconnect re-query fall
/// back to local (see AppInitializer); `client.disconnect()` then tells it to
/// re-query (it holds the app handle from `connect`).
pub fn spawn_cast_idle_watchdog(state: TidalConnectStateRef) {
    // `tauri::async_runtime::spawn`, not `tokio::spawn`: this is called from
    // `setup`, which is not guaranteed to run inside a Tokio task context.
    tauri::async_runtime::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(15));
        ticker.tick().await;
        loop {
            ticker.tick().await;
            let window = idle_release_window();
            if state.last_cast_activity.read().await.elapsed() < window {
                continue;
            }
            // A cast that is actually playing is not idle, even if the UI has
            // been quiet for longer than the window. Cloud-queue casts have
            // no LinkPlay poller to stamp `cast_status`, so the receiver's
            // WS play reports (client.ws_activity_ms) count too.
            let playing = state
                .cast_status
                .read()
                .await
                .as_ref()
                .map(|s| s.status == "play")
                .unwrap_or(false)
                || {
                    let last_ws = state.client.ws_activity_ms();
                    last_ws > 0
                        && std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_millis() as i64 - last_ws < window.as_millis() as i64)
                            .unwrap_or(false)
                };
            if playing {
                continue;
            }
            let name = {
                let guard = state.active_device.read().await;
                match guard.as_ref() {
                    Some(dev) => dev.name.clone(),
                    None => continue,
                }
            };
            // Re-check right before the hand-back: a play that started while
            // the checks above ran must win over the release.
            let idle = state.last_cast_activity.read().await.elapsed();
            if idle < window {
                continue;
            }
            let idle_s = idle.as_secs();
            teardown_cast(&state).await;
            *state.prefetch_stream.write().await = None;
            *state.active_device.write().await = None;
            state.client.disconnect().await;
            log::info!(
                "[cast-idle] released {} after {}s without cast activity; the receiver follows its own input again",
                name,
                idle_s
            );
        }
    });
}

/// Spawn (or replace) the 1 s receiver status poller. Emits:
/// - `tidal-connect:track-ended` on un-commanded play-to-stop transitions
/// - `tidal-connect:volume` (0.0-1.0) whenever the receiver reports `vol`
/// Idempotent: an existing poller is aborted first.
pub async fn ensure_cast_poller(
    app: tauri::AppHandle,
    state_ref: &TidalConnectStateRef,
) {
    // Abort any previous poller. `let`-then-`if let` on purpose: an `if let
    // Some(old) = guard.take()` scrutinee keeps the lock guard alive for the
    // whole block, and this exact temporary-lifetime pattern is the known
    // self-deadlock shape in this module (see stop_playback's cast_host fix).
    // Bound the take: this path runs inside the user-facing play command, so
    // a pathological lock holder must fail the cast instead of freezing it.
    let old = match tokio::time::timeout(
        std::time::Duration::from_secs(1),
        state_ref.poller.write(),
    ).await {
        Err(_) => {
            log::error!("[cast-poller] poller write lock not granted within 1s; proceeding without abort");
            None
        }
        Ok(mut guard) => guard.take(),
    };
    if let Some(old) = old {
        old.abort();
    }
    let app = app.clone();
    let state_ref = Arc::clone(state_ref);
    let cast_ref = Arc::clone(&state_ref);
    let handle = tokio::spawn(async move {
        // Rate-limits poll-failure logs: the receiver occasionally returns
        // empty responses for stretches; log the first failure, then only
        // one line every 30 consecutive failures.
        let mut consecutive_failures: u32 = 0;
        let mut poll_interval = std::time::Duration::from_secs(1);
        loop {
            tokio::time::sleep(poll_interval).await;
            let Some(host) = cast_ref.cast_host.read().await.clone() else {
                break;
            };
            let outcome = match cast_ref.linkplay.poll(&host, &cast_ref.cast_status).await {
                Ok(res) => {
                    consecutive_failures = 0;
                    res
                }
                Err(e) => {
                    consecutive_failures = consecutive_failures.saturating_add(1);
                    if consecutive_failures == 1 || consecutive_failures % 30 == 0 {
                        log::debug!(
                            "[cast-poller] status poll failed x{} on {}: {}",
                            consecutive_failures,
                            host,
                            e
                        );
                    }
                    poll_interval = std::time::Duration::from_secs(1);
                    continue;
                }
            };
            let raw = outcome.raw;
            poll_interval = if raw.status == "pause" {
                std::time::Duration::from_secs(2)
            } else {
                std::time::Duration::from_secs(1)
            };
            // Real audio is cast activity, so the idle watchdog never releases
            // a receiver that is genuinely playing an album. A transient
            // "play" from a receiver that is really on another input does not
            // keep the cast alive: the 10-minute window needs sustained play.
            if raw.status == "play" {
                touch_cast_activity(&cast_ref).await;
            }
            if let Some(vol) = outcome.volume {
                use tauri::Emitter;
                let normalized = (vol as f64 / 100.0).clamp(0.0, 1.0);
                let _ = app.emit("tidal-connect:volume", normalized);
            }
            if let Some(index) = outcome.advanced {
                let advance_info = {
                    let mut guard = cast_ref.cast_status.write().await;
                    if let Some(s) = guard.as_mut() {
                        let track_id = s.queue.get(index).copied();
                        let stream_info = s.queue_streams.get(index).cloned();
                        if index < s.queue_entries.len() {
                            let rem_entries = s.queue_entries[index..].to_vec();
                            let rem_ids = s.queue[index..].to_vec();
                            let rem_streams = s.queue_streams[index..].to_vec();
                            let rem_titles = if index < s.queue_titles.len() {
                                s.queue_titles[index..].to_vec()
                            } else {
                                Vec::new()
                            };
                            let new_title = rem_titles.first().cloned().unwrap_or_else(|| {
                                format!("track-{}", track_id.unwrap_or(0))
                            });
                            s.queue = rem_ids;
                            s.queue_entries = rem_entries.clone();
                            s.queue_streams = rem_streams;
                            s.queue_titles = rem_titles.clone();
                            s.queue_index = 0;
                            s.queue_entry_anchor_ms = 0.0;
                            s.queue_entry_anchor_at = Some(Instant::now());
                            s.pos_ms = 0.0;
                            s.manifest_xml = s
                                .queue_entries
                                .first()
                                .and_then(|e| e.manifest())
                                .map(|xml| xml.to_string());
                            Some((track_id, stream_info, new_title, rem_entries))
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                };

                if let Some((Some(track_id), stream_info, new_title, entries)) = advance_info {
                    log::info!(
                        "[cast-poller] native playlist advance to track {} ({}); updating receiver metadata",
                        track_id,
                        new_title
                    );
                    let encoded_name = encode_display_name(&new_title);
                    match cast_ref
                        .manifest_server
                        .set_queue(&encoded_name, entries)
                        .await
                    {
                        Ok(new_url) => {
                            if let Err(e) = cast_ref.linkplay.push_play(&host, &new_url).await {
                                log::warn!("[cast-poller] advance title push failed: {}", e);
                            } else if let Ok(mut guard) = cast_ref.cast_status.try_write() {
                                if let Some(s) = guard.as_mut() {
                                    // Re-arm exactly like `push_url` does: the
                                    // push replaces the receiver's source, so
                                    // it is a NEW unconfirmed push, not a
                                    // confirmed play. Declaring it confirmed
                                    // here disarmed the jam watchdog, leaving
                                    // a wedged advance with no recovery at all.
                                    s.cast_url = Some(new_url);
                                    s.pushed_at = Instant::now();
                                    s.play_confirmed = false;
                                    s.repushes = 0;
                                    s.status = "load".into();
                                    s.anchor_at = None;
                                    s.queue_entry_totlen_ms = 0;
                                }
                            }
                        }
                        Err(e) => log::warn!("[cast-poller] advance playlist creation failed: {}", e),
                    }

                    use tauri::Emitter;
                    let _ = app.emit(
                        "tidal-connect:track-advanced",
                        CastAdvance {
                            index,
                            track_id,
                            stream_info,
                        },
                    );
                }
            }
            if let Some(target_ms) = outcome.seek_recovery_ms {
                let position_secs = (target_ms / 1000.0).max(0.0);
                log::info!(
                    "[cast-poller] receiver mid-stream stop detected at {:.1}s (receiver-side seek); initiating recovery push",
                    position_secs
                );
                let (manifest_xml, cast_url, orig_len_ms, cast_queue, titles) = {
                    let slot = cast_ref.cast_status.read().await;
                    let s = slot.as_ref();
                    (
                        s.and_then(|x| x.manifest_xml.clone()),
                        s.and_then(|x| x.cast_url.clone()),
                        s.map(|x| {
                            if x.orig_totlen_ms > 0 {
                                x.orig_totlen_ms
                            } else {
                                x.totlen_ms
                            }
                        })
                        .unwrap_or(0),
                        s.filter(|x| x.is_queue()).map(|x| {
                            (
                                x.queue.clone(),
                                x.queue_entries.clone(),
                                x.queue_streams.clone(),
                                x.queue_index,
                            )
                        }),
                        s.map(|x| x.queue_titles.clone()).unwrap_or_default(),
                    )
                };
                if let (Some(xml), Some(base_url)) = (manifest_xml.as_ref(), cast_url.as_ref()) {
                    let queue_cast = cast_queue.is_some();
                    let trimmed = crate::tidal_connect::manifest_server::trim_mpd(xml, position_secs);
                    if trimmed.is_none() {
                        // The one failure mode that used to be invisible: a
                        // manifest without a usable SegmentTimeline, or a
                        // target past the end, leaves the receiver stopped
                        // with nothing in the log to say why.
                        log::warn!(
                            "[cast-poller] seek recovery could not trim the manifest at {:.1}s; receiver left stopped",
                            position_secs
                        );
                    }
                    if let Some((trimmed_xml, _)) = trimmed {
                        let _ = cast_ref.manifest_server.ensure_started(&host).await;
                        let mut rebuilt_queue = None;
                        let seek_url = match cast_queue.as_ref() {
                            Some((ids, entries, streams, index)) => {
                                let idx = *index;
                                if idx < entries.len() {
                                    let mut all = Vec::with_capacity(entries.len() - idx);
                                    all.push(crate::tidal_connect::manifest_server::QueueEntry::Manifest(
                                        trimmed_xml.clone(),
                                    ));
                                    all.extend(entries[idx + 1..].iter().cloned());
                                    let remaining_titles = if idx < titles.len() {
                                        titles[idx..].to_vec()
                                    } else {
                                        Vec::new()
                                    };
                                    let head_title = remaining_titles.first().cloned().unwrap_or_else(|| {
                                        base_url
                                            .rsplit('/')
                                            .next()
                                            .unwrap_or("track")
                                            .replace(".m3u8", "")
                                    });
                                    let stem = encode_display_name(&head_title);
                                    let name = format!("{}-s{}", stem, position_secs as u64);
                                    match cast_ref
                                        .manifest_server
                                        .set_queue(&name, all.clone())
                                        .await
                                    {
                                        Ok(url) => {
                                            rebuilt_queue = Some((
                                                all,
                                                ids[idx..].to_vec(),
                                                streams[idx..].to_vec(),
                                                remaining_titles,
                                            ));
                                            Some(url)
                                        }
                                        Err(e) => {
                                            log::warn!("[cast-poller] seek recovery set_queue failed: {}", e);
                                            None
                                        }
                                    }
                                } else {
                                    None
                                }
                            }
                            None => {
                                let stem = base_url.strip_suffix(".mpd").unwrap_or(base_url.as_str());
                                let seek_url = format!("{}-s{}.mpd", stem, position_secs as u64);
                                if let Err(e) = cast_ref.manifest_server.set(&trimmed_xml).await {
                                    log::warn!("[cast-poller] seek recovery set manifest failed: {}", e);
                                    None
                                } else {
                                    Some(seek_url)
                                }
                            }
                        };
                        if let Some(seek_url) = seek_url {
                            // A recovery may be starting from "pause" (a
                            // companion-app seek can pause the engine), so stop
                            // explicitly first; the settle below is not
                            // negotiable either way (2026-10-24).
                            if let Err(e) = cast_ref
                                .linkplay
                                .stop_verified(&host, &cast_ref.cast_status)
                                .await
                            {
                                log::debug!(
                                    "[cast-poller] seek recovery pre-push stop not accepted: {}",
                                    e
                                );
                            }
                            tokio::time::sleep(std::time::Duration::from_secs_f64(
                                SETTLE_BEFORE_PUSH_S,
                            ))
                            .await;
                            if let Ok(()) = cast_ref
                                .linkplay
                                .push_url(&host, &seek_url, &cast_ref.cast_status)
                                .await
                            {
                                let mut slot = cast_ref.cast_status.write().await;
                                if let Some(cur) = slot.as_mut() {
                                    cur.manifest_xml = manifest_xml.clone();
                                    cur.start_offset_ms = target_ms;
                                    // `orig_totlen_ms` is the FULL track length
                                    // for a single cast; a playlist reports
                                    // per-entry lengths, which would poison it.
                                    if orig_len_ms > 0 && !queue_cast {
                                        cur.orig_totlen_ms = orig_len_ms;
                                    }
                                    if let Some((entries, ids, streams, q_titles)) = rebuilt_queue {
                                        cur.queue = ids;
                                        cur.queue_entries = entries;
                                        cur.queue_streams = streams;
                                        cur.queue_titles = q_titles;
                                        cur.queue_index = 0;
                                        cur.queue_entry_anchor_ms = 0.0;
                                        cur.queue_entry_anchor_at = Some(Instant::now());
                                        cur.queue_entry_totlen_ms = 0;
                                    }
                                }
                                log::info!(
                                    "[cast-poller] receiver seek recovered at {:.1}s",
                                    position_secs
                                );
                            }
                        }
                    }
                }
            }
            if outcome.track_ended {
                log::info!("[cast-poller] track ended on receiver {}", host);
                // Stamp the natural end: cast_status is dropped on this path
                // (the cast position is gone), so the fresh-stop jam rule in
                // play_tidal_track needs this timestamp to know the engine
                // JUST left the play state.
                *cast_ref.last_natural_end.write().await = Some(Instant::now());
                use tauri::Emitter;
                let _ = app.emit("tidal-connect:track-ended", ());
            }
            let _ = raw; // kept for future parity logging
            // Jam recovery: a push that never reaches play within the grace
            // window wedges the receiver (observed when a rapid skip pushes a
            // new URL while the previous one is still priming: the player
            // ends in "pause"/"load" with totlen=0 and stays there until an
            // operator pause/play unblocks it). One bounded re-push is enough
            // in practice. A "pause" with a loaded track is user intent, not
            // a jam, and never triggers this.
            const JAM_GRACE: std::time::Duration = std::time::Duration::from_secs(12);
            let jammed_url = cast_ref.cast_status.read().await.as_ref().and_then(|s| {
                if s.play_confirmed || s.repushes >= 1 {
                    return None;
                }
                let stale = s.pushed_at.elapsed() >= JAM_GRACE;
                let wedged = s.status == "load"
                    || s.status == "stop"
                    || (s.status == "pause" && s.totlen_ms == 0);
                if stale && wedged {
                    s.cast_url.clone()
                } else {
                    None
                }
            });
            if let Some(url) = jammed_url {
                log::info!(
                    "[cast-poller] push jammed (no play within {:?}); re-pushing",
                    JAM_GRACE
                );
                // Stop-first: a stuck engine ignores plain play commands, and
                // the 2026-10-24 wedges showed a stop before the re-push
                // clears the load pipeline (the same sequence every working
                // push runs). The stop settles asynchronously inside the
                // receiver: pushing immediately still jams, so wait the same
                // settle window the seek path uses.
                if let Err(e) = cast_ref.linkplay.expect_ok(&host, "setPlayerCmd%3Astop").await {
                    log::debug!("[cast-poller] jam-recovery stop not accepted: {}", e);
                }
                tokio::time::sleep(std::time::Duration::from_secs_f64(SETTLE_BEFORE_PUSH_S)).await;
                match cast_ref.linkplay.push_play(&host, &url).await {
                    Ok(()) => {
                        if let Ok(mut slot) = cast_ref.cast_status.try_write() {
                            if let Some(s) = slot.as_mut() {
                                s.repushes += 1;
                                s.pushed_at = Instant::now();
                                s.play_confirmed = false;
                                s.status = "load".into();
                                s.anchor_at = None;
                                // The re-push hands the playlist URL over
                                // again, so the receiver starts at entry 0.
                                s.queue_index = 0;
                                s.queue_entry_anchor_ms = 0.0;
                                s.queue_entry_anchor_at = None;
                                s.queue_entry_totlen_ms = 0;
                            }
                        }
                    }
                    Err(e) => {
                        log::warn!("[cast-poller] jam re-push failed: {}", e);
                    }
                }
            }
        }
    });
    // It logged nothing after the push in the 2026-10-22 wedges; whoever
    // stalls the function below (lock, spawn) is what wedged the play
    // command. Per-step INFO markers make the site obvious within one cast.
    let assign = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        state_ref.poller.write(),
    )
    .await;
    match assign {
        Err(_) => {
            log::error!("[cast-poller] poller assign timeout; cast events disabled (stall suspected)");
        }
        Ok(mut guard) => *guard = Some(handle),
    }
}

/// Stop distance: abort the poller and clear the cast context (local
/// selection / teardown).
pub async fn teardown_cast(state_ref: &TidalConnectStateRef) {
    // Same non-retaining guard pattern as `ensure_cast_poller`.
    let old = match tokio::time::timeout(
        std::time::Duration::from_secs(1),
        state_ref.poller.write(),
    ).await {
        Err(_) => {
            log::error!("[cast-poller] teardown: poller write lock not granted within 1s");
            None
        }
        Ok(mut guard) => guard.take(),
    };
    if let Some(old) = old {
        old.abort();
    }
    *state_ref.cast_host.write().await = None;
    *state_ref.cast_status.write().await = None;
    *state_ref.cloud_queue.write().await = None;
}
