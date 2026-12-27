use base64::Engine;
use futures_util::FutureExt;
use tauri::State;

use crate::tidal_api::{ExternalLink, Profile};
use crate::AppState;
use crate::SoneError;

#[tauri::command(rename_all = "camelCase")]
pub async fn get_profile(state: State<'_, AppState>, user_id: u64) -> Result<Profile, SoneError> {
    log::debug!("[get_profile]: user_id={}", user_id);
    state
        .browse
        .run_list(&state.tidal_client, move |c| c.get_profile(user_id).boxed())
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn update_profile_meta(
    state: State<'_, AppState>,
    artist_id: u64,
    name: Option<String>,
    handle: Option<String>,
    dry_run: bool,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!("[update_profile_meta]: artist_id={}, dry_run={}", artist_id, dry_run);
    let mut client = state.tidal_client.lock().await;
    client
        .update_artist_meta(artist_id, name.as_deref(), handle.as_deref(), dry_run)
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn update_profile_bio(
    state: State<'_, AppState>,
    bio_id: String,
    text: String,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!("[update_profile_bio]: bio_id={}", bio_id);
    let mut client = state.tidal_client.lock().await;
    client.update_bio(&bio_id, &text).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn update_profile_links(
    state: State<'_, AppState>,
    artist_id: u64,
    links: Vec<ExternalLink>,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!("[update_profile_links]: artist_id={}, n={}", artist_id, links.len());
    let mut client = state.tidal_client.lock().await;
    client.update_external_links(artist_id, links).await
}

pub(crate) fn decode_image(image_b64: &str) -> Result<Vec<u8>, SoneError> {
    base64::engine::general_purpose::STANDARD
        .decode(image_b64)
        .map_err(|e| SoneError::Parse(format!("decode image_b64: {}", e)))
}

#[tauri::command(rename_all = "camelCase")]
pub async fn upload_profile_picture(
    state: State<'_, AppState>,
    artist_id: u64,
    image_b64: String,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!("[upload_profile_picture]: artist_id={}", artist_id);
    let bytes = decode_image(&image_b64)?;
    let client = state.tidal_client.lock().await.detached();
    client.upload_profile_picture(artist_id, bytes).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn delete_profile_picture(
    state: State<'_, AppState>,
    artist_id: u64,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!("[delete_profile_picture]: artist_id={}", artist_id);
    let client = state.tidal_client.lock().await;
    client.delete_profile_picture(artist_id).await
}
