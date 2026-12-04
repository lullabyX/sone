use base64::Engine;
use rand::RngExt;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::sync::Mutex;
use std::sync::OnceLock;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

use crate::tidal_api::{AuthTokens, DeviceAuthResponse};
use crate::AppState;
use crate::AuthMethod;
use crate::Settings;
use crate::SoneError;

/// Check if the given credentials match the embedded device-code defaults.
fn are_embedded_defaults(id: &str, secret: &str) -> bool {
    crate::embedded_config::has_stream_keys()
        && id == crate::embedded_config::stream_key_a()
        && secret == crate::embedded_config::stream_key_b()
}

/// Check if the given credentials match the embedded PKCE defaults.
fn are_embedded_pkce_defaults(id: &str, secret: &str) -> bool {
    crate::embedded_config::has_pkce_keys()
        && id == crate::embedded_config::stream_key_c()
        && secret == crate::embedded_config::stream_key_d()
}

/// Resolve credentials from saved settings, falling back to embedded defaults
/// matching the saved auth_method (LoginCode → device-code pair, Pkce → PKCE pair).
fn resolve_credentials(settings: &Settings) -> (String, String) {
    if !settings.client_id.is_empty() {
        return (settings.client_id.clone(), settings.client_secret.clone());
    }
    match settings.auth_method {
        AuthMethod::Pkce if crate::embedded_config::has_pkce_keys() => (
            crate::embedded_config::stream_key_c(),
            crate::embedded_config::stream_key_d(),
        ),
        _ => (
            crate::embedded_config::stream_key_a(),
            crate::embedded_config::stream_key_b(),
        ),
    }
}

/// Extract a value for `key=<value>` from URL-encoded / form-data text.
fn extract_form_value(text: &str, key: &str) -> Option<String> {
    let pattern = format!("{}=", key);
    let start = text.find(&pattern)? + pattern.len();
    let rest = &text[start..];
    let end = rest
        .find(|c: char| c == '&' || c == '"' || c == '\'' || c.is_whitespace())
        .unwrap_or(rest.len());
    let value = &rest[..end];
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

/// Extract a value for `"key": "value"` from JSON-like text.
fn extract_json_value(text: &str, key: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let pat = format!("{q}{key}{q}", q = quote, key = key);
        if let Some(key_pos) = text.find(pat.as_str()) {
            let after_key = &text[key_pos + pat.len()..];
            let trimmed = after_key.trim_start();
            let trimmed = if let Some(rest) = trimmed
                .strip_prefix(':')
                .or_else(|| trimmed.strip_prefix('='))
            {
                rest.trim_start()
            } else {
                continue;
            };
            for vq in ['"', '\''] {
                if trimmed.starts_with(vq) {
                    if let Some(end) = trimmed[1..].find(vq) {
                        let value = &trimmed[1..1 + end];
                        if !value.is_empty() {
                            return Some(value.to_string());
                        }
                    }
                }
            }
        }
    }
    None
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ParsedTokens {
    client_id: Option<String>,
    client_secret: Option<String>,
    refresh_token: Option<String>,
    access_token: Option<String>,
}

const PKCE_REDIRECT_URI: &str = "https://tidal.com/android/login/auth";

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PkceAuthParams {
    authorize_url: String,
    code_verifier: String,
    client_unique_key: String,
}

#[tauri::command]
pub fn greet(name: &str) -> String {
    format!("Hello, {}! You've been greeted from Rust!", name)
}

#[tauri::command]
pub async fn load_saved_auth(state: State<'_, AppState>) -> Result<Option<AuthTokens>, SoneError> {
    log::debug!("[load_saved_auth]: path={:?}", state.settings_path);
    if let Some(settings) = state.load_settings() {
        log::debug!(
            "[load_saved_auth]: auth_tokens present: {}, has_credentials: {}",
            settings.auth_tokens.is_some(),
            !settings.client_id.is_empty()
        );
        if let Some(ref tokens) = settings.auth_tokens {
            let (id, secret) = resolve_credentials(&settings);
            let mut client = state.tidal_client.lock().await;
            client.tokens = Some(tokens.clone());
            client.set_credentials(&id, &secret);
            // Fetch session info to populate country_code for search
            match client.get_session_info().await {
                Ok(_) => log::debug!("[load_saved_auth]: tokens restored, country_code: {}", client.country_code),
                Err(e) => log::debug!("[load_saved_auth]: tokens restored but session info failed (will use default country_code): {}", e),
            }
            return Ok(Some(tokens.clone()));
        }
    } else {
        log::debug!("[load_saved_auth]: no settings file found");
    }
    Ok(None)
}

/// Returns saved client credentials so the Login page can pre-fill the advanced view.
/// Only returns user-provided credentials, never embedded defaults.
#[tauri::command]
pub fn get_saved_credentials(state: State<'_, AppState>) -> Result<(String, String), SoneError> {
    log::debug!("[get_saved_credentials]");
    if let Some(settings) = state.load_settings() {
        Ok((settings.client_id, settings.client_secret))
    } else {
        Ok((String::new(), String::new()))
    }
}

/// Returns the embedded default credentials (for the simple login flow).
/// Returns empty strings if only placeholders are compiled in.
#[tauri::command]
pub fn get_default_credentials() -> Result<(String, String), SoneError> {
    log::debug!("[get_default_credentials]");
    if crate::embedded_config::has_stream_keys() {
        Ok((
            crate::embedded_config::stream_key_a(),
            crate::embedded_config::stream_key_b(),
        ))
    } else {
        Ok((String::new(), String::new()))
    }
}

/// Whether embedded PKCE credentials are compiled in.
#[tauri::command]
pub fn has_pkce_defaults() -> Result<bool, SoneError> {
    Ok(crate::embedded_config::has_pkce_keys())
}

#[tauri::command(rename_all = "camelCase")]
pub fn parse_token_data(raw_text: String) -> Result<ParsedTokens, SoneError> {
    let text = raw_text.trim();
    let form_id = extract_form_value(text, "client_id");
    let form_secret = extract_form_value(text, "client_secret");
    let form_refresh = extract_form_value(text, "refresh_token");
    let json_id = extract_json_value(text, "client_id");
    let json_secret = extract_json_value(text, "client_secret");
    let json_refresh = extract_json_value(text, "refresh_token");
    let json_access = extract_json_value(text, "access_token");

    let client_id = form_id.or(json_id);
    let client_secret = form_secret.or(json_secret);
    let refresh_token = form_refresh.or(json_refresh);
    let access_token = json_access;

    if client_id.is_none() && refresh_token.is_none() && access_token.is_none() {
        return Err(SoneError::Parse(
            "Could not find any credentials or tokens in the pasted text.".into(),
        ));
    }
    Ok(ParsedTokens {
        client_id,
        client_secret,
        refresh_token,
        access_token,
    })
}

#[tauri::command(rename_all = "camelCase")]
pub async fn import_session(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    client_id: String,
    client_secret: String,
    refresh_token: String,
    access_token: Option<String>,
) -> Result<AuthTokens, SoneError> {
    log::debug!(
        "[import_session]: client_id={}",
        &client_id[..client_id.len().min(8)]
    );
    if client_id.is_empty() || refresh_token.is_empty() {
        return Err(SoneError::NotConfigured(
            "Client ID and refresh token are required".into(),
        ));
    }
    let mut client = state.tidal_client.lock().await;
    client.set_credentials(&client_id, &client_secret);

    let final_tokens = if let Some(at) = access_token.filter(|s| !s.is_empty()) {
        let tokens = AuthTokens {
            access_token: at,
            refresh_token: refresh_token.clone(),
            expires_in: 86400,
            token_type: "Bearer".to_string(),
            user_id: None,
        };
        client.tokens = Some(tokens.clone());
        let user_id = client.get_session_info().await.ok();
        let tokens = AuthTokens { user_id, ..tokens };
        client.tokens = Some(tokens.clone());
        tokens
    } else {
        client.tokens = Some(AuthTokens {
            access_token: String::new(),
            refresh_token: refresh_token.clone(),
            expires_in: 0,
            token_type: "Bearer".to_string(),
            user_id: None,
        });
        let tokens = client.refresh_token().await?;
        // Refresh the session country for the refresh-only path too.
        if let Err(e) = client.get_session_info().await {
            log::warn!("session country refresh failed: {}", e.log_safe());
        }
        tokens
    };

    state.update_settings_or_reset(|s| {
        s.auth_tokens = Some(final_tokens.clone());
        // Only persist user-provided credentials, not embedded defaults
        if !are_embedded_defaults(&client_id, &client_secret) {
            s.client_id = client_id;
            s.client_secret = client_secret;
        }
    })?;

    restore_session_services(&app).await;

    Ok(final_tokens)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn start_device_auth(
    state: State<'_, AppState>,
    client_id: String,
    client_secret: String,
) -> Result<DeviceAuthResponse, SoneError> {
    log::debug!("[start_device_auth]");
    let mut client = state.tidal_client.lock().await;
    client.set_credentials(&client_id, &client_secret);
    client.start_device_auth().await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn poll_device_auth(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    device_code: String,
    client_id: String,
    client_secret: String,
) -> Result<Option<AuthTokens>, SoneError> {
    log::debug!("[poll_device_auth]");
    let mut client = state.tidal_client.lock().await;
    client.set_credentials(&client_id, &client_secret);

    match client.poll_device_token(&device_code).await? {
        Some(tokens) => {
            // Refresh the session country for the now-logged-in account.
            if let Err(e) = client.get_session_info().await {
                log::warn!("session country refresh failed: {}", e.log_safe());
            }

            // Save tokens and credentials
            state.update_settings_or_reset(|s| {
                s.auth_tokens = Some(tokens.clone());
                s.auth_method = AuthMethod::LoginCode;
                // Only persist user-provided credentials, not embedded defaults
                if !are_embedded_defaults(&client_id, &client_secret) {
                    s.client_id = client_id;
                    s.client_secret = client_secret;
                } else {
                    s.client_id = String::new();
                    s.client_secret = String::new();
                }
            })?;

            // restore_session_services does not lock tidal_client, so calling
            // it while `client` is still in scope is safe (no re-entrant lock).
            restore_session_services(&app).await;

            Ok(Some(tokens))
        }
        None => Ok(None), // Still pending
    }
}

#[tauri::command]
pub async fn refresh_tidal_auth(state: State<'_, AppState>) -> Result<AuthTokens, SoneError> {
    log::debug!("[refresh_tidal_auth]");
    let mut client = state.tidal_client.lock().await;
    // refresh_token persists the new tokens via the client's persist hook.
    client.refresh_token().await
}

fn build_pkce_params(client_id: &str) -> PkceAuthParams {
    let mut rng = rand::rng();
    let random_bytes: [u8; 32] = rng.random();
    let code_verifier = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random_bytes);

    let mut hasher = Sha256::new();
    hasher.update(code_verifier.as_bytes());
    let code_challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(hasher.finalize());

    let client_unique_key = format!("{:016x}", rng.random::<u64>());

    let authorize_url = format!(
        "https://login.tidal.com/authorize?response_type=code&redirect_uri={}&client_id={}&lang=EN&appMode=android&client_unique_key={}&code_challenge={}&code_challenge_method=S256&restrict_signup=true",
        "https%3A%2F%2Ftidal.com%2Fandroid%2Flogin%2Fauth",
        client_id,
        client_unique_key,
        code_challenge,
    );

    PkceAuthParams {
        authorize_url,
        code_verifier,
        client_unique_key,
    }
}

#[tauri::command(rename_all = "camelCase")]
pub fn start_pkce_auth(client_id: String) -> Result<PkceAuthParams, SoneError> {
    log::debug!("[start_pkce_auth]");
    if client_id.is_empty() {
        return Err(SoneError::NotConfigured("Client ID is required".into()));
    }
    Ok(build_pkce_params(&client_id))
}

#[tauri::command(rename_all = "camelCase")]
pub async fn complete_pkce_auth(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    code: String,
    code_verifier: String,
    client_unique_key: String,
    client_id: String,
    client_secret: String,
) -> Result<AuthTokens, SoneError> {
    log::debug!("[complete_pkce_auth]");
    let mut client = state.tidal_client.lock().await;
    client.set_credentials(&client_id, &client_secret);
    let tokens = client
        .exchange_pkce_code(&code, &code_verifier, PKCE_REDIRECT_URI, &client_unique_key)
        .await?;

    // Refresh the session country for the now-logged-in account.
    if let Err(e) = client.get_session_info().await {
        log::warn!("session country refresh failed: {}", e.log_safe());
    }

    // Save tokens and credentials
    state.update_settings_or_reset(|s| {
        s.auth_tokens = Some(tokens.clone());
        s.auth_method = AuthMethod::Pkce;
        s.legacy_auth_notice_count = 0;
        // Only persist user-provided credentials, not embedded defaults
        if !are_embedded_pkce_defaults(&client_id, &client_secret)
            && !are_embedded_defaults(&client_id, &client_secret)
        {
            s.client_id = client_id;
            s.client_secret = client_secret;
        } else {
            s.client_id = String::new();
            s.client_secret = String::new();
        }
    })?;

    restore_session_services(&app).await;

    Ok(tokens)
}

#[tauri::command]
pub async fn logout(state: State<'_, AppState>) -> Result<(), SoneError> {
    log::debug!("[logout]");

    // Purge scrobbling: in-memory providers + now-playing + retry queue.
    // Done before stopping playback so the interrupted track is not scrobbled.
    state.scrobble_manager.disconnect_all().await;
    state.tidal_reporter.clear().await;

    // Stop playback: tear down the pipeline + clear MPRIS/Discord now-playing.
    crate::commands::playback::stop_playback(state.inner())
        .await
        .ok();

    // Disconnect Discord RPC (close the IPC socket).
    state
        .discord
        .send(crate::discord::DiscordCommand::Disconnect);

    // Stop the MCP server (cancel its task, drop the listener).
    if let Some(handle) = state.mcp_handle.lock().await.take() {
        handle.shutdown().await;
    }

    // Release the sleep and screen locks playback had held.
    state.idle_inhibitor.lock().await.uninhibit().await;

    // Clear the Tidal session: tokens + cached country. Preserve login
    // credentials (client_id/secret) for the next login.
    {
        let mut client = state.tidal_client.lock().await;
        client.tokens = None;
        client.country_code = "US".to_string();
    }

    // Clear auth tokens + purge scrobble creds from settings; keep the rest
    // (audio prefs, Discord/MCP settings, mcp_token).
    match state.read_settings() {
        Ok(Some(_)) => {
            if let Err(e) = state.update_settings(|s| {
                s.auth_tokens = None;
                s.last_track_id = None;
                s.scrobble = Default::default();
            }) {
                log::warn!("Failed to clear the session from settings: {e}");
            }
        }
        Ok(None) => {}
        // Can't clear the tokens inside a file we can't read; move it out of
        // the way (kept for recovery) so the next launch is signed out.
        Err(_) => state.set_aside_settings(),
    }

    // Clear all cached data.
    state.disk_cache.clear().await;

    Ok(())
}

/// Re-arm session-bound background services after a successful login. Mirrors
/// what app startup does: reconnect Discord (if enabled) and (re)start the MCP
/// server (if enabled). Intentionally does NOT re-register scrobblers (logout
/// purges them) and does NOT lock `tidal_client` (callers hold that lock).
pub(crate) async fn restore_session_services(app: &AppHandle) {
    let state = app.state::<AppState>();
    let discord_rpc = state.load_settings().map(|s| s.discord_rpc).unwrap_or(false);
    if discord_rpc {
        state
            .discord
            .send(crate::discord::DiscordCommand::Connect);
    }
    crate::mcp::ensure_mcp_started(app).await;
}

/// Returns `true` and increments the persisted counter when the user is on
/// the legacy device-code auth and we've shown the notice fewer than 5
/// times. Returns `false` otherwise (PKCE users, unauthenticated, cap hit).
/// Atomic: callers can show the toast unconditionally on a `true` return.
const LEGACY_AUTH_NOTICE_LIMIT: u8 = 3;

#[tauri::command]
pub fn consume_legacy_auth_notice(state: State<'_, AppState>) -> Result<bool, SoneError> {
    let show = |s: &crate::Settings| {
        s.auth_tokens.is_some()
            && s.auth_method == AuthMethod::LoginCode
            && s.legacy_auth_notice_count < LEGACY_AUTH_NOTICE_LIMIT
    };
    if !state.load_settings().is_some_and(|s| show(&s)) {
        return Ok(false);
    }
    state.update_settings(|s| {
        if !show(s) {
            return false;
        }
        s.legacy_auth_notice_count = s.legacy_auth_notice_count.saturating_add(1);
        true
    })
}

#[tauri::command]
pub async fn get_session_user_id(state: State<'_, AppState>) -> Result<u64, SoneError> {
    log::debug!("[get_session_user_id]");
    let mut client = state.tidal_client.lock().await;
    client.get_session_info().await
}

// ==================== Embedded-credential PKCE flow ====================
//
// `start_pkce_auth` / `complete_pkce_auth` above are for the user-supplied
// custom-credentials path. The commands below use the embedded PKCE
// credentials (`stream_key_c/d`) and never expose them to the frontend.

/// In-flight PKCE state shared between the navigation handler and the
/// window-close handler, so we can distinguish "user closed window before
/// completing" from "callback fired and consumed the params".
struct PendingPkce {
    code_verifier: String,
    client_unique_key: String,
}

fn pending_pkce_slot() -> &'static Mutex<Option<PendingPkce>> {
    static SLOT: OnceLock<Mutex<Option<PendingPkce>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// Called by `on_window_event` in lib.rs when the PKCE login window closes.
/// If params are still pending, emit a cancel event; otherwise no-op.
pub fn on_pkce_window_closed(app: &AppHandle) {
    let still_pending = pending_pkce_slot().lock().unwrap().take().is_some();
    if still_pending {
        let _ = app.emit("pkce-login-cancelled", ());
    }
}

/// The TV sign-in window has no close button the remote can reach, so its
/// Back keys navigate here and `on_navigation` closes the window instead.
const PKCE_TV_CANCEL_URL: &str = "https://sone.invalid/tv-login-cancel";

fn is_pkce_tv_cancel(url: &tauri::Url) -> bool {
    url.as_str().split(['?', '#']).next() == Some(PKCE_TV_CANCEL_URL)
}

/// A sign-in page load that failed for a reason other than our own refusals
/// (cancel URL, intercepted redirect) or a cancelled/blocked navigation.
fn pkce_load_failure_is_offline(failing_uri: &str, benign: bool) -> bool {
    if benign || failing_uri.starts_with(PKCE_TV_CANCEL_URL) {
        return false;
    }
    match failing_uri.parse::<tauri::Url>() {
        Ok(url) => !(url.host_str() == Some("tidal.com") && url.path() == "/android/login/auth"),
        Err(_) => true,
    }
}

/// Back keys, and (top frame only, as the app's own poller does not run in
/// this window) a gamepad's B / Circle, which WebKitGTK reports as button 1.
fn pkce_tv_cancel_script() -> String {
    format!(
        r#"window.addEventListener("keydown", function (e) {{
  if (e.key === "Escape" || e.key === "BrowserBack" || e.key === "GoBack") {{
    e.preventDefault();
    location.href = "{PKCE_TV_CANCEL_URL}";
  }}
}}, true);
if (window.self === window.top && typeof navigator.getGamepads === "function") {{
  (function () {{
    var frame = null;
    var wasDown = false;
    function read() {{
      var pads = [];
      try {{ pads = navigator.getGamepads() || []; }} catch (e) {{}}
      var any = false, down = false;
      for (var i = 0; i < pads.length; i++) {{
        var p = pads[i];
        if (!p) continue;
        any = true;
        if (p.buttons[1] && p.buttons[1].pressed) down = true;
      }}
      return {{ any: any, down: down }};
    }}
    function stop() {{
      if (frame !== null) cancelAnimationFrame(frame);
      frame = null;
      wasDown = false;
    }}
    function tick() {{
      frame = null;
      var s = read();
      if (!s.any) return stop();
      if (s.down && !wasDown) {{
        stop();
        location.href = "{PKCE_TV_CANCEL_URL}";
        return;
      }}
      wasDown = s.down;
      frame = requestAnimationFrame(tick);
    }}
    function start() {{
      if (frame === null) frame = requestAnimationFrame(tick);
    }}
    // WebKit shows a page its pads on their first press, so the press that
    // connects counts; a B already held when the page loads does not.
    window.addEventListener("gamepadconnected", start);
    var now = read();
    if (now.any) {{
      wasDown = now.down;
      start();
    }}
  }})();
}}"#
    )
}

async fn finish_embedded_pkce(
    app: AppHandle,
    code: String,
    code_verifier: String,
    client_unique_key: String,
) -> Result<AuthTokens, SoneError> {
    let state = app.state::<AppState>();
    let client_id = crate::embedded_config::stream_key_c();
    let client_secret = crate::embedded_config::stream_key_d();

    let mut client = state.tidal_client.lock().await;
    client.set_credentials(&client_id, &client_secret);
    let tokens = client
        .exchange_pkce_code(&code, &code_verifier, PKCE_REDIRECT_URI, &client_unique_key)
        .await?;

    // Refresh the session country for the now-logged-in account.
    if let Err(e) = client.get_session_info().await {
        log::warn!("session country refresh failed: {}", e.log_safe());
    }

    state.update_settings_or_reset(|s| {
        s.auth_tokens = Some(tokens.clone());
        s.auth_method = AuthMethod::Pkce;
        s.legacy_auth_notice_count = 0;
        s.client_id = String::new();
        s.client_secret = String::new();
    })?;

    // Covers both the embedded-webview path and complete_pkce_browser_login.
    restore_session_services(&app).await;

    Ok(tokens)
}

/// Open an embedded webview window pointed at Tidal's PKCE login. The
/// navigation handler intercepts the redirect to
/// `https://tidal.com/android/login/auth?code=...`, exchanges the code
/// for tokens using embedded credentials, persists them, closes the
/// window, and emits `pkce-login-success` (or `pkce-login-error` /
/// `pkce-login-cancelled` on failure paths).
///
/// `zoom` (TV mode) opens the window maximized with its page scaled up, so
/// the sign-in form is readable from the couch.
#[tauri::command]
pub async fn start_pkce_login_window(app: AppHandle, zoom: Option<f64>) -> Result<(), SoneError> {
    log::debug!("[start_pkce_login_window]");
    if !crate::embedded_config::has_pkce_keys() {
        return Err(SoneError::NotConfigured(
            "PKCE credentials are not embedded in this build".into(),
        ));
    }
    let client_id = crate::embedded_config::stream_key_c();
    let params = build_pkce_params(&client_id);

    // Park the verifier+key for the navigation handler (and for the
    // close-event handler to detect cancellation).
    {
        let mut slot = pending_pkce_slot().lock().unwrap();
        *slot = Some(PendingPkce {
            code_verifier: params.code_verifier.clone(),
            client_unique_key: params.client_unique_key.clone(),
        });
    }

    // Replace any pre-existing window with the same label.
    if let Some(existing) = app.get_webview_window("pkce-login") {
        let _ = existing.close();
    }

    let url: tauri::Url = params
        .authorize_url
        .parse()
        .map_err(|e| SoneError::Parse(format!("invalid authorize URL: {}", e)))?;
    // Start blank so the webview is configured before the login page loads.
    let blank: tauri::Url = "about:blank"
        .parse()
        .map_err(|e| SoneError::Parse(format!("invalid blank URL: {}", e)))?;

    let app_for_handler = app.clone();
    let mut builder = WebviewWindowBuilder::new(&app, "pkce-login", WebviewUrl::External(blank))
        .title("Sign in to TIDAL")
        .inner_size(1024.0, 768.0)
        .center()
        .resizable(true)
        .always_on_top(true)
        .maximized(zoom.is_some())
        .on_navigation(move |url: &tauri::Url| -> bool {
            if is_pkce_tv_cancel(url) {
                let app = app_for_handler.clone();
                tauri::async_runtime::spawn(async move {
                    if let Some(w) = app.get_webview_window("pkce-login") {
                        let _ = w.close();
                    }
                });
                return false;
            }
            if url.host_str() == Some("tidal.com") && url.path() == "/android/login/auth" {
                let code = url
                    .query_pairs()
                    .find(|(k, _)| k == "code")
                    .map(|(_, v)| v.into_owned());
                let pending = pending_pkce_slot().lock().unwrap().take();
                if let (Some(code), Some(p)) = (code, pending) {
                    let app = app_for_handler.clone();
                    tauri::async_runtime::spawn(async move {
                        let result = finish_embedded_pkce(
                            app.clone(),
                            code,
                            p.code_verifier,
                            p.client_unique_key,
                        )
                        .await;
                        if let Some(win) = app.get_webview_window("pkce-login") {
                            let _ = win.close();
                        }
                        match result {
                            Ok(tokens) => {
                                let _ = app.emit("pkce-login-success", &tokens);
                            }
                            Err(e) => {
                                let _ = app.emit("pkce-login-error", format!("{}", e));
                            }
                        }
                    });
                    return false;
                }
                // Code missing — surface an error and let nav happen so
                // the user can see what TIDAL returned.
                let _ = app_for_handler.emit(
                    "pkce-login-error",
                    "Tidal redirect did not include an authorization code".to_string(),
                );
            }
            true
        });
    // All frames: a key pressed inside a cross-origin iframe (e.g. a captcha)
    // never reaches a top-frame listener.
    if zoom.is_some() {
        builder = builder.initialization_script_for_all_frames(pkce_tv_cancel_script());
    }
    let window = builder
        .build()
        .map_err(|e| SoneError::NotConfigured(format!("Failed to create login window: {}", e)))?;

    #[cfg(target_os = "linux")]
    crate::webview_proxy_auth::install_window(&window);

    if let Some(z) = zoom {
        let _ = window.set_zoom(z.clamp(1.0, 4.0));
    }

    // The login page's DataDome bot check enumerates media devices; inside
    // Flatpak that makes WebKit request camera access via the portal. Login
    // needs no media, so disable it and deny any other permission request.
    #[cfg(target_os = "linux")]
    {
        use webkit2gtk::{PermissionRequestExt, SettingsExt, WebViewExt};
        let authorize_url = url.to_string();
        let tv = zoom.is_some();
        let app_for_failure = app.clone();
        if let Err(e) = window.with_webview(move |webview| {
            let wv: webkit2gtk::WebView = webview.inner();
            if let Some(settings) = WebViewExt::settings(&wv) {
                settings.set_enable_media_stream(false);
            }
            wv.connect_permission_request(|_wv, request| {
                request.deny();
                true
            });
            // TV only: the desktop window keeps WebKit's own error page.
            if tv {
                wv.connect_load_failed(move |_wv, _event, uri, err| {
                    let benign = err.matches(webkit2gtk::NetworkError::Cancelled)
                        || err.is::<webkit2gtk::PolicyError>();
                    if pkce_load_failure_is_offline(uri, benign) {
                        // Taken first, so the close does not also report a cancel.
                        pending_pkce_slot().lock().unwrap().take();
                        let app = app_for_failure.clone();
                        tauri::async_runtime::spawn(async move {
                            if let Some(w) = app.get_webview_window("pkce-login") {
                                let _ = w.close();
                            }
                            let _ = app.emit("pkce-login-offline", ());
                        });
                    }
                    false
                });
            }
            wv.load_uri(&authorize_url);
        }) {
            let _ = window.close();
            return Err(SoneError::NotConfigured(format!(
                "Failed to set up login window: {}",
                e
            )));
        }
    }

    Ok(())
}

/// Failsafe: open the PKCE auth URL in the user's default browser using
/// embedded credentials. The frontend later submits the redirect URL via
/// `complete_pkce_browser_login`. The client_id is never returned to the
/// frontend — it lives only inside the URL.
#[tauri::command]
pub fn start_pkce_browser_login() -> Result<PkceAuthParams, SoneError> {
    log::debug!("[start_pkce_browser_login]");
    if !crate::embedded_config::has_pkce_keys() {
        return Err(SoneError::NotConfigured(
            "PKCE credentials are not embedded in this build".into(),
        ));
    }
    let client_id = crate::embedded_config::stream_key_c();
    Ok(build_pkce_params(&client_id))
}

/// Failsafe completion: exchange a PKCE code obtained via the user's
/// default browser, using embedded credentials.
#[tauri::command(rename_all = "camelCase")]
pub async fn complete_pkce_browser_login(
    app: AppHandle,
    code: String,
    code_verifier: String,
    client_unique_key: String,
) -> Result<AuthTokens, SoneError> {
    log::debug!("[complete_pkce_browser_login]");
    finish_embedded_pkce(app, code, code_verifier, client_unique_key).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_user_profile(
    state: State<'_, AppState>,
    user_id: u64,
) -> Result<(String, Option<String>), SoneError> {
    log::debug!("[get_user_profile]");
    let mut client = state.tidal_client.lock().await;
    client.get_user_profile(user_id).await
}

#[cfg(test)]
mod pkce_tv_tests {
    use super::*;

    #[test]
    fn recognises_only_the_cancel_url() {
        assert!(is_pkce_tv_cancel(&PKCE_TV_CANCEL_URL.parse().unwrap()));
        assert!(!is_pkce_tv_cancel(
            &"https://sone.invalid/other".parse().unwrap()
        ));
        assert!(!is_pkce_tv_cancel(
            &"https://tidal.com/android/login/auth?code=x"
                .parse()
                .unwrap()
        ));
    }

    #[test]
    fn script_sends_back_keys_to_the_cancel_url() {
        let s = pkce_tv_cancel_script();
        for k in ["Escape", "BrowserBack", "GoBack"] {
            assert!(s.contains(k));
        }
        assert!(s.contains(PKCE_TV_CANCEL_URL));
        assert!(s.contains("addEventListener(\"keydown\""));
    }

    #[test]
    fn script_sends_gamepad_back_to_the_cancel_url_from_the_top_frame() {
        let s = pkce_tv_cancel_script();
        assert!(s.contains("window.self === window.top"));
        assert!(s.contains("\"gamepadconnected\""));
        assert!(s.contains("buttons[1]"));
        assert!(s.contains("s.down && !wasDown"));
        assert_eq!(s.matches(PKCE_TV_CANCEL_URL).count(), 2);
    }

    #[test]
    fn offline_only_for_real_load_failures() {
        assert!(pkce_load_failure_is_offline(
            "https://login.tidal.com/authorize?x=1",
            false
        ));
        assert!(!pkce_load_failure_is_offline(
            "https://login.tidal.com/authorize?x=1",
            true
        ));
        assert!(!pkce_load_failure_is_offline(PKCE_TV_CANCEL_URL, false));
        assert!(!pkce_load_failure_is_offline(
            "https://tidal.com/android/login/auth?code=x",
            false
        ));
    }
}
