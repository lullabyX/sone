use std::collections::HashSet;

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::schemars::JsonSchema;
use rmcp::{ErrorData, tool_router};
use serde::Deserialize;
use tauri::{Emitter, Manager};

use crate::AppState;
use crate::commands::library;
use crate::mcp::events::{EV_FAVORITE_CHANGED, FavoriteChangedPayload};
use crate::mcp::sanitizer::{SanitizedAlbum, SanitizedArtist, backfill_and_sanitize_tracks};
use crate::mcp::server::SoneMcpServer;
use crate::mcp::track_search::{PAGE, has_words, next_offset, search};

use super::util::{require_tidal, require_user_id};

/// The most favorite tracks one call returns.
const MAX_TRACKS: u32 = 2000;

#[derive(Deserialize, JsonSchema)]
pub struct PaginatedArgs {
    /// Max items to return (default 50, max 100).
    pub limit: Option<u32>,
    /// Offset for pagination (default 0).
    pub offset: Option<u32>,
}

#[derive(Deserialize, JsonSchema)]
pub struct FavoriteTracksArgs {
    /// Max items to return (default 50, max 2000). Large values are for
    /// programs that need them all.
    pub limit: Option<u32>,
    /// Offset for pagination (default 0).
    pub offset: Option<u32>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SearchFavoriteTracksArgs {
    /// Words from the title, version, artists or album, e.g. "daft punk discovery".
    pub query: String,
    /// Max tracks to return (default 50, max 200).
    pub limit: Option<u32>,
}

#[derive(Deserialize, JsonSchema)]
pub struct TrackIdArgs {
    pub track_id: u64,
}

#[derive(Deserialize, JsonSchema)]
pub struct FavoriteArgs {
    /// The item's Tidal ID.
    pub id: u64,
    /// Either "add" or "remove".
    pub action: String,
}

#[tool_router(router = favorites_tools, vis = "pub(crate)")]
impl SoneMcpServer {
    #[rmcp::tool(
        name = "get_favorite_tracks",
        description = "Get the user's favorite tracks, paginated. Returns track id, title, version (e.g. Acoustic, when there is one), artists, album, duration in seconds and popularity (0-100, when known). To find something, use search_favorite_tracks."
    )]
    async fn get_favorite_tracks(
        &self,
        Parameters(args): Parameters<FavoriteTracksArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let limit = args.limit.unwrap_or(50).min(MAX_TRACKS);
        let offset = args.offset.unwrap_or(0);
        let end = offset.saturating_add(limit);
        let state = self.app_handle.state::<AppState>();
        let mut tracks = Vec::new();
        let mut total = 0;
        let mut page = Some(offset);
        while let Some(start) = page {
            // Locked per page, so that playback can get a turn in between.
            let mut client = state.tidal_client.lock().await;
            let user_id = require_user_id(&client)?;
            let resp = client
                .get_favorite_tracks(user_id, start, PAGE.min(end - start), "DATE", "DESC")
                .await
                .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
            drop(client);
            total = resp.total_number_of_items;
            page = next_offset(start, end.min(total));
            tracks.extend(backfill_and_sanitize_tracks(resp.items));
        }
        let json = serde_json::json!({
            "tracks": tracks,
            "total": total,
            "offset": offset,
            "limit": limit,
        });
        Ok(CallToolResult::success(vec![rmcp::model::ContentBlock::text(
            json.to_string(),
        )]))
    }

    #[rmcp::tool(
        name = "search_favorite_tracks",
        description = "Search all of the user's favorite tracks (called Loved Tracks in the app) by title, version, artist or album. Every word must match, so leave out words like 'by' or 'song'. A match can come from the album name, so check the title and version before changing anything. exact is false when only similar spellings were found."
    )]
    async fn search_favorite_tracks(
        &self,
        Parameters(args): Parameters<SearchFavoriteTracksArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        if !has_words(&args.query) {
            return Err(ErrorData::invalid_params("query has no words in it", None));
        }
        let limit = args.limit.unwrap_or(50).min(200) as usize;
        let state = self.app_handle.state::<AppState>();
        let user_id = require_user_id(&*state.tidal_client.lock().await)?;
        let mut tracks = Vec::new();
        let mut page = Some(0);
        while let Some(offset) = page {
            // The app's own command, for its cache.
            let resp = library::get_favorite_tracks(
                self.app_handle.state(),
                self.app_handle.clone(),
                user_id,
                offset,
                PAGE,
                "DATE".to_string(),
                "DESC".to_string(),
            )
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
            page = next_offset(offset, resp.total_number_of_items);
            tracks.extend(backfill_and_sanitize_tracks(resp.items));
        }
        // Pages cached at different times can overlap.
        let mut seen = HashSet::new();
        tracks.retain(|t| seen.insert(t.id));
        let (found, exact) = search(&tracks, &args.query);
        let json = serde_json::json!({
            "tracks": found.iter().take(limit).collect::<Vec<_>>(),
            "matched": found.len(),
            "searched": tracks.len(),
            "exact": exact,
        });
        Ok(CallToolResult::success(vec![rmcp::model::ContentBlock::text(
            json.to_string(),
        )]))
    }

    #[rmcp::tool(
        name = "get_favorite_albums",
        description = "Get the user's favorite albums, paginated. Returns album id, title, artist, track count, and release year."
    )]
    async fn get_favorite_albums(
        &self,
        Parameters(args): Parameters<PaginatedArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let limit = args.limit.unwrap_or(50).min(100);
        let offset = args.offset.unwrap_or(0);
        let state = self.app_handle.state::<AppState>();
        let mut client = state.tidal_client.lock().await;
        let user_id = require_user_id(&client)?;
        let resp = client
            .get_favorite_albums(user_id, offset, limit, "DATE", "DESC")
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        let total = resp.total_number_of_items;
        let albums: Vec<SanitizedAlbum> = resp.items.iter().map(SanitizedAlbum::from_tidal).collect();
        let json = serde_json::json!({
            "albums": albums,
            "total": total,
            "offset": offset,
            "limit": limit,
        });
        Ok(CallToolResult::success(vec![rmcp::model::ContentBlock::text(
            json.to_string(),
        )]))
    }

    #[rmcp::tool(
        name = "get_favorite_artists",
        description = "Get the user's favorite artists, paginated. Returns artist id and name."
    )]
    async fn get_favorite_artists(
        &self,
        Parameters(args): Parameters<PaginatedArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let limit = args.limit.unwrap_or(50).min(100);
        let offset = args.offset.unwrap_or(0);
        let state = self.app_handle.state::<AppState>();
        let mut client = state.tidal_client.lock().await;
        let user_id = require_user_id(&client)?;
        let resp = client
            .get_favorite_artists(user_id, offset, limit, "DATE", "DESC")
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        let total = resp.total_number_of_items;
        let artists: Vec<SanitizedArtist> = resp.items.iter().map(SanitizedArtist::from_tidal_detail).collect();
        let json = serde_json::json!({
            "artists": artists,
            "total": total,
            "offset": offset,
            "limit": limit,
        });
        Ok(CallToolResult::success(vec![rmcp::model::ContentBlock::text(
            json.to_string(),
        )]))
    }

    #[rmcp::tool(
        name = "is_track_favorited",
        description = "Check whether a track is in the user's favorites."
    )]
    async fn is_track_favorited(
        &self,
        Parameters(args): Parameters<TrackIdArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        require_tidal(&[args.track_id])?;
        let state = self.app_handle.state::<AppState>();
        let client = state.tidal_client.lock().await;
        let user_id = require_user_id(&client)?;
        let favorited = client
            .is_track_favorited(user_id, args.track_id)
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        let json = serde_json::json!({ "favorited": favorited });
        Ok(CallToolResult::success(vec![rmcp::model::ContentBlock::text(
            json.to_string(),
        )]))
    }

    #[rmcp::tool(
        name = "favorite_track",
        description = "Add or remove a track from the user's favorites. action: \"add\" or \"remove\"."
    )]
    async fn favorite_track(
        &self,
        Parameters(args): Parameters<FavoriteArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        require_tidal(&[args.id])?;
        if args.action != "add" && args.action != "remove" {
            return Err(ErrorData::invalid_params(
                "action must be \"add\" or \"remove\"",
                None,
            ));
        }
        let state = self.app_handle.state::<AppState>();
        let _edit = state.browse.begin_edit();
        let client = state.tidal_client.lock().await;
        let user_id = require_user_id(&client)?;
        if args.action == "add" {
            client
                .add_favorite_track(user_id, args.id)
                .await
                .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        } else {
            client
                .remove_favorite_track(user_id, args.id)
                .await
                .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        }
        drop(client);
        state.disk_cache.invalidate_tag("fav-tracks").await;
        self.app_handle
            .emit(
                EV_FAVORITE_CHANGED,
                FavoriteChangedPayload {
                    kind: "track".to_string(),
                    id: args.id,
                    action: args.action.clone(),
                },
            )
            .map_err(|e| ErrorData::internal_error(format!("emit failed: {e}"), None))?;
        let json = serde_json::json!({ "status": args.action, "id": args.id });
        Ok(CallToolResult::success(vec![rmcp::model::ContentBlock::text(
            json.to_string(),
        )]))
    }

    #[rmcp::tool(
        name = "favorite_album",
        description = "Add or remove an album from the user's favorites. action: \"add\" or \"remove\"."
    )]
    async fn favorite_album(
        &self,
        Parameters(args): Parameters<FavoriteArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        require_tidal(&[args.id])?;
        if args.action != "add" && args.action != "remove" {
            return Err(ErrorData::invalid_params(
                "action must be \"add\" or \"remove\"",
                None,
            ));
        }
        let state = self.app_handle.state::<AppState>();
        let _edit = state.browse.begin_edit();
        let client = state.tidal_client.lock().await;
        let user_id = require_user_id(&client)?;
        if args.action == "add" {
            client
                .add_favorite_album(user_id, args.id)
                .await
                .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        } else {
            client
                .remove_favorite_album(user_id, args.id)
                .await
                .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        }
        drop(client);
        state.disk_cache.invalidate_tag("fav-albums").await;
        self.app_handle
            .emit(
                EV_FAVORITE_CHANGED,
                FavoriteChangedPayload {
                    kind: "album".to_string(),
                    id: args.id,
                    action: args.action.clone(),
                },
            )
            .map_err(|e| ErrorData::internal_error(format!("emit failed: {e}"), None))?;
        let json = serde_json::json!({ "status": args.action, "id": args.id });
        Ok(CallToolResult::success(vec![rmcp::model::ContentBlock::text(
            json.to_string(),
        )]))
    }

    #[rmcp::tool(
        name = "favorite_artist",
        description = "Add or remove an artist from the user's favorites. action: \"add\" or \"remove\"."
    )]
    async fn favorite_artist(
        &self,
        Parameters(args): Parameters<FavoriteArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        if args.action != "add" && args.action != "remove" {
            return Err(ErrorData::invalid_params(
                "action must be \"add\" or \"remove\"",
                None,
            ));
        }
        let state = self.app_handle.state::<AppState>();
        let _edit = state.browse.begin_edit();
        let client = state.tidal_client.lock().await;
        let user_id = require_user_id(&client)?;
        if args.action == "add" {
            client
                .add_favorite_artist(user_id, args.id)
                .await
                .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        } else {
            client
                .remove_favorite_artist(user_id, args.id)
                .await
                .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        }
        drop(client);
        state.disk_cache.invalidate_tag("fav-artists").await;
        self.app_handle
            .emit(
                EV_FAVORITE_CHANGED,
                FavoriteChangedPayload {
                    kind: "artist".to_string(),
                    id: args.id,
                    action: args.action.clone(),
                },
            )
            .map_err(|e| ErrorData::internal_error(format!("emit failed: {e}"), None))?;
        let json = serde_json::json!({ "status": args.action, "id": args.id });
        Ok(CallToolResult::success(vec![rmcp::model::ContentBlock::text(
            json.to_string(),
        )]))
    }
}
