use serde::{Serialize, Serializer};

/// Structured error type for all Sone backend operations.
/// Serialized as JSON to the frontend via Tauri IPC.
#[derive(Debug, thiserror::Error, Serialize)]
#[serde(tag = "kind", content = "message")]
pub enum SoneError {
    /// HTTP API returned a non-success status.
    #[error("API error ({status}): {body}")]
    Api { status: u16, body: String },

    /// JSON deserialization or other parse failure.
    #[error("Parse error: {0}")]
    Parse(String),

    /// Network/transport failure (timeout, DNS, connection refused).
    #[error("Network error: {0}")]
    Network(String),

    /// No auth tokens available (user not logged in).
    #[error("Not authenticated")]
    NotAuthenticated,

    /// Client ID / secret not configured.
    #[error("Not configured: {0}")]
    NotConfigured(String),

    /// File system / IO error.
    #[error("IO error: {0}")]
    Io(String),

    /// GStreamer / audio pipeline error.
    #[error("Audio error: {0}")]
    Audio(String),

    /// Encryption / decryption failure.
    #[error("Crypto error: {0}")]
    Crypto(String),

    /// Scrobbling service error.
    #[error("Scrobble error: {0}")]
    Scrobble(String),

    #[error("MCP error: {0}")]
    Mcp(String),

    #[error("Update error: {0}")]
    Update(String),

    /// The configured proxy cannot serve this request; nothing was sent.
    /// Never a transport failure — the request never left the process.
    #[error("Proxy blocked: {reason}")]
    ProxyBlocked { reason: String },

    /// A sentence of our own for the user. The frontend translates `code`;
    /// `detail` fills the one variable part.
    #[error("{}", english(code, detail.as_deref()))]
    User {
        code: &'static str,
        detail: Option<String>,
    },

    /// The request named a song or album from the user's own files; nothing
    /// was sent.
    #[error("{NOT_FOR_LOCAL_FILES}")]
    #[serde(serialize_with = "not_for_local_files")]
    LocalTrack,

    /// A newer start or a stop came before this song could play. Nobody needs to be told.
    #[error("Superseded")]
    Superseded,
}

const NOT_FOR_LOCAL_FILES: &str = "Not available for local files";

/// A unit variant has no `message` on the wire, and the frontend shows that.
fn not_for_local_files<S: Serializer>(serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(NOT_FOR_LOCAL_FILES)
}

/// English text of every `User` code, for logs. The app shows `backend` in
/// `src/i18n/locales/en/errors.json`; a test keeps the two equal.
const USER_TEXT: &[(&str, &str)] = &[
    ("audio.bitDepth32Unsupported", "This track is 32-bit, but your DAC doesn't support 32-bit — turn off bit-perfect mode to play it"),
    ("audio.bitDepthUnsupported", "This track is 24-bit, but your DAC only supports 16-bit — turn off bit-perfect mode to play it"),
    ("audio.fileUnreadable", "This file couldn't be read"),
    ("audio.formatUnsupported", "Audio device does not support any compatible sample format"),
    ("audio.rateUnsupported", "DAC doesn't support {{detail}}kHz — turn off bit-perfect mode for compatibility"),
    ("auth.clientIdAndTokenRequired", "Client ID and refresh token are required"),
    ("auth.clientIdRequired", "Client ID is required"),
    ("auth.codeMissing", "TIDAL redirect did not include an authorization code"),
    ("auth.loginWindow", "Failed to create login window: {{detail}}"),
    ("auth.loginWindowSetup", "Failed to set up login window: {{detail}}"),
    ("auth.noCredentialsFound", "Could not find any credentials or tokens in the pasted text."),
    ("auth.pkceMissing", "PKCE credentials are not embedded in this build"),
    ("overlay.hostEmpty", "Host cannot be empty"),
    ("overlay.hostInvalid", "Invalid host address: {{detail}}"),
    ("overlay.portRange", "Port must be between 1024 and 65535"),
    ("profile.pictureTimedOut", "artwork processing timed out"),
    ("proxy.testFailed", "Connection failed: {{detail}}"),
    ("proxy.testNotConfigured", "No proxy configured — enable one before testing"),
    ("render.saveFailed", "Could not save the rendering mode"),
    ("render.trialRunning", "A rendering mode trial is still running"),
    ("scrobble.addressCredentials", "The server address can't contain a username or password"),
    ("scrobble.invalidToken", "Invalid token"),
    ("scrobble.noServer", "No ListenBrainz API at {{detail}}"),
    ("scrobble.notAuthorized", "SONE isn't authorized yet. Approve it in your browser, then try again."),
    ("scrobble.notConfigured", "{{detail}} not configured"),
    ("scrobble.unreachable", "Couldn't reach {{detail}}"),
    ("scrobble.unreachableViaProxy", "Couldn't reach {{detail}}. The proxy is on, so the request went through it."),
    ("update.busy", "An update is already in progress"),
    ("update.noAppImage", "The latest release has no AppImage update"),
    ("update.notAppImage", "SONE isn't running from an AppImage"),
    ("update.notWritable", "Can't update here: {{detail}} isn't writable. Download the new version from the release page."),
    ("update.unverifiable", "This build can't verify updates. Download the new version from the release page."),
];

fn english(code: &str, detail: Option<&str>) -> String {
    let text = USER_TEXT
        .iter()
        .find(|(c, _)| *c == code)
        .map_or(code, |(_, text)| text);
    text.replace("{{detail}}", detail.unwrap_or_default())
}

impl SoneError {
    pub fn user(code: &'static str) -> Self {
        SoneError::User { code, detail: None }
    }

    pub fn user_with(code: &'static str, detail: impl ToString) -> Self {
        SoneError::User {
            code,
            detail: Some(detail.to_string()),
        }
    }

    /// Returns true if this is a network/transport error.
    pub fn is_network(&self) -> bool {
        matches!(self, SoneError::Network(_))
    }

    /// Upstream is rate-limiting us. Never retry in a loop — a 429 is usually
    /// self-inflicted, so the fix is to stop asking.
    pub fn is_rate_limited(&self) -> bool {
        matches!(self, SoneError::Api { status: 429, .. })
    }

    /// This specific item cannot be played and no retry will change that.
    /// 404/410/451 are catalog/licensing terminal; a 401 is terminal only when
    /// its body carries a terminal playbackinfo sub-status.
    pub fn is_terminal_unplayable(&self) -> bool {
        match self {
            SoneError::Api {
                status: 404 | 410 | 451,
                ..
            } => true,
            SoneError::Api { status: 401, body } => crate::tidal_api::is_terminal_sub_status(body),
            _ => false,
        }
    }

    /// A log-safe message that omits API response bodies (which may carry
    /// account data for `/users/` and `/sessions` endpoints). Logs only the
    /// status for API errors; other variants carry no server response body.
    pub fn log_safe(&self) -> String {
        match self {
            SoneError::Api { status, .. } => format!("API error (status {status})"),
            other => other.to_string(),
        }
    }
}

impl From<std::io::Error> for SoneError {
    fn from(e: std::io::Error) -> Self {
        SoneError::Io(e.to_string())
    }
}

impl From<serde_json::Error> for SoneError {
    fn from(e: serde_json::Error) -> Self {
        SoneError::Parse(e.to_string())
    }
}

impl From<reqwest::Error> for SoneError {
    fn from(e: reqwest::Error) -> Self {
        // Shown to the user, and the URL can carry a search or a token.
        SoneError::Network(e.without_url().to_string())
    }
}

impl From<crate::updater::UpdateError> for SoneError {
    fn from(e: crate::updater::UpdateError) -> Self {
        use crate::updater::UpdateError;
        match e {
            UpdateError::NotWritable(dir) => {
                SoneError::user_with("update.notWritable", dir.display())
            }
            UpdateError::Busy => SoneError::user("update.busy"),
            other => SoneError::Update(other.user_message()),
        }
    }
}

impl From<tauri::Error> for SoneError {
    fn from(e: tauri::Error) -> Self {
        SoneError::Io(e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updater::UpdateError;

    #[test]
    fn user_errors_reach_the_frontend_as_code_and_detail() {
        assert_eq!(
            serde_json::to_value(SoneError::user_with("overlay.hostInvalid", "foo")).unwrap(),
            serde_json::json!({
                "kind": "User",
                "message": { "code": "overlay.hostInvalid", "detail": "foo" }
            })
        );
        assert_eq!(
            serde_json::to_value(SoneError::user("overlay.hostEmpty")).unwrap(),
            serde_json::json!({
                "kind": "User",
                "message": { "code": "overlay.hostEmpty", "detail": null }
            })
        );
    }

    #[tokio::test]
    async fn network_errors_leave_out_the_url() {
        let port = {
            let unused = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            unused.local_addr().unwrap().port()
        };
        let request = crate::proxy_http::ProxiedHttp::unproxied().client().unwrap();
        let failed = request
            .get(format!("http://127.0.0.1:{port}/search?token=secret"))
            .send()
            .await
            .unwrap_err();
        assert!(failed.to_string().contains("token=secret"));
        let err = SoneError::from(failed);
        assert!(matches!(&err, SoneError::Network(m) if m.starts_with("error sending request")));
        assert!(!err.to_string().contains("http"), "{err}");
    }

    #[test]
    fn user_errors_log_in_english() {
        let err = SoneError::user_with("overlay.hostInvalid", "foo");
        assert_eq!(err.to_string(), "Invalid host address: foo");
        assert_eq!(err.log_safe(), "Invalid host address: foo");
    }

    #[test]
    fn logged_text_matches_the_english_translation_file() {
        let file: serde_json::Value =
            serde_json::from_str(include_str!("../../src/i18n/locales/en/errors.json")).unwrap();
        let mut in_file: Vec<(String, String)> = Vec::new();
        for (group, texts) in file["backend"].as_object().unwrap() {
            for (name, text) in texts.as_object().unwrap() {
                in_file.push((format!("{group}.{name}"), text.as_str().unwrap().into()));
            }
        }
        let mut in_code: Vec<(String, String)> = USER_TEXT
            .iter()
            .map(|(code, text)| (code.to_string(), text.to_string()))
            .collect();
        in_file.sort();
        in_code.sort();
        assert_eq!(in_code, in_file);
    }

    #[test]
    fn our_own_update_messages_are_coded_and_the_rest_stay_technical() {
        let not_writable = SoneError::from(UpdateError::NotWritable("/opt/sone".into()));
        assert!(matches!(
            &not_writable,
            SoneError::User { code: "update.notWritable", detail: Some(d) } if d == "/opt/sone"
        ));
        assert_eq!(
            not_writable.to_string(),
            "Can't update here: /opt/sone isn't writable. Download the new version from the release page."
        );
        let busy = SoneError::from(UpdateError::Busy);
        assert!(matches!(
            busy,
            SoneError::User {
                code: "update.busy",
                ..
            }
        ));
        assert_eq!(busy.to_string(), "An update is already in progress");
        assert!(matches!(
            SoneError::from(UpdateError::BadSignature),
            SoneError::Update(m) if m == "The release signature did not verify"
        ));
    }

    #[test]
    fn an_overtaken_start_is_its_own_kind_of_error() {
        let error = SoneError::Superseded;
        assert!(!error.is_network() && !error.is_rate_limited() && !error.is_terminal_unplayable());
        assert_eq!(
            serde_json::to_value(&error).unwrap(),
            serde_json::json!({ "kind": "Superseded" })
        );
    }

    #[test]
    fn a_refused_local_song_is_its_own_kind_of_error_with_a_plain_message() {
        let error = SoneError::LocalTrack;
        assert!(!error.is_network() && !error.is_rate_limited() && !error.is_terminal_unplayable());
        assert_eq!(
            serde_json::to_value(&error).unwrap(),
            serde_json::json!({ "kind": "LocalTrack", "message": error.to_string() })
        );
    }
}
