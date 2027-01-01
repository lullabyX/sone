use serde::Deserialize;
use std::future::Future;
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use tauri::State;

use super::local::blocking;
use crate::discord::DiscordCommand;
use crate::local::{is_local_id, play};
use crate::mpris::MprisCommand;
use crate::tidal_api::{StreamInfo, TidalVideo, VideoStreamInfo};
use crate::AppState;
use crate::SoneError;

/// GStreamer's `volume` element panics above this.
const MAX_NORM_GAIN: f64 = 10.0;

/// Tidal-correct normalization: 0.8 * min(10^((rg + 4) / 20), 1 / peak)
pub fn compute_norm_gain(replay_gain: Option<f64>, peak_amplitude: Option<f64>) -> f64 {
    match replay_gain.filter(|rg| rg.is_finite()) {
        Some(rg) => {
            let pre_amp = 4.0;
            let linear = 10.0_f64.powf((rg + pre_amp) / 20.0);
            let peak = peak_amplitude
                .filter(|&p| p > 0.0 && p.is_finite())
                .unwrap_or(1.0);
            let sf = linear.min(1.0 / peak);
            (0.8 * sf).min(MAX_NORM_GAIN)
        }
        None => 1.0,
    }
}

/// Replay gain and peak for the playback context (album vs mixed queue).
pub fn select_replay_gain(
    stream_info: &StreamInfo,
    use_track_gain: bool,
) -> (Option<f64>, Option<f64>) {
    if use_track_gain {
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
    if is_local_id(track_id) {
        let library = state.local.clone();
        let normalize = state.volume_normalization.load(Ordering::Relaxed);
        return blocking(move || play::resolve(&library, track_id, use_track_gain, normalize))
            .await?;
    }

    // Try quality tiers from highest to lowest.
    // Without client_secret, skip Hi-Res (those credentials typically return
    // encrypted DASH streams that require Widevine). With a secret, the
    // confidential PKCE credentials may return unencrypted Hi-Res BTS streams.
    let stream_info = {
        let mut client = state.tidal_client.lock().await;
        let has_secret = !client.client_secret.is_empty();
        let ceiling = state.max_quality.lock().unwrap().clone();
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

    // Capture the actual served attributes for TIDAL play-reporting.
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
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD.encode(mpd.as_bytes());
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

    let (selected_rg, selected_peak) = select_replay_gain(&stream_info, use_track_gain);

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

    Ok((
        stream_info,
        uri,
        norm_gain,
        selected_rg.unwrap_or(f64::NAN),
        selected_peak.unwrap_or(f64::NAN),
        is_dash,
    ))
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

/// Overtakes every start before it. A stop does this too.
fn new_start(newest_start: &Mutex<u64>) -> u64 {
    let mut newest = newest_start.lock().unwrap();
    *newest += 1;
    *newest
}

/// Queues what `resolve` found, unless something newer has overtaken it by then: resolving can
/// take long, and the last start must win whatever the order they resolve in.
/// `queue` must not block.
async fn start_if_newest<R, Q>(
    newest_start: &Mutex<u64>,
    resolve: impl Future<Output = Result<R, SoneError>>,
    queue: impl FnOnce(&R) -> Result<Q, SoneError>,
) -> Result<(R, Q), SoneError> {
    let start = new_start(newest_start);
    let resolved = resolve.await?;
    let newest = newest_start.lock().unwrap();
    if *newest != start {
        return Err(SoneError::Superseded);
    }
    let queued = queue(&resolved)?;
    drop(newest);
    Ok((resolved, queued))
}

#[tauri::command(rename_all = "camelCase")]
pub async fn play_tidal_track(
    state: State<'_, AppState>,
    track_id: u64,
    use_track_gain: bool,
    start_secs: Option<f32>,
) -> Result<StreamInfo, SoneError> {
    let resolve = async {
        let resolved = resolve_play_uri(state.inner(), track_id, use_track_gain).await?;
        let (_, uri, .., is_dash) = &resolved;

        // Advisory only, and deliberately fail-open: `load_settings()` returns
        // `None` on a read, decrypt, UTF-8 or JSON failure, and the default has
        // `enabled: false`, so a corrupt settings file passes this check silently.
        // That is fine ONLY because the containment boundary is elsewhere — the
        // audio thread reads the settings the worker actually holds and refuses at
        // every pipeline build regardless of what happens here. Never treat this
        // as authoritative, and never drop the audio thread's refusals because
        // this exists.
        // A file touches no network, so no proxy setting can block it.
        if !crate::audio::is_local_uri(uri) {
            let proxy_settings = state.load_settings().unwrap_or_default().proxy;
            explain_block(&proxy_settings, &state.host_caps(), *is_dash)?;
        }
        Ok(resolved)
    };

    let queue = |(_, uri, norm_gain, rg, peak, _): &ResolvedStream| {
        // Store selected values for live toggle
        state
            .last_replay_gain
            .store(rg.to_bits(), Ordering::Relaxed);
        state
            .last_peak_amplitude
            .store(peak.to_bits(), Ordering::Relaxed);

        // Apply normalization gain BEFORE the song so the pipeline builds with
        // the correct current_norm_gain — prevents volume spike on track start.
        let player = &state.audio_player;
        player
            .set_normalization_gain(*norm_gain)
            .and_then(|()| player.queue_url(uri, start_secs))
            .map_err(SoneError::Audio)
    };

    let ((stream_info, ..), started) = start_if_newest(&state.newest_start, resolve, queue).await?;
    tokio::task::spawn_blocking(move || started.recv())
        .await
        .map_err(|e| SoneError::Audio(e.to_string()))?
        .unwrap_or_else(|_| Err("Audio thread dead".into()))
        .map_err(crate::audio::worker_error)?;

    // Save last played track
    if let Err(e) = state.update_settings(|s| s.last_track_id = Some(track_id)) {
        log::warn!("Failed to save the last played track: {e}");
    }

    Ok(stream_info)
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

    // Advisory only, same fail-open caveat as `play_tidal_track`: a corrupt
    // settings file makes this pass silently. The audio thread is the
    // boundary; it refuses at pipeline build with the settings it holds.
    // A file touches no network, so no proxy setting can block it.
    if !crate::audio::is_local_uri(&uri) {
        let proxy_settings = state.load_settings().unwrap_or_default().proxy;
        explain_block(&proxy_settings, &state.host_caps(), is_dash)?;
    }

    state
        .audio_player
        .set_next_track(uri, gain, track_id, qid, rg, peak, is_dash)
        .map_err(SoneError::Audio)?;
    Ok(info)
}

#[tauri::command]
pub fn clear_next_track(state: State<'_, AppState>) -> Result<(), SoneError> {
    state.audio_player.clear_next_track().map_err(SoneError::Audio)
}

/// Pure resolver: returns `StreamInfo` WITHOUT arming the gapless slot or
/// starting playback. Used by the frontend's rare track-advanced stash-miss
/// recovery to adopt an already-playing track. Must NOT call
/// `audio_player.set_next_track` / `queue_url`.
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
    let result = state.audio_player.pause().map_err(SoneError::Audio);
    state.tidal_reporter.on_pause().await;
    state.scrobble_manager.on_pause().await;
    result
}

#[tauri::command]
pub async fn resume_track(state: State<'_, AppState>) -> Result<(), SoneError> {
    log::debug!("[resume_track]");
    let result = state.audio_player.resume().map_err(SoneError::Audio);
    state.tidal_reporter.on_resume().await;
    state.scrobble_manager.on_resume().await;
    result
}

/// Tear down playback: stop the audio pipeline, clear the MPRIS/Discord
/// now-playing surfaces, and notify the scrobble manager. Shared by the
/// `stop_track` command and `logout`.
pub(crate) async fn stop_playback(state: &AppState) -> Result<(), SoneError> {
    // Before the stop, or a song still resolving would play after it.
    new_start(&state.newest_start);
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
pub fn set_volume(state: State<'_, AppState>, level: f32) -> Result<(), SoneError> {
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
pub fn update_mpris_metadata(
    state: State<'_, AppState>,
    metadata: Option<MprisMetadata>,
) -> Result<(), SoneError> {
    let Some(metadata) = metadata else {
        state.mpris.send(MprisCommand::ClearMetadata);
        return Ok(());
    };
    let (mpris, discord) = now_playing_commands(metadata, |id| state.local.cover_file_uri(id));
    state.mpris.send(mpris);
    state.discord.send(discord);
    Ok(())
}

/// What the desktop's media controls and Discord are told about the current song.
fn now_playing_commands(
    mut metadata: MprisMetadata,
    local_cover: impl FnOnce(u64) -> Option<String>,
) -> (MprisCommand, DiscordCommand) {
    let local = is_local_id(metadata.track_id);
    let art_url = if local {
        metadata.art_url.clear();
        metadata.url.clear();
        metadata.user_rating = None;
        local_cover(metadata.track_id).unwrap_or_default()
    } else {
        metadata.art_url.clone()
    };
    let mpris = MprisCommand::SetMetadata {
        track_id: metadata.track_id,
        title: metadata.title.clone(),
        artist: metadata.artist.clone(),
        album: metadata.album.clone(),
        art_url,
        duration_secs: metadata.duration_secs,
        url: Some(metadata.url.clone()).filter(|url| !url.is_empty()),
        album_artist: metadata.album_artist,
        track_number: metadata.track_number,
        disc_number: metadata.disc_number,
        content_created: metadata.content_created,
        user_rating: metadata.user_rating,
    };
    let discord = DiscordCommand::SetMetadata {
        title: metadata.title,
        artist: metadata.artist,
        album: metadata.album,
        art_url: metadata.art_url,
        duration_secs: metadata.duration_secs,
        url: metadata.url,
        quality_text: metadata.quality_text,
        local,
    };
    (mpris, discord)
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
    use super::{compute_norm_gain, now_playing_commands, quality_tiers, MprisMetadata};
    use crate::discord::DiscordCommand;
    use crate::local::LOCAL_ID_BASE;
    use crate::mpris::MprisCommand;
    use crate::SoneError;
    use gstreamer::prelude::ObjectExt;

    /// As the frontend sends it, for any song.
    fn metadata(track_id: u64) -> MprisMetadata {
        serde_json::from_value(serde_json::json!({
            "trackId": track_id,
            "title": "Song",
            "artist": "Artist",
            "album": "Album",
            "artUrl": "https://resources.tidal.com/images/cover/320x320.jpg",
            "durationSecs": 200.0,
            "url": format!("tidal://track/{track_id}"),
            "qualityText": "16-BIT 44.1KHZ FLAC",
            "albumArtist": "Artist",
            "trackNumber": 3,
            "discNumber": 1,
            "contentCreated": "2001-03-12",
            "userRating": 0.0,
        }))
        .unwrap()
    }

    #[test]
    fn an_online_song_goes_out_with_its_cover_link_and_rating() {
        let commands = now_playing_commands(metadata(123), |_| panic!("not a local song"));
        let (
            MprisCommand::SetMetadata {
                track_id: 123,
                art_url,
                url,
                user_rating,
                ..
            },
            DiscordCommand::SetMetadata {
                art_url: discord_art,
                url: discord_url,
                quality_text,
                local: false,
                ..
            },
        ) = commands
        else {
            panic!("wrong commands");
        };
        let cover = "https://resources.tidal.com/images/cover/320x320.jpg";
        assert_eq!((art_url.as_str(), discord_art.as_str()), (cover, cover));
        assert_eq!(url.as_deref(), Some("tidal://track/123"));
        assert_eq!(discord_url, "tidal://track/123");
        assert_eq!(user_rating, Some(0.0));
        assert_eq!(quality_text, "16-BIT 44.1KHZ FLAC");
    }

    #[test]
    fn a_local_song_goes_out_without_links() {
        for cover in [Some("file:///covers/ab-320.jpg"), None] {
            let commands = now_playing_commands(metadata(LOCAL_ID_BASE), |id| {
                assert_eq!(id, LOCAL_ID_BASE);
                cover.map(Into::into)
            });
            let (
                MprisCommand::SetMetadata {
                    title,
                    art_url,
                    url: None,
                    user_rating: None,
                    album_artist,
                    track_number: Some(3),
                    ..
                },
                DiscordCommand::SetMetadata {
                    art_url: discord_art,
                    url: discord_url,
                    local: true,
                    ..
                },
            ) = commands
            else {
                panic!("a link or a rating went out");
            };
            assert_eq!(title, "Song");
            assert_eq!(album_artist.as_deref(), Some("Artist"));
            assert_eq!(art_url, cover.unwrap_or_default());
            assert_eq!((discord_art.as_str(), discord_url.as_str()), ("", ""));
        }
    }

    #[test]
    fn usual_gains_are_unchanged() {
        let peaks = [None, Some(0.0), Some(0.25), Some(0.9886), Some(1.4)];
        for tenths in -300..=100 {
            let gain = f64::from(tenths) / 10.0;
            for peak in peaks {
                let limit = 1.0 / peak.filter(|p| *p > 0.0).unwrap_or(1.0);
                let before = 0.8 * 10.0_f64.powf((gain + 4.0) / 20.0).min(limit);
                assert_eq!(compute_norm_gain(Some(gain), peak), before);
            }
        }
        assert_eq!(compute_norm_gain(None, Some(0.5)), 1.0);
    }

    #[test]
    fn no_gain_is_more_than_the_volume_element_accepts() {
        assert_eq!(compute_norm_gain(Some(20.0), Some(0.05)), 10.0);
        assert_eq!(compute_norm_gain(Some(60.0), Some(0.0001)), 10.0);

        let values = [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::MAX,
            f64::MIN,
            f64::MIN_POSITIVE,
            -1.0,
            0.0,
            1e-9,
            60.0,
        ];
        gstreamer::init().unwrap();
        let volume = gstreamer::ElementFactory::make("volume").build().unwrap();
        for gain in values {
            for peak in values {
                let result = compute_norm_gain(Some(gain), Some(peak));
                assert!((0.0..=10.0).contains(&result), "{gain} {peak}: {result}");
                volume.set_property("volume", result);
            }
        }
    }

    #[test]
    fn a_gain_or_peak_that_is_no_number_counts_as_missing() {
        for broken in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(compute_norm_gain(Some(broken), Some(0.5)), 1.0);
            assert_eq!(
                compute_norm_gain(Some(3.0), Some(broken)),
                compute_norm_gain(Some(3.0), None)
            );
        }
    }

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
mod newest_start_tests {
    use super::*;
    use tokio::sync::oneshot;

    /// Stands in for the audio thread.
    #[derive(Default)]
    struct Player {
        newest_start: Mutex<u64>,
        gain_of: Mutex<&'static str>,
        queued: Mutex<Vec<&'static str>>,
    }

    impl Player {
        /// Starts a song that resolves once the sender is used. Runs until it waits for that.
        fn start<'a>(
            &'a self,
            song: &'static str,
        ) -> (
            oneshot::Sender<Result<(), SoneError>>,
            impl Future<Output = Result<(), SoneError>> + 'a,
        ) {
            let (resolve, resolved) = oneshot::channel::<Result<(), SoneError>>();
            let mut playing = Box::pin(async move {
                let resolved = async { resolved.await.unwrap().map(|()| song) };
                start_if_newest(&self.newest_start, resolved, |song: &&'static str| {
                    *self.gain_of.lock().unwrap() = song;
                    self.queued.lock().unwrap().push(song);
                    Ok(())
                })
                .await
                .map(|_| ())
            });
            let mut context = std::task::Context::from_waker(std::task::Waker::noop());
            assert!(playing.as_mut().poll(&mut context).is_pending());
            (resolve, playing)
        }

        fn queued(&self) -> Vec<&'static str> {
            self.queued.lock().unwrap().clone()
        }
    }

    fn assert_superseded(result: Result<(), SoneError>) {
        assert!(matches!(result, Err(SoneError::Superseded)), "{result:?}");
    }

    #[tokio::test]
    async fn the_last_start_wins_in_whatever_order_they_resolve() {
        for (older, newer) in [("slow local", "online"), ("slow online", "local")] {
            let player = Player::default();
            let (resolve_older, older) = player.start(older);
            let (resolve_newer, playing) = player.start(newer);
            resolve_newer.send(Ok(())).unwrap();
            playing.await.unwrap();
            resolve_older.send(Ok(())).unwrap();
            assert_superseded(older.await);
            assert_eq!(player.queued(), [newer]);
            assert_eq!(*player.gain_of.lock().unwrap(), newer);
        }
    }

    #[tokio::test]
    async fn an_overtaken_start_that_resolves_first_is_not_queued_either() {
        let player = Player::default();
        let (resolve_older, older) = player.start("older");
        let (resolve_newer, newer) = player.start("newer");
        resolve_older.send(Ok(())).unwrap();
        assert_superseded(older.await);
        resolve_newer.send(Ok(())).unwrap();
        newer.await.unwrap();
        assert_eq!(player.queued(), ["newer"]);
    }

    #[tokio::test]
    async fn a_stop_cancels_a_start_but_not_the_next_one() {
        let player = Player::default();
        let (resolve, starting) = player.start("starting");
        new_start(&player.newest_start);
        resolve.send(Ok(())).unwrap();
        assert_superseded(starting.await);

        let (resolve, next) = player.start("next");
        resolve.send(Ok(())).unwrap();
        next.await.unwrap();
        assert_eq!(player.queued(), ["next"]);
    }

    #[tokio::test]
    async fn a_song_that_cannot_be_resolved_keeps_its_own_error() {
        let player = Player::default();
        let (resolve, starting) = player.start("gone");
        let gone = crate::commands::local::not_found("gone");
        resolve.send(Err(gone)).unwrap();
        let error = starting.await.unwrap_err();
        assert!(error.is_terminal_unplayable(), "{error}");
        assert!(player.queued().is_empty());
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
