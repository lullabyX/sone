use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::error::SoneError;
use crate::updater::{self, UpdateError};
use crate::AppState;

const PROGRESS_EVENT: &str = "appimage-update-progress";
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
const SMALL_FILE_TIMEOUT: Duration = Duration::from_secs(10);
const FIRST_BYTE_TIMEOUT: Duration = Duration::from_secs(30);
const STALL_TIMEOUT: Duration = Duration::from_secs(30);
// The shared client caps whole requests at 30 s; stalls are caught per chunk instead.
const DOWNLOAD_BACKSTOP: Duration = Duration::from_secs(24 * 60 * 60);
const USER_AGENT: &str = "SONE-update-checker";

#[derive(Clone, Serialize)]
struct Progress {
    downloaded: u64,
    total: u64,
}

struct Throttle {
    last: Option<Instant>,
}

impl Throttle {
    fn ready(&mut self, now: Instant, done: u64, total: u64) -> bool {
        let due = done >= total
            || self
                .last
                .is_none_or(|t| now.duration_since(t) >= PROGRESS_INTERVAL);
        if due {
            self.last = Some(now);
        }
        due
    }
}

fn net(e: reqwest::Error) -> UpdateError {
    UpdateError::Network(e.without_url().to_string())
}

fn loggable(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    format!("{host}/{path}")
}

async fn send(
    req: reqwest::RequestBuilder,
    wait: Duration,
) -> Result<reqwest::Response, UpdateError> {
    tokio::time::timeout(
        wait,
        req.header(reqwest::header::USER_AGENT, USER_AGENT).send(),
    )
    .await
    .map_err(|_| UpdateError::Network("timed out waiting for the server".into()))?
    .map_err(net)?
    .error_for_status()
    .map_err(net)
}

async fn fetch_small(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, UpdateError> {
    log::info!("[updater] fetching {}", loggable(url));
    let resp = send(
        client.get(url).timeout(SMALL_FILE_TIMEOUT),
        SMALL_FILE_TIMEOUT,
    )
    .await?;
    Ok(resp.bytes().await.map_err(net)?.to_vec())
}

#[tauri::command]
pub async fn install_appimage_update(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<String, SoneError> {
    install(&app, &state).await.inspect_err(|e| {
        log::warn!("[updater] install failed: {}", e.log_safe());
    })
}

#[tauri::command]
pub fn restart_after_update(app: AppHandle) {
    log::info!("[updater] restarting into the installed update");
    crate::render_mode::request_restart(&app);
}

/// `--self-update-now`, honored only in rehearsal builds: install, then wait for
/// a line on stdin (EOF counts) so the rehearsal can inspect the swap, then restart.
pub async fn self_update_now(app: AppHandle) {
    let state = app.state::<AppState>();
    match install(&app, &state).await {
        Ok(version) => {
            println!("self-update: installed {version}");
            let _ = tokio::task::spawn_blocking(|| std::io::stdin().read_line(&mut String::new()))
                .await;
            restart_after_update(app);
        }
        Err(e) => {
            println!("self-update: failed: {e}");
            app.exit(1);
        }
    }
}

async fn install(app: &AppHandle, state: &AppState) -> Result<String, SoneError> {
    let appimage = updater::active_appimage()
        .ok_or_else(|| SoneError::Update("SONE isn't running from an AppImage".into()))?;
    log::info!("[updater] install requested for {}", appimage.display());
    if !updater::release_key_configured() {
        return Err(SoneError::Update(
            "This build can't verify updates. Download the new version from the release page."
                .into(),
        ));
    }
    updater::ensure_writable(&appimage)?;
    let _lock = updater::InstallLock::acquire(&appimage)?;
    updater::remove_stale_staged(&appimage);

    let client = state
        .proxied_http
        .client()
        .map_err(|e| SoneError::ProxyBlocked { reason: e.cause })?;

    log::info!("[updater] fetching the latest release");
    let release: serde_json::Value = send(
        client
            .get(updater::latest_release_url())
            .header(reqwest::header::ACCEPT, "application/vnd.github+json")
            .timeout(SMALL_FILE_TIMEOUT),
        SMALL_FILE_TIMEOUT,
    )
    .await?
    .json()
    .await
    .map_err(net)?;
    let assets = updater::pick_assets(&release)
        .ok_or_else(|| SoneError::Update("The latest release has no AppImage update".into()))?;

    let sums = fetch_small(&client, &assets.sums_url).await?;
    let sig = fetch_small(&client, &assets.sig_url).await?;
    let current = semver::Version::parse(env!("CARGO_PKG_VERSION"))
        .map_err(|e| SoneError::Update(e.to_string()))?;
    let verified = updater::verify_sums(
        &sums,
        &String::from_utf8_lossy(&sig),
        updater::release_pubkey(),
        &current,
    )?;
    let expected = updater::expected_hash(&assets, &verified, &String::from_utf8_lossy(&sums))?;
    log::info!("[updater] SHA256SUMS signature verified for {verified}");

    let staged = updater::staged_path(&appimage);
    log::info!(
        "[updater] downloading {} ({} bytes)",
        loggable(&assets.appimage_url),
        assets.size
    );
    let resp = send(
        client.get(&assets.appimage_url).timeout(DOWNLOAD_BACKSTOP),
        FIRST_BYTE_TIMEOUT,
    )
    .await?;
    let chunks = futures_util::stream::unfold(Some(resp), |resp| async move {
        let mut resp = resp?;
        match tokio::time::timeout(STALL_TIMEOUT, resp.chunk()).await {
            Err(_) => Some((
                Err(UpdateError::Network("the download stalled".into())),
                None,
            )),
            Ok(Err(e)) => Some((Err(net(e)), None)),
            Ok(Ok(Some(bytes))) => Some((Ok(bytes), Some(resp))),
            Ok(Ok(None)) => None,
        }
    });
    let total = assets.size;
    let mut throttle = Throttle { last: None };
    updater::stage(&staged, chunks, &expected, total, |downloaded| {
        if throttle.ready(Instant::now(), downloaded, total) {
            let _ = app.emit(PROGRESS_EVENT, Progress { downloaded, total });
        }
    })
    .await?;
    log::info!("[updater] download verified, swapping in");

    let (target, from) = (appimage.clone(), staged.clone());
    tokio::task::spawn_blocking(move || updater::swap_in(&target, &from))
        .await
        .map_err(|e| {
            let _ = std::fs::remove_file(&staged);
            SoneError::Update(e.to_string())
        })??;
    log::info!("[updater] installed {verified}");
    Ok(verified.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_is_throttled_but_always_ends_on_the_total() {
        let t0 = Instant::now();
        let mut t = Throttle { last: None };
        assert!(t.ready(t0, 1, 100));
        assert!(!t.ready(t0 + Duration::from_millis(100), 2, 100));
        assert!(t.ready(t0 + Duration::from_millis(260), 3, 100));
        assert!(t.ready(t0 + Duration::from_millis(270), 100, 100));
    }

    #[test]
    fn logged_urls_drop_queries_and_credentials() {
        assert_eq!(
            loggable("https://user:pw@objects.example.com/a/SONE.AppImage?sig=abc&X-Amz=1#f"),
            "objects.example.com/a/SONE.AppImage"
        );
    }
}
