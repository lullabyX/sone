//! TIDAL Connect WebSocket control-session client.
//!
//! [Maintainer walkthrough] Since the `loadCloudQueue` transport
//! (`cloud_queue.rs`, Tideway #443/#444 parity) this session IS the media
//! control path: the cloud queue is loaded over this WSS session and the
//! receiver fetches audio from TIDAL's CDN itself. The session is also the
//! receiver-discovery authentication window: it is what certifies that this
//! device is visible as a TIDAL Connect target at all.
//!
//! Behaviors that come from production debugging:
//! - The receiver idle-closes the session ~30 s after boot as a routine part
//!   of the lifecycle of a push-URL cast. That is NOT an error: the app must
//!   not surface `tidal-connect:disconnected` for it; instead every play
//!   path transparently reconnects on demand (`is_connected()` check) and
//!   bespoke selection state (`active_device`) must survive meanwhile.
//! - Never issue `loadLocalQueue` over this socket: the receiver's process
//!   crashes with no output payload-independently (see `AGENTS.md` 5.3).
//!   `loadCloudQueue` (cloud-returned queue/item ids) is the verified-safe
//!   queue route.
//! - The session-start volume advertisement of an A98 is stale (the tisoc
//!   app reports a user volume that is not the LinkPlay-registered volume);
//!   the push-URL register must win, so early reports are suppressed. Under
//!   a cloud-queue cast (no push-URL register) the receiver's own reports
//!   are the truth and are forwarded.
//! - TLS pins the TIDAL CA bundle (desktop-client posture): receiver certs
//!   are signed by TIDAL's CAs, not a public CA. A pinned-handshake failure
//!   falls back to the permissive connector so local controls keep working.
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, RwLock as StdRwLock};
use std::time::Duration;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, RwLock};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::Connector;

/// The TIDAL Root CA + TIDAL TS CA bundle the desktop client pins device
/// TLS to (both valid until 2040; shipped in the clear in the desktop
/// client's own websocket.js, not a secret). Any firmware implementing
/// TIDAL Connect carries the same chain.
const TIDAL_CA_BUNDLE_PEM: &str = concat!(
"-----BEGIN CERTIFICATE-----\n",
    "MIIFrzCCA5egAwIBAgIQNBdQrsnhXAku8aG8fUI9xTANBgkqhkiG9w0BAQsFADA1\n",
    "MQswCQYDVQQGEwJubzEOMAwGA1UECgwFVElEQUwxFjAUBgNVBAMMDVRJREFMIFJv\n",
    "b3QgQ0EwHhcNMjAwMzE3MDgwMzQ2WhcNNDAwMjAxMDkwMzQ2WjAzMQswCQYDVQQG\n",
    "EwJubzEOMAwGA1UECgwFVElEQUwxFDASBgNVBAMMC1RJREFMIFRTIENBMIICIjAN\n",
    "BgkqhkiG9w0BAQEFAAOCAg8AMIICCgKCAgEAvuBuw3NjdQA2ofGvvOpJnJp89q+f\n",
    "AWLPoaqGrWaaJuw/4cUFP+kz/SiVuexsBHnbl1D621lq+grT0vfrgL0X5eZXBtKn\n",
    "rIlX66yXr/RcLCapI4OjDLiQ/kAd0qJKx6QNbie7VOyJTLd9hXDhngtCwTBP91j5\n",
    "e5hVK33SYQ3wLNF1jubG561Ct/aKNBTO1NrVtk5hOgnTlIMnfuP+kqbhKWRv/oU+\n",
    "Nq+qfbY39aRnbTgoZ9xOz7vygum+Vkq0R9Bx8KZqbXj8n8OsdxA+/r82DOSY3lma\n",
    "D2CMbKqqfXctKYE68YYfQpVFDs1laXcZgXlGLKwqBR9bTL+hY8waC9v6TzEBmU+a\n",
    "PUqdH+14NU5MRarGA4pbCgBpUPW8uAG998hBEmXydlm/d8WUOS+1odywNwAiw3qc\n",
    "zf9CbkBDtMhSjSIvcFmstX6/nFWWeloXKOAX37ojcIfpR/IDsNVdxIUqTHlwj2xr\n",
    "mLu8ZbKdkZAl7sAjC1klfA7lBls2ZoIxVmIHU9o8e99YMVcYHnqX0OqLngzL4rra\n",
    "+ufmBqeolJQHjJuuznXYKz7l3Xz7irVvfzZzJd1d6UgVrCFVbWVFxNMwQsShELip\n",
    "Xr4ViMxPk4fU5zMACC3pLzJ4mThcImD8+Ym+EIJrDTAL0RN82mG37f6wqXL/noHp\n",
    "oesYEKpC6FQA8v0CAwEAAaOBvDCBuTASBgNVHRMBAf8ECDAGAQH/AgEAMB8GA1Ud\n",
    "IwQYMBaAFIqbsL3OGur0wNK2jlhgVKKizg8rMB0GA1UdDgQWBBS3GeQDSguernws\n",
    "iK7RjGss42v36TAOBgNVHQ8BAf8EBAMCAYYwUwYDVR0fBEwwSjBIoEagRIZCaHR0\n",
    "cDovL2NybC50aWRhbGhpLmZpL2NybC9kOWI5YjVjMi1hNDJjLTQ2MDQtOGRiNi03\n",
    "ZTU0Zjk1OGY2Y2IuY3JsMA0GCSqGSIb3DQEBCwUAA4ICAQBZBPGz1OJsHr1NFAPK\n",
    "swL/NjJK2xK80vwZyiPeog/wJh3HAQEBlj6DUGRKGMZrvg7rj/oUVTa3RQ5hx/tx\n",
    "jzeHamDDHXSylA2z78wfpzktibiH+4ryHhijpobxvj38tjjVveWYXgH3ge5QIFih\n",
    "DD+KMRZ14BFJZ77FyJdqStaLxQE+pjRrztuvxbkrxOT1f5/yViumdokNzlT1IbfO\n",
    "CZFC8M3EOvIjGXWVRpwty+N1RnKW3BCRGN8UNWTVh/+XfHH7dM7a67oGw1/p+k6v\n",
    "+d+dBzF6Up59xwdKv0mvwtNCf6wiIZgMsniE7QXeDpktCup52/hpD7xNNgp6DZjd\n",
    "2gaQIJQV+Nq9PCZcdpj/2WNSCxKlAvu9qWkt6dXu9pCgh1EZQK9YERZVR4OqlFUB\n",
    "wf/3ssiNscV0Y5Ut4dyO2wysMbuGK2cYE46CheoOmh80+Ey9Dkf9QjSeaJZfxab2\n",
    "x++xZY43/+OcDPKKGJo7INvtAE+m4eHBUQbUrGWoh0hTc5tXrJIS+1CMX66vuuKA\n",
    "emXuhRzHqiUjwy+558qDTbmDsj1B3fAb4RCXS/zBl9/GxrNDfCVBHYu84j7d2Qtf\n",
    "7kqX2jY7Sg92tQv4yQQfT395UZCLku4MoaVMZPGb4sFMyg8o7gu0+MBfx/G/dgnP\n",
    "55wtdVtL3jxezmTavYgqx+qMLA==\n",
"-----END CERTIFICATE-----\n",
"-----BEGIN CERTIFICATE-----\n",
    "MIIFNjCCAx6gAwIBAgIQWO2pp96w7ja06H8Vk0VEiDANBgkqhkiG9w0BAQ0FADA1\n",
    "MQswCQYDVQQGEwJubzEOMAwGA1UECgwFVElEQUwxFjAUBgNVBAMMDVRJREFMIFJv\n",
    "b3QgQ0EwHhcNMjAwMjA1MTA1NTI1WhcNNDAwMjA1MTE1NTI1WjA1MQswCQYDVQQG\n",
    "EwJubzEOMAwGA1UECgwFVElEQUwxFjAUBgNVBAMMDVRJREFMIFJvb3QgQ0EwggIi\n",
    "MA0GCSqGSIb3DQEBAQUAA4ICDwAwggIKAoICAQCfWPE+WVPtda9FP6uIS4l0A8vh\n",
    "+VsmeUbq7hk9YZmA6HqNm8Lp2YjKBrW/rzDyK7zYF+Qe3/R9+cS0dCXQB1huVTG7\n",
    "LklY8dY1VwLSdUwJqe1+GGWm9C1UsUU+BZlfFQuFYECb/aQpCMOv9+ivybreb5Tj\n",
    "PSLM5Ba+O9CEC4+23CTfvCadi0h7miGdxMBqtSd5SaiBHBQyOnYTKGUekrkms09k\n",
    "5BuY5DBk1IWHbeLz13T65ZrLrMAuFjVD/q4FHw5IJG1iN1QLZKZfVqO89MB1hxFc\n",
    "aBVIPD5qCi1/vUwsrHOIYWvJGSqvg7h3vz5OR9T3AZbUcMu/uoPs+5cd8a2kza/0\n",
    "UVXmgy3AwJRBJfTathTwvczgbAzGgZbbht8Jtjl11eMwJ8XuNmRCpyxVkE/ehI+M\n",
    "euFn8QCG3YawFryrrAd89XBeiEJ3u+Orjc9V8VO26rHkxjmURgrcC+7w6cV/GlB3\n",
    "8Mb/18nSiyvxYeg5fUkJjwsD6/yOnD7X0nqspoC554HFiz1zZNgt2iKlX9yuzTr2\n",
    "336+rIr/ijQR9KvTXTEoSH9XKIoJzGp44AK90GVKsiLQYfEFj1RiA22eqx0T/vKE\n",
    "y32gYv7bfDuY1q+41oTDGAVC4YNSYvfr/HnxZ3FzuGylQYAvWy28aNk64TJJHZrE\n",
    "JXfer2/t4M9AwMAAmwIDAQABo0IwQDAPBgNVHRMBAf8EBTADAQH/MB0GA1UdDgQW\n",
    "BBSKm7C9zhrq9MDSto5YYFSios4PKzAOBgNVHQ8BAf8EBAMCAYYwDQYJKoZIhvcN\n",
    "AQENBQADggIBAB5mlBJ2MxK77ryz05gp83v2VTV4OfB7DVxfzUZW7eEXnNlhLfFP\n",
    "X5u+zp3LiAvyt4SpnvTTPHlUzUSYdz5Wiijsd+OO6VQQhma4iDdb7DnIznRBdrZ7\n",
    "7ahxtebGR2UtTVfRq15KvrWVYTsDOr95nQX88n9gUiCzloahDxYI37FYf7hg0ctC\n",
    "o56NelbC7zvFcYqPybpabwqaaBINKsV//d0KKAnPY3TWkWOp5lvmYB3wiHKCL16/\n",
    "rD+uHqbjA8igaAtgrnpiWmxRiajzei9UxIRGGar6JwOWNqbCmPnbBO6TdJqEz4Xs\n",
    "ylU15u/JMwfeMrCQMsBECdq/R6yxRZ6JRqymndT8c/pwPZ1xdFaaM3CUrE0gMITe\n",
    "kLU69W2p4Lm1Ul5ST+CoTGfLKwIfeUFSz9k3AG1s8aB3WS5Kjt13cmktuEO2WGRP\n",
    "iTy0ysjuCVqIoa137/1HepR6NYx7nPQARuC2v2b50rkmXC3wqtYeNuWY8vD0AVyM\n",
    "VGmriYp/v5UDS0JQCqzStDVzZoJvihssF/Cb9ExUzlYR7nrL09s90UinnGSwZG+l\n",
    "wt1erm0HKlygg2us7q8xBRTXLJGXcTZ8969C/6uPkKN5s9KHTZrswjXFz+0zLz2y\n",
    "42V7gw1nqPWH+f7wXqwxhoifvcAHIhNM02lLu6fJat0gQBtivBKEHUaG\n",
"-----END CERTIFICATE-----\n",
);

/// Split a multi-cert PEM bundle into individual certificates.
fn split_pem_bundle(bundle: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for line in bundle.lines() {
        current.push_str(line);
        current.push('\n');
        if line.contains("-----END CERTIFICATE-----") {
            out.push(std::mem::take(&mut current));
        }
    }
    out
}

/// Receiver state as reported over the WSS session. Updated continuously by
/// the reader task; read at selection time to surface receiver-owned playback
/// (TIDAL desktop app, companion app) without any LinkPlay httpapi probe.
#[derive(Default, Clone, Debug)]
pub struct ReceiverState {
    /// PlayerState as reported: "PLAYING" | "PAUSED" | "IDLE" | "COMPLETED"
    /// | "STOPPED" (exact receiver enum; may carry other values).
    pub player_state: String,
    pub position_ms: f64,
    pub duration_ms: f64,
    pub media_id: Option<String>,
    pub media_title: String,
    pub media_artists: Vec<String>,
    pub media_album: String,
}

impl ReceiverState {
    /// Terminal boundary: the receiver parked at/past the end of its media.
    /// A mid-track pause never qualifies (position well under duration).
    pub fn at_terminal_boundary(&self) -> bool {
        (self.player_state == "COMPLETED" || self.player_state == "STOPPED")
            || (self.player_state == "PAUSED"
                && self.duration_ms > 0.0
                && self.position_ms + 500.0 >= self.duration_ms)
    }
}

/// Fire-and-forget one WebSocket frame through the session channel.
///
/// This is deliberately non-blocking: `try_send` fails immediately when the
/// channel is full (writer wedged on a dead TCP sink) or closed (session torn
/// down), so a broken receiver can never turn a control command into an
/// unbounded await. Every frame dispatch in this module must go through this
/// helper instead of `tx.send(..).await`.
fn dispatch_frame(
    tx: &mpsc::Sender<Message>,
    command: &str,
    msg: Message,
) -> Result<(), String> {
    tx.try_send(msg).map_err(|e| {
        log::error!("TIDAL Connect WS dispatch failed for '{}': {}", command, e);
        format!("Failed to send {}: {}", command, e)
    })
}

/// Numeric field reader tolerant of int/float encodings.
fn num_f64(v: &serde_json::Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_i64().map(|i| i as f64))
}

pub struct ClientSession {
    pub device_id: String,
    pub tx: mpsc::Sender<Message>,
    pub session_id: Arc<RwLock<Option<String>>>,
    pub media_seq_no: AtomicU32,
    pub request_id: AtomicU32,
    pub position_secs: Arc<AtomicU32>,
    pub is_finished: Arc<AtomicBool>,
    pub has_media: Arc<AtomicBool>,
    pub current_media: Arc<RwLock<Option<Value>>>,
    /// Pending requestId -> response sender. Responses to commands sent via
    /// `request()` are matched here by the reader task; notifications are not
    /// affected (they carry no requestId).
    pub pending: Arc<StdRwLock<HashMap<u32, oneshot::Sender<Value>>>>,
    /// Continuous receiver-reported state (player state, position, media).
    pub receiver_state: Arc<RwLock<ReceiverState>>,
    /// Set synchronously BEFORE a commanded stop is dispatched, so the
    /// reader's end-of-queue detection never mistakes it for a natural end.
    pub stop_requested: Arc<AtomicBool>,
}

#[derive(Clone)]
pub struct TidalConnectClient {
    session: Arc<RwLock<Option<ClientSession>>>,
    app_handle: Arc<StdRwLock<Option<tauri::AppHandle>>>,
    /// True while a LinkPlay push-URL cast is in flight. The reader task
    /// suppresses `tidal-connect:disconnected` while this is set so an idle
    /// WebSocket teardown (30 s receiver timeout) does not drop the cast in
    /// the frontend.
    cast_active: Arc<AtomicBool>,
    /// Unix millis of the last receiver report showing real playback. The
    /// idle-release watchdog consults this so a cloud-queue cast (which has
    /// no LinkPlay poller to stamp `cast_status`) playing a long album is
    /// never handed back mid-play.
    ws_activity_ms: Arc<AtomicI64>,
}

impl TidalConnectClient {
    pub fn new() -> Self {
        Self {
            session: Arc::new(RwLock::new(None)),
            app_handle: Arc::new(StdRwLock::new(None)),
            cast_active: Arc::new(AtomicBool::new(false)),
            ws_activity_ms: Arc::new(AtomicI64::new(0)),
        }
    }

    /// Unix millis of the last receiver report of real playback over the WS
    /// session (0 = never).
    pub fn ws_activity_ms(&self) -> i64 {
        self.ws_activity_ms.load(Ordering::Relaxed)
    }

    /// Flip the cast-activity flag that gates `tidal-connect:disconnected`.
    pub fn set_cast_active(&self, active: bool) {
        self.cast_active.store(active, Ordering::Relaxed);
    }

    pub fn cast_active(&self) -> bool {
        self.cast_active.load(Ordering::Relaxed)
    }

    pub fn set_app_handle(&self, handle: tauri::AppHandle) {
        if let Ok(mut lock) = self.app_handle.write() {
            *lock = Some(handle);
        }
    }

    pub async fn is_connected(&self) -> bool {
        self.session.read().await.is_some()
    }

    pub async fn connected_device_id(&self) -> Option<String> {
        self.session.read().await.as_ref().map(|s| s.device_id.clone())
    }

    pub async fn connect(
        &self,
        device_id: &str,
        host: &str,
        port: u16,
        app: Option<tauri::AppHandle>,
        // The user's TIDAL user id as a decimal string (desktop-client
        // `sessionCredential`, Tideway-verified). The receiver pairs it with
        // its own partner cert; the cloud queue carries OAuth separately.
        session_credential: Option<String>,
    ) -> Result<(), String> {
        // Quiet teardown: an in-flight session being replaced by a new one is
        // a transport re-establish, not a user-facing disconnect; the emitter
        // lives on the explicit `disconnect()` path only.
        self.teardown_session().await;

        if let Some(a) = app {
            if let Ok(mut lock) = self.app_handle.write() {
                *lock = Some(a);
            }
        }

        let url = format!("wss://{}:{}/", host, port);
        log::info!("Connecting to TIDAL Connect receiver at {}", url);

        // Desktop-client TLS posture (Tideway #443): pin the TIDAL CA bundle
        // - receiver certs are signed by TIDAL's own CAs, so the system trust
        // store is actively wrong here - and keep hostname checks off because
        // device certs carry IP SANs, not DNS names. If the pinned handshake
        // is refused (older firmware, rotated chain), fall back to the
        // permissive connector so local controls keep working.
        let pinned = {
            let mut builder = native_tls::TlsConnector::builder();
            for pem in split_pem_bundle(TIDAL_CA_BUNDLE_PEM) {
                let cert = native_tls::Certificate::from_pem(pem.as_bytes())
                    .map_err(|e| format!("TIDAL CA parse failed: {}", e))?;
                builder.add_root_certificate(cert);
            }
            builder
                .build()
                .map(Connector::NativeTls)
                .map_err(|e| format!("Failed to build TLS connector: {}", e))?
        };
        let permissive = {
            let mut builder = native_tls::TlsConnector::builder();
            builder.danger_accept_invalid_certs(true);
            builder.danger_accept_invalid_hostnames(true);
            builder
                .build()
                .map(Connector::NativeTls)
                .map_err(|e| format!("Failed to build TLS connector: {}", e))?
        };

        // The receiver normally answers within one round trip, but an A98
        // that accepts TCP and stalls TLS would otherwise hold the caller
        // (select_device / transparent reconnect inside play_tidal_track)
        // forever with no timeout of its own.
        let handshake = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            tokio_tungstenite::connect_async_tls_with_config(
                &url,
                None,
                false,
                Some(pinned),
            ),
        )
        .await;
        let (ws_stream, response) = match handshake {
            Ok(Ok(pair)) => pair,
            other => {
                let reason = match other {
                    Ok(Err(e)) => format!("{}", e),
                    Err(_) => "timed out after 10s".to_string(),
                    Ok(Ok(_)) => unreachable!("matched above"),
                };
                log::warn!(
                    "Pinned-TIDAL-CA handshake to {} failed ({}); retrying with permissive TLS",
                    url,
                    reason
                );
                tokio::time::timeout(
                    std::time::Duration::from_secs(10),
                    tokio_tungstenite::connect_async_tls_with_config(
                        &url,
                        None,
                        false,
                        Some(permissive),
                    ),
                )
                .await
                .map_err(|_| format!("WebSocket handshake to {} timed out after 10s", url))?
                .map_err(|e| format!("WebSocket handshake failed to {}: {}", url, e))?
            }
        };

        log::info!(
            "Connected to TIDAL Connect receiver. Handshake HTTP status: {}",
            response.status()
        );

        let (mut write, mut read) = ws_stream.split();
        let (tx, mut rx) = mpsc::channel::<Message>(32);

        let session_id = Arc::new(RwLock::new(None));
        let session_id_clone = session_id.clone();
        let position_secs = Arc::new(AtomicU32::new(0));
        let position_secs_clone = position_secs.clone();
        let is_finished = Arc::new(AtomicBool::new(false));
        let is_finished_clone = is_finished.clone();
        let has_media = Arc::new(AtomicBool::new(false));
        let current_media = Arc::new(RwLock::new(None));
        let current_media_clone = current_media.clone();
        let pending: Arc<StdRwLock<HashMap<u32, oneshot::Sender<Value>>>> = Arc::new(StdRwLock::new(HashMap::new()));
        let pending_clone = pending.clone();
        let receiver_state = Arc::new(RwLock::new(ReceiverState::default()));
        let receiver_state_clone = receiver_state.clone();
        let stop_requested = Arc::new(AtomicBool::new(false));
        let stop_requested_clone = stop_requested.clone();
        let tx_reader = tx.clone();
        let app_handle_clone = self.app_handle.clone();
        let session_clear = self.session.clone();
        let ws_activity = self.ws_activity_ms.clone();

        // Writer task. Also emits a control-frame ping every 20 s: the
        // receiver historically tears down idle sessions, and outbound
        // activity keeps the channel alive.
        tokio::spawn(async move {
            let mut keepalive = tokio::time::interval(std::time::Duration::from_secs(20));
            keepalive.tick().await;
            loop {
                tokio::select! {
                    maybe_msg = rx.recv() => {
                        let Some(msg) = maybe_msg else { break };
                        if let Message::Text(text) = &msg {
                            // Frames that carry OAuth credentials (loadCloudQueue's
                            // oauthParameters) are NEVER printed: the log must stay
                            // token-free even at debug level.
                            if text.contains("oauthParameters") {
                                log::debug!(
                                    "TIDAL Connect send: <redacted frame, {} bytes, contains credentials>",
                                    text.len()
                                );
                            } else {
                                log::debug!("TIDAL Connect send: {}", text);
                            }
                        }
                        if let Err(e) = write.send(msg).await {
                            log::error!("TIDAL Connect WebSocket write error: {}", e);
                            break;
                        }
                    }
                    _ = keepalive.tick() => {
                        if let Err(e) = write.send(Message::Ping(Default::default())).await {
                            log::error!("TIDAL Connect WebSocket keepalive error: {}", e);
                            break;
                        }
                    }
                }
            }
        });

        // Reader task
        let dev_id_clone = device_id.to_string();
        let cast_active_shared = Arc::clone(&self.cast_active);
        let has_media_reader = has_media.clone();
        tokio::spawn(async move {
            // A98 firmware answers every new session with a single
            // notifyDeviceStatusChanged advertising the tisoc app layer's
            // stale volume (observed constant 0.11) regardless of the actual
            // audible LinkPlay volume register (httpapi `vol`). Trusting it
            // snapped the renderer's volume indicator down on every
            // skip/track switch because every push-URL cast re-establishes
            // the idle-closed WS session. Suppress that one advertisement;
            // later notifies are genuine mid-session hardware changes.
            // Under a cloud-queue cast there is no push-URL register, so the
            // FIRST advertisement is also forwarded (see cloud_media_active).
            let mut suppress_next_volume = false;
            // End-of-queue boundary detection (WiiM parks PAUSED at/past the
            // track duration; other receivers may send COMPLETED/STOPPED).
            // One observation arms a delayed confirmation so a transient
            // boundary state between queue items cannot fake a natural end.
            let mut boundary_armed = false;
            while let Some(msg_res) = read.next().await {
                match msg_res {
                    Ok(Message::Text(text)) => {
                        log::info!("TIDAL Connect [{}] recv: {}", dev_id_clone, text);
                        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&text) {
                            // 1) Match a response to a pending requestId and
                            // resolve its waiter. Response frames are not
                            // notifications; skip the event handling below.
                            if let Some(rid) = parsed.get("requestId").and_then(|r| r.as_u64()) {
                                let sender = pending_clone
                                    .write()
                                    .ok()
                                    .and_then(|mut p| p.remove(&(rid as u32)));
                                if let Some(sender) = sender {
                                    let _ = sender.send(parsed.clone());
                                    continue;
                                }
                            }
                            if let Some(cmd) = parsed.get("command").and_then(|c| c.as_str()) {
                                match cmd {
                                    "notifySessionStarted" | "startSession" => {
                                        if let Some(sid) = parsed.get("sessionId").and_then(|s| s.as_str()) {
                                            let mut lock = session_id_clone.write().await;
                                            *lock = Some(sid.to_string());
                                            log::info!("TIDAL Connect session active: {}", sid);
                                        }
                                        suppress_next_volume = true;
                                    }
                                    "notifyDeviceStatusChanged" => {
                                        if suppress_next_volume {
                                            suppress_next_volume = false;
                                            log::debug!(
                                                "TIDAL Connect [{}] suppressing session-start volume advertisement \
                                                 (A98 reports stale tisoc-app volume; LinkPlay register is authoritative)",
                                                dev_id_clone
                                            );
                                            continue;
                                        }
                                        if let Some(vol) = parsed.get("volume") {
                                            if let Some(lvl) = vol
                                                .get("level")
                                                .and_then(|l| l.as_f64().or_else(|| l.as_i64().map(|i| i as f64)))
                                            {
                                                let normalized = if lvl > 1.0 {
                                                    (lvl / 100.0).clamp(0.0, 1.0)
                                                } else {
                                                    lvl.clamp(0.0, 1.0)
                                                };
                                                log::info!(
                                                    "TIDAL Connect [{}] remote device status volume: {:.2}",
                                                    dev_id_clone,
                                                    normalized
                                                );
                                                let app_opt = app_handle_clone.read().ok().and_then(|g| g.clone());
                                                if let Some(app) = app_opt {
                                                    use tauri::Emitter;
                                                    let _ = app.emit("tidal-connect:volume", normalized);
                                                }
                                            }
                                        }
                                    }
                                    "notifySessionEnded" => {
                                        log::info!(
                                            "TIDAL Connect [{}] session ended by remote receiver",
                                            dev_id_clone
                                        );
                                    }
                                    "notifyPlayerStatusChanged" => {
                                        // Position/duration arrive in ms (desktop-client
                                        // protocol, Tideway-verified); Sone's public
                                        // position surface is seconds.
                                        let prog = parsed
                                            .get("progress")
                                            .and_then(num_f64)
                                            .or_else(|| parsed.get("position").and_then(num_f64));
                                        if let Some(prog) = prog {
                                            position_secs_clone
                                                .store((prog / 1000.0).max(0.0) as u32, Ordering::Relaxed);
                                        }
                                        if let Some(dur) = parsed.get("duration").and_then(num_f64) {
                                            receiver_state_clone.write().await.duration_ms = dur;
                                        }
                                        if let Some(st) = parsed.get("playerState").and_then(|s| s.as_str()) {
                                            log::info!("TIDAL Connect remote player status: {}", st);
                                            if st == "COMPLETED" || st == "STOPPED" {
                                                is_finished_clone.store(true, Ordering::Relaxed);
                                            } else if st == "PLAYING" {
                                                is_finished_clone.store(false, Ordering::Relaxed);
                                                // Real playback is cast activity: the idle
                                                // watchdog never releases a receiver that is
                                                // genuinely playing (cloud casts have no
                                                // LinkPlay poller to stamp this).
                                                ws_activity.store(
                                                    std::time::SystemTime::now()
                                                        .duration_since(std::time::UNIX_EPOCH)
                                                        .map(|d| d.as_millis() as i64)
                                                        .unwrap_or(0),
                                                    Ordering::Relaxed,
                                                );
                                            }
                                            let boundary = {
                                                let mut rs = receiver_state_clone.write().await;
                                                rs.player_state = st.to_string();
                                                if let Some(prog) = prog {
                                                    rs.position_ms = prog;
                                                }
                                                rs.at_terminal_boundary()
                                            };
                                            // Cloud-cast end-of-queue detection (WiiM parks
                                            // PAUSED at/past the track duration): arm on the
                                            // first boundary observation, confirm after a
                                            // quiet period, so a transient boundary between
                                            // queue items cannot fake a natural end. A
                                            // commanded stop sets stop_requested BEFORE the
                                            // command is dispatched, and clears the media
                                            // flag, so it never reaches this path.
                                            if boundary
                                                && !boundary_armed
                                                && has_media_reader.load(Ordering::Relaxed)
                                                && !stop_requested_clone.load(Ordering::Relaxed)
                                            {
                                                boundary_armed = true;
                                                let app_e =
                                                    app_handle_clone.read().ok().and_then(|g| g.clone());
                                                let rs_c = receiver_state_clone.clone();
                                                let hm_c = has_media_reader.clone();
                                                let sr_c = stop_requested_clone.clone();
                                                tokio::spawn(async move {
                                                    tokio::time::sleep(Duration::from_millis(1500)).await;
                                                    let still = rs_c.read().await.at_terminal_boundary();
                                                    if still
                                                        && hm_c.load(Ordering::Relaxed)
                                                        && !sr_c.load(Ordering::Relaxed)
                                                    {
                                                        if let Some(app) = app_e {
                                                            use tauri::Emitter;
                                                            log::info!(
                                                                "TIDAL Connect cloud queue reached its end (terminal boundary confirmed)"
                                                            );
                                                            let _ = app.emit("tidal-connect:track-ended", ());
                                                        }
                                                    }
                                                });
                                            } else if !boundary {
                                                boundary_armed = false;
                                            }
                                        }
                                    }
                                    "notifyMediaChanged" | "notifyMediaInfoChanged" => {
                                        let media = parsed
                                            .get("mediaInfo")
                                            .cloned()
                                            .unwrap_or_else(|| parsed.clone());
                                        let media_id = media
                                            .get("mediaId")
                                            .and_then(|v| v.as_str())
                                            .map(String::from)
                                            .or_else(|| {
                                                media.get("itemId").and_then(|v| v.as_str()).map(String::from)
                                            });
                                        let meta = media
                                            .get("metadata")
                                            .cloned()
                                            .unwrap_or_else(|| json!({}));
                                        {
                                            let mut rs = receiver_state_clone.write().await;
                                            rs.media_id = media_id.clone();
                                            rs.media_title = meta
                                                .get("title")
                                                .and_then(|v| v.as_str())
                                                .unwrap_or("")
                                                .to_string();
                                            rs.media_album = meta
                                                .get("albumTitle")
                                                .and_then(|v| v.as_str())
                                                .unwrap_or("")
                                                .to_string();
                                            rs.media_artists = meta
                                                .get("artists")
                                                .and_then(|v| v.as_array())
                                                .map(|list| {
                                                    list.iter()
                                                        .filter_map(|a| {
                                                            a.as_str().map(String::from).or_else(|| {
                                                                a.get("name")
                                                                    .and_then(|n| n.as_str())
                                                                    .map(String::from)
                                                            })
                                                        })
                                                        .collect()
                                                })
                                                .unwrap_or_default();
                                            if let Some(dur) = meta.get("duration").and_then(num_f64) {
                                                rs.duration_ms = dur;
                                            }
                                        }
                                        // Cloud-cast advance: the receiver moved to the next
                                        // queue item by itself (gapless). Only fires while a
                                        // cloud queue is loaded (has_media), and only when
                                        // the mediaId actually changed - the load-time report
                                        // for the SAME item is not an advance.
                                        if let Some(new_id) = media_id {
                                            let prev = current_media_clone
                                                .read()
                                                .await
                                                .as_ref()
                                                .and_then(|m: &Value| m.get("mediaId"))
                                                .and_then(|v| v.as_str())
                                                .map(String::from);
                                            let changed = has_media_reader.load(Ordering::Relaxed)
                                                && prev.as_ref().map(|p| p != &new_id).unwrap_or(true);
                                            if changed {
                                                *current_media_clone.write().await = Some(media);
                                                if let Ok(track_id) = new_id.parse::<u64>() {
                                                    if let Some(app) =
                                                        app_handle_clone.read().ok().and_then(|g| g.clone())
                                                    {
                                                        use tauri::Emitter;
                                                        log::info!(
                                                            "TIDAL Connect [{}] receiver advanced cloud queue to track {}",
                                                            dev_id_clone,
                                                            track_id
                                                        );
                                                        let _ = app.emit(
                                                            "tidal-connect:track-advanced",
                                                            crate::tidal_connect::CastAdvance {
                                                                index: 0,
                                                                track_id,
                                                                stream_info: None,
                                                            },
                                                        );
                                                    }
                                                }
                                            } else if prev.is_none() {
                                                *current_media_clone.write().await = Some(media);
                                            }
                                        }
                                    }
                                    "requestQueueItems" => {
                                        let queue_req_id = parsed
                                            .get("packet")
                                            .and_then(|p| p.get("queueRequestId"))
                                            .and_then(|r| r.as_u64())
                                            .or_else(|| parsed.get("queueRequestId").and_then(|r| r.as_u64()))
                                            .unwrap_or(0);

                                        let cur_media = current_media_clone.read().await.clone();
                                        let media_infos = if let Some(m) = cur_media {
                                            vec![m]
                                        } else {
                                            vec![]
                                        };

                                        let resp = json!({
                                            "command": "respondQueueItems",
                                            "packet": {
                                                "queueRequestId": queue_req_id,
                                                "mediaInfos": media_infos,
                                                "hasBegin": true,
                                                "hasEnd": true
                                            }
                                        });

                                        log::info!(
                                            "TIDAL Connect [{}] responding to requestQueueItems (queueRequestId={})",
                                            dev_id_clone,
                                            queue_req_id
                                        );
                                        // try_send: never block the reader on a
                                        // channel the writer can no longer drain.
                                        let _ = tx_reader.try_send(Message::Text(resp.to_string()));
                                    }
                                    "notifyPlaybackError" | "notifyContentServerError" | "notifyQueueServerError" | "notifySessionError" => {
                                        // Codes only: server error payloads can carry URLs,
                                        // bearer credentials or a raw authentication response.
                                        log::warn!(
                                            "TIDAL Connect remote error: {} (errorCode {:?})",
                                            cmd,
                                            parsed.get("errorCode")
                                        );
                                    }
                                    _ => {
                                        log::debug!("TIDAL Connect unhandled event: {}", cmd);
                                    }
                                }
                            }
                        }
                    }
                    Ok(Message::Close(frame)) => {
                        log::info!("TIDAL Connect [{}] closed: {:?}", dev_id_clone, frame);
                        break;
                    }
                    // Reply to receiver pings: in a split stream tokio-tungstenite
                    // does not auto-pong, and an unanswered ping makes the
                    // receiver close the session after roughly 10 seconds.
                    // try_send keeps the reader from wedging on a full channel
                    // when the writer task is stuck on a dead socket.
                    Ok(Message::Ping(data)) => {
                        let _ = tx_reader.try_send(Message::Pong(data));
                    }
                    Ok(Message::Pong(_)) => {}
                    Ok(_) => {}
                    Err(e) => {
                        log::warn!("TIDAL Connect [{}] read error: {}", dev_id_clone, e);
                        break;
                    }
                }
            }

            log::info!("TIDAL Connect [{}] reader loop terminated, clearing session", dev_id_clone);
            {
                let mut lock = session_clear.write().await;
                *lock = None;
            }
            let app_opt = app_handle_clone.read().ok().and_then(|g| g.clone());
            if let Some(app) = app_opt {
                use tauri::Emitter;
                // While a push-URL cast is active, an idle WebSocket teardown
                // must NOT reset the caster (the transport lives on the
                // LinkPlay side, not this session).
                let still_casting = cast_active_shared.load(Ordering::Relaxed);
                if !still_casting {
                    let _ = app.emit("tidal-connect:disconnected", ());
                } else {
                    log::info!(
                        "TIDAL Connect [{}] session idle-closed; push-URL cast continues",
                        dev_id_clone
                    );
                }
            }
        });

        let new_session = ClientSession {
            device_id: device_id.to_string(),
            tx: tx.clone(),
            session_id: session_id.clone(),
            media_seq_no: AtomicU32::new(1),
            request_id: AtomicU32::new(1),
            position_secs: position_secs.clone(),
            is_finished: is_finished.clone(),
            has_media: has_media.clone(),
            current_media: current_media.clone(),
            pending,
            receiver_state: receiver_state.clone(),
            stop_requested: stop_requested.clone(),
        };

        // Send startSession handshake. Identity matches the official desktop
        // client (Tideway #443 finding: receivers may whitelist the appId; the
        // real client sends "tidal"/"tidal" and a decimal user-id credential).
        let start_cmd = json!({
            "command": "startSession",
            "appId": "tidal",
            "appName": "tidal",
            "sessionCredential": session_credential.unwrap_or_default(),
        });

        dispatch_frame(&tx, "startSession", Message::Text(start_cmd.to_string()))?;

        let mut lock = self.session.write().await;
        *lock = Some(new_session);

        Ok(())
    }

    /// Drop any live WS session without notifying the UI.
    ///
    /// Used by `connect_until_ok` housekeeping before establishing a new
    /// session (reconnect after the receiver idle-closes the previous one). A
    /// push-URL cast survives idle session closures, and emitting
    /// `tidal-connect:disconnected` here would reset the renderer's
    /// `activeDeviceAtom` to local mid-cast on EVERY skip or album switch.
    async fn teardown_session(&self) {
        let mut lock = self.session.write().await;
        if let Some(session) = lock.take() {
            // Some receivers never acknowledge endSession; flush the frame
            // and move on (Tideway #443 review finding). `try_send`, never
            // `send`: the writer task may already be dead (its socket failed
            // mid-frame), and a bounded channel drained by a dead writer
            // makes a blocking `send` hang forever.
            let sid = session.session_id.read().await.clone();
            let mut end_cmd = json!({ "command": "endSession", "stopCasting": false });
            if let Some(s) = sid {
                end_cmd["sessionId"] = json!(s);
            }
            if session.tx.try_send(Message::Text(end_cmd.to_string())).is_err() {
                log::debug!(
                    "TIDAL Connect [{}] endSession dropped (writer channel closed or full)",
                    session.device_id
                );
            }
        }
    }

    pub async fn disconnect(&self) {
        let was_device = self.connected_device_id().await;
        self.teardown_session().await;
        let app_opt = self.app_handle.read().ok().and_then(|g| g.clone());
        if let Some(app) = app_opt {
            use tauri::Emitter;
            log::info!(
                "TIDAL Connect session for {:?} ended; notifying UI of disconnect",
                was_device
            );
            let _ = app.emit("tidal-connect:disconnected", ());
        }
    }

    pub async fn has_media(&self) -> bool {
        let lock = self.session.read().await;
        if let Some(session) = lock.as_ref() {
            session.has_media.load(Ordering::Relaxed)
        } else {
            false
        }
    }

    /// Snapshot of the receiver-reported state (reader-task maintained).
    pub async fn receiver_state(&self) -> Option<ReceiverState> {
        let lock = self.session.read().await;
        let rs = match lock.as_ref() {
            Some(s) => s.receiver_state.read().await.clone(),
            None => return None,
        };
        let mut rs = rs;
        if rs.duration_ms == 0.0 {
            // The session-start media advertisement sometimes lacks a
            // duration; fall back to the loaded media's own.
            if let Some(m) = lock.as_ref().and_then(|s| s.current_media.try_read().ok()) {
                if let Some(m) = m.as_ref() {
                    if let Some(d) = m.pointer("/metadata/duration").and_then(num_f64) {
                        rs.duration_ms = d;
                    }
                }
            }
        }
        Some(rs)
    }

    /// Flag a commanded stop BEFORE dispatching it, so end-of-queue
    /// detection in the reader never mistakes it for a natural end.
    pub async fn set_stop_requested(&self) {
        let lock = self.session.read().await;
        if let Some(session) = lock.as_ref() {
            session.stop_requested.store(true, Ordering::Relaxed);
        }
    }

    /// Clear the loaded-media bookkeeping (cloud cast torn down, or a
    /// selection reset). Clears the stop flag set by `set_stop_requested`.
    pub async fn clear_media(&self) {
        let lock = self.session.read().await;
        if let Some(session) = lock.as_ref() {
            session.has_media.store(false, Ordering::Relaxed);
            session.stop_requested.store(false, Ordering::Relaxed);
            *session.current_media.write().await = None;
            let mut rs = session.receiver_state.write().await;
            rs.player_state.clear();
            rs.media_id = None;
            rs.position_ms = 0.0;
            rs.duration_ms = 0.0;
        }
    }

    /// Send one command frame and await its matching response
    /// (`resultCode != 0` is a failure). The frame is never logged: callers
    /// may embed OAuth credentials (see `load_cloud_queue`).
    async fn request(&self, mut frame: Value, command: &str, timeout: Duration) -> Result<Value, String> {
        let lock = self.session.read().await;
        let session = lock
            .as_ref()
            .ok_or_else(|| "No active TIDAL Connect session".to_string())?;
        let rid = session.request_id.fetch_add(1, Ordering::SeqCst);
        frame["requestId"] = json!(rid);
        let (tx, rx) = oneshot::channel();
        if let Ok(mut p) = session.pending.write() {
            p.insert(rid, tx);
        }
        let dispatch = dispatch_frame(&session.tx, command, Message::Text(frame.to_string()));
        drop(lock);
        dispatch?;
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(resp)) => {
                let code = resp.get("resultCode").and_then(|c| c.as_i64()).unwrap_or(0);
                if code != 0 {
                    return Err(format!("{} failed (resultCode {})", command, code));
                }
                Ok(resp)
            }
            Ok(Err(_)) => Err(format!("{}: session closed while awaiting response", command)),
            Err(_) => {
                // Remove the stale waiter so a late response cannot resolve
                // into a recycled future.
                if let Ok(session) = self.session.try_read() {
                    if let Some(session) = session.as_ref() {
                        if let Ok(mut p) = session.pending.write() {
                            p.remove(&rid);
                        }
                    }
                }
                Err(format!("{} timed out after {:?}", command, timeout))
            }
        }
    }

    /// Hand a prepared cloud queue to the receiver (Tideway-verified route;
    /// NEVER `loadLocalQueue`, which crashes the receiver's process). The
    /// payload carries OAuth tokens and is logged nowhere: the writer task
    /// redacts credential frames and the reader never sees outbound traffic.
    pub async fn load_cloud_queue(&self, payload: Value) -> Result<(), String> {
        let mut frame = payload;
        frame["command"] = json!("loadCloudQueue");
        let current_media_info = frame.get("currentMediaInfo").cloned();
        // Optimistic media bookkeeping BEFORE dispatch: while a previous
        // cloud cast is still loaded, the receiver's load-time
        // notifyMediaChanged can race ahead of this command's response, and
        // comparing against the NEW media makes that report a no-op instead
        // of a spurious queue advance.
        if let Some(media) = &current_media_info {
            let lock = self.session.read().await;
            if let Some(session) = lock.as_ref() {
                *session.current_media.write().await = Some(media.clone());
            }
        }
        self.request(frame, "loadCloudQueue", Duration::from_secs(10))
            .await?;
        let lock = self.session.read().await;
        if let Some(session) = lock.as_ref() {
            session.has_media.store(true, Ordering::SeqCst);
            if let Some(media) = current_media_info {
                *session.current_media.write().await = Some(media);
            }
        }
        log::info!("TIDAL Connect loadCloudQueue accepted (payload never logged: carries OAuth tokens)");
        Ok(())
    }

    pub async fn play(&self) -> Result<(), String> {
        let lock = self.session.read().await;
        let session = lock.as_ref().ok_or_else(|| "No active TIDAL Connect session".to_string())?;
        let seq = session.media_seq_no.fetch_add(1, Ordering::SeqCst);
        let req_id = session.request_id.fetch_add(1, Ordering::SeqCst);

        let cmd = json!({
            "command": "play",
            "mediaSeqNo": seq,
            "requestId": req_id,
            "packet": {
                "requestId": req_id
            }
        });

        log::info!("TIDAL Connect dispatching play");
        dispatch_frame(
            &session.tx,
            "play",
            Message::Text(cmd.to_string()),
        )
        .map_err(|e| format!("Failed to send play: {}", e))
    }

    pub async fn pause(&self) -> Result<(), String> {
        let lock = self.session.read().await;
        let session = lock.as_ref().ok_or_else(|| "No active TIDAL Connect session".to_string())?;
        let seq = session.media_seq_no.fetch_add(1, Ordering::SeqCst);
        let req_id = session.request_id.fetch_add(1, Ordering::SeqCst);

        let cmd = json!({
            "command": "pause",
            "mediaSeqNo": seq,
            "requestId": req_id,
            "packet": {
                "requestId": req_id
            }
        });

        log::info!("TIDAL Connect dispatching pause");
        dispatch_frame(
            &session.tx,
            "pause",
            Message::Text(cmd.to_string()),
        )
        .map_err(|e| format!("Failed to send pause: {}", e))
    }

    pub async fn stop(&self) -> Result<(), String> {
        let lock = self.session.read().await;
        let session = lock.as_ref().ok_or_else(|| "No active TIDAL Connect session".to_string())?;
        let seq = session.media_seq_no.fetch_add(1, Ordering::SeqCst);
        let req_id = session.request_id.fetch_add(1, Ordering::SeqCst);

        let cmd = json!({
            "command": "stop",
            "mediaSeqNo": seq,
            "requestId": req_id,
            "packet": {
                "requestId": req_id
            }
        });

        log::info!("TIDAL Connect dispatching stop");
        dispatch_frame(
            &session.tx,
            "stop",
            Message::Text(cmd.to_string()),
        )
        .map_err(|e| format!("Failed to send stop: {}", e))
    }

    pub async fn seek(&self, position_ms: u64) -> Result<(), String> {
        let lock = self.session.read().await;
        let session = lock.as_ref().ok_or_else(|| "No active TIDAL Connect session".to_string())?;
        let req_id = session.request_id.fetch_add(1, Ordering::SeqCst);

        // Native ms seek over the session (desktop-client shape): this is the
        // first receiver transport in Sone that can seek the decoder itself -
        // the LinkPlay push-URL path needed a manifest trim for the same job.
        let cmd = json!({
            "command": "seek",
            "position": position_ms,
            "requestId": req_id
        });

        log::info!("TIDAL Connect dispatching seek ({}ms)", position_ms);
        dispatch_frame(
            &session.tx,
            "seek",
            Message::Text(cmd.to_string()),
        )
        .map_err(|e| format!("Failed to send seek: {}", e))
    }

    pub async fn next_track(&self) -> Result<(), String> {
        self.simple_command("next", "next").await
    }

    pub async fn previous_track(&self) -> Result<(), String> {
        self.simple_command("previous", "previous").await
    }

    pub async fn set_repeat_mode(&self, mode: &str) -> Result<(), String> {
        // RepeatMode enum: OFF | ALL | ONE. Receivers silently ignore
        // "SINGLE" (Tideway #444 review finding) - "ONE" is what the desktop
        // client sends.
        let lock = self.session.read().await;
        let session = lock.as_ref().ok_or_else(|| "No active TIDAL Connect session".to_string())?;
        let req_id = session.request_id.fetch_add(1, Ordering::SeqCst);
        let cmd = json!({
            "command": "setRepeatMode",
            "repeatMode": mode,
            "requestId": req_id
        });
        log::info!("TIDAL Connect dispatching setRepeatMode ({})", mode);
        dispatch_frame(&session.tx, "setRepeatMode", Message::Text(cmd.to_string()))
            .map_err(|e| format!("Failed to send setRepeatMode: {}", e))
    }

    pub async fn set_shuffle(&self, shuffle: bool) -> Result<(), String> {
        let lock = self.session.read().await;
        let session = lock.as_ref().ok_or_else(|| "No active TIDAL Connect session".to_string())?;
        let req_id = session.request_id.fetch_add(1, Ordering::SeqCst);
        let cmd = json!({
            "command": "setShuffle",
            "shuffle": shuffle,
            "requestId": req_id
        });
        log::info!("TIDAL Connect dispatching setShuffle ({})", shuffle);
        dispatch_frame(&session.tx, "setShuffle", Message::Text(cmd.to_string()))
            .map_err(|e| format!("Failed to send setShuffle: {}", e))
    }

    pub async fn select_queue_item(&self, media_info: Value) -> Result<(), String> {
        let lock = self.session.read().await;
        let session = lock.as_ref().ok_or_else(|| "No active TIDAL Connect session".to_string())?;
        let req_id = session.request_id.fetch_add(1, Ordering::SeqCst);
        let cmd = json!({
            "command": "selectQueueItem",
            "mediaInfo": media_info,
            "policy": { "canNext": true, "canPrevious": true },
            "requestId": req_id
        });
        log::info!("TIDAL Connect dispatching selectQueueItem");
        dispatch_frame(&session.tx, "selectQueueItem", Message::Text(cmd.to_string()))
            .map_err(|e| format!("Failed to send selectQueueItem: {}", e))
    }

    pub async fn refresh_queue(&self, queue_id: &str) -> Result<(), String> {
        let lock = self.session.read().await;
        let session = lock.as_ref().ok_or_else(|| "No active TIDAL Connect session".to_string())?;
        let req_id = session.request_id.fetch_add(1, Ordering::SeqCst);
        let cmd = json!({
            "command": "refreshQueue",
            "queueId": queue_id,
            "requestId": req_id
        });
        log::info!("TIDAL Connect dispatching refreshQueue");
        dispatch_frame(&session.tx, "refreshQueue", Message::Text(cmd.to_string()))
            .map_err(|e| format!("Failed to send refreshQueue: {}", e))
    }

    /// Fire-and-forget one-command frame with the desktop-client shape.
    async fn simple_command(&self, command: &str, label: &str) -> Result<(), String> {
        let lock = self.session.read().await;
        let session = lock.as_ref().ok_or_else(|| "No active TIDAL Connect session".to_string())?;
        let req_id = session.request_id.fetch_add(1, Ordering::SeqCst);
        let cmd = json!({
            "command": command,
            "requestId": req_id
        });
        log::info!("TIDAL Connect dispatching {}", label);
        dispatch_frame(&session.tx, label, Message::Text(cmd.to_string()))
            .map_err(|e| format!("Failed to send {}: {}", label, e))
    }

    pub async fn set_volume(&self, level: f64) -> Result<(), String> {
        let lock = self.session.read().await;
        let session = lock.as_ref().ok_or_else(|| "No active TIDAL Connect session".to_string())?;
        let seq = session.media_seq_no.fetch_add(1, Ordering::SeqCst);
        let req_id = session.request_id.fetch_add(1, Ordering::SeqCst);
        let clamped = level.clamp(0.0, 1.0);

        let cmd = json!({
            "command": "setVolume",
            "mediaSeqNo": seq,
            "requestId": req_id,
            "packet": {
                "level": clamped,
                "requestId": req_id
            }
        });

        log::info!("TIDAL Connect dispatching setVolume ({:.2})", clamped);
        dispatch_frame(
            &session.tx,
            "setVolume",
            Message::Text(cmd.to_string()),
        )
        .map_err(|e| format!("Failed to send setVolume: {}", e))
    }

    pub async fn set_mute(&self, mute: bool) -> Result<(), String> {
        let lock = self.session.read().await;
        let session = lock.as_ref().ok_or_else(|| "No active TIDAL Connect session".to_string())?;
        let seq = session.media_seq_no.fetch_add(1, Ordering::SeqCst);
        let req_id = session.request_id.fetch_add(1, Ordering::SeqCst);

        let cmd = json!({
            "command": "setMute",
            "mediaSeqNo": seq,
            "requestId": req_id,
            "packet": {
                "mute": mute,
                "requestId": req_id
            }
        });

        log::info!("TIDAL Connect dispatching setMute ({})", mute);
        dispatch_frame(
            &session.tx,
            "setMute",
            Message::Text(cmd.to_string()),
        )
        .map_err(|e| format!("Failed to send setMute: {}", e))
    }

    pub async fn set_volume_mute(&self, volume: f64, mute: bool) -> Result<(), String> {
        self.set_volume(volume).await?;
        if mute {
            self.set_mute(true).await?;
        }
        Ok(())
    }

    pub async fn get_position(&self) -> f32 {
        let lock = self.session.read().await;
        if let Some(session) = lock.as_ref() {
            session.position_secs.load(Ordering::Relaxed) as f32
        } else {
            0.0
        }
    }

    pub async fn is_finished(&self) -> bool {
        let lock = self.session.read().await;
        if let Some(session) = lock.as_ref() {
            session.is_finished.load(Ordering::Relaxed)
        } else {
            false
        }
    }
}
