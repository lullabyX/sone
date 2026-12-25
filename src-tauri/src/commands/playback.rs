use serde::Deserialize;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Emitter, State};

use crate::cast::rules::{
    needs_downgrade, same_run, shows_album_title, stream_format, stream_run, ReceiverKind, RunKey,
    TrackMeta,
};
use crate::cast::session::{restart_payload, CastSession};
use crate::cast::tap::StreamStart;
use crate::tidal_api::{StreamInfo, TidalVideo, VideoStreamInfo};
use crate::AppState;
use crate::SoneError;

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

/// Runs the quality cascade from `ceiling` down and returns the first stream
/// served.
async fn fetch_stream_info(
    state: &AppState,
    track_id: u64,
    ceiling: &str,
) -> Result<StreamInfo, SoneError> {
    // Try quality tiers from highest to lowest.
    // Without client_secret, skip Hi-Res (those credentials typically return
    // encrypted DASH streams that require Widevine). With a secret, the
    // confidential PKCE credentials may return unencrypted Hi-Res BTS streams.
    let mut client = state.tidal_client.lock().await;
    let has_secret = !client.client_secret.is_empty();
    let tiers = quality_tiers(ceiling, has_secret);

    let mut last_err: Option<SoneError> = None;
    for &tier in &tiers {
        match client.get_stream_url(track_id, tier).await {
            Ok(info) => return Ok(info),
            Err(e) if e.is_network() => return Err(e),
            // A rate-limit or a terminal-unplayable answer will not change
            // at a lower tier — over-requesting quality returns 200 with a
            // downgraded audioQuality, never an error. Walking the rest of
            // the cascade only multiplies the request count by 4.
            Err(e) if e.is_rate_limited() || e.is_terminal_unplayable() => return Err(e),
            Err(e) => last_err = Some(e),
        }
    }
    // `quality_tiers` always yields at least "HIGH", so the loop runs
    // at least once and `last_err` is set on total failure.
    Err(last_err.expect("quality_tiers always yields HIGH"))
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
    let ceiling = state.max_quality.lock().unwrap().clone();
    let mut stream_info = fetch_stream_info(state, track_id, &ceiling).await?;
    // Cast devices play up to 96 kHz; a lower rate is fetched, never resampled.
    if state.cast.is_casting() && needs_downgrade(&stream_info) {
        let original_rate = stream_info.sample_rate;
        stream_info = fetch_stream_info(state, track_id, "LOSSLESS").await?;
        stream_info.cast_downgraded_from = original_rate;
    }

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

#[derive(Debug, PartialEq, Eq)]
enum SeekRoute {
    Local,
    /// The device plays a stream that cannot seek: start a new one there.
    Restart,
}

fn cast_route_seek(casting: bool) -> SeekRoute {
    if casting {
        SeekRoute::Restart
    } else {
        SeekRoute::Local
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ResumeRoute {
    Local,
    Device,
    /// The device dropped the paused stream: start a new one at the position.
    Restart,
}

/// Casting, the local pipeline ends with the encoder, long before the device;
/// with no pipeline at all there is nothing to resume.
fn cast_track_finished(device_finished: bool, has_pipeline: bool) -> bool {
    device_finished || !has_pipeline
}

fn cast_route_resume(casting: bool, stream_open: bool) -> ResumeRoute {
    match (casting, stream_open) {
        (false, _) => ResumeRoute::Local,
        (true, true) => ResumeRoute::Device,
        (true, false) => ResumeRoute::Restart,
    }
}

/// Casting, only a track of the playing run joins the stream gaplessly; any
/// other starts its own stream when the current one ends.
fn should_arm_next(
    casting: bool,
    run: Option<&RunKey>,
    next: &RunKey,
    receiver: ReceiverKind,
) -> bool {
    !casting || run.is_some_and(|run| same_run(run, next, receiver))
}

#[derive(Debug, PartialEq, Eq)]
enum ClearRoute {
    Post,
    /// Wait for the audio worker, then check the device's pending track.
    SettleThenCheck,
}

fn cast_route_clear(casting: bool) -> ClearRoute {
    if casting {
        ClearRoute::SettleThenCheck
    } else {
        ClearRoute::Post
    }
}

#[derive(Debug, PartialEq, Eq)]
enum NextAction {
    Arm,
    Clear,
    /// The encoder already crossed into the requested track: arming it again
    /// would play it twice.
    AlreadyInStream,
}

fn next_track_action(arm: bool, pending: Option<u64>, requested: u64) -> NextAction {
    if pending == Some(requested) {
        NextAction::AlreadyInStream
    } else if arm {
        NextAction::Arm
    } else {
        NextAction::Clear
    }
}

/// The encoder crossed into the requested track while the arm was on its way
/// to the audio worker, so the slot may hold it a second time.
fn undo_arm(action: &NextAction, pending_after: Option<u64>, requested: u64) -> bool {
    *action == NextAction::Arm && pending_after == Some(requested)
}

/// The encoder already crossed into `pending`, which the device has not
/// reached: a different next track means that stream carries the wrong one.
fn needs_restart_for_next(pending: Option<u64>, requested: Option<u64>) -> bool {
    pending.is_some_and(|id| requested != Some(id))
}

fn remembered_album(state: &AppState, track_id: u64) -> Option<u64> {
    state
        .cast
        .meta
        .lock()
        .unwrap()
        .get(&track_id)
        .and_then(|meta| meta.album_id)
}

/// `track_id` is the track the position belongs to; `None` means the current one.
fn request_cast_restart(app: &AppHandle, position_secs: f64, track_id: Option<u64>) {
    log::debug!("[cast] restarting the stream at {position_secs:.1}s");
    if let Err(e) = app.emit("cast-restart", restart_payload(position_secs, track_id)) {
        log::warn!("[cast] emitting cast-restart failed: {e}");
    }
}

/// The local pipeline that encodes the cast stream.
pub(crate) trait CastFeed {
    fn pause(&self) -> Result<(), String>;
    fn resume(&self) -> Result<(), String>;
}

impl CastFeed for crate::audio::AudioPlayer {
    fn pause(&self) -> Result<(), String> {
        crate::audio::AudioPlayer::pause(self)
    }
    fn resume(&self) -> Result<(), String> {
        crate::audio::AudioPlayer::resume(self)
    }
}

/// A pause or play made on the cast device: the pipeline feeding the stream
/// follows it, or a play there runs dry once the encoder's lead is used up.
/// Nothing goes back to the device.
pub(crate) fn follow_device_pause(feed: &dyn CastFeed, paused: bool) -> Result<(), String> {
    if paused {
        feed.pause()
    } else {
        feed.resume()
    }
}

/// Where the listener is, restarted there.
fn restart_at_listener(app: &AppHandle, session: &CastSession) {
    let (track_id, position_secs) = session.listener();
    request_cast_restart(app, position_secs, track_id);
}

/// A queue edit after the encoder crossed into a track the device has not
/// reached: unless that track stays next, the stream restarts at the device's
/// position so the device never plays it.
fn restart_if_next_changed(state: &AppState, app: &AppHandle, requested: Option<u64>) {
    if let Some(session) = state.cast.session() {
        if needs_restart_for_next(session.pending_boundary_track(), requested) {
            restart_at_listener(app, &session);
        }
    }
}

#[tauri::command(rename_all = "camelCase")]
pub async fn play_tidal_track(
    state: State<'_, AppState>,
    track_id: u64,
    use_track_gain: bool,
    start_secs: Option<f32>,
    meta: Option<TrackMeta>,
    next_album_id: Option<u64>,
) -> Result<StreamInfo, SoneError> {
    if let Some(meta) = meta {
        state.cast.remember_meta(meta);
    }
    let (stream_info, uri, norm_gain, rg, peak, is_dash) =
        resolve_play_uri(state.inner(), track_id, use_track_gain).await?;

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

    let cast = state.cast.session().map(|session| {
        let format = stream_format(&stream_info);
        let album_id = remembered_album(state.inner(), track_id);
        let gapless = state.gapless.load(Ordering::Relaxed) && crate::audio::gapless_supported();
        let album_title = shows_album_title(session.receiver(), gapless, album_id, next_album_id);
        session.set_album_titles(album_title);
        *state.cast.run.lock().unwrap() = Some(stream_run(
            session.receiver(),
            format,
            album_id,
            album_title,
        ));
        StreamStart {
            format,
            start_secs: f64::from(start_secs.unwrap_or(0.0)),
            track_id,
        }
    });

    // Apply normalization gain BEFORE play_url so the pipeline builds with
    // the correct current_norm_gain — prevents volume spike on track start.
    let player = state.audio_player.clone();
    tokio::task::spawn_blocking(move || {
        player.set_normalization_gain(norm_gain)?;
        player.play_url(&uri, start_secs, cast, track_id)
    })
        .await
        .map_err(|e| SoneError::Audio(e.to_string()))?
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
    app: AppHandle,
    track_id: u64,
    qid: String,
    use_track_gain: bool,
    meta: Option<TrackMeta>,
) -> Result<StreamInfo, SoneError> {
    if let Some(meta) = meta {
        state.cast.remember_meta(meta);
    }
    let (info, uri, gain, rg, peak, is_dash) =
        resolve_play_uri(state.inner(), track_id, use_track_gain).await?;

    // Advisory only, same fail-open caveat as `play_tidal_track`: a corrupt
    // settings file makes this pass silently. The audio thread is the
    // boundary; it refuses at pipeline build with the settings it holds.
    let proxy_settings = state.load_settings().unwrap_or_default().proxy;
    explain_block(&proxy_settings, &state.host_caps(), is_dash)?;

    let session = state.cast.session();
    let next = RunKey {
        format: stream_format(&info),
        album_id: remembered_album(state.inner(), track_id),
    };
    let run = state.cast.run.lock().unwrap().clone();
    let arm = should_arm_next(
        session.is_some(),
        run.as_ref(),
        &next,
        session
            .as_ref()
            .map_or(ReceiverKind::Sone, |s| s.receiver()),
    );
    let pending = session.as_ref().and_then(|s| s.pending_boundary_track());
    let action = next_track_action(arm, pending, track_id);
    // Outside the run the slot stays empty: the stream ends, and the
    // `track-finished` that follows starts the next track on a stream of its own.
    let mut result = match action {
        NextAction::AlreadyInStream => return Ok(info),
        NextAction::Arm => state
            .audio_player
            .set_next_track(uri, gain, track_id, qid, rg, peak, is_dash),
        NextAction::Clear => state.audio_player.clear_next_track_settled(),
    };
    // After the audio thread took the edit, so an advance it made first is seen.
    let pending_after = session.as_ref().and_then(|s| s.pending_boundary_track());
    if undo_arm(&action, pending_after, track_id) {
        result = result.and(state.audio_player.clear_next_track_settled());
    }
    restart_if_next_changed(state.inner(), &app, Some(track_id));
    result.map_err(SoneError::Audio)?;
    Ok(info)
}

#[tauri::command]
pub async fn clear_next_track(state: State<'_, AppState>, app: AppHandle) -> Result<(), SoneError> {
    match cast_route_clear(state.cast.is_casting()) {
        ClearRoute::Post => state
            .audio_player
            .clear_next_track()
            .map_err(SoneError::Audio),
        ClearRoute::SettleThenCheck => {
            // Off the main thread: this waits for the audio worker.
            let player = state.audio_player.clone();
            let result = tokio::task::spawn_blocking(move || player.clear_next_track_settled())
                .await
                .map_err(|e| SoneError::Audio(e.to_string()))
                .and_then(|r| r.map_err(SoneError::Audio));
            restart_if_next_changed(state.inner(), &app, None);
            result
        }
    }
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
    let result = state.audio_player.pause().map_err(SoneError::Audio);
    if let Some(session) = state.cast.session() {
        session.pause();
    }
    state.tidal_reporter.on_pause().await;
    state.scrobble_manager.on_pause().await;
    result
}

#[tauri::command]
pub async fn resume_track(state: State<'_, AppState>, app: AppHandle) -> Result<(), SoneError> {
    log::debug!("[resume_track]");
    let session = state.cast.session();
    let stream_open = session.as_ref().is_some_and(|s| s.stream_open());
    let result = match (cast_route_resume(session.is_some(), stream_open), &session) {
        (ResumeRoute::Restart, Some(session)) => {
            restart_at_listener(&app, session);
            Ok(())
        }
        (ResumeRoute::Device, Some(session)) => {
            let result = state.audio_player.resume().map_err(SoneError::Audio);
            session.play();
            result
        }
        _ => state.audio_player.resume().map_err(SoneError::Audio),
    };
    state.tidal_reporter.on_resume().await;
    state.scrobble_manager.on_resume().await;
    result
}

/// Tear down playback: stop the audio pipeline, clear the MPRIS/Discord
/// now-playing surfaces, and notify the scrobble manager. Shared by the
/// `stop_track` command and `logout`.
pub(crate) async fn stop_playback(state: &AppState) -> Result<(), SoneError> {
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
    // Casting, the slider is the device's volume; SONE's stays out of the stream.
    match state.cast.session() {
        Some(session) => session.set_volume(level),
        None => state
            .audio_player
            .set_volume(level)
            .map_err(SoneError::Audio)?,
    }

    #[cfg(target_os = "linux")]
    state.mpris.send(crate::mpris::MprisCommand::SetVolume {
        volume: level as f64,
    });

    // Not saved here: the frontend persists the volume and restores it on launch.
    Ok(())
}

/// Where the listener is. Casting, that is the device: the local pipeline
/// runs up to `MAX_LEAD_SECS` ahead of it.
pub(crate) async fn playback_position(state: &AppState) -> Result<f32, String> {
    if let Some(session) = state.cast.session() {
        return Ok(session.position_secs() as f32);
    }
    let player = state.audio_player.clone();
    tokio::task::spawn_blocking(move || player.get_position())
        .await
        .map_err(|e| e.to_string())?
}

// Off the main thread: a sync command runs there, and a wait on a stalled
// audio thread froze the whole window.
#[tauri::command]
pub async fn get_playback_position(state: State<'_, AppState>) -> Result<f32, SoneError> {
    playback_position(state.inner())
        .await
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
pub async fn seek_track(
    state: State<'_, AppState>,
    app: AppHandle,
    position_secs: f32,
) -> Result<(), SoneError> {
    log::debug!("[seek_track]: position_secs={:.1}", position_secs);
    let result = match cast_route_seek(state.cast.is_casting()) {
        SeekRoute::Restart => {
            request_cast_restart(&app, f64::from(position_secs), None);
            Ok(())
        }
        SeekRoute::Local => state
            .audio_player
            .seek(position_secs)
            .map_err(SoneError::Audio),
    };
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
    if let Some(session) = state.cast.session() {
        let has_pipeline = tokio::task::spawn_blocking(move || player.has_pipeline())
            .await
            .map_err(|e| SoneError::Audio(e.to_string()))?
            .map_err(SoneError::Audio)?;
        return Ok(cast_track_finished(session.finished(), has_pipeline));
    }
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
mod cast_routing_tests {
    use super::*;
    use crate::cast::rules::{ReceiverKind, RunKey, StreamFormat};
    use std::sync::Mutex;

    #[derive(Default)]
    struct Feed(Mutex<Vec<&'static str>>);

    impl CastFeed for Feed {
        fn pause(&self) -> Result<(), String> {
            self.0.lock().unwrap().push("pause");
            Ok(())
        }
        fn resume(&self) -> Result<(), String> {
            self.0.lock().unwrap().push("resume");
            Ok(())
        }
    }

    #[test]
    fn the_feeding_pipeline_follows_pause_and_play_on_the_device() {
        let feed = Feed::default();
        follow_device_pause(&feed, false).unwrap();
        follow_device_pause(&feed, true).unwrap();
        assert_eq!(*feed.0.lock().unwrap(), vec!["resume", "pause"]);
    }

    fn key(sample_rate: u32, album_id: Option<u64>) -> RunKey {
        RunKey {
            format: Some(StreamFormat {
                sample_rate,
                bit_depth: 24,
            }),
            album_id,
        }
    }

    #[test]
    fn seek_routes_to_restart_when_casting() {
        assert_eq!(cast_route_seek(false), SeekRoute::Local);
        assert_eq!(cast_route_seek(true), SeekRoute::Restart);
    }

    #[test]
    fn clear_settles_before_the_pending_check_when_casting() {
        assert_eq!(cast_route_clear(false), ClearRoute::Post);
        assert_eq!(cast_route_clear(true), ClearRoute::SettleThenCheck);
    }

    #[test]
    fn resume_restarts_when_stream_closed() {
        assert_eq!(cast_route_resume(false, false), ResumeRoute::Local);
        assert_eq!(cast_route_resume(false, true), ResumeRoute::Local);
        assert_eq!(cast_route_resume(true, true), ResumeRoute::Device);
        assert_eq!(cast_route_resume(true, false), ResumeRoute::Restart);
    }

    #[test]
    fn casting_without_a_pipeline_is_finished() {
        assert!(
            !cast_track_finished(false, true),
            "the encoder ended, the device still plays"
        );
        assert!(cast_track_finished(true, true));
        assert!(
            cast_track_finished(false, false),
            "stopped, or the play failed: nothing to resume"
        );
    }

    #[test]
    fn arms_locally_always() {
        let next = key(96_000, Some(2));
        assert!(should_arm_next(false, None, &next, ReceiverKind::Sone));
        assert!(should_arm_next(
            false,
            Some(&key(44_100, Some(1))),
            &next,
            ReceiverKind::Default
        ));
    }

    const SONE: ReceiverKind = ReceiverKind::Sone;
    const DEFAULT: ReceiverKind = ReceiverKind::Default;

    fn arms_casting(run: Option<&RunKey>, next: RunKey, receiver: ReceiverKind) -> bool {
        should_arm_next(true, run, &next, receiver)
    }

    #[test]
    fn arms_same_run_when_casting() {
        let run = key(44_100, Some(1));
        assert!(arms_casting(Some(&run), key(44_100, Some(2)), SONE));
        assert!(arms_casting(Some(&run), key(44_100, Some(1)), DEFAULT));
    }

    #[test]
    fn skips_other_format_when_casting() {
        let run = key(44_100, Some(1));
        assert!(!arms_casting(Some(&run), key(48_000, Some(1)), SONE));
        assert!(!arms_casting(Some(&run), key(44_100, Some(2)), DEFAULT));
        assert!(!arms_casting(None, key(44_100, Some(1)), SONE));
    }

    #[test]
    fn restart_when_pending_differs() {
        assert!(needs_restart_for_next(Some(5), Some(6)));
        assert!(needs_restart_for_next(Some(5), None));
    }

    #[test]
    fn same_pending_track_is_neither_armed_nor_restarted() {
        let in_stream = NextAction::AlreadyInStream;
        assert_eq!(next_track_action(true, Some(5), 5), in_stream);
        assert_eq!(next_track_action(false, Some(5), 5), in_stream);
        assert!(!needs_restart_for_next(Some(5), Some(5)));
    }

    #[test]
    fn other_pending_track_arms_or_clears_by_run() {
        assert_eq!(next_track_action(true, Some(5), 6), NextAction::Arm);
        assert_eq!(next_track_action(false, Some(5), 6), NextAction::Clear);
        assert_eq!(next_track_action(true, None, 6), NextAction::Arm);
        assert_eq!(next_track_action(false, None, 6), NextAction::Clear);
    }

    #[test]
    fn arm_undone_when_the_encoder_crossed_into_it_meanwhile() {
        assert!(undo_arm(&NextAction::Arm, Some(6), 6));
        assert!(!undo_arm(&NextAction::Arm, Some(5), 6));
        assert!(!undo_arm(&NextAction::Arm, None, 6));
        assert!(!undo_arm(&NextAction::Clear, Some(6), 6));
    }

    #[test]
    fn no_restart_when_same_or_none() {
        assert!(!needs_restart_for_next(Some(5), Some(5)));
        assert!(!needs_restart_for_next(None, Some(6)));
        assert!(!needs_restart_for_next(None, None));
    }

    #[test]
    fn stream_info_downgrade_field_serializes_camel_case() {
        let mut info: StreamInfo =
            serde_json::from_value(serde_json::json!({"url": "http://example/stream"})).unwrap();
        assert_eq!(info.cast_downgraded_from, None);
        info.cast_downgraded_from = Some(192_000);
        let value = serde_json::to_value(&info).unwrap();
        assert_eq!(value["castDowngradedFrom"], 192_000);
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
