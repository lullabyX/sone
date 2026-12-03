pub mod details;
pub mod lastfm;
pub mod librefm;
pub mod listenbrainz;
pub mod musicbrainz;
pub mod queue;

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tauri::Emitter;
use tokio::sync::{Mutex, RwLock};

use crate::crypto::Crypto;
use crate::signal_path::SignalPath;

use details::{ListenDetails, StreamFacts};

/// Reads the signal path as it stands now, after asking the sound server what
/// it does with SONE's stream. Runs blocking shell-outs, so it is called only
/// on a blocking thread and only for a provider that wants playback details.
pub type SignalProbe = Arc<dyn Fn() -> SignalPath + Send + Sync>;

/// How long after a track starts the engine is asked what it decoded and
/// where it plays, by when the sound has reached the device.
const PROBE_DELAY: Duration = Duration::from_secs(2);
/// How many resolved streams are kept for the tracks about to start.
const STREAMS_KEPT: usize = 16;

// ---------------------------------------------------------------------------
// Data types
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ScrobbleTrack {
    pub artist: String,
    pub track: String,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub album_artist: Option<String>,
    pub duration_secs: u32,
    #[serde(default)]
    pub track_number: Option<u32>,
    pub timestamp: i64,
    pub chosen_by_user: bool,
    #[serde(default)]
    pub isrc: Option<String>,
    #[serde(default)]
    pub track_id: Option<u64>,
    #[serde(default)]
    pub recording_mbid: Option<String>,
    /// Single primary artist for Audioscrobbler providers (Last.fm/Libre.fm).
    /// Empty for pre-upgrade queued entries — providers fall back to `artist`.
    #[serde(default)]
    pub artist_primary: String,
    /// MusicBrainz Artist IDs for ListenBrainz, from an artist-corroborated
    /// MusicBrainz match only. Empty when the match was not corroborated.
    #[serde(default)]
    pub artist_mbids: Vec<String>,
    /// The album's cover on TIDAL, offered to a Tapedeck that has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
    /// What only SONE knows about the listen: the stream, the device and the
    /// queue. Sent only to a provider whose user turned playback details on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<ListenDetails>,
}

impl ScrobbleTrack {
    /// The single artist to scrobble (Audioscrobbler) or match on (MusicBrainz):
    /// the primary artist, falling back to the combined `artist` string for
    /// pre-upgrade queue entries whose `artist_primary` is empty.
    pub fn scrobble_artist(&self) -> &str {
        if self.artist_primary.is_empty() {
            &self.artist
        } else {
            &self.artist_primary
        }
    }
}

#[derive(Serialize, Clone)]
pub struct ProviderStatus {
    pub name: String,
    pub connected: bool,
    pub username: Option<String>,
    /// The user's own server, `None` for the provider's public one.
    pub server: Option<String>,
    /// Whether each listen's playback details are sent.
    pub details: bool,
}

pub enum ScrobbleResult {
    Ok,
    AuthError(String),
    Retryable(String),
}

// ---------------------------------------------------------------------------
// Provider trait
// ---------------------------------------------------------------------------

#[async_trait]
pub trait ScrobbleProvider: Send + Sync {
    fn name(&self) -> &str;
    fn is_authenticated(&self) -> bool;
    fn max_batch_size(&self) -> usize;
    async fn username(&self) -> Option<String>;
    async fn now_playing(&self, track: &ScrobbleTrack) -> ScrobbleResult;
    async fn scrobble(&self, tracks: &[ScrobbleTrack]) -> ScrobbleResult;

    /// The user's own server, for a provider that can be pointed at one.
    fn server(&self) -> Option<String> {
        None
    }

    /// Whether the user asked for each listen's playback details to be sent.
    /// A provider that cannot carry them keeps the default.
    fn wants_details(&self) -> bool {
        false
    }

    /// Turns the playback details on or off. Returns whether the provider can
    /// carry them at all; one that cannot keeps the default and ignores it.
    fn set_details(&self, _enabled: bool) -> bool {
        false
    }

    /// Tells the provider where the current play stands after a pause, a
    /// resume or a seek, or once its sound is known. Only a provider that
    /// wants details hears it, and the default sends nothing.
    async fn playback(
        &self,
        _track: &ScrobbleTrack,
        _position_ms: u64,
        _paused: bool,
    ) -> ScrobbleResult {
        ScrobbleResult::Ok
    }
}

// ---------------------------------------------------------------------------
// Track playback state (private)
// ---------------------------------------------------------------------------

struct TrackPlayback {
    track: ScrobbleTrack,
    /// Tells this play apart from a later play of the same track.
    serial: u64,
    accumulated_secs: f64,
    last_resumed_at: Option<Instant>,
    /// Where in the track the play stood when `last_resumed_at` was last set,
    /// or where it is held while paused.
    playhead_secs: f64,
    scrobbled: bool,
}

/// Where a play stands, for the providers that want playback details.
#[derive(Clone)]
struct PlaybackPoint {
    track: ScrobbleTrack,
    position_ms: u64,
    paused: bool,
}

impl TrackPlayback {
    fn new(track: ScrobbleTrack, serial: u64) -> Self {
        Self {
            track,
            serial,
            accumulated_secs: 0.0,
            last_resumed_at: Some(Instant::now()),
            playhead_secs: 0.0,
            scrobbled: false,
        }
    }

    /// Seconds played since the last resume or seek.
    fn live(&self) -> f64 {
        self.last_resumed_at
            .map(|t| t.elapsed().as_secs_f64())
            .unwrap_or(0.0)
    }

    /// Where in the track the play stands now.
    fn position(&self) -> f64 {
        self.playhead_secs + self.live()
    }

    fn point(&self) -> PlaybackPoint {
        PlaybackPoint {
            track: self.track.clone(),
            position_ms: (self.position().max(0.0) * 1000.0) as u64,
            paused: self.last_resumed_at.is_none(),
        }
    }

    /// Total seconds of actual playback so far.
    fn elapsed(&self) -> f64 {
        let live = self
            .last_resumed_at
            .map(|t| t.elapsed().as_secs_f64())
            .unwrap_or(0.0);
        self.accumulated_secs + live
    }

    fn pause(&mut self) {
        if let Some(resumed) = self.last_resumed_at.take() {
            let live = resumed.elapsed().as_secs_f64();
            self.accumulated_secs += live;
            self.playhead_secs += live;
        }
    }

    fn resume(&mut self) {
        if self.last_resumed_at.is_none() {
            self.last_resumed_at = Some(Instant::now());
        }
    }

    /// After a seek, reset the live timer but keep accumulated time.
    /// If paused (last_resumed_at is None), stay paused. The playhead moves to
    /// `position` in seconds, or stays where it was when that is not known.
    fn on_seek(&mut self, position: Option<f64>) {
        let live = self.live();
        if let Some(resumed) = self.last_resumed_at.take() {
            self.accumulated_secs += resumed.elapsed().as_secs_f64();
            self.last_resumed_at = Some(Instant::now());
        }
        self.playhead_secs = position.unwrap_or(self.playhead_secs + live);
    }

    /// Meets the scrobble threshold:
    /// - track is longer than 30 seconds
    /// - listened to at least 50% of the track OR at least 4 minutes
    fn meets_threshold(&self) -> bool {
        if self.track.duration_secs <= 30 {
            return false;
        }
        let listened = self.elapsed();
        let half = self.track.duration_secs as f64 / 2.0;
        listened >= half || listened >= 240.0
    }
}

// ---------------------------------------------------------------------------
// ScrobbleManager
// ---------------------------------------------------------------------------

type Providers = Arc<RwLock<Vec<Box<dyn ScrobbleProvider>>>>;

/// Keeps the playback reports in the order they were made and drops one a
/// newer report already overtook, so a slow server never ends up showing a
/// pause after the resume that followed it.
#[derive(Default)]
struct Reports {
    latest: AtomicU64,
    gate: Mutex<()>,
}

pub struct ScrobbleManager {
    providers: Providers,
    queue: queue::ScrobbleQueue,
    current_track: Arc<Mutex<Option<TrackPlayback>>>,
    app_handle: tauri::AppHandle,
    mb_lookup: Arc<musicbrainz::MusicBrainzLookup>,
    /// This install's `machine_id` for the playback details.
    machine_id: String,
    /// What TIDAL said about the streams resolved lately, by track id, for the
    /// track that starts next.
    streams: std::sync::Mutex<HashMap<u64, (u64, StreamFacts)>>,
    /// Reads what the engine decoded and where it plays.
    probe: SignalProbe,
    serial: AtomicU64,
    reports: Arc<Reports>,
}

impl ScrobbleManager {
    pub fn new(
        app_handle: tauri::AppHandle,
        crypto: Arc<Crypto>,
        config_dir: &Path,
        http: crate::proxy_http::ProxiedHttp,
        probe: SignalProbe,
    ) -> Self {
        let queue_path = config_dir.join("scrobble_queue.bin");
        Self {
            providers: Arc::new(RwLock::new(Vec::new())),
            queue: queue::ScrobbleQueue::new(&queue_path, crypto),
            current_track: Arc::new(Mutex::new(None)),
            app_handle,
            mb_lookup: Arc::new(musicbrainz::MusicBrainzLookup::new(config_dir, http)),
            machine_id: details::machine_id(config_dir),
            streams: std::sync::Mutex::new(HashMap::new()),
            probe,
            serial: AtomicU64::new(0),
            reports: Arc::new(Reports::default()),
        }
    }

    /// Records what TIDAL said about a track's stream when it was resolved,
    /// for the listen once the track starts. Called from the stream resolver.
    pub fn note_stream_resolved(&self, track_id: u64, facts: StreamFacts) {
        let mut streams = self.streams.lock().unwrap();
        let order = self.serial.fetch_add(1, Ordering::Relaxed);
        streams.insert(track_id, (order, facts));
        if streams.len() > STREAMS_KEPT {
            if let Some(oldest) = streams
                .iter()
                .min_by_key(|(_, (order, _))| *order)
                .map(|(&id, _)| id)
            {
                streams.remove(&oldest);
            }
        }
    }

    /// What TIDAL said about the stream of `track_id`, if it was resolved lately.
    fn stream_of(&self, track_id: Option<u64>) -> Option<StreamFacts> {
        let id = track_id?;
        self.streams
            .lock()
            .unwrap()
            .get(&id)
            .map(|(_, facts)| facts.clone())
    }

    /// Turns the playback details on or off for a provider. Turned on during a
    /// play, the provider is told about that play once its sound is read.
    pub async fn set_details(&self, name: &str, enabled: bool) {
        {
            let providers = self.providers.read().await;
            let Some(provider) = providers.iter().find(|p| p.name() == name) else {
                return;
            };
            if !provider.set_details(enabled) {
                return;
            }
        }
        if !enabled {
            return;
        }
        let playing = self
            .current_track
            .lock()
            .await
            .as_ref()
            .map(|playback| (playback.serial, playback.track.track_id));
        if let Some((serial, track_id)) = playing {
            self.hear(serial, self.stream_of(track_id));
        }
    }

    /// Whether any connected provider wants playback details.
    async fn any_wants_details(&self) -> bool {
        self.providers
            .read()
            .await
            .iter()
            .any(|p| p.is_authenticated() && p.wants_details())
    }

    /// Sends `point` to the providers that want playback details, in the
    /// background and in the order the reports were made.
    fn report(&self, point: PlaybackPoint) {
        let providers = Arc::clone(&self.providers);
        let reports = Arc::clone(&self.reports);
        let app_handle = self.app_handle.clone();
        let mine = reports.latest.fetch_add(1, Ordering::SeqCst) + 1;
        tokio::spawn(async move {
            let _turn = reports.gate.lock().await;
            if reports.latest.load(Ordering::SeqCst) != mine {
                return;
            }
            tell_playback(&providers, &app_handle, &point).await;
        });
    }

    pub async fn add_provider(&self, provider: Box<dyn ScrobbleProvider>) {
        let mut providers = self.providers.write().await;
        // Remove existing provider with the same name
        let name = provider.name().to_string();
        providers.retain(|p| p.name() != name);
        providers.push(provider);
    }

    pub async fn remove_provider(&self, name: &str) {
        let mut providers = self.providers.write().await;
        providers.retain(|p| p.name() != name);
    }

    /// Remove all providers, clear the in-memory now-playing track, and wipe
    /// the retry queue. Used on logout to fully purge scrobbling state.
    pub async fn disconnect_all(&self) {
        self.providers.write().await.clear();
        *self.current_track.lock().await = None;
        self.queue.clear().await;
    }

    pub async fn provider_statuses(&self) -> Vec<ProviderStatus> {
        let providers = self.providers.read().await;
        let mut statuses = Vec::new();

        let known = ["lastfm", "listenbrainz", "librefm"];
        for &name in &known {
            if let Some(p) = providers.iter().find(|p| p.name() == name) {
                statuses.push(ProviderStatus {
                    name: name.to_string(),
                    connected: p.is_authenticated(),
                    username: p.username().await,
                    server: p.server(),
                    details: p.wants_details(),
                });
            } else {
                statuses.push(ProviderStatus {
                    name: name.to_string(),
                    connected: false,
                    username: None,
                    server: None,
                    details: false,
                });
            }
        }
        statuses
    }

    /// Called when a new track begins playing.
    pub async fn on_track_started(&self, mut track: ScrobbleTrack) {
        // What is known of the listen before the engine has opened it: the
        // install, the stream TIDAL served and how the queue picked it.
        let stream = self.stream_of(track.track_id);
        let mut listen = track.details.take().unwrap_or_default();
        listen.machine_id = self.machine_id.clone();
        listen.audio = details::audio(stream.as_ref(), None);
        track.details = Some(listen);
        let serial = self.serial.fetch_add(1, Ordering::Relaxed);
        // a pause or seek report of the previous play that has not gone out
        // yet must not land after this play's now-playing report
        self.reports.latest.fetch_add(1, Ordering::SeqCst);

        // 1. Single lock: extract previous, set new immediately
        let prev_track = {
            let mut current = self.current_track.lock().await;
            let prev = current.take().and_then(|p| {
                if !p.scrobbled && p.meets_threshold() {
                    Some(p.track)
                } else {
                    None
                }
            });
            *current = Some(TrackPlayback::new(track.clone(), serial));
            prev
        };
        // Lock released — new track is live with correct Instant::now()

        // 2. Network I/O runs concurrently, AFTER track is set
        tokio::join!(
            async {
                if let Some(prev) = prev_track {
                    self.dispatch_scrobble(prev).await;
                }
            },
            self.fire_now_playing(&track),
        );

        // 2b. Once the sound has reached the device, fill in what the engine
        //     decoded and where it plays, and tell the providers that want it.
        if self.any_wants_details().await {
            self.hear(serial, stream);
        }

        // 3. Spawn fire-and-forget MBID lookup (only if we have ISRC + track_id for guard).
        //    Match against the PRIMARY artist (single name) so multi-artist tracks can be
        //    corroborated; fall back to the combined string for pre-upgrade entries.
        let isrc = track.isrc.clone();
        let track_name = track.track.clone();
        let artist_match = track.scrobble_artist().to_string();
        let expected_id = track.track_id;
        if let (Some(isrc), Some(expected_id)) = (isrc, expected_id) {
            let mb = Arc::clone(&self.mb_lookup);
            let ct = Arc::clone(&self.current_track);
            tokio::spawn(async move {
                let lookup = mb.lookup_isrc(&isrc, &track_name, &artist_match).await;
                if lookup.recording_mbid.is_some() || !lookup.artist_mbids.is_empty() {
                    let mut current = ct.lock().await;
                    if let Some(ref mut playback) = *current {
                        if playback.track.track_id == Some(expected_id) {
                            playback.track.recording_mbid = lookup.recording_mbid;
                            playback.track.artist_mbids = lookup.artist_mbids;
                        }
                    }
                }
            });
        }
    }

    pub async fn on_pause(&self) {
        let point = {
            let mut current = self.current_track.lock().await;
            current.as_mut().map(|playback| {
                playback.pause();
                playback.point()
            })
        };
        self.report_if_wanted(point).await;
    }

    pub async fn on_resume(&self) {
        let point = {
            let mut current = self.current_track.lock().await;
            current.as_mut().map(|playback| {
                playback.resume();
                playback.point()
            })
        };
        self.report_if_wanted(point).await;
    }

    /// `position` is where the seek landed, in seconds, when the caller knows.
    pub async fn on_seek(&self, position: Option<f64>) {
        let point = {
            let mut current = self.current_track.lock().await;
            current.as_mut().map(|playback| {
                playback.on_seek(position);
                playback.point()
            })
        };
        self.report_if_wanted(point).await;
    }

    async fn report_if_wanted(&self, point: Option<PlaybackPoint>) {
        if let Some(point) = point {
            if self.any_wants_details().await {
                self.report(point);
            }
        }
    }

    /// After [`PROBE_DELAY`], reads what the engine decoded and where it plays,
    /// keeps it on play `serial` if that is still the current one, and reports
    /// the play again so the now-playing listen carries it.
    fn hear(&self, serial: u64, stream: Option<StreamFacts>) {
        let probe = Arc::clone(&self.probe);
        let current = Arc::clone(&self.current_track);
        let providers = Arc::clone(&self.providers);
        let reports = Arc::clone(&self.reports);
        let app_handle = self.app_handle.clone();
        tokio::spawn(async move {
            tokio::time::sleep(PROBE_DELAY).await;
            let signal = match tokio::task::spawn_blocking(move || probe()).await {
                Ok(signal) => signal,
                Err(e) => {
                    log::debug!("scrobble: signal probe failed: {e}");
                    return;
                }
            };
            let point = {
                let mut current = current.lock().await;
                let Some(playback) = current.as_mut().filter(|p| p.serial == serial) else {
                    return;
                };
                let listen = playback.track.details.get_or_insert_with(Default::default);
                if let Some(audio) = details::audio(stream.as_ref(), Some(&signal)) {
                    listen.audio = Some(audio);
                }
                listen.output_device = details::output_device(&signal);
                listen.interface = listen
                    .output_device
                    .as_deref()
                    .and_then(details::interface)
                    .map(str::to_string);
                playback.point()
            };
            let mine = reports.latest.fetch_add(1, Ordering::SeqCst) + 1;
            let _turn = reports.gate.lock().await;
            if reports.latest.load(Ordering::SeqCst) != mine {
                return;
            }
            tell_playback(&providers, &app_handle, &point).await;
        });
    }

    /// Called when the audio stream ends naturally (EOS event).
    /// Peeks at the current track and scrobbles if threshold is met, but
    /// NEVER removes it from `current_track`. This prevents a stale EOS
    /// event from destroying a newly-started track's tracking state.
    pub async fn try_scrobble_finished(&self) {
        let track_to_scrobble = {
            let mut current = self.current_track.lock().await;
            if let Some(ref mut playback) = *current {
                if !playback.scrobbled && playback.meets_threshold() {
                    playback.scrobbled = true;
                    Some(playback.track.clone())
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some(track) = track_to_scrobble {
            self.dispatch_scrobble(track).await;
        }
    }

    /// Called on explicit stop (user action). Scrobbles if threshold is met
    /// and unconditionally clears the current track.
    pub async fn on_track_stopped(&self) {
        let track_to_scrobble = {
            let mut current = self.current_track.lock().await;
            current.take().and_then(|mut p| {
                if !p.scrobbled && p.meets_threshold() {
                    p.scrobbled = true;
                    Some(p.track)
                } else {
                    None
                }
            })
        };
        if let Some(track) = track_to_scrobble {
            self.dispatch_scrobble(track).await;
        }
    }

    /// Shutdown: scrobble current if threshold met, persist queue.
    pub async fn flush(&self) {
        // Try to scrobble current track with a 2s timeout
        let track_to_scrobble = {
            let mut current = self.current_track.lock().await;
            if let Some(mut playback) = current.take() {
                if !playback.scrobbled && playback.meets_threshold() {
                    playback.scrobbled = true;
                    Some(playback.track.clone())
                } else {
                    None
                }
            } else {
                None
            }
        };

        if let Some(track) = track_to_scrobble {
            let _ =
                tokio::time::timeout(Duration::from_secs(2), self.dispatch_scrobble(track)).await;
        }

        self.queue.flush().await;
        self.mb_lookup.persist().await;
    }

    /// Send a scrobbled track to all connected providers.
    /// Queue failures for retry. Emit auth errors to the frontend.
    async fn dispatch_scrobble(&self, track: ScrobbleTrack) {
        // Collect authenticated provider names under the lock, then drop it
        // so we never await provider calls while the lock is held.
        let names: Vec<String> = {
            let providers = self.providers.read().await;
            providers
                .iter()
                .filter(|p| p.is_authenticated())
                .map(|p| p.name().to_string())
                .collect()
        };

        for name in names {
            // Acquire, call, and drop the lock per-provider.
            // The scrobble() call returns a boxed future (async_trait);
            // we must await it while still borrowing the guard, but a read
            // lock is cheap and only blocks writers briefly.
            let providers = self.providers.read().await;
            let Some(provider) = providers.iter().find(|p| p.name() == name) else {
                continue;
            };
            let result = provider.scrobble(std::slice::from_ref(&track)).await;
            drop(providers);

            match result {
                ScrobbleResult::Ok => {
                    log::debug!("Scrobbled to {name}: {} - {}", track.artist, track.track);
                }
                ScrobbleResult::AuthError(msg) => {
                    log::warn!("Scrobble auth error for {name}: {msg}");
                    let _ = self.app_handle.emit("scrobble-auth-error", &name);
                }
                ScrobbleResult::Retryable(msg) => {
                    log::warn!("Scrobble failed for {name} (will retry): {msg}");
                    self.queue.push(&name, track.clone()).await;
                }
            }
        }
    }

    /// Drain the retry queue: send queued scrobbles to their providers.
    /// Called once on startup after providers are registered.
    pub async fn drain_queue(&self) {
        // Clean up entries for disconnected providers / expired entries first
        let connected: Vec<String> = {
            let providers = self.providers.read().await;
            providers
                .iter()
                .filter(|p| p.is_authenticated())
                .map(|p| p.name().to_string())
                .collect()
        };
        self.queue.cleanup(&connected).await;

        let total = self.queue.len().await;
        if total == 0 {
            return;
        }
        log::info!("Draining scrobble retry queue ({total} entries)");

        for provider_name in &connected {
            let pending = self.queue.take_for_provider(provider_name).await;
            if pending.is_empty() {
                continue;
            }
            log::info!(
                "Retrying {} queued scrobbles for {provider_name}",
                pending.len()
            );

            let batch_size = {
                let providers = self.providers.read().await;
                providers
                    .iter()
                    .find(|p| p.name() == provider_name)
                    .map(|p| p.max_batch_size())
                    .unwrap_or(50)
            };

            let mut failed: Vec<(ScrobbleTrack, u32)> = Vec::new();
            let chunks: Vec<&[(ScrobbleTrack, u32)]> = pending.chunks(batch_size).collect();
            let mut chunk_idx = 0;
            while chunk_idx < chunks.len() {
                let chunk = chunks[chunk_idx];
                chunk_idx += 1;
                let tracks: Vec<ScrobbleTrack> = chunk.iter().map(|(t, _)| t.clone()).collect();

                // Acquire lock, find provider, drop lock before network call
                let provider_exists = {
                    let providers = self.providers.read().await;
                    providers.iter().any(|p| p.name() == provider_name)
                };
                if !provider_exists {
                    // Provider removed — requeue this chunk and all remaining
                    failed.extend(chunk.iter().cloned());
                    for remaining in &chunks[chunk_idx..] {
                        failed.extend(remaining.iter().cloned());
                    }
                    break;
                }

                let result = {
                    let providers = self.providers.read().await;
                    let provider = providers
                        .iter()
                        .find(|p| p.name() == provider_name)
                        .unwrap();
                    tokio::time::timeout(Duration::from_secs(15), provider.scrobble(&tracks)).await
                };

                match result {
                    Ok(ScrobbleResult::Ok) => {
                        log::debug!("Retried {} scrobbles to {provider_name}", tracks.len());
                    }
                    _ => {
                        match &result {
                            Ok(ScrobbleResult::AuthError(msg)) => {
                                log::warn!("Auth error draining queue for {provider_name}: {msg}");
                                let _ = self.app_handle.emit("scrobble-auth-error", provider_name);
                            }
                            Ok(ScrobbleResult::Retryable(msg)) => {
                                log::warn!("Retry failed for {provider_name}: {msg}");
                            }
                            Err(_) => {
                                log::warn!("Timeout draining queue for {provider_name}");
                            }
                            _ => {}
                        }
                        // Requeue current chunk + all remaining unprocessed chunks
                        failed.extend(chunk.iter().cloned());
                        for remaining in &chunks[chunk_idx..] {
                            failed.extend(remaining.iter().cloned());
                        }
                        break;
                    }
                }
            }

            if !failed.is_empty() {
                log::info!(
                    "Re-queuing {} failed scrobbles for {provider_name}",
                    failed.len()
                );
                self.queue.requeue(provider_name, failed).await;
            }
        }
    }

    pub async fn queue_size(&self) -> usize {
        self.queue.len().await
    }

    /// Fire now_playing to all providers (non-blocking, with timeout).
    async fn fire_now_playing(&self, track: &ScrobbleTrack) {
        let names: Vec<String> = {
            let providers = self.providers.read().await;
            providers
                .iter()
                .filter(|p| p.is_authenticated())
                .map(|p| p.name().to_string())
                .collect()
        };

        for name in names {
            let providers = self.providers.read().await;
            let Some(provider) = providers.iter().find(|p| p.name() == name) else {
                continue;
            };
            let result =
                tokio::time::timeout(Duration::from_secs(5), provider.now_playing(track)).await;
            drop(providers);

            match result {
                Ok(ScrobbleResult::Ok) => {
                    log::debug!("Now playing sent to {name}");
                }
                Ok(ScrobbleResult::AuthError(msg)) => {
                    log::warn!("Now playing auth error for {name}: {msg}");
                    let _ = self.app_handle.emit("scrobble-auth-error", &name);
                }
                Ok(ScrobbleResult::Retryable(msg)) => {
                    log::debug!("Now playing failed for {name} (non-critical): {msg}");
                }
                Err(_) => {
                    log::debug!("Now playing timed out for {name}");
                }
            }
        }
    }
}

/// Sends `point` to every connected provider that wants playback details.
async fn tell_playback(
    providers: &Providers,
    app_handle: &tauri::AppHandle,
    point: &PlaybackPoint,
) {
    let names: Vec<String> = {
        let providers = providers.read().await;
        providers
            .iter()
            .filter(|p| p.is_authenticated() && p.wants_details())
            .map(|p| p.name().to_string())
            .collect()
    };
    for name in names {
        let providers = providers.read().await;
        let Some(provider) = providers.iter().find(|p| p.name() == name) else {
            continue;
        };
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            provider.playback(&point.track, point.position_ms, point.paused),
        )
        .await;
        drop(providers);
        match result {
            Ok(ScrobbleResult::Ok) => log::debug!("Playback state sent to {name}"),
            Ok(ScrobbleResult::AuthError(msg)) => {
                log::warn!("Playback state auth error for {name}: {msg}");
                let _ = app_handle.emit("scrobble-auth-error", &name);
            }
            Ok(ScrobbleResult::Retryable(msg)) => {
                log::debug!("Playback state failed for {name} (non-critical): {msg}");
            }
            Err(_) => log::debug!("Playback state timed out for {name}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playback() -> TrackPlayback {
        let track = ScrobbleTrack {
            artist: "A".to_string(),
            track: "Song".to_string(),
            album: None,
            album_artist: None,
            duration_secs: 200,
            track_number: None,
            timestamp: 0,
            chosen_by_user: true,
            isrc: None,
            track_id: Some(1),
            recording_mbid: None,
            artist_primary: "A".to_string(),
            artist_mbids: Vec::new(),
            cover_url: None,
            details: None,
        };
        TrackPlayback::new(track, 7)
    }

    #[test]
    fn a_paused_play_holds_its_playhead() {
        let mut playback = playback();
        playback.pause();
        let held = playback.point();
        assert!(held.paused);
        assert!(held.position_ms < 1000, "{}", held.position_ms);
    }

    #[test]
    fn a_seek_moves_the_playhead_but_not_the_listened_time() {
        let mut playback = playback();
        playback.pause();
        playback.on_seek(Some(84.21));
        let point = playback.point();
        assert!(point.paused);
        assert_eq!(point.position_ms, 84210);
        // seeking forward is not listening
        assert!(playback.elapsed() < 1.0);
    }

    #[test]
    fn a_seek_without_a_position_keeps_the_playhead() {
        let mut playback = playback();
        playback.pause();
        playback.on_seek(Some(30.0));
        playback.on_seek(None);
        assert_eq!(playback.point().position_ms, 30000);
    }

    #[test]
    fn a_resumed_play_is_playing_from_where_it_was_held() {
        let mut playback = playback();
        playback.pause();
        playback.on_seek(Some(10.0));
        playback.resume();
        let point = playback.point();
        assert!(!point.paused);
        assert!(point.position_ms >= 10000 && point.position_ms < 11000);
    }

    #[test]
    fn a_queued_track_from_before_details_still_reads() {
        let old = r#"{"artist":"A","track":"Song","duration_secs":200,"timestamp":0,"chosen_by_user":true}"#;
        let track: ScrobbleTrack = serde_json::from_str(old).unwrap();
        assert!(track.details.is_none());
        let json = serde_json::to_string(&track).unwrap();
        assert!(!json.contains("details"));
    }
}
