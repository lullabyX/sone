use futures_util::FutureExt;
use tauri::{Manager, State};

use crate::cache::{CacheResult, CacheTier, DiskCache};
use crate::commands::profile::decode_image;
use crate::save_for_later::{SaveForLaterPage, SaveForLaterRef};
use crate::tidal_api::{
    AllFavoriteIds, MoveOutcome, PaginatedTracks, PlaylistEntryRef, PlaylistMoveStep,
    RemoveOutcome, RemovedEntry, RestoreOutcome, TidalAlbumDetail, TidalArtistDetail,
    TidalPlaylist, TidalTrack, TidalVideo,
};
use crate::AppState;
use crate::SoneError;

#[tauri::command(rename_all = "camelCase")]
pub async fn get_user_playlists(
    state: State<'_, AppState>,
    app_handle: tauri::AppHandle,
    user_id: u64,
    offset: u32,
    limit: u32,
) -> Result<crate::tidal_api::PaginatedResponse<TidalPlaylist>, SoneError> {
    log::debug!(
        "[get_user_playlists]: user_id={}, offset={}, limit={}",
        user_id,
        offset,
        limit
    );

    let cache_key = format!("user-playlists:{}:{}:{}", user_id, offset, limit);
    match state
        .disk_cache
        .get(&cache_key, CacheTier::UserContent)
        .await
    {
        CacheResult::Fresh(bytes) => {
            if let Ok(data) = serde_json::from_slice(&bytes) {
                return Ok(data);
            }
        }
        CacheResult::Stale(bytes) => {
            if let Ok(data) =
                serde_json::from_slice::<crate::tidal_api::PaginatedResponse<TidalPlaylist>>(&bytes)
            {
                if state.disk_cache.mark_in_flight(&cache_key).await {
                    if state.disk_cache.should_retry_refresh(&cache_key, 300).await {
                        state.disk_cache.mark_refresh_attempt(&cache_key).await;
                        let handle = app_handle.clone();
                        let key = cache_key.clone();
                        tokio::spawn(async move {
                            let st = handle.state::<AppState>();
                            let result = {
                                let mut client = st.tidal_client.lock().await;
                                client.get_user_playlists(user_id, offset, limit).await
                            };
                            if let Ok(fresh) = result {
                                if let Ok(json) = serde_json::to_vec(&fresh) {
                                    st.disk_cache
                                        .put(
                                            &key,
                                            &json,
                                            CacheTier::UserContent,
                                            &["user-playlists", &format!("user:{}", user_id)],
                                        )
                                        .await
                                        .ok();
                                }
                            }
                            st.disk_cache.clear_in_flight(&key).await;
                        });
                    } else {
                        state.disk_cache.clear_in_flight(&cache_key).await;
                    }
                }
                return Ok(data);
            }
        }
        CacheResult::Miss => {}
    }

    let mut client = state.tidal_client.lock().await;
    let data = client.get_user_playlists(user_id, offset, limit).await?;
    drop(client);

    if let Ok(json) = serde_json::to_vec(&data) {
        state
            .disk_cache
            .put(
                &cache_key,
                &json,
                CacheTier::UserContent,
                &["user-playlists", &format!("user:{}", user_id)],
            )
            .await
            .ok();
    }
    Ok(data)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_all_playlists(
    state: State<'_, AppState>,
    app_handle: tauri::AppHandle,
    user_id: u64,
    offset: u32,
    limit: u32,
    order: String,
    order_direction: String,
) -> Result<crate::tidal_api::PaginatedResponse<TidalPlaylist>, SoneError> {
    log::debug!(
        "[get_all_playlists]: user_id={}, offset={}, limit={}",
        user_id, offset, limit
    );

    let cache_key = format!(
        "all-playlists:{}:{}:{}:{}:{}",
        user_id, offset, limit, order, order_direction
    );
    match state
        .disk_cache
        .get(&cache_key, CacheTier::UserContent)
        .await
    {
        CacheResult::Fresh(bytes) => {
            if let Ok(data) = serde_json::from_slice(&bytes) {
                return Ok(data);
            }
        }
        CacheResult::Stale(bytes) => {
            if let Ok(data) =
                serde_json::from_slice::<crate::tidal_api::PaginatedResponse<TidalPlaylist>>(
                    &bytes,
                )
            {
                if state.disk_cache.mark_in_flight(&cache_key).await {
                    if state
                        .disk_cache
                        .should_retry_refresh(&cache_key, 300)
                        .await
                    {
                        state.disk_cache.mark_refresh_attempt(&cache_key).await;
                        let handle = app_handle.clone();
                        let key = cache_key.clone();
                        let o = order.clone();
                        let od = order_direction.clone();
                        tokio::spawn(async move {
                            let st = handle.state::<AppState>();
                            let result = {
                                let mut client = st.tidal_client.lock().await;
                                client
                                    .get_all_playlists(user_id, offset, limit, &o, &od)
                                    .await
                            };
                            if let Ok(fresh) = result {
                                if let Ok(json) = serde_json::to_vec(&fresh) {
                                    st.disk_cache
                                        .put(
                                            &key,
                                            &json,
                                            CacheTier::UserContent,
                                            &[
                                                "all-playlists",
                                                &format!("user:{}", user_id),
                                            ],
                                        )
                                        .await
                                        .ok();
                                }
                            }
                            st.disk_cache.clear_in_flight(&key).await;
                        });
                    } else {
                        state.disk_cache.clear_in_flight(&cache_key).await;
                    }
                }
                return Ok(data);
            }
        }
        CacheResult::Miss => {}
    }

    let data = state
        .browse
        .run_list(&state.tidal_client, move |c| {
            let (order, dir) = (order.clone(), order_direction.clone());
            async move {
                c.get_all_playlists(user_id, offset, limit, &order, &dir)
                    .await
            }
            .boxed()
        })
        .await?;

    if let Ok(json) = serde_json::to_vec(&data) {
        state
            .disk_cache
            .put(
                &cache_key,
                &json,
                CacheTier::UserContent,
                &["all-playlists", &format!("user:{}", user_id)],
            )
            .await
            .ok();
    }
    Ok(data)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_playlist_tracks(
    state: State<'_, AppState>,
    app_handle: tauri::AppHandle,
    playlist_id: String,
) -> Result<Vec<TidalTrack>, SoneError> {
    log::debug!("[get_playlist_tracks]: playlist_id={}", playlist_id);

    let cache_key = format!("playlist:{}", playlist_id);
    match state
        .disk_cache
        .get(&cache_key, CacheTier::UserContent)
        .await
    {
        CacheResult::Fresh(bytes) => {
            if let Ok(tracks) = serde_json::from_slice(&bytes) {
                return Ok(tracks);
            }
        }
        CacheResult::Stale(bytes) => {
            if let Ok(tracks) = serde_json::from_slice::<Vec<TidalTrack>>(&bytes) {
                if state.disk_cache.mark_in_flight(&cache_key).await {
                    // Only retry if last attempt was >5min ago (300s)
                    if state.disk_cache.should_retry_refresh(&cache_key, 300).await {
                        state.disk_cache.mark_refresh_attempt(&cache_key).await;
                        let handle = app_handle.clone();
                        let key = cache_key.clone();
                        let pid = playlist_id.clone();
                        tokio::spawn(async move {
                            let st = handle.state::<AppState>();
                            let result = {
                                let mut client = st.tidal_client.lock().await;
                                client.get_playlist_tracks(&pid).await
                            };
                            if let Ok(fresh) = result {
                                if let Ok(json) = serde_json::to_vec(&fresh) {
                                    st.disk_cache
                                        .put(
                                            &key,
                                            &json,
                                            CacheTier::UserContent,
                                            &["playlist", &format!("playlist:{}", pid)],
                                        )
                                        .await
                                        .ok();
                                }
                            }
                            st.disk_cache.clear_in_flight(&key).await;
                        });
                    } else {
                        state.disk_cache.clear_in_flight(&cache_key).await;
                    }
                }
                return Ok(tracks);
            }
        }
        CacheResult::Miss => {}
    }

    let mut client = state.tidal_client.lock().await;
    let tracks = client.get_playlist_tracks(&playlist_id).await?;
    drop(client);

    if let Ok(json) = serde_json::to_vec(&tracks) {
        state
            .disk_cache
            .put(
                &cache_key,
                &json,
                CacheTier::UserContent,
                &["playlist", &format!("playlist:{}", playlist_id)],
            )
            .await
            .ok();
    }
    Ok(tracks)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_playlist_tracks_page(
    state: State<'_, AppState>,
    app_handle: tauri::AppHandle,
    playlist_id: String,
    offset: u32,
    limit: u32,
    order: Option<String>,
    order_direction: Option<String>,
) -> Result<PaginatedTracks, SoneError> {
    log::debug!(
        "[get_playlist_tracks_page]: playlist_id={}, offset={}, limit={}",
        playlist_id,
        offset,
        limit
    );

    let cache_key = if order.is_some() && order_direction.is_some() {
        format!(
            "playlist-page:{}:{}:{}:{}:{}",
            playlist_id,
            offset,
            limit,
            order.as_deref().unwrap_or(""),
            order_direction.as_deref().unwrap_or("")
        )
    } else {
        format!("playlist-page:{}:{}:{}", playlist_id, offset, limit)
    };
    match state
        .disk_cache
        .get(&cache_key, CacheTier::UserContent)
        .await
    {
        CacheResult::Fresh(bytes) => {
            if let Ok(tracks) = serde_json::from_slice(&bytes) {
                return Ok(tracks);
            }
        }
        CacheResult::Stale(bytes) => {
            if let Ok(tracks) = serde_json::from_slice::<PaginatedTracks>(&bytes) {
                if state.disk_cache.mark_in_flight(&cache_key).await {
                    // Only retry if last attempt was >5min ago (300s)
                    if state.disk_cache.should_retry_refresh(&cache_key, 300).await {
                        state.disk_cache.mark_refresh_attempt(&cache_key).await;
                        let handle = app_handle.clone();
                        let key = cache_key.clone();
                        let pid = playlist_id.clone();
                        let ord = order.clone();
                        let ord_dir = order_direction.clone();
                        tokio::spawn(async move {
                            let st = handle.state::<AppState>();
                            let result = {
                                let mut client = st.tidal_client.lock().await;
                                client
                                    .get_playlist_tracks_page(
                                        &pid,
                                        offset,
                                        limit,
                                        ord.as_deref(),
                                        ord_dir.as_deref(),
                                    )
                                    .await
                            };
                            if let Ok(fresh) = result {
                                if let Ok(json) = serde_json::to_vec(&fresh) {
                                    st.disk_cache
                                        .put(
                                            &key,
                                            &json,
                                            CacheTier::UserContent,
                                            &["playlist", &format!("playlist:{}", pid)],
                                        )
                                        .await
                                        .ok();
                                }
                            }
                            st.disk_cache.clear_in_flight(&key).await;
                        });
                    } else {
                        state.disk_cache.clear_in_flight(&cache_key).await;
                    }
                }
                return Ok(tracks);
            }
        }
        CacheResult::Miss => {}
    }

    let mut client = state.tidal_client.lock().await;
    let tracks = client
        .get_playlist_tracks_page(
            &playlist_id,
            offset,
            limit,
            order.as_deref(),
            order_direction.as_deref(),
        )
        .await?;
    drop(client);

    if let Ok(json) = serde_json::to_vec(&tracks) {
        state
            .disk_cache
            .put(
                &cache_key,
                &json,
                CacheTier::UserContent,
                &["playlist", &format!("playlist:{}", playlist_id)],
            )
            .await
            .ok();
    }
    Ok(tracks)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_favorite_playlists(
    state: State<'_, AppState>,
    app_handle: tauri::AppHandle,
    user_id: u64,
    offset: u32,
    limit: u32,
) -> Result<crate::tidal_api::PaginatedResponse<TidalPlaylist>, SoneError> {
    log::debug!(
        "[get_favorite_playlists]: user_id={}, offset={}, limit={}",
        user_id,
        offset,
        limit
    );

    let cache_key = format!("fav-playlists:{}:{}:{}", user_id, offset, limit);
    match state
        .disk_cache
        .get(&cache_key, CacheTier::UserContent)
        .await
    {
        CacheResult::Fresh(bytes) => {
            if let Ok(data) = serde_json::from_slice(&bytes) {
                return Ok(data);
            }
        }
        CacheResult::Stale(bytes) => {
            if let Ok(data) =
                serde_json::from_slice::<crate::tidal_api::PaginatedResponse<TidalPlaylist>>(&bytes)
            {
                if state.disk_cache.mark_in_flight(&cache_key).await {
                    if state.disk_cache.should_retry_refresh(&cache_key, 300).await {
                        state.disk_cache.mark_refresh_attempt(&cache_key).await;
                        let handle = app_handle.clone();
                        let key = cache_key.clone();
                        tokio::spawn(async move {
                            let st = handle.state::<AppState>();
                            let result = {
                                let mut client = st.tidal_client.lock().await;
                                client.get_favorite_playlists(user_id, offset, limit).await
                            };
                            if let Ok(fresh) = result {
                                if let Ok(json) = serde_json::to_vec(&fresh) {
                                    st.disk_cache
                                        .put(
                                            &key,
                                            &json,
                                            CacheTier::UserContent,
                                            &["fav-playlists", &format!("user:{}", user_id)],
                                        )
                                        .await
                                        .ok();
                                }
                            }
                            st.disk_cache.clear_in_flight(&key).await;
                        });
                    } else {
                        state.disk_cache.clear_in_flight(&cache_key).await;
                    }
                }
                return Ok(data);
            }
        }
        CacheResult::Miss => {}
    }

    let mut client = state.tidal_client.lock().await;
    let data = client
        .get_favorite_playlists(user_id, offset, limit)
        .await?;
    drop(client);

    if let Ok(json) = serde_json::to_vec(&data) {
        state
            .disk_cache
            .put(
                &cache_key,
                &json,
                CacheTier::UserContent,
                &["fav-playlists", &format!("user:{}", user_id)],
            )
            .await
            .ok();
    }
    Ok(data)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_favorite_albums(
    state: State<'_, AppState>,
    app_handle: tauri::AppHandle,
    user_id: u64,
    offset: u32,
    limit: u32,
    order: String,
    order_direction: String,
) -> Result<crate::tidal_api::PaginatedResponse<TidalAlbumDetail>, SoneError> {
    log::debug!(
        "[get_favorite_albums]: user_id={}, offset={}, limit={}, order={}, dir={}",
        user_id,
        offset,
        limit,
        order,
        order_direction
    );

    let cache_key = format!("fav-albums:{}:{}:{}:{}:{}", user_id, offset, limit, order, order_direction);
    match state
        .disk_cache
        .get(&cache_key, CacheTier::UserContent)
        .await
    {
        CacheResult::Fresh(bytes) => {
            if let Ok(data) = serde_json::from_slice(&bytes) {
                return Ok(data);
            }
        }
        CacheResult::Stale(bytes) => {
            if let Ok(data) = serde_json::from_slice::<
                crate::tidal_api::PaginatedResponse<TidalAlbumDetail>,
            >(&bytes)
            {
                if state.disk_cache.mark_in_flight(&cache_key).await {
                    if state.disk_cache.should_retry_refresh(&cache_key, 300).await {
                        state.disk_cache.mark_refresh_attempt(&cache_key).await;
                        let handle = app_handle.clone();
                        let key = cache_key.clone();
                        let order_bg = order.clone();
                        let dir_bg = order_direction.clone();
                        tokio::spawn(async move {
                            let st = handle.state::<AppState>();
                            let result = {
                                let mut client = st.tidal_client.lock().await;
                                client.get_favorite_albums(user_id, offset, limit, &order_bg, &dir_bg).await
                            };
                            if let Ok(fresh) = result {
                                if let Ok(json) = serde_json::to_vec(&fresh) {
                                    st.disk_cache
                                        .put(
                                            &key,
                                            &json,
                                            CacheTier::UserContent,
                                            &["fav-albums", &format!("user:{}", user_id)],
                                        )
                                        .await
                                        .ok();
                                }
                            }
                            st.disk_cache.clear_in_flight(&key).await;
                        });
                    } else {
                        state.disk_cache.clear_in_flight(&cache_key).await;
                    }
                }
                return Ok(data);
            }
        }
        CacheResult::Miss => {}
    }

    let data = state
        .browse
        .run_list(&state.tidal_client, move |c| {
            let (order, dir) = (order.clone(), order_direction.clone());
            async move {
                c.get_favorite_albums(user_id, offset, limit, &order, &dir)
                    .await
            }
            .boxed()
        })
        .await?;

    if let Ok(json) = serde_json::to_vec(&data) {
        state
            .disk_cache
            .put(
                &cache_key,
                &json,
                CacheTier::UserContent,
                &["fav-albums", &format!("user:{}", user_id)],
            )
            .await
            .ok();
    }
    Ok(data)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn create_playlist(
    state: State<'_, AppState>,
    title: String,
    description: String,
    access_type: String,
) -> Result<TidalPlaylist, SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!("[create_playlist]: title={}, access_type={}", title, access_type);
    let mut client = state.tidal_client.lock().await;
    let playlist = client
        .create_playlist(&title, &description, &access_type)
        .await?;
    // Get user_id for cache invalidation before dropping the lock
    let user_id = client.tokens.as_ref().and_then(|t| t.user_id);
    drop(client);
    if let Some(uid) = user_id {
        state.disk_cache.invalidate_tag(&format!("user:{}", uid)).await;
    }
    state.disk_cache.invalidate_tag("folders").await;
    Ok(playlist)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn update_playlist(
    state: State<'_, AppState>,
    playlist_id: String,
    title: Option<String>,
    description: Option<String>,
    access_type: Option<String>,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!("[update_playlist]: playlist_id={}, title={:?}", playlist_id, title);
    let mut client = state.tidal_client.lock().await;
    client
        .update_playlist(
            &playlist_id,
            title.as_deref(),
            description.as_deref(),
            access_type.as_deref(),
        )
        .await?;
    let user_id = client.tokens.as_ref().and_then(|t| t.user_id);
    drop(client);
    if let Some(uid) = user_id {
        state.disk_cache.invalidate_tag(&format!("user:{}", uid)).await;
    }
    state.disk_cache.invalidate_tag("folders").await;
    Ok(())
}

/// Whether the playlist's cover was uploaded rather than made from its tracks.
#[tauri::command(rename_all = "camelCase")]
pub async fn playlist_has_custom_cover(
    state: State<'_, AppState>,
    playlist_id: String,
) -> Result<bool, SoneError> {
    log::debug!("[playlist_has_custom_cover]: playlist_id={}", playlist_id);
    let mut client = state.tidal_client.lock().await;
    client.playlist_has_custom_cover(&playlist_id).await
}

/// Sets the playlist's cover, or clears it when `image_b64` is null. Returns
/// the new cover's image uuid, or null if it hasn't shown up yet.
#[tauri::command(rename_all = "camelCase")]
pub async fn set_playlist_cover(
    state: State<'_, AppState>,
    playlist_id: String,
    image_b64: Option<String>,
) -> Result<Option<String>, SoneError> {
    log::debug!(
        "[set_playlist_cover]: playlist_id={}, clear={}",
        playlist_id,
        image_b64.is_none()
    );
    let bytes = image_b64.as_deref().map(decode_image).transpose()?;
    let _edit = state.browse.begin_edit();
    // Also refreshes an expired token, which the detached client can't.
    let before = playlist_cover(&state, &playlist_id).await?;
    let client = state.tidal_client.lock().await.detached();
    let result = client
        .set_playlist_cover(&playlist_id, bytes.as_deref())
        .await;

    // A failed write may still have reached the server.
    if let Some(uid) = client.tokens.as_ref().and_then(|t| t.user_id) {
        state.disk_cache.invalidate_tag(&format!("user:{}", uid)).await;
    }
    state.disk_cache.invalidate_tag("folders").await;
    after_playlist_write(&state.disk_cache, &playlist_id, result).await?;

    let mut cover = None;
    for _ in 0..COVER_CHECKS {
        tokio::time::sleep(COVER_CHECK_DELAY).await;
        if cover.is_none() {
            match playlist_cover(&state, &playlist_id).await {
                Ok(now) if now != before => cover = now,
                Ok(_) => {}
                Err(e) => log::warn!("[set_playlist_cover]: cover check failed: {}", e),
            }
        }
        if let Some(uuid) = &cover {
            if cover_is_served(&state, uuid).await {
                break;
            }
        }
    }
    Ok(cover)
}

const COVER_CHECKS: u32 = 20;
const COVER_CHECK_DELAY: std::time::Duration = std::time::Duration::from_millis(700);
/// The sizes playlist covers are shown at.
const COVER_SIZES: [u32; 3] = [160, 320, 640];

/// A new cover's sizes appear one by one, up to seconds after its uuid does.
async fn cover_is_served(state: &AppState, uuid: &str) -> bool {
    let Ok(client) = state.proxied_http.client() else {
        return false;
    };
    let path = uuid.replace('-', "/");
    for size in COVER_SIZES {
        let url = format!("https://resources.tidal.com/images/{path}/{size}x{size}.jpg");
        let served = client
            .head(&url)
            .send()
            .await
            .is_ok_and(|r| r.status().is_success());
        if !served {
            log::debug!("[set_playlist_cover]: {}px not served yet", size);
            return false;
        }
    }
    true
}

async fn playlist_cover(state: &AppState, playlist_id: &str) -> Result<Option<String>, SoneError> {
    let mut client = state.tidal_client.lock().await;
    let details = client.get_playlist_details(playlist_id).await?;
    Ok(details
        .get("squareImage")
        .and_then(|i| i.as_str())
        .map(str::to_string))
}

/// Drops a playlist's cached pages after a write to it. A write that failed
/// may still have reached the server, so they go either way.
pub(crate) async fn after_playlist_write<T>(
    cache: &DiskCache,
    playlist_id: &str,
    result: Result<T, SoneError>,
) -> Result<T, SoneError> {
    cache
        .invalidate_tag(&format!("playlist:{}", playlist_id))
        .await;
    result
}

#[tauri::command(rename_all = "camelCase")]
pub async fn add_track_to_playlist(
    state: State<'_, AppState>,
    playlist_id: String,
    track_id: u64,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!(
        "[add_track_to_playlist]: playlist_id={}, track_id={}",
        playlist_id,
        track_id
    );
    let mut client = state.tidal_client.lock().await;
    let result = client.add_track_to_playlist(&playlist_id, track_id).await;
    drop(client);
    after_playlist_write(&state.disk_cache, &playlist_id, result).await?;
    state.disk_cache.invalidate_tag("folders").await;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn remove_track_from_playlist(
    state: State<'_, AppState>,
    playlist_id: String,
    entry: PlaylistEntryRef,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!(
        "[remove_track_from_playlist]: playlist_id={}, entry={:?}",
        playlist_id,
        entry
    );
    let mut client = state.tidal_client.lock().await;
    let result = client.remove_playlist_entry(&playlist_id, &entry).await;
    drop(client);
    after_playlist_write(&state.disk_cache, &playlist_id, result).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn remove_playlist_entries(
    state: State<'_, AppState>,
    playlist_id: String,
    entries: Vec<PlaylistEntryRef>,
) -> Result<RemoveOutcome, SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!(
        "[remove_playlist_entries]: playlist_id={}, entries={}",
        playlist_id,
        entries.len()
    );
    let outcome =
        crate::tidal_api::remove_playlist_entries(&state.tidal_client, &playlist_id, &entries)
            .await;
    after_playlist_write(&state.disk_cache, &playlist_id, Ok(outcome)).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn restore_playlist_entries(
    state: State<'_, AppState>,
    playlist_id: String,
    removed: Vec<RemovedEntry>,
) -> Result<RestoreOutcome, SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!(
        "[restore_playlist_entries]: playlist_id={}, entries={}",
        playlist_id,
        removed.len()
    );
    let outcome =
        crate::tidal_api::restore_playlist_entries(&state.tidal_client, &playlist_id, &removed)
            .await;
    after_playlist_write(&state.disk_cache, &playlist_id, Ok(outcome)).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn move_playlist_entries(
    state: State<'_, AppState>,
    playlist_id: String,
    steps: Vec<PlaylistMoveStep>,
) -> Result<MoveOutcome, SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!(
        "[move_playlist_entries]: playlist_id={}, entries={}",
        playlist_id,
        steps.iter().map(|s| s.entries.len()).sum::<usize>()
    );
    let outcome =
        crate::tidal_api::move_playlist_entries(&state.tidal_client, &playlist_id, &steps).await;
    after_playlist_write(&state.disk_cache, &playlist_id, Ok(outcome)).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn delete_playlist(
    state: State<'_, AppState>,
    user_id: u64,
    playlist_id: String,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!(
        "[delete_playlist]: user_id={}, playlist_id={}",
        user_id,
        playlist_id
    );
    let mut client = state.tidal_client.lock().await;
    client.delete_playlist(&playlist_id).await?;
    drop(client);
    state
        .disk_cache
        .invalidate_tag(&format!("user:{}", user_id))
        .await;
    state
        .disk_cache
        .invalidate_tag(&format!("playlist:{}", playlist_id))
        .await;
    state.disk_cache.invalidate_tag("folders").await;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_favorite_tracks(
    state: State<'_, AppState>,
    app_handle: tauri::AppHandle,
    user_id: u64,
    offset: u32,
    limit: u32,
    order: String,
    order_direction: String,
) -> Result<PaginatedTracks, SoneError> {
    log::debug!(
        "[get_favorite_tracks]: user_id={}, offset={}, limit={}",
        user_id,
        offset,
        limit
    );

    let cache_key = format!(
        "fav-tracks:{}:{}:{}:{}:{}",
        user_id, offset, limit, order, order_direction
    );
    match state
        .disk_cache
        .get(&cache_key, CacheTier::UserContent)
        .await
    {
        CacheResult::Fresh(bytes) => {
            if let Ok(tracks) = serde_json::from_slice(&bytes) {
                return Ok(tracks);
            }
        }
        CacheResult::Stale(bytes) => {
            if let Ok(tracks) = serde_json::from_slice::<PaginatedTracks>(&bytes) {
                if state.disk_cache.mark_in_flight(&cache_key).await {
                    // Only retry if last attempt was >5min ago (300s)
                    if state.disk_cache.should_retry_refresh(&cache_key, 300).await {
                        state.disk_cache.mark_refresh_attempt(&cache_key).await;
                        let handle = app_handle.clone();
                        let key = cache_key.clone();
                        let ord = order.clone();
                        let ord_dir = order_direction.clone();
                        tokio::spawn(async move {
                            let st = handle.state::<AppState>();
                            let result = {
                                let mut client = st.tidal_client.lock().await;
                                client
                                    .get_favorite_tracks(user_id, offset, limit, &ord, &ord_dir)
                                    .await
                            };
                            if let Ok(fresh) = result {
                                if let Ok(json) = serde_json::to_vec(&fresh) {
                                    st.disk_cache
                                        .put(
                                            &key,
                                            &json,
                                            CacheTier::UserContent,
                                            &["fav-tracks", &format!("user:{}", user_id)],
                                        )
                                        .await
                                        .ok();
                                }
                            }
                            st.disk_cache.clear_in_flight(&key).await;
                        });
                    } else {
                        state.disk_cache.clear_in_flight(&cache_key).await;
                    }
                }
                return Ok(tracks);
            }
        }
        CacheResult::Miss => {}
    }

    let mut client = state.tidal_client.lock().await;
    let tracks = client
        .get_favorite_tracks(user_id, offset, limit, &order, &order_direction)
        .await?;
    drop(client);

    if let Ok(json) = serde_json::to_vec(&tracks) {
        state
            .disk_cache
            .put(
                &cache_key,
                &json,
                CacheTier::UserContent,
                &["fav-tracks", &format!("user:{}", user_id)],
            )
            .await
            .ok();
    }
    Ok(tracks)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_favorite_track_ids(
    state: State<'_, AppState>,
    user_id: u64,
) -> Result<Vec<u64>, SoneError> {
    log::debug!("[get_favorite_track_ids]");
    let client = state.tidal_client.lock().await;
    client.get_favorite_track_ids(user_id).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn is_track_favorited(
    state: State<'_, AppState>,
    user_id: u64,
    track_id: u64,
) -> Result<bool, SoneError> {
    log::debug!(
        "[is_track_favorited]: user_id={}, track_id={}",
        user_id,
        track_id
    );
    let client = state.tidal_client.lock().await;
    client.is_track_favorited(user_id, track_id).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn add_favorite_track(
    state: State<'_, AppState>,
    user_id: u64,
    track_id: u64,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!(
        "[add_favorite_track]: user_id={}, track_id={}",
        user_id,
        track_id
    );
    let mut client = state.tidal_client.lock().await;
    client.add_favorite_track(user_id, track_id).await?;
    drop(client);
    state.disk_cache.invalidate_tag("fav-tracks").await;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn remove_favorite_track(
    state: State<'_, AppState>,
    user_id: u64,
    track_id: u64,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!(
        "[remove_favorite_track]: user_id={}, track_id={}",
        user_id,
        track_id
    );
    let mut client = state.tidal_client.lock().await;
    client.remove_favorite_track(user_id, track_id).await?;
    drop(client);
    state.disk_cache.invalidate_tag("fav-tracks").await;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_favorite_video_ids(
    state: State<'_, AppState>,
    user_id: u64,
) -> Result<Vec<u64>, SoneError> {
    log::debug!("[get_favorite_video_ids]");
    state
        .browse
        .run_lookup(&state.tidal_client, move |c| c.get_favorite_video_ids(user_id).boxed())
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_favorite_videos(
    state: State<'_, AppState>,
    user_id: u64,
    offset: u32,
    limit: u32,
) -> Result<Vec<TidalVideo>, SoneError> {
    log::debug!(
        "[get_favorite_videos]: user_id={}, offset={}, limit={}",
        user_id,
        offset,
        limit
    );
    let client = state.tidal_client.lock().await;
    client.get_favorite_videos(user_id, offset, limit).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn add_favorite_video(
    state: State<'_, AppState>,
    user_id: u64,
    video_id: u64,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!(
        "[add_favorite_video]: user_id={}, video_id={}",
        user_id,
        video_id
    );
    let mut client = state.tidal_client.lock().await;
    client.add_favorite_video(user_id, video_id).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn remove_favorite_video(
    state: State<'_, AppState>,
    user_id: u64,
    video_id: u64,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!(
        "[remove_favorite_video]: user_id={}, video_id={}",
        user_id,
        video_id
    );
    let mut client = state.tidal_client.lock().await;
    client.remove_favorite_video(user_id, video_id).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_favorite_album_ids(
    state: State<'_, AppState>,
    user_id: u64,
) -> Result<Vec<u64>, SoneError> {
    log::debug!("[get_favorite_album_ids]");
    let client = state.tidal_client.lock().await;
    client.get_favorite_album_ids(user_id).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn is_album_favorited(
    state: State<'_, AppState>,
    user_id: u64,
    album_id: u64,
) -> Result<bool, SoneError> {
    log::debug!(
        "[is_album_favorited]: user_id={}, album_id={}",
        user_id,
        album_id
    );
    let client = state.tidal_client.lock().await;
    client.is_album_favorited(user_id, album_id).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn add_favorite_album(
    state: State<'_, AppState>,
    user_id: u64,
    album_id: u64,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!(
        "[add_favorite_album]: user_id={}, album_id={}",
        user_id,
        album_id
    );
    let mut client = state.tidal_client.lock().await;
    client.add_favorite_album(user_id, album_id).await?;
    drop(client);
    state.disk_cache.invalidate_tag("fav-albums").await;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn remove_favorite_album(
    state: State<'_, AppState>,
    user_id: u64,
    album_id: u64,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!(
        "[remove_favorite_album]: user_id={}, album_id={}",
        user_id,
        album_id
    );
    let mut client = state.tidal_client.lock().await;
    client.remove_favorite_album(user_id, album_id).await?;
    drop(client);
    state.disk_cache.invalidate_tag("fav-albums").await;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_favorite_playlist_uuids(
    state: State<'_, AppState>,
    user_id: u64,
) -> Result<Vec<String>, SoneError> {
    log::debug!("[get_favorite_playlist_uuids]");
    let client = state.tidal_client.lock().await;
    client.get_favorite_playlist_uuids(user_id).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn add_favorite_playlist(
    state: State<'_, AppState>,
    user_id: u64,
    playlist_uuid: String,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!(
        "[add_favorite_playlist]: user_id={}, playlist_uuid={}",
        user_id,
        playlist_uuid
    );
    let mut client = state.tidal_client.lock().await;
    client
        .add_favorite_playlist(user_id, &playlist_uuid)
        .await?;
    drop(client);
    state.disk_cache.invalidate_tag("fav-playlists").await;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn remove_favorite_playlist(
    state: State<'_, AppState>,
    user_id: u64,
    playlist_uuid: String,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!(
        "[remove_favorite_playlist]: user_id={}, playlist_uuid={}",
        user_id,
        playlist_uuid
    );
    let mut client = state.tidal_client.lock().await;
    client
        .remove_favorite_playlist(user_id, &playlist_uuid)
        .await?;
    drop(client);
    state.disk_cache.invalidate_tag("fav-playlists").await;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_favorite_artist_ids(
    state: State<'_, AppState>,
    user_id: u64,
) -> Result<Vec<u64>, SoneError> {
    log::debug!("[get_favorite_artist_ids]");
    let client = state.tidal_client.lock().await;
    client.get_favorite_artist_ids(user_id).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn add_favorite_artist(
    state: State<'_, AppState>,
    user_id: u64,
    artist_id: u64,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!(
        "[add_favorite_artist]: user_id={}, artist_id={}",
        user_id,
        artist_id
    );
    let mut client = state.tidal_client.lock().await;
    client.add_favorite_artist(user_id, artist_id).await?;
    drop(client);
    state.disk_cache.invalidate_tag("fav-artists").await;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn remove_favorite_artist(
    state: State<'_, AppState>,
    user_id: u64,
    artist_id: u64,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!(
        "[remove_favorite_artist]: user_id={}, artist_id={}",
        user_id,
        artist_id
    );
    let mut client = state.tidal_client.lock().await;
    client.remove_favorite_artist(user_id, artist_id).await?;
    drop(client);
    state.disk_cache.invalidate_tag("fav-artists").await;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_all_favorite_ids(
    state: State<'_, AppState>,
    user_id: u64,
) -> Result<AllFavoriteIds, SoneError> {
    log::debug!("[get_all_favorite_ids]");
    state
        .browse
        .run_lookup(&state.tidal_client, move |c| c.get_all_favorite_ids(user_id).boxed())
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn add_favorite_mix(state: State<'_, AppState>, mix_id: String) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!("[add_favorite_mix]: mix_id={}", mix_id);
    let mut client = state.tidal_client.lock().await;
    client.add_favorite_mix(&mix_id).await?;
    drop(client);
    state.disk_cache.invalidate_tag("fav-mixes").await;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn remove_favorite_mix(
    state: State<'_, AppState>,
    mix_id: String,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!("[remove_favorite_mix]: mix_id={}", mix_id);
    let mut client = state.tidal_client.lock().await;
    client.remove_favorite_mix(&mix_id).await?;
    drop(client);
    state.disk_cache.invalidate_tag("fav-mixes").await;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_favorite_mix_ids(state: State<'_, AppState>) -> Result<Vec<String>, SoneError> {
    log::debug!("[get_favorite_mix_ids]");
    state
        .browse
        .run_lookup(&state.tidal_client, |c| c.get_favorite_mix_ids().boxed())
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_save_for_later_ids(
    state: State<'_, AppState>,
) -> Result<Vec<SaveForLaterRef>, SoneError> {
    log::debug!("[get_save_for_later_ids]");
    state
        .browse
        .run_lookup(&state.tidal_client, |c| c.get_save_for_later_ids().boxed())
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_save_for_later_page(
    state: State<'_, AppState>,
    cursor: Option<String>,
) -> Result<SaveForLaterPage, SoneError> {
    log::debug!("[get_save_for_later_page]: has_cursor={}", cursor.is_some());
    state
        .browse
        .run_list(&state.tidal_client, move |c| {
            let cursor = cursor.clone();
            async move { c.get_save_for_later_page(cursor.as_deref()).await }.boxed()
        })
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn add_to_save_for_later(
    state: State<'_, AppState>,
    items: Vec<SaveForLaterRef>,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!("[add_to_save_for_later]: {} items", items.len());
    let mut client = state.tidal_client.lock().await;
    client.add_to_save_for_later(&items).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn remove_from_save_for_later(
    state: State<'_, AppState>,
    items: Vec<SaveForLaterRef>,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!("[remove_from_save_for_later]: {} items", items.len());
    let mut client = state.tidal_client.lock().await;
    client.remove_from_save_for_later(&items).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_favorite_mixes(
    state: State<'_, AppState>,
    app_handle: tauri::AppHandle,
    offset: u32,
    limit: u32,
    order: String,
    order_direction: String,
) -> Result<crate::tidal_api::PaginatedResponse<crate::tidal_api::TidalFavoriteMix>, SoneError> {
    log::debug!(
        "[get_favorite_mixes]: offset={}, limit={}, order={}, dir={}",
        offset,
        limit,
        order,
        order_direction
    );

    let cache_key = format!("fav-mixes:{}:{}:{}:{}", offset, limit, order, order_direction);
    match state
        .disk_cache
        .get(&cache_key, CacheTier::UserContent)
        .await
    {
        CacheResult::Fresh(bytes) => {
            if let Ok(data) = serde_json::from_slice(&bytes) {
                return Ok(data);
            }
        }
        CacheResult::Stale(bytes) => {
            if let Ok(data) = serde_json::from_slice::<
                crate::tidal_api::PaginatedResponse<crate::tidal_api::TidalFavoriteMix>,
            >(&bytes)
            {
                if state.disk_cache.mark_in_flight(&cache_key).await {
                    if state.disk_cache.should_retry_refresh(&cache_key, 300).await {
                        state.disk_cache.mark_refresh_attempt(&cache_key).await;
                        let handle = app_handle.clone();
                        let key = cache_key.clone();
                        let order_bg = order.clone();
                        let dir_bg = order_direction.clone();
                        tokio::spawn(async move {
                            let st = handle.state::<AppState>();
                            let result = {
                                let mut client = st.tidal_client.lock().await;
                                client.get_favorite_mixes(offset, limit, &order_bg, &dir_bg).await
                            };
                            if let Ok(fresh) = result {
                                if let Ok(json) = serde_json::to_vec(&fresh) {
                                    st.disk_cache
                                        .put(&key, &json, CacheTier::UserContent, &["fav-mixes"])
                                        .await
                                        .ok();
                                }
                            }
                            st.disk_cache.clear_in_flight(&key).await;
                        });
                    } else {
                        state.disk_cache.clear_in_flight(&cache_key).await;
                    }
                }
                return Ok(data);
            }
        }
        CacheResult::Miss => {}
    }

    let data = state
        .browse
        .run_list(&state.tidal_client, move |c| {
            let (order, dir) = (order.clone(), order_direction.clone());
            async move { c.get_favorite_mixes(offset, limit, &order, &dir).await }.boxed()
        })
        .await?;

    if let Ok(json) = serde_json::to_vec(&data) {
        state
            .disk_cache
            .put(&cache_key, &json, CacheTier::UserContent, &["fav-mixes"])
            .await
            .ok();
    }
    Ok(data)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn add_tracks_to_playlist(
    state: State<'_, AppState>,
    playlist_id: String,
    track_ids: Vec<u64>,
    on_dupes: crate::tidal_api::OnDupes,
) -> Result<Vec<u64>, SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!(
        "[add_tracks_to_playlist]: playlist_id={}, count={}, on_dupes={:?}",
        playlist_id,
        track_ids.len(),
        on_dupes
    );
    let mut client = state.tidal_client.lock().await;
    let result = client
        .add_tracks_to_playlist(&playlist_id, &track_ids, on_dupes)
        .await;
    drop(client);
    let added = after_playlist_write(&state.disk_cache, &playlist_id, result).await?;
    state.disk_cache.invalidate_tag("folders").await;
    Ok(added)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_favorite_artists(
    state: State<'_, AppState>,
    app_handle: tauri::AppHandle,
    user_id: u64,
    offset: u32,
    limit: u32,
    order: String,
    order_direction: String,
) -> Result<crate::tidal_api::PaginatedResponse<TidalArtistDetail>, SoneError> {
    log::debug!(
        "[get_favorite_artists]: user_id={}, offset={}, limit={}, order={}, dir={}",
        user_id,
        offset,
        limit,
        order,
        order_direction
    );

    let cache_key = format!("fav-artists:{}:{}:{}:{}:{}", user_id, offset, limit, order, order_direction);
    match state
        .disk_cache
        .get(&cache_key, CacheTier::UserContent)
        .await
    {
        CacheResult::Fresh(bytes) => {
            if let Ok(data) = serde_json::from_slice(&bytes) {
                return Ok(data);
            }
        }
        CacheResult::Stale(bytes) => {
            if let Ok(data) = serde_json::from_slice::<
                crate::tidal_api::PaginatedResponse<TidalArtistDetail>,
            >(&bytes)
            {
                if state.disk_cache.mark_in_flight(&cache_key).await {
                    if state.disk_cache.should_retry_refresh(&cache_key, 300).await {
                        state.disk_cache.mark_refresh_attempt(&cache_key).await;
                        let handle = app_handle.clone();
                        let key = cache_key.clone();
                        let order_bg = order.clone();
                        let dir_bg = order_direction.clone();
                        tokio::spawn(async move {
                            let st = handle.state::<AppState>();
                            let result = {
                                let mut client = st.tidal_client.lock().await;
                                client.get_favorite_artists(user_id, offset, limit, &order_bg, &dir_bg).await
                            };
                            if let Ok(fresh) = result {
                                if let Ok(json) = serde_json::to_vec(&fresh) {
                                    st.disk_cache
                                        .put(
                                            &key,
                                            &json,
                                            CacheTier::UserContent,
                                            &["fav-artists", &format!("user:{}", user_id)],
                                        )
                                        .await
                                        .ok();
                                }
                            }
                            st.disk_cache.clear_in_flight(&key).await;
                        });
                    } else {
                        state.disk_cache.clear_in_flight(&cache_key).await;
                    }
                }
                return Ok(data);
            }
        }
        CacheResult::Miss => {}
    }

    let data = state
        .browse
        .run_list(&state.tidal_client, move |c| {
            let (order, dir) = (order.clone(), order_direction.clone());
            async move {
                c.get_favorite_artists(user_id, offset, limit, &order, &dir)
                    .await
            }
            .boxed()
        })
        .await?;

    if let Ok(json) = serde_json::to_vec(&data) {
        state
            .disk_cache
            .put(
                &cache_key,
                &json,
                CacheTier::UserContent,
                &["fav-artists", &format!("user:{}", user_id)],
            )
            .await
            .ok();
    }
    Ok(data)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_playlist_folders(
    state: State<'_, AppState>,
    app_handle: tauri::AppHandle,
    folder_id: String,
    include_only: Option<String>,
    offset: u32,
    limit: u32,
    order: String,
    order_direction: String,
    cursor: Option<String>,
) -> Result<serde_json::Value, SoneError> {
    log::debug!(
        "[get_playlist_folders]: folder_id={}, offset={}, limit={}, cursor={:?}",
        folder_id,
        offset,
        limit,
        cursor
    );

    let cache_key = format!(
        "playlist-folders:{}:{}:{}:{}:{}:{:?}",
        folder_id, offset, limit, order, order_direction, cursor
    );

    match state
        .disk_cache
        .get(&cache_key, CacheTier::UserContent)
        .await
    {
        CacheResult::Fresh(bytes) => {
            if let Ok(val) = serde_json::from_slice(&bytes) {
                return Ok(val);
            }
        }
        CacheResult::Stale(bytes) => {
            if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                if state.disk_cache.mark_in_flight(&cache_key).await {
                    if state
                        .disk_cache
                        .should_retry_refresh(&cache_key, 300)
                        .await
                    {
                        state.disk_cache.mark_refresh_attempt(&cache_key).await;
                        let handle = app_handle.clone();
                        let key = cache_key.clone();
                        let fi = folder_id.clone();
                        let io = include_only.clone();
                        let o = order.clone();
                        let od = order_direction.clone();
                        let c = cursor.clone();
                        tokio::spawn(async move {
                            let st = handle.state::<AppState>();
                            let result = {
                                let mut client = st.tidal_client.lock().await;
                                client
                                    .get_playlist_folders(
                                        &fi,
                                        io.as_deref().unwrap_or(""),
                                        offset,
                                        limit,
                                        &o,
                                        &od,
                                        c.as_deref().unwrap_or(""),
                                    )
                                    .await
                            };
                            match result {
                                Ok(fresh) => {
                                    if let Ok(bytes) = serde_json::to_vec(&fresh) {
                                        st.disk_cache
                                            .put(
                                                &key,
                                                &bytes,
                                                CacheTier::UserContent,
                                                &["folders", &format!("folder:{}", fi)],
                                            )
                                            .await
                                            .ok();
                                    }
                                }
                                Err(e) => {
                                    log::warn!(
                                        "[get_playlist_folders] bg refresh failed: {}",
                                        e
                                    );
                                }
                            }
                            st.disk_cache.clear_in_flight(&key).await;
                        });
                    } else {
                        state.disk_cache.clear_in_flight(&cache_key).await;
                    }
                }
                return Ok(val);
            }
        }
        CacheResult::Miss => {}
    }

    let folder = folder_id.clone();
    let data = state
        .browse
        .run_list(&state.tidal_client, move |c| {
            let (folder, include_only) = (folder.clone(), include_only.clone());
            let (order, dir, cursor) = (order.clone(), order_direction.clone(), cursor.clone());
            async move {
                c.get_playlist_folders(
                    &folder,
                    include_only.as_deref().unwrap_or(""),
                    offset,
                    limit,
                    &order,
                    &dir,
                    cursor.as_deref().unwrap_or(""),
                )
                .await
            }
            .boxed()
        })
        .await?;

    if let Ok(bytes) = serde_json::to_vec(&data) {
        state
            .disk_cache
            .put(
                &cache_key,
                &bytes,
                CacheTier::UserContent,
                &["folders", &format!("folder:{}", folder_id)],
            )
            .await
            .ok();
    }

    Ok(data)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_all_flattened_playlists(
    state: State<'_, AppState>,
) -> Result<Vec<serde_json::Value>, SoneError> {
    state
        .browse
        .run_list(&state.tidal_client, |c| c.get_all_flattened_playlists().boxed())
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn create_playlist_folder(
    state: State<'_, AppState>,
    folder_id: String,
    name: String,
    trns: String,
) -> Result<serde_json::Value, SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!(
        "[create_playlist_folder]: folder_id={}, name={}, trns={}",
        folder_id,
        name,
        trns
    );
    let result = {
        let mut client = state.tidal_client.lock().await;
        client
            .create_playlist_folder(&folder_id, &name, &trns)
            .await
    };
    state.disk_cache.invalidate_tag("folders").await;
    result
}

#[tauri::command(rename_all = "camelCase")]
pub async fn rename_playlist_folder(
    state: State<'_, AppState>,
    folder_trn: String,
    name: String,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!(
        "[rename_playlist_folder]: folder_trn={}, name={}",
        folder_trn,
        name
    );
    let result = {
        let mut client = state.tidal_client.lock().await;
        client.rename_playlist_folder(&folder_trn, &name).await
    };
    state.disk_cache.invalidate_tag("folders").await;
    result
}

#[tauri::command(rename_all = "camelCase")]
pub async fn delete_playlist_folder(
    state: State<'_, AppState>,
    folder_trn: String,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!("[delete_playlist_folder]: folder_trn={}", folder_trn);
    let result = {
        let mut client = state.tidal_client.lock().await;
        client.delete_playlist_folder(&folder_trn).await
    };
    state.disk_cache.invalidate_tag("folders").await;
    result
}

#[tauri::command(rename_all = "camelCase")]
pub async fn move_playlist_to_folder(
    state: State<'_, AppState>,
    folder_id: String,
    playlist_trn: String,
) -> Result<(), SoneError> {
    let _edit = state.browse.begin_edit();
    log::debug!(
        "[move_playlist_to_folder]: folder_id={}, playlist_trn={}",
        folder_id,
        playlist_trn
    );
    let result = {
        let mut client = state.tidal_client.lock().await;
        client
            .move_playlist_to_folder(&folder_id, &playlist_trn)
            .await
    };
    state.disk_cache.invalidate_tag("folders").await;
    result
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_playlist_recommendations(
    state: State<'_, AppState>,
    playlist_id: String,
    offset: u32,
    limit: u32,
) -> Result<PaginatedTracks, SoneError> {
    state
        .browse
        .run_list(&state.tidal_client, move |c| {
            let id = playlist_id.clone();
            async move { c.get_playlist_recommendations(&id, offset, limit).await }.boxed()
        })
        .await
}

#[cfg(test)]
mod playlist_write_tests {
    use super::*;
    use crate::crypto::Crypto;
    use std::sync::Arc;

    async fn cached(cache: &DiskCache, key: &str) -> bool {
        !matches!(
            cache.get(key, CacheTier::UserContent).await,
            CacheResult::Miss
        )
    }

    #[tokio::test]
    async fn a_failed_playlist_write_still_drops_that_playlists_cached_pages() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::new(dir.path(), Arc::new(Crypto::for_tests()));
        for (key, tag) in [("page:p", "playlist:p"), ("page:q", "playlist:q")] {
            cache
                .put(key, b"[]", CacheTier::UserContent, &[tag])
                .await
                .unwrap();
        }
        let failed: Result<(), SoneError> = Err(SoneError::Network("timeout".into()));
        assert!(after_playlist_write(&cache, "p", failed).await.is_err());
        assert!(!cached(&cache, "page:p").await);
        assert!(cached(&cache, "page:q").await);

        assert!(after_playlist_write(&cache, "q", Ok(())).await.is_ok());
        assert!(!cached(&cache, "page:q").await);
    }
}
