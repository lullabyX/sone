use futures_util::FutureExt;
use serde::Serialize;
use serde_json::Value;
use tauri::{Emitter, Manager, State};
use tokio::sync::{Mutex, MutexGuard};

use crate::cache::{CacheResult, CacheTier};
use crate::language::{read_locale, DEFAULT_LOCALE};
use crate::tidal_api::{
    AlbumPageResponse, HomePageResponse, MixPageResult, PaginatedTracks, TidalAlbumDetail,
    TidalArtistDetail, TidalClient, TidalTrack,
};
use crate::AppState;
use crate::SoneError;

/// English keeps the plain key, so pages saved by earlier versions stay valid.
fn localized_key(base: String, locale: &str) -> String {
    if locale == DEFAULT_LOCALE {
        base
    } else {
        format!("{base}:{locale}")
    }
}

/// The client, with the key to save a page it fetches under. The language can
/// change between the cache lookup and the fetch, so the lookup key won't do.
async fn lock_localized(
    client: &Mutex<TidalClient>,
    base_key: String,
) -> (MutexGuard<'_, TidalClient>, String) {
    let client = client.lock().await;
    let save_key = localized_key(base_key, client.locale);
    (client, save_key)
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct HomePageCached {
    home: HomePageResponse,
    is_stale: bool,
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_album_detail(
    state: State<'_, AppState>,
    album_id: u64,
) -> Result<TidalAlbumDetail, SoneError> {
    log::debug!("[get_album_detail]: album_id={}", album_id);

    let cache_key = format!("album:{}", album_id);
    match state
        .disk_cache
        .get(&cache_key, CacheTier::StaticMeta)
        .await
    {
        CacheResult::Fresh(bytes) => {
            if let Ok(detail) = serde_json::from_slice(&bytes) {
                return Ok(detail);
            }
        }
        CacheResult::Stale(bytes) => {
            if let Ok(detail) = serde_json::from_slice::<TidalAlbumDetail>(&bytes) {
                // Static metadata — no SWR refresh needed (7-day TTL is generous).
                return Ok(detail);
            }
        }
        CacheResult::Miss => {}
    }

    let mut client = state.tidal_client.lock().await;
    let detail = client.get_album_detail(album_id).await?;
    drop(client);

    if let Ok(json) = serde_json::to_vec(&detail) {
        state
            .disk_cache
            .put(
                &cache_key,
                &json,
                CacheTier::StaticMeta,
                &["album", &format!("album:{}", album_id)],
            )
            .await
            .ok();
    }
    Ok(detail)
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AlbumPageCached {
    page: AlbumPageResponse,
    is_stale: bool,
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_album_page(
    state: State<'_, AppState>,
    app_handle: tauri::AppHandle,
    album_id: u64,
    parallel: Option<bool>,
) -> Result<AlbumPageCached, SoneError> {
    log::debug!("[get_album_page]: album_id={}", album_id);

    let base_key = format!("album-page:{}", album_id);
    let cache_key = localized_key(base_key.clone(), read_locale(&state.locale));
    match state.disk_cache.get(&cache_key, CacheTier::Dynamic).await {
        CacheResult::Fresh(bytes) => {
            if let Ok(page) = serde_json::from_slice(&bytes) {
                return Ok(AlbumPageCached {
                    page,
                    is_stale: false,
                });
            }
        }
        CacheResult::Stale(bytes) => {
            if let Ok(page) = serde_json::from_slice::<AlbumPageResponse>(&bytes) {
                if state.disk_cache.mark_in_flight(&cache_key).await {
                    if state.disk_cache.should_retry_refresh(&cache_key, 300).await {
                        state.disk_cache.mark_refresh_attempt(&cache_key).await;
                        let handle = app_handle.clone();
                        let base_key = base_key.clone();
                        let key = cache_key.clone();
                        tokio::spawn(async move {
                            let st = handle.state::<AppState>();
                            let (result, save_key) = {
                                let (mut client, save_key) =
                                    lock_localized(&st.tidal_client, base_key).await;
                                (client.get_album_page(album_id).await, save_key)
                            };
                            if let Ok(fresh) = result {
                                if let Ok(json) = serde_json::to_vec(&fresh) {
                                    st.disk_cache
                                        .put(
                                            &save_key,
                                            &json,
                                            CacheTier::Dynamic,
                                            &["album", &format!("album:{}", album_id)],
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
                return Ok(AlbumPageCached {
                    page,
                    is_stale: true,
                });
            }
        }
        CacheResult::Miss => {}
    }

    let (page, save_key) = if parallel == Some(true) {
        state
            .browse
            .run_localized(&state.tidal_client, move |c| {
                c.get_album_page(album_id).boxed()
            })
            .await
            .map(|(value, locale)| (value, localized_key(base_key, locale)))?
    } else {
        let (mut client, save_key) = lock_localized(&state.tidal_client, base_key).await;
        (client.get_album_page(album_id).await?, save_key)
    };

    if let Ok(json) = serde_json::to_vec(&page) {
        state
            .disk_cache
            .put(
                &save_key,
                &json,
                CacheTier::Dynamic,
                &["album", &format!("album:{}", album_id)],
            )
            .await
            .ok();
    }
    Ok(AlbumPageCached {
        page,
        is_stale: false,
    })
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_album_tracks(
    state: State<'_, AppState>,
    album_id: u64,
    offset: u32,
    limit: u32,
) -> Result<PaginatedTracks, SoneError> {
    log::debug!(
        "[get_album_tracks]: album_id={}, offset={}, limit={}",
        album_id,
        offset,
        limit
    );

    let cache_key = format!("album-tracks:{}:{}:{}", album_id, offset, limit);
    match state
        .disk_cache
        .get(&cache_key, CacheTier::StaticMeta)
        .await
    {
        CacheResult::Fresh(bytes) | CacheResult::Stale(bytes) => {
            if let Ok(tracks) = serde_json::from_slice(&bytes) {
                return Ok(tracks);
            }
        }
        CacheResult::Miss => {}
    }

    let mut client = state.tidal_client.lock().await;
    let tracks = client.get_album_tracks(album_id, offset, limit).await?;
    drop(client);

    if let Ok(json) = serde_json::to_vec(&tracks) {
        state
            .disk_cache
            .put(
                &cache_key,
                &json,
                CacheTier::StaticMeta,
                &["album-tracks", &format!("album:{}", album_id)],
            )
            .await
            .ok();
    }
    Ok(tracks)
}

/// A home feed with no sections is an upstream failure wearing a success mask,
/// never content — storing one blanks Home for the whole 4h fresh window.
fn encode_home_for_cache(home: &HomePageResponse) -> Option<Vec<u8>> {
    if home.sections.is_empty() {
        return None;
    }
    serde_json::to_vec(home).ok()
}

/// The read-side half of [`encode_home_for_cache`]: an entry with no sections
/// is a miss, so caches poisoned by earlier builds heal on the next launch
/// instead of waiting out the 24h stale window.
fn decode_cached_home(bytes: &[u8]) -> Option<HomePageResponse> {
    let home = serde_json::from_slice::<HomePageResponse>(bytes).ok()?;
    if home.sections.is_empty() {
        return None;
    }
    Some(home)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_home_page(
    state: State<'_, AppState>,
    app_handle: tauri::AppHandle,
    feed_type: Option<String>,
) -> Result<HomePageCached, SoneError> {
    let slug = feed_type
        .unwrap_or_else(|| "static".to_string())
        .to_lowercase();
    let base_key = format!("home_feed_{}", slug);
    let cache_key = localized_key(base_key.clone(), read_locale(&state.locale));
    log::debug!("[get_home_page] feed={}", slug);

    match state.disk_cache.get(&cache_key, CacheTier::Dynamic).await {
        CacheResult::Fresh(bytes) => {
            if let Some(home) = decode_cached_home(&bytes) {
                return Ok(HomePageCached {
                    home,
                    is_stale: false,
                });
            }
        }
        CacheResult::Stale(bytes) => {
            if let Some(home) = decode_cached_home(&bytes) {
                // SWR: return stale data, refresh in background.
                if state.disk_cache.mark_in_flight(&cache_key).await {
                    // Only retry if last attempt was >5min ago (300s)
                    if state.disk_cache.should_retry_refresh(&cache_key, 300).await {
                        state.disk_cache.mark_refresh_attempt(&cache_key).await;
                        let handle = app_handle.clone();
                        let base_key = base_key.clone();
                        let slug = slug.clone();
                        let cache_key = cache_key.clone();
                        tokio::spawn(async move {
                            let st = handle.state::<AppState>();
                            let (result, save_key) = {
                                let (mut client, save_key) =
                                    lock_localized(&st.tidal_client, base_key).await;
                                (client.get_home_page(&slug).await, save_key)
                            };
                            match result {
                                Ok(fresh) => {
                                    if let Some(json) = encode_home_for_cache(&fresh) {
                                        st.disk_cache
                                            .put(
                                                &save_key,
                                                &json,
                                                CacheTier::Dynamic,
                                                &["home-page"],
                                            )
                                            .await
                                            .ok();
                                    }
                                }
                                Err(e) => log::warn!(
                                    "[get_home_page] background refresh failed: {}",
                                    e.log_safe()
                                ),
                            }
                            st.disk_cache.clear_in_flight(&cache_key).await;
                        });
                    } else {
                        state.disk_cache.clear_in_flight(&cache_key).await;
                    }
                }
                return Ok(HomePageCached {
                    home,
                    is_stale: true,
                });
            }
        }
        CacheResult::Miss => {}
    }

    let (home, locale) = state
        .browse
        .run_localized(&state.tidal_client, move |c| {
            let slug = slug.clone();
            async move { c.get_home_page(&slug).await }.boxed()
        })
        .await?;
    let save_key = localized_key(base_key, locale);

    if let Some(json) = encode_home_for_cache(&home) {
        state
            .disk_cache
            .put(&save_key, &json, CacheTier::Dynamic, &["home-page"])
            .await
            .ok();
    }
    Ok(HomePageCached {
        home,
        is_stale: false,
    })
}

#[tauri::command(rename_all = "camelCase")]
pub async fn refresh_home_page(
    state: State<'_, AppState>,
    feed_type: Option<String>,
) -> Result<HomePageResponse, SoneError> {
    let slug = feed_type
        .unwrap_or_else(|| "static".to_string())
        .to_lowercase();
    let base_key = format!("home_feed_{}", slug);
    log::debug!("[refresh_home_page] feed={}", slug);
    let (home, locale) = state
        .browse
        .run_localized(&state.tidal_client, move |c| {
            let slug = slug.clone();
            async move { c.get_home_page(&slug).await }.boxed()
        })
        .await?;
    let save_key = localized_key(base_key, locale);

    if let Some(json) = encode_home_for_cache(&home) {
        state
            .disk_cache
            .put(&save_key, &json, CacheTier::Dynamic, &["home-page"])
            .await
            .ok();
    }
    Ok(home)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_home_page_more(
    state: State<'_, AppState>,
    feed_type: Option<String>,
    cursor: String,
) -> Result<HomePageResponse, SoneError> {
    let slug = feed_type
        .unwrap_or_else(|| "static".to_string())
        .to_lowercase();
    log::debug!(
        "[get_home_page_more]: feed={} cursor={}",
        slug,
        &cursor[..cursor.len().min(32)]
    );
    let (_tabs, mut sections, next_cursor) = state
        .browse
        .run(&state.tidal_client, move |c| {
            let (slug, cursor) = (slug.clone(), cursor.clone());
            async move { c.fetch_v2_home_feed(&slug, Some(&cursor)).await }.boxed()
        })
        .await?;

    sections.retain(|s| {
        !s.title.trim().is_empty()
            && s.section_type != "PAGE_LINKS_CLOUD"
            && s.section_type != "PAGE_LINKS"
            && s.section_type != "SHORTCUT_LIST"
    });

    log::debug!(
        "[get_home_page_more]: got {} sections, next_cursor={:?}",
        sections.len(),
        next_cursor.is_some()
    );
    Ok(HomePageResponse {
        title: None,
        tabs: vec![],
        sections,
        cursor: next_cursor,
    })
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_page_section(
    state: State<'_, AppState>,
    app_handle: tauri::AppHandle,
    api_path: String,
) -> Result<HomePageResponse, SoneError> {
    log::debug!("[get_page_section]: api_path={}", api_path);

    let base_key = format!("section:{}", api_path);
    let cache_key = localized_key(base_key.clone(), read_locale(&state.locale));
    match state.disk_cache.get(&cache_key, CacheTier::Dynamic).await {
        CacheResult::Fresh(bytes) => {
            if let Ok(page) = serde_json::from_slice(&bytes) {
                return Ok(page);
            }
        }
        CacheResult::Stale(bytes) => {
            if let Ok(page) = serde_json::from_slice::<HomePageResponse>(&bytes) {
                if state.disk_cache.mark_in_flight(&cache_key).await {
                    // Only retry if last attempt was >5min ago (300s)
                    if state.disk_cache.should_retry_refresh(&cache_key, 300).await {
                        state.disk_cache.mark_refresh_attempt(&cache_key).await;
                        let handle = app_handle.clone();
                        let base_key = base_key.clone();
                        let path = api_path.clone();
                        let key = cache_key.clone();
                        tokio::spawn(async move {
                            let st = handle.state::<AppState>();
                            let (result, save_key) = {
                                let (mut client, save_key) =
                                    lock_localized(&st.tidal_client, base_key).await;
                                (client.get_page(&path).await, save_key)
                            };
                            if let Ok(fresh) = result {
                                if let Ok(json) = serde_json::to_vec(&fresh) {
                                    st.disk_cache
                                        .put(&save_key, &json, CacheTier::Dynamic, &["section"])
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
                return Ok(page);
            }
        }
        CacheResult::Miss => {}
    }

    let (page, locale) = state
        .browse
        .run_localized(&state.tidal_client, move |c| {
            let path = api_path.clone();
            async move { c.get_page(&path).await }.boxed()
        })
        .await?;
    let save_key = localized_key(base_key, locale);

    if let Ok(json) = serde_json::to_vec(&page) {
        state
            .disk_cache
            .put(&save_key, &json, CacheTier::Dynamic, &["section"])
            .await
            .ok();
    }
    Ok(page)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_mix_items(
    state: State<'_, AppState>,
    app_handle: tauri::AppHandle,
    mix_id: String,
    parallel: Option<bool>,
) -> Result<MixPageResult, SoneError> {
    log::debug!("[get_mix_items]: mix_id={}", mix_id);

    let base_key = format!("mix-page:{}", mix_id);
    let cache_key = localized_key(base_key.clone(), read_locale(&state.locale));
    match state.disk_cache.get(&cache_key, CacheTier::Dynamic).await {
        CacheResult::Fresh(bytes) => {
            if let Ok(result) = serde_json::from_slice(&bytes) {
                return Ok(result);
            }
        }
        CacheResult::Stale(bytes) => {
            if let Ok(result) = serde_json::from_slice::<MixPageResult>(&bytes) {
                if state.disk_cache.mark_in_flight(&cache_key).await {
                    if state.disk_cache.should_retry_refresh(&cache_key, 300).await {
                        state.disk_cache.mark_refresh_attempt(&cache_key).await;
                        let handle = app_handle.clone();
                        let base_key = base_key.clone();
                        let key = cache_key.clone();
                        let id = mix_id.clone();
                        tokio::spawn(async move {
                            let st = handle.state::<AppState>();
                            let (fetched, save_key) = {
                                let (mut client, save_key) =
                                    lock_localized(&st.tidal_client, base_key).await;
                                (client.get_mix_items(&id).await, save_key)
                            };
                            if let Ok(fresh) = fetched {
                                if let Ok(json) = serde_json::to_vec(&fresh) {
                                    if st
                                        .disk_cache
                                        .put(&save_key, &json, CacheTier::Dynamic, &["mix-page"])
                                        .await
                                        .is_ok()
                                    {
                                        let _ = handle.emit("mix-page-refreshed", &id);
                                    }
                                }
                            }
                            st.disk_cache.clear_in_flight(&key).await;
                        });
                    } else {
                        state.disk_cache.clear_in_flight(&cache_key).await;
                    }
                }
                return Ok(result);
            }
        }
        CacheResult::Miss => {}
    }

    let (result, save_key) = if parallel == Some(true) {
        state
            .browse
            .run_localized(&state.tidal_client, move |c| {
                let id = mix_id.clone();
                async move { c.get_mix_items(&id).await }.boxed()
            })
            .await
            .map(|(value, locale)| (value, localized_key(base_key, locale)))?
    } else {
        let (mut client, save_key) = lock_localized(&state.tidal_client, base_key).await;
        (client.get_mix_items(&mix_id).await?, save_key)
    };

    if let Ok(json) = serde_json::to_vec(&result) {
        state
            .disk_cache
            .put(&save_key, &json, CacheTier::Dynamic, &["mix-page"])
            .await
            .ok();
    }
    Ok(result)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_artist_detail(
    state: State<'_, AppState>,
    artist_id: u64,
) -> Result<TidalArtistDetail, SoneError> {
    log::debug!("[get_artist_detail]: artist_id={}", artist_id);

    let cache_key = format!("artist:{}", artist_id);
    match state
        .disk_cache
        .get(&cache_key, CacheTier::StaticMeta)
        .await
    {
        CacheResult::Fresh(bytes) | CacheResult::Stale(bytes) => {
            if let Ok(detail) = serde_json::from_slice(&bytes) {
                return Ok(detail);
            }
        }
        CacheResult::Miss => {}
    }

    let mut client = state.tidal_client.lock().await;
    let detail = client.get_artist_detail(artist_id).await?;
    drop(client);

    if let Ok(json) = serde_json::to_vec(&detail) {
        state
            .disk_cache
            .put(
                &cache_key,
                &json,
                CacheTier::StaticMeta,
                &["artist", &format!("artist:{}", artist_id)],
            )
            .await
            .ok();
    }
    Ok(detail)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_artist_top_tracks(
    state: State<'_, AppState>,
    app_handle: tauri::AppHandle,
    artist_id: u64,
    limit: u32,
) -> Result<Vec<TidalTrack>, SoneError> {
    log::debug!(
        "[get_artist_top_tracks]: artist_id={}, limit={}",
        artist_id,
        limit
    );

    let cache_key = format!("artist-tracks:{}:{}", artist_id, limit);
    match state.disk_cache.get(&cache_key, CacheTier::Dynamic).await {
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
                        tokio::spawn(async move {
                            let st = handle.state::<AppState>();
                            let result = {
                                let mut client = st.tidal_client.lock().await;
                                client.get_artist_top_tracks(artist_id, limit).await
                            };
                            if let Ok(fresh) = result {
                                if let Ok(json) = serde_json::to_vec(&fresh) {
                                    st.disk_cache
                                        .put(
                                            &key,
                                            &json,
                                            CacheTier::Dynamic,
                                            &["artist-tracks", &format!("artist:{}", artist_id)],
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
    let tracks = client.get_artist_top_tracks(artist_id, limit).await?;
    drop(client);

    if let Ok(json) = serde_json::to_vec(&tracks) {
        state
            .disk_cache
            .put(
                &cache_key,
                &json,
                CacheTier::Dynamic,
                &["artist-tracks", &format!("artist:{}", artist_id)],
            )
            .await
            .ok();
    }
    Ok(tracks)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_artist_albums(
    state: State<'_, AppState>,
    artist_id: u64,
    limit: u32,
) -> Result<Vec<TidalAlbumDetail>, SoneError> {
    log::debug!(
        "[get_artist_albums]: artist_id={}, limit={}",
        artist_id,
        limit
    );

    let cache_key = format!("artist-albums:{}:{}", artist_id, limit);
    match state
        .disk_cache
        .get(&cache_key, CacheTier::StaticMeta)
        .await
    {
        CacheResult::Fresh(bytes) | CacheResult::Stale(bytes) => {
            if let Ok(albums) = serde_json::from_slice(&bytes) {
                return Ok(albums);
            }
        }
        CacheResult::Miss => {}
    }

    let mut client = state.tidal_client.lock().await;
    let albums = client.get_artist_albums(artist_id, limit).await?;
    drop(client);

    if let Ok(json) = serde_json::to_vec(&albums) {
        state
            .disk_cache
            .put(
                &cache_key,
                &json,
                CacheTier::StaticMeta,
                &["artist-albums", &format!("artist:{}", artist_id)],
            )
            .await
            .ok();
    }
    Ok(albums)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_artist_bio(
    state: State<'_, AppState>,
    app_handle: tauri::AppHandle,
    artist_id: u64,
) -> Result<String, SoneError> {
    log::debug!("[get_artist_bio]: artist_id={}", artist_id);

    let cache_key = format!("artist-bio:{}", artist_id);
    match state.disk_cache.get(&cache_key, CacheTier::Dynamic).await {
        CacheResult::Fresh(bytes) => {
            if let Ok(bio) = serde_json::from_slice(&bytes) {
                return Ok(bio);
            }
        }
        CacheResult::Stale(bytes) => {
            if let Ok(bio) = serde_json::from_slice::<String>(&bytes) {
                if state.disk_cache.mark_in_flight(&cache_key).await {
                    // Only retry if last attempt was >5min ago (300s)
                    if state.disk_cache.should_retry_refresh(&cache_key, 300).await {
                        state.disk_cache.mark_refresh_attempt(&cache_key).await;
                        let handle = app_handle.clone();
                        let key = cache_key.clone();
                        tokio::spawn(async move {
                            let st = handle.state::<AppState>();
                            let result = {
                                let mut client = st.tidal_client.lock().await;
                                client.get_artist_bio(artist_id).await
                            };
                            if let Ok(fresh) = result {
                                if let Ok(json) = serde_json::to_vec(&fresh) {
                                    st.disk_cache
                                        .put(
                                            &key,
                                            &json,
                                            CacheTier::Dynamic,
                                            &["artist-bio", &format!("artist:{}", artist_id)],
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
                return Ok(bio);
            }
        }
        CacheResult::Miss => {}
    }

    let mut client = state.tidal_client.lock().await;
    let bio = client.get_artist_bio(artist_id).await?;
    drop(client);

    if let Ok(json) = serde_json::to_vec(&bio) {
        state
            .disk_cache
            .put(
                &cache_key,
                &json,
                CacheTier::Dynamic,
                &["artist-bio", &format!("artist:{}", artist_id)],
            )
            .await
            .ok();
    }
    Ok(bio)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_artist_page(
    state: State<'_, AppState>,
    app_handle: tauri::AppHandle,
    artist_id: u64,
) -> Result<Value, SoneError> {
    log::debug!("[get_artist_page]: artist_id={}", artist_id);

    let base_key = format!("artist-page:{}", artist_id);
    let cache_key = localized_key(base_key.clone(), read_locale(&state.locale));
    match state.disk_cache.get(&cache_key, CacheTier::Dynamic).await {
        CacheResult::Fresh(bytes) => {
            if let Ok(page) = serde_json::from_slice(&bytes) {
                return Ok(page);
            }
        }
        CacheResult::Stale(bytes) => {
            if let Ok(page) = serde_json::from_slice::<Value>(&bytes) {
                if state.disk_cache.mark_in_flight(&cache_key).await {
                    if state.disk_cache.should_retry_refresh(&cache_key, 300).await {
                        state.disk_cache.mark_refresh_attempt(&cache_key).await;
                        let handle = app_handle.clone();
                        let base_key = base_key.clone();
                        let key = cache_key.clone();
                        tokio::spawn(async move {
                            let st = handle.state::<AppState>();
                            let (result, save_key) = {
                                let (mut client, save_key) =
                                    lock_localized(&st.tidal_client, base_key).await;
                                (client.get_artist_page(artist_id).await, save_key)
                            };
                            if let Ok(fresh) = result {
                                if let Ok(json) = serde_json::to_vec(&fresh) {
                                    st.disk_cache
                                        .put(
                                            &save_key,
                                            &json,
                                            CacheTier::Dynamic,
                                            &["artist", &format!("artist:{}", artist_id)],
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
                return Ok(page);
            }
        }
        CacheResult::Miss => {}
    }

    let (page, locale) = state
        .browse
        .run_localized(&state.tidal_client, move |c| {
            c.get_artist_page(artist_id).boxed()
        })
        .await?;
    let save_key = localized_key(base_key, locale);

    if let Ok(json) = serde_json::to_vec(&page) {
        state
            .disk_cache
            .put(
                &save_key,
                &json,
                CacheTier::Dynamic,
                &["artist", &format!("artist:{}", artist_id)],
            )
            .await
            .ok();
    }
    Ok(page)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_artist_top_tracks_all(
    state: State<'_, AppState>,
    app_handle: tauri::AppHandle,
    artist_id: u64,
    offset: u32,
    limit: u32,
) -> Result<Value, SoneError> {
    log::debug!(
        "[get_artist_top_tracks_all]: artist_id={} offset={} limit={}",
        artist_id,
        offset,
        limit
    );

    let cache_key = format!("artist-top-tracks-all:{}:{}:{}", artist_id, offset, limit);
    match state.disk_cache.get(&cache_key, CacheTier::Dynamic).await {
        CacheResult::Fresh(bytes) => {
            if let Ok(data) = serde_json::from_slice(&bytes) {
                return Ok(data);
            }
        }
        CacheResult::Stale(bytes) => {
            if let Ok(data) = serde_json::from_slice::<Value>(&bytes) {
                if state.disk_cache.mark_in_flight(&cache_key).await {
                    if state.disk_cache.should_retry_refresh(&cache_key, 300).await {
                        state.disk_cache.mark_refresh_attempt(&cache_key).await;
                        let handle = app_handle.clone();
                        let key = cache_key.clone();
                        tokio::spawn(async move {
                            let st = handle.state::<AppState>();
                            let result = {
                                let mut client = st.tidal_client.lock().await;
                                client
                                    .get_artist_top_tracks_all(artist_id, offset, limit)
                                    .await
                            };
                            if let Ok(fresh) = result {
                                if let Ok(json) = serde_json::to_vec(&fresh) {
                                    st.disk_cache
                                        .put(
                                            &key,
                                            &json,
                                            CacheTier::Dynamic,
                                            &["artist", &format!("artist:{}", artist_id)],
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
        .get_artist_top_tracks_all(artist_id, offset, limit)
        .await?;
    drop(client);

    if let Ok(json) = serde_json::to_vec(&data) {
        state
            .disk_cache
            .put(
                &cache_key,
                &json,
                CacheTier::Dynamic,
                &["artist", &format!("artist:{}", artist_id)],
            )
            .await
            .ok();
    }
    Ok(data)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_artist_view_all(
    state: State<'_, AppState>,
    app_handle: tauri::AppHandle,
    artist_id: u64,
    view_all_path: String,
    offset: u32,
    limit: u32,
) -> Result<Value, SoneError> {
    log::debug!(
        "[get_artist_view_all]: artist_id={}, path={}, offset={}, limit={}",
        artist_id,
        view_all_path,
        offset,
        limit
    );

    let base_key = format!(
        "artist-view-all:{}:{}:{}:{}",
        artist_id, view_all_path, offset, limit
    );
    let cache_key = localized_key(base_key.clone(), read_locale(&state.locale));
    match state.disk_cache.get(&cache_key, CacheTier::Dynamic).await {
        CacheResult::Fresh(bytes) => {
            if let Ok(data) = serde_json::from_slice(&bytes) {
                return Ok(data);
            }
        }
        CacheResult::Stale(bytes) => {
            if let Ok(data) = serde_json::from_slice::<Value>(&bytes) {
                if state.disk_cache.mark_in_flight(&cache_key).await {
                    if state.disk_cache.should_retry_refresh(&cache_key, 300).await {
                        state.disk_cache.mark_refresh_attempt(&cache_key).await;
                        let handle = app_handle.clone();
                        let base_key = base_key.clone();
                        let key = cache_key.clone();
                        let path = view_all_path.clone();
                        tokio::spawn(async move {
                            let st = handle.state::<AppState>();
                            let (result, save_key) = {
                                let (mut client, save_key) =
                                    lock_localized(&st.tidal_client, base_key).await;
                                (
                                    client
                                        .get_artist_view_all(artist_id, &path, offset, limit)
                                        .await,
                                    save_key,
                                )
                            };
                            if let Ok(fresh) = result {
                                if let Ok(json) = serde_json::to_vec(&fresh) {
                                    st.disk_cache
                                        .put(
                                            &save_key,
                                            &json,
                                            CacheTier::Dynamic,
                                            &["artist", &format!("artist:{}", artist_id)],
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

    let (mut client, save_key) = lock_localized(&state.tidal_client, base_key).await;
    let data = client
        .get_artist_view_all(artist_id, &view_all_path, offset, limit)
        .await?;
    drop(client);

    if let Ok(json) = serde_json::to_vec(&data) {
        state
            .disk_cache
            .put(
                &save_key,
                &json,
                CacheTier::Dynamic,
                &["artist", &format!("artist:{}", artist_id)],
            )
            .await
            .ok();
    }
    Ok(data)
}

/// Debug command: returns the raw JSON structure of multiple page endpoints
#[tauri::command]
pub async fn debug_home_page_raw(state: State<'_, AppState>) -> Result<String, SoneError> {
    let access_token = {
        let client = state.tidal_client.lock().await;
        let tokens = client.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;
        tokens.access_token.clone()
    };

    let gate = { state.tidal_client.lock().await.gate() };
    if let Some(secs) = gate.cooling_down() {
        return Err(SoneError::Api {
            status: 429,
            body: format!(
                r#"{{"status":429,"retryAfterSecs":{},"userMessage":"Rate limited — try again in {}s"}}"#,
                secs, secs
            ),
        });
    }

    let http = state
        .proxied_http
        .client()
        .map_err(|e| SoneError::ProxyBlocked { reason: e.cause })?;
    let mut summary = String::new();

    let endpoints = [
        "pages/home",
        "pages/for_you",
        "pages/my_collection_recently_played",
        "pages/my_collection_my_mixes",
        "pages/explore",
        "pages/suggested_new_tracks_for_you",
        "pages/suggested_new_albums_for_you",
        "pages/show/essential_album",
    ];

    for endpoint in &endpoints {
        summary.push_str(&format!("=== {} ===\n", endpoint));

        let response = http
            .get(format!("https://api.tidal.com/v1/{}", endpoint))
            .header("Authorization", format!("Bearer {}", access_token))
            .query(&[
                ("countryCode", "US"),
                ("deviceType", "BROWSER"),
                ("locale", "en_US"),
            ])
            .send()
            .await;

        match response {
            Ok(resp) => {
                let status = resp.status();
                if !status.is_success() {
                    summary.push_str(&format!("  ERROR: status {}\n\n", status));
                    continue;
                }
                let body = resp.text().await.unwrap_or_default();
                let json: serde_json::Value = match serde_json::from_str(&body) {
                    Ok(j) => j,
                    Err(e) => {
                        summary.push_str(&format!("  PARSE ERROR: {}\n\n", e));
                        continue;
                    }
                };

                summary.push_str(&format!(
                    "  Top-level keys: {:?}\n",
                    json.as_object()
                        .map(|o| o.keys().collect::<Vec<_>>())
                        .unwrap_or_default()
                ));

                // V1
                if let Some(rows) = json.get("rows").and_then(|r| r.as_array()) {
                    summary.push_str(&format!("  FORMAT: V1 (rows), {} rows\n", rows.len()));
                    for (i, row) in rows.iter().enumerate() {
                        if let Some(modules) = row.get("modules").and_then(|m| m.as_array()) {
                            for module in modules {
                                let mtype =
                                    module.get("type").and_then(|t| t.as_str()).unwrap_or("?");
                                let title = module
                                    .get("title")
                                    .and_then(|t| t.as_str())
                                    .unwrap_or("(no title)");
                                let item_count = module
                                    .get("pagedList")
                                    .and_then(|pl| pl.get("items"))
                                    .and_then(|i| i.as_array())
                                    .map(|a| a.len())
                                    .or_else(|| {
                                        module
                                            .get("highlights")
                                            .and_then(|h| h.as_array())
                                            .map(|a| a.len())
                                    })
                                    .unwrap_or(0);
                                let has_more = module.get("showMore").is_some();
                                summary.push_str(&format!(
                                    "    Row {}: type={:<30} title=\"{}\" items={} more={}\n",
                                    i, mtype, title, item_count, has_more
                                ));
                            }
                        }
                    }
                }

                // V2
                if let Some(items) = json.get("items").and_then(|i| i.as_array()) {
                    summary.push_str(&format!("  FORMAT: V2 (items), {} sections\n", items.len()));
                    for (i, item) in items.iter().enumerate() {
                        let stype = item.get("type").and_then(|t| t.as_str()).unwrap_or("?");
                        let title = item
                            .get("title")
                            .and_then(|t| t.as_str())
                            .or_else(|| {
                                item.get("titleTextInfo")
                                    .and_then(|ti| ti.get("text"))
                                    .and_then(|t| t.as_str())
                            })
                            .unwrap_or("(no title)");
                        let item_count = item
                            .get("items")
                            .and_then(|i| i.as_array())
                            .map(|a| a.len())
                            .unwrap_or(0);
                        let has_view_all =
                            item.get("viewAll").is_some() || item.get("showMore").is_some();
                        let first_type = item
                            .get("items")
                            .and_then(|i| i.as_array())
                            .and_then(|a| a.first())
                            .and_then(|f| f.get("type"))
                            .and_then(|t| t.as_str())
                            .unwrap_or("?");
                        summary.push_str(&format!(
                            "    Sec {}: type={:<35} title=\"{}\" items={} first={} more={}\n",
                            i, stype, title, item_count, first_type, has_view_all
                        ));
                    }
                }
            }
            Err(e) => {
                summary.push_str(&format!("  FETCH ERROR: {}\n", e));
            }
        }
        summary.push('\n');
    }

    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::DiskCache;
    use crate::crypto::Crypto;
    use crate::proxy::{HostCaps, ProxyPlan};
    use crate::proxy_http::ProxiedHttp;
    use crate::tidal_api::HomePageSection;
    use std::sync::Arc;

    #[test]
    fn only_english_pages_keep_the_plain_key() {
        assert_eq!(
            localized_key("home_feed_static".into(), "en_US"),
            "home_feed_static"
        );
        assert_eq!(
            localized_key("home_feed_static".into(), "pl_PL"),
            "home_feed_static:pl_PL"
        );
    }

    #[tokio::test]
    async fn a_page_is_saved_only_under_the_locale_it_was_fetched_with() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::new(dir.path(), Arc::new(Crypto::for_tests()));
        let http = ProxiedHttp::from_plan(&ProxyPlan::Direct, &HostCaps::assume_all_present());
        let client = Mutex::new(TidalClient::new(http));

        for (looked_up, fetched) in [("en_US", "pl_PL"), ("pl_PL", "en_US"), ("de_DE", "sv_SE")] {
            let base = format!("mix-page:{looked_up}");
            let lookup_key = localized_key(base.clone(), looked_up);
            let mut switch = client.lock().await;
            switch.locale = looked_up;

            // The page waits for the client while the language changes.
            let ((guard, save_key), ()) =
                tokio::join!(lock_localized(&client, base.clone()), async {
                    switch.locale = fetched;
                    drop(switch);
                });
            let page = guard.locale.as_bytes().to_vec();
            drop(guard);
            cache
                .put(&save_key, &page, CacheTier::Dynamic, &["mix-page"])
                .await
                .unwrap();

            assert!(matches!(
                cache.get(&lookup_key, CacheTier::Dynamic).await,
                CacheResult::Miss
            ));
            assert!(matches!(
                cache
                    .get(&localized_key(base, fetched), CacheTier::Dynamic)
                    .await,
                CacheResult::Fresh(bytes) if bytes == fetched.as_bytes()
            ));
        }
    }

    fn section(title: &str) -> HomePageSection {
        HomePageSection {
            title: title.to_string(),
            section_type: "HORIZONTAL_LIST".to_string(),
            items: Value::Array(vec![]),
            has_more: false,
            api_path: None,
            header: None,
            module_id: None,
        }
    }

    fn home(sections: Vec<HomePageSection>) -> HomePageResponse {
        HomePageResponse {
            title: None,
            tabs: vec![],
            sections,
            cursor: None,
        }
    }

    #[test]
    fn empty_home_is_never_written_to_cache() {
        assert!(encode_home_for_cache(&home(vec![])).is_none());
    }

    #[test]
    fn home_with_sections_is_written_to_cache() {
        assert!(encode_home_for_cache(&home(vec![section("Recently played")])).is_some());
    }

    #[test]
    fn an_already_cached_empty_home_reads_back_as_a_miss() {
        // Caches poisoned before this guard existed must heal themselves on
        // read, otherwise Home stays blank for the rest of the 24h stale window.
        let bytes = serde_json::to_vec(&home(vec![])).expect("serialize");
        assert!(decode_cached_home(&bytes).is_none());
    }

    #[test]
    fn a_cached_home_with_sections_reads_back() {
        let bytes = serde_json::to_vec(&home(vec![section("Mixes for you")])).expect("serialize");
        let decoded = decode_cached_home(&bytes).expect("should decode");
        assert_eq!(decoded.sections.len(), 1);
    }

    #[test]
    fn unparseable_cache_bytes_read_back_as_a_miss() {
        assert!(decode_cached_home(b"not json").is_none());
    }
}
