use std::net::IpAddr;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::{StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::RwLock;

use crate::local::is_local_id;
use crate::proxy_http::{is_transport_failure, ProxiedHttp};
use crate::SoneError;

use super::{
    request_error, ScrobbleProvider, ScrobbleResult, ScrobbleTrack, NOW_PLAYING_TIMEOUT,
    SCROBBLE_TIMEOUT,
};

const API_BASE: &str = "https://api.listenbrainz.org";
const VALIDATE_PATH: &str = "/1/validate-token";
/// The user is waiting for this one answer, and ListenBrainz can be slow.
const VALIDATE_TIMEOUT: Duration = Duration::from_secs(60);

/// The API root of the server the user typed: ListenBrainz itself when empty,
/// no trailing slash or pasted `/1`, and without a scheme `https://`, or
/// `http://` for a host on the user's own network.
fn api_root(server: Option<&str>) -> String {
    let typed = server.unwrap_or_default().trim().trim_end_matches('/');
    let typed = typed
        .strip_suffix("/1")
        .unwrap_or(typed)
        .trim_end_matches('/');
    let root = if typed.is_empty() {
        return API_BASE.to_string();
    } else if typed.contains("://") {
        typed.to_string()
    } else {
        let scheme = if is_local_host(&host_of(typed)) {
            "http"
        } else {
            "https"
        };
        format!("{scheme}://{typed}")
    };
    // The website's own address has no API: that one is `API_BASE`.
    if matches!(
        host_of(&root).as_str(),
        "listenbrainz.org" | "www.listenbrainz.org"
    ) {
        API_BASE.to_string()
    } else {
        root
    }
}

/// The host of an address, in lower case: after the scheme and a `user@`,
/// before the port and the path.
fn host_of(address: &str) -> String {
    let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = match host.strip_prefix('[') {
        Some(ipv6) => ipv6.split(']').next().unwrap_or_default(),
        None => host.rsplit_once(':').map_or(host, |(host, _)| host),
    };
    host.to_ascii_lowercase()
}

/// A host on the user's own network, where a server rarely has a certificate.
fn is_local_host(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            let [a, b, ..] = ip.octets();
            // 100.64.0.0/10 is what Tailscale and other overlay networks use.
            ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || (a == 100 && b & 0xc0 == 64)
        }
        Ok(IpAddr::V6(ip)) => {
            let first = ip.segments()[0];
            ip.is_loopback() || first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80
        }
        Err(_) => {
            host == "localhost"
                || !host.contains('.')
                || LOCAL_SUFFIXES.iter().any(|s| host.ends_with(s))
        }
    }
}

/// Names that only exist on a home or office network.
const LOCAL_SUFFIXES: [&str; 7] = [
    ".local",
    ".lan",
    ".home",
    ".internal",
    ".home.arpa",
    ".localdomain",
    ".fritz.box",
];

fn no_server(api_base: &str) -> SoneError {
    SoneError::user_with("scrobble.noServer", api_base)
}

/// `cause` is technical and in English. With the proxy on, the message adds
/// that the request went through it, without saying it is at fault: a slow
/// server looks the same from here.
fn unreachable(api_base: &str, cause: &str, proxied: bool) -> SoneError {
    log::warn!("listenbrainz: could not reach {api_base}: {cause}");
    let code = if proxied {
        "scrobble.unreachableViaProxy"
    } else {
        "scrobble.unreachable"
    };
    SoneError::user_with(code, format!("{api_base} — {cause}"))
}

/// What went wrong underneath, without reqwest's own wrapping, and whether
/// it was the secure connection to the server itself.
fn root_cause(e: reqwest::Error) -> (String, bool) {
    let e = e.without_url();
    let mut cause: &dyn std::error::Error = &e;
    while let Some(next) = cause.source() {
        cause = next;
    }
    let text = cause.to_string();
    // OpenSSL words a certificate or protocol problem as
    // "error:0A000086:SSL routines:<function>:certificate verify failed:<file>:<line>:".
    let reason = match text.split(':').collect::<Vec<_>>().as_slice() {
        ["error", _, _, _, reason, ..] => Some(reason.to_string()),
        _ => None,
    };
    match reason {
        Some(reason) => (reason, true),
        None => (text, false),
    }
}

/// Something in front of the server answered for it: a reverse proxy, or the
/// proxy SONE sends its requests through.
fn is_gateway_error(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::BAD_GATEWAY | StatusCode::SERVICE_UNAVAILABLE | StatusCode::GATEWAY_TIMEOUT
    )
}

/// Sends a request and returns the address it asked beside the answer: an
/// answer from another address was redirected.
async fn ask(
    client: &reqwest::Client,
    request: reqwest::RequestBuilder,
) -> Result<(Url, reqwest::Response), reqwest::Error> {
    let request = request.build()?;
    let asked = request.url().clone();
    Ok((asked, client.execute(request).await?))
}

/// The API root an address of the token check belongs to.
fn api_root_of(validate_url: &Url) -> Option<String> {
    let root = validate_url
        .path()
        .trim_end_matches('/')
        .strip_suffix(VALIDATE_PATH)?;
    let mut api = validate_url.clone();
    api.set_path(root);
    api.set_query(None);
    api.set_fragment(None);
    Some(api.as_str().trim_end_matches('/').to_string())
}

enum Validated {
    User(String),
    /// The server answered from another address; this is its API root.
    MovedTo(String),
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
    http: ProxiedHttp,
    /// ListenBrainz itself, or a compatible server of the user's own.
    api_base: String,
}

impl ListenBrainzProvider {
    /// `server` is the user's own server, `None` for ListenBrainz itself.
    pub fn new(http: ProxiedHttp, server: Option<&str>) -> Self {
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

    /// Connect to the server the user typed and return the provider with its
    /// username. A server that redirects is asked again at the address it
    /// redirected to, and that address is kept: a redirect can drop the token,
    /// and it turns a submitted listen into a GET. `proxied` says whether
    /// SONE's proxy carries the request, for the message when nothing answers.
    pub async fn connect(
        http: ProxiedHttp,
        server: Option<&str>,
        token: &str,
        proxied: bool,
    ) -> Result<(Self, String), SoneError> {
        // A blocked proxy fails the connect outright rather than reaching the
        // server directly.
        let client = http
            .client()
            .map_err(|e| SoneError::ProxyBlocked { reason: e.cause })?;
        let mut api_base = api_root(server);
        // A name and password in the address cannot be sent beside the token,
        // and the address is shown and logged. Any `@` counts: an address
        // that does not parse can still hold a password.
        if api_base.contains('@') {
            return Err(SoneError::user("scrobble.addressCredentials"));
        }
        let username = match Self::validate_token(&client, &api_base, token, proxied).await? {
            Validated::User(name) => name,
            Validated::MovedTo(moved) => {
                api_base = moved;
                match Self::validate_token(&client, &api_base, token, proxied).await? {
                    Validated::User(name) => name,
                    Validated::MovedTo(_) => return Err(no_server(&api_base)),
                }
            }
        };
        let provider = Self {
            token: RwLock::new(Some(TokenData {
                token: token.to_string(),
                username: username.clone(),
            })),
            http,
            api_base,
        };
        Ok((provider, username))
    }

    async fn validate_token(
        client: &reqwest::Client,
        api_base: &str,
        token: &str,
        proxied: bool,
    ) -> Result<Validated, SoneError> {
        let request = client
            .get(format!("{api_base}{VALIDATE_PATH}"))
            .header("Authorization", format!("Token {token}"))
            .timeout(VALIDATE_TIMEOUT);
        let (asked, resp) = ask(client, request).await.map_err(|e| {
            if e.is_redirect() {
                no_server(api_base)
            } else if e.is_builder() {
                // Nothing was sent, so the proxy had no part in it.
                unreachable(api_base, &root_cause(e).0, false)
            } else if is_transport_failure(&e) {
                // The secure connection is made with the server, through
                // the proxy, so its failure is not the proxy's either.
                let (cause, with_server) = root_cause(e);
                unreachable(api_base, &cause, proxied && !with_server)
            } else {
                request_error("validate-token request", e)
            }
        })?;

        if asked != *resp.url() {
            let Some(moved) = api_root_of(resp.url()) else {
                return Err(no_server(api_base));
            };
            // At the same address only the path's spelling changed, the token
            // went along, and the answer is the one to read.
            if api_root_of(&asked).as_ref() != Some(&moved) {
                return Ok(Validated::MovedTo(moved));
            }
        }

        let status = resp.status();
        if matches!(status, StatusCode::NOT_FOUND | StatusCode::GONE) {
            return Err(no_server(api_base));
        }
        if is_gateway_error(status) {
            // The proxy only sees inside a request to an http address; one
            // to https is a tunnel, and its answers are the server's own.
            let by_proxy = proxied && !api_base.starts_with("https://");
            return Err(unreachable(api_base, &format!("HTTP {status}"), by_proxy));
        }
        let body: Value = match resp.json().await {
            Ok(body) => body,
            // A web page instead of an answer: the wrong address when the
            // request went through, otherwise only what the status says.
            Err(e) if e.is_decode() => {
                return Err(match status {
                    StatusCode::UNAUTHORIZED => SoneError::user("scrobble.invalidToken"),
                    s if s.is_success() => no_server(api_base),
                    s => SoneError::Scrobble(format!("validate-token failed: HTTP {s}")),
                })
            }
            Err(e) => return Err(request_error("validate-token parse", e)),
        };
        if status.is_success() && body.get("valid").is_none() {
            return Err(no_server(api_base));
        }

        Self::validated_username(status, &body).map(Validated::User)
    }

    fn validated_username(status: StatusCode, body: &Value) -> Result<String, SoneError> {
        let valid = body.get("valid").and_then(|v| v.as_bool());
        if valid == Some(false) || status == StatusCode::UNAUTHORIZED {
            return Err(SoneError::user("scrobble.invalidToken"));
        }
        if !status.is_success() || valid != Some(true) {
            let said = ["message", "error"]
                .iter()
                .find_map(|key| body.get(key).and_then(|m| m.as_str()));
            let msg = match said {
                Some(said) => said.to_string(),
                None => format!("HTTP {status}"),
            };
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
        });

        // By the id, so songs from the retry queue are covered too.
        if !track.track_id.is_some_and(is_local_id) {
            additional_info["music_service"] = json!("tidal.com");
        }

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
        if let Some(track_id) = track.track_id.filter(|&id| !is_local_id(id)) {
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

    /// `Err` is what to report when no usable answer came back.
    async fn submit(
        &self,
        listen_type: &str,
        payload: Vec<Value>,
    ) -> Result<Answer, ScrobbleResult> {
        let token = self
            .get_token()
            .await
            .map_err(|_| ScrobbleResult::Retryable("not authenticated".into()))?;

        let body = json!({
            "listen_type": listen_type,
            "payload": payload,
        });

        let client = self
            .http
            .client()
            .map_err(|e| ScrobbleResult::Unreachable(format!("proxy blocked: {}", e.cause)))?;
        let request = client
            .post(format!("{}/1/submit-listens", self.api_base))
            .header("Authorization", format!("Token {token}"))
            .header("Content-Type", "application/json")
            .json(&body)
            .timeout(if listen_type == "playing_now" {
                NOW_PLAYING_TIMEOUT
            } else {
                SCROBBLE_TIMEOUT
            });
        let (asked, resp) = ask(&client, request).await.map_err(|e| {
            let unanswered = is_transport_failure(&e);
            let text = format!("request failed: {}", e.without_url());
            if unanswered {
                ScrobbleResult::Unreachable(text)
            } else {
                ScrobbleResult::Retryable(text)
            }
        })?;

        let status = resp.status();
        let redirected = asked != *resp.url();
        let header = |name: &str| {
            let value = resp.headers().get(name)?.to_str().ok()?;
            Some(value.to_string())
        };
        let labelled_html =
            header("content-type").is_some_and(|t| t.to_ascii_lowercase().starts_with("text/html"));
        let reset_in = header("X-RateLimit-Reset-In");
        let body = resp.text().await.unwrap_or_default();

        // The API did not answer if a web page came back, or if the listen
        // was redirected (it goes on as a GET, or without the token) and then
        // refused. The listen is kept until the API is there again. Some
        // servers label their JSON as a web page, so the body decides.
        let suspect = labelled_html || redirected;
        let web_page =
            status.is_success() && suspect && serde_json::from_str::<Value>(&body).is_err();
        if web_page || (redirected && !status.is_success()) {
            return Err(ScrobbleResult::Unreachable(format!(
                "no ListenBrainz API answered (HTTP {status})"
            )));
        }
        if is_gateway_error(status) {
            return Err(ScrobbleResult::Unreachable(format!("HTTP {status}")));
        }

        Ok(Answer {
            status,
            reset_in,
            body,
        })
    }
}

/// What the API answered to a submitted listen.
struct Answer {
    status: StatusCode,
    reset_in: Option<String>,
    body: String,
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

        let status = match self.submit("playing_now", payload).await {
            Ok(answer) => answer.status,
            Err(result) => return result,
        };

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

        let answer = match self.submit(listen_type, payload).await {
            Ok(answer) => answer,
            Err(result) => return result,
        };

        let status = answer.status;

        if status.as_u16() == 401 {
            return ScrobbleResult::AuthError("unauthorized".into());
        }

        if status.as_u16() == 429 {
            let reset_in = answer.reset_in.as_deref().unwrap_or("unknown");
            return ScrobbleResult::Retryable(format!("rate limited, reset in {reset_in}s"));
        }

        if !status.is_success() {
            return ScrobbleResult::Retryable(format!("HTTP {status}: {}", answer.body));
        }

        ScrobbleResult::Ok
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;
    use crate::local::LOCAL_ID_BASE;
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

    fn info(track: &ScrobbleTrack) -> Value {
        ListenBrainzProvider::build_track_metadata(track)["additional_info"].take()
    }

    #[test]
    fn a_local_song_names_no_online_service() {
        let local = ScrobbleTrack {
            track_id: Some(LOCAL_ID_BASE),
            isrc: Some("USRC17607839".into()),
            recording_mbid: Some("mbid".into()),
            ..track(vec![])
        };
        // The retry queue keeps tracks as JSON.
        let queued = serde_json::to_string(&local).unwrap();
        let queued: ScrobbleTrack = serde_json::from_str(&queued).unwrap();
        for track in [local, queued] {
            let info = info(&track);
            assert_eq!(info.get("music_service"), None);
            assert_eq!(info.get("origin_url"), None);
            assert_eq!(info["isrc"], "USRC17607839");
            assert_eq!(info["recording_mbid"], "mbid");
            assert_eq!(info["media_player"], "SONE");
        }
    }

    #[test]
    fn an_online_song_names_its_service_and_page() {
        let online = ScrobbleTrack {
            track_id: Some(123),
            ..track(vec![])
        };
        let version = env!("CARGO_PKG_VERSION");
        assert_eq!(
            info(&online),
            json!({
                "media_player": "SONE",
                "media_player_version": version,
                "submission_client": "SONE",
                "submission_client_version": version,
                "music_service": "tidal.com",
                "origin_url": "https://listen.tidal.com/track/123",
                "duration": 200,
            })
        );
        // Queued before tracks carried their id.
        assert_eq!(info(&track(vec![]))["music_service"], "tidal.com");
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
            (
                "https://example.com/apis/lb/1",
                "https://example.com/apis/lb",
            ),
            ("http://192.168.1.1", "http://192.168.1.1"),
        ] {
            assert_eq!(api_root(Some(typed)), root, "{typed}");
        }
    }

    #[test]
    fn the_listenbrainz_website_means_listenbrainz_itself() {
        for typed in [
            "listenbrainz.org",
            "https://listenbrainz.org/",
            "www.listenbrainz.org",
            "https://ListenBrainz.org/1",
            "api.listenbrainz.org",
        ] {
            assert_eq!(api_root(Some(typed)), API_BASE, "{typed}");
        }
        assert_eq!(
            api_root(Some("listenbrainz.org.example.com")),
            "https://listenbrainz.org.example.com"
        );
    }

    #[tokio::test]
    async fn a_password_in_the_address_is_refused_and_not_repeated() {
        let port = serve_listenbrainz().await;
        for typed in [
            format!("http://bob:hunter2@127.0.0.1:{port}"),
            format!("bob@127.0.0.1:{}", refused_port().await),
            "https://bob:hun#ter2@nas".to_string(),
            "https://bob:hunter2@nas:80800".to_string(),
        ] {
            let Err(e) = connect(&typed).await else {
                panic!("connected to {typed}");
            };
            assert!(matches!(
                e,
                SoneError::User {
                    code: "scrobble.addressCredentials",
                    detail: None
                }
            ));
            assert!(!e.to_string().contains("bob"), "{e}");
        }
    }

    #[test]
    fn the_host_is_read_out_of_any_address() {
        for (address, host) in [
            ("nas", "nas"),
            ("NAS.lan:8080/api", "nas.lan"),
            ("http://192.168.1.5:8080", "192.168.1.5"),
            ("https://bob:pw@Example.com/1?x#y", "example.com"),
            ("[::1]:8080", "::1"),
            ("http://[fd00::1]/lb", "fd00::1"),
        ] {
            assert_eq!(host_of(address), host, "{address}");
        }
    }

    #[test]
    fn a_host_on_the_users_network_gets_http_without_a_scheme() {
        for (typed, root) in [
            ("192.168.1.5:8080", "http://192.168.1.5:8080"),
            ("10.0.0.2", "http://10.0.0.2"),
            ("100.101.102.103:8100", "http://100.101.102.103:8100"),
            ("localhost:8080/1", "http://localhost:8080"),
            ("[::1]:8080", "http://[::1]:8080"),
            ("nas:8080", "http://nas:8080"),
            ("music.local", "http://music.local"),
            ("nas.lan:8080", "http://nas.lan:8080"),
            ("nas.home.arpa", "http://nas.home.arpa"),
            ("music.internal", "http://music.internal"),
            ("nas.fritz.box", "http://nas.fritz.box"),
            ("lan.example.com", "https://lan.example.com"),
            ("8.8.8.8", "https://8.8.8.8"),
            ("https://192.168.1.5", "https://192.168.1.5"),
        ] {
            assert_eq!(api_root(Some(typed)), root, "{typed}");
        }
    }

    /// Answers every request with what `answer` makes of it and returns the port.
    async fn serve(answer: impl Fn(&str) -> String + Send + 'static) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = Vec::new();
                let mut buf = [0; 4096];
                while !request_is_whole(&request) {
                    match stream.read(&mut buf).await {
                        Ok(n) if n > 0 => request.extend_from_slice(&buf[..n]),
                        _ => break,
                    }
                }
                let reply = answer(&String::from_utf8_lossy(&request).to_lowercase());
                let _ = stream.write_all(reply.as_bytes()).await;
            }
        });
        port
    }

    fn request_is_whole(request: &[u8]) -> bool {
        let text = String::from_utf8_lossy(request).to_lowercase();
        let Some((head, body)) = text.split_once("\r\n\r\n") else {
            return false;
        };
        let length = head
            .lines()
            .find_map(|l| l.strip_prefix("content-length:"))
            .map_or(0, |l| l.trim().parse().unwrap());
        body.len() >= length
    }

    fn answer(status: &str, headers: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    const VALID: &str = r#"{"code":200,"valid":true,"user_name":"someone"}"#;

    /// A server that only knows the token `t`.
    async fn serve_listenbrainz() -> u16 {
        serve(|request| {
            if request.contains("authorization: token t") {
                answer("200 OK", "", VALID)
            } else {
                answer("401 Unauthorized", "", r#"{"code":401,"error":"no token"}"#)
            }
        })
        .await
    }

    async fn connect(server: &str) -> Result<(ListenBrainzProvider, String), SoneError> {
        ListenBrainzProvider::connect(ProxiedHttp::unproxied(), Some(server), "t", false).await
    }

    const HTML: &str = "Content-Type: text/html; charset=utf-8\r\n";

    async fn connect_error(status: &'static str, body: &'static str) -> SoneError {
        let port = serve(move |_| answer(status, "", body)).await;
        let Err(e) = connect(&format!("127.0.0.1:{port}")).await else {
            panic!("connected to {status}");
        };
        e
    }

    #[tokio::test]
    async fn connects_and_names_the_users_server() {
        let port = serve_listenbrainz().await;
        let (provider, username) = connect(&format!("127.0.0.1:{port}/1/")).await.unwrap();
        assert_eq!(username, "someone");
        assert_eq!(provider.username().await.as_deref(), Some("someone"));
        assert_eq!(provider.server(), Some(format!("http://127.0.0.1:{port}")));
    }

    /// The redirect goes to another port, as one from http to https does, so
    /// the token is dropped on the way and has to be sent again.
    #[tokio::test]
    async fn a_server_that_redirects_is_connected_at_its_new_address() {
        let real = serve_listenbrainz().await;
        let old = serve(move |_| {
            let to = format!("Location: http://127.0.0.1:{real}/lb/1/validate-token\r\n");
            answer("301 Moved Permanently", &to, "")
        })
        .await;
        let (provider, username) = connect(&format!("127.0.0.1:{old}")).await.unwrap();
        assert_eq!(username, "someone");
        assert_eq!(
            provider.server(),
            Some(format!("http://127.0.0.1:{real}/lb"))
        );
    }

    #[tokio::test]
    async fn a_redirect_to_a_web_page_is_no_listenbrainz_api() {
        let port = serve(|request| {
            if request.starts_with("get /login") {
                answer("200 OK", "", "<html>")
            } else {
                answer("302 Found", "Location: /login\r\n", "")
            }
        })
        .await;
        let typed = format!("http://127.0.0.1:{port}");
        assert!(matches!(
            connect(&typed).await,
            Err(SoneError::User { code: "scrobble.noServer", detail }) if detail.as_deref() == Some(typed.as_str())
        ));
    }

    #[tokio::test]
    async fn a_refused_token_is_not_a_wrong_address() {
        for (status, body) in [
            ("401 Unauthorized", "Unauthorized"),
            (
                "401 Unauthorized",
                r#"{"code":401,"error":"Invalid authorization token."}"#,
            ),
        ] {
            assert!(matches!(
                connect_error(status, body).await,
                SoneError::User {
                    code: "scrobble.invalidToken",
                    ..
                }
            ));
        }
    }

    /// The redirect adds a slash to the path, so the token went along and the
    /// answer is already the server's.
    #[tokio::test]
    async fn a_redirect_at_the_same_address_is_just_followed() {
        let port = serve(|request| {
            if request.starts_with("get /1/validate-token/ ")
                && request.contains("authorization: token t")
            {
                answer("200 OK", "", VALID)
            } else {
                answer(
                    "307 Temporary Redirect",
                    "Location: /1/validate-token/\r\n",
                    "",
                )
            }
        })
        .await;
        let typed = format!("http://127.0.0.1:{port}");
        let (provider, username) = connect(&typed).await.unwrap();
        assert_eq!(username, "someone");
        assert_eq!(provider.server(), Some(typed));
    }

    #[tokio::test]
    async fn a_failed_token_check_says_why() {
        for (status, body, expected) in [
            ("403 Forbidden", "<html>", "HTTP 403 Forbidden"),
            (
                "429 Too Many Requests",
                "<html>",
                "HTTP 429 Too Many Requests",
            ),
            (
                "429 Too Many Requests",
                r#"{"code":429,"error":"Slow down"}"#,
                "Slow down",
            ),
            (
                "500 Internal Server Error",
                r#"{"code":500}"#,
                "HTTP 500 Internal Server Error",
            ),
        ] {
            let expected = format!("validate-token failed: {expected}");
            assert!(matches!(
                connect_error(status, body).await,
                SoneError::Scrobble(m) if m == expected
            ));
        }
    }

    /// A reverse proxy in front of the server, or SONE's own proxy, answers
    /// like this when the server itself is out of reach.
    #[tokio::test]
    async fn a_gateway_answering_for_the_server_means_it_was_not_reached() {
        let port = serve(|_| answer("503 Service Unavailable", "", "<html>")).await;
        let typed = format!("http://127.0.0.1:{port}");
        let shown = format!("{typed} — HTTP 503 Service Unavailable");
        assert!(matches!(
            connect(&typed).await,
            Err(SoneError::User { code: "scrobble.unreachable", detail }) if detail.as_ref() == Some(&shown)
        ));

        let through_proxy =
            ListenBrainzProvider::connect(ProxiedHttp::unproxied(), Some(&typed), "t", true).await;
        assert!(matches!(
            through_proxy,
            Err(SoneError::User { code: "scrobble.unreachableViaProxy", detail }) if detail == Some(shown)
        ));
    }

    #[tokio::test]
    async fn an_address_that_cannot_be_asked_is_not_blamed_on_the_proxy() {
        let through_proxy =
            ListenBrainzProvider::connect(ProxiedHttp::unproxied(), Some("ftp://nas"), "t", true)
                .await;
        let Err(SoneError::User { code, detail }) = through_proxy else {
            panic!("connected over ftp");
        };
        assert_eq!(code, "scrobble.unreachable");
        assert!(detail.unwrap().starts_with("ftp://nas — "));
    }

    #[tokio::test]
    async fn a_web_page_or_a_missing_page_is_no_listenbrainz_api() {
        for (status, body) in [
            ("200 OK", "<html>"),
            ("200 OK", r#"{"status":"ok"}"#),
            ("404 Not Found", "{}"),
            ("410 Gone", "<html>"),
        ] {
            assert!(matches!(
                connect_error(status, body).await,
                SoneError::User {
                    code: "scrobble.noServer",
                    ..
                }
            ));
        }
    }

    async fn refused_port() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    }

    #[tokio::test]
    async fn a_server_that_does_not_answer_is_named_with_the_reason() {
        let typed = format!("127.0.0.1:{}", refused_port().await);
        let Err(SoneError::User { code, detail }) = connect(&typed).await else {
            panic!("connected to nothing");
        };
        assert_eq!(code, "scrobble.unreachable");
        let detail = detail.unwrap();
        assert!(
            detail.starts_with(&format!("http://{typed} — ")),
            "{detail}"
        );
        assert!(detail.contains("refused"), "{detail}");
    }

    #[tokio::test]
    async fn https_to_a_server_without_it_says_so() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let _ = stream.read(&mut [0; 4096]).await;
                let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
            }
        });
        let typed = format!("https://127.0.0.1:{port}");
        let Err(SoneError::User { code, detail }) = connect(&typed).await else {
            panic!("connected over https");
        };
        assert_eq!(code, "scrobble.unreachable");
        let detail = detail.unwrap();
        assert!(detail.starts_with(&format!("{typed} — ")), "{detail}");
        assert!(!detail.contains("timed out"), "{detail}");
        assert!(
            !detail.contains("error:") && !detail.contains(".c:"),
            "{detail}"
        );

        let through_proxy =
            ListenBrainzProvider::connect(ProxiedHttp::unproxied(), Some(&typed), "t", true).await;
        assert!(matches!(
            through_proxy,
            Err(SoneError::User {
                code: "scrobble.unreachable",
                ..
            })
        ));
    }

    async fn connected(port: u16) -> ListenBrainzProvider {
        let provider = ListenBrainzProvider::new(
            ProxiedHttp::unproxied(),
            Some(&format!("http://127.0.0.1:{port}")),
        );
        provider.set_token("t".into(), "someone".into()).await;
        provider
    }

    #[tokio::test]
    async fn a_listen_is_sent_with_the_token() {
        let port = serve(|request| {
            let sent = request.starts_with("post /1/submit-listens ")
                && request.contains("authorization: token t")
                && request.contains(r#""listen_type":"single""#);
            answer(if sent { "200 OK" } else { "400 Bad Request" }, "", "{}")
        })
        .await;
        assert!(matches!(scrobble_to(port).await, ScrobbleResult::Ok));
    }

    async fn scrobble_to(port: u16) -> ScrobbleResult {
        connected(port).await.scrobble(&[track(vec![])]).await
    }

    /// A redirected listen goes on as a GET, so what answers it is not the API.
    #[tokio::test]
    async fn a_redirected_listen_is_kept_whatever_answers_it() {
        for (status, headers, body) in [
            ("405 Method Not Allowed", "", "{}"),
            ("503 Service Unavailable", HTML, "<html>"),
            ("401 Unauthorized", "", "{}"),
            ("200 OK", HTML, "<html>"),
            ("200 OK", "", "Welcome"),
        ] {
            let port = serve(move |request| {
                if request.starts_with("post ") {
                    answer("302 Found", "Location: /elsewhere\r\n", "")
                } else {
                    answer(status, headers, body)
                }
            })
            .await;
            assert!(
                matches!(scrobble_to(port).await, ScrobbleResult::Unreachable(_)),
                "{status}"
            );
        }
    }

    #[tokio::test]
    async fn a_listen_redirected_with_its_method_kept_is_sent() {
        let port = serve(|request| {
            if request.starts_with("post /1/submit-listens/ ")
                && request.contains("authorization: token t")
            {
                answer("200 OK", "", r#"{"status":"ok"}"#)
            } else {
                answer(
                    "307 Temporary Redirect",
                    "Location: /1/submit-listens/\r\n",
                    "",
                )
            }
        })
        .await;
        assert!(matches!(scrobble_to(port).await, ScrobbleResult::Ok));
    }

    #[tokio::test]
    async fn a_web_page_is_not_a_listen_that_arrived() {
        let port = serve(|_| answer("200 OK", HTML, "<html>")).await;
        assert!(matches!(
            scrobble_to(port).await,
            ScrobbleResult::Unreachable(_)
        ));
    }

    #[tokio::test]
    async fn an_answer_only_labelled_as_a_web_page_is_a_listen_that_arrived() {
        let port = serve(|_| answer("200 OK", HTML, r#"{"status":"ok"}"#)).await;
        assert!(matches!(scrobble_to(port).await, ScrobbleResult::Ok));
    }

    #[tokio::test]
    async fn a_listen_nothing_answers_is_not_an_attempt() {
        assert!(matches!(
            scrobble_to(refused_port().await).await,
            ScrobbleResult::Unreachable(_)
        ));
        let gateway = serve(|_| answer("502 Bad Gateway", HTML, "<html>")).await;
        assert!(matches!(
            scrobble_to(gateway).await,
            ScrobbleResult::Unreachable(_)
        ));
    }

    #[tokio::test]
    async fn a_listen_the_server_refuses_is_an_attempt() {
        for status in ["500 Internal Server Error", "429 Too Many Requests"] {
            let port = serve(move |_| answer(status, "", "{}")).await;
            assert!(
                matches!(scrobble_to(port).await, ScrobbleResult::Retryable(_)),
                "{status}"
            );
        }
    }

    #[tokio::test]
    async fn a_listen_with_a_refused_token_asks_to_connect_again() {
        let port = serve(|_| answer("401 Unauthorized", "", "{}")).await;
        assert!(matches!(
            scrobble_to(port).await,
            ScrobbleResult::AuthError(_)
        ));
    }

    /// ListenBrainz refuses a listen with both fields, and some compatible
    /// servers read only `duration`.
    #[test]
    fn sends_the_duration_in_seconds_only() {
        let meta = ListenBrainzProvider::build_track_metadata(&track(vec![]));
        assert_eq!(meta["additional_info"]["duration"], 200);
        assert!(meta["additional_info"].get("duration_ms").is_none());
    }

    #[test]
    fn a_rejected_token_has_its_own_message() {
        let answer = json!({ "code": 200, "message": "Token invalid.", "valid": false });
        assert!(matches!(
            ListenBrainzProvider::validated_username(StatusCode::OK, &answer),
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
                StatusCode::SERVICE_UNAVAILABLE,
                &answer
            ),
            Err(SoneError::Scrobble(m)) if m == "validate-token failed: Service unavailable"
        ));
    }

    #[test]
    fn a_valid_token_gives_the_username() {
        let answer = json!({ "code": 200, "valid": true, "user_name": "someone" });
        assert_eq!(
            ListenBrainzProvider::validated_username(StatusCode::OK, &answer).unwrap(),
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
