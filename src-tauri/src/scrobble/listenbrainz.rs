use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::RwLock;

use crate::SoneError;

use super::details::{AudioDetails, ListenDetails};
use super::{ScrobbleProvider, ScrobbleResult, ScrobbleTrack};

/// The public instance, used whenever the user names no server of their own.
pub const API_BASE: &str = "https://api.listenbrainz.org";

/// The API root of a ListenBrainz-compatible server, from what the user typed:
/// the public instance when it is empty, `https://` when no scheme is given,
/// and without a trailing slash or a pasted `/1` API version.
pub fn api_root(server: Option<&str>) -> String {
    let typed = server.map(str::trim).unwrap_or_default();
    let typed = typed.trim_end_matches('/');
    let typed = typed
        .strip_suffix("/1")
        .unwrap_or(typed)
        .trim_end_matches('/');
    if typed.is_empty() {
        return API_BASE.to_string();
    }
    if typed.contains("://") {
        typed.to_string()
    } else {
        format!("https://{typed}")
    }
}

/// The server to keep in settings: `None` for the public instance, so an
/// account linked before custom servers existed reads the same as a new one.
pub fn custom_server(server: Option<&str>) -> Option<String> {
    let root = api_root(server);
    (root != API_BASE).then_some(root)
}

/// The platform as people write it.
fn platform() -> &'static str {
    match std::env::consts::OS {
        "linux" => "Linux",
        "macos" => "macOS",
        "windows" => "Windows",
        "freebsd" => "FreeBSD",
        other => other,
    }
}

/// Where a now-playing report stands, for `tapedeck_playback`.
#[derive(Clone, Copy, Debug)]
struct Now {
    position_ms: u64,
    paused: bool,
}

// ---------------------------------------------------------------------------
// Token data
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TokenData {
    pub token: String,
    pub username: String,
}

// ---------------------------------------------------------------------------
// ListenBrainzProvider
// ---------------------------------------------------------------------------

pub struct ListenBrainzProvider {
    token: RwLock<Option<TokenData>>,
    http: crate::proxy_http::ProxiedHttp,
    /// The API root listens go to: the public instance, or the user's own
    /// ListenBrainz-compatible server such as Tapedeck, Maloja or Koito.
    api_base: String,
    /// Whether the user asked for each listen's playback details to be sent.
    details: AtomicBool,
    /// Albums whose cover has been offered this run, by `cover_key`.
    covers_offered: Mutex<HashSet<String>>,
}

impl ListenBrainzProvider {
    /// `server` is the user's own server, `None` for the public instance.
    pub fn new(http: crate::proxy_http::ProxiedHttp, server: Option<&str>, details: bool) -> Self {
        Self {
            token: RwLock::new(None),
            http,
            api_base: api_root(server),
            details: AtomicBool::new(details),
            covers_offered: Mutex::default(),
        }
    }

    pub async fn set_token(&self, token: String, username: String) {
        let mut data = self.token.write().await;
        *data = Some(TokenData { token, username });
    }

    /// Validate a user token against the server at `api_base`. Returns the username on success.
    pub async fn validate_token(
        client: &reqwest::Client,
        api_base: &str,
        token: &str,
    ) -> Result<String, SoneError> {
        let resp = client
            .get(format!("{api_base}/1/validate-token"))
            .header("Authorization", format!("Token {token}"))
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .map_err(|e| SoneError::Scrobble(format!("validate-token request failed: {e}")))?;

        let status = resp.status();
        // a wrong server address answers with a page rather than JSON, which
        // says more as "nothing there" than as a parse error
        let body: Value = resp.json().await.map_err(|e| {
            if status.is_success() {
                SoneError::Scrobble(format!("validate-token parse failed: {e}"))
            } else {
                SoneError::Scrobble(format!("no ListenBrainz API at {api_base} (HTTP {status})"))
            }
        })?;

        if !status.is_success() || body.get("valid").and_then(|v| v.as_bool()) != Some(true) {
            let msg = body
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("invalid token");
            return Err(SoneError::Scrobble(format!("validate-token failed: {msg}")));
        }

        let username = body
            .get("user_name")
            .and_then(|u| u.as_str())
            .ok_or_else(|| SoneError::Scrobble("validate-token: missing user_name".into()))?;

        Ok(username.to_string())
    }

    // -----------------------------------------------------------------------
    // Private helpers
    // -----------------------------------------------------------------------

    async fn get_token(&self) -> Result<String, SoneError> {
        let data = self.token.read().await;
        data.as_ref()
            .map(|d| d.token.clone())
            .ok_or_else(|| SoneError::Scrobble("listenbrainz: not authenticated".into()))
    }

    /// Builds a listen's `track_metadata`. The `tapedeck_*` keys go in only when
    /// `details` is on and the track carries them; `now` is where a now-playing
    /// report stands, which a finished listen has none of.
    fn build_track_metadata(track: &ScrobbleTrack, details: bool, now: Option<Now>) -> Value {
        const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

        let mut additional_info = json!({
            "media_player": "SONE",
            "media_player_version": APP_VERSION,
            "submission_client": "SONE",
            "submission_client_version": APP_VERSION,
            "music_service": "tidal.com",
        });

        if track.duration_secs > 0 {
            // ListenBrainz documents `duration_ms`; Tapedeck reads only that one.
            additional_info["duration_ms"] = json!(u64::from(track.duration_secs) * 1000);
        }
        if let Some(track_number) = track.track_number {
            additional_info["tracknumber"] = json!(track_number.to_string());
        }
        if let Some(ref isrc) = track.isrc {
            additional_info["isrc"] = json!(isrc);
        }
        if let Some(ref mbid) = track.recording_mbid {
            additional_info["recording_mbid"] = json!(mbid);
        }
        if !track.artist_mbids.is_empty() {
            additional_info["artist_mbids"] = json!(track.artist_mbids);
        }
        if let Some(track_id) = track.track_id {
            additional_info["origin_url"] =
                json!(format!("https://listen.tidal.com/track/{track_id}"));
        }
        if details {
            if let Some(ref listen) = track.details {
                add_tapedeck(&mut additional_info, listen);
            }
            if let Some(now) = now {
                additional_info["tapedeck_playback"] = json!({
                    "position_ms": now.position_ms,
                    "state": if now.paused { "paused" } else { "playing" },
                });
            }
        }

        let mut metadata = json!({
            "artist_name": track.artist,
            "track_name": track.track,
            "additional_info": additional_info,
        });

        if let Some(ref album) = track.album {
            metadata["release_name"] = json!(album);
        }

        metadata
    }

    async fn submit(
        &self,
        listen_type: &str,
        payload: Vec<Value>,
    ) -> Result<reqwest::Response, SoneError> {
        let token = self.get_token().await?;

        let body = json!({
            "listen_type": listen_type,
            "payload": payload,
        });

        let client = self
            .http
            .client()
            .map_err(|e| SoneError::ProxyBlocked { reason: e.cause })?;
        let resp = client
            .post(format!("{}/1/submit-listens", self.api_base))
            .header("Authorization", format!("Token {token}"))
            .header("Content-Type", "application/json")
            .json(&body)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .map_err(|e| SoneError::Scrobble(format!("submit-listens request failed: {e}")))?;

        Ok(resp)
    }
}

// ---------------------------------------------------------------------------
// ScrobbleProvider trait implementation
// ---------------------------------------------------------------------------

#[async_trait]
impl ScrobbleProvider for ListenBrainzProvider {
    fn name(&self) -> &str {
        "listenbrainz"
    }

    fn is_authenticated(&self) -> bool {
        self.token.try_read().map(|t| t.is_some()).unwrap_or(false)
    }

    fn max_batch_size(&self) -> usize {
        1000
    }

    async fn username(&self) -> Option<String> {
        let data = self.token.read().await;
        data.as_ref().map(|d| d.username.clone())
    }

    fn wants_details(&self) -> bool {
        self.details.load(Ordering::Relaxed)
    }

    /// Turns the playback details on or off for the listens sent from now on.
    fn set_details(&self, enabled: bool) -> bool {
        self.details.store(enabled, Ordering::Relaxed);
        true
    }

    fn server(&self) -> Option<String> {
        (self.api_base != API_BASE).then(|| self.api_base.clone())
    }

    async fn now_playing(&self, track: &ScrobbleTrack) -> ScrobbleResult {
        // a track starts at its beginning
        let now = Now {
            position_ms: 0,
            paused: false,
        };
        self.playing_now(track, now).await
    }

    /// Tells a server that reads the details where the play stands, which only
    /// such a server does anything with. Without details nothing is sent.
    async fn playback(
        &self,
        track: &ScrobbleTrack,
        position_ms: u64,
        paused: bool,
    ) -> ScrobbleResult {
        if !self.wants_details() {
            return ScrobbleResult::Ok;
        }
        self.playing_now(
            track,
            Now {
                position_ms,
                paused,
            },
        )
        .await
    }

    async fn scrobble(&self, tracks: &[ScrobbleTrack]) -> ScrobbleResult {
        self.submit_listens(tracks).await
    }
}

impl ListenBrainzProvider {
    async fn playing_now(&self, track: &ScrobbleTrack, now: Now) -> ScrobbleResult {
        let metadata = Self::build_track_metadata(track, self.wants_details(), Some(now));
        let payload = vec![json!({
            "track_metadata": metadata,
        })];

        let resp = match self.submit("playing_now", payload).await {
            Ok(r) => r,
            Err(_) => return ScrobbleResult::Retryable("request failed".into()),
        };

        let status = resp.status();
        if status.as_u16() == 401 {
            return ScrobbleResult::AuthError("unauthorized".into());
        }
        if !status.is_success() {
            log::warn!("listenbrainz: now_playing returned {status}");
        }

        ScrobbleResult::Ok
    }

    async fn submit_listens(&self, tracks: &[ScrobbleTrack]) -> ScrobbleResult {
        let details = self.wants_details();
        let listen_type = if tracks.len() == 1 {
            "single"
        } else {
            "import"
        };

        let payload: Vec<Value> = tracks
            .iter()
            .map(|track| {
                let metadata = Self::build_track_metadata(track, details, None);
                json!({
                    "listened_at": track.timestamp,
                    "track_metadata": metadata,
                })
            })
            .collect();

        let resp = match self.submit(listen_type, payload).await {
            Ok(r) => r,
            Err(_) => return ScrobbleResult::Retryable("request failed".into()),
        };

        let status = resp.status();

        if status.as_u16() == 401 {
            return ScrobbleResult::AuthError("unauthorized".into());
        }

        if status.as_u16() == 429 {
            // Read X-RateLimit-Reset-In header for retry info
            let reset_in = resp
                .headers()
                .get("X-RateLimit-Reset-In")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("unknown");
            return ScrobbleResult::Retryable(format!("rate limited, reset in {reset_in}s"));
        }

        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return ScrobbleResult::Retryable(format!("HTTP {status}: {body}"));
        }

        if details && self.api_base != API_BASE {
            self.offer_covers(tracks).await;
        }

        ScrobbleResult::Ok
    }

    /// Offers Tapedeck the TIDAL cover of each album it was just sent a listen
    /// of, once per album per run, in the background. Only after the listen is
    /// stored: Tapedeck attaches a cover to that album's listens, so one sent
    /// earlier would cover nothing. A server that is not Tapedeck answers 404
    /// and the album is not asked about again.
    async fn offer_covers(&self, tracks: &[ScrobbleTrack]) {
        let fresh: Vec<(String, String, String)> = {
            let mut offered = self.covers_offered.lock().unwrap();
            tracks
                .iter()
                .filter_map(|t| {
                    let album = t.album.as_deref()?.trim();
                    let url = t.cover_url.as_deref()?.trim();
                    if album.is_empty() || !is_tidal_image(url) {
                        return None;
                    }
                    offered
                        .insert(cover_key(&t.artist, album))
                        .then(|| (t.artist.clone(), album.to_string(), url.to_string()))
                })
                .collect()
        };
        if fresh.is_empty() {
            return;
        }
        let Ok(token) = self.get_token().await else {
            return;
        };
        let Ok(client) = self.http.client() else {
            return;
        };
        let base = self.api_base.clone();
        tokio::spawn(async move {
            for (artist, album, url) in fresh {
                if let Err(e) = offer_cover(&client, &base, &token, &artist, &album, &url).await {
                    log::warn!("listenbrainz: cover for {artist} / {album} not offered: {e}");
                }
            }
        });
    }
}

/// Whether a cover URL is one of TIDAL's images. The URL comes from the
/// renderer, so nothing else is fetched.
fn is_tidal_image(url: &str) -> bool {
    url.strip_prefix(TIDAL_IMAGES)
        .is_some_and(|rest| !rest.contains(['?', '#', '@', '\\']) && !rest.contains(".."))
}

const TIDAL_IMAGES: &str = "https://resources.tidal.com/images/";

/// The album as Tapedeck keys a cover: artist and album, trimmed, any case.
fn cover_key(artist: &str, album: &str) -> String {
    format!(
        "{}\u{1f}{}",
        artist.trim().to_lowercase(),
        album.trim().to_lowercase()
    )
}

/// Asks Tapedeck whether it holds a cover for the album and, when it does not,
/// fetches the TIDAL image and uploads its bytes unchanged.
async fn offer_cover(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    artist: &str,
    album: &str,
    image_url: &str,
) -> Result<(), String> {
    let endpoint = format!("{base}/api/v1/art/library");
    let auth = format!("Token {token}");
    let resp = client
        .get(&endpoint)
        .query(&[("artist", artist), ("album", album)])
        .header("Authorization", &auth)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("held check answered {}", resp.status()));
    }
    let held: Value = resp.json().await.map_err(|e| e.to_string())?;
    if held.get("held").and_then(Value::as_bool) != Some(false) {
        return Ok(());
    }

    let image = client
        .get(image_url)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| e.to_string())?;
    let mime = image
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("image/jpeg")
        .to_string();
    let bytes = image.bytes().await.map_err(|e| e.to_string())?;
    let file = reqwest::multipart::Part::bytes(bytes.to_vec())
        .file_name("cover.jpg")
        .mime_str(&mime)
        .map_err(|e| e.to_string())?;
    let form = reqwest::multipart::Form::new()
        .text("artist", artist.to_string())
        .text("album", album.to_string())
        .part("file", file);
    let resp = client
        .post(&endpoint)
        .header("Authorization", &auth)
        .multipart(form)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("upload answered {status}: {body}"));
    }
    log::info!("listenbrainz: cover for {artist} / {album} offered: {body}");
    Ok(())
}

/// Adds a listen's playback details to its `additional_info` as the
/// `tapedeck_*` keys, leaving out every part that is not known.
fn add_tapedeck(additional_info: &mut Value, listen: &ListenDetails) {
    const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

    if let Some(ref audio) = listen.audio {
        additional_info["tapedeck_audio"] = tapedeck_audio(audio);
    }

    let mut device = json!({
        "player_name": "SONE",
        "player_version": APP_VERSION,
        "platform": platform(),
    });
    if !listen.machine_id.is_empty() {
        device["machine_id"] = json!(listen.machine_id);
    }
    if let Some(ref output) = listen.output_device {
        device["output_device"] = json!(output);
    }
    if let Some(ref interface) = listen.interface {
        device["interface"] = json!(interface);
    }
    additional_info["tapedeck_device"] = device;

    if listen.shuffle.is_some() || listen.queue_source.is_some() {
        let mut session = json!({});
        if let Some(shuffle) = listen.shuffle {
            session["is_shuffle"] = json!(shuffle);
        }
        if let Some(ref source) = listen.queue_source {
            session["queue_source"] = json!(source);
        }
        additional_info["tapedeck_session"] = session;
    }
}

/// `tapedeck_audio`. The `delivery_*` keys appear only when SONE changed the
/// sound before output, since a server marks the listen down for them.
fn tapedeck_audio(audio: &AudioDetails) -> Value {
    let mut out = json!({});
    if let Some(ref codec) = audio.codec {
        out["codec"] = json!(codec);
    }
    if let Some(lossless) = audio.is_lossless {
        out["is_lossless"] = json!(lossless);
    }
    if let Some(rate) = audio.sample_rate {
        out["sample_rate"] = json!(rate);
    }
    if let Some(depth) = audio.bit_depth {
        out["bit_depth"] = json!(depth);
    }
    if let Some(channels) = audio.channels {
        out["channels"] = json!(channels);
    }
    if let Some(ref quality) = audio.source_quality {
        out["source_quality"] = json!(quality);
    }
    if let Some(rate) = audio.delivery_sample_rate {
        out["delivery_sample_rate"] = json!(rate);
    }
    if let Some(depth) = audio.delivery_bit_depth {
        out["delivery_bit_depth"] = json!(depth);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scrobble::ScrobbleTrack;

    fn track(mbids: Vec<String>) -> ScrobbleTrack {
        ScrobbleTrack {
            artist: "A, B".to_string(),
            track: "Song".to_string(),
            album: None,
            album_artist: None,
            duration_secs: 200,
            track_number: None,
            timestamp: 0,
            chosen_by_user: true,
            isrc: None,
            track_id: None,
            recording_mbid: None,
            artist_primary: "A".to_string(),
            artist_mbids: mbids,
            cover_url: None,
            details: None,
        }
    }

    fn detailed() -> ScrobbleTrack {
        let mut track = track(vec![]);
        track.details = Some(ListenDetails {
            machine_id: "sone:0123456789abcdef0123456789abcdef".into(),
            audio: Some(AudioDetails {
                codec: Some("flac".into()),
                is_lossless: Some(true),
                sample_rate: Some(96000),
                bit_depth: Some(24),
                channels: Some(2),
                source_quality: Some("HI_RES_LOSSLESS".into()),
                delivery_sample_rate: None,
                delivery_bit_depth: None,
            }),
            output_device: Some("hw:CARD=D90,DEV=0".into()),
            interface: Some("usb".into()),
            shuffle: Some(false),
            queue_source: Some("Late night".into()),
        });
        track
    }

    #[test]
    fn only_tidal_images_are_fetched() {
        assert!(is_tidal_image(
            "https://resources.tidal.com/images/ab/cd/1280x1280.jpg"
        ));
        assert!(!is_tidal_image("http://resources.tidal.com/images/a.jpg"));
        assert!(!is_tidal_image(
            "https://resources.tidal.com.evil/images/a.jpg"
        ));
        assert!(!is_tidal_image("https://192.168.178.1/images/a.jpg"));
        assert!(!is_tidal_image("https://resources.tidal.com/images/../x"));
        assert!(!is_tidal_image(""));
    }

    #[test]
    fn artist_name_keeps_combined_string() {
        let meta = ListenBrainzProvider::build_track_metadata(&track(vec![]), false, None);
        assert_eq!(meta["artist_name"], "A, B");
        assert_eq!(meta["additional_info"]["duration_ms"], 200_000);
    }

    #[test]
    fn includes_artist_mbids_when_present() {
        let meta = ListenBrainzProvider::build_track_metadata(
            &track(vec!["mbid-a".to_string(), "mbid-b".to_string()]),
            false,
            None,
        );
        assert_eq!(
            meta["additional_info"]["artist_mbids"],
            serde_json::json!(["mbid-a", "mbid-b"])
        );
    }

    #[test]
    fn omits_artist_mbids_when_empty() {
        let meta = ListenBrainzProvider::build_track_metadata(&track(vec![]), false, None);
        assert!(meta["additional_info"].get("artist_mbids").is_none());
    }

    #[test]
    fn api_root_from_what_the_user_typed() {
        assert_eq!(api_root(None), API_BASE);
        assert_eq!(api_root(Some("  ")), API_BASE);
        assert_eq!(api_root(Some("https://api.listenbrainz.org/")), API_BASE);
        assert_eq!(
            api_root(Some("tapedeck.example.com")),
            "https://tapedeck.example.com"
        );
        assert_eq!(
            api_root(Some("http://192.168.1.20:8080/")),
            "http://192.168.1.20:8080"
        );
        assert_eq!(
            api_root(Some("https://tapedeck.example.com/1/")),
            "https://tapedeck.example.com"
        );
        assert_eq!(
            api_root(Some("https://example.com/listenbrainz")),
            "https://example.com/listenbrainz"
        );
    }

    #[test]
    fn the_public_instance_is_no_custom_server() {
        assert_eq!(custom_server(None), None);
        assert_eq!(custom_server(Some("https://api.listenbrainz.org")), None);
        assert_eq!(
            custom_server(Some("tapedeck.example.com/")).as_deref(),
            Some("https://tapedeck.example.com")
        );
    }

    #[test]
    fn no_tapedeck_keys_without_details() {
        let meta = ListenBrainzProvider::build_track_metadata(
            &detailed(),
            false,
            Some(Now {
                position_ms: 0,
                paused: false,
            }),
        );
        let info = meta["additional_info"].as_object().unwrap();
        assert!(
            info.keys().all(|key| !key.starts_with("tapedeck_")),
            "{info:?}"
        );
    }

    #[test]
    fn tapedeck_keys_with_details() {
        let meta = ListenBrainzProvider::build_track_metadata(&detailed(), true, None);
        let info = &meta["additional_info"];
        assert_eq!(
            info["tapedeck_audio"],
            serde_json::json!({
                "codec": "flac",
                "is_lossless": true,
                "sample_rate": 96000,
                "bit_depth": 24,
                "channels": 2,
                "source_quality": "HI_RES_LOSSLESS",
            })
        );
        let device = &info["tapedeck_device"];
        assert_eq!(
            device["machine_id"],
            "sone:0123456789abcdef0123456789abcdef"
        );
        assert_eq!(device["player_name"], "SONE");
        assert_eq!(device["output_device"], "hw:CARD=D90,DEV=0");
        assert_eq!(device["interface"], "usb");
        assert_eq!(
            info["tapedeck_session"],
            serde_json::json!({ "is_shuffle": false, "queue_source": "Late night" })
        );
        // a finished listen has no playhead
        assert!(info.get("tapedeck_playback").is_none());
    }

    #[test]
    fn now_playing_carries_the_playhead() {
        let meta = ListenBrainzProvider::build_track_metadata(
            &detailed(),
            true,
            Some(Now {
                position_ms: 84210,
                paused: true,
            }),
        );
        assert_eq!(
            meta["additional_info"]["tapedeck_playback"],
            serde_json::json!({ "position_ms": 84210, "state": "paused" })
        );
    }

    #[test]
    fn delivery_keys_only_when_sone_changed_the_sound() {
        let mut track = detailed();
        let meta = ListenBrainzProvider::build_track_metadata(&track, true, None);
        let audio = meta["additional_info"]["tapedeck_audio"]
            .as_object()
            .unwrap();
        assert!(audio.keys().all(|key| !key.starts_with("delivery_")));

        let details = track.details.as_mut().unwrap();
        details.audio.as_mut().unwrap().delivery_sample_rate = Some(48000);
        let meta = ListenBrainzProvider::build_track_metadata(&track, true, None);
        assert_eq!(
            meta["additional_info"]["tapedeck_audio"]["delivery_sample_rate"],
            48000
        );
    }

    #[test]
    fn a_track_without_details_sends_no_tapedeck_keys() {
        let meta = ListenBrainzProvider::build_track_metadata(&track(vec![]), true, None);
        let info = &meta["additional_info"];
        assert!(info.get("tapedeck_audio").is_none());
        assert!(info.get("tapedeck_device").is_none());
        assert!(info.get("tapedeck_session").is_none());
    }
}
