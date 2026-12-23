mod audio;
pub mod cache;
mod commands;
mod crypto;
#[cfg(target_os = "linux")]
mod device_reserve;
mod discord;
mod discord_ipc;
mod embedded_config;
mod embedded_lastfm;
mod embedded_librefm;
mod error;
mod idle_inhibit;
pub mod logging;
#[cfg(target_os = "linux")]
mod mpris;
mod rate_gate;
mod scrobble;
mod signal_path;
mod pipeline_probe;
mod theme_config;
#[cfg(target_os = "linux")]
mod tray;
#[cfg(target_os = "linux")]
mod window_state;
mod tidal_api;
mod save_for_later;
mod settings_store;
mod tidal_report;
pub mod mcp;
pub mod overlay;
mod http_util;
pub mod proxy;
pub mod render_mode;
pub mod gst_selfcheck;
pub mod updater;
mod proxy_http;
pub mod tidal_connect;

pub use error::SoneError;
pub use signal_path::{SignalPath, SignalPathTracker};

use audio::{AudioDevice, AudioPlayer};
use cache::DiskCache;
use crypto::Crypto;
use settings_store::SettingsStore;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{Emitter, Listener, Manager};
use tauri_plugin_deep_link::DeepLinkExt;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Shortcut, ShortcutState};
use tidal_api::{AuthTokens, TidalClient};
use tokio::sync::Mutex;

mod defaults {
    pub fn yes() -> bool { true }
    pub fn volume() -> f32 { 1.0 }
    pub fn mcp_enabled() -> bool { false }
    pub fn mcp_port() -> u16 { 5577 }
    pub fn overlay_enabled() -> bool { false }
    pub fn overlay_port() -> u16 { 5578 }
    pub fn overlay_host() -> String { "127.0.0.1".to_string() }
    pub fn max_quality() -> String { "HI_RES_LOSSLESS".to_string() }
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct LastfmCredentials {
    pub session_key: String,
    pub username: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct ListenBrainzCredentials {
    pub token: String,
    pub username: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct ScrobbleSettings {
    pub lastfm: Option<LastfmCredentials>,
    pub librefm: Option<LastfmCredentials>,
    pub listenbrainz: Option<ListenBrainzCredentials>,
}

/// Tracks which embedded credential pair the saved tokens belong to,
/// so refresh-token requests use the matching client_id/secret.
/// Only relevant when the user has not provided custom credentials.
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethod {
    LoginCode,
    Pkce,
}

impl Default for AuthMethod {
    fn default() -> Self {
        Self::LoginCode
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ProxyType {
    Http,
    Socks5,
}

impl Default for ProxyType {
    fn default() -> Self {
        Self::Http
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct ProxySettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub proxy_type: ProxyType,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Settings {
    pub auth_tokens: Option<AuthTokens>,
    /// No longer written (the frontend owns the volume); kept so files stay
    /// readable by older builds.
    #[serde(default = "defaults::volume")]
    pub volume: f32,
    pub last_track_id: Option<u64>,
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub client_secret: String,
    /// Which embedded credential pair to use for refresh when `client_id`
    /// is empty. Defaults to LoginCode for backward compatibility with
    /// existing installs.
    #[serde(default)]
    pub auth_method: AuthMethod,
    #[serde(default)]
    pub minimize_to_tray: bool,
    #[serde(default)]
    pub decorations: bool,
    /// One-shot flag: was the user migrated from native chrome to the
    /// custom React titlebar? `false` (or missing) on existing installs
    /// triggers a silent flip of `decorations` to `false` at startup.
    #[serde(default)]
    pub titlebar_migration_v1: bool,
    #[serde(default)]
    pub volume_normalization: bool,
    #[serde(default)]
    pub exclusive_mode: bool,
    #[serde(default)]
    pub exclusive_device: Option<String>,
    #[serde(default)]
    pub bit_perfect: bool,
    #[serde(default = "defaults::yes")]
    pub gapless: bool,
    #[serde(default = "defaults::max_quality")]
    pub max_quality: String,
    #[serde(default)]
    pub scrobble: ScrobbleSettings,
    #[serde(default)]
    pub proxy: ProxySettings,
    #[serde(default = "defaults::yes")]
    pub discord_rpc: bool,
    #[serde(default)]
    pub discord_status_text: String,
    /// How many times we've shown the "legacy sign-in" notice to users still
    /// on the device-code (LoginCode) auth method. Caps at 5; never resets.
    #[serde(default)]
    pub legacy_auth_notice_count: u8,
    #[serde(default = "defaults::mcp_enabled")]
    pub mcp_enabled: bool,
    #[serde(default = "defaults::mcp_port")]
    pub mcp_port: u16,
    /// Persistent UUID token for the MCP URL path. Empty string means
    /// "not yet generated" — bootstrap will populate and save on first run.
    #[serde(default)]
    pub mcp_token: String,
    #[serde(default = "defaults::overlay_enabled")]
    pub overlay_enabled: bool,
    #[serde(default = "defaults::overlay_port")]
    pub overlay_port: u16,
    #[serde(default = "defaults::overlay_host")]
    pub overlay_host: String,
    /// Report plays to TIDAL (Recently Played). On by default; disable in
    /// Settings → Scrobbling.
    #[serde(default = "defaults::yes")]
    pub report_plays: bool,
    #[serde(default = "defaults::yes")]
    pub update_check_on_launch: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            auth_tokens: None,
            volume: 1.0,
            last_track_id: None,
            client_id: String::new(),
            client_secret: String::new(),
            auth_method: AuthMethod::default(),
            minimize_to_tray: false,
            decorations: false,
            titlebar_migration_v1: true,
            volume_normalization: false,
            exclusive_mode: false,
            exclusive_device: None,
            bit_perfect: false,
            gapless: true,
            max_quality: "HI_RES_LOSSLESS".to_string(),
            scrobble: Default::default(),
            proxy: Default::default(),
            discord_rpc: true,
            discord_status_text: String::new(),
            legacy_auth_notice_count: 0,
            mcp_enabled: false,
            mcp_port: 5577,
            mcp_token: String::new(),
            overlay_enabled: false,
            overlay_port: 5578,
            overlay_host: "127.0.0.1".to_string(),
            report_plays: true,
            update_check_on_launch: true,
        }
    }
}

pub struct AppState {
    pub audio_player: Arc<AudioPlayer>,
    pub pipeline_probe: Arc<crate::pipeline_probe::PipelineProbe>,
    pub tidal_client: Mutex<TidalClient>,
    /// The one reqwest client every consumer shares. Blocked plans hold an
    /// `Err`, so no caller can fall back to an unproxied client.
    pub proxied_http: crate::proxy_http::ProxiedHttp,
    /// The probed GStreamer capabilities, re-read whenever the proxy settings
    /// are saved. Not a plain value: the audio thread re-probes on every
    /// `SetProxySettings`, and a copy frozen at startup lets the advisory
    /// refusal in `commands::playback` outlive the facts the boundary decides
    /// on — refusing a tier the audio thread would have built. This keeps the
    /// two answering from one probe; it does not promise that a plugin
    /// installed mid-session becomes visible, which is why those refusals say
    /// to restart. Read it through `host_caps()`.
    pub host_caps: std::sync::Mutex<crate::proxy::HostCaps>,
    pub settings_path: PathBuf,
    settings_store: Arc<SettingsStore>,
    pub cache_dir: PathBuf,
    pub disk_cache: DiskCache,
    pub crypto: Arc<Crypto>,
    pub minimize_to_tray: AtomicBool,
    pub decorations: AtomicBool,
    pub volume_normalization: AtomicBool,
    pub exclusive_mode: AtomicBool,
    pub bit_perfect: AtomicBool,
    pub gapless: AtomicBool,
    pub max_quality: std::sync::Mutex<String>,
    pub exclusive_device: std::sync::Mutex<Option<String>>,
    pub cached_audio_devices: std::sync::Mutex<Option<Vec<AudioDevice>>>,
    /// Current track's selected replay gain (dB) stored as f64 bits. NAN = no data.
    /// Album or track gain depending on playback context.
    pub last_replay_gain: AtomicU64,
    /// Current track's selected peak amplitude (linear) stored as f64 bits. NAN = no data.
    /// Album or track peak depending on playback context.
    pub last_peak_amplitude: AtomicU64,
    #[cfg(target_os = "linux")]
    pub mpris: mpris::MprisHandle,
    pub scrobble_manager: scrobble::ScrobbleManager,
    pub tidal_reporter: tidal_report::TidalReporter,
    pub discord: discord::DiscordHandle,
    pub idle_inhibitor: Mutex<idle_inhibit::IdleInhibitor>,
    pub mcp_state: crate::mcp::McpStateRef,
    pub mcp_handle: Mutex<Option<crate::mcp::McpHandle>>,
    pub overlay_state: crate::overlay::OverlayStateRef,
    pub overlay_handle: Mutex<Option<crate::overlay::OverlayHandle>>,
    pub signal_path: Arc<SignalPathTracker>,
    pub render_trial: std::sync::Mutex<Option<render_mode::ActiveTrial>>,
    /// Off-the-record mode for the current app session, nothing is persisted
    /// no scrobbling and no TIDAL play reports while it's on
    pub private_session: AtomicBool,
    pub tidal_connect: crate::tidal_connect::TidalConnectStateRef,
    pub cached_settings: Arc<std::sync::RwLock<Option<Settings>>>,
}

/// The config directory, resolvable before `AppState` exists — `main.rs` needs
/// it while the process is still single-threaded, long before the keyring and
/// the decryption key are available.
///
/// `AppState::new` falls back to `./sone` when there is no user config dir at
/// all; this returns `None` there instead, so the startup scrub simply does
/// nothing rather than reading a sidecar from the working directory.
pub fn config_dir_for_env() -> Option<std::path::PathBuf> {
    dirs::config_dir().map(|d| d.join("sone"))
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Write refreshed tokens back into the stored settings. Called from every
/// refresh, including the automatic one after a 401 — without it the stored
/// access token stays stale and each launch burns a 401 before the first
/// request succeeds.
fn persist_auth_tokens(store: &SettingsStore, tokens: &AuthTokens) {
    if let Err(e) = store.update(|s| s.auth_tokens = Some(tokens.clone())) {
        log::warn!("Failed to persist refreshed auth tokens: {e}");
    }
}

impl AppState {
    fn new(app_handle: tauri::AppHandle) -> Self {
        // Get config dir
        let mut config_dir = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        config_dir.push("sone");
        fs::create_dir_all(&config_dir).ok();

        let settings_path = config_dir.join("settings.json");
        let cache_dir = config_dir.join("cache");
        fs::create_dir_all(&cache_dir).ok();

        // Initialize encryption
        let crypto = match Crypto::new(&config_dir) {
            Ok(c) => Arc::new(c),
            Err(e) => {
                log::error!("Failed to initialize crypto: {e}. Data-at-rest encryption disabled.");
                panic!("Crypto initialization failed: {e}");
            }
        };

        let disk_cache = DiskCache::new(&cache_dir, crypto.clone());

        let settings_store = Arc::new(SettingsStore::new(settings_path.clone(), crypto.clone()));

        // Load preferences from saved settings (decrypt if needed). A file that
        // can't be read is left untouched: a decrypt failure may only mean the
        // keyring was unreachable this launch, and the file reads fine on the
        // next one. Signing in is what replaces it.
        let mut saved = settings_store.read().unwrap_or_else(|e| {
            log::error!("{}; starting from defaults", SoneError::from(e));
            None
        });

        // One-shot custom-titlebar migration: existing installs had
        // `decorations: true` (native GTK chrome); silent-flip to false so
        // the custom React titlebar is shown by default. The toggle in
        // Settings remains as an escape hatch.
        if let Some(ref mut s) = saved {
            if !s.titlebar_migration_v1 {
                log::info!("[migration] custom-titlebar v1: flipping decorations to false");
                s.decorations = false;
                s.titlebar_migration_v1 = true;
                if let Err(e) = settings_store.write(s) {
                    log::warn!("[migration] failed to persist titlebar_migration_v1: {e}");
                }
            }
        }

        // One-shot proxy migration. A pre-branch install can hold an enabled
        // proxy with no host or a zero port, which the old client builder read
        // as "no proxy". This module fails closed instead, so left alone it
        // would come up with every request blocked and no way in. Turning it
        // off restores exactly what that install already had.
        if let Some(ref mut s) = saved {
            if crate::proxy::migrate_incomplete_proxy(&mut s.proxy) {
                log::info!(
                    "[migration] proxy was enabled with no host or port; disabling it \
                     so the app is not blocked by settings a previous version accepted"
                );
                if let Err(e) = settings_store.write(s) {
                    log::warn!("[migration] failed to persist the proxy migration: {e}");
                }
            }
        }

        // Eager migration: if settings exist but aren't encrypted, re-save encrypted
        if settings_path.exists() {
            if let Ok(raw) = fs::read(&settings_path) {
                if !crypto::is_encrypted(&raw) {
                    if let Some(ref settings) = saved {
                        if let Err(e) = settings_store.write(settings) {
                            log::warn!("Failed to migrate settings to encrypted: {e}");
                        } else {
                            log::info!("Migrated settings.json to encrypted format");
                        }
                    }
                }
            }
        }

        let minimize_to_tray = saved.as_ref().map(|s| s.minimize_to_tray).unwrap_or(false);
        let decorations = saved.as_ref().map(|s| s.decorations).unwrap_or(false);
        let volume_normalization = saved
            .as_ref()
            .map(|s| s.volume_normalization)
            .unwrap_or(false);
        let exclusive_mode = saved.as_ref().map(|s| s.exclusive_mode).unwrap_or(false);
        let bit_perfect = saved.as_ref().map(|s| s.bit_perfect).unwrap_or(false);
        let gapless = saved.as_ref().map(|s| s.gapless).unwrap_or(true);
        let exclusive_device = saved.as_ref().and_then(|s| s.exclusive_device.clone());
        let max_quality = saved
            .as_ref()
            .map(|s| s.max_quality.clone())
            .unwrap_or_else(defaults::max_quality);

        // `saved` is `None` when the settings cannot be decrypted at all, and
        // the default proxy is disabled — so a failed decrypt overwrites an
        // existing `on` sidecar with `off`. That direction is the safe one: the
        // next launch declines to scrub and every consumer reads the system's
        // own configuration, which is what a user with no usable settings
        // should get. It self-heals as soon as the settings are readable again.
        let proxy_settings = saved.as_ref().map(|s| s.proxy.clone()).unwrap_or_default();
        // Reconcile the launch sidecar with the encrypted truth on every start.
        // Saving the proxy settings writes it too, but that only covers people
        // who touch the proxy screen again: without this, anyone who configured
        // a proxy before the sidecar existed — or whose sidecar was deleted
        // with the rest of a stale config — would never get the startup scrub,
        // because `main.rs` would keep reading "no sidecar" as "not proxying".
        // Takes effect on the *next* launch; this one already has threads.
        crate::proxy::write_sidecar(&config_dir, &proxy_settings);
        let host_caps = crate::audio::probe_host_caps();
        log::info!(
            "[proxy] GStreamer {}.{}.{}, dashdemux={}, curlhttpsrc={}",
            host_caps.gst_version.0,
            host_caps.gst_version.1,
            host_caps.gst_version.2,
            host_caps.has_dashdemux,
            host_caps.has_curlhttpsrc
        );
        // Settings that do not form a plan block egress rather than falling back
        // to Direct: "we could not read your proxy" must not become "so we went
        // around it". The user fixes it in settings, which needs no network.
        let proxied_http = crate::proxy_http::ProxiedHttp::from_settings(&proxy_settings, &host_caps);

        let scrobble_manager = scrobble::ScrobbleManager::new(
            app_handle.clone(),
            crypto.clone(),
            &config_dir,
            proxied_http.clone(),
        );

        let report_plays = saved.as_ref().map(|s| s.report_plays).unwrap_or(true);
        let tidal_reporter = tidal_report::TidalReporter::new(
            app_handle.clone(),
            crypto.clone(),
            &config_dir,
            proxied_http.clone(),
            report_plays,
        );

        let discord_rpc_enabled = saved.as_ref().map(|s| s.discord_rpc).unwrap_or(true);
        let discord_status_text = saved
            .as_ref()
            .map(|s| s.discord_status_text.clone())
            .unwrap_or_default();
        let discord_handle = discord::DiscordHandle::new();
        discord_handle.send(discord::DiscordCommand::SetStatusText {
            text: discord_status_text,
        });
        if discord_rpc_enabled {
            discord_handle.send(discord::DiscordCommand::Connect);
        }

        let signal_path = Arc::new(SignalPathTracker::new(app_handle.clone()));
        signal_path.set_audio_modes(exclusive_mode, bit_perfect);
        signal_path.set_normalization_enabled(volume_normalization);

        let audio_player = Arc::new(AudioPlayer::new(
            app_handle.clone(),
            Arc::clone(&signal_path),
            proxy_settings.clone(),
        ));
        let pipeline_probe = Arc::new(crate::pipeline_probe::PipelineProbe::new(
            Arc::clone(&signal_path),
            Arc::clone(&audio_player),
        ));

        let cached_settings = Arc::new(std::sync::RwLock::new(saved.clone()));
        let cached_for_persist = Arc::clone(&cached_settings);

        let mut tidal_client = TidalClient::new(proxied_http.clone());
        tidal_client.set_token_persist({
            let settings_store = Arc::clone(&settings_store);
            Arc::new(move |tokens: &AuthTokens| {
                persist_auth_tokens(&settings_store, tokens);
            })
        });

        Self {
            audio_player,
            pipeline_probe,
            tidal_client: Mutex::new(tidal_client),
            proxied_http,
            host_caps: std::sync::Mutex::new(host_caps),
            settings_path,
            settings_store,
            cache_dir,
            disk_cache,
            crypto,
            minimize_to_tray: AtomicBool::new(minimize_to_tray),
            decorations: AtomicBool::new(decorations),
            volume_normalization: AtomicBool::new(volume_normalization),
            exclusive_mode: AtomicBool::new(exclusive_mode),
            bit_perfect: AtomicBool::new(bit_perfect),
            gapless: AtomicBool::new(gapless),
            max_quality: std::sync::Mutex::new(max_quality),
            exclusive_device: std::sync::Mutex::new(exclusive_device),
            cached_audio_devices: std::sync::Mutex::new(None),
            last_replay_gain: AtomicU64::new(f64::NAN.to_bits()),
            last_peak_amplitude: AtomicU64::new(f64::NAN.to_bits()),
            #[cfg(target_os = "linux")]
            mpris: mpris::MprisHandle::new(app_handle.clone()),
            scrobble_manager,
            tidal_reporter,
            discord: discord_handle,
            idle_inhibitor: Mutex::new(idle_inhibit::IdleInhibitor::new()),
            mcp_state: crate::mcp::new_state(),
            mcp_handle: Mutex::new(None),
            overlay_state: {
                let (s, _rx, _theme_rx) = crate::overlay::new_state();
                s
            },
            overlay_handle: Mutex::new(None),
            signal_path,
            render_trial: std::sync::Mutex::new(None),
            private_session: AtomicBool::new(false),
            tidal_connect: {
                let device_http = crate::proxy_http::build_local_device_client()
                    .expect("local device HTTP client could not be built; TIDAL Connect casting cannot start");
                let tc = crate::tidal_connect::new_state(device_http);
                tc.client.set_app_handle(app_handle);
                tc
            },
            cached_settings,
        }
    }

    /// The capabilities as last probed. `HostCaps` is `Copy`, so nothing holds
    /// the lock past the read.
    pub fn host_caps(&self) -> crate::proxy::HostCaps {
        *self
            .host_caps
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Re-read the registry and store the result. Called where the proxy
    /// settings are saved, which is the moment the audio thread re-probes too —
    /// so the advisory layer and the boundary answer from the same facts.
    pub fn refresh_host_caps(&self) {
        let probed = crate::audio::probe_host_caps();
        let mut caps = self
            .host_caps
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *caps != probed {
            log::info!(
                "[proxy] host capabilities changed: GStreamer {}.{}.{}, \
                 dashdemux={}, curlhttpsrc={}",
                probed.gst_version.0,
                probed.gst_version.1,
                probed.gst_version.2,
                probed.has_dashdemux,
                probed.has_curlhttpsrc
            );
        }
        *caps = probed;
    }

    /// Read-only view of the settings: `None` when there is no file or it
    /// can't be read. Never change and write this back; use `update_settings`.
    pub fn load_settings(&self) -> Option<Settings> {
        match self.settings_store.read() {
            Ok(s) => s,
            Err(e) => {
                log::warn!("{}", SoneError::from(e));
                None
            }
        }
    }

    /// The settings as stored, failing when the file exists but can't be
    /// read, so callers never mistake a broken file for defaults.
    pub fn read_settings(&self) -> Result<Option<Settings>, SoneError> {
        Ok(self.settings_store.read()?)
    }

    /// Change the stored settings. Refuses to write when the file can't be
    /// read, so a failed read never replaces the user's settings.
    pub fn update_settings<R>(&self, f: impl FnOnce(&mut Settings) -> R) -> Result<R, SoneError> {
        self.settings_store.update(f)
    }

    /// `update_settings` for signing in, where a corrupt file is set aside and
    /// replaced instead of blocking the login.
    pub fn update_settings_or_reset<R>(
        &self,
        f: impl FnOnce(&mut Settings) -> R,
    ) -> Result<R, SoneError> {
        self.settings_store.update_or_reset(f)
    }

    /// Move the settings file aside, keeping it for recovery.
    pub fn set_aside_settings(&self) -> Result<(), SoneError> {
        self.settings_store.set_aside().map(|_| ())
    }


    // ---- Persistent state (not cache — survives restarts) ----

    pub fn read_state_file(&self, name: &str) -> Option<String> {
        let path = self.cache_dir.join(name);
        let data = match fs::read(&path) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(e) => {
                log::warn!("Failed to read state file {name}: {e}");
                return None;
            }
        };
        let plain = match self.crypto.decrypt(&data) {
            Ok(p) => p,
            Err(e) => {
                log::warn!("Failed to decrypt state file {name}: {e}");
                return None;
            }
        };
        match String::from_utf8(plain) {
            Ok(s) => Some(s),
            Err(e) => {
                log::warn!("State file {name} contains invalid UTF-8: {e}");
                None
            }
        }
    }

    pub fn write_state_file(&self, name: &str, content: &str) -> Result<(), SoneError> {
        let path = self.cache_dir.join(name);
        let encrypted = self.crypto.encrypt(content.as_bytes())?;
        fs::write(&path, encrypted)?;
        Ok(())
    }
}

#[cfg(target_os = "linux")]
mod webkit_zoom;
#[cfg(target_os = "linux")]
mod webview_proxy_auth;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // File logger setup. Must happen before Tauri builds so early log
    // calls from setup hooks are captured. Reads only the logging toggle
    // sidecar file — Settings struct is encrypted and loaded later via
    // AppState.
    let sone_dir =
        config_dir_for_env().unwrap_or_else(|| std::path::PathBuf::from("./.sone"));
    let logging_toggle_path = sone_dir.join("logging.toggle");
    let logging_enabled = crate::logging::read_logging_preference(&logging_toggle_path);
    let _logger_handle = crate::logging::init_logging(
        sone_dir.join("logs"),
        logging_enabled,
    );
    // Bind to a named local (not `let _ = ...`) so the handle lives until
    // the end of `run()`. flexi_logger flushes the log file on drop, so
    // the handle must outlive the Tauri event loop.
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(
                    tauri_plugin_window_state::StateFlags::POSITION
                        | tauri_plugin_window_state::StateFlags::SIZE,
                )
                .build(),
        )
        .setup(|app| {
            // The main webview is already loading: this runs before the
            // event loop turns, so ahead of the page's first style pass.
            #[cfg(target_os = "linux")]
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.with_webview(|webview| {
                    webkit_zoom::disable_evaluation_time_zoom(&webview.inner());
                });
            }
            // Single-instance: focus existing window if launched again
            app.handle().plugin(
                tauri_plugin_single_instance::init(|app, args, _cwd| {
                    if let Some(window) = app.get_webview_window("main") {
                        let _ = window.show();
                        let _ = window.unminimize();
                        let _ = window.set_focus();
                    }
                    // `sone --tv` while already running switches the open
                    // window to the TV interface.
                    if commands::utility::args_request_tv_mode(args.iter().skip(1)) {
                        let _ = app.emit("tv-mode:enter", ());
                    }
                }),
            )?;
            // Deep link: register tidal:// scheme handler
            app.handle().plugin(tauri_plugin_deep_link::init())?;
            #[cfg(target_os = "linux")]
            if let Err(e) = app.deep_link().register_all() {
                log::warn!("Deep link registration failed: {e}");
            }

            app.manage(AppState::new(app.handle().clone()));

            if let Some(appimage) = updater::active_appimage() {
                if let Some(dir) = app.state::<AppState>().settings_path.parent() {
                    updater::cleanup_previous(dir, &appimage, env!("CARGO_PKG_VERSION"));
                }
                updater::clear_interrupted_downloads(&appimage);
            }

            if updater::is_rehearsal_build()
                && std::env::args_os().any(|a| a == "--self-update-now")
            {
                tauri::async_runtime::spawn(commands::appimage_update::self_update_now(
                    app.handle().clone(),
                ));
            }

            if let Some(trial) = render_mode::launch_info().and_then(|i| i.trial) {
                let deadline_ms = now_ms() + 40_000;
                *app.state::<AppState>()
                    .render_trial
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                    Some(render_mode::ActiveTrial {
                        mode: trial.mode,
                        revert_to: trial.revert_to,
                        unprompted: trial.unprompted,
                        deadline_ms,
                    });
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let wait = deadline_ms.saturating_sub(now_ms());
                    tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
                    let state = handle.state::<AppState>();
                    commands::render::revert_and_restart(&handle, &state);
                });
            }

            // Hand the receiver back after a long quiet spell: a selected but
            // idle receiver is not passive (every push, including poller
            // recovery, switches the amp to its network input), so this is
            // what keeps Sone from fighting the TV's HDMI ARC input.
            {
                let state = app.state::<AppState>();
                crate::tidal_connect::spawn_cast_idle_watchdog(state.tidal_connect.clone());
            }

            #[cfg(target_os = "linux")]
            webview_proxy_auth::install(app.handle());

            // Start MCP server in background (if enabled). ensure_mcp_started
            // holds the mcp_handle lock across the start to stay race-free.
            {
                let handle_for_mcp = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    crate::mcp::ensure_mcp_started(&handle_for_mcp).await;
                });
            }

            // Test-harness override: SONE_CAST_DEVICE=<lan-host> auto-selects
            // the receiver after discovery settles, so cold-start cast runs
            // need no modal click. Normal installs never inherit the env var.
            if let Ok(host) = std::env::var("SONE_CAST_DEVICE") {
                if !host.is_empty() {
                    let app_handle_for_cast = app.handle().clone();
                    let want_host = host.clone();
                    tauri::async_runtime::spawn(async move {
                        use tauri::Manager;
                        {
                            let state = app_handle_for_cast.state::<AppState>();
                            let mut engine = state.tidal_connect.discovery.write().await;
                            if let Err(e) = engine.start().await {
                                log::warn!("[cast-autoselect] discovery failed for {}: {}", want_host, e);
                                return;
                            }
                        }
                        // The mDNS scan needs a few seconds; wait up to 15 s.
                        let mut selected = None;
                        for _ in 0..30 {
                            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                            let state = app_handle_for_cast.state::<AppState>();
                            let engine = state.tidal_connect.discovery.read().await;
                            let devices = engine.get_devices().await;
                            if let Some(dev) = devices.iter().find(|d| {
                                d.addresses.iter().any(|a| a == &want_host)
                                    || d.host == want_host
                            }) {
                                selected = Some(dev.clone());
                                break;
                            }
                        }
                        let Some(dev) = selected else {
                            log::warn!("[cast-autoselect] device {} not found via mDNS", want_host);
                            return;
                        };
                        let select_result = {
                            let state = app_handle_for_cast.state::<AppState>();
                            crate::commands::tidal_connect::tidal_connect_select_device(
                                app_handle_for_cast.clone(),
                                state,
                                dev.id.clone(),
                            )
                            .await
                        };
                        match select_result {
                            Ok(()) => log::info!("[cast-autoselect] connected SONE_CAST_DEVICE {} ({})", want_host, dev.name),
                            Err(e) => log::warn!("[cast-autoselect] selecting {} failed: {}", want_host, e),
                        }
                        let _ = crate::commands::tidal_connect::tidal_connect_stop_discovery(
                            app_handle_for_cast.state::<AppState>(),
                        )
                        .await;
                    });
                    log::info!("[cast-autoselect] SONE_CAST_DEVICE={} requested", host);
                }
            }

            // Start Overlay server in background (if enabled).
            {
                let handle_for_overlay = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    crate::overlay::ensure_overlay_started(&handle_for_overlay).await;
                });
            }

            // Apply saved audio mode to audio thread
            {
                let state = app.state::<AppState>();
                let excl = state
                    .exclusive_mode
                    .load(std::sync::atomic::Ordering::Relaxed);
                let bp = state.bit_perfect.load(std::sync::atomic::Ordering::Relaxed);
                let dev = state.exclusive_device.lock().unwrap().clone();
                if excl || bp {
                    state.audio_player.set_exclusive_mode(excl, dev).ok();
                }
                if bp {
                    state.audio_player.set_bit_perfect(true).ok();
                }
                let _ = state
                    .audio_player
                    .set_gapless(state.gapless.load(std::sync::atomic::Ordering::Relaxed));
            }

            // Pre-warm audio device cache in background (GStreamer probe is slow)
            {
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    if let Ok(devices) = crate::audio::list_alsa_devices() {
                        let state = handle.state::<AppState>();
                        *state.cached_audio_devices.lock().unwrap() = Some(devices);
                    }
                });
            }

            // Initialize scrobble providers from saved credentials
            {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let state = handle.state::<AppState>();
                    if let Some(settings) = state.load_settings() {
                        let http_client = state.proxied_http.clone();

                        // Last.fm
                        if let Some(ref creds) = settings.scrobble.lastfm {
                            if crate::embedded_lastfm::has_stream_keys() {
                                let provider = crate::scrobble::lastfm::AudioscrobblerProvider::new(
                                    "lastfm",
                                    "https://ws.audioscrobbler.com/2.0/",
                                    "https://www.last.fm/api/auth/",
                                    crate::embedded_lastfm::stream_key_a(),
                                    crate::embedded_lastfm::stream_key_b(),
                                    http_client.clone(),
                                );
                                provider
                                    .set_session(creds.session_key.clone(), creds.username.clone())
                                    .await;
                                state
                                    .scrobble_manager
                                    .add_provider(Box::new(provider))
                                    .await;
                                log::info!("Last.fm scrobbling enabled for {}", creds.username);
                            }
                        }

                        // Libre.fm
                        if let Some(ref creds) = settings.scrobble.librefm {
                            if crate::embedded_librefm::has_stream_keys() {
                                let provider = crate::scrobble::lastfm::AudioscrobblerProvider::new(
                                    "librefm",
                                    crate::scrobble::librefm::LIBREFM_API_URL,
                                    "https://libre.fm/api/auth/",
                                    crate::embedded_librefm::stream_key_a(),
                                    crate::embedded_librefm::stream_key_b(),
                                    http_client.clone(),
                                );
                                provider
                                    .set_session(creds.session_key.clone(), creds.username.clone())
                                    .await;
                                state
                                    .scrobble_manager
                                    .add_provider(Box::new(provider))
                                    .await;
                                log::info!("Libre.fm scrobbling enabled for {}", creds.username);
                            }
                        }

                        // ListenBrainz
                        if let Some(ref creds) = settings.scrobble.listenbrainz {
                            let provider =
                                crate::scrobble::listenbrainz::ListenBrainzProvider::new(http_client.clone());
                            provider
                                .set_token(creds.token.clone(), creds.username.clone())
                                .await;
                            state
                                .scrobble_manager
                                .add_provider(Box::new(provider))
                                .await;
                            log::info!("ListenBrainz scrobbling enabled for {}", creds.username);
                        }
                    }

                    // Drain retry queues in background
                    state.scrobble_manager.drain_queue().await;
                    state.tidal_reporter.drain_queue().await;
                });
            }

            // Scrobble on track-finished (backend listener)
            {
                let handle = app.handle().clone();
                app.listen("track-finished", move |_| {
                    let handle = handle.clone();
                    tauri::async_runtime::spawn(async move {
                        let state = handle.state::<AppState>();
                        if state.private_session.load(std::sync::atomic::Ordering::Relaxed) {
                            return;
                        }
                        state.scrobble_manager.try_scrobble_finished().await;
                        state.tidal_reporter.try_finish().await;
                    });
                });
            }

            // Scrobble outgoing track AND store rg/peak on gapless track-advanced
            // (this listener has AppState, which the audio worker does not).
            {
                let handle = app.handle().clone();
                app.listen("track-advanced", move |event| {
                    // Store this track's replay gain / peak so a live volume-normalization
                    // toggle is correct. Absent (null/NaN) → store NaN (→ unity gain).
                    // Payload: { trackId, qid, replayGain, peakAmplitude }.
                    let (rg, peak) = serde_json::from_str::<serde_json::Value>(event.payload())
                        .ok()
                        .map(|v| {
                            (
                                v.get("replayGain")
                                    .and_then(|x| x.as_f64())
                                    .unwrap_or(f64::NAN),
                                v.get("peakAmplitude")
                                    .and_then(|x| x.as_f64())
                                    .unwrap_or(f64::NAN),
                            )
                        })
                        .unwrap_or((f64::NAN, f64::NAN));
                    let st = handle.state::<AppState>();
                    st.last_replay_gain
                        .store(rg.to_bits(), std::sync::atomic::Ordering::Relaxed);
                    st.last_peak_amplitude
                        .store(peak.to_bits(), std::sync::atomic::Ordering::Relaxed);

                    let handle = handle.clone();
                    tauri::async_runtime::spawn(async move {
                        let state = handle.state::<AppState>();
                        if state.private_session.load(std::sync::atomic::Ordering::Relaxed) {
                            return;
                        }
                        state.scrobble_manager.try_scrobble_finished().await;
                        state.tidal_reporter.try_finish().await;
                    });
                });
            }

            if let Some(window) = app.get_webview_window("main") {
                let state = app.state::<AppState>();
                // Set window icon at runtime (needed for dev mode taskbar icon)
                let icon_bytes = include_bytes!("../icons/icon.png");
                if let Ok(image) = image::load_from_memory(icon_bytes) {
                    let rgba = image.to_rgba8();
                    let (width, height) = rgba.dimensions();
                    let icon = tauri::image::Image::new(rgba.as_raw(), width, height);
                    let _ = window.set_icon(icon);
                }

                // WebKitGTK rendering settings for Linux.
                //
                // Switch (2026-10-17, default flipped after A/B measurement):
                //   SONE_HWACCEL       = always | demand | never
                //       always -> HardwareAccelerationPolicy::Always  (full-time
                //                  compositing; DEFAULT. Keeps one warm GPU
                //                  compositing process instead of boot/tearing
                //                  it down per frame batch. Measured parity on
                //                  fps with far steadier scroll/animation)
                //       demand -> OnDemand ("auto"; historical default. Found
                //                  intermittent dead renderer boots and scroll
                //                  stutter on this Fleet — use only for A/B)
                //       never  -> Never (pure software: baseline for CPU-bound
                //                  measurement; do not ship)
                //   SONE_SMOOTH_SCROLL = 0/1 (WebKit smooth-scroll animation;
                //       on a raster-capped pipeline it can feel like input lag)
                // Unset values keep the historical behavior exactly.
                #[cfg(target_os = "linux")]
                {
                    use webkit2gtk::{SettingsExt, WebViewExt};
                    let hw_choice = std::env::var("SONE_HWACCEL")
                        .ok()
                        .map(|s| s.trim().to_ascii_lowercase())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "always".to_string());
                    let smooth_choice = std::env::var("SONE_SMOOTH_SCROLL")
                        .ok()
                        .map(|s| s.trim().to_ascii_lowercase());

                window
                    .with_webview(move |webview| {
                        let wv = webview.inner();
                        if let Some(settings) = wv.settings() {
                            // Default Always: one warm GPU compositing
                            // process. OnDemand tears it down and reboots it
                            // per frame batch; that path showed intermittent
                            // dead renderer boots and scroll stutter on this
                            // single-amdGPU machine (reachable again via
                            // SONE_HWACCEL=demand for A/B runs).
                            let policy = match hw_choice.as_str() {
                                "always" | "1" | "on" => {
                                    webkit2gtk::HardwareAccelerationPolicy::Always
                                }
                                "never" | "0" | "off" => {
                                    webkit2gtk::HardwareAccelerationPolicy::Never
                                }
                                _ => webkit2gtk::HardwareAccelerationPolicy::OnDemand,
                            };
                            settings.set_hardware_acceleration_policy(policy);
                            settings.set_enable_webgl(true);
                            let smooth = !matches!(
                                smooth_choice.as_deref(),
                                Some("0") | Some("off") | Some("false") | Some("no")
                            );
                            settings.set_enable_smooth_scrolling(smooth);
                            log::info!(
                                "[perf-flags] WebKit hardware-acceleration policy={} \
                                 smooth-scrolling={} (override via SONE_HWACCEL / \
                                 SONE_SMOOTH_SCROLL)",
                                hw_choice,
                                if smooth { "on" } else { "off" }
                            );
                        }
                    })
                    .ok();
                }

                // tauri.conf.json sets decorations: false, so the window is
                // born without GTK CSD. Only re-enable native chrome if the
                // user has explicitly opted in via the escape-hatch toggle.
                let decorations = state.decorations.load(Ordering::Relaxed);

                if decorations {
                    window.set_decorations(true).ok();
                }

                #[cfg(target_os = "linux")]
                window_state::watch(&window);

                let _ = window.show();
                let _ = window.set_focus();
            }

            // Pick up external edits to theme.json while the app runs.
            theme_config::spawn_theme_watcher(app.handle().clone());

            // System tray icon (ksni — native D-Bus StatusNotifierItem)
            #[cfg(target_os = "linux")]
            tray::setup(app);

            // Global media key shortcuts (non-fatal)
            if let Err(e) = app.handle().plugin(
                tauri_plugin_global_shortcut::Builder::new()
                    .with_handler(move |app, shortcut, event| {
                        if event.state() != ShortcutState::Pressed {
                            return;
                        }
                        match shortcut.key {
                            Code::MediaPlayPause => {
                                app.emit("tray:toggle-play", ()).ok();
                            }
                            Code::MediaTrackNext => {
                                app.emit("tray:next-track", ()).ok();
                            }
                            Code::MediaTrackPrevious => {
                                app.emit("tray:prev-track", ()).ok();
                            }
                            _ => {}
                        };
                    })
                    .build(),
            ) {
                log::warn!("Failed to initialize global shortcut plugin: {e}");
            } else {
                let shortcuts = [
                    ("MediaPlayPause", Code::MediaPlayPause),
                    ("MediaTrackNext", Code::MediaTrackNext),
                    ("MediaTrackPrevious", Code::MediaTrackPrevious),
                ];
                for (name, code) in shortcuts {
                    if let Err(e) = app.global_shortcut().register(Shortcut::new(None, code)) {
                        log::warn!("Failed to register global {name} shortcut: {e}");
                    }
                }
            }

            Ok(())
        })
        .on_window_event(|window, event| {
            match event {
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    if window.label() == "main" {
                        let app = window.app_handle();
                        let state = app.state::<AppState>();
                        if state.minimize_to_tray.load(Ordering::Relaxed) {
                            api.prevent_close();
                            let _ = window.hide();
                        }
                    } else if window.label() == "miniplayer" {
                        let _ = window.app_handle().emit_to("main", "miniplayer-closed", ());
                    }
                }
                tauri::WindowEvent::Destroyed => {
                    if window.label() == "miniplayer" {
                        let _ = window.app_handle().emit_to("main", "miniplayer-closed", ());
                    } else if window.label() == "pkce-login" {
                        commands::auth::on_pkce_window_closed(window.app_handle());
                    }
                }
                #[cfg(target_os = "linux")]
                tauri::WindowEvent::Focused(true) => {
                    if window.label() == "miniplayer" {
                        if let Some(ww) = window.app_handle().get_webview_window("miniplayer") {
                            let _ = ww.with_webview(|webview| {
                                use gtk::prelude::WidgetExt;
                                let wv: webkit2gtk::WebView = webview.inner();
                                if let Some(toplevel) = wv.toplevel() {
                                    if let Some(gdk_win) = toplevel.window() {
                                        gdk_win.set_shadow_width(12, 12, 12, 12);
                                    }
                                }
                            });
                        }
                    }
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            // theme file
            theme_config::theme_file_get,
            theme_config::theme_file_set,
            // auth
            commands::auth::greet,
            commands::auth::load_saved_auth,
            commands::auth::get_saved_credentials,
            commands::auth::get_default_credentials,
            commands::auth::parse_token_data,
            commands::auth::import_session,
            commands::auth::start_device_auth,
            commands::auth::poll_device_auth,
            commands::auth::refresh_tidal_auth,
            commands::auth::start_pkce_auth,
            commands::auth::complete_pkce_auth,
            commands::auth::has_pkce_defaults,
            commands::auth::start_pkce_login_window,
            commands::auth::start_pkce_browser_login,
            commands::auth::complete_pkce_browser_login,
            commands::auth::logout,
            commands::auth::consume_legacy_auth_notice,
            commands::auth::get_session_user_id,
            commands::auth::get_user_profile,
            // profile
            commands::profile::get_profile,
            commands::profile::update_profile_meta,
            commands::profile::update_profile_bio,
            commands::profile::update_profile_links,
            commands::profile::upload_profile_picture,
            commands::profile::delete_profile_picture,
            // library
            commands::library::get_user_playlists,
            commands::library::get_all_playlists,
            commands::library::get_playlist_tracks,
            commands::library::get_playlist_tracks_page,
            commands::library::get_favorite_playlists,
            commands::library::get_favorite_albums,
            commands::library::create_playlist,
            commands::library::update_playlist,
            commands::library::add_track_to_playlist,
            commands::library::remove_track_from_playlist,
            commands::library::remove_playlist_entries,
            commands::library::restore_playlist_entries,
            commands::library::delete_playlist,
            commands::library::get_favorite_tracks,
            commands::library::get_favorite_track_ids,
            commands::library::is_track_favorited,
            commands::library::add_favorite_track,
            commands::library::remove_favorite_track,
            commands::library::get_favorite_video_ids,
            commands::library::get_favorite_videos,
            commands::library::add_favorite_video,
            commands::library::remove_favorite_video,
            commands::library::get_favorite_album_ids,
            commands::library::is_album_favorited,
            commands::library::add_favorite_album,
            commands::library::remove_favorite_album,
            commands::library::get_favorite_playlist_uuids,
            commands::library::add_favorite_playlist,
            commands::library::remove_favorite_playlist,
            commands::library::add_tracks_to_playlist,
            commands::library::get_favorite_artist_ids,
            commands::library::get_all_favorite_ids,
            commands::library::add_favorite_artist,
            commands::library::remove_favorite_artist,
            commands::library::add_favorite_mix,
            commands::library::remove_favorite_mix,
            commands::library::get_favorite_mix_ids,
            commands::library::get_save_for_later_ids,
            commands::library::get_save_for_later_page,
            commands::library::add_to_save_for_later,
            commands::library::remove_from_save_for_later,
            commands::library::get_favorite_mixes,
            commands::library::get_favorite_artists,
            commands::library::get_playlist_folders,
            commands::library::get_all_flattened_playlists,
            commands::library::create_playlist_folder,
            commands::library::rename_playlist_folder,
            commands::library::delete_playlist_folder,
            commands::library::move_playlist_to_folder,
            commands::library::get_playlist_recommendations,
            // pages
            commands::pages::get_album_detail,
            commands::pages::get_album_page,
            commands::pages::get_album_tracks,
            commands::pages::get_home_page,
            commands::pages::refresh_home_page,
            commands::pages::get_home_page_more,
            commands::pages::get_page_section,
            commands::pages::get_mix_items,
            commands::pages::get_artist_detail,
            commands::pages::get_artist_top_tracks,
            commands::pages::get_artist_albums,
            commands::pages::get_artist_bio,
            commands::pages::get_artist_page,
            commands::pages::get_artist_top_tracks_all,
            commands::pages::get_artist_view_all,
            commands::pages::debug_home_page_raw,
            // feed
            commands::feed::get_feed,
            commands::feed::mark_feed_seen,
            // search
            commands::search::search_tidal,
            commands::search::get_suggestions,
            // metadata
            commands::metadata::get_stream_url,
            commands::metadata::get_playlist_details,
            commands::metadata::get_track,
            commands::metadata::get_track_lyrics,
            commands::metadata::get_track_credits,
            // playback
            commands::playback::play_tidal_track,
            commands::playback::set_next_track,
            commands::playback::clear_next_track,
            commands::playback::get_stream_info,
            commands::playback::get_video_stream_info,
            commands::playback::get_video_metadata,
            commands::playback::pause_track,
            commands::playback::resume_track,
            commands::playback::stop_track,
            commands::playback::set_volume,
            commands::playback::get_playback_position,
            commands::playback::is_audio_playing,
            commands::playback::seek_track,
            commands::playback::is_track_finished,
            commands::playback::save_playback_queue,
            commands::playback::load_playback_queue,
            commands::playback::update_mpris_metadata,
            commands::playback::update_mpris_playback_status,
            commands::playback::update_mpris_shuffle,
            commands::playback::update_mpris_loop_status,
            commands::playback::update_mpris_fullscreen,
            // scrobble
            commands::scrobble::notify_track_started,
            commands::scrobble::notify_track_paused,
            commands::scrobble::notify_track_resumed,
            commands::scrobble::notify_track_seeked,
            commands::scrobble::notify_track_stopped,
            commands::scrobble::get_scrobble_status,
            commands::scrobble::get_scrobble_queue_size,
            commands::scrobble::connect_listenbrainz,
            commands::scrobble::connect_lastfm,
            commands::scrobble::connect_librefm,
            commands::scrobble::complete_audioscrobbler_auth,
            commands::scrobble::disconnect_provider,
            // utility
            commands::utility::get_image_bytes,
            commands::utility::get_video_cover_bytes,
            commands::diagnostics::log_frontend_error,
            commands::diagnostics::get_perf_flags,
            commands::diagnostics::log_perf_sample,
            commands::utility::get_cache_stats,
            commands::utility::clear_disk_cache,
            commands::utility::quit_app,
            commands::utility::get_minimize_to_tray,
            commands::utility::set_minimize_to_tray,
            commands::utility::get_enable_logging,
            commands::utility::set_enable_logging,
            commands::utility::open_log_folder,
            commands::utility::get_decorations,
            commands::utility::get_launch_tv_mode,
            commands::utility::get_webkit_version,
            commands::utility::set_decorations,
            #[cfg(target_os = "linux")]
            window_state::is_window_fullscreen,
            commands::utility::get_volume_normalization,
            commands::utility::set_volume_normalization,
            commands::utility::update_tray_tooltip,
            commands::utility::get_exclusive_mode,
            commands::utility::set_exclusive_mode,
            commands::utility::get_bit_perfect,
            commands::utility::set_bit_perfect,
            commands::utility::get_gapless,
            commands::utility::get_gapless_supported,
            commands::utility::set_gapless,
            commands::utility::get_max_quality,
            commands::utility::set_max_quality,
            commands::utility::get_exclusive_device,
            commands::utility::set_exclusive_device,
            commands::utility::list_audio_devices,
            commands::utility::is_snap,
            commands::utility::get_discord_rpc,
            commands::utility::set_discord_rpc,
            commands::utility::get_report_plays,
            commands::utility::set_report_plays,
            commands::utility::get_private_session,
            commands::utility::set_private_session,
            commands::utility::get_discord_status_text,
            commands::utility::set_discord_status_text,
            commands::utility::install_current_webview_proxy_auth,
            commands::utility::get_proxy_settings,
            commands::utility::set_proxy_settings,
            commands::utility::get_proxy_status,
            commands::utility::test_proxy_connection,
            commands::utility::probe_proxy_reachability,
            commands::utility::set_idle_inhibit,
            commands::utility::report_user_activity,
            // mcp
            commands::mcp::mcp_get_connection_info,
            commands::mcp::mcp_publish_state,
            commands::mcp::mcp_set_enabled,
            commands::mcp::mcp_regenerate_token,
            // overlay
            commands::overlay::overlay_get_connection_info,
            commands::overlay::overlay_publish_state,
            commands::overlay::overlay_set_enabled,
            commands::overlay::overlay_set_port,
            commands::overlay::overlay_set_host,
            commands::overlay::overlay_publish_theme,
            commands::utility::get_signal_path,
            commands::utility::refresh_signal_path,
            // updates
            commands::updates::check_for_update,
            commands::updates::get_update_check_on_launch,
            commands::updates::set_update_check_on_launch,
            commands::updates::get_appimage_updater_active,
            commands::appimage_update::install_appimage_update,
            commands::appimage_update::restart_after_update,
            // rendering
            commands::render::get_render_status,
            commands::render::set_render_mode,
            commands::render::get_render_trial,
            commands::render::confirm_render_mode,
            commands::render::revert_render_mode,
            commands::render::get_render_reverted,
            // tidal connect
            commands::tidal_connect::tidal_connect_start_discovery,
            commands::tidal_connect::tidal_connect_stop_discovery,
            commands::tidal_connect::tidal_connect_get_available_devices,
            commands::tidal_connect::tidal_connect_select_device,
            commands::tidal_connect::tidal_connect_get_active_device,
            commands::tidal_connect::tidal_connect_send_command,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                let state = app.state::<AppState>();
                state.discord.send(crate::discord::DiscordCommand::Disconnect);
                tauri::async_runtime::block_on(async {
                    state.idle_inhibitor.lock().await.uninhibit().await;
                    if state.private_session.load(std::sync::atomic::Ordering::Relaxed) {
                        state.scrobble_manager.cancel_current().await;
                        state.tidal_reporter.drop_current().await;
                    }
                    state.scrobble_manager.flush().await;
                    state.tidal_reporter.flush().await;
                });
                if crate::render_mode::restart_requested() {
                    crate::render_mode::exec_relaunch();
                }
            }
        });
}

#[cfg(test)]
mod settings_tests {
    use super::Settings;

    // Play reporting ships on. Existing configs predate the field, so the serde
    // default is what governs upgrades — not just Settings::default().
    #[test]
    fn report_plays_defaults_on() {
        assert!(Settings::default().report_plays);
        let upgraded: Settings = serde_json::from_str("{}").unwrap();
        assert!(upgraded.report_plays);
    }

    #[test]
    fn settings_default_checks_on_launch() {
        assert!(Settings::default().update_check_on_launch);
        let upgraded: Settings = serde_json::from_str("{}").unwrap();
        assert!(upgraded.update_check_on_launch);
    }
}
