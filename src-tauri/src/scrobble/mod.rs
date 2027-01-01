pub mod lastfm;
pub mod librefm;
pub mod listenbrainz;
pub mod musicbrainz;
pub mod queue;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tauri::Emitter;
use tokio::sync::{Mutex, RwLock};

use crate::crypto::Crypto;
use crate::SoneError;

/// How long a service gets to take a scrobble.
pub(crate) const SCROBBLE_TIMEOUT: Duration = Duration::from_secs(30);
/// "Now playing" is only worth sending while it is fresh.
pub(crate) const NOW_PLAYING_TIMEOUT: Duration = Duration::from_secs(15);

/// The address stays out of the message: Last.fm's carries the API key.
fn request_error(what: &str, e: reqwest::Error) -> SoneError {
    SoneError::Scrobble(format!("{what} failed: {}", e.without_url()))
}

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

    /// A recording id from the file's tags stays: it names the exact recording,
    /// and the lookup may have found another one, by other artists.
    fn apply_lookup(&mut self, lookup: musicbrainz::MbidLookup) {
        if self.recording_mbid.is_none() || self.recording_mbid == lookup.recording_mbid {
            self.recording_mbid = lookup.recording_mbid;
            self.artist_mbids = lookup.artist_mbids;
        }
    }
}

#[derive(Serialize, Clone)]
pub struct ProviderStatus {
    pub name: String,
    pub connected: bool,
    pub username: Option<String>,
    /// The user's own server, `None` for the service itself.
    pub server: Option<String>,
}

pub enum ScrobbleResult {
    Ok,
    AuthError(String),
    Retryable(String),
    /// No answer came back at all. Retried like `Retryable`, but not counted
    /// against the scrobble: a server at home is out of reach on every launch
    /// away from it.
    Unreachable(String),
}

/// What became of one batch of the startup retry.
enum Retry {
    Answer(Result<ScrobbleResult, tokio::time::error::Elapsed>),
    /// The provider was disconnected meanwhile.
    Gone,
    /// The provider is now connected to another account or server.
    OtherAccount,
}

/// Whose scrobbles a provider sends: a queued scrobble only ever goes to the
/// account and server it failed for.
async fn account_of(provider: &dyn ScrobbleProvider) -> String {
    format!(
        "{}@{}",
        provider.username().await.unwrap_or_default(),
        provider.server().unwrap_or_default()
    )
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
    /// The user's own server, `None` for the service itself.
    fn server(&self) -> Option<String> {
        None
    }
    async fn now_playing(&self, track: &ScrobbleTrack) -> ScrobbleResult;
    async fn scrobble(&self, tracks: &[ScrobbleTrack]) -> ScrobbleResult;
}

// ---------------------------------------------------------------------------
// Track playback state (private)
// ---------------------------------------------------------------------------

struct TrackPlayback {
    track: ScrobbleTrack,
    accumulated_secs: f64,
    last_resumed_at: Option<Instant>,
    scrobbled: bool,
}

impl TrackPlayback {
    fn new(track: ScrobbleTrack) -> Self {
        Self {
            track,
            accumulated_secs: 0.0,
            last_resumed_at: Some(Instant::now()),
            scrobbled: false,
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
            self.accumulated_secs += resumed.elapsed().as_secs_f64();
        }
    }

    fn resume(&mut self) {
        if self.last_resumed_at.is_none() {
            self.last_resumed_at = Some(Instant::now());
        }
    }

    /// After a seek, reset the live timer but keep accumulated time.
    /// If paused (last_resumed_at is None), do nothing — stay paused.
    fn on_seek(&mut self) {
        if let Some(resumed) = self.last_resumed_at.take() {
            self.accumulated_secs += resumed.elapsed().as_secs_f64();
            self.last_resumed_at = Some(Instant::now());
        }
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

/// Ends the current play. The track comes back if it still has to be scrobbled.
fn finish(current: &mut Option<TrackPlayback>) -> Option<ScrobbleTrack> {
    let ended = current.take()?;
    (!ended.scrobbled && ended.meets_threshold()).then_some(ended.track)
}

// ---------------------------------------------------------------------------
// ScrobbleManager
// ---------------------------------------------------------------------------

pub struct ScrobbleManager {
    providers: RwLock<Vec<Box<dyn ScrobbleProvider>>>,
    queue: queue::ScrobbleQueue,
    current_track: Arc<Mutex<Option<TrackPlayback>>>,
    app_handle: tauri::AppHandle,
    mb_lookup: Arc<musicbrainz::MusicBrainzLookup>,
}

impl ScrobbleManager {
    pub fn new(
        app_handle: tauri::AppHandle,
        crypto: Arc<Crypto>,
        config_dir: &Path,
        http: crate::proxy_http::ProxiedHttp,
    ) -> Self {
        let queue_path = config_dir.join("scrobble_queue.bin");
        Self {
            providers: RwLock::new(Vec::new()),
            queue: queue::ScrobbleQueue::new(&queue_path, crypto),
            current_track: Arc::new(Mutex::new(None)),
            app_handle,
            mb_lookup: Arc::new(musicbrainz::MusicBrainzLookup::new(config_dir, http)),
        }
    }

    pub async fn add_provider(&self, provider: Box<dyn ScrobbleProvider>) {
        let name = provider.name().to_string();
        let account = account_of(provider.as_ref()).await;
        {
            let mut providers = self.providers.write().await;
            // Remove existing provider with the same name
            providers.retain(|p| p.name() != name);
            providers.push(provider);
        }
        self.queue.keep_account(&name, &account).await;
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
                });
            } else {
                statuses.push(ProviderStatus {
                    name: name.to_string(),
                    connected: false,
                    username: None,
                    server: None,
                });
            }
        }
        statuses
    }

    /// Called when a new track begins playing.
    pub async fn on_track_started(&self, track: ScrobbleTrack) {
        // 1. Single lock: extract previous, set new immediately
        let prev_track = {
            let mut current = self.current_track.lock().await;
            let prev = finish(&mut current);
            *current = Some(TrackPlayback::new(track.clone()));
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
                let lookup = mb
                    .lookup_isrc(&isrc, &track_name, &artist_match, expected_id)
                    .await;
                if lookup.recording_mbid.is_some() || !lookup.artist_mbids.is_empty() {
                    let mut current = ct.lock().await;
                    if let Some(ref mut playback) = *current {
                        if playback.track.track_id == Some(expected_id) {
                            playback.track.apply_lookup(lookup);
                        }
                    }
                }
            });
        }
    }

    pub async fn on_pause(&self) {
        let mut current = self.current_track.lock().await;
        if let Some(playback) = current.as_mut() {
            playback.pause();
        }
    }

    pub async fn on_resume(&self) {
        let mut current = self.current_track.lock().await;
        if let Some(playback) = current.as_mut() {
            playback.resume();
        }
    }

    pub async fn on_seek(&self) {
        let mut current = self.current_track.lock().await;
        if let Some(playback) = current.as_mut() {
            playback.on_seek();
        }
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
        let track_to_scrobble = finish(&mut *self.current_track.lock().await);
        if let Some(track) = track_to_scrobble {
            self.dispatch_scrobble(track).await;
        }
    }

    /// Forget the current track without scrobbling it, so private mode can't
    /// report it later
    pub async fn cancel_current(&self) {
        *self.current_track.lock().await = None;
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
            // Two seconds for all of them. A provider that has not answered
            // by then gets the scrobble from the queue at the next launch.
            let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
            for name in self.connected_names().await {
                let Some(account) = self.account_for(&name).await else {
                    continue;
                };
                let answered =
                    tokio::time::timeout_at(deadline, self.scrobble_to(&name, &track)).await;
                if answered.is_err() {
                    log::warn!("No answer from {name} before closing, scrobble queued");
                    self.queue.push(&name, &account, track.clone()).await;
                }
            }
        }

        self.queue.flush().await;
        self.mb_lookup.persist().await;
    }

    /// Send a scrobbled track to all connected providers.
    /// Queue failures for retry. Emit auth errors to the frontend.
    async fn dispatch_scrobble(&self, track: ScrobbleTrack) {
        for name in self.connected_names().await {
            self.scrobble_to(&name, &track).await;
        }
    }

    /// Collected under the lock and returned without it, so no provider call
    /// is awaited while the lock is held for the whole list.
    async fn connected_names(&self) -> Vec<String> {
        let providers = self.providers.read().await;
        providers
            .iter()
            .filter(|p| p.is_authenticated())
            .map(|p| p.name().to_string())
            .collect()
    }

    async fn scrobble_to(&self, name: &str, track: &ScrobbleTrack) {
        // Acquire, call, and drop the lock per-provider.
        // The scrobble() call returns a boxed future (async_trait);
        // we must await it while still borrowing the guard, but a read
        // lock is cheap and only blocks writers briefly.
        let providers = self.providers.read().await;
        let Some(provider) = providers.iter().find(|p| p.name() == name) else {
            return;
        };
        // Read under the lock the send holds: a failed scrobble is queued
        // for the account it was sent to, whoever is connected afterwards.
        let account = account_of(provider.as_ref()).await;
        let result = provider.scrobble(std::slice::from_ref(track)).await;
        drop(providers);

        match result {
            ScrobbleResult::Ok => {
                log::debug!("Scrobbled to {name}: {} - {}", track.artist, track.track);
            }
            ScrobbleResult::AuthError(msg) => {
                log::warn!("Scrobble auth error for {name}: {msg}");
                let _ = self.app_handle.emit("scrobble-auth-error", name);
            }
            ScrobbleResult::Retryable(msg) | ScrobbleResult::Unreachable(msg) => {
                log::warn!("Scrobble failed for {name} (will retry): {msg}");
                self.queue.push(name, &account, track.clone()).await;
            }
        }
    }

    /// The account a provider is connected to, `None` if it is not there.
    async fn account_for(&self, name: &str) -> Option<String> {
        let providers = self.providers.read().await;
        let provider = providers.iter().find(|p| p.name() == name)?;
        Some(account_of(provider.as_ref()).await)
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

            let (batch_size, account) = {
                let providers = self.providers.read().await;
                match providers.iter().find(|p| p.name() == provider_name) {
                    Some(p) => (p.max_batch_size(), Some(account_of(p.as_ref()).await)),
                    None => (50, None),
                }
            };

            let mut failed: Vec<(ScrobbleTrack, u32)> = Vec::new();
            let mut attempted = true;
            let chunks: Vec<&[(ScrobbleTrack, u32)]> = pending.chunks(batch_size).collect();
            let mut chunk_idx = 0;
            while chunk_idx < chunks.len() {
                let chunk = chunks[chunk_idx];
                chunk_idx += 1;
                let tracks: Vec<ScrobbleTrack> = chunk.iter().map(|(t, _)| t.clone()).collect();

                // The account is checked under the lock the send holds, so
                // these scrobbles cannot go to an account connected meanwhile.
                let sent = {
                    let providers = self.providers.read().await;
                    match providers.iter().find(|p| p.name() == provider_name) {
                        None => Retry::Gone,
                        Some(p) if Some(account_of(p.as_ref()).await) != account => {
                            Retry::OtherAccount
                        }
                        Some(p) => {
                            // Longer than the request's own limit, so its
                            // answer about what went wrong comes first.
                            let limit = SCROBBLE_TIMEOUT + Duration::from_secs(5);
                            Retry::Answer(tokio::time::timeout(limit, p.scrobble(&tracks)).await)
                        }
                    }
                };
                let result = match sent {
                    Retry::Answer(result) => result,
                    Retry::Gone => {
                        // Provider removed — requeue this chunk and all remaining
                        failed.extend(chunk.iter().cloned());
                        for remaining in &chunks[chunk_idx..] {
                            failed.extend(remaining.iter().cloned());
                        }
                        break;
                    }
                    Retry::OtherAccount => {
                        log::warn!(
                            "{provider_name} was connected to another account during the retry, dropping what was queued for the old one"
                        );
                        break;
                    }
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
                            Ok(ScrobbleResult::Unreachable(msg)) => {
                                log::warn!("Could not reach {provider_name}: {msg}");
                                attempted = false;
                            }
                            Err(_) => {
                                log::warn!("Timeout draining queue for {provider_name}");
                                attempted = false;
                            }
                            Ok(ScrobbleResult::Ok) => {}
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
                self.queue
                    .requeue(provider_name, account.as_deref(), failed, attempted)
                    .await;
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
                tokio::time::timeout(NOW_PLAYING_TIMEOUT, provider.now_playing(track)).await;
            drop(providers);

            match result {
                Ok(ScrobbleResult::Ok) => {
                    log::debug!("Now playing sent to {name}");
                }
                Ok(ScrobbleResult::AuthError(msg)) => {
                    log::warn!("Now playing auth error for {name}: {msg}");
                    let _ = self.app_handle.emit("scrobble-auth-error", &name);
                }
                Ok(ScrobbleResult::Retryable(msg) | ScrobbleResult::Unreachable(msg)) => {
                    log::debug!("Now playing failed for {name} (non-critical): {msg}");
                }
                Err(_) => {
                    log::debug!("Now playing timed out for {name}");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(recording_mbid: Option<&str>) -> ScrobbleTrack {
        ScrobbleTrack {
            artist: "Artist".into(),
            track: "Song".into(),
            album: None,
            album_artist: None,
            duration_secs: 200,
            track_number: None,
            timestamp: 0,
            chosen_by_user: true,
            isrc: None,
            track_id: Some(1),
            recording_mbid: recording_mbid.map(Into::into),
            artist_primary: "Artist".into(),
            artist_mbids: Vec::new(),
        }
    }

    /// What happens to the previous song when one that isn't scrobbled starts.
    #[test]
    fn a_finished_play_is_scrobbled_once_if_it_qualified() {
        let play = |listened: f64, scrobbled: bool| {
            Some(TrackPlayback {
                accumulated_secs: listened,
                last_resumed_at: None,
                scrobbled,
                ..TrackPlayback::new(track(None))
            })
        };
        for (listened, scrobbled, expected) in [
            (120.0, false, true),
            (20.0, false, false),
            (120.0, true, false),
        ] {
            let mut current = play(listened, scrobbled);
            assert_eq!(finish(&mut current).is_some(), expected);
            assert!(current.is_none(), "nothing is playing for the scrobblers");
        }
        assert!(finish(&mut None).is_none());
    }

    #[test]
    fn a_tagged_recording_id_wins_over_the_lookup() {
        let after = |tagged, found: Option<&str>| {
            let mut track = track(tagged);
            track.apply_lookup(musicbrainz::MbidLookup {
                recording_mbid: found.map(Into::into),
                artist_mbids: vec!["artist".into()],
            });
            (track.recording_mbid, track.artist_mbids)
        };
        let known = |id: &str| (Some(id.to_string()), vec!["artist".to_string()]);
        // Another recording's artists may not be this one's.
        let tag_only = (Some("tag".to_string()), vec![]);
        assert_eq!(after(Some("tag"), Some("found")), tag_only);
        assert_eq!(after(Some("tag"), None), tag_only);
        assert_eq!(after(Some("tag"), Some("tag")), known("tag"));
        assert_eq!(after(None, Some("found")), known("found"));
    }
}
