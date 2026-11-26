use crate::error::SoneError;
use crate::AppState;
use semver::Version;
use serde::Serialize;
use tauri::State;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub available: bool,
    pub current: String,
    pub latest: String,
    pub url: String,
    pub appimage_updatable: bool,
}

/// Parse a GitHub release tag (e.g. "v0.19.0" or "0.19.0") into a semver Version.
fn parse_release_tag(tag: &str) -> Option<Version> {
    Version::parse(tag.trim().trim_start_matches('v')).ok()
}

/// True only when both versions parse and `latest_tag` is strictly newer than `current`.
fn is_update_available(current: &str, latest_tag: &str) -> bool {
    match (Version::parse(current), parse_release_tag(latest_tag)) {
        (Ok(cur), Some(latest)) => latest > cur,
        _ => false,
    }
}

fn appimage_updatable(
    active: bool,
    available: bool,
    key_configured: bool,
    release: &serde_json::Value,
) -> bool {
    active && available && key_configured && crate::updater::pick_assets(release).is_some()
}

/// Check GitHub Releases for a newer version. Network/parse failures surface as
/// `SoneError`; the frontend treats any failure as "no update" (silent).
///
/// GitHub is egress like any other: this goes through the shared cell, so a
/// blocked proxy means no request rather than a direct one.
#[tauri::command]
pub async fn check_for_update(state: State<'_, AppState>) -> Result<UpdateInfo, SoneError> {
    let current = env!("CARGO_PKG_VERSION").to_string();

    let client = state
        .proxied_http
        .client()
        .map_err(|e| SoneError::ProxyBlocked { reason: e.cause })?;

    let body: serde_json::Value = client
        .get(crate::updater::latest_release_url())
        // GitHub rejects requests without a User-Agent.
        .header(reqwest::header::USER_AGENT, "SONE-update-checker")
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        // The cell's client carries a 30s timeout; the update check has always
        // given up after 10s and stays that way.
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let tag = body
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let url = body
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();

    let available = is_update_available(&current, tag);
    Ok(UpdateInfo {
        appimage_updatable: appimage_updatable(
            crate::updater::active_appimage().is_some(),
            available,
            crate::updater::release_key_configured(),
            &body,
        ),
        available,
        current,
        latest: tag.trim_start_matches('v').to_string(),
        url,
    })
}

// The setting is shared with native installs but only the AppImage shows it.
fn effective_check_on_launch(appimage_active: bool, stored: bool) -> bool {
    !appimage_active || stored
}

#[tauri::command]
pub fn get_update_check_on_launch(state: State<'_, AppState>) -> bool {
    let stored = state
        .load_settings()
        .map(|s| s.update_check_on_launch)
        .unwrap_or(true);
    effective_check_on_launch(crate::updater::active_appimage().is_some(), stored)
}

#[tauri::command]
pub fn set_update_check_on_launch(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), SoneError> {
    state.update_settings(|s| s.update_check_on_launch = enabled)
}

#[tauri::command]
pub fn get_appimage_updater_active() -> bool {
    crate::updater::active_appimage().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tag_with_v_prefix() {
        assert_eq!(parse_release_tag("v0.19.0"), Version::parse("0.19.0").ok());
    }

    #[test]
    fn parses_tag_without_prefix() {
        assert_eq!(parse_release_tag("0.19.0"), Version::parse("0.19.0").ok());
    }

    #[test]
    fn rejects_garbage_tag() {
        assert!(parse_release_tag("nightly").is_none());
    }

    #[test]
    fn newer_release_is_available() {
        assert!(is_update_available("0.18.1", "v0.19.0"));
    }

    #[test]
    fn same_version_is_not_available() {
        assert!(!is_update_available("0.18.1", "v0.18.1"));
    }

    #[test]
    fn older_release_is_not_available() {
        assert!(!is_update_available("0.19.0", "v0.18.1"));
    }

    #[test]
    fn patch_bump_is_available() {
        assert!(is_update_available("0.18.1", "0.18.2"));
    }

    #[test]
    fn appimage_updatable_needs_runner_update_key_and_assets() {
        let full = serde_json::json!({
            "tag_name": "v0.99.0",
            "assets": [
                { "name": "SONE_0.99.0_x86_64.AppImage", "state": "uploaded", "size": 1, "browser_download_url": "u" },
                { "name": "SHA256SUMS", "state": "uploaded", "size": 1, "browser_download_url": "u" },
                { "name": "SHA256SUMS.minisig", "state": "uploaded", "size": 1, "browser_download_url": "u" },
            ]
        });
        let partial = serde_json::json!({
            "tag_name": "v0.99.0",
            "assets": [{ "name": "SONE_0.99.0_x86_64.AppImage", "state": "uploaded", "size": 1, "browser_download_url": "u" }]
        });
        assert!(appimage_updatable(true, true, true, &full));
        assert!(!appimage_updatable(false, true, true, &full));
        assert!(!appimage_updatable(true, false, true, &full));
        assert!(!appimage_updatable(true, true, true, &partial));
        assert!(!appimage_updatable(true, true, false, &full));
    }

    #[test]
    fn unparseable_inputs_are_not_available() {
        assert!(!is_update_available("0.18.1", "nightly"));
        assert!(!is_update_available("not-semver", "0.19.0"));
    }

    #[test]
    fn launch_check_follows_the_setting_only_in_the_appimage() {
        assert!(!effective_check_on_launch(true, false));
        assert!(effective_check_on_launch(true, true));
        assert!(effective_check_on_launch(false, false));
        assert!(effective_check_on_launch(false, true));
    }
}
