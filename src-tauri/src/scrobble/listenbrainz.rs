use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::RwLock;

use crate::SoneError;

use super::{request_error, ScrobbleProvider, ScrobbleResult, ScrobbleTrack};

const API_BASE: &str = "https://api.listenbrainz.org";

/// The API root of the server the user typed: ListenBrainz itself when empty,
/// `https://` without a scheme, and no trailing slash or pasted `/1`.
fn api_root(server: Option<&str>) -> String {
    let typed = server.unwrap_or_default().trim().trim_end_matches('/');
    let typed = typed
        .strip_suffix("/1")
        .unwrap_or(typed)
        .trim_end_matches('/');
    if typed.is_empty() {
        API_BASE.to_string()
    } else if typed.contains("://") {
        typed.to_string()
    } else {
        format!("https://{typed}")
    }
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
    /// ListenBrainz itself, or a compatible server of the user's own.
    api_base: String,
}

impl ListenBrainzProvider {
    /// `server` is the user's own server, `None` for ListenBrainz itself.
    pub fn new(http: crate::proxy_http::ProxiedHttp, server: Option<&str>) -> Self {
        Self {
            token: RwLock::new(None),
            http,
            api_base: api_root(server),
        }
    }

    pub async fn set_token(&self, token: String, username: String) {
        let mut data = self.token.write().await;
        *data = Some(TokenData { token, username });
    }

    /// Validate a user token against this provider's server. Returns the username on success.
    pub async fn validate_token(
        &self,
        client: &reqwest::Client,
        token: &str,
    ) -> Result<String, SoneError> {
        let resp = client
            .get(format!("{}/1/validate-token", self.api_base))
            .header("Authorization", format!("Token {token}"))
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .map_err(|e| request_error("validate-token request", e))?;

        let status = resp.status();
        // A wrong address answers with a 404 or a web page. A server error can
        // be a page too, but says nothing about the address.
        let no_api = || SoneError::user_with("scrobble.noServer", &self.api_base);
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(no_api());
        }
        let body: Value = resp.json().await.map_err(|e| {
            if e.is_decode() && !status.is_server_error() {
                no_api()
            } else {
                request_error("validate-token parse", e)
            }
        })?;

        Self::validated_username(status, &body)
    }

    fn validated_username(status: reqwest::StatusCode, body: &Value) -> Result<String, SoneError> {
        let valid = body.get("valid").and_then(|v| v.as_bool());
        if valid == Some(false) {
            return Err(SoneError::user("scrobble.invalidToken"));
        }
        if !status.is_success() || valid != Some(true) {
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

    fn build_track_metadata(track: &ScrobbleTrack) -> Value {
        const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

        let mut additional_info = json!({
            "media_player": "SONE",
            "media_player_version": APP_VERSION,
            "submission_client": "SONE",
            "submission_client_version": APP_VERSION,
            "music_service": "tidal.com",
        });

        if track.duration_secs > 0 {
            additional_info["duration"] = json!(track.duration_secs);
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

    fn server(&self) -> Option<String> {
        (self.api_base != API_BASE).then(|| self.api_base.clone())
    }

    async fn now_playing(&self, track: &ScrobbleTrack) -> ScrobbleResult {
        let metadata = Self::build_track_metadata(track);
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

    async fn scrobble(&self, tracks: &[ScrobbleTrack]) -> ScrobbleResult {
        let listen_type = if tracks.len() == 1 {
            "single"
        } else {
            "import"
        };

        let payload: Vec<Value> = tracks
            .iter()
            .map(|track| {
                let metadata = Self::build_track_metadata(track);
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

        ScrobbleResult::Ok
    }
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
        }
    }

    #[test]
    fn no_server_means_listenbrainz_itself() {
        for typed in [None, Some(""), Some("  "), Some("/")] {
            assert_eq!(api_root(typed), API_BASE);
        }
    }

    #[test]
    fn a_typed_server_becomes_its_api_root() {
        for (typed, root) in [
            ("https://lb.example.com", "https://lb.example.com"),
            (" https://lb.example.com/ ", "https://lb.example.com"),
            ("lb.example.com", "https://lb.example.com"),
            ("http://192.168.1.5:8080", "http://192.168.1.5:8080"),
            ("https://lb.example.com/1/", "https://lb.example.com"),
            ("https://example.com/apis/lb/1", "https://example.com/apis/lb"),
            ("http://192.168.1.1", "http://192.168.1.1"),
        ] {
            assert_eq!(api_root(Some(typed)), root, "{typed}");
        }
    }

    #[test]
    fn a_rejected_token_has_its_own_message() {
        let answer = json!({ "code": 200, "message": "Token invalid.", "valid": false });
        assert!(matches!(
            ListenBrainzProvider::validated_username(reqwest::StatusCode::OK, &answer),
            Err(SoneError::User {
                code: "scrobble.invalidToken",
                ..
            })
        ));
    }

    #[test]
    fn other_token_check_failures_keep_their_text() {
        let answer = json!({ "code": 503, "message": "Service unavailable" });
        assert!(matches!(
            ListenBrainzProvider::validated_username(
                reqwest::StatusCode::SERVICE_UNAVAILABLE,
                &answer
            ),
            Err(SoneError::Scrobble(m)) if m == "validate-token failed: Service unavailable"
        ));
    }

    #[test]
    fn a_valid_token_gives_the_username() {
        let answer = json!({ "code": 200, "valid": true, "user_name": "someone" });
        assert_eq!(
            ListenBrainzProvider::validated_username(reqwest::StatusCode::OK, &answer).unwrap(),
            "someone"
        );
    }

    #[test]
    fn artist_name_keeps_combined_string() {
        let meta = ListenBrainzProvider::build_track_metadata(&track(vec![]));
        assert_eq!(meta["artist_name"], "A, B");
    }

    #[test]
    fn includes_artist_mbids_when_present() {
        let meta = ListenBrainzProvider::build_track_metadata(&track(vec![
            "mbid-a".to_string(),
            "mbid-b".to_string(),
        ]));
        assert_eq!(
            meta["additional_info"]["artist_mbids"],
            serde_json::json!(["mbid-a", "mbid-b"])
        );
    }

    #[test]
    fn omits_artist_mbids_when_empty() {
        let meta = ListenBrainzProvider::build_track_metadata(&track(vec![]));
        assert!(meta["additional_info"].get("artist_mbids").is_none());
    }
}
