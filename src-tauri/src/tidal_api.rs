use crate::browse::{BrowseSession, BrowseSlot};
use crate::local::is_local_id;
use crate::save_for_later::{self, form_decode, SaveForLaterPage, SaveForLaterRef};
use crate::SoneError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

/// Playbackinfo sub-statuses occupy the 4xxx range. Auth failures use a
/// different namespace (11002/11003 token, 6001 session, 1002 pending), so a
/// 4xxx code on a 401 is never fixed by refreshing the token.
const PLAYBACKINFO_SUB_STATUS_RANGE: std::ops::RangeInclusive<u64> = 4000..=4999;

/// Sub-statuses meaning "this track will not play, move on". Deliberately
/// excludes 4006 (streaming privileges lost — recovers) and 4033 (subscription
/// up-sell — the user can fix it), which must NOT delete the track.
const TERMINAL_SUB_STATUSES: &[u64] = &[4005, 4010, 4030, 4031, 4032, 4034, 4035];

fn sub_status(body: &str) -> Option<u64> {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("subStatus").cloned())
        .and_then(|s| match s.as_u64() {
            Some(n) => Some(n),
            // A float-encoded whole number (4005.0) is still a sub-status; the
            // frontend's `typeof sub === "number"` accepts it, so we must too.
            None => s
                .as_f64()
                .filter(|f| f.is_finite() && f.fract() == 0.0 && *f >= 0.0)
                .map(|f| f as u64),
        })
}

/// True when a response body carries a playbackinfo sub-status. Drives the
/// "do not refresh the token" decision.
pub fn is_playbackinfo_sub_status(body: &str) -> bool {
    sub_status(body).is_some_and(|s| PLAYBACKINFO_SUB_STATUS_RANGE.contains(&s))
}

/// True when the sub-status means the track itself is unplayable.
pub fn is_terminal_sub_status(body: &str) -> bool {
    sub_status(body).is_some_and(|s| TERMINAL_SUB_STATUSES.contains(&s))
}

/// Body for a synthesized 429. The frontend builds its own text from
/// `retryAfterSecs`; `userMessage` is the English fallback text.
fn rate_limited_error(secs: u64) -> SoneError {
    SoneError::Api {
        status: 429,
        body: format!(
            r#"{{"status":429,"retryAfterSecs":{},"userMessage":"Too many requests — retrying in {}s"}}"#,
            secs, secs
        ),
    }
}

const TIDAL_AUTH_URL: &str = "https://auth.tidal.com/v1/oauth2";
const TIDAL_API_URL: &str = "https://api.tidal.com/v1";
const TIDAL_API_V2_URL: &str = "https://api.tidal.com/v2";
const TIDAL_OPENAPI_URL: &str = "https://openapi.tidal.com/v2";
const TIDAL_CLIENT_VERSION: &str = "2026.9.15";

/// Fields that hold what the user typed or a cursor the server gave us. A
/// search for a long number, or a link to a profile with one, is no local id.
const NEVER_IDS: [&str; 8] = [
    "query",
    "name",
    "description",
    "text",
    "handle",
    "href",
    "cursor",
    "page[cursor]",
];

/// Whether a request names a song or album from the user's own files.
fn mentions_local_id(req: &reqwest::Request) -> bool {
    let url = req.url();
    // Logins carry random values and no ids. A `client_unique_key` would look
    // like a local id about once in 4,100 logins.
    if url.as_str().starts_with(TIDAL_AUTH_URL) {
        return false;
    }
    // An image upload isn't UTF-8.
    let body = req
        .body()
        .and_then(|body| body.as_bytes())
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .unwrap_or_default();
    text_has_local_id(&form_decode(url.path()))
        || form_has_local_id(url.query().unwrap_or_default())
        || match serde_json::from_str(body) {
            Ok(json) => json_has_local_id(&json),
            Err(_) => form_has_local_id(body),
        }
}

fn text_has_local_id(text: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric())
        .any(|token| token.parse().is_ok_and(is_local_id))
}

fn form_has_local_id(form: &str) -> bool {
    form.split('&').any(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or(("", pair));
        !NEVER_IDS.contains(&form_decode(key).as_str()) && text_has_local_id(&form_decode(value))
    })
}

fn json_has_local_id(json: &Value) -> bool {
    match json {
        Value::Number(number) => number.as_u64().is_some_and(is_local_id),
        Value::String(text) => text_has_local_id(text),
        Value::Array(items) => items.iter().any(json_has_local_id),
        Value::Object(fields) => fields
            .iter()
            .any(|(key, value)| !NEVER_IDS.contains(&key.as_str()) && json_has_local_id(value)),
        Value::Null | Value::Bool(_) => false,
    }
}

fn save_for_later_url() -> String {
    format!(
        "{}/userCollectionSaveForLaters/me/relationships/items",
        TIDAL_OPENAPI_URL
    )
}

fn parse_json_doc(body: &str) -> Result<Value, SoneError> {
    serde_json::from_str(body).map_err(|e| SoneError::Parse(e.to_string()))
}

/// Page size for a v2 view-all that lists nothing without one.
const VIEW_ALL_LIMIT: &str = "50";

/// How the playlist-items endpoint treats tracks already in the playlist.
/// `Fail` rejects the whole batch with 409 (subStatus 7008) if any is a duplicate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum OnDupes {
    Fail,
    Skip,
    Add,
}

impl OnDupes {
    fn as_str(self) -> &'static str {
        match self {
            OnDupes::Fail => "FAIL",
            OnDupes::Skip => "SKIP",
            OnDupes::Add => "ADD",
        }
    }
}

fn parse_added_item_ids(body: &str) -> Option<Vec<u64>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct AddItemsResponse {
        added_item_ids: Vec<u64>,
    }
    serde_json::from_str::<AddItemsResponse>(body)
        .ok()
        .map(|r| r.added_item_ids)
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AuthTokens {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: u64,
    pub token_type: String,
    #[serde(default)]
    pub user_id: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MediaMetadata {
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TidalTrack {
    pub id: u64,
    pub title: String,
    pub duration: u32,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub artist: Option<TidalArtist>,
    /// Some endpoints return `artists` (plural array) instead of / in addition to `artist`.
    #[serde(default)]
    pub artists: Option<Vec<TidalArtist>>,
    #[serde(default)]
    pub album: Option<TidalAlbum>,
    #[serde(default)]
    pub audio_quality: Option<String>,
    #[serde(default)]
    pub track_number: Option<u32>,
    #[serde(default)]
    pub volume_number: Option<u32>,
    #[serde(default)]
    pub date_added: Option<String>,
    #[serde(default)]
    pub isrc: Option<String>,
    #[serde(default)]
    pub explicit: Option<bool>,
    #[serde(default)]
    pub ai: Option<bool>,
    #[serde(default)]
    pub popularity: Option<u32>,
    #[serde(default)]
    pub replay_gain: Option<f64>,
    #[serde(default)]
    pub peak: Option<f64>,
    #[serde(default)]
    pub copyright: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub stream_ready: Option<bool>,
    #[serde(default)]
    pub allow_streaming: Option<bool>,
    #[serde(default)]
    pub premium_streaming_only: Option<bool>,
    #[serde(default)]
    pub stream_start_date: Option<String>,
    #[serde(default)]
    pub audio_modes: Option<Vec<String>>,
    #[serde(default)]
    pub media_metadata: Option<MediaMetadata>,
    /// Present on track detail responses — contains mix IDs like `TRACK_MIX`.
    #[serde(default)]
    pub mixes: Option<Value>,
    /// From the `/playlists/{id}/items` wrapper `type` — "track" or "video".
    #[serde(default)]
    pub item_type: Option<String>,
    /// A playlist entry's own id (`/playlists/{id}/items`); v2 removes by it.
    #[serde(default)]
    pub item_uuid: Option<String>,
    /// Video thumbnail UUID (videos carry `imageId` instead of `album.cover`).
    #[serde(default)]
    pub image_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MixPageResult {
    pub mix_id: String,
    pub mix_type: Option<String>,
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub image: Option<String>,
    pub tracks: Vec<TidalTrack>,
}

impl TidalTrack {
    /// If `artist` is None but `artists` has entries, fill from the first element.
    pub fn backfill_artist(&mut self) {
        if self.artist.is_none() {
            if let Some(ref artists) = self.artists {
                if let Some(first) = artists.first() {
                    self.artist = Some(first.clone());
                }
            }
        }
    }
}

/// Parse `/playlists/{id}/items` wrapper entries (`{ item, type }`) into TidalTracks.
/// A video's inner `item` deserializes cleanly (its missing track-only fields are
/// all `#[serde(default)]`); we stamp `item_type` from the wrapper and copy `imageId`.
fn parse_playlist_items(items: Vec<Value>) -> Result<Vec<TidalTrack>, SoneError> {
    let mut out = Vec::with_capacity(items.len());
    for entry in items {
        let item_type = entry
            .get("type")
            .and_then(|t| t.as_str())
            .map(|s| s.to_lowercase());
        let Some(inner) = entry.get("item") else {
            continue;
        };
        // A playlist can interleave tracks and videos; a video item may carry a
        // null or absent `duration`, which fails TidalTrack's required u32 and
        // would abort the ENTIRE playlist. Default it to 0 so one such item can't
        // blank the list — the video player reads the real length from the stream.
        let mut inner = inner.clone();
        // NOTE (verified): use `is_none_or`, NOT `map_or(true, …)` — clippy's
        // `unnecessary_map_or` lint (warn-by-default on this repo's rustc 1.95)
        // would fail `cargo clippy -- -D warnings`. `id`/`title` remain hard-required
        // (the only other non-default TidalTrack fields); real video items always
        // carry them, so defaulting `duration` alone resolves the observed abort.
        if inner.get("duration").is_none_or(|d| d.is_null()) {
            if let Some(obj) = inner.as_object_mut() {
                obj.insert("duration".to_string(), Value::from(0u32));
            }
        }
        let mut track: TidalTrack = serde_json::from_value(inner.clone())
            .map_err(|e| SoneError::Parse(format!("{} - Item: {}", e, inner)))?;
        if track.image_id.is_none() {
            track.image_id = inner
                .get("imageId")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
        }
        track.item_type = item_type;
        track.backfill_artist();
        out.push(track);
    }
    Ok(out)
}

/// One entry of a playlist, as the v2 API removes it: by the entry's own id,
/// so a sorted, filtered or duplicate-holding view can't pick the wrong one.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistEntryRef {
    pub track_id: u64,
    /// v1's `item.itemUuid`, which is v2's `meta.itemId`.
    pub item_id: String,
    /// v1's item `type`: "track" or "video".
    #[serde(default)]
    pub item_type: Option<String>,
    /// Position in the playlist's custom order, when the caller knows it.
    #[serde(default)]
    pub index: Option<u32>,
    #[serde(default)]
    pub added_at: Option<String>,
}

fn playlist_item_kind(item_type: Option<&str>) -> &'static str {
    match item_type {
        Some("video") => "videos",
        _ => "tracks",
    }
}

fn playlist_item_removal_body(entry: &PlaylistEntryRef) -> Value {
    playlist_items_removal_body(std::slice::from_ref(entry))
}

fn playlist_items_removal_body(entries: &[PlaylistEntryRef]) -> Value {
    let data: Vec<Value> = entries
        .iter()
        .map(|e| {
            serde_json::json!({
                "id": e.track_id.to_string(),
                "type": playlist_item_kind(e.item_type.as_deref()),
                "meta": { "itemId": e.item_id }
            })
        })
        .collect();
    serde_json::json!({ "data": data })
}

/// A removed playlist entry, as much as is needed to put it back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovedEntry {
    pub track_id: u64,
    #[serde(default)]
    pub item_type: Option<String>,
    #[serde(default)]
    pub added_at: Option<String>,
    /// Position in the playlist's custom order before removal.
    pub index: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveOutcome {
    pub removed: Vec<RemovedEntry>,
    /// Selected entries that were no longer in the playlist.
    pub skipped: usize,
    pub error: Option<SoneError>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreOutcome {
    pub restored: usize,
    pub error: Option<SoneError>,
}

/// Entries to move together, in order, before `position_before` (or to the end).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistMoveStep {
    pub entries: Vec<PlaylistEntryRef>,
    #[serde(default)]
    pub position_before: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveOutcome {
    pub moved: usize,
    pub error: Option<SoneError>,
}

fn playlist_items_move_body(entries: &[PlaylistEntryRef], position_before: Option<&str>) -> Value {
    let mut body = playlist_items_removal_body(entries);
    if let Some(id) = position_before {
        body["meta"] = serde_json::json!({ "positionBefore": id });
    }
    body
}

/// The v1 API dates entries as `...+0000`; v2 wants an RFC 3339 offset.
fn rfc3339_added_at(raw: &str) -> Option<String> {
    let s = raw.trim();
    let b = s.as_bytes();
    let n = b.len();
    let fixed =
        if n > 19 && matches!(b[n - 5], b'+' | b'-') && b[n - 4..].iter().all(u8::is_ascii_digit) {
            format!("{}:{}", &s[..n - 2], &s[n - 2..])
        } else {
            s.to_string()
        };
    is_rfc3339(&fixed).then_some(fixed)
}

fn is_rfc3339(s: &str) -> bool {
    let b = s.as_bytes();
    let num = |r: std::ops::Range<usize>| -> Option<u32> {
        let part = b.get(r)?;
        if part.iter().all(u8::is_ascii_digit) {
            std::str::from_utf8(part).ok()?.parse().ok()
        } else {
            None
        }
    };
    let fixed_shape = b.len() >= 20
        && b[4] == b'-'
        && b[7] == b'-'
        && matches!(b[10], b'T' | b't')
        && b[13] == b':'
        && b[16] == b':';
    if !fixed_shape {
        return false;
    }
    let (Some(_), Some(month), Some(day), Some(hour), Some(min), Some(sec)) = (
        num(0..4),
        num(5..7),
        num(8..10),
        num(11..13),
        num(14..16),
        num(17..19),
    ) else {
        return false;
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || min > 59 || sec > 60 {
        return false;
    }
    let mut i = 19;
    if b[i] == b'.' {
        let digits = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 {
            return false;
        }
        i += 1 + digits;
    }
    match &b[i..] {
        [b'Z' | b'z'] => true,
        [b'+' | b'-', ..] if b.len() - i == 6 && b[i + 3] == b':' => {
            matches!((num(i + 1..i + 3), num(i + 4..i + 6)), (Some(h), Some(m)) if h <= 23 && m <= 59)
        }
        _ => false,
    }
}

fn playlist_items_insert_body(items: &[RemovedEntry], position_before: Option<&str>) -> Value {
    let data: Vec<Value> = items
        .iter()
        .map(|e| {
            let mut item = serde_json::json!({
                "id": e.track_id.to_string(),
                "type": playlist_item_kind(e.item_type.as_deref()),
            });
            if let Some(at) = e.added_at.as_deref().and_then(rfc3339_added_at) {
                item["meta"] = serde_json::json!({ "addedAt": at });
            }
            item
        })
        .collect();
    let mut meta = serde_json::json!({ "onDuplicates": "ADD" });
    if let Some(id) = position_before {
        meta["positionBefore"] = Value::String(id.to_string());
    }
    serde_json::json!({ "data": data, "meta": meta })
}

/// Groups `removed` by the entry each must be inserted before, so that
/// reinserting the groups in order puts every entry back at its own index.
/// `current_ids` holds one slot per playlist entry; `None` keeps the place of
/// an entry whose id is unknown.
fn plan_restore(
    removed: &[RemovedEntry],
    current_ids: &[Option<String>],
) -> Vec<(Option<String>, Vec<RemovedEntry>)> {
    let mut sorted = removed.to_vec();
    sorted.sort_by_key(|e| e.index);
    let mut list: Vec<Option<&str>> = current_ids.iter().map(|id| id.as_deref()).collect();
    let mut plan: Vec<(Option<String>, Vec<RemovedEntry>)> = Vec::new();
    for entry in sorted {
        let at = (entry.index as usize).min(list.len());
        let before = list[at..].iter().find_map(|id| *id).map(str::to_string);
        list.insert(at, None);
        match plan.last_mut() {
            Some((pos, group)) if *pos == before => group.push(entry),
            _ => plan.push((before, vec![entry])),
        }
    }
    plan
}

const PLAYLIST_WRITE_CHUNK: usize = 50;
const PLAYLIST_MOVE_CHUNK: usize = 20;
const PLAYLIST_SNAPSHOT_PAGE: u32 = 100;

fn chunked<T>(items: &[T], n: usize) -> std::slice::Chunks<'_, T> {
    items.chunks(n)
}

/// Sends chunks in order and stops at the first failure. Returns how many
/// items landed, and the failure if there was one.
async fn run_chunks<'a, T, F, Fut>(
    chunks: impl IntoIterator<Item = &'a [T]>,
    mut send: F,
) -> (usize, Option<SoneError>)
where
    T: 'a,
    F: FnMut(&'a [T]) -> Fut,
    Fut: std::future::Future<Output = Result<(), SoneError>>,
{
    let mut landed = 0;
    for chunk in chunks {
        if let Err(e) = send(chunk).await {
            return (landed, Some(e));
        }
        landed += chunk.len();
    }
    (landed, None)
}

/// One raw playlist entry, in custom order. Every entry the API lists gets a
/// slot, even one it sent without an item, so positions stay true.
#[derive(Debug, Clone, Default)]
struct PlaylistSlot {
    item_id: Option<String>,
    date_added: Option<String>,
}

struct PlaylistSlotsPage {
    slots: Vec<PlaylistSlot>,
    total: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlaylistItemsResponse {
    items: Vec<Value>,
    total_number_of_items: u32,
    #[serde(default)]
    offset: u32,
    #[serde(default)]
    limit: u32,
}

fn playlist_slots(items: &[Value]) -> Vec<PlaylistSlot> {
    items
        .iter()
        .map(|entry| {
            let field = |name: &str| {
                entry
                    .get("item")
                    .and_then(|item| item.get(name))
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
            };
            PlaylistSlot {
                item_id: field("itemUuid"),
                date_added: field("dateAdded"),
            }
        })
        .collect()
}

/// The playlist calls bulk remove/restore needs, so the flow can be tested
/// without HTTP.
trait PlaylistItemsApi {
    /// One page of the playlist in its custom order.
    async fn page(&self, offset: u32, limit: u32) -> Result<PlaylistSlotsPage, SoneError>;
    async fn delete(&self, entries: &[PlaylistEntryRef]) -> Result<(), SoneError>;
    async fn insert(
        &self,
        items: &[RemovedEntry],
        position_before: Option<&str>,
    ) -> Result<(), SoneError>;
    async fn move_items(
        &self,
        entries: &[PlaylistEntryRef],
        position_before: Option<&str>,
    ) -> Result<(), SoneError>;
}

/// Pages the custom order from the start; `more` sees each page and says
/// whether another is needed.
async fn fetch_custom_order<A: PlaylistItemsApi>(
    api: &A,
    mut more: impl FnMut(&[PlaylistSlot]) -> bool,
) -> Result<Vec<PlaylistSlot>, SoneError> {
    let mut slots: Vec<PlaylistSlot> = Vec::new();
    loop {
        let page = api.page(slots.len() as u32, PLAYLIST_SNAPSHOT_PAGE).await?;
        let fetched = page.slots.len();
        let wants_more = more(&page.slots);
        slots.extend(page.slots);
        if !wants_more || fetched == 0 || slots.len() as u32 >= page.total {
            return Ok(slots);
        }
    }
}

async fn remove_entries_via<A: PlaylistItemsApi>(
    api: &A,
    entries: &[PlaylistEntryRef],
) -> RemoveOutcome {
    let mut seen = std::collections::HashSet::new();
    let mut entries: Vec<PlaylistEntryRef> = entries
        .iter()
        .filter(|e| seen.insert(e.item_id.clone()))
        .cloned()
        .collect();

    let mut skipped = 0;
    let mut unresolved: std::collections::HashSet<String> = entries
        .iter()
        .filter(|e| e.index.is_none())
        .map(|e| e.item_id.clone())
        .collect();
    if !unresolved.is_empty() {
        // One snapshot before any DELETE: removing first would shift indices.
        let snapshot = fetch_custom_order(api, |page| {
            for slot in page {
                if let Some(id) = &slot.item_id {
                    unresolved.remove(id);
                }
            }
            !unresolved.is_empty()
        })
        .await;
        let snapshot = match snapshot {
            Ok(s) => s,
            Err(e) => {
                return RemoveOutcome {
                    removed: Vec::new(),
                    skipped: 0,
                    error: Some(e),
                }
            }
        };
        let positions: std::collections::HashMap<&str, (u32, Option<&String>)> = snapshot
            .iter()
            .enumerate()
            .filter_map(|(i, slot)| {
                slot.item_id
                    .as_deref()
                    .map(|id| (id, (i as u32, slot.date_added.as_ref())))
            })
            .collect();
        let before = entries.len();
        entries.retain_mut(|e| {
            if e.index.is_some() {
                return true;
            }
            let Some((index, date_added)) = positions.get(e.item_id.as_str()) else {
                return false;
            };
            e.index = Some(*index);
            if e.added_at.is_none() {
                e.added_at = date_added.cloned();
            }
            true
        });
        skipped = before - entries.len();
    }

    let (landed, error) = run_chunks(chunked(&entries, PLAYLIST_WRITE_CHUNK), |chunk| {
        api.delete(chunk)
    })
    .await;
    let removed = entries[..landed]
        .iter()
        .map(|e| RemovedEntry {
            track_id: e.track_id,
            item_type: e.item_type.clone(),
            added_at: e.added_at.clone(),
            index: e.index.unwrap_or_default(),
        })
        .collect();
    RemoveOutcome {
        removed,
        skipped,
        error,
    }
}

async fn restore_entries_via<A: PlaylistItemsApi>(
    api: &A,
    removed: &[RemovedEntry],
) -> RestoreOutcome {
    let Some(max_index) = removed.iter().map(|e| e.index).max() else {
        return RestoreOutcome {
            restored: 0,
            error: None,
        };
    };
    let needed = max_index as usize + 1;
    let mut fetched = 0;
    let current = match fetch_custom_order(api, |page| {
        fetched += page.len();
        fetched < needed
    })
    .await
    {
        Ok(c) => c,
        Err(e) => {
            return RestoreOutcome {
                restored: 0,
                error: Some(e),
            }
        }
    };
    let current_ids: Vec<Option<String>> = current.into_iter().map(|s| s.item_id).collect();

    let mut restored = 0;
    for (position_before, group) in plan_restore(removed, &current_ids) {
        let before = position_before.as_deref();
        let (landed, error) = run_chunks(chunked(&group, PLAYLIST_WRITE_CHUNK), |chunk| {
            api.insert(chunk, before)
        })
        .await;
        restored += landed;
        if error.is_some() {
            return RestoreOutcome { restored, error };
        }
    }
    RestoreOutcome {
        restored,
        error: None,
    }
}

async fn move_entries_via<A: PlaylistItemsApi>(api: &A, steps: &[PlaylistMoveStep]) -> MoveOutcome {
    let target_is_moved = steps.iter().any(|step| {
        step.position_before
            .as_deref()
            .is_some_and(|before| step.entries.iter().any(|e| e.item_id == before))
    });
    if target_is_moved {
        return MoveOutcome {
            moved: 0,
            error: Some(SoneError::Parse(
                "move target is one of the moved entries".into(),
            )),
        };
    }

    let mut seen = std::collections::HashSet::new();
    let mut moved = 0;
    for step in steps {
        let entries: Vec<PlaylistEntryRef> = step
            .entries
            .iter()
            .filter(|e| seen.insert(e.item_id.clone()))
            .cloned()
            .collect();
        let before = step.position_before.as_deref();
        let (landed, error) = run_chunks(chunked(&entries, PLAYLIST_MOVE_CHUNK), |chunk| {
            api.move_items(chunk, before)
        })
        .await;
        moved += landed;
        if error.is_some() {
            return MoveOutcome { moved, error };
        }
    }
    MoveOutcome { moved, error: None }
}

/// Takes the client lock per request, so playback isn't held up for the
/// length of a bulk edit.
struct PlaylistItemsClient<'a> {
    client: &'a tokio::sync::Mutex<TidalClient>,
    playlist_id: &'a str,
}

impl PlaylistItemsApi for PlaylistItemsClient<'_> {
    async fn page(&self, offset: u32, limit: u32) -> Result<PlaylistSlotsPage, SoneError> {
        self.client
            .lock()
            .await
            .get_playlist_slots_page(self.playlist_id, offset, limit)
            .await
    }

    async fn delete(&self, entries: &[PlaylistEntryRef]) -> Result<(), SoneError> {
        self.client
            .lock()
            .await
            .playlist_items_request(
                reqwest::Method::DELETE,
                self.playlist_id,
                &playlist_items_removal_body(entries),
            )
            .await
    }

    async fn insert(
        &self,
        items: &[RemovedEntry],
        position_before: Option<&str>,
    ) -> Result<(), SoneError> {
        self.client
            .lock()
            .await
            .playlist_items_request(
                reqwest::Method::POST,
                self.playlist_id,
                &playlist_items_insert_body(items, position_before),
            )
            .await
    }

    async fn move_items(
        &self,
        entries: &[PlaylistEntryRef],
        position_before: Option<&str>,
    ) -> Result<(), SoneError> {
        self.client
            .lock()
            .await
            .playlist_items_request(
                reqwest::Method::PATCH,
                self.playlist_id,
                &playlist_items_move_body(entries, position_before),
            )
            .await
    }
}

/// Removes many entries, DELETE-ing 50 at a time and stopping at the first
/// failed chunk; `removed` lists only what landed.
pub async fn remove_playlist_entries(
    client: &tokio::sync::Mutex<TidalClient>,
    playlist_id: &str,
    entries: &[PlaylistEntryRef],
) -> RemoveOutcome {
    let api = PlaylistItemsClient {
        client,
        playlist_id,
    };
    remove_entries_via(&api, entries).await
}

/// Puts removed entries back at their original custom-order positions.
pub async fn restore_playlist_entries(
    client: &tokio::sync::Mutex<TidalClient>,
    playlist_id: &str,
    removed: &[RemovedEntry],
) -> RestoreOutcome {
    let api = PlaylistItemsClient {
        client,
        playlist_id,
    };
    restore_entries_via(&api, removed).await
}

/// Moves entries step by step, PATCH-ing 20 at a time and stopping at the
/// first failed chunk; `moved` counts only what landed.
pub async fn move_playlist_entries(
    client: &tokio::sync::Mutex<TidalClient>,
    playlist_id: &str,
    steps: &[PlaylistMoveStep],
) -> MoveOutcome {
    let api = PlaylistItemsClient {
        client,
        playlist_id,
    };
    move_entries_via(&api, steps).await
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TidalAlbumDetail {
    pub id: u64,
    pub title: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub vibrant_color: Option<String>,
    #[serde(default)]
    pub video_cover: Option<String>,
    #[serde(default)]
    pub artist: Option<TidalArtist>,
    /// v2 API returns "artists" (plural array) instead of "artist" (singular)
    #[serde(default)]
    pub artists: Option<Vec<TidalArtist>>,
    #[serde(default)]
    pub number_of_tracks: Option<u32>,
    #[serde(default)]
    pub number_of_videos: Option<u32>,
    #[serde(default)]
    pub number_of_volumes: Option<u32>,
    #[serde(default)]
    pub duration: Option<u32>,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub upc: Option<String>,
    /// "ALBUM" | "EP" | "SINGLE"
    #[serde(default, rename = "type")]
    pub album_type: Option<String>,
    #[serde(default)]
    pub copyright: Option<String>,
    #[serde(default)]
    pub explicit: Option<bool>,
    #[serde(default)]
    pub ai: Option<bool>,
    #[serde(default)]
    pub popularity: Option<u32>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub audio_quality: Option<String>,
    #[serde(default)]
    pub stream_ready: Option<bool>,
    #[serde(default)]
    pub allow_streaming: Option<bool>,
    #[serde(default)]
    pub stream_start_date: Option<String>,
    #[serde(default)]
    pub audio_modes: Option<Vec<String>>,
    #[serde(default)]
    pub media_metadata: Option<MediaMetadata>,
}

impl TidalAlbumDetail {
    /// Backfill `artist` from `artists[0]` if `artist` is None (v2 API uses plural `artists`)
    pub fn backfill_artist(&mut self) {
        if self.artist.is_none() {
            if let Some(ref artists) = self.artists {
                if let Some(first) = artists.first() {
                    self.artist = Some(first.clone());
                }
            }
        }
    }
}

// ==================== Album Page types ====================

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AlbumPageResponse {
    pub album: TidalAlbumDetail,
    pub tracks: Vec<TidalTrack>,
    pub total_tracks: u32,
    pub vibrant_color: Option<String>,
    pub video_cover: Option<String>,
    pub copyright: Option<String>,
    pub credits: Vec<TidalCredit>,
    pub review: Option<TidalReview>,
    pub sections: Vec<AlbumPageSection>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TidalReview {
    pub source: Option<String>,
    pub text: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AlbumPageSection {
    pub title: String,
    #[serde(rename(deserialize = "type", serialize = "sectionType"))]
    pub section_type: String,
    pub items: Vec<Value>,
    pub api_path: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PaginatedTracks {
    pub items: Vec<TidalTrack>,
    pub total_number_of_items: u32,
    pub offset: u32,
    pub limit: u32,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AllFavoriteIds {
    pub tracks: Vec<u64>,
    pub albums: Vec<u64>,
    pub artists: Vec<u64>,
    pub playlists: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PaginatedResponse<T> {
    pub items: Vec<T>,
    pub total_number_of_items: u32,
    pub offset: u32,
    pub limit: u32,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TidalArtist {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub picture: Option<String>,
    #[serde(default)]
    pub artwork_id: Option<String>,
    #[serde(default)]
    pub selected_album_cover_fallback: Option<String>,
    /// "MAIN" | "FEATURED" — present on embedded artist refs in tracks/albums
    #[serde(default, rename = "type")]
    pub artist_type: Option<String>,
    #[serde(default)]
    pub handle: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TidalAlbum {
    pub id: u64,
    pub title: String,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub vibrant_color: Option<String>,
    #[serde(default)]
    pub video_cover: Option<String>,
    #[serde(default)]
    pub release_date: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TidalPlaylistCreator {
    pub id: Option<u64>,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TidalPlaylistRaw {
    pub uuid: String,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub square_image: Option<String>,
    #[serde(default)]
    pub number_of_tracks: Option<u32>,
    #[serde(default)]
    pub number_of_videos: Option<u32>,
    #[serde(default)]
    pub creator: Option<TidalPlaylistCreator>,
    /// "USER" | "EDITORIAL" | "ARTIST"
    #[serde(default, rename = "type")]
    pub playlist_type: Option<String>,
    #[serde(default)]
    pub duration: Option<u32>,
    #[serde(default)]
    pub popularity: Option<u32>,
    #[serde(default)]
    pub public_playlist: Option<bool>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub created: Option<String>,
    #[serde(default)]
    pub last_updated: Option<String>,
    #[serde(default)]
    pub last_item_added_at: Option<String>,
}

/// OpenAPI v2 playlist response envelope
#[derive(Debug, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OpenApiPlaylistResponse {
    pub data: OpenApiPlaylistData,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OpenApiPlaylistData {
    pub id: String,
    #[serde(rename = "type")]
    pub data_type: String,
    pub attributes: OpenApiPlaylistAttributes,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OpenApiPlaylistAttributes {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub access_type: Option<String>,
    #[serde(default)]
    pub playlist_type: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub last_modified_at: Option<String>,
}

impl From<OpenApiPlaylistResponse> for TidalPlaylist {
    fn from(resp: OpenApiPlaylistResponse) -> Self {
        let d = resp.data;
        let a = d.attributes;
        TidalPlaylist {
            uuid: d.id,
            title: a.name,
            description: a.description,
            image: None,
            number_of_tracks: Some(0),
            number_of_videos: Some(0),
            creator: None,
            playlist_type: a.playlist_type,
            duration: Some(0),
            last_updated: a.last_modified_at,
            access_type: a.access_type,
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TidalPlaylist {
    pub uuid: String,
    pub title: String,
    pub description: Option<String>,
    pub image: Option<String>,
    pub number_of_tracks: Option<u32>,
    pub number_of_videos: Option<u32>,
    pub creator: Option<TidalPlaylistCreator>,
    /// "USER" | "EDITORIAL" | "ARTIST"
    #[serde(default)]
    pub playlist_type: Option<String>,
    #[serde(default)]
    pub duration: Option<u32>,
    #[serde(default)]
    pub last_updated: Option<String>,
    #[serde(default)]
    pub access_type: Option<String>,
}

impl From<TidalPlaylistRaw> for TidalPlaylist {
    fn from(raw: TidalPlaylistRaw) -> Self {
        TidalPlaylist {
            uuid: raw.uuid,
            title: raw.title,
            description: raw.description,
            // Prefer squareImage, fallback to image
            image: raw.square_image.or(raw.image),
            number_of_tracks: raw.number_of_tracks,
            number_of_videos: raw.number_of_videos,
            creator: raw.creator,
            playlist_type: raw.playlist_type,
            duration: raw.duration,
            last_updated: raw.last_updated,
            access_type: raw.public_playlist.map(|p| {
                if p { "PUBLIC".to_string() } else { "UNLISTED".to_string() }
            }),
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TidalLyrics {
    #[serde(default)]
    pub track_id: Option<u64>,
    #[serde(default)]
    pub lyrics_provider: Option<String>,
    #[serde(default)]
    pub provider_commontrack_id: Option<String>,
    #[serde(default)]
    pub provider_lyrics_id: Option<String>,
    #[serde(default)]
    pub lyrics: Option<String>,
    #[serde(default)]
    pub subtitles: Option<String>,
    #[serde(default)]
    pub is_right_to_left: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct TidalContributor {
    pub name: String,
    #[serde(default)]
    pub id: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct TidalCredit {
    #[serde(rename(deserialize = "type", serialize = "creditType"))]
    pub credit_type: String,
    #[serde(default)]
    pub contributors: Vec<TidalContributor>,
}

#[derive(Debug, Default, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct StreamInfo {
    pub url: String,
    #[serde(default)]
    pub codec: Option<String>,
    #[serde(default)]
    pub bit_depth: Option<u32>,
    #[serde(default)]
    pub sample_rate: Option<u32>,
    #[serde(default)]
    pub audio_quality: Option<String>,
    /// "STEREO" | "DOLBY_ATMOS"
    #[serde(default)]
    pub audio_mode: Option<String>,
    /// "FULL" | "PREVIEW"
    #[serde(default)]
    pub asset_presentation: Option<String>,
    /// Why a preview was served, e.g. "FULL_REQUIRES_SUBSCRIPTION".
    #[serde(default)]
    pub preview_reason: Option<String>,
    /// Raw MPD/DASH manifest XML when the stream is DASH.
    /// `None` for BTS (single-URL) streams.
    #[serde(default)]
    pub manifest: Option<String>,
    /// "application/dash+xml" | "application/vnd.tidal.bts"
    #[serde(default)]
    pub manifest_mime_type: Option<String>,
    #[serde(default)]
    pub manifest_hash: Option<String>,
    #[serde(default)]
    pub track_id: Option<u64>,
    #[serde(default)]
    pub album_replay_gain: Option<f64>,
    #[serde(default)]
    pub album_peak_amplitude: Option<f64>,
    #[serde(default)]
    pub track_replay_gain: Option<f64>,
    #[serde(default)]
    pub track_peak_amplitude: Option<f64>,
    #[serde(default)]
    pub channels: Option<u32>,
    /// "int" | "float"
    #[serde(default)]
    pub sample_type: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct VideoStreamInfo {
    pub url: String,
    pub video_quality: String,
    pub manifest_mime_type: String,
    pub video_id: u64,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TidalVideo {
    pub id: u64,
    pub title: String,
    #[serde(default)]
    pub duration: Option<u32>,
    #[serde(default)]
    pub image_id: Option<String>,
    #[serde(default)]
    pub vibrant_color: Option<String>,
    #[serde(default)]
    pub quality: Option<String>,
    #[serde(default, rename = "type")]
    pub video_type: Option<String>,
    #[serde(default)]
    pub explicit: Option<bool>,
    #[serde(default)]
    pub ads_pre_paywall_only: Option<bool>,
    #[serde(default)]
    pub artist: Option<TidalArtist>,
    #[serde(default)]
    pub artists: Option<Vec<TidalArtist>>,
}

// ==================== Feed (activity notifications) ====================

/// Which entity a feed activity carries. The payload key in
/// `followableActivity` is the real discriminant; this is its typed form.
///
/// `rename_all` must live on the enum — a struct-level `rename_all` does not
/// rename enum variants, and the wire contract is lowercase.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FeedItemKind {
    Mix,
    Album,
    Unknown,
}

/// One flattened feed row. `item` is the raw payload, passed through untouched
/// so the frontend's existing item helpers can render and play it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedItem {
    pub kind: FeedItemKind,
    pub activity_type: String,
    pub occurred_at: String,
    pub seen: bool,
    pub item: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedResponse {
    pub items: Vec<FeedItem>,
    pub unseen_count: u32,
}

#[derive(Debug, Deserialize)]
struct FeedActivitiesEnvelope {
    #[serde(default)]
    activities: Vec<FeedActivityEntry>,
    #[serde(default)]
    stats: Option<FeedStats>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FeedStats {
    #[serde(default)]
    total_not_seen_activities: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FeedActivityEntry {
    #[serde(default)]
    followable_activity: Option<serde_json::Value>,
    #[serde(default)]
    seen: bool,
}

/// Keys inside `followableActivity` that are metadata, not the payload.
const FEED_META_KEYS: [&str; 2] = ["activityType", "occurredAt"];

/// Flatten one `followableActivity` object into a `FeedItem`.
///
/// The object holds exactly one payload, keyed by content type
/// (`historyMix`, `album`, …). Returns `None` when no payload object is
/// present at all — such an entry has nothing to render.
pub fn flatten_feed_activity(seen: bool, activity: &serde_json::Value) -> Option<FeedItem> {
    let obj = activity.as_object()?;

    let activity_type = obj
        .get("activityType")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let occurred_at = obj
        .get("occurredAt")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();

    let (key, payload) = obj
        .iter()
        .find(|(k, v)| !FEED_META_KEYS.contains(&k.as_str()) && v.is_object())?;

    let kind = match key.as_str() {
        "historyMix" => FeedItemKind::Mix,
        "album" => FeedItemKind::Album,
        other => {
            log::warn!(
                "[feed] unrecognized payload key '{}' (activityType={})",
                other,
                activity_type
            );
            FeedItemKind::Unknown
        }
    };

    Some(FeedItem {
        kind,
        activity_type,
        occurred_at,
        seen,
        item: payload.clone(),
    })
}

/// Parse a feed response body into flattened rows.
pub fn parse_feed_body(body: &str) -> Result<FeedResponse, serde_json::Error> {
    let envelope: FeedActivitiesEnvelope = serde_json::from_str(body)?;

    let items: Vec<FeedItem> = envelope
        .activities
        .iter()
        .filter_map(|entry| {
            entry
                .followable_activity
                .as_ref()
                .and_then(|a| flatten_feed_activity(entry.seen, a))
        })
        .collect();

    let unseen_count = envelope
        .stats
        .as_ref()
        .map(|s| s.total_not_seen_activities)
        .unwrap_or(0);

    Ok(FeedResponse {
        items,
        unseen_count,
    })
}

// ==================== v2 Home Feed MIX types ====================
// These structs document the v2 MIX shape. Not yet consumed by backend code
// (home feed items pass through as raw Value), but available for future typed parsing.

#[allow(dead_code)]
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct MixTextInfo {
    #[serde(default)]
    pub color: Option<String>,
    pub text: String,
}

#[allow(dead_code)]
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MixImage {
    #[serde(default)]
    pub size: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    pub url: String,
}

#[allow(dead_code)]
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MixImageRef {
    #[serde(default)]
    pub image_uuid: Option<String>,
    #[serde(default)]
    pub vibrant_color: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MixArtistRef {
    #[serde(default)]
    pub artist_id: Option<u64>,
    #[serde(default)]
    pub artist_name: Option<String>,
    #[serde(default)]
    pub artist_image: Option<MixImageRef>,
}

#[allow(dead_code)]
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MixTrackRef {
    #[serde(default)]
    pub track_id: Option<u64>,
    #[serde(default)]
    pub track_title: Option<String>,
    #[serde(default)]
    pub track_group: Option<String>,
    #[serde(default)]
    pub track_image: Option<MixImageRef>,
}

/// v2 home feed MIX entity — completely unique shape from other Tidal entities.
/// Returned in home/feed sections with type "MIX".
#[allow(dead_code)]
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TidalMix {
    pub id: String,
    /// "TRACK_MIX" | "ARTIST_MIX" | "HISTORY_ALLTIME_MIX" | "HISTORY_MONTHLY_MIX" | "HISTORY_YEARLY_MIX"
    #[serde(default, rename = "type")]
    pub mix_type: Option<String>,
    #[serde(default)]
    pub title_text_info: Option<MixTextInfo>,
    #[serde(default)]
    pub subtitle_text_info: Option<MixTextInfo>,
    #[serde(default)]
    pub short_subtitle_text_info: Option<MixTextInfo>,
    #[serde(default)]
    pub description: Option<MixTextInfo>,
    #[serde(default)]
    pub mix_images: Option<Vec<MixImage>>,
    #[serde(default)]
    pub detail_mix_images: Option<Vec<MixImage>>,
    #[serde(default)]
    pub artist: Option<MixArtistRef>,
    #[serde(default)]
    pub track: Option<MixTrackRef>,
    #[serde(default)]
    pub content_behavior: Option<String>,
    #[serde(default)]
    pub country_code: Option<String>,
    #[serde(default)]
    pub is_stable_id: Option<bool>,
    #[serde(default)]
    pub sort_type: Option<String>,
    #[serde(default)]
    pub updated: Option<u64>,
    #[serde(default)]
    pub artifact_id_type: Option<String>,
}

// ==================== v2 Favorite Mixes types ====================

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct FavoriteMixImageUrl {
    pub url: String,
}

/// Shape returned by /v2/favorites/mixes — different from the home feed MIX entity.
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TidalFavoriteMix {
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub sub_title: Option<String>,
    #[serde(default)]
    pub mix_type: Option<String>,
    #[serde(default)]
    pub images: Option<FavoriteMixImages>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "UPPERCASE")]
pub struct FavoriteMixImages {
    #[serde(default)]
    pub small: Option<FavoriteMixImageUrl>,
    #[serde(default)]
    pub medium: Option<FavoriteMixImageUrl>,
    #[serde(default)]
    pub large: Option<FavoriteMixImageUrl>,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TidalSearchResults {
    pub artists: Vec<TidalArtist>,
    pub albums: Vec<TidalAlbumDetail>,
    pub tracks: Vec<TidalTrack>,
    pub playlists: Vec<TidalPlaylist>,
    #[serde(default)]
    pub videos: Vec<TidalVideo>,
    #[serde(default)]
    pub top_hit_type: Option<String>,
    /// Ordered top hits from the v2 search API (mixed entity types, ranked by relevance)
    #[serde(default)]
    pub top_hits: Vec<DirectHitItem>,
}

// ==================== Suggestions / Mini-search ====================

/// A single direct hit from the v2 /suggestions/ endpoint.
/// Each hit is a typed entity (artist, album, track, playlist) rendered in API order.
#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DirectHitItem {
    pub hit_type: String, // "ARTISTS", "ALBUMS", "TRACKS", "PLAYLISTS"
    // Common
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artwork_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_album_cover_fallback: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    // For tracks/albums: artist info
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist_name: Option<String>,
    // For tracks: album info
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_cover: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number_of_tracks: Option<u32>,
    /// ALBUMS hits only; TRACKS hits carry it on `track`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ai: Option<bool>,
    /// The complete track entity for TRACKS hits. The payload is a full track —
    /// `artists[]`, `explicit`, `album.vibrantColor`, `mediaMetadata`, `mixes` —
    /// so carry it whole rather than re-projecting it onto the flat fields above
    /// and losing everything they have no room for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track: Option<TidalTrack>,
    /// The complete video entity for VIDEOS hits, for the same reason as `track`:
    /// the flat fields cannot express `explicit` or more than one artist.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video: Option<TidalVideo>,
}

impl DirectHitItem {
    /// Parse a JSON item with { "type": "ARTISTS"|"ALBUMS"|..., "value": {...} } into a DirectHitItem.
    /// Returns None if the type is unrecognized or value is missing.
    pub fn from_typed_value(item: &serde_json::Value) -> Option<Self> {
        let hit_type = item
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let val = item.get("value")?;

        match hit_type.as_str() {
            "ARTISTS" => Some(DirectHitItem {
                hit_type,
                id: val.get("id").and_then(|v| v.as_u64()),
                uuid: None,
                name: val.get("name").and_then(|v| v.as_str()).map(String::from),
                title: None,
                picture: val
                    .get("picture")
                    .and_then(|v| v.as_str())
                    .map(String::from),
                artwork_id: val
                    .get("artworkId")
                    .and_then(|v| v.as_str())
                    .map(String::from),
                selected_album_cover_fallback: val
                    .get("selectedAlbumCoverFallback")
                    .and_then(|v| v.as_str())
                    .map(String::from),
                cover: None,
                image: None,
                artist_name: None,
                album_id: None,
                album_title: None,
                album_cover: None,
                duration: None,
                number_of_tracks: None,
                ai: None,
                track: None,
                video: None,
            }),
            "ALBUMS" => {
                let artist_name = val
                    .get("artists")
                    .and_then(|a| a.as_array())
                    .and_then(|arr| arr.first())
                    .and_then(|a| a.get("name").and_then(|v| v.as_str()))
                    .or_else(|| {
                        val.get("artist")
                            .and_then(|a| a.get("name").and_then(|v| v.as_str()))
                    })
                    .map(String::from);
                Some(DirectHitItem {
                    hit_type,
                    id: val.get("id").and_then(|v| v.as_u64()),
                    uuid: None,
                    name: None,
                    title: val.get("title").and_then(|v| v.as_str()).map(String::from),
                    picture: None,
                    artwork_id: None,
                    selected_album_cover_fallback: None,
                    cover: val.get("cover").and_then(|v| v.as_str()).map(String::from),
                    image: None,
                    artist_name,
                    album_id: None,
                    album_title: None,
                    album_cover: None,
                    duration: val
                        .get("duration")
                        .and_then(|v| v.as_u64())
                        .map(|d| d as u32),
                    number_of_tracks: val
                        .get("numberOfTracks")
                        .and_then(|v| v.as_u64())
                        .map(|n| n as u32),
                    ai: val.get("ai").and_then(|v| v.as_bool()),
                    track: None,
                    video: None,
                })
            }
            "TRACKS" => {
                let artist_name = val
                    .get("artists")
                    .and_then(|a| a.as_array())
                    .and_then(|arr| arr.first())
                    .and_then(|a| a.get("name").and_then(|v| v.as_str()))
                    .or_else(|| {
                        val.get("artist")
                            .and_then(|a| a.get("name").and_then(|v| v.as_str()))
                    })
                    .map(String::from);
                let album = val.get("album");
                // Deserialize the whole entity; the flat fields below stay as a
                // fallback for a payload too partial to satisfy TidalTrack.
                let track = serde_json::from_value::<TidalTrack>(val.clone())
                    .ok()
                    .map(|mut t| {
                        t.backfill_artist();
                        t
                    });
                Some(DirectHitItem {
                    hit_type,
                    id: val.get("id").and_then(|v| v.as_u64()),
                    uuid: None,
                    name: None,
                    title: val.get("title").and_then(|v| v.as_str()).map(String::from),
                    picture: None,
                    artwork_id: None,
                    selected_album_cover_fallback: None,
                    cover: None,
                    image: None,
                    artist_name,
                    album_id: album.and_then(|a| a.get("id").and_then(|v| v.as_u64())),
                    album_title: album
                        .and_then(|a| a.get("title").and_then(|v| v.as_str()))
                        .map(String::from),
                    album_cover: album
                        .and_then(|a| a.get("cover").and_then(|v| v.as_str()))
                        .map(String::from),
                    duration: val
                        .get("duration")
                        .and_then(|v| v.as_u64())
                        .map(|d| d as u32),
                    number_of_tracks: None,
                    ai: None,
                    track,
                    video: None,
                })
            }
            "VIDEOS" => {
                let artist_name = val
                    .get("artists")
                    .and_then(|a| a.as_array())
                    .and_then(|arr| arr.first())
                    .and_then(|a| a.get("name").and_then(|v| v.as_str()))
                    .or_else(|| {
                        val.get("artist")
                            .and_then(|a| a.get("name").and_then(|v| v.as_str()))
                    })
                    .map(String::from);
                // Deserialize the whole entity; the flat fields below stay as a
                // fallback for a payload too partial to satisfy TidalVideo.
                let video = serde_json::from_value::<TidalVideo>(val.clone()).ok();
                Some(DirectHitItem {
                    hit_type,
                    id: val.get("id").and_then(|v| v.as_u64()),
                    uuid: None,
                    name: None,
                    title: val.get("title").and_then(|v| v.as_str()).map(String::from),
                    picture: None,
                    artwork_id: None,
                    selected_album_cover_fallback: None,
                    cover: None,
                    // Videos carry a thumbnail UUID under `imageId`, not album cover.
                    image: val
                        .get("imageId")
                        .and_then(|v| v.as_str())
                        .map(String::from),
                    artist_name,
                    album_id: None,
                    album_title: None,
                    album_cover: None,
                    duration: val
                        .get("duration")
                        .and_then(|v| v.as_u64())
                        .map(|d| d as u32),
                    number_of_tracks: None,
                    ai: None,
                    track: None,
                    video,
                })
            }
            "PLAYLISTS" => Some(DirectHitItem {
                hit_type,
                id: None,
                uuid: val.get("uuid").and_then(|v| v.as_str()).map(String::from),
                name: None,
                title: val.get("title").and_then(|v| v.as_str()).map(String::from),
                picture: None,
                artwork_id: None,
                selected_album_cover_fallback: None,
                cover: None,
                image: val
                    .get("squareImage")
                    .and_then(|v| v.as_str())
                    .or_else(|| val.get("image").and_then(|v| v.as_str()))
                    .map(String::from),
                artist_name: None,
                album_id: None,
                album_title: None,
                album_cover: None,
                duration: None,
                number_of_tracks: val
                    .get("numberOfTracks")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as u32),
                ai: None,
                track: None,
                video: None,
            }),
            _ => None,
        }
    }

    /// Parse an array of typed value items into Vec<DirectHitItem>, preserving order.
    pub fn parse_array(arr: &[serde_json::Value]) -> Vec<Self> {
        arr.iter().filter_map(Self::from_typed_value).collect()
    }
}

/// A text suggestion item (history or autocomplete).
#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SuggestionTextItem {
    pub query: String,
    pub source: String, // "history" or "suggestion"
}

/// Full response from the suggestions endpoint, powering the mini-search dropdown.
#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SuggestionsResponse {
    pub text_suggestions: Vec<SuggestionTextItem>,
    pub direct_hits: Vec<DirectHitItem>,
}

// ==================== Home Page / Pages API ====================

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TidalArtistRole {
    pub category: String,
    pub category_id: i32,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TidalArtistDetail {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub picture: Option<String>,
    #[serde(default)]
    pub artwork_id: Option<String>,
    #[serde(default)]
    pub selected_album_cover_fallback: Option<String>,
    #[serde(default)]
    pub handle: Option<String>,
    #[serde(default)]
    pub user_id: Option<u64>,
    #[serde(default)]
    pub popularity: Option<u32>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub spotlighted: Option<bool>,
    #[serde(default)]
    pub artist_types: Option<Vec<String>>,
    #[serde(default)]
    pub artist_roles: Option<Vec<TidalArtistRole>>,
    #[serde(default)]
    pub mixes: Option<Value>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct HomePageSection {
    pub title: String,
    pub section_type: String,
    pub items: Value,
    #[serde(default)]
    pub has_more: bool,
    #[serde(default)]
    pub api_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<Value>,
    /// Identifies the row in every language, unlike `title`.
    #[serde(default)]
    pub module_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct HomeTab {
    pub name: String,
    /// Raw tab type from the API, e.g. "STATIC", "EDITORIAL", "UPLOADS".
    /// The feed slug is `tab_type.to_lowercase()`.
    pub tab_type: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct HomePageResponse {
    /// The page's own title; the home feed has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub tabs: Vec<HomeTab>,
    pub sections: Vec<HomePageSection>,
    pub cursor: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DeviceAuthResponse {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: Option<String>,
    pub expires_in: u64,
    pub interval: u64,
}

/// Reads a sign-in reply. These carry login tokens, and serde quotes the value
/// it rejects, so the error names a missing field or a position, never content.
fn parse_auth_reply<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, SoneError> {
    serde_json::from_str(body).map_err(|e| {
        let message = e.to_string();
        SoneError::Parse(if message.starts_with("missing field") {
            message
        } else {
            format!(
                "unexpected sign-in reply at line {} column {}",
                e.line(),
                e.column()
            )
        })
    })
}

/// Invoked with freshly refreshed tokens so the caller can persist them.
pub type TokenPersist = Arc<dyn Fn(&AuthTokens) + Send + Sync>;

pub struct TidalClient {
    /// The shared cell, not a client: when the proxy plan is blocked there is
    /// nothing to hand out, and that must stay unrepresentable here.
    http: crate::proxy_http::ProxiedHttp,
    pub tokens: Option<AuthTokens>,
    pub client_id: String,
    pub client_secret: String,
    /// The user's country code from their Tidal session (e.g. "US", "GB", "DE").
    /// Populated after authentication via get_session_info().
    pub country_code: String,
    pub locale: &'static str,
    token_persist: Option<TokenPersist>,
    gate: Arc<crate::rate_gate::RateGate>,
    browse: Arc<BrowseSlot>,
    /// Set on the throwaway clients pages use: they can't refresh a login.
    read_only: bool,
    rejected: bool,
}

/// Holds only what is given; the playlist keeps the rest as it is.
fn playlist_update_body(
    playlist_id: &str,
    title: Option<&str>,
    description: Option<&str>,
    access_type: Option<&str>,
) -> serde_json::Value {
    let attributes: serde_json::Map<_, _> = [
        ("name", title),
        ("description", description),
        ("accessType", access_type),
    ]
    .into_iter()
    .filter_map(|(key, value)| Some((key.to_string(), value?.into())))
    .collect();
    serde_json::json!({
        "data": { "id": playlist_id, "type": "playlists", "attributes": attributes }
    })
}

impl TidalClient {
    pub fn new(http: crate::proxy_http::ProxiedHttp) -> Self {
        Self {
            http,
            tokens: None,
            client_id: String::new(),
            client_secret: String::new(),
            country_code: "US".to_string(),
            locale: crate::language::DEFAULT_LOCALE,
            token_persist: None,
            gate: Arc::new(crate::rate_gate::RateGate::new()),
            browse: Arc::default(),
            read_only: false,
            rejected: false,
        }
    }

    /// A throwaway client for one page read. It never refreshes or saves a
    /// login; after a 401 it sends nothing more.
    pub fn read_only(
        http: crate::proxy_http::ProxiedHttp,
        gate: Arc<crate::rate_gate::RateGate>,
        session: &BrowseSession,
    ) -> Self {
        Self {
            tokens: Some(AuthTokens {
                access_token: session.access_token.clone(),
                refresh_token: String::new(),
                expires_in: 0,
                token_type: "Bearer".to_string(),
                user_id: Some(session.user_id),
            }),
            country_code: session.country_code.clone(),
            gate,
            read_only: true,
            ..Self::new(http)
        }
    }

    /// A read-only client got a 401, so its result can't be trusted: some page
    /// functions swallow the error.
    pub fn was_rejected(&self) -> bool {
        self.rejected
    }

    pub fn browse_slot(&self) -> Arc<BrowseSlot> {
        self.browse.clone()
    }

    /// A copy for slow uploads, so they don't hold the shared client's lock.
    /// Never refresh tokens on it: the shared client owns the refresh token.
    pub fn detached(&self) -> Self {
        Self {
            tokens: self.tokens.clone(),
            country_code: self.country_code.clone(),
            locale: self.locale,
            gate: Arc::clone(&self.gate),
            ..Self::new(self.http.clone())
        }
    }

    /// Register the hook that writes refreshed tokens to disk.
    pub fn set_token_persist(&mut self, persist: TokenPersist) {
        self.token_persist = Some(persist);
    }

    /// Every login starts here, so pages stop using the previous one until
    /// `get_session_info` confirms the new one.
    pub fn set_credentials(&mut self, client_id: &str, client_secret: &str) {
        self.browse.close();
        self.client_id = client_id.to_string();
        self.client_secret = client_secret.to_string();
    }

    /// Forget the account. Client credentials stay for the next login.
    pub fn end_session(&mut self) {
        self.browse.close();
        self.tokens = None;
        self.country_code = "US".to_string();
    }

    fn adopt_refreshed(&mut self, tokens: AuthTokens) {
        self.browse.renew(&tokens.access_token);
        // Persist immediately: the auto-refresh on 401 is the common path, and
        // without this the stored token stays stale forever.
        if let Some(persist) = &self.token_persist {
            persist(&tokens);
        }
        self.tokens = Some(tokens);
    }

    fn adopt_session(&mut self, user_id: u64, country: Option<String>) {
        let Some(country) = country.filter(|cc| !cc.is_empty()) else {
            return;
        };
        if let Some(tokens) = &self.tokens {
            self.browse.open(user_id, &tokens.access_token, &country);
        }
        self.country_code = country;
    }

    /// The one place a request this client makes is actually sent.
    ///
    /// Every request in this file goes through here, including the auth
    /// endpoints that bypass the rate gate, because the state it records is
    /// most needed exactly where the gate is not involved: a login that cannot
    /// reach the proxy is the failure a user has no way to diagnose and no
    /// screen to fix.
    ///
    /// A request that names a local song or album is refused here, unsent.
    ///
    /// Otherwise it only watches. `observe` hands the outcome straight back, so
    /// a request that failed through the proxy stays failed and is never retried
    /// without it — there is no unproxied second attempt to be had here or anywhere.
    async fn dispatch(
        &self,
        generation: crate::proxy_http::Generation,
        req: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, SoneError> {
        let (client, req) = req.build_split();
        let req = req?;
        if mentions_local_id(&req) {
            return Err(SoneError::LocalTrack);
        }
        let sent = self.http.observe_at(generation, client.execute(req).await);
        Ok(sent?)
    }

    /// Single egress point for API traffic. Consults the cooldown before
    /// sending and records a new one from any 429. Never sleeps — callers that
    /// want to wait must do so with the client mutex released.
    async fn send(
        &self,
        generation: crate::proxy_http::Generation,
        req: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, SoneError> {
        if let Some(secs) = self.gate.cooling_down() {
            return Err(rate_limited_error(secs));
        }
        let resp = self.dispatch(generation, req).await?;
        if resp.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            let secs = crate::rate_gate::retry_after_or_default(resp.headers());
            self.gate.trip(secs);
            // Report the gate's own view, not the raw header: `trip` clamps to
            // MAX_COOLDOWN_SECS, and a concurrent longer cooldown may already
            // be in force, so `.min(120)` here would under-report instead.
            let secs = self.gate.cooling_down().unwrap_or(secs);
            log::warn!("[send] rate limited, cooling down {}s", secs);
            return Err(rate_limited_error(secs));
        }
        Ok(resp)
    }

    /// Clone the gate out so callers can consult it WITHOUT holding the client
    /// mutex — mirrors the token_snapshot pattern in tidal_report.
    pub fn gate(&self) -> Arc<crate::rate_gate::RateGate> {
        self.gate.clone()
    }

    /// The shared cell, unmapped, for the tests that assert what it holds.
    ///
    /// `#[cfg(test)]` because it has no production callers and `pub` would not
    /// warn about that: artwork and the scrobble providers read
    /// `AppState::proxied_http` directly. Leaving a public accessor here is a
    /// second door onto the one cell, and a second door is how a consumer ends
    /// up holding a client the plan never sanctioned.
    #[cfg(test)]
    pub fn raw_client(&self) -> Result<reqwest::Client, crate::proxy::BlockReason> {
        self.http.client()
    }

    /// Same cell, mapped into the error type the API methods return — and the
    /// generation the client belongs to, because the caller will report what
    /// the request did and that report has to be about *this* client. Taking
    /// the two separately would reopen the window `observe_at` exists to close.
    fn client_at(&self) -> Result<(crate::proxy_http::Generation, reqwest::Client), SoneError> {
        let (generation, client) = self.http.client_at();
        let client = client.map_err(|e| SoneError::ProxyBlocked { reason: e.cause })?;
        Ok((generation, client))
    }

    pub async fn refresh_token(&mut self) -> Result<AuthTokens, SoneError> {
        if self.client_id.is_empty() {
            return Err(SoneError::NotConfigured("Client ID".into()));
        }

        let current_tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;
        let refresh_tok = current_tokens.refresh_token.clone();
        let old_user_id = current_tokens.user_id;

        // Build params — include client_secret only if available
        let mut form_params = vec![
            ("client_id", self.client_id.as_str()),
            ("refresh_token", refresh_tok.as_str()),
            ("grant_type", "refresh_token"),
            ("scope", "r_usr w_usr w_sub"),
        ];
        if !self.client_secret.is_empty() {
            form_params.push(("client_secret", self.client_secret.as_str()));
        }

        let (generation, client) = self.client_at()?;
        let request = client
            .post(format!("{}/token", TIDAL_AUTH_URL))
            .form(&form_params);
        let response = self.dispatch(generation, request).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        // Tidal's refresh response may not include refresh_token, so use a
        // permissive struct and fall back to the existing refresh token.
        #[derive(Deserialize)]
        struct RefreshResponse {
            access_token: String,
            #[serde(default)]
            refresh_token: Option<String>,
            expires_in: u64,
            token_type: String,
            #[serde(default)]
            user_id: Option<u64>,
        }

        let parsed = parse_auth_reply::<RefreshResponse>(&body)?;

        let new_tokens = AuthTokens {
            access_token: parsed.access_token,
            refresh_token: parsed.refresh_token.unwrap_or(refresh_tok),
            expires_in: parsed.expires_in,
            token_type: parsed.token_type,
            user_id: parsed.user_id.or(old_user_id),
        };

        self.adopt_refreshed(new_tokens.clone());
        Ok(new_tokens)
    }

    /// Perform an authenticated GET, check status, and deserialize the JSON body.
    /// Use for endpoints where the response maps directly to `T` with no post-processing.
    async fn api_get<T: serde::de::DeserializeOwned>(
        &mut self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T, SoneError> {
        let body = self.api_get_body(path, query).await?;
        serde_json::from_str(&body).map_err(|e| {
            SoneError::Parse(format!("{} - Body: {}", e, &body[..body.len().min(500)]))
        })
    }

    /// Perform an authenticated GET, check status, and return the raw body string.
    /// Use for endpoints that need custom post-processing after status validation.
    pub(crate) async fn api_get_body(
        &mut self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<String, SoneError> {
        let url = if path.starts_with("http") {
            path.to_string()
        } else {
            format!("{}{}", TIDAL_API_URL, path)
        };
        let response = self.authenticated_get(&url, query).await?;
        let resp_url = response.url().to_string();
        if url != resp_url && !resp_url.starts_with(&url) {
            log::warn!(
                "[api_get_body] possible redirect: requested={} responded={}",
                url,
                resp_url
            );
        }
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if !status.is_success() {
            let is_account_endpoint = url.contains("/users/") || url.contains("/sessions");
            if is_account_endpoint {
                log::error!(
                    "[api_get_body] {} -> status={} body=<redacted: account endpoint>",
                    url,
                    status,
                );
            } else {
                log::error!(
                    "[api_get_body] {} -> status={} body={}",
                    url,
                    status,
                    &body[..body.len().min(500)]
                );
            }
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }
        Ok(body)
    }

    /// Helper to perform an authenticated GET request with automatic token refresh on 401.
    async fn authenticated_get(
        &mut self,
        url: &str,
        query: &[(&str, &str)],
    ) -> Result<reqwest::Response, SoneError> {
        if self.rejected {
            return Err(SoneError::Api {
                status: 401,
                body: String::new(),
            });
        }

        // 1. Get current token (clone to avoid borrow)
        let access_token = self
            .tokens
            .as_ref()
            .ok_or(SoneError::NotAuthenticated)?
            .access_token
            .clone();

        // 2. Make first request
        let (generation, client) = self.client_at()?;
        let mut req = client
            .get(url)
            .header("Authorization", format!("Bearer {}", access_token));
        if url.contains("/v2/") {
            req = req.header("x-tidal-client-version", TIDAL_CLIENT_VERSION);
        }
        let response = self.send(generation, req.query(query)).await?;

        // 3. Check 401
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            let body = response.text().await.unwrap_or_default();
            if self.read_only {
                self.rejected = true;
                return Err(SoneError::Api { status: 401, body });
            }
            // A 401 carrying a playbackinfo sub-status is not auth expiry.
            // Refreshing costs a token round-trip, a settings rewrite and a
            // second GET, and the answer never changes.
            if is_playbackinfo_sub_status(&body) {
                log::warn!(
                    "[authenticated_get] {} -> 401 playbackinfo sub-status, not retrying: {}",
                    url,
                    body.chars().take(200).collect::<String>()
                );
                return Err(SoneError::Api { status: 401, body });
            }
            log::debug!("Got 401 from {}, attempting refresh...", url);
            // 4. Refresh token (requires &mut self)
            let new_tokens = self.refresh_token().await?;
            log::debug!("Refresh successful, retrying request...");

            // 5. Retry request
            let (generation, client) = self.client_at()?;
            let mut req = client.get(url).header(
                "Authorization",
                format!("Bearer {}", new_tokens.access_token),
            );
            if url.contains("/v2/") {
                req = req.header("x-tidal-client-version", TIDAL_CLIENT_VERSION);
            }
            return self.send(generation, req.query(query)).await;
        }

        Ok(response)
    }

    pub async fn start_device_auth(&self) -> Result<DeviceAuthResponse, SoneError> {
        if self.client_id.is_empty() {
            return Err(SoneError::NotConfigured("Client ID".into()));
        }

        let mut form_params = vec![
            ("client_id", self.client_id.as_str()),
            ("scope", "r_usr w_usr w_sub"),
        ];
        if !self.client_secret.is_empty() {
            form_params.push(("client_secret", self.client_secret.as_str()));
        }

        let (generation, client) = self.client_at()?;
        let request = client
            .post(format!("{}/device_authorization", TIDAL_AUTH_URL))
            .form(&form_params);
        let response = self.dispatch(generation, request).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            // Detect "not a Limited Input Device client" error and give a clear message
            if body.contains("not a Limited Input Device client")
                || body.contains("sub_status\":1002")
            {
                return Err(SoneError::Api {
                    status: status.as_u16(),
                    body: "This Client ID does not support the Device Code flow. \
                           It is likely a web player Client ID. \
                           Please use \"Token Import\" instead, or use a native app (Android/desktop) Client ID."
                        .to_string(),
                });
            }
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        parse_auth_reply::<DeviceAuthResponse>(&body)
    }

    pub async fn poll_device_token(
        &mut self,
        device_code: &str,
    ) -> Result<Option<AuthTokens>, SoneError> {
        if self.client_id.is_empty() {
            return Err(SoneError::NotConfigured("Client ID".into()));
        }

        let mut form_params = vec![
            ("client_id", self.client_id.as_str()),
            ("device_code", device_code),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("scope", "r_usr w_usr w_sub"),
        ];
        if !self.client_secret.is_empty() {
            form_params.push(("client_secret", self.client_secret.as_str()));
        }

        let (generation, client) = self.client_at()?;
        let request = client
            .post(format!("{}/token", TIDAL_AUTH_URL))
            .form(&form_params);
        let response = self.dispatch(generation, request).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        // 400 with "authorization_pending" or "slow_down" means user hasn't authorized yet
        if status.as_u16() == 400
            && (body.contains("authorization_pending") || body.contains("slow_down"))
        {
            return Ok(None); // Still waiting -- caller should retry
        }

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        let tokens = parse_auth_reply::<AuthTokens>(&body)?;

        self.tokens = Some(tokens.clone());
        Ok(Some(tokens))
    }

    pub async fn exchange_pkce_code(
        &mut self,
        code: &str,
        code_verifier: &str,
        redirect_uri: &str,
        client_unique_key: &str,
    ) -> Result<AuthTokens, SoneError> {
        if self.client_id.is_empty() {
            return Err(SoneError::NotConfigured("Client ID".into()));
        }

        let (generation, client) = self.client_at()?;
        let request = client
            .post(format!("{}/token", TIDAL_AUTH_URL))
            .form(&[
                ("code", code),
                ("client_id", self.client_id.as_str()),
                ("grant_type", "authorization_code"),
                ("redirect_uri", redirect_uri),
                ("scope", "r_usr+w_usr+w_sub"),
                ("code_verifier", code_verifier),
                ("client_unique_key", client_unique_key),
            ]);
        let response = self.dispatch(generation, request).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        let tokens = parse_auth_reply::<AuthTokens>(&body)?;

        self.tokens = Some(tokens.clone());
        Ok(tokens)
    }

    pub async fn get_user_profile(
        &mut self,
        user_id: u64,
    ) -> Result<(String, Option<String>), SoneError> {
        let cc = self.country_code.clone();
        let body = self
            .api_get_body(&format!("/users/{}", user_id), &[("countryCode", &cc)])
            .await?;

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct UserProfile {
            #[serde(default)]
            first_name: Option<String>,
            #[serde(default)]
            last_name: Option<String>,
            #[serde(default)]
            username: Option<String>,
            #[serde(default)]
            profile_name: Option<String>,
        }

        let data: UserProfile =
            serde_json::from_str(&body).map_err(|e| SoneError::Parse(e.to_string()))?;
        let username = data.username.clone();
        let name = data
            .profile_name
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| match (&data.first_name, &data.last_name) {
                (Some(f), Some(l)) if !f.is_empty() => Some(format!("{} {}", f, l)),
                (Some(f), _) if !f.is_empty() => Some(f.clone()),
                _ => None,
            })
            .unwrap_or_else(|| "TIDAL User".to_string());
        Ok((name, username))
    }

    pub async fn get_session_info(&mut self) -> Result<u64, SoneError> {
        let body = self.api_get_body("/sessions", &[]).await?;

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct SessionResponse {
            user_id: u64,
            #[serde(default)]
            country_code: Option<String>,
        }

        let data: SessionResponse =
            serde_json::from_str(&body).map_err(|e| SoneError::Parse(e.to_string()))?;

        self.adopt_session(data.user_id, data.country_code);
        Ok(data.user_id)
    }

    pub async fn get_user_playlists(
        &mut self,
        user_id: u64,
        offset: u32,
        limit: u32,
    ) -> Result<PaginatedResponse<TidalPlaylist>, SoneError> {
        let cc = self.country_code.clone();
        let limit_str = limit.to_string();
        let offset_str = offset.to_string();
        let body = self
            .api_get_body(
                &format!("/users/{}/playlists", user_id),
                &[
                    ("countryCode", &cc),
                    ("limit", &limit_str),
                    ("offset", &offset_str),
                ],
            )
            .await?;

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PlaylistResponse {
            items: Vec<TidalPlaylistRaw>,
            total_number_of_items: u32,
        }

        let data: PlaylistResponse = serde_json::from_str(&body)
            .map_err(|e| SoneError::Parse(format!("{} - Body: {}", e, body)))?;
        let playlists: Vec<TidalPlaylist> = data.items.into_iter().map(|p| p.into()).collect();
        Ok(PaginatedResponse {
            items: playlists,
            total_number_of_items: data.total_number_of_items,
            offset,
            limit,
        })
    }

    /// Fetch a flat list of ALL user playlists (v1 endpoint, ignores folder nesting).
    pub async fn get_all_playlists(
        &mut self,
        user_id: u64,
        offset: u32,
        limit: u32,
        order: &str,
        order_direction: &str,
    ) -> Result<PaginatedResponse<TidalPlaylist>, SoneError> {
        let cc = self.country_code.clone();
        let limit_str = limit.to_string();
        let offset_str = offset.to_string();
        let body = self
            .api_get_body(
                &format!("/users/{}/playlists", user_id),
                &[
                    ("offset", &offset_str),
                    ("limit", &limit_str),
                    ("order", order),
                    ("orderDirection", order_direction),
                    ("countryCode", &cc),
                    ("locale", "en_US"),
                    ("deviceType", "BROWSER"),
                ],
            )
            .await?;

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Resp {
            items: Vec<TidalPlaylistRaw>,
            total_number_of_items: u32,
        }

        let data: Resp = serde_json::from_str(&body)
            .map_err(|e| SoneError::Parse(format!("{} - Body: {}", e, &body[..body.len().min(500)])))?;
        let playlists: Vec<TidalPlaylist> = data.items.into_iter().map(|p| p.into()).collect();
        Ok(PaginatedResponse {
            items: playlists,
            total_number_of_items: data.total_number_of_items,
            offset,
            limit,
        })
    }

    pub async fn create_playlist(
        &self,
        title: &str,
        description: &str,
        access_type: &str,
    ) -> Result<TidalPlaylist, SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;

        let body = serde_json::json!({
            "data": {
                "type": "playlists",
                "attributes": {
                    "name": title,
                    "description": description,
                    "accessType": access_type
                }
            }
        });

        log::debug!(
            "[create_playlist]: url={}/playlists, body={}",
            TIDAL_OPENAPI_URL,
            body
        );

        let (generation, client) = self.client_at()?;
        let request = client
            .post(format!("{}/playlists", TIDAL_OPENAPI_URL))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[("countryCode", self.country_code.as_str())])
            .json(&body);
        let response = self.dispatch(generation, request).await?;

        let status = response.status();
        let body_text = response.text().await.unwrap_or_default();

        log::debug!(
            "[create_playlist]: status={}, response={}",
            status,
            &body_text[..body_text.len().min(500)]
        );

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body: body_text,
            });
        }

        let resp = serde_json::from_str::<OpenApiPlaylistResponse>(&body_text)
            .map_err(|e| SoneError::Parse(format!("{} - Body: {}", e, body_text)))?;

        Ok(resp.into())
    }

    pub async fn update_playlist(
        &mut self,
        playlist_id: &str,
        title: Option<&str>,
        description: Option<&str>,
        access_type: Option<&str>,
    ) -> Result<(), SoneError> {
        let body = playlist_update_body(playlist_id, title, description, access_type);
        match self.patch_playlist(playlist_id, &body).await {
            Err(SoneError::Api { status: 401, .. }) => {
                self.refresh_token().await?;
                self.patch_playlist(playlist_id, &body).await
            }
            result => result,
        }
    }

    async fn patch_playlist(
        &self,
        playlist_id: &str,
        body: &serde_json::Value,
    ) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;

        log::debug!(
            "[patch_playlist]: url={}/playlists/{}, body={}",
            TIDAL_OPENAPI_URL,
            playlist_id,
            body
        );

        let (generation, client) = self.client_at()?;
        let request = client
            .patch(format!("{}/playlists/{}", TIDAL_OPENAPI_URL, playlist_id))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .header("Content-Type", "application/vnd.api+json")
            .query(&[("countryCode", self.country_code.as_str())])
            .json(body);
        let response = self.dispatch(generation, request).await?;

        let status = response.status();
        let body_text = response.text().await.unwrap_or_default();

        log::debug!(
            "[patch_playlist]: status={}, response={}",
            status,
            body_text.chars().take(500).collect::<String>()
        );

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body: body_text,
            });
        }

        Ok(())
    }

    pub async fn add_track_to_playlist(
        &self,
        playlist_id: &str,
        track_id: u64,
    ) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;

        // First, get the playlist ETag which is required for modifications
        let (generation, client) = self.client_at()?;
        let req = client
            .get(format!("{}/playlists/{}", TIDAL_API_URL, playlist_id))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[("countryCode", self.country_code.as_str())]);
        let head_response = self.send(generation, req).await?;

        let etag = head_response
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("*")
            .to_string();

        // Add the track
        let (generation, client) = self.client_at()?;
        let req = client
            .post(format!("{}/playlists/{}/items", TIDAL_API_URL, playlist_id))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .header("If-None-Match", &etag)
            .query(&[("countryCode", self.country_code.as_str())])
            .form(&[
                ("trackIds", &track_id.to_string()),
                ("onDupes", &"FAIL".to_string()),
                ("onArtifactNotFound", &"FAIL".to_string()),
            ]);
        let response = self.send(generation, req).await?;

        let status = response.status();

        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(())
    }

    pub async fn remove_track_from_playlist(
        &self,
        playlist_id: &str,
        index: u32,
    ) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;

        // First, get the playlist ETag which is required for modifications
        let (generation, client) = self.client_at()?;
        let req = client
            .get(format!("{}/playlists/{}", TIDAL_API_URL, playlist_id))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[("countryCode", self.country_code.as_str())]);
        let head_response = self.send(generation, req).await?;

        let etag = head_response
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("*")
            .to_string();

        // Remove the track at the given index
        let (generation, client) = self.client_at()?;
        let req = client
            .delete(format!(
                "{}/playlists/{}/items/{}",
                TIDAL_API_URL, playlist_id, index
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .header("If-None-Match", &etag)
            .query(&[("countryCode", self.country_code.as_str())]);
        let response = self.send(generation, req).await?;

        let status = response.status();

        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(())
    }

    pub async fn remove_playlist_entry(
        &self,
        playlist_id: &str,
        entry: &PlaylistEntryRef,
    ) -> Result<(), SoneError> {
        self.playlist_items_request(
            reqwest::Method::DELETE,
            playlist_id,
            &playlist_item_removal_body(entry),
        )
        .await
    }

    async fn playlist_items_request(
        &self,
        method: reqwest::Method,
        playlist_id: &str,
        body: &Value,
    ) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;
        let (generation, client) = self.client_at()?;
        let req = client
            .request(
                method,
                format!(
                    "{}/playlists/{}/relationships/items",
                    TIDAL_OPENAPI_URL, playlist_id
                ),
            )
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .header("Content-Type", "application/vnd.api+json")
            .query(&[("countryCode", self.country_code.as_str())])
            .json(body);
        let response = self.send(generation, req).await?;

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }
        Ok(())
    }

    pub async fn delete_playlist(&self, playlist_id: &str) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;

        // First, get the playlist ETag which is required for modifications
        let (generation, client) = self.client_at()?;
        let req = client
            .get(format!("{}/playlists/{}", TIDAL_API_URL, playlist_id))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[("countryCode", self.country_code.as_str())]);
        let head_response = self.send(generation, req).await?;

        let etag = head_response
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("*")
            .to_string();

        // Delete the playlist
        let (generation, client) = self.client_at()?;
        let req = client
            .delete(format!("{}/playlists/{}", TIDAL_API_URL, playlist_id))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .header("If-None-Match", &etag)
            .query(&[("countryCode", self.country_code.as_str())]);
        let response = self.send(generation, req).await?;

        let status = response.status();

        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(())
    }

    pub async fn get_favorite_playlist_uuids(
        &self,
        user_id: u64,
    ) -> Result<Vec<String>, SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;
        let (generation, client) = self.client_at()?;
        let req = client
            .get(format!(
                "{}/users/{}/favorites/playlists",
                TIDAL_API_URL, user_id
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[
                ("countryCode", self.country_code.as_str()),
                ("limit", "2000"),
                ("offset", "0"),
            ]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        #[derive(Deserialize)]
        struct FavItem {
            item: TidalPlaylistRaw,
        }
        #[derive(Deserialize)]
        struct FavResponse {
            #[serde(default)]
            items: Vec<FavItem>,
        }

        let data = serde_json::from_str::<FavResponse>(&body)
            .map_err(|e| SoneError::Parse(e.to_string()))?;

        Ok(data.items.into_iter().map(|f| f.item.uuid).collect())
    }

    pub async fn get_favorite_playlists(
        &mut self,
        user_id: u64,
        offset: u32,
        limit: u32,
    ) -> Result<PaginatedResponse<TidalPlaylist>, SoneError> {
        let cc = self.country_code.clone();
        let limit_str = limit.to_string();
        let offset_str = offset.to_string();
        let body = self
            .api_get_body(
                &format!("/users/{}/favorites/playlists", user_id),
                &[
                    ("countryCode", &cc),
                    ("limit", &limit_str),
                    ("offset", &offset_str),
                ],
            )
            .await?;

        #[derive(Deserialize)]
        struct FavEntry {
            item: TidalPlaylistRaw,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct FavResponse {
            items: Vec<FavEntry>,
            total_number_of_items: u32,
        }

        let data: FavResponse = serde_json::from_str(&body)
            .map_err(|e| SoneError::Parse(format!("{} - Body: {}", e, body)))?;
        let playlists: Vec<TidalPlaylist> = data.items.into_iter().map(|e| e.item.into()).collect();
        Ok(PaginatedResponse {
            items: playlists,
            total_number_of_items: data.total_number_of_items,
            offset,
            limit,
        })
    }

    pub async fn get_playlist_tracks(
        &mut self,
        playlist_id: &str,
    ) -> Result<Vec<TidalTrack>, SoneError> {
        // `/items` (not `/tracks`) returns the real entries: tracks AND videos,
        // each wrapped as `{ "item": {...}, "type": "track" | "video" }`.
        let path = format!("/playlists/{}/items", playlist_id);

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct ItemsResponse {
            items: Vec<Value>,
            total_number_of_items: u32,
        }

        let mut all_tracks: Vec<TidalTrack> = Vec::new();
        let mut offset: u32 = 0;
        let page_size: u32 = 100;

        loop {
            let cc = self.country_code.clone();
            let offset_str = offset.to_string();
            let limit_str = page_size.to_string();
            let body = self
                .api_get_body(
                    &path,
                    &[
                        ("countryCode", &cc),
                        ("limit", &limit_str),
                        ("offset", &offset_str),
                    ],
                )
                .await?;

            let data: ItemsResponse = serde_json::from_str(&body)
                .map_err(|e| SoneError::Parse(format!("{} - Body: {}", e, body)))?;

            let fetched = data.items.len() as u32;
            let mut tracks = parse_playlist_items(data.items)?;
            all_tracks.append(&mut tracks);

            if fetched == 0 || all_tracks.len() as u32 >= data.total_number_of_items {
                break;
            }
            offset += fetched;
        }

        Ok(all_tracks)
    }

    pub async fn get_playlist_tracks_page(
        &mut self,
        playlist_id: &str,
        offset: u32,
        limit: u32,
        order: Option<&str>,
        order_direction: Option<&str>,
    ) -> Result<PaginatedTracks, SoneError> {
        let cc = self.country_code.clone();
        let limit_str = limit.to_string();
        let offset_str = offset.to_string();
        let mut params: Vec<(&str, &str)> = vec![
            ("countryCode", &cc),
            ("limit", &limit_str),
            ("offset", &offset_str),
        ];
        if let Some(o) = order {
            params.push(("order", o));
        }
        if let Some(od) = order_direction {
            params.push(("orderDirection", od));
        }
        // `/items` returns tracks AND videos, each wrapped as `{ item, type }`.
        let body = self
            .api_get_body(
                &format!("/playlists/{}/items", playlist_id),
                &params,
            )
            .await?;
        let data: PlaylistItemsResponse = serde_json::from_str(&body)
            .map_err(|e| SoneError::Parse(format!("{} - Body: {}", e, body)))?;
        let items = parse_playlist_items(data.items)?;
        Ok(PaginatedTracks {
            items,
            total_number_of_items: data.total_number_of_items,
            offset: data.offset,
            limit: data.limit,
        })
    }

    /// One page of raw entries in custom order, for position bookkeeping.
    async fn get_playlist_slots_page(
        &mut self,
        playlist_id: &str,
        offset: u32,
        limit: u32,
    ) -> Result<PlaylistSlotsPage, SoneError> {
        let cc = self.country_code.clone();
        let limit_str = limit.to_string();
        let offset_str = offset.to_string();
        let body = self
            .api_get_body(
                &format!("/playlists/{}/items", playlist_id),
                &[
                    ("countryCode", &cc),
                    ("limit", &limit_str),
                    ("offset", &offset_str),
                ],
            )
            .await?;
        let data: PlaylistItemsResponse = serde_json::from_str(&body)
            .map_err(|e| SoneError::Parse(format!("{} - Body: {}", e, body)))?;
        Ok(PlaylistSlotsPage {
            slots: playlist_slots(&data.items),
            total: data.total_number_of_items,
        })
    }

    /// Fetch playlist recommendations. The API wraps each track in `{ item, type }`.
    pub async fn get_playlist_recommendations(
        &mut self,
        playlist_id: &str,
        offset: u32,
        limit: u32,
    ) -> Result<PaginatedTracks, SoneError> {
        let cc = self.country_code.clone();
        let limit_str = limit.to_string();
        let offset_str = offset.to_string();
        let body = self
            .api_get_body(
                &format!("/playlists/{}/recommendations/items", playlist_id),
                &[
                    ("countryCode", &cc),
                    ("limit", &limit_str),
                    ("offset", &offset_str),
                    ("locale", "en_US"),
                    ("deviceType", "BROWSER"),
                ],
            )
            .await?;

        #[derive(Deserialize)]
        struct WrappedItem {
            item: TidalTrack,
        }

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct RecommendationsResponse {
            #[serde(default)]
            items: Vec<WrappedItem>,
            #[serde(default)]
            total_number_of_items: u32,
            #[serde(default)]
            offset: u32,
            #[serde(default)]
            limit: u32,
        }

        let data: RecommendationsResponse = serde_json::from_str(&body)
            .map_err(|e| SoneError::Parse(format!("{} - Body: {}", e, &body[..body.len().min(500)])))?;

        let mut tracks: Vec<TidalTrack> = data.items.into_iter().map(|w| w.item).collect();
        for t in &mut tracks {
            t.backfill_artist();
        }

        Ok(PaginatedTracks {
            items: tracks,
            total_number_of_items: data.total_number_of_items,
            offset: data.offset,
            limit: data.limit,
        })
    }

    pub async fn get_album_detail(&mut self, album_id: u64) -> Result<TidalAlbumDetail, SoneError> {
        let cc = self.country_code.clone();
        self.api_get(&format!("/albums/{}", album_id), &[("countryCode", &cc)])
            .await
    }

    pub async fn get_album_tracks(
        &mut self,
        album_id: u64,
        offset: u32,
        limit: u32,
    ) -> Result<PaginatedTracks, SoneError> {
        let cc = self.country_code.clone();
        let limit_str = limit.to_string();
        let offset_str = offset.to_string();
        let body = self
            .api_get_body(
                &format!("/albums/{}/tracks", album_id),
                &[
                    ("countryCode", &cc),
                    ("limit", &limit_str),
                    ("offset", &offset_str),
                ],
            )
            .await?;

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct AlbumTracksResponse {
            items: Vec<TidalTrack>,
            total_number_of_items: u32,
            #[serde(default)]
            offset: u32,
            #[serde(default)]
            limit: u32,
        }

        let mut data: AlbumTracksResponse = serde_json::from_str(&body)
            .map_err(|e| SoneError::Parse(format!("{} - Body: {}", e, body)))?;
        for t in &mut data.items {
            t.backfill_artist();
        }
        Ok(PaginatedTracks {
            items: data.items,
            total_number_of_items: data.total_number_of_items,
            offset: data.offset,
            limit: data.limit,
        })
    }

    pub async fn get_favorite_tracks(
        &mut self,
        user_id: u64,
        offset: u32,
        limit: u32,
        order: &str,
        order_direction: &str,
    ) -> Result<PaginatedTracks, SoneError> {
        let cc = self.country_code.clone();
        let limit_str = limit.to_string();
        let offset_str = offset.to_string();
        let body = self
            .api_get_body(
                &format!("/users/{}/favorites/tracks", user_id),
                &[
                    ("countryCode", &cc),
                    ("limit", &limit_str),
                    ("offset", &offset_str),
                    ("order", order),
                    ("orderDirection", order_direction),
                ],
            )
            .await?;

        #[derive(Deserialize)]
        struct FavoriteTrackItem {
            item: TidalTrack,
            created: String,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct FavoriteTracksResponse {
            items: Vec<FavoriteTrackItem>,
            total_number_of_items: u32,
            #[serde(default)]
            offset: u32,
            #[serde(default)]
            limit: u32,
        }

        let data: FavoriteTracksResponse = serde_json::from_str(&body)
            .map_err(|e| {
            // Up to 2000 tracks: too much for a log or an MCP client's chat.
            let start: String = body.chars().take(500).collect();
            SoneError::Parse(format!("{} - Body: {}", e, start))
        })?;
        Ok(PaginatedTracks {
            items: data
                .items
                .into_iter()
                .map(|f| {
                    let mut t = f.item;
                    t.backfill_artist();
                    t.date_added = Some(f.created);
                    t
                })
                .collect(),
            total_number_of_items: data.total_number_of_items,
            offset: data.offset,
            limit: data.limit,
        })
    }

    pub async fn is_track_favorited(&self, user_id: u64, track_id: u64) -> Result<bool, SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;
        let (generation, client) = self.client_at()?;
        let req = client
            .get(format!(
                "{}/users/{}/favorites/tracks",
                TIDAL_API_URL, user_id
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[
                ("countryCode", self.country_code.as_str()),
                ("limit", "2000"),
                ("offset", "0"),
                ("order", "DATE"),
                ("orderDirection", "DESC"),
            ]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        #[derive(Deserialize)]
        struct FavoriteTrackItem {
            #[serde(default)]
            id: Option<u64>,
            #[serde(default)]
            item: Option<TidalTrack>,
        }

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct FavoriteTracksResponse {
            #[serde(default)]
            items: Vec<FavoriteTrackItem>,
        }

        let data = serde_json::from_str::<FavoriteTracksResponse>(&body)
            .map_err(|e| SoneError::Parse(format!("{} - Body: {}", e, body)))?;

        Ok(data.items.iter().any(|entry| {
            entry.id == Some(track_id)
                || entry
                    .item
                    .as_ref()
                    .is_some_and(|track| track.id == track_id)
        }))
    }

    pub async fn get_favorite_track_ids(&self, user_id: u64) -> Result<Vec<u64>, SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;
        let (generation, client) = self.client_at()?;
        let req = client
            .get(format!(
                "{}/users/{}/favorites/tracks",
                TIDAL_API_URL, user_id
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[
                ("countryCode", self.country_code.as_str()),
                ("limit", "2000"),
                ("offset", "0"),
                ("order", "DATE"),
                ("orderDirection", "DESC"),
            ]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        #[derive(Deserialize)]
        struct FavItem {
            item: TidalTrack,
        }

        #[derive(Deserialize)]
        struct FavResponse {
            #[serde(default)]
            items: Vec<FavItem>,
        }

        let data = serde_json::from_str::<FavResponse>(&body)
            .map_err(|e| SoneError::Parse(e.to_string()))?;

        Ok(data.items.into_iter().map(|f| f.item.id).collect())
    }

    pub async fn add_favorite_track(&self, user_id: u64, track_id: u64) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;
        let track_id_str = track_id.to_string();

        let (generation, client) = self.client_at()?;
        let req = client
            .post(format!(
                "{}/users/{}/favorites/tracks",
                TIDAL_API_URL, user_id
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[("countryCode", self.country_code.as_str())])
            .form(&[("trackId", track_id_str.as_str())]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(())
    }

    pub async fn remove_favorite_track(
        &self,
        user_id: u64,
        track_id: u64,
    ) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;

        let (generation, client) = self.client_at()?;
        let req = client
            .delete(format!(
                "{}/users/{}/favorites/tracks/{}",
                TIDAL_API_URL, user_id, track_id
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[("countryCode", self.country_code.as_str())]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(())
    }

    pub async fn add_favorite_video(&self, user_id: u64, video_id: u64) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;
        let video_id_str = video_id.to_string();

        let (generation, client) = self.client_at()?;
        let req = client
            .post(format!(
                "{}/users/{}/favorites/videos",
                TIDAL_API_URL, user_id
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[("countryCode", self.country_code.as_str())])
            .form(&[
                ("videoIds", video_id_str.as_str()),
                ("onArtifactNotFound", "FAIL"),
            ]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(())
    }

    pub async fn remove_favorite_video(
        &self,
        user_id: u64,
        video_id: u64,
    ) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;

        let (generation, client) = self.client_at()?;
        let req = client
            .delete(format!(
                "{}/users/{}/favorites/videos/{}",
                TIDAL_API_URL, user_id, video_id
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[("countryCode", self.country_code.as_str())]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(())
    }

    pub async fn get_favorite_video_ids(&mut self, user_id: u64) -> Result<Vec<u64>, SoneError> {
        let cc = self.country_code.clone();
        let path = format!("/users/{}/favorites/videos", user_id);

        // The favorites/videos content endpoint caps page size (a single
        // limit=10000 request is rejected — which left every video heart empty on
        // startup). Page through it at the known-good size and accumulate the ids.
        const PAGE: u32 = 50;
        let mut ids: Vec<u64> = Vec::new();
        let mut offset: u32 = 0;
        loop {
            let limit_str = PAGE.to_string();
            let offset_str = offset.to_string();
            let body = self
                .api_get_body(
                    &path,
                    &[
                        ("countryCode", &cc),
                        ("limit", &limit_str),
                        ("offset", &offset_str),
                        ("order", "DATE"),
                        ("orderDirection", "DESC"),
                    ],
                )
                .await?;

            // Parse leniently: pull each item's id directly. Deserializing the full
            // TidalVideo would fail the whole page if any one favorite is missing a
            // required field.
            let json: serde_json::Value =
                serde_json::from_str(&body).map_err(|e| SoneError::Parse(e.to_string()))?;
            let items = json.get("items").and_then(|i| i.as_array());
            let count = items.map(|a| a.len()).unwrap_or(0);
            if let Some(items) = items {
                ids.extend(
                    items
                        .iter()
                        .filter_map(|it| it.get("item")?.get("id")?.as_u64()),
                );
            }

            if count < PAGE as usize {
                break;
            }
            offset += PAGE;
            if offset >= 10_000 {
                break; // safety cap — never loop unbounded
            }
        }

        log::debug!("[get_favorite_video_ids] collected {} ids", ids.len());
        Ok(ids)
    }

    pub async fn get_favorite_videos(
        &self,
        user_id: u64,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<TidalVideo>, SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;
        let limit_str = limit.to_string();
        let offset_str = offset.to_string();
        let (generation, client) = self.client_at()?;
        let req = client
            .get(format!(
                "{}/users/{}/favorites/videos",
                TIDAL_API_URL, user_id
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[
                ("countryCode", self.country_code.as_str()),
                ("limit", limit_str.as_str()),
                ("offset", offset_str.as_str()),
                ("order", "DATE"),
                ("orderDirection", "DESC"),
            ]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        #[derive(Deserialize)]
        struct FavItem {
            #[serde(default)]
            item: Option<serde_json::Value>,
        }

        #[derive(Deserialize)]
        struct FavResponse {
            #[serde(default)]
            items: Vec<FavItem>,
        }

        let data = serde_json::from_str::<FavResponse>(&body)
            .map_err(|e| SoneError::Parse(format!("{} - Body: {}", e, body)))?;

        Ok(data
            .items
            .into_iter()
            .filter_map(|f| f.item)
            .filter_map(|v| serde_json::from_value::<TidalVideo>(v).ok())
            .collect())
    }

    pub async fn is_album_favorited(&self, user_id: u64, album_id: u64) -> Result<bool, SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;
        let (generation, client) = self.client_at()?;
        let req = client
            .get(format!(
                "{}/users/{}/favorites/albums",
                TIDAL_API_URL, user_id
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[
                ("countryCode", self.country_code.as_str()),
                ("limit", "2000"),
                ("offset", "0"),
                ("order", "DATE"),
                ("orderDirection", "DESC"),
            ]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        #[derive(Deserialize)]
        struct FavoriteAlbumItem {
            #[serde(default)]
            id: Option<u64>,
            #[serde(default)]
            item: Option<TidalAlbum>,
        }

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct FavoriteAlbumsResponse {
            #[serde(default)]
            items: Vec<FavoriteAlbumItem>,
        }

        let data = serde_json::from_str::<FavoriteAlbumsResponse>(&body)
            .map_err(|e| SoneError::Parse(format!("{} - Body: {}", e, body)))?;

        Ok(data.items.iter().any(|entry| {
            entry.id == Some(album_id)
                || entry
                    .item
                    .as_ref()
                    .is_some_and(|album| album.id == album_id)
        }))
    }

    pub async fn get_favorite_album_ids(&self, user_id: u64) -> Result<Vec<u64>, SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;
        let (generation, client) = self.client_at()?;
        let req = client
            .get(format!(
                "{}/users/{}/favorites/albums",
                TIDAL_API_URL, user_id
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[
                ("countryCode", self.country_code.as_str()),
                ("limit", "2000"),
                ("offset", "0"),
                ("order", "DATE"),
                ("orderDirection", "DESC"),
            ]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        #[derive(Deserialize)]
        struct FavAlbumItem {
            #[serde(default)]
            item: Option<TidalAlbum>,
        }

        #[derive(Deserialize)]
        struct FavAlbumResponse {
            #[serde(default)]
            items: Vec<FavAlbumItem>,
        }

        let data = serde_json::from_str::<FavAlbumResponse>(&body)
            .map_err(|e| SoneError::Parse(e.to_string()))?;

        Ok(data
            .items
            .into_iter()
            .filter_map(|f| f.item.map(|a| a.id))
            .collect())
    }

    pub async fn add_favorite_album(&self, user_id: u64, album_id: u64) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;
        let album_id_str = album_id.to_string();

        let (generation, client) = self.client_at()?;
        let req = client
            .post(format!(
                "{}/users/{}/favorites/albums",
                TIDAL_API_URL, user_id
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[("countryCode", self.country_code.as_str())])
            .form(&[("albumId", album_id_str.as_str())]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(())
    }

    pub async fn remove_favorite_album(
        &self,
        user_id: u64,
        album_id: u64,
    ) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;

        let (generation, client) = self.client_at()?;
        let req = client
            .delete(format!(
                "{}/users/{}/favorites/albums/{}",
                TIDAL_API_URL, user_id, album_id
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[("countryCode", self.country_code.as_str())]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(())
    }

    pub async fn add_favorite_playlist(
        &self,
        user_id: u64,
        playlist_uuid: &str,
    ) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;

        let (generation, client) = self.client_at()?;
        let req = client
            .post(format!(
                "{}/users/{}/favorites/playlists",
                TIDAL_API_URL, user_id
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[("countryCode", self.country_code.as_str())])
            .form(&[("uuid", playlist_uuid)]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(())
    }

    pub async fn remove_favorite_playlist(
        &self,
        user_id: u64,
        playlist_uuid: &str,
    ) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;

        let (generation, client) = self.client_at()?;
        let req = client
            .delete(format!(
                "{}/users/{}/favorites/playlists/{}",
                TIDAL_API_URL, user_id, playlist_uuid
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[("countryCode", self.country_code.as_str())]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(())
    }

    pub async fn get_favorite_artist_ids(&self, user_id: u64) -> Result<Vec<u64>, SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;
        let (generation, client) = self.client_at()?;
        let req = client
            .get(format!(
                "{}/users/{}/favorites/artists",
                TIDAL_API_URL, user_id
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[
                ("countryCode", self.country_code.as_str()),
                ("limit", "2000"),
                ("offset", "0"),
                ("order", "DATE"),
                ("orderDirection", "DESC"),
            ]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        #[derive(Deserialize)]
        struct FavItem {
            item: TidalArtistDetail,
        }
        #[derive(Deserialize)]
        struct FavResponse {
            #[serde(default)]
            items: Vec<FavItem>,
        }

        let data = serde_json::from_str::<FavResponse>(&body)
            .map_err(|e| SoneError::Parse(e.to_string()))?;

        Ok(data.items.into_iter().map(|f| f.item.id).collect())
    }

    pub async fn get_all_favorite_ids(
        &mut self,
        user_id: u64,
    ) -> Result<AllFavoriteIds, SoneError> {
        let cc = self.country_code.clone();
        let body = self
            .api_get_body(
                &format!("/users/{}/favorites/ids", user_id),
                &[
                    ("countryCode", &cc),
                    ("locale", "en_US"),
                    ("deviceType", "BROWSER"),
                ],
            )
            .await?;

        let raw: std::collections::HashMap<String, Vec<String>> =
            serde_json::from_str(&body).map_err(|e| SoneError::Parse(e.to_string()))?;

        let parse_u64s = |key: &str| -> Vec<u64> {
            raw.get(key)
                .map(|v| v.iter().filter_map(|s| s.parse::<u64>().ok()).collect())
                .unwrap_or_default()
        };

        Ok(AllFavoriteIds {
            tracks: parse_u64s("TRACK"),
            albums: parse_u64s("ALBUM"),
            artists: parse_u64s("ARTIST"),
            playlists: raw.get("PLAYLIST").cloned().unwrap_or_default(),
        })
    }

    pub async fn add_favorite_artist(&self, user_id: u64, artist_id: u64) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;
        let artist_id_str = artist_id.to_string();

        let (generation, client) = self.client_at()?;
        let req = client
            .post(format!(
                "{}/users/{}/favorites/artists",
                TIDAL_API_URL, user_id
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[("countryCode", self.country_code.as_str())])
            .form(&[("artistId", artist_id_str.as_str())]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(())
    }

    pub async fn remove_favorite_artist(
        &self,
        user_id: u64,
        artist_id: u64,
    ) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;

        let (generation, client) = self.client_at()?;
        let req = client
            .delete(format!(
                "{}/users/{}/favorites/artists/{}",
                TIDAL_API_URL, user_id, artist_id
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[("countryCode", self.country_code.as_str())]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(())
    }

    pub async fn add_favorite_mix(&self, mix_id: &str) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;

        log::debug!("[add_favorite_mix]: mix_id={}", mix_id);

        let (generation, client) = self.client_at()?;
        let req = client
            .put(format!("{}/favorites/mixes/add", TIDAL_API_V2_URL))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[
                ("countryCode", self.country_code.as_str()),
                ("mixIds", mix_id),
                ("onArtifactNotFound", "FAIL"),
            ]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        log::debug!(
            "[add_favorite_mix]: status={}, body={}",
            status,
            &body[..body.len().min(500)]
        );

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(())
    }

    pub async fn remove_favorite_mix(&self, mix_id: &str) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;

        log::debug!("[remove_favorite_mix]: mix_id={}", mix_id);

        let (generation, client) = self.client_at()?;
        let req = client
            .put(format!("{}/favorites/mixes/remove", TIDAL_API_V2_URL))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[
                ("countryCode", self.country_code.as_str()),
                ("mixIds", mix_id),
            ]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        log::debug!(
            "[remove_favorite_mix]: status={}, body={}",
            status,
            &body[..body.len().min(500)]
        );

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(())
    }

    pub async fn get_save_for_later_ids(&mut self) -> Result<Vec<SaveForLaterRef>, SoneError> {
        let url = save_for_later_url();
        let cc = self.country_code.clone();
        let mut refs = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..save_for_later::MAX_ID_PAGES {
            let mut query = vec![("countryCode", cc.as_str())];
            if let Some(c) = cursor.as_deref() {
                query.push(("page[cursor]", c));
            }
            let doc = parse_json_doc(&self.api_get_body(&url, &query).await?)?;
            refs.extend(save_for_later::refs_from_doc(&doc));
            cursor = save_for_later::next_cursor(&doc);
            if cursor.is_none() {
                return Ok(refs);
            }
        }
        log::warn!(
            "[get_save_for_later_ids]: stopped after {} pages, {} ids loaded",
            save_for_later::MAX_ID_PAGES,
            refs.len()
        );
        Ok(refs)
    }

    pub async fn get_save_for_later_page(
        &mut self,
        cursor: Option<&str>,
    ) -> Result<SaveForLaterPage, SoneError> {
        let url = save_for_later_url();
        let cc = self.country_code.clone();
        let mut query = vec![
            ("countryCode", cc.as_str()),
            (
                "include",
                "items,items.artists,items.coverArt,items.thumbnailArt,items.profileArt",
            ),
        ];
        if let Some(c) = cursor {
            query.push(("page[cursor]", c));
        }
        let doc = parse_json_doc(&self.api_get_body(&url, &query).await?)?;
        let mut page = save_for_later::page_from_doc(doc);

        let tracks_url = format!("{}/tracks", TIDAL_OPENAPI_URL);
        for chunk in save_for_later::track_ids(&page).chunks(20) {
            let mut query = vec![("countryCode", cc.as_str()), ("include", "albums.coverArt")];
            query.extend(chunk.iter().map(|id| ("filter[id]", id.as_str())));
            let tracks_doc = self
                .api_get_body(&tracks_url, &query)
                .await
                .and_then(|body| parse_json_doc(&body));
            match tracks_doc {
                Ok(doc) => save_for_later::merge_tracks_doc(&mut page, doc),
                Err(e) => log::warn!(
                    "[get_save_for_later_page]: track album art fetch failed: {}",
                    e
                ),
            }
        }
        Ok(page)
    }

    pub async fn add_to_save_for_later(&self, refs: &[SaveForLaterRef]) -> Result<(), SoneError> {
        self.mutate_save_for_later(reqwest::Method::POST, refs, "add_to_save_for_later")
            .await
    }

    pub async fn remove_from_save_for_later(
        &self,
        refs: &[SaveForLaterRef],
    ) -> Result<(), SoneError> {
        self.mutate_save_for_later(reqwest::Method::DELETE, refs, "remove_from_save_for_later")
            .await
    }

    async fn mutate_save_for_later(
        &self,
        method: reqwest::Method,
        refs: &[SaveForLaterRef],
        tag: &str,
    ) -> Result<(), SoneError> {
        save_for_later::validate_refs(refs)?;
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;

        log::debug!("[{}]: {} items", tag, refs.len());

        let (generation, client) = self.client_at()?;
        let request = client
            .request(method, save_for_later_url())
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .header("Content-Type", "application/vnd.api+json")
            .query(&[("countryCode", self.country_code.as_str())])
            .json(&save_for_later::mutation_body(refs));
        let response = self.send(generation, request).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        log::debug!(
            "[{}]: status={}, response={}",
            tag,
            status,
            body.chars().take(500).collect::<String>()
        );

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(())
    }

    /// Fetch favorite mix IDs from api.tidal.com/v2/favorites/mixes.
    pub async fn get_favorite_mix_ids(&mut self) -> Result<Vec<String>, SoneError> {
        let response = self.get_favorite_mixes(0, 50, "DATE", "DESC").await?;
        let ids: Vec<String> = response.items.iter().map(|m| m.id.clone()).collect();
        log::debug!("[get_favorite_mix_ids]: found {} mix IDs", ids.len());
        Ok(ids)
    }

    /// Fetch full favorite mix objects from api.tidal.com/v2/favorites/mixes.
    pub async fn get_favorite_mixes(
        &mut self,
        offset: u32,
        limit: u32,
        order: &str,
        order_direction: &str,
    ) -> Result<PaginatedResponse<TidalFavoriteMix>, SoneError> {
        let url = format!("{}/favorites/mixes", TIDAL_API_V2_URL);
        let cc = self.country_code.clone();
        let limit_str = limit.to_string();
        let offset_str = offset.to_string();
        let body = self
            .api_get_body(
                &url,
                &[
                    ("countryCode", &cc),
                    ("locale", "en_US"),
                    ("deviceType", "BROWSER"),
                    ("limit", &limit_str),
                    ("offset", &offset_str),
                    ("order", order),
                    ("orderDirection", order_direction),
                ],
            )
            .await?;

        log::debug!(
            "[get_favorite_mixes]: body_preview={}",
            &body[..body.len().min(500)]
        );

        // v2 response is a wrapper object { items: [...] }; extract the inner array as raw Values first
        let raw_items: Vec<serde_json::Value> =
            if let Ok(arr) = serde_json::from_str::<Vec<serde_json::Value>>(&body) {
                arr
            } else if let Ok(obj) = serde_json::from_str::<serde_json::Value>(&body) {
                obj.get("items")
                    .or_else(|| obj.get("data"))
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default()
            } else {
                log::warn!(
                    "[get_favorite_mixes]: parse failed - body: {}",
                    &body[..body.len().min(500)]
                );
                Vec::new()
            };

        // Deserialize each item, skipping any that fail to parse
        let items: Vec<TidalFavoriteMix> = raw_items
            .into_iter()
            .filter_map(|v| serde_json::from_value::<TidalFavoriteMix>(v).ok())
            .collect();

        let count = items.len() as u32;
        log::debug!("[get_favorite_mixes]: found {} mixes", count);
        // v2 API doesn't return totalNumberOfItems — this is a synthetic sentinel for hasMore logic only, not a displayable count
        let estimated_total = if count == limit {
            offset + count + 1
        } else {
            offset + count
        };
        Ok(PaginatedResponse {
            items,
            total_number_of_items: estimated_total,
            offset,
            limit,
        })
    }

    /// Fetch playlist folders from v2/my-collection/playlists/folders.
    /// Returns raw JSON so we can capture the full response shape.
    pub async fn get_playlist_folders(
        &mut self,
        folder_id: &str,
        include_only: &str,
        offset: u32,
        limit: u32,
        order: &str,
        order_direction: &str,
        cursor: &str,
    ) -> Result<serde_json::Value, SoneError> {
        let url = format!("{}/my-collection/playlists/folders", TIDAL_API_V2_URL);
        let cc = self.country_code.clone();
        let limit_str = limit.to_string();
        let offset_str = offset.to_string();
        let mut params: Vec<(&str, &str)> = vec![
            ("folderId", folder_id),
            ("offset", &offset_str),
            ("limit", &limit_str),
            ("order", order),
            ("orderDirection", order_direction),
            ("countryCode", &cc),
            ("locale", "en_US"),
            ("deviceType", "BROWSER"),
        ];
        if !include_only.is_empty() {
            params.push(("includeOnly", include_only));
        }
        if !cursor.is_empty() {
            params.push(("cursor", cursor));
        }
        let body = self
            .api_get_body(&url, &params)
            .await?;

        log::debug!(
            "[get_playlist_folders]: body_preview={}",
            &body[..body.len().min(1000)]
        );

        serde_json::from_str(&body).map_err(|e| {
            SoneError::Parse(format!("{} - Body: {}", e, &body[..body.len().min(500)]))
        })
    }

    /// Fetch ALL playlists across every folder via the flattened endpoint,
    /// paginating with the response `cursor` until exhausted. Returns the raw
    /// folder items (same shape `normalizeFolderItem` consumes).
    pub async fn get_all_flattened_playlists(
        &mut self,
    ) -> Result<Vec<serde_json::Value>, SoneError> {
        let url = format!(
            "{}/my-collection/playlists/folders/flattened",
            TIDAL_API_V2_URL
        );
        let cc = self.country_code.clone();
        let mut accumulated: Vec<serde_json::Value> = Vec::new();
        let mut cursor = String::new();
        const MAX_PAGES: u32 = 40;

        for _ in 0..MAX_PAGES {
            let mut params: Vec<(&str, &str)> = vec![
                ("offset", "0"),
                ("limit", "50"),
                ("order", "DATE"),
                ("orderDirection", "DESC"),
                ("countryCode", &cc),
                ("locale", "en_US"),
                ("deviceType", "BROWSER"),
            ];
            if !cursor.is_empty() {
                params.push(("cursor", &cursor));
            }

            let body = self.api_get_body(&url, &params).await?;
            let value: serde_json::Value = serde_json::from_str(&body).map_err(|e| {
                SoneError::Parse(format!("{} - Body: {}", e, &body[..body.len().min(500)]))
            })?;

            if let Some(items) = value.get("items").and_then(|v| v.as_array()) {
                accumulated.extend(items.iter().cloned());
            }

            match value.get("cursor").and_then(|c| c.as_str()) {
                Some(next) if !next.is_empty() => cursor = next.to_string(),
                _ => break,
            }
        }

        log::debug!(
            "[get_all_flattened_playlists]: accumulated {} items",
            accumulated.len()
        );
        Ok(accumulated)
    }

    pub async fn create_playlist_folder(
        &self,
        folder_id: &str,
        name: &str,
        trns: &str,
    ) -> Result<serde_json::Value, SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;

        log::debug!(
            "[create_playlist_folder]: folder_id={}, name={}, trns={}",
            folder_id,
            name,
            trns
        );

        let mut params: Vec<(&str, &str)> = vec![
            ("folderId", folder_id),
            ("name", name),
            ("countryCode", self.country_code.as_str()),
            ("locale", "en_US"),
            ("deviceType", "BROWSER"),
        ];
        if !trns.is_empty() {
            params.push(("trns", trns));
        }

        let (generation, client) = self.client_at()?;
        let req = client
            .put(format!(
                "{}/my-collection/playlists/folders/create-folder",
                TIDAL_API_V2_URL
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&params);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        log::debug!(
            "[create_playlist_folder]: status={}, body={}",
            status,
            &body[..body.len().min(500)]
        );

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(serde_json::from_str(&body).unwrap_or(serde_json::Value::Null))
    }

    pub async fn rename_playlist_folder(
        &self,
        folder_trn: &str,
        name: &str,
    ) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;

        log::debug!(
            "[rename_playlist_folder]: folder_trn={}, name={}",
            folder_trn,
            name
        );

        let (generation, client) = self.client_at()?;
        let req = client
            .put(format!(
                "{}/my-collection/playlists/folders/rename",
                TIDAL_API_V2_URL
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[
                ("trn", folder_trn),
                ("name", name),
                ("countryCode", self.country_code.as_str()),
                ("locale", "en_US"),
                ("deviceType", "BROWSER"),
            ]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        log::debug!(
            "[rename_playlist_folder]: status={}, body={}",
            status,
            &body[..body.len().min(500)]
        );

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(())
    }

    pub async fn delete_playlist_folder(&self, folder_trn: &str) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;

        log::debug!("[delete_playlist_folder]: folder_trn={}", folder_trn);

        let (generation, client) = self.client_at()?;
        let req = client
            .put(format!(
                "{}/my-collection/playlists/folders/remove",
                TIDAL_API_V2_URL
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[
                ("trns", folder_trn),
                ("countryCode", self.country_code.as_str()),
                ("locale", "en_US"),
                ("deviceType", "BROWSER"),
            ]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        log::debug!(
            "[delete_playlist_folder]: status={}, body={}",
            status,
            &body[..body.len().min(500)]
        );

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(())
    }

    pub async fn move_playlist_to_folder(
        &self,
        folder_id: &str,
        playlist_trn: &str,
    ) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;

        log::debug!(
            "[move_playlist_to_folder]: folder_id={}, playlist_trn={}",
            folder_id,
            playlist_trn
        );

        let (generation, client) = self.client_at()?;
        let req = client
            .put(format!(
                "{}/my-collection/playlists/folders/move",
                TIDAL_API_V2_URL
            ))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[
                ("folderId", folder_id),
                ("trns", playlist_trn),
                ("countryCode", self.country_code.as_str()),
                ("locale", "en_US"),
                ("deviceType", "BROWSER"),
            ]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        log::debug!(
            "[move_playlist_to_folder]: status={}, body={}",
            status,
            &body[..body.len().min(500)]
        );

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(())
    }

    /// Returns the ids the server actually added (duplicates dropped under `Skip`).
    pub async fn add_tracks_to_playlist(
        &self,
        playlist_id: &str,
        track_ids: &[u64],
        on_dupes: OnDupes,
    ) -> Result<Vec<u64>, SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;

        // Get the playlist ETag which is required for modifications
        let (generation, client) = self.client_at()?;
        let req = client
            .get(format!("{}/playlists/{}", TIDAL_API_URL, playlist_id))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .query(&[("countryCode", self.country_code.as_str())]);
        let head_response = self.send(generation, req).await?;

        let etag = head_response
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("*")
            .to_string();

        let ids_str = track_ids
            .iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(",");

        let (generation, client) = self.client_at()?;
        let req = client
            .post(format!("{}/playlists/{}/items", TIDAL_API_URL, playlist_id))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .header("If-None-Match", &etag)
            .query(&[("countryCode", self.country_code.as_str())])
            .form(&[
                ("trackIds", ids_str.as_str()),
                ("onDupes", on_dupes.as_str()),
                ("onArtifactNotFound", "FAIL"),
            ]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(parse_added_item_ids(&body).unwrap_or_else(|| {
            log::warn!("[add_tracks_to_playlist]: no addedItemIds in response");
            track_ids.to_vec()
        }))
    }

    pub async fn get_stream_url(
        &mut self,
        track_id: u64,
        quality: &str,
    ) -> Result<StreamInfo, SoneError> {
        let cc = self.country_code.clone();
        let body = self
            .api_get_body(
                &format!("/tracks/{}/playbackinfopostpaywall", track_id),
                &[
                    ("countryCode", &cc),
                    ("audioquality", quality),
                    ("playbackmode", "STREAM"),
                    ("assetpresentation", "FULL"),
                ],
            )
            .await?;

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PlaybackInfo {
            manifest_mime_type: String,
            manifest: String,
            #[serde(default)]
            audio_quality: Option<String>,
            #[serde(default)]
            bit_depth: Option<u32>,
            #[serde(default)]
            sample_rate: Option<u32>,
            #[serde(default)]
            album_replay_gain: Option<f64>,
            #[serde(default)]
            album_peak_amplitude: Option<f64>,
            #[serde(default)]
            track_replay_gain: Option<f64>,
            #[serde(default)]
            track_peak_amplitude: Option<f64>,
            #[serde(default)]
            asset_presentation: Option<String>,
            #[serde(default)]
            preview_reason: Option<String>,
        }

        let data = serde_json::from_str::<PlaybackInfo>(&body)
            .map_err(|e| SoneError::Parse(format!("{} - Body: {}", e, body)))?;

        use base64::Engine;
        let manifest_bytes = base64::engine::general_purpose::STANDARD
            .decode(&data.manifest)
            .map_err(|e| SoneError::Parse(format!("Failed to decode manifest: {}", e)))?;
        let manifest_str = String::from_utf8(manifest_bytes)
            .map_err(|e| SoneError::Parse(format!("Invalid manifest encoding: {}", e)))?;

        let mut codec: Option<String> = None;

        // Handle BTS format (JSON with urls array)
        let url = if data.manifest_mime_type.contains("vnd.tidal.bts") {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            #[allow(dead_code)]
            struct BtsManifest {
                urls: Vec<String>,
                codecs: Option<String>,
                mime_type: Option<String>,
                encryption_type: Option<String>,
            }

            let manifest_data = serde_json::from_str::<BtsManifest>(&manifest_str)
                .map_err(|e| SoneError::Parse(format!("{} - Manifest: {}", e, manifest_str)))?;

            codec = manifest_data
                .codecs
                .map(|c| c.to_uppercase().split('.').next().unwrap_or("").to_string());

            manifest_data
                .urls
                .into_iter()
                .next()
                .ok_or(SoneError::Parse("No URL in BTS manifest".into()))?
        }
        // Handle DASH/MPD format — return raw manifest for GStreamer
        else if data.manifest_mime_type.contains("dash+xml") {
            // Extract codec from manifest
            if let Some(codecs_start) = manifest_str.find("codecs=\"") {
                let start = codecs_start + 8;
                if let Some(codecs_end) = manifest_str[start..].find("\"") {
                    let raw = &manifest_str[start..start + codecs_end];
                    codec = Some(if raw.contains("flac") {
                        "FLAC".to_string()
                    } else {
                        raw.to_uppercase()
                    });
                }
            }

            return Ok(StreamInfo {
                url: String::new(),
                codec,
                bit_depth: data.bit_depth,
                sample_rate: data.sample_rate,
                audio_quality: data.audio_quality.clone(),
                audio_mode: None,
                asset_presentation: data.asset_presentation.clone(),
                preview_reason: data.preview_reason.clone(),
                manifest: Some(manifest_str),
                manifest_mime_type: None,
                manifest_hash: None,
                track_id: None,
                album_replay_gain: data.album_replay_gain,
                album_peak_amplitude: data.album_peak_amplitude,
                track_replay_gain: data.track_replay_gain,
                track_peak_amplitude: data.track_peak_amplitude,
                channels: None,
                sample_type: None,
            });
        }
        // JSON fallback
        else {
            #[derive(Deserialize)]
            struct JsonManifest {
                urls: Option<Vec<String>>,
            }

            if let Ok(manifest_data) = serde_json::from_str::<JsonManifest>(&manifest_str) {
                if let Some(urls) = manifest_data.urls {
                    if let Some(u) = urls.into_iter().next() {
                        u
                    } else {
                        return Err(SoneError::Parse("Empty URL list in manifest".into()));
                    }
                } else {
                    return Err(SoneError::Parse("No urls in JSON manifest".into()));
                }
            } else {
                return Err(SoneError::Parse(format!(
                    "Unknown manifest format '{}': {}",
                    data.manifest_mime_type,
                    &manifest_str[..manifest_str.len().min(300)]
                )));
            }
        };

        Ok(StreamInfo {
            url,
            codec,
            bit_depth: data.bit_depth,
            sample_rate: data.sample_rate,
            audio_quality: data.audio_quality.clone(),
            audio_mode: None,
            asset_presentation: data.asset_presentation,
            preview_reason: data.preview_reason,
            manifest: None,
            manifest_mime_type: None,
            manifest_hash: None,
            track_id: None,
            album_replay_gain: data.album_replay_gain,
            album_peak_amplitude: data.album_peak_amplitude,
            track_replay_gain: data.track_replay_gain,
            track_peak_amplitude: data.track_peak_amplitude,
            channels: None,
            sample_type: None,
        })
    }

    pub async fn get_video_stream_url(
        &mut self,
        video_id: u64,
        video_quality: &str,
    ) -> Result<VideoStreamInfo, SoneError> {
        let cc = self.country_code.clone();
        let body = self
            .api_get_body(
                &format!("/videos/{}/playbackinfopostpaywall", video_id),
                &[
                    ("countryCode", &cc),
                    ("videoquality", video_quality),
                    ("playbackmode", "STREAM"),
                    ("assetpresentation", "FULL"),
                ],
            )
            .await?;

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PlaybackInfo {
            video_id: u64,
            video_quality: String,
            manifest_mime_type: String,
            manifest: String,
        }

        let data = serde_json::from_str::<PlaybackInfo>(&body)
            .map_err(|e| SoneError::Parse(format!("{} - Body: {}", e, body)))?;

        use base64::Engine;
        let manifest_bytes = base64::engine::general_purpose::STANDARD
            .decode(&data.manifest)
            .map_err(|e| SoneError::Parse(format!("Failed to decode manifest: {}", e)))?;
        let manifest_str = String::from_utf8(manifest_bytes)
            .map_err(|e| SoneError::Parse(format!("Invalid manifest encoding: {}", e)))?;

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct EmuManifest {
            urls: Vec<String>,
        }

        let manifest_data = serde_json::from_str::<EmuManifest>(&manifest_str)
            .map_err(|e| SoneError::Parse(format!("{} - Manifest: {}", e, manifest_str)))?;

        let url = manifest_data
            .urls
            .into_iter()
            .next()
            .ok_or(SoneError::Parse("No URL in video manifest".into()))?;

        Ok(VideoStreamInfo {
            url,
            video_quality: data.video_quality,
            manifest_mime_type: data.manifest_mime_type,
            video_id: data.video_id,
        })
    }

    pub async fn get_video(&mut self, video_id: u64) -> Result<TidalVideo, SoneError> {
        let cc = self.country_code.clone();
        self.api_get(
            &format!("/videos/{}", video_id),
            &[
                ("countryCode", &cc),
                ("locale", "en_US"),
                ("deviceType", "BROWSER"),
            ],
        )
        .await
    }

    pub async fn get_track_lyrics(&mut self, track_id: u64) -> Result<TidalLyrics, SoneError> {
        let cc = self.country_code.clone();
        self.api_get(
            &format!("/tracks/{}/lyrics", track_id),
            &[("countryCode", &cc)],
        )
        .await
    }

    pub async fn get_playlist_details(
        &mut self,
        playlist_id: &str,
    ) -> Result<serde_json::Value, SoneError> {
        let cc = self.country_code.clone();
        self.api_get(
            &format!("/playlists/{}", playlist_id),
            &[("countryCode", &cc)],
        )
        .await
    }

    pub async fn get_track(&mut self, track_id: u64) -> Result<serde_json::Value, SoneError> {
        let cc = self.country_code.clone();
        self.api_get(
            &format!("/tracks/{}", track_id),
            &[("countryCode", &cc)],
        )
        .await
    }

    pub async fn get_track_credits(
        &mut self,
        track_id: u64,
    ) -> Result<Vec<TidalCredit>, SoneError> {
        let cc = self.country_code.clone();
        self.api_get(
            &format!("/tracks/{}/credits", track_id),
            &[("countryCode", &cc)],
        )
        .await
    }

    pub async fn search(
        &mut self,
        query: &str,
        limit: u32,
    ) -> Result<TidalSearchResults, SoneError> {
        // Try the v2 API first (web app uses this, returns playlists properly).
        // Unreachable is not retried on v1: it would only fail again after its
        // own timeout, with every other request waiting on the client lock.
        match self.search_v2(query, limit).await {
            Ok(v2) => Ok(v2),
            Err(e) if e.is_network() => Err(e),
            Err(_) => self.search_v1(query, limit).await,
        }
    }

    async fn search_v2(
        &mut self,
        query: &str,
        limit: u32,
    ) -> Result<TidalSearchResults, SoneError> {
        let cc = self.country_code.clone();
        let limit_str = limit.to_string();
        // v2 uses a different base URL, so pass the full URL
        let body = self
            .api_get_body(
                &format!("{}/search", TIDAL_API_V2_URL),
                &[
                    ("query", query),
                    ("countryCode", &cc),
                    ("limit", &limit_str),
                    ("types", "ARTISTS,ALBUMS,TRACKS,PLAYLISTS,VIDEOS"),
                    ("includeContributors", "true"),
                    ("includeUserPlaylists", "true"),
                    ("includeDidYouMean", "true"),
                    ("supportsUserData", "true"),
                    ("locale", "en_US"),
                    ("deviceType", "BROWSER"),
                ],
            )
            .await?;
        Self::parse_search_response(&body, query, "v2")
    }

    async fn search_v1(
        &mut self,
        query: &str,
        limit: u32,
    ) -> Result<TidalSearchResults, SoneError> {
        let cc = self.country_code.clone();
        let limit_str = limit.to_string();
        let body = self
            .api_get_body(
                "/search",
                &[
                    ("query", query),
                    ("countryCode", &cc),
                    ("limit", &limit_str),
                    ("offset", "0"),
                    ("types", "ARTISTS,ALBUMS,TRACKS,PLAYLISTS,VIDEOS"),
                    ("includeContributors", "true"),
                    ("includeUserPlaylists", "true"),
                    ("supportsUserData", "true"),
                ],
            )
            .await?;
        Self::parse_search_response(&body, query, "v1")
    }

    fn parse_search_response(
        body: &str,
        query: &str,
        tag: &str,
    ) -> Result<TidalSearchResults, SoneError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Sec<T> {
            items: Vec<T>,
        }

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct SR {
            #[serde(default)]
            artists: Option<Sec<TidalArtist>>,
            #[serde(default)]
            albums: Option<Sec<TidalAlbumDetail>>,
            #[serde(default)]
            tracks: Option<Sec<TidalTrack>>,
            #[serde(default)]
            playlists: Option<Sec<TidalPlaylistRaw>>,
            #[serde(default)]
            videos: Option<Sec<TidalVideo>>,
        }

        let data: SR = serde_json::from_str(body)
            .map_err(|e| SoneError::Parse(format!("search ({}): {}", tag, e)))?;

        // Parse topHits from the raw JSON (v2 returns an array of typed entities)
        let top_hits = serde_json::from_str::<serde_json::Value>(body)
            .ok()
            .and_then(|json| {
                json.get("topHits")
                    .and_then(|v| v.as_array())
                    .map(|arr| DirectHitItem::parse_array(arr))
            })
            .unwrap_or_default();

        log::debug!(
            "search [{}]: t={} al={} ar={} pl={} v={} th={} [{}] for '{}'",
            tag,
            data.tracks.as_ref().map(|s| s.items.len()).unwrap_or(0),
            data.albums.as_ref().map(|s| s.items.len()).unwrap_or(0),
            data.artists.as_ref().map(|s| s.items.len()).unwrap_or(0),
            data.playlists.as_ref().map(|s| s.items.len()).unwrap_or(0),
            data.videos.as_ref().map(|s| s.items.len()).unwrap_or(0),
            top_hits.len(),
            top_hits
                .iter()
                .map(|h| h.hit_type.as_str())
                .collect::<Vec<_>>()
                .join(","),
            query
        );

        let mut tracks = data.tracks.map(|s| s.items).unwrap_or_default();
        for t in &mut tracks {
            t.backfill_artist();
        }

        let mut albums = data.albums.map(|s| s.items).unwrap_or_default();
        for a in &mut albums {
            a.backfill_artist();
        }

        Ok(TidalSearchResults {
            artists: data.artists.map(|s| s.items).unwrap_or_default(),
            albums,
            tracks,
            playlists: data
                .playlists
                .map(|s| s.items.into_iter().map(|p| p.into()).collect())
                .unwrap_or_default(),
            videos: data.videos.map(|s| s.items).unwrap_or_default(),
            top_hit_type: None,
            top_hits,
        })
    }

    /// Fetch suggestions from Tidal's v2 /suggestions/ endpoint.
    /// Returns a SuggestionsResponse with text suggestions AND direct hit entities,
    /// exactly as the webapp's mini-search dropdown uses.
    pub async fn get_suggestions(&mut self, query: &str, limit: u32) -> SuggestionsResponse {
        let empty = SuggestionsResponse {
            text_suggestions: vec![],
            direct_hits: vec![],
        };
        let url = format!("{}/suggestions/", TIDAL_API_V2_URL);
        let country_code = self.country_code.clone();

        let resp = self
            .authenticated_get(
                &url,
                &[
                    ("query", query),
                    ("countryCode", &country_code),
                    ("explicit", "true"),
                    ("hybrid", "true"),
                ],
            )
            .await;

        match resp {
            Ok(r) if r.status().is_success() => {
                let body = r.text().await.unwrap_or_default();
                if let Some(result) = Self::parse_v2_suggestions_full(&body, limit) {
                    log::debug!(
                        "suggestions v2: {} text, {} hits for '{}'",
                        result.text_suggestions.len(),
                        result.direct_hits.len(),
                        query
                    );
                    return result;
                }
            }
            Ok(r) => log::debug!("suggestions v2: HTTP {} for '{}'", r.status(), query),
            Err(e) => log::debug!("suggestions v2: error: {} for '{}'", e, query),
        }

        empty
    }

    /// Parse the full v2 /suggestions/ response into SuggestionsResponse.
    /// Preserves directHits in exact API order (mixed entity types).
    fn parse_v2_suggestions_full(body: &str, limit: u32) -> Option<SuggestionsResponse> {
        let json: serde_json::Value = serde_json::from_str(body).ok()?;

        let mut text_suggestions = Vec::new();

        // Extract history items (source = "history")
        if let Some(arr) = json.get("history").and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(q) = item.get("query").and_then(|v| v.as_str()) {
                    text_suggestions.push(SuggestionTextItem {
                        query: q.to_string(),
                        source: "history".to_string(),
                    });
                }
            }
        }

        // Extract suggestion items (source = "suggestion")
        if let Some(arr) = json.get("suggestions").and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(q) = item.get("query").and_then(|v| v.as_str()) {
                    text_suggestions.push(SuggestionTextItem {
                        query: q.to_string(),
                        source: "suggestion".to_string(),
                    });
                }
            }
        }

        text_suggestions.truncate(limit as usize);

        // Extract directHits in exact API order using the shared helper
        let direct_hits = json
            .get("directHits")
            .and_then(|v| v.as_array())
            .map(|arr| DirectHitItem::parse_array(arr))
            .unwrap_or_default();

        Some(SuggestionsResponse {
            text_suggestions,
            direct_hits,
        })
    }

    // ==================== Home Page (Pages API) ====================

    /// Fetch the v2 home feed from api.tidal.com/v2/home/feed/{slug}.
    ///
    /// Errors are returned, never flattened into an empty feed: callers cache
    /// what comes back, and a silent empty is indistinguishable from "this
    /// account has no home content" — which is how one failed request used to
    /// blank Home for hours.
    pub async fn fetch_v2_home_feed(
        &mut self,
        feed_slug: &str,
        cursor: Option<&str>,
    ) -> Result<(Vec<HomeTab>, Vec<HomePageSection>, Option<String>), SoneError> {
        let url = format!("{}/home/feed/{}", TIDAL_API_V2_URL, feed_slug);
        let country_code = self.country_code.clone();

        let mut params: Vec<(&str, &str)> = vec![
            ("countryCode", &country_code),
            ("locale", self.locale),
            ("deviceType", "BROWSER"),
            ("platform", "WEB"),
        ];
        let cursor_owned;
        if let Some(c) = cursor {
            cursor_owned = c.to_string();
            params.push(("cursor", &cursor_owned));
        }

        let resp = self.authenticated_get(&url, &params).await;

        match resp {
            Ok(r) if r.status().is_success() => {
                let body = r.text().await.unwrap_or_default();
                match serde_json::from_str::<Value>(&body) {
                    Ok(json) => {
                        let next_cursor = json
                            .get("page")
                            .and_then(|p| p.get("cursor"))
                            .and_then(|c| c.as_str())
                            .map(|s| s.to_string());
                        let raw_count = json
                            .get("items")
                            .and_then(|i| i.as_array())
                            .map(|a| a.len())
                            .unwrap_or(0);
                        let result = Self::parse_page_response(&json).unwrap_or_default();
                        log::debug!("v2 home feed: cursor={:?}, raw items={}, parsed sections={}, next_cursor={:?}",
                            cursor.is_some(), raw_count, result.sections.len(), next_cursor.is_some());
                        if result.sections.len() < raw_count {
                            log::debug!(
                                "v2 home feed: {} sections dropped during parsing",
                                raw_count - result.sections.len()
                            );
                        }
                        Ok((result.tabs, result.sections, next_cursor))
                    }
                    Err(e) => {
                        log::warn!("v2 home feed: parse error: {}", e);
                        Err(SoneError::Parse(format!("home feed JSON: {}", e)))
                    }
                }
            }
            Ok(r) => {
                let status = r.status().as_u16();
                let body = r.text().await.unwrap_or_default();
                log::warn!("v2 home feed: HTTP {}", status);
                Err(SoneError::Api { status, body })
            }
            Err(e) => {
                log::warn!("v2 home feed: request error: {}", e.log_safe());
                Err(e)
            }
        }
    }

    /// Fetch a single page endpoint. Handles both V1 and V2 response formats.
    async fn fetch_page_endpoint(
        &mut self,
        endpoint: &str,
    ) -> Result<Vec<HomePageSection>, SoneError> {
        let cc = self.country_code.clone();
        let body = match self
            .api_get_body(
                &format!("/{}", endpoint),
                &[
                    ("countryCode", &cc),
                    ("deviceType", "BROWSER"),
                    ("locale", self.locale),
                ],
            )
            .await
        {
            Ok(b) => b,
            Err(e) => {
                log::warn!("Page endpoint {} failed: {}", endpoint, e);
                return Ok(vec![]); // Don't fail the whole home page for one endpoint
            }
        };

        let json: Value = serde_json::from_str(&body)
            .map_err(|e| SoneError::Parse(format!("{} JSON: {}", endpoint, e)))?;

        let result = Self::parse_page_response(&json)?;
        log::debug!(
            "[{}]: parsed {} sections: {:?}",
            endpoint,
            result.sections.len(),
            result
                .sections
                .iter()
                .map(|s| format!("\"{}\" ({})", s.title, s.section_type))
                .collect::<Vec<_>>()
        );

        if result.sections.is_empty() {
            if let Some(obj) = json.as_object() {
                log::debug!(
                    "[{}]: 0 sections parsed, top-level keys: {:?}",
                    endpoint,
                    obj.keys().collect::<Vec<_>>()
                );
            }
        }

        Ok(result.sections)
    }

    /// Build a dedup key from a section: uses title + first 3 item IDs.
    /// This ensures sections with the same title but different content are kept.
    fn section_dedup_key(s: &HomePageSection) -> String {
        let mut key = s.title.clone();
        if let Some(items) = s.items.as_array() {
            for item in items.iter().take(3) {
                let id = item
                    .get("id")
                    .and_then(|i| i.as_u64())
                    .map(|i| i.to_string())
                    .or_else(|| {
                        item.get("uuid")
                            .and_then(|u| u.as_str())
                            .map(|s| s.to_string())
                    })
                    .or_else(|| {
                        item.get("mixId")
                            .and_then(|m| m.as_str())
                            .map(|s| s.to_string())
                    })
                    .unwrap_or_default();
                key.push('|');
                key.push_str(&id);
            }
        }
        key
    }

    /// Helper: add sections to the collection, deduplicating smartly.
    /// Skips sections with empty titles.
    /// Uses title + item IDs for dedup key so same-title sections with different content are kept.
    fn add_unique_sections(
        all: &mut Vec<HomePageSection>,
        seen: &mut std::collections::HashSet<String>,
        new_sections: Vec<HomePageSection>,
    ) {
        for s in new_sections {
            // Skip sections with empty/blank titles
            if s.title.trim().is_empty() {
                continue;
            }
            // Skip PAGE_LINKS navigation sections on the home page
            if s.section_type == "PAGE_LINKS_CLOUD" || s.section_type == "PAGE_LINKS" {
                continue;
            }
            let key = Self::section_dedup_key(&s);
            if seen.insert(key) {
                all.push(s);
            }
        }
    }

    /// Fetch the home page. Tries the v2 home/feed/static endpoint first
    /// (what the Tidal web app uses). Falls back to multi-endpoint v1 approach.
    /// Trusts Tidal's section ordering — no manual resorting.
    pub async fn get_home_page(&mut self, feed_slug: &str) -> Result<HomePageResponse, SoneError> {
        // Try v2 home feed first (single endpoint, personalized). A failure here
        // is held rather than raised: the v1 fallback below may still have
        // content, and only if that comes up empty too does the error stand.
        let (tabs, mut all_sections, cursor, v2_error) =
            match self.fetch_v2_home_feed(feed_slug, None).await {
                Ok((tabs, sections, cursor)) => (tabs, sections, cursor, None),
                Err(e) => {
                    log::warn!(
                        "[home v2]: home/feed/{} failed: {}",
                        feed_slug,
                        e.log_safe()
                    );
                    (vec![], vec![], None, Some(e))
                }
            };

        if !all_sections.is_empty() {
            log::debug!(
                "[home v2]: got {} sections from home/feed/{}",
                all_sections.len(),
                feed_slug
            );

            // Filter out non-content section types
            all_sections.retain(|s| {
                !s.title.trim().is_empty()
                    && s.section_type != "PAGE_LINKS_CLOUD"
                    && s.section_type != "PAGE_LINKS"
            });

            for s in &all_sections {
                log::debug!(
                    "[home v2] section: '{}' type={} items={}",
                    s.title,
                    s.section_type,
                    s.items.as_array().map(|a| a.len()).unwrap_or(0)
                );
            }
            log::debug!(
                "[home v2]: returning {} sections, cursor={:?}",
                all_sections.len(),
                cursor.is_some()
            );
            return Ok(HomePageResponse {
                title: None,
                tabs,
                sections: all_sections,
                cursor,
            });
        }

        // v1 fallback only applies to the default static feed; other tabs are
        // v2-only, so a v2 failure is the whole story for them.
        if feed_slug != "static" {
            if let Some(e) = v2_error {
                return Err(e);
            }
            return Ok(HomePageResponse {
                title: None,
                tabs,
                sections: all_sections,
                cursor,
            });
        }

        // v2 unavailable — fall back to v1 multi-endpoint approach
        log::debug!("[home v1]: v2 empty, falling back to v1 endpoints");
        let mut seen_titles = std::collections::HashSet::new();

        let home_sections = self.fetch_page_endpoint("pages/home").await?;
        Self::add_unique_sections(&mut all_sections, &mut seen_titles, home_sections);

        if let Ok(sections) = self.fetch_page_endpoint("pages/for_you").await {
            Self::add_unique_sections(&mut all_sections, &mut seen_titles, sections);
        }

        if let Ok(sections) = self
            .fetch_page_endpoint("pages/my_collection_my_mixes")
            .await
        {
            Self::add_unique_sections(&mut all_sections, &mut seen_titles, sections);
        }

        if let Ok(sections) = self.fetch_page_endpoint("pages/explore").await {
            Self::add_unique_sections(&mut all_sections, &mut seen_titles, sections);
        }

        if let Ok(sections) = self.fetch_page_endpoint("pages/rising").await {
            Self::add_unique_sections(&mut all_sections, &mut seen_titles, sections);
        }

        // Nothing anywhere. If v2 told us why, say so — an error gives the UI
        // something to show and a retry to offer, where a blank success does not.
        if all_sections.is_empty() {
            if let Some(e) = v2_error {
                log::warn!("[home]: v2 failed and the v1 fallback found nothing");
                return Err(e);
            }
        }

        log::debug!("[home v1]: returning {} sections", all_sections.len());
        Ok(HomePageResponse {
            title: None,
            tabs: vec![],
            sections: all_sections,
            cursor: None,
        })
    }

    /// Extract the tab list from a v2 home feed response: `header.vibes.items[]`.
    fn parse_home_tabs(json: &Value) -> Vec<HomeTab> {
        json.get("header")
            .and_then(|h| h.get("vibes"))
            .and_then(|v| v.get("items"))
            .and_then(|i| i.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|it| {
                        let name = it.get("name").and_then(|n| n.as_str())?;
                        let tab_type = it.get("type").and_then(|t| t.as_str())?;
                        Some(HomeTab {
                            name: name.to_string(),
                            tab_type: tab_type.to_string(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Parse a pages API response, supporting V1, V2, and tab/category formats.
    fn parse_page_response(json: &Value) -> Result<HomePageResponse, SoneError> {
        let tabs = Self::parse_home_tabs(json);
        let mut sections = Vec::new();

        // ---- V1 format: { rows: [ { modules: [ { type, title, pagedList, ... } ] } ] }
        if let Some(rows) = json.get("rows").and_then(|r| r.as_array()) {
            for row in rows {
                if let Some(modules) = row.get("modules").and_then(|m| m.as_array()) {
                    for module in modules {
                        if let Some(sec) = Self::parse_v1_module(module) {
                            sections.push(sec);
                        }
                    }
                }
            }
        }

        // ---- V2 format: { items: [ { type, title, items: [...], viewAll, ... } ] }
        if sections.is_empty() {
            if let Some(top_items) = json.get("items").and_then(|i| i.as_array()) {
                // Check if ANY item looks like a V2 section (objects with type/title/items)
                // vs just being raw content items (e.g. flat track/album objects)
                let looks_like_sections = top_items.iter().any(|f| {
                    f.get("items").is_some()
                        || f.get("type")
                            .and_then(|t| t.as_str())
                            .map(|t| {
                                t.contains("LIST")
                                    || t.contains("GRID")
                                    || t.contains("SHORTCUT")
                                    || t == "PAGE_LINKS_CLOUD"
                                    || t == "PAGE_LINKS"
                                    || t == "HIGHLIGHT_MODULE"
                            })
                            .unwrap_or(false)
                        || f.get("titleTextInfo").is_some()
                });

                if looks_like_sections {
                    for item in top_items {
                        if let Some(sec) = Self::parse_v2_section(item) {
                            sections.push(sec);
                        }
                    }
                }
            }
        }

        // ---- Tab format: { tabs: [ { title, items: [...] } ] }
        // The explore page often uses a tabs-based structure
        if sections.is_empty() {
            if let Some(tabs) = json.get("tabs").and_then(|t| t.as_array()) {
                for tab in tabs {
                    // Each tab may contain rows (V1) or items (V2) inside it
                    if let Some(rows) = tab.get("rows").and_then(|r| r.as_array()) {
                        for row in rows {
                            if let Some(modules) = row.get("modules").and_then(|m| m.as_array()) {
                                for module in modules {
                                    if let Some(sec) = Self::parse_v1_module(module) {
                                        sections.push(sec);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(items) = tab.get("items").and_then(|i| i.as_array()) {
                        for item in items {
                            if let Some(sec) = Self::parse_v2_section(item) {
                                sections.push(sec);
                            }
                        }
                    }
                }
            }
        }

        // ---- Categories format: { categories: [...] } or { sections: [...] }
        if sections.is_empty() {
            let containers = [
                json.get("categories").and_then(|c| c.as_array()),
                json.get("sections").and_then(|s| s.as_array()),
            ];
            for container in containers.into_iter().flatten() {
                for item in container {
                    // Try V1 module parsing first, then V2
                    if let Some(sec) = Self::parse_v1_module(item) {
                        sections.push(sec);
                    } else if let Some(sec) = Self::parse_v2_section(item) {
                        sections.push(sec);
                    }
                }
            }
        }

        // ---- Fallback: if the response itself looks like a single section
        //      e.g. { title, items: [...] } from a "view all" endpoint
        if sections.is_empty() {
            if let Some(items) = json.get("items").and_then(|i| i.as_array()) {
                let page_title = json
                    .get("title")
                    .and_then(|t| t.as_str())
                    .unwrap_or("Results")
                    .to_string();
                // Unwrap {type, data} wrappers (v2 view-all format)
                let unwrapped: Vec<Value> = items.iter().map(Self::unwrap_v2_item).collect();
                sections.push(HomePageSection {
                    title: page_title,
                    section_type: "MIXED_LIST".to_string(),
                    items: Value::Array(unwrapped),
                    has_more: false,
                    api_path: None,
                    header: None,
                    module_id: None,
                });
            }
        }

        Ok(HomePageResponse {
            title: Self::title_text(json).filter(|t| !t.is_empty()),
            tabs,
            sections,
            cursor: None,
        })
    }

    /// `title`, which v2 sends as a string or as `{"text": "..."}`.
    fn title_text(json: &Value) -> Option<String> {
        let title = json.get("title")?;
        let text = title.as_str().or_else(|| title.get("text")?.as_str())?;
        Some(text.to_string())
    }

    /// Parse a V1 module (from rows/modules format).
    fn parse_v1_module(module: &Value) -> Option<HomePageSection> {
        let section_type = module
            .get("type")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string();

        // Only skip truly non-content promotional types. MULTIPLE_TOP_PROMOTIONS
        // is content (a "Featured" row of playlist/video promos handled by the
        // frontend). FEATURED_PROMOTIONS is a distinct type the UI does not render —
        // letting it through emits id-less cards, so skip it.
        if section_type == "TEXT_BLOCK"
            || section_type == "SOCIAL"
            || section_type == "ARTICLE_LIST"
            || section_type == "FEATURED_PROMOTIONS"
        {
            return None;
        }

        // Get title - check multiple possible fields
        let title = module
            .get("title")
            .and_then(|t| t.as_str())
            .or_else(|| module.get("header").and_then(|h| h.as_str()))
            .unwrap_or("")
            .to_string();

        // PAGE_LINKS are navigation sections (explore categories) — allow them through
        // so the explore page can use them. The home page filters them out in add_unique_sections.

        // Allow sections even with empty titles if they have items
        // (some sections have descriptions but no title)

        // Extract items from pagedList, highlights, listItems, or other containers
        let items = if let Some(paged_list) = module.get("pagedList") {
            paged_list
                .get("items")
                .cloned()
                .unwrap_or(Value::Array(vec![]))
        } else if let Some(highlights) = module.get("highlights") {
            if let Some(arr) = highlights.as_array() {
                let unwrapped: Vec<Value> =
                    arr.iter().filter_map(|h| h.get("item").cloned()).collect();
                Value::Array(unwrapped)
            } else {
                Value::Array(vec![])
            }
        } else if let Some(list_items) = module.get("listItems").and_then(|l| l.as_array()) {
            // Some modules use "listItems" instead of "pagedList"
            Value::Array(list_items.clone())
        } else if module.get("mix").is_some() {
            // MIX_HEADER type - single mix as an item
            Value::Array(vec![module.get("mix").cloned().unwrap_or(Value::Null)])
        } else {
            // Last resort: look for any array field that looks like items
            let mut found = Value::Array(vec![]);
            if let Some(obj) = module.as_object() {
                for (key, val) in obj {
                    if key == "type"
                        || key == "title"
                        || key == "header"
                        || key == "showMore"
                        || key == "viewAll"
                        || key == "description"
                        || key == "id"
                        || key == "selfLink"
                    {
                        continue;
                    }
                    if let Some(arr) = val.as_array() {
                        if !arr.is_empty() && arr[0].is_object() {
                            found = val.clone();
                            break;
                        }
                    }
                }
            }
            found
        };

        // Skip truly empty sections
        if items.as_array().map(|a| a.is_empty()).unwrap_or(true) {
            return None;
        }

        // Extract "showMore" or "viewAll" api path - check multiple locations
        let api_path = module
            .get("showMore")
            .and_then(|sm| sm.get("apiPath"))
            .and_then(|p| p.as_str())
            .map(|s| s.to_string())
            .or_else(|| {
                module
                    .get("pagedList")
                    .and_then(|pl| pl.get("dataApiPath"))
                    .and_then(|p| p.as_str())
                    .map(|s| s.to_string())
            })
            .or_else(|| {
                module.get("viewAll").and_then(|va| {
                    if let Some(s) = va.as_str() {
                        Some(s.to_string())
                    } else {
                        va.get("apiPath")
                            .and_then(|p| p.as_str())
                            .map(|s| s.to_string())
                    }
                })
            });

        let has_more = api_path.is_some();

        Some(HomePageSection {
            title,
            section_type,
            items,
            has_more,
            api_path,
            header: None,
            module_id: None,
        })
    }

    /// `{ type, data }` -> `data` with the wrapper type kept as `_itemType`.
    /// Items without a `data` wrapper are already flat.
    fn unwrap_v2_item(item: &Value) -> Value {
        let Some(data) = item.get("data") else {
            return item.clone();
        };
        let mut merged = data.clone();
        if let Some(obj) = merged.as_object_mut() {
            if let Some(item_type) = item.get("type").and_then(|t| t.as_str()) {
                obj.entry("_itemType".to_string())
                    .or_insert(Value::String(item_type.to_string()));
            }
        }
        merged
    }

    /// Parse a V2 section (from the flat items format).
    /// V2 sections look like:
    /// { "type": "HORIZONTAL_LIST", "moduleId": "...", "title": "...",
    ///   "items": [ { "type": "ALBUM", "data": { ... } }, ... ],
    ///   "viewAll": "pages/..." }
    fn parse_v2_section(section: &Value) -> Option<HomePageSection> {
        let section_type = section
            .get("type")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string();

        // Get title — v2 may use string, object {"text": "..."}, or titleTextInfo
        let title = Self::title_text(section)
            .or_else(|| {
                section
                    .get("titleTextInfo")
                    .and_then(|ti| ti.get("text"))
                    .and_then(|t| t.as_str())
                    .map(|s| s.to_string())
            })
            .unwrap_or_default();

        if title.is_empty() {
            log::debug!(
                "parse_v2_section: dropping section with empty title, type={}",
                section_type
            );
            return None;
        }

        // V2 items can be in "items" array, where each has { type, data }
        let raw_items = section.get("items").and_then(|i| i.as_array());

        let items = Value::Array(
            raw_items
                .map(|raw| raw.iter().map(Self::unwrap_v2_item).collect())
                .unwrap_or_default(),
        );

        // HORIZONTAL_LIST_WITH_CONTEXT carries the item the row is based on
        // ("Because you listened to" <album>).
        let header = section
            .get("header")
            .filter(|h| h.is_object())
            .map(Self::unwrap_v2_item);

        let module_id = section
            .get("moduleId")
            .and_then(|m| m.as_str())
            .map(|s| s.to_string());

        // V2 viewAll is either a string or an object
        let api_path = section
            .get("viewAll")
            .and_then(|va| {
                if let Some(s) = va.as_str() {
                    Some(s.to_string())
                } else {
                    va.get("apiPath")
                        .and_then(|p| p.as_str())
                        .map(|s| s.to_string())
                }
            })
            .or_else(|| {
                section
                    .get("showMore")
                    .and_then(|sm| sm.get("apiPath"))
                    .and_then(|p| p.as_str())
                    .map(|s| s.to_string())
            });

        let has_more = api_path.is_some();

        // Map V2 section types to something our frontend understands
        let mapped_type = match section_type.as_str() {
            "SHORTCUT_LIST" => "SHORTCUT_LIST",
            "HORIZONTAL_LIST" | "HORIZONTAL_LIST_WITH_CONTEXT" => {
                // Try to detect the content type from items
                if let Some(arr) = items.as_array() {
                    if let Some(first) = arr.first() {
                        let item_type = first
                            .get("_itemType")
                            .or_else(|| first.get("type"))
                            .and_then(|t| t.as_str())
                            .unwrap_or("");
                        match item_type {
                            "MIX" => "MIX_LIST",
                            "ALBUM" => "ALBUM_LIST",
                            "PLAYLIST" => "PLAYLIST_LIST",
                            "ARTIST" => "ARTIST_LIST",
                            "TRACK" => "TRACK_LIST",
                            _ => {
                                // Detect by data shape
                                if first.get("mixType").is_some()
                                    || first.get("mixImages").is_some()
                                {
                                    "MIX_LIST"
                                } else if first.get("uuid").is_some() {
                                    "PLAYLIST_LIST"
                                } else if first.get("cover").is_some()
                                    || first.get("numberOfTracks").is_some()
                                {
                                    "ALBUM_LIST"
                                } else if first.get("picture").is_some()
                                    && first.get("cover").is_none()
                                {
                                    "ARTIST_LIST"
                                } else {
                                    "MIXED_TYPES_LIST"
                                }
                            }
                        }
                    } else {
                        "MIXED_TYPES_LIST"
                    }
                } else {
                    "MIXED_TYPES_LIST"
                }
            }
            "TRACK_LIST" => "TRACK_LIST",
            other => other,
        };

        Some(HomePageSection {
            title,
            section_type: mapped_type.to_string(),
            items,
            has_more,
            api_path,
            header,
            module_id,
        })
    }

    pub async fn get_favorite_artists(
        &mut self,
        user_id: u64,
        offset: u32,
        limit: u32,
        order: &str,
        order_direction: &str,
    ) -> Result<PaginatedResponse<TidalArtistDetail>, SoneError> {
        let cc = self.country_code.clone();
        let limit_str = limit.to_string();
        let offset_str = offset.to_string();
        let body = self
            .api_get_body(
                &format!("/users/{}/favorites/artists", user_id),
                &[
                    ("countryCode", &cc),
                    ("limit", &limit_str),
                    ("offset", &offset_str),
                    ("order", order),
                    ("orderDirection", order_direction),
                ],
            )
            .await?;

        #[derive(Deserialize)]
        struct FavEntry {
            item: TidalArtistDetail,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct FavResponse {
            items: Vec<FavEntry>,
            total_number_of_items: u32,
        }

        let data: FavResponse = serde_json::from_str(&body).map_err(|e| {
            SoneError::Parse(format!("{} - Body: {}", e, &body[..body.len().min(500)]))
        })?;
        let artists: Vec<TidalArtistDetail> = data.items.into_iter().map(|f| f.item).collect();
        log::debug!(
            "[get_favorite_artists]: got {} artists (total={})",
            artists.len(),
            data.total_number_of_items
        );
        Ok(PaginatedResponse {
            items: artists,
            total_number_of_items: data.total_number_of_items,
            offset,
            limit,
        })
    }

    /// Fetch user's favorite albums as structured data for the sidebar.
    pub async fn get_favorite_albums(
        &mut self,
        user_id: u64,
        offset: u32,
        limit: u32,
        order: &str,
        order_direction: &str,
    ) -> Result<PaginatedResponse<TidalAlbumDetail>, SoneError> {
        let cc = self.country_code.clone();
        let limit_str = limit.to_string();
        let offset_str = offset.to_string();
        let body = self
            .api_get_body(
                &format!("/users/{}/favorites/albums", user_id),
                &[
                    ("countryCode", &cc),
                    ("limit", &limit_str),
                    ("offset", &offset_str),
                    ("order", order),
                    ("orderDirection", order_direction),
                ],
            )
            .await?;

        #[derive(Deserialize)]
        struct FavEntry {
            item: TidalAlbumDetail,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct FavResponse {
            items: Vec<FavEntry>,
            total_number_of_items: u32,
        }

        let data: FavResponse = serde_json::from_str(&body)
            .map_err(|e| SoneError::Parse(format!("{} - Body: {}", e, body)))?;
        let albums: Vec<TidalAlbumDetail> = data.items.into_iter().map(|e| e.item).collect();
        log::debug!(
            "[get_favorite_albums]: got {} albums (total={})",
            albums.len(),
            data.total_number_of_items
        );
        Ok(PaginatedResponse {
            items: albums,
            total_number_of_items: data.total_number_of_items,
            offset,
            limit,
        })
    }

    // ==================== Artist Detail ====================

    /// Fetch full artist detail (name, picture, etc.)
    pub async fn get_artist_detail(
        &mut self,
        artist_id: u64,
    ) -> Result<TidalArtistDetail, SoneError> {
        let cc = self.country_code.clone();
        self.api_get(&format!("/artists/{}", artist_id), &[("countryCode", &cc)])
            .await
    }

    // ==================== Mix / Radio Items ====================

    /// Parse a `pages/mix` JSON response body into a `MixPageResult`.
    /// Extracts mix metadata from `MIX_HEADER` and tracks from `TRACK_LIST`.
    fn parse_mix_page(mix_id: &str, body: &str) -> Option<MixPageResult> {
        let json: Value = serde_json::from_str(body).ok()?;
        let rows = json.get("rows")?.as_array()?;

        let mut title: Option<String> = None;
        let mut subtitle: Option<String> = None;
        let mut mix_type: Option<String> = None;
        let mut image: Option<String> = None;
        let mut tracks: Vec<TidalTrack> = Vec::new();

        for row in rows {
            let modules = row.get("modules").and_then(|m| m.as_array());
            let Some(modules) = modules else { continue };
            for module in modules {
                let mod_type = module.get("type").and_then(|t| t.as_str()).unwrap_or("");
                match mod_type {
                    "MIX_HEADER" => {
                        if let Some(mix) = module.get("mix") {
                            title = mix.get("title").and_then(|t| t.as_str()).map(String::from);
                            subtitle = mix.get("subTitle").and_then(|s| s.as_str()).map(String::from);
                            mix_type = mix.get("mixType").and_then(|t| t.as_str()).map(String::from);
                            // Extract image URL from images.LARGE.url (or MEDIUM, SMALL)
                            if let Some(images) = mix.get("images") {
                                image = images
                                    .get("LARGE")
                                    .or_else(|| images.get("MEDIUM"))
                                    .or_else(|| images.get("SMALL"))
                                    .and_then(|img| img.get("url"))
                                    .and_then(|u| u.as_str())
                                    .map(String::from);
                            }
                        }
                    }
                    "TRACK_LIST" => {
                        if let Some(items) = module.get("pagedList")
                            .and_then(|p| p.get("items"))
                            .and_then(|i| i.as_array())
                        {
                            tracks = items
                                .iter()
                                .filter_map(|item| serde_json::from_value::<TidalTrack>(item.clone()).ok())
                                .collect();
                            for t in &mut tracks {
                                t.backfill_artist();
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        if tracks.is_empty() {
            return None;
        }

        Some(MixPageResult {
            mix_id: mix_id.to_string(),
            mix_type,
            title,
            subtitle,
            image,
            tracks,
        })
    }

    /// Fetch the tracks in a mix (custom mixes, radio stations, etc.)
    /// Tries `pages/mix` first, falls back to legacy `/mixes/{id}/items`.
    pub async fn get_mix_items(&mut self, mix_id: &str) -> Result<MixPageResult, SoneError> {
        let cc = self.country_code.clone();

        // Primary: pages/mix endpoint
        if let Ok(body) = self
            .api_get_body(
                "/pages/mix",
                &[
                    ("mixId", mix_id),
                    ("countryCode", &cc),
                    ("deviceType", "BROWSER"),
                    ("locale", self.locale),
                ],
            )
            .await
        {
            if let Some(result) = Self::parse_mix_page(mix_id, &body) {
                return Ok(result);
            }
        }

        // Fallback: legacy /mixes/{id}/items (no metadata available)
        let tracks = self.get_mix_items_legacy(mix_id).await?;
        Ok(MixPageResult {
            mix_id: mix_id.to_string(),
            mix_type: None,
            title: None,
            subtitle: None,
            image: None,
            tracks,
        })
    }

    /// Legacy mix endpoint: `/mixes/{id}/items`
    async fn get_mix_items_legacy(&mut self, mix_id: &str) -> Result<Vec<TidalTrack>, SoneError> {
        let cc = self.country_code.clone();
        let body = self
            .api_get_body(&format!("/mixes/{}/items", mix_id), &[("countryCode", &cc)])
            .await?;

        let json: Value =
            serde_json::from_str(&body).map_err(|e| SoneError::Parse(e.to_string()))?;
        if let Some(items) = json.get("items").and_then(|i| i.as_array()) {
            let mut tracks: Vec<TidalTrack> = items
                .iter()
                .filter_map(|entry| {
                    entry
                        .get("item")
                        .and_then(|item| serde_json::from_value::<TidalTrack>(item.clone()).ok())
                })
                .collect();
            for t in &mut tracks {
                t.backfill_artist();
            }
            Ok(tracks)
        } else {
            Ok(vec![])
        }
    }

    // ==================== Artist Page ====================

    /// Fetch an artist's top tracks
    pub async fn get_artist_top_tracks(
        &mut self,
        artist_id: u64,
        limit: u32,
    ) -> Result<Vec<TidalTrack>, SoneError> {
        let cc = self.country_code.clone();
        let limit_str = limit.to_string();
        let body = self
            .api_get_body(
                &format!("/artists/{}/toptracks", artist_id),
                &[("countryCode", &cc), ("limit", &limit_str), ("offset", "0")],
            )
            .await?;

        #[derive(Deserialize)]
        struct Resp {
            items: Vec<TidalTrack>,
        }

        let mut data: Resp = serde_json::from_str(&body).map_err(|e| {
            SoneError::Parse(format!("{} - Body: {}", e, &body[..body.len().min(500)]))
        })?;
        for t in &mut data.items {
            t.backfill_artist();
        }
        Ok(data.items)
    }

    /// Fetch an artist's albums
    pub async fn get_artist_albums(
        &mut self,
        artist_id: u64,
        limit: u32,
    ) -> Result<Vec<TidalAlbumDetail>, SoneError> {
        let cc = self.country_code.clone();
        let limit_str = limit.to_string();
        let body = self
            .api_get_body(
                &format!("/artists/{}/albums", artist_id),
                &[("countryCode", &cc), ("limit", &limit_str), ("offset", "0")],
            )
            .await?;

        #[derive(Deserialize)]
        struct Resp {
            items: Vec<TidalAlbumDetail>,
        }

        let data: Resp = serde_json::from_str(&body).map_err(|e| {
            SoneError::Parse(format!("{} - Body: {}", e, &body[..body.len().min(500)]))
        })?;
        Ok(data.items)
    }

    /// Fetch artist bio text
    pub async fn get_artist_bio(&mut self, artist_id: u64) -> Result<String, SoneError> {
        let cc = self.country_code.clone();
        match self
            .api_get_body(
                &format!("/artists/{}/bio", artist_id),
                &[("countryCode", &cc)],
            )
            .await
        {
            Ok(body) => {
                let json: Value = serde_json::from_str(&body).unwrap_or_default();
                Ok(json
                    .get("text")
                    .and_then(|t| t.as_str())
                    .unwrap_or("")
                    .to_string())
            }
            Err(_) => Ok(String::new()), // Bio not always available
        }
    }

    pub async fn get_artist_page(&mut self, artist_id: u64) -> Result<Value, SoneError> {
        let cc = self.country_code.clone();
        // Try v2 first
        let v2_url = format!("{}/artist/{}", TIDAL_API_V2_URL, artist_id);
        match self
            .api_get_body(
                &v2_url,
                &[
                    ("countryCode", &cc),
                    ("locale", self.locale),
                    ("deviceType", "BROWSER"),
                    ("platform", "WEB"),
                ],
            )
            .await
        {
            Ok(body) => {
                return serde_json::from_str(&body)
                    .map_err(|e| SoneError::Parse(format!("artist page v2 JSON: {}", e)));
            }
            Err(e) => {
                log::warn!(
                    "[get_artist_page] v2 failed for artist {}: {:?}, falling back to v1",
                    artist_id,
                    e
                );
            }
        }
        // Fallback to v1
        let body = self
            .api_get_body(
                &format!("/pages/artist?artistId={}", artist_id),
                &[
                    ("countryCode", &cc),
                    ("deviceType", "BROWSER"),
                    ("locale", self.locale),
                ],
            )
            .await?;
        serde_json::from_str(&body)
            .map_err(|e| SoneError::Parse(format!("artist page v1 JSON: {}", e)))
    }

    pub async fn get_artist_top_tracks_all(
        &mut self,
        artist_id: u64,
        offset: u32,
        limit: u32,
    ) -> Result<Value, SoneError> {
        let url = format!("{}/artist/ARTIST_TOP_TRACKS/view-all", TIDAL_API_V2_URL);
        let cc = self.country_code.clone();
        let id_str = artist_id.to_string();
        let limit_str = limit.to_string();
        let offset_str = offset.to_string();
        let body = self
            .api_get_body(
                &url,
                &[
                    ("artistId", &id_str),
                    ("locale", "en_US"),
                    ("countryCode", &cc),
                    ("deviceType", "BROWSER"),
                    ("platform", "WEB"),
                    ("limit", &limit_str),
                    ("offset", &offset_str),
                ],
            )
            .await?;
        serde_json::from_str(&body)
            .map_err(|e| SoneError::Parse(format!("artist top tracks JSON: {}", e)))
    }

    pub async fn get_artist_view_all(
        &mut self,
        artist_id: u64,
        view_all_path: &str,
        offset: u32,
        limit: u32,
    ) -> Result<Value, SoneError> {
        let cc = self.country_code.clone();
        let id_str = artist_id.to_string();
        let limit_str = limit.to_string();
        let offset_str = offset.to_string();
        // viewAll paths from v2 API are relative like "artist/ARTIST_ALBUMS/view-all?artistId=123"
        // They need the v2 base URL, and may already contain query params
        let url = if view_all_path.starts_with("http") {
            view_all_path.to_string()
        } else {
            let path = view_all_path.trim_start_matches('/');
            format!("{}/{}", TIDAL_API_V2_URL, path)
        };
        // The path may already contain ?artistId=... — reqwest .query() appends correctly
        let body = self
            .api_get_body(
                &url,
                &[
                    ("artistId", &id_str),
                    ("locale", self.locale),
                    ("countryCode", &cc),
                    ("deviceType", "BROWSER"),
                    ("platform", "WEB"),
                    ("limit", &limit_str),
                    ("offset", &offset_str),
                ],
            )
            .await?;
        serde_json::from_str(&body)
            .map_err(|e| SoneError::Parse(format!("artist view-all JSON: {}", e)))
    }

    pub fn parse_album_page(&self, body: &str) -> Result<AlbumPageResponse, SoneError> {
        let json: Value = serde_json::from_str(body)
            .map_err(|e| SoneError::Parse(format!("album page JSON: {}", e)))?;

        let rows = json
            .get("rows")
            .and_then(|r| r.as_array())
            .ok_or_else(|| SoneError::Parse("album page: missing rows".into()))?;

        let mut album: Option<TidalAlbumDetail> = None;
        let mut tracks: Vec<TidalTrack> = Vec::new();
        let mut total_tracks: u32 = 0;
        let mut credits: Vec<TidalCredit> = Vec::new();
        let mut review: Option<TidalReview> = None;
        let mut sections: Vec<AlbumPageSection> = Vec::new();
        let mut vibrant_color: Option<String> = None;
        let mut copyright: Option<String> = None;

        for row in rows {
            let modules = match row.get("modules").and_then(|m| m.as_array()) {
                Some(m) => m,
                None => continue,
            };

            for module in modules {
                let mtype = module.get("type").and_then(|t| t.as_str()).unwrap_or("");

                match mtype {
                    "ALBUM_HEADER" => {
                        if let Some(album_val) = module.get("album") {
                            if let Ok(mut detail) =
                                serde_json::from_value::<TidalAlbumDetail>(album_val.clone())
                            {
                                detail.backfill_artist();
                                copyright = detail.copyright.clone();
                                album = Some(detail);
                            }
                        }
                        // Credits
                        if let Some(creds) = module.get("credits").and_then(|c| c.as_array()) {
                            for c in creds {
                                if let Ok(credit) = serde_json::from_value::<TidalCredit>(c.clone())
                                {
                                    credits.push(credit);
                                }
                            }
                        }
                        // Review
                        if let Some(rev) = module.get("review") {
                            if let Ok(r) = serde_json::from_value::<TidalReview>(rev.clone()) {
                                if r.text.is_some() {
                                    review = Some(r);
                                }
                            }
                        }
                    }
                    "ALBUM_ITEMS" => {
                        if let Some(paged) = module.get("pagedList") {
                            total_tracks = paged
                                .get("totalNumberOfItems")
                                .and_then(|n| n.as_u64())
                                .unwrap_or(0) as u32;

                            if let Some(items) = paged.get("items").and_then(|i| i.as_array()) {
                                for item_wrapper in items {
                                    // Items are wrapped as {item: {...}, type: "track"}
                                    let track_val =
                                        item_wrapper.get("item").unwrap_or(item_wrapper);
                                    if let Ok(mut track) =
                                        serde_json::from_value::<TidalTrack>(track_val.clone())
                                    {
                                        track.backfill_artist();
                                        // Extract vibrant color from first track's album
                                        if vibrant_color.is_none() {
                                            if let Some(ref alb) = track.album {
                                                vibrant_color = alb.vibrant_color.clone();
                                            }
                                        }
                                        tracks.push(track);
                                    }
                                }
                            }
                        }
                    }
                    "ALBUM_LIST" | "ARTIST_LIST" => {
                        let title = module
                            .get("title")
                            .and_then(|t| t.as_str())
                            .unwrap_or("")
                            .to_string();
                        let mut items: Vec<Value> = Vec::new();

                        if let Some(paged) = module.get("pagedList") {
                            if let Some(arr) = paged.get("items").and_then(|i| i.as_array()) {
                                items = arr.clone();
                            }
                        }

                        let api_path = module
                            .get("showMore")
                            .and_then(|sm| sm.get("apiPath"))
                            .and_then(|p| p.as_str())
                            .map(|s| s.to_string());

                        if !items.is_empty() {
                            sections.push(AlbumPageSection {
                                title,
                                section_type: mtype.to_string(),
                                items,
                                api_path,
                            });
                        }
                    }
                    _ => {}
                }
            }
        }

        let album =
            album.ok_or_else(|| SoneError::Parse("album page: no ALBUM_HEADER found".into()))?;

        let video_cover = album.video_cover.clone();

        Ok(AlbumPageResponse {
            album,
            tracks,
            total_tracks,
            vibrant_color,
            video_cover,
            copyright,
            credits,
            review,
            sections,
        })
    }

    pub async fn get_album_page(&mut self, album_id: u64) -> Result<AlbumPageResponse, SoneError> {
        let cc = self.country_code.clone();
        let id_str = album_id.to_string();
        let body = self
            .api_get_body(
                "/pages/album",
                &[
                    ("albumId", &id_str),
                    ("countryCode", &cc),
                    ("locale", self.locale),
                    ("deviceType", "BROWSER"),
                ],
            )
            .await?;
        self.parse_album_page(&body)
    }

    pub async fn get_page(&mut self, api_path: &str) -> Result<HomePageResponse, SoneError> {
        let cc = self.country_code.clone();
        // Route v2 paths (home/*, artist/*, feed/*) through v2 base URL,
        // v1 paths (pages/*) through v1
        let path = if api_path.starts_with("http") {
            api_path.to_string()
        } else {
            let trimmed = api_path.trim_start_matches('/');
            if trimmed.starts_with("pages/") {
                format!("/{}", trimmed)
            } else {
                format!("{}/{}", TIDAL_API_V2_URL, trimmed)
            }
        };
        let is_v2 = path.contains("/v2/");
        let body = if is_v2 {
            self.api_get_body(
                &path,
                &[
                    ("countryCode", &cc),
                    ("locale", self.locale),
                    ("deviceType", "BROWSER"),
                    ("platform", "WEB"),
                ],
            )
            .await?
        } else {
            self.api_get_body(
                &path,
                &[
                    ("countryCode", &cc),
                    ("locale", self.locale),
                    ("deviceType", "BROWSER"),
                ],
            )
            .await?
        };
        let mut json: Value =
            serde_json::from_str(&body).map_err(|e| SoneError::Parse(e.to_string()))?;
        // Some v2 view-alls (Spotlighted Uploads) list nothing unless asked
        // for a page size.
        if is_v2 && path.contains("/view-all") && Self::has_no_items(&json) {
            log::debug!("[get_page] empty view-all, retrying with a limit: {}", path);
            let body = self
                .api_get_body(
                    &path,
                    &[
                        ("countryCode", &cc),
                        ("locale", self.locale),
                        ("deviceType", "BROWSER"),
                        ("platform", "WEB"),
                        ("limit", VIEW_ALL_LIMIT),
                        ("offset", "0"),
                    ],
                )
                .await?;
            json = serde_json::from_str(&body).map_err(|e| SoneError::Parse(e.to_string()))?;
        }
        Self::parse_page_response(&json)
    }

    fn has_no_items(json: &Value) -> bool {
        json.get("items")
            .and_then(|i| i.as_array())
            .is_some_and(|i| i.is_empty())
    }

    /// Resolve the user's artistId from `/v1/users/{id}`. Returns `Ok(None)`
    /// when the account has no associated artist profile.
    pub async fn get_user_artist_id(&mut self, user_id: u64) -> Result<Option<u64>, SoneError> {
        let cc = self.country_code.clone();
        let body = self
            .api_get_body(&format!("/users/{}", user_id), &[("countryCode", &cc)])
            .await?;
        let json: Value = serde_json::from_str(&body).map_err(|e| SoneError::Parse(e.to_string()))?;
        Ok(json.get("artistId").and_then(|v| v.as_u64()))
    }

    /// Full read-only profile. Falls back to a minimal profile (name/handle from
    /// the user record, no artist data) when the account has no artistId.
    pub async fn get_profile(&mut self, user_id: u64) -> Result<Profile, SoneError> {
        let cc = self.country_code.clone();

        let Some(artist_id) = self.get_user_artist_id(user_id).await? else {
            let (name, username) = self.get_user_profile(user_id).await?;
            return Ok(Profile {
                user_id,
                artist_id: None,
                name,
                handle: username,
                bio: None,
                bio_id: None,
                picture_files: Vec::new(),
                artwork_id: None,
                blur_hash: None,
                palette: Vec::new(),
                external_links: Vec::new(),
                fan_count: None,
                public_playlists: Vec::new(),
            });
        };

        let artist_id_str = artist_id.to_string();
        let artist_body = self
            .api_get_body(
                &format!("{}/artists/{}", TIDAL_OPENAPI_URL, artist_id),
                &[
                    ("include", "profileArt,biography,owners"),
                    ("countryCode", &cc),
                ],
            )
            .await?;
        let parts = parse_artist_profile(&artist_body)?;

        let playlists_body = self
            .api_get_body(
                &format!("{}/playlists", TIDAL_OPENAPI_URL),
                &[
                    ("filter[owners.id]", &user_id.to_string()),
                    ("include", "coverArt"),
                    ("countryCode", &cc),
                ],
            )
            .await?;
        let public_playlists = parse_public_playlists(&playlists_body)?;

        let fan_count = self.fetch_fan_count(user_id, &artist_id_str).await.ok();

        Ok(Profile {
            user_id,
            artist_id: Some(artist_id),
            name: parts.name,
            handle: parts.handle,
            bio: parts.bio,
            bio_id: parts.bio_id,
            picture_files: parts.picture_files,
            artwork_id: parts.artwork_id,
            blur_hash: parts.blur_hash,
            palette: parts.palette,
            external_links: parts.external_links,
            fan_count,
            public_playlists,
        })
    }

    /// Best-effort follower/fan count. Tries the social-host profile endpoint
    /// first, then the openapi followers relationship.
    async fn fetch_fan_count(
        &mut self,
        user_id: u64,
        artist_id: &str,
    ) -> Result<u32, SoneError> {
        let primary = self
            .api_get_body(
                &format!("https://api.tidal.com/v2/profiles/{}", user_id),
                &[],
            )
            .await;
        if let Ok(body) = primary {
            if let Ok(json) = serde_json::from_str::<Value>(&body) {
                if let Some(n) = json.get("numberOfFollowers").and_then(|v| v.as_u64()) {
                    return Ok(n as u32);
                }
            }
        }

        let body = self
            .api_get_body(
                &format!(
                    "{}/artists/{}/relationships/followers",
                    TIDAL_OPENAPI_URL, artist_id
                ),
                &[("countryCode", &self.country_code.clone())],
            )
            .await?;
        let json: Value = serde_json::from_str(&body).map_err(|e| SoneError::Parse(e.to_string()))?;
        let count = json
            .get("data")
            .and_then(|d| d.as_array())
            .map(|a| a.len() as u32)
            .ok_or_else(|| SoneError::Parse("followers: missing data array".into()))?;
        Ok(count)
    }

    pub async fn update_artist_meta(
        &self,
        artist_id: u64,
        name: Option<&str>,
        handle: Option<&str>,
        dry_run: bool,
    ) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;
        let body = build_artist_meta_body(artist_id, name, handle, dry_run);
        let (generation, client) = self.client_at()?;
        let request = client
            .patch(format!("{}/artists/{}", TIDAL_OPENAPI_URL, artist_id))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .header("Content-Type", "application/vnd.api+json")
            .header("x-tidal-client-version", TIDAL_CLIENT_VERSION)
            .query(&[("countryCode", self.country_code.as_str())])
            .json(&body);
        let response = self.dispatch(generation, request).await?;
        let status = response.status();
        let body_text = response.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body: body_text,
            });
        }
        Ok(())
    }

    pub async fn update_bio(&self, bio_id: &str, text: &str) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;
        let body = serde_json::json!({
            "data": { "type": "artistBiographies", "id": bio_id, "attributes": { "text": text } }
        });
        let (generation, client) = self.client_at()?;
        let request = client
            .patch(format!("{}/artistBiographies/{}", TIDAL_OPENAPI_URL, bio_id))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .header("Content-Type", "application/vnd.api+json")
            .header("x-tidal-client-version", TIDAL_CLIENT_VERSION)
            .query(&[("countryCode", self.country_code.as_str())])
            .json(&body);
        let response = self.dispatch(generation, request).await?;
        let status = response.status();
        let body_text = response.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body: body_text,
            });
        }
        Ok(())
    }

    pub async fn update_external_links(
        &self,
        artist_id: u64,
        links: Vec<ExternalLink>,
    ) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;
        let body = build_external_links_body(artist_id, &links);
        let (generation, client) = self.client_at()?;
        let request = client
            .patch(format!("{}/artists/{}", TIDAL_OPENAPI_URL, artist_id))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .header("Content-Type", "application/vnd.api+json")
            .header("x-tidal-client-version", TIDAL_CLIENT_VERSION)
            .query(&[("countryCode", self.country_code.as_str())])
            .json(&body);
        let response = self.dispatch(generation, request).await?;
        let status = response.status();
        let body_text = response.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body: body_text,
            });
        }
        Ok(())
    }

    pub async fn upload_profile_picture(
        &self,
        artist_id: u64,
        jpeg_bytes: Vec<u8>,
    ) -> Result<(), SoneError> {
        let artwork_id = self.upload_artwork(&jpeg_bytes).await?;
        self.set_artwork_relationship(&profile_art_url(artist_id), Some(&artwork_id))
            .await
    }

    /// Uploads a square image and waits until it can be attached.
    /// Returns the artwork id, which is not the image uuid covers are served by.
    async fn upload_artwork(&self, image_bytes: &[u8]) -> Result<String, SoneError> {
        use base64::Engine;

        let bytes = normalize_square_jpeg(image_bytes)?;
        let digest = md5::compute(&bytes);
        let hex = format!("{:x}", digest);
        let content_md5 = base64::engine::general_purpose::STANDARD.encode(digest.0);
        let size = bytes.len();

        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;
        let bearer = format!("Bearer {}", tokens.access_token);

        // (1) POST /artworks
        let create_body = serde_json::json!({
            "data": {
                "type": "artworks",
                "attributes": {
                    "mediaType": "IMAGE",
                    "sourceFile": { "md5Hash": hex, "size": size }
                }
            }
        });
        let (generation, client) = self.client_at()?;
        let request = client
            .post(format!("{}/artworks", TIDAL_OPENAPI_URL))
            .header("Authorization", &bearer)
            .header("Content-Type", "application/vnd.api+json")
            .header("x-tidal-client-version", TIDAL_CLIENT_VERSION)
            .query(&[("countryCode", self.country_code.as_str())])
            .json(&create_body);
        let resp = self.dispatch(generation, request).await?;
        let status = resp.status();
        let create_text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body: create_text,
            });
        }
        let create_json: Value =
            serde_json::from_str(&create_text).map_err(|e| SoneError::Parse(e.to_string()))?;
        let artwork_id = create_json
            .get("data")
            .and_then(|d| d.get("id"))
            .and_then(|i| i.as_str())
            .ok_or_else(|| SoneError::Parse("artworks: missing data.id".into()))?
            .to_string();
        let upload_href = create_json
            .pointer("/data/attributes/sourceFile/uploadLink/href")
            .and_then(|h| h.as_str())
            .ok_or_else(|| SoneError::Parse("artworks: missing uploadLink.href".into()))?
            .to_string();

        // (2) S3 PUT — NO Authorization; Content-Type: image/jpeg is REQUIRED.
        let (generation, client) = self.client_at()?;
        let request = client
            .put(&upload_href)
            .header("content-md5", &content_md5)
            .header("Content-Type", "image/jpeg")
            .body(bytes);
        let put = self.dispatch(generation, request).await?;
        let put_status = put.status();
        if !put_status.is_success() {
            let body = put.text().await.unwrap_or_default();
            return Err(SoneError::Api {
                status: put_status.as_u16(),
                body,
            });
        }

        // (3) poll GET /artworks/{id}
        self.poll_artwork_ok(&artwork_id).await?;

        Ok(artwork_id)
    }

    /// Points an artwork relationship at `artwork_id`, or clears it.
    async fn set_artwork_relationship(
        &self,
        url: &str,
        artwork_id: Option<&str>,
    ) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;
        let (generation, client) = self.client_at()?;
        let request = client
            .patch(url)
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .header("Content-Type", "application/vnd.api+json")
            .header("x-tidal-client-version", TIDAL_CLIENT_VERSION)
            .query(&[("countryCode", self.country_code.as_str())])
            .json(&artwork_relationship_body(artwork_id));
        let response = self.dispatch(generation, request).await?;
        let status = response.status();
        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body: response.text().await.unwrap_or_default(),
            });
        }
        Ok(())
    }

    async fn poll_artwork_ok(&self, artwork_id: &str) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;
        let bearer = format!("Bearer {}", tokens.access_token);
        for _ in 0..20 {
            let (generation, client) = self.client_at()?;
            let request = client
                .get(format!("{}/artworks/{}", TIDAL_OPENAPI_URL, artwork_id))
                .header("Authorization", &bearer)
                .header("x-tidal-client-version", TIDAL_CLIENT_VERSION)
                .query(&[("countryCode", self.country_code.as_str())]);
            let resp = self.dispatch(generation, request).await?;
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            if !status.is_success() {
                return Err(SoneError::Api {
                    status: status.as_u16(),
                    body,
                });
            }
            match artwork_status_from_body(&body)? {
                ArtworkPollOutcome::Ok => return Ok(()),
                ArtworkPollOutcome::Pending => {
                    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
                }
                ArtworkPollOutcome::Failed(s) => {
                    return Err(SoneError::Parse(format!(
                        "artwork processing failed: technicalFileStatus={}",
                        s
                    )));
                }
            }
        }
        Err(SoneError::user("profile.pictureTimedOut"))
    }

    pub async fn delete_profile_picture(&self, artist_id: u64) -> Result<(), SoneError> {
        self.set_artwork_relationship(&profile_art_url(artist_id), None)
            .await
    }

    /// Uploads and attaches a playlist cover, or goes back to the automatic one.
    pub async fn set_playlist_cover(
        &self,
        playlist_id: &str,
        image: Option<&[u8]>,
    ) -> Result<(), SoneError> {
        let artwork_id = match image {
            Some(bytes) => Some(self.upload_artwork(bytes).await?),
            None => None,
        };
        self.set_artwork_relationship(&playlist_cover_url(playlist_id), artwork_id.as_deref())
            .await
    }

    pub async fn playlist_has_custom_cover(
        &mut self,
        playlist_id: &str,
    ) -> Result<bool, SoneError> {
        let cc = self.country_code.clone();
        let body = self
            .api_get_body(
                &playlist_cover_url(playlist_id),
                &[("countryCode", &cc), ("include", "coverArt")],
            )
            .await?;
        has_custom_cover(&body)
    }

    /// Fetch the activity feed. `user_id` comes from the caller — `self.tokens`
    /// may carry `None` on the token-import path.
    pub async fn fetch_feed(&mut self, user_id: u64) -> Result<FeedResponse, SoneError> {
        let url = format!("{}/feed/activities", TIDAL_API_V2_URL);
        let country_code = self.country_code.clone();
        let user_id_str = user_id.to_string();

        let body = self
            .api_get_body(
                &url,
                &[
                    ("userId", user_id_str.as_str()),
                    ("countryCode", country_code.as_str()),
                    ("locale", "en_US"),
                    ("deviceType", "BROWSER"),
                    ("platform", "WEB"),
                ],
            )
            .await?;

        let feed = parse_feed_body(&body).map_err(|e| {
            log::error!("[fetch_feed] parse error: {}", e);
            SoneError::Parse(format!("feed parse error: {}", e))
        })?;

        log::debug!(
            "[fetch_feed] items={} unseen={}",
            feed.items.len(),
            feed.unseen_count
        );

        Ok(feed)
    }

    /// Mark every feed activity as seen.
    ///
    /// Hand-rolled because no authenticated PUT helper exists. Two things the GET
    /// path gives for free must be done manually: the v2 client-version header
    /// (v2 returns 400/404 without it), and routing through `self.send` so the
    /// rate gate still applies. An expired token hard-401s with no refresh retry —
    /// callers treat failure as non-fatal.
    pub async fn mark_feed_seen(&self, user_id: u64) -> Result<(), SoneError> {
        let tokens = self.tokens.as_ref().ok_or(SoneError::NotAuthenticated)?;

        log::debug!("[mark_feed_seen] user_id={}", user_id);

        let user_id_str = user_id.to_string();
        let (generation, client) = self.client_at()?;
        let req = client
            .put(format!("{}/feed/activities/seen", TIDAL_API_V2_URL))
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .header("x-tidal-client-version", TIDAL_CLIENT_VERSION)
            .query(&[
                ("userId", user_id_str.as_str()),
                ("countryCode", self.country_code.as_str()),
            ]);
        let response = self.send(generation, req).await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        log::debug!(
            "[mark_feed_seen] status={}, body={}",
            status,
            &body[..body.len().min(500)]
        );

        if !status.is_success() {
            return Err(SoneError::Api {
                status: status.as_u16(),
                body,
            });
        }

        Ok(())
    }
}

// ==================== Profile ====================

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ProfileArtFile {
    pub href: String,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ExternalLink {
    pub href: String,
    pub link_type: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ProfilePlaylist {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub access_type: Option<String>,
    #[serde(default)]
    pub number_of_tracks: Option<u32>,
    #[serde(default)]
    pub cover_url: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub user_id: u64,
    #[serde(default)]
    pub artist_id: Option<u64>,
    pub name: String,
    #[serde(default)]
    pub handle: Option<String>,
    #[serde(default)]
    pub bio: Option<String>,
    #[serde(default)]
    pub bio_id: Option<String>,
    pub picture_files: Vec<ProfileArtFile>,
    #[serde(default)]
    pub artwork_id: Option<String>,
    #[serde(default)]
    pub blur_hash: Option<String>,
    pub palette: Vec<String>,
    pub external_links: Vec<ExternalLink>,
    #[serde(default)]
    pub fan_count: Option<u32>,
    pub public_playlists: Vec<ProfilePlaylist>,
}

/// Parsed pieces of the openapi `/artists/{id}` JSON:API response, before they
/// are merged into a `Profile`.
#[derive(Debug, Clone)]
pub struct ArtistProfileParts {
    pub name: String,
    pub handle: Option<String>,
    pub bio: Option<String>,
    pub bio_id: Option<String>,
    pub picture_files: Vec<ProfileArtFile>,
    pub artwork_id: Option<String>,
    pub blur_hash: Option<String>,
    pub palette: Vec<String>,
    pub external_links: Vec<ExternalLink>,
}

/// Find an entry in a JSON:API `included[]` array matching `type` + `id`.
fn resolve_included<'a>(included: &'a [Value], typ: &str, id: &str) -> Option<&'a Value> {
    included.iter().find(|e| {
        e.get("type").and_then(|t| t.as_str()) == Some(typ)
            && e.get("id").and_then(|i| i.as_str()) == Some(id)
    })
}

/// Pull `{href, meta:{width,height}}` art files out of an `artworks` included
/// object, sorted DESC by width.
fn art_files_from_artwork(artwork: &Value) -> Vec<ProfileArtFile> {
    let mut files: Vec<ProfileArtFile> = artwork
        .get("attributes")
        .and_then(|a| a.get("files"))
        .and_then(|f| f.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|f| {
                    let href = f.get("href").and_then(|h| h.as_str())?.to_string();
                    let meta = f.get("meta");
                    let width = meta
                        .and_then(|m| m.get("width"))
                        .and_then(|w| w.as_u64())
                        .map(|w| w as u32);
                    let height = meta
                        .and_then(|m| m.get("height"))
                        .and_then(|h| h.as_u64())
                        .map(|h| h as u32);
                    Some(ProfileArtFile {
                        href,
                        width,
                        height,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    files.sort_by_key(|f| std::cmp::Reverse(f.width.unwrap_or(0)));
    files
}

fn parse_artist_profile(body: &str) -> Result<ArtistProfileParts, SoneError> {
    let json: Value = serde_json::from_str(body).map_err(|e| SoneError::Parse(e.to_string()))?;
    let data = json
        .get("data")
        .ok_or_else(|| SoneError::Parse("artist profile: missing data".into()))?;
    let attrs = data.get("attributes");

    let name = attrs
        .and_then(|a| a.get("name"))
        .and_then(|n| n.as_str())
        .unwrap_or_default()
        .to_string();
    let handle = attrs
        .and_then(|a| a.get("handle"))
        .and_then(|h| h.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    let external_links = attrs
        .and_then(|a| a.get("externalLinks"))
        .and_then(|l| l.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let href = item.get("href").and_then(|h| h.as_str())?.to_string();
                    let link_type = item
                        .get("meta")
                        .and_then(|m| m.get("type"))
                        .and_then(|t| t.as_str())
                        .unwrap_or_default()
                        .to_string();
                    Some(ExternalLink { href, link_type })
                })
                .collect()
        })
        .unwrap_or_default();

    let empty: Vec<Value> = Vec::new();
    let included = json
        .get("included")
        .and_then(|i| i.as_array())
        .unwrap_or(&empty);

    let relationships = data.get("relationships");

    // profileArt is to-many: take data[0].
    let (picture_files, artwork_id, blur_hash, palette) = relationships
        .and_then(|r| r.get("profileArt"))
        .and_then(|p| p.get("data"))
        .and_then(|d| d.as_array())
        .and_then(|arr| arr.first())
        .and_then(|first| {
            let id = first.get("id").and_then(|i| i.as_str())?;
            let artwork = resolve_included(included, "artworks", id)?;
            let aid = Some(id.to_string());
            let bh = artwork
                .get("attributes")
                .and_then(|a| a.get("blurHash"))
                .and_then(|b| b.as_str())
                .map(String::from);
            let pal = artwork
                .get("attributes")
                .and_then(|a| a.get("palette"))
                .and_then(|p| p.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|c| c.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            Some((art_files_from_artwork(artwork), aid, bh, pal))
        })
        .unwrap_or((Vec::new(), None, None, Vec::new()));

    // biography is to-one.
    let (bio, bio_id) = relationships
        .and_then(|r| r.get("biography"))
        .and_then(|b| b.get("data"))
        .and_then(|d| {
            let id = d.get("id").and_then(|i| i.as_str())?;
            let bio_obj = resolve_included(included, "artistBiographies", id)?;
            let text = bio_obj
                .get("attributes")
                .and_then(|a| a.get("text"))
                .and_then(|t| t.as_str())
                .filter(|s| !s.is_empty())
                .map(String::from);
            Some((text, Some(id.to_string())))
        })
        .unwrap_or((None, None));

    Ok(ArtistProfileParts {
        name,
        handle,
        bio,
        bio_id,
        picture_files,
        artwork_id,
        blur_hash,
        palette,
        external_links,
    })
}

fn build_artist_meta_body(
    artist_id: u64,
    name: Option<&str>,
    handle: Option<&str>,
    dry_run: bool,
) -> Value {
    let mut attributes = serde_json::Map::new();
    if let Some(n) = name {
        attributes.insert("name".into(), Value::String(n.to_string()));
    }
    if let Some(h) = handle {
        attributes.insert("handle".into(), Value::String(h.to_string()));
    }
    let mut body = serde_json::json!({
        "data": {
            "type": "artists",
            "id": artist_id.to_string(),
            "attributes": Value::Object(attributes),
        }
    });
    if dry_run {
        body["meta"] = serde_json::json!({ "dryRun": true });
    }
    body
}

fn build_external_links_body(artist_id: u64, links: &[ExternalLink]) -> Value {
    let items: Vec<Value> = links
        .iter()
        .map(|l| serde_json::json!({ "href": l.href, "meta": { "type": l.link_type } }))
        .collect();
    serde_json::json!({
        "data": {
            "type": "artists",
            "id": artist_id.to_string(),
            "attributes": { "externalLinks": items },
        }
    })
}

fn profile_art_url(artist_id: u64) -> String {
    format!("{TIDAL_OPENAPI_URL}/artists/{artist_id}/relationships/profileArt")
}

fn playlist_cover_url(playlist_id: &str) -> String {
    format!("{TIDAL_OPENAPI_URL}/playlists/{playlist_id}/relationships/coverArt")
}

fn artwork_relationship_body(artwork_id: Option<&str>) -> Value {
    let data: Vec<Value> = artwork_id
        .map(|id| serde_json::json!({ "type": "artworks", "id": id }))
        .into_iter()
        .collect();
    serde_json::json!({ "data": data })
}

/// Only uploaded covers carry a `sourceFile`; automatic ones don't.
fn has_custom_cover(body: &str) -> Result<bool, SoneError> {
    let json: Value = serde_json::from_str(body).map_err(|e| SoneError::Parse(e.to_string()))?;
    Ok(json
        .get("included")
        .and_then(|i| i.as_array())
        .is_some_and(|included| {
            included
                .iter()
                .any(|a| a.pointer("/attributes/sourceFile").is_some_and(|f| !f.is_null()))
        }))
}

#[derive(Debug)]
enum ArtworkPollOutcome {
    Ok,
    Pending,
    Failed(String),
}

fn artwork_status_from_body(body: &str) -> Result<ArtworkPollOutcome, SoneError> {
    let json: Value = serde_json::from_str(body).map_err(|e| SoneError::Parse(e.to_string()))?;
    let status = json
        .get("data")
        .and_then(|d| d.get("attributes"))
        .and_then(|a| a.get("sourceFile"))
        .and_then(|s| s.get("status"))
        .and_then(|s| s.get("technicalFileStatus"))
        .and_then(|s| s.as_str())
        .ok_or_else(|| SoneError::Parse("artwork: missing technicalFileStatus".into()))?;
    match status {
        "OK" => Ok(ArtworkPollOutcome::Ok),
        "UPLOAD_REQUESTED" | "PROCESSING" => Ok(ArtworkPollOutcome::Pending),
        other => Ok(ArtworkPollOutcome::Failed(other.to_string())),
    }
}

fn normalize_square_jpeg(bytes: &[u8]) -> Result<Vec<u8>, SoneError> {
    let img = image::load_from_memory(bytes)
        .map_err(|e| SoneError::Parse(format!("decode image: {}", e)))?;
    let (w, h) = (img.width(), img.height());
    let side = w.min(h);
    let x = (w - side) / 2;
    let y = (h - side) / 2;
    let mut square = img.crop_imm(x, y, side, side);
    if side > 1280 {
        square = square.resize(1280, 1280, image::imageops::FilterType::Lanczos3);
    }
    let mut out = std::io::Cursor::new(Vec::new());
    square
        .to_rgb8()
        .write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(
            &mut out, 90,
        ))
        .map_err(|e| SoneError::Parse(format!("encode jpeg: {}", e)))?;
    Ok(out.into_inner())
}

/// Pick the file href closest to ~320px wide from an `artworks` included object.
fn cover_url_320(artwork: &Value) -> Option<String> {
    let files = art_files_from_artwork(artwork);
    files
        .iter()
        .min_by_key(|f| (f.width.unwrap_or(0) as i64 - 320).abs())
        .map(|f| f.href.clone())
}

fn parse_public_playlists(body: &str) -> Result<Vec<ProfilePlaylist>, SoneError> {
    let json: Value = serde_json::from_str(body).map_err(|e| SoneError::Parse(e.to_string()))?;
    let empty: Vec<Value> = Vec::new();
    let data = json
        .get("data")
        .and_then(|d| d.as_array())
        .unwrap_or(&empty);
    let included = json
        .get("included")
        .and_then(|i| i.as_array())
        .unwrap_or(&empty);

    let mut out = Vec::new();
    for pl in data {
        let attrs = pl.get("attributes");
        let access_type = attrs
            .and_then(|a| a.get("accessType"))
            .and_then(|t| t.as_str())
            .map(String::from);
        if access_type.as_deref() != Some("PUBLIC") {
            continue;
        }
        let id = pl
            .get("id")
            .and_then(|i| i.as_str())
            .unwrap_or_default()
            .to_string();
        let title = attrs
            .and_then(|a| a.get("name"))
            .and_then(|n| n.as_str())
            .unwrap_or_default()
            .to_string();
        let number_of_tracks = attrs
            .and_then(|a| a.get("numberOfItems"))
            .and_then(|n| n.as_u64())
            .map(|n| n as u32);
        let cover_url = pl
            .get("relationships")
            .and_then(|r| r.get("coverArt"))
            .and_then(|c| c.get("data"))
            .and_then(|d| d.as_array())
            .and_then(|arr| arr.first())
            .and_then(|first| first.get("id").and_then(|i| i.as_str()))
            .and_then(|aid| resolve_included(included, "artworks", aid))
            .and_then(cover_url_320);
        out.push(ProfilePlaylist {
            id,
            title,
            access_type,
            number_of_tracks,
            cover_url,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod home_tab_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn search_parses_video_section() {
        let body = json!({
            "tracks": { "items": [] },
            "videos": { "items": [
                { "id": 111, "title": "A Music Video", "duration": 215,
                  "imageId": "abc", "artists": [{ "id": 5, "name": "Some Artist" }] },
                { "id": 222, "title": "Another" }
            ]}
        })
        .to_string();
        let res = TidalClient::parse_search_response(&body, "q", "test").expect("parses");
        assert_eq!(res.videos.len(), 2);
        assert_eq!(res.videos[0].id, 111);
        assert_eq!(res.videos[0].title, "A Music Video");
        // A missing videos section yields an empty vec, never an error.
        let none = TidalClient::parse_search_response(
            &json!({ "tracks": { "items": [] } }).to_string(),
            "q",
            "test",
        )
        .expect("parses");
        assert!(none.videos.is_empty());
    }

    #[test]
    fn direct_hit_parses_video_type() {
        let item = json!({
            "type": "VIDEOS",
            "value": { "id": 999, "title": "Top Video", "duration": 180,
                       "imageId": "img-uuid", "artists": [{ "id": 1, "name": "Star" }] }
        });
        let hit = DirectHitItem::from_typed_value(&item).expect("video hit parses");
        assert_eq!(hit.hit_type, "VIDEOS");
        assert_eq!(hit.id, Some(999));
        assert_eq!(hit.title.as_deref(), Some("Top Video"));
        assert_eq!(hit.image.as_deref(), Some("img-uuid"));
        assert_eq!(hit.artist_name.as_deref(), Some("Star"));
        assert_eq!(hit.duration, Some(180));
    }

    #[test]
    fn parses_tabs_from_vibes() {
        let body = json!({
            "header": { "vibes": { "items": [
                { "name": "For you", "type": "STATIC" },
                { "name": "Staff Picks", "type": "EDITORIAL" },
                { "name": "Uploads", "type": "UPLOADS" }
            ]}},
            "items": []
        });
        let tabs = TidalClient::parse_home_tabs(&body);
        assert_eq!(tabs.len(), 3);
        assert_eq!(tabs[0].name, "For you");
        assert_eq!(tabs[0].tab_type, "STATIC");
        assert_eq!(tabs[2].tab_type, "UPLOADS");
    }

    #[test]
    fn returns_empty_when_no_vibes() {
        let body = json!({ "items": [] });
        assert!(TidalClient::parse_home_tabs(&body).is_empty());
    }

    #[test]
    fn parse_playlist_items_tolerates_null_or_missing_duration() {
        let items = vec![
            serde_json::json!({ "type": "track", "item": { "id": 1, "title": "A", "duration": 100 } }),
            serde_json::json!({ "type": "video", "item": { "id": 2, "title": "V", "duration": null } }),
            serde_json::json!({ "type": "video", "item": { "id": 3, "title": "V2" } }),
        ];
        let out = super::parse_playlist_items(items).expect("must not abort on null duration");
        assert_eq!(out.len(), 3, "no item should be dropped");
        assert_eq!(out[1].duration, 0);
        assert_eq!(out[2].duration, 0);
    }

    #[test]
    fn playlist_item_removal_body_names_the_entry() {
        let entry = super::PlaylistEntryRef {
            track_id: 7,
            item_id: "abb75ff9-951f-4d14-b6f2-ae1264c5c8e1".to_string(),
            item_type: Some("track".to_string()),
            index: None,
            added_at: None,
        };
        assert_eq!(
            super::playlist_item_removal_body(&entry),
            json!({ "data": [{
                "id": "7",
                "type": "tracks",
                "meta": { "itemId": "abb75ff9-951f-4d14-b6f2-ae1264c5c8e1" }
            }] })
        );
        let video = super::PlaylistEntryRef {
            item_type: Some("video".to_string()),
            ..entry
        };
        let body = super::playlist_item_removal_body(&video);
        assert_eq!(body["data"][0]["type"], "videos");
    }

    #[test]
    fn parse_playlist_items_keeps_the_entry_id() {
        let items = vec![json!({
            "type": "track",
            "item": { "id": 7, "title": "T", "duration": 1, "itemUuid": "u-1", "index": 100000 }
        })];
        let out = super::parse_playlist_items(items).expect("parses");
        assert_eq!(out[0].item_uuid.as_deref(), Some("u-1"));
    }

    #[test]
    fn parse_v1_module_skips_featured_promotions() {
        let module = serde_json::json!({
            "type": "FEATURED_PROMOTIONS",
            "pagedList": { "items": [ { "header": "X", "artifactId": "1", "type": "PLAYLIST" } ] }
        });
        assert!(
            super::TidalClient::parse_v1_module(&module).is_none(),
            "FEATURED_PROMOTIONS must be skipped, not rendered as cards"
        );
    }

    #[test]
    fn parse_v1_module_keeps_multiple_top_promotions() {
        let module = serde_json::json!({
            "type": "MULTIPLE_TOP_PROMOTIONS",
            "title": "Featured",
            "pagedList": { "items": [ { "header": "X", "artifactId": "1", "type": "PLAYLIST" } ] }
        });
        assert!(super::TidalClient::parse_v1_module(&module).is_some());
    }

    #[test]
    fn artist_structs_carry_artwork_fallback_fields() {
        let body = json!({
            "id": 42,
            "name": "Killigrew",
            "picture": null,
            "artworkId": "art-1",
            "selectedAlbumCoverFallback": "cover-1"
        })
        .to_string();

        let artist: TidalArtist = serde_json::from_str(&body).expect("parses");
        assert_eq!(artist.picture, None);
        assert_eq!(artist.artwork_id.as_deref(), Some("art-1"));
        assert_eq!(
            artist.selected_album_cover_fallback.as_deref(),
            Some("cover-1")
        );

        let detail: TidalArtistDetail = serde_json::from_str(&body).expect("parses");
        assert_eq!(detail.artwork_id.as_deref(), Some("art-1"));
        assert_eq!(
            detail.selected_album_cover_fallback.as_deref(),
            Some("cover-1")
        );

        // Absent fields must not fail the parse.
        let bare = json!({ "id": 1, "name": "Bare" }).to_string();
        let bare_artist: TidalArtist = serde_json::from_str(&bare).expect("parses");
        assert_eq!(bare_artist.artwork_id, None);
        assert_eq!(bare_artist.selected_album_cover_fallback, None);
    }

    #[test]
    fn direct_hit_artist_carries_artwork_fallback() {
        let item = json!({
            "type": "ARTISTS",
            "value": {
                "id": 7,
                "name": "Jacoo",
                "picture": null,
                "artworkId": "art-9",
                "selectedAlbumCoverFallback": "cover-9"
            }
        });
        let hit = DirectHitItem::from_typed_value(&item).expect("artist hit parses");
        assert_eq!(hit.picture, None);
        assert_eq!(hit.artwork_id.as_deref(), Some("art-9"));
        assert_eq!(
            hit.selected_album_cover_fallback.as_deref(),
            Some("cover-9")
        );
    }

    #[test]
    fn v2_section_keeps_context_header_unwrapped() {
        let section = json!({
            "type": "HORIZONTAL_LIST_WITH_CONTEXT",
            "moduleId": "BECAUSE_YOU_LISTENED_TO_ALBUM",
            "title": "Because you listened to",
            "header": { "type": "ALBUM", "data": { "id": 7, "title": "Source Album" } },
            "items": [{ "type": "ALBUM", "data": { "id": 8, "title": "Suggestion" } }]
        });
        let sec = TidalClient::parse_v2_section(&section).expect("section parses");
        let header = sec.header.expect("header kept");
        assert_eq!(header["id"], 7);
        assert_eq!(header["title"], "Source Album");
        assert_eq!(header["_itemType"], "ALBUM");
        assert_eq!(sec.items[0]["_itemType"], "ALBUM");

        let plain = json!({ "type": "HORIZONTAL_LIST", "title": "Row", "items": [] });
        assert!(TidalClient::parse_v2_section(&plain).unwrap().header.is_none());
    }

    #[test]
    fn v2_section_keeps_module_id() {
        let section = json!({
            "type": "HORIZONTAL_LIST",
            "moduleId": "CONTINUE_LISTEN_TO",
            "title": "Ostatnio odtwarzane",
            "items": [{ "type": "ALBUM", "data": { "id": 8, "title": "Album" } }]
        });
        let sec = TidalClient::parse_v2_section(&section).expect("section parses");
        assert_eq!(sec.module_id.as_deref(), Some("CONTINUE_LISTEN_TO"));
        assert_eq!(
            serde_json::to_value(&sec).unwrap()["moduleId"],
            "CONTINUE_LISTEN_TO"
        );
    }

    #[test]
    fn saved_section_without_module_id_still_loads() {
        let sec: super::HomePageSection = serde_json::from_value(json!({
            "title": "Recently played",
            "sectionType": "COMPACT_GRID_CARD",
            "items": []
        }))
        .expect("section loads");
        assert_eq!(sec.module_id, None);
    }

    fn entry_ref(track_id: u64, item_id: &str, index: Option<u32>) -> super::PlaylistEntryRef {
        super::PlaylistEntryRef {
            track_id,
            item_id: item_id.to_string(),
            item_type: None,
            index,
            added_at: None,
        }
    }

    fn removed(track_id: u64, index: u32) -> super::RemovedEntry {
        super::RemovedEntry {
            track_id,
            item_type: None,
            added_at: None,
            index,
        }
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    type PlanView<'a> = Vec<(Option<&'a str>, Vec<(u64, u32)>)>;

    fn plan_ids(plan: &[(Option<String>, Vec<super::RemovedEntry>)]) -> PlanView<'_> {
        plan.iter()
            .map(|(pos, group)| {
                (
                    pos.as_deref(),
                    group.iter().map(|e| (e.track_id, e.index)).collect(),
                )
            })
            .collect()
    }

    fn cur(v: &[&str]) -> Vec<Option<String>> {
        v.iter().map(|s| Some(s.to_string())).collect()
    }

    #[derive(Default)]
    struct StubPlaylist {
        entries: Vec<Value>,
        fail_delete_call: Option<usize>,
        fail_insert_call: Option<usize>,
        fail_move_call: Option<usize>,
        log: std::sync::Mutex<Vec<String>>,
        deleted: std::sync::Mutex<Vec<Vec<String>>>,
        inserted: std::sync::Mutex<Vec<(Option<String>, Vec<u64>)>>,
        moved: std::sync::Mutex<Vec<(Option<String>, Vec<String>)>>,
    }

    impl StubPlaylist {
        fn with_entries(n: usize) -> Self {
            let entries = (0..n)
                .map(|i| {
                    json!({ "type": "track", "item": {
                        "id": 1000 + i, "title": "T", "duration": 1,
                        "itemUuid": format!("u{}", i),
                        "dateAdded": "2024-05-01T10:00:00.000+0000"
                    }})
                })
                .collect();
            StubPlaylist {
                entries,
                ..Default::default()
            }
        }

        fn calls(&self, prefix: &str) -> usize {
            let log = self.log.lock().unwrap();
            log.iter().filter(|l| l.starts_with(prefix)).count()
        }
    }

    fn rate_limited() -> SoneError {
        SoneError::Api {
            status: 429,
            body: String::new(),
        }
    }

    impl super::PlaylistItemsApi for StubPlaylist {
        async fn page(
            &self,
            offset: u32,
            limit: u32,
        ) -> Result<super::PlaylistSlotsPage, SoneError> {
            self.log.lock().unwrap().push(format!("page {}", offset));
            let start = (offset as usize).min(self.entries.len());
            let end = (start + limit as usize).min(self.entries.len());
            Ok(super::PlaylistSlotsPage {
                slots: super::playlist_slots(&self.entries[start..end]),
                total: self.entries.len() as u32,
            })
        }

        async fn delete(&self, entries: &[super::PlaylistEntryRef]) -> Result<(), SoneError> {
            self.log
                .lock()
                .unwrap()
                .push(format!("delete {}", entries.len()));
            if self.fail_delete_call == Some(self.calls("delete")) {
                return Err(rate_limited());
            }
            self.deleted
                .lock()
                .unwrap()
                .push(entries.iter().map(|e| e.item_id.clone()).collect());
            Ok(())
        }

        async fn insert(
            &self,
            items: &[super::RemovedEntry],
            position_before: Option<&str>,
        ) -> Result<(), SoneError> {
            self.log
                .lock()
                .unwrap()
                .push(format!("insert {}", items.len()));
            if self.fail_insert_call == Some(self.calls("insert")) {
                return Err(rate_limited());
            }
            self.inserted.lock().unwrap().push((
                position_before.map(str::to_string),
                items.iter().map(|e| e.track_id).collect(),
            ));
            Ok(())
        }

        async fn move_items(
            &self,
            entries: &[super::PlaylistEntryRef],
            position_before: Option<&str>,
        ) -> Result<(), SoneError> {
            self.log
                .lock()
                .unwrap()
                .push(format!("move {}", entries.len()));
            if self.fail_move_call == Some(self.calls("move")) {
                return Err(rate_limited());
            }
            self.moved.lock().unwrap().push((
                position_before.map(str::to_string),
                entries.iter().map(|e| e.item_id.clone()).collect(),
            ));
            Ok(())
        }
    }

    fn move_step(item_ids: &[&str], before: Option<&str>) -> super::PlaylistMoveStep {
        super::PlaylistMoveStep {
            entries: item_ids
                .iter()
                .enumerate()
                .map(|(i, id)| entry_ref(i as u64 + 1, id, None))
                .collect(),
            position_before: before.map(str::to_string),
        }
    }

    #[test]
    fn playlist_items_move_body_targets_entry() {
        let mut video = entry_ref(2, "b", None);
        video.item_type = Some("video".to_string());
        let body = super::playlist_items_move_body(&[entry_ref(1, "a", None), video], Some("x"));
        assert_eq!(
            body,
            json!({
                "data": [
                    { "id": "1", "type": "tracks", "meta": { "itemId": "a" } },
                    { "id": "2", "type": "videos", "meta": { "itemId": "b" } }
                ],
                "meta": { "positionBefore": "x" }
            })
        );
    }

    #[test]
    fn playlist_items_move_body_to_end_has_no_meta() {
        let body = super::playlist_items_move_body(&[entry_ref(1, "a", None)], None);
        assert!(body.get("meta").is_none());
        assert_eq!(body["data"][0]["meta"]["itemId"], "a");
    }

    #[tokio::test]
    async fn move_splits_into_chunks_of_20_before_the_same_target() {
        let stub = StubPlaylist::default();
        let names: Vec<String> = (0..45).map(|i| format!("m{}", i)).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let outcome = super::move_entries_via(&stub, &[move_step(&refs, Some("t"))]).await;
        assert_eq!(outcome.moved, 45);
        assert!(outcome.error.is_none());
        let moved = stub.moved.lock().unwrap().clone();
        let sizes: Vec<usize> = moved.iter().map(|(_, ids)| ids.len()).collect();
        assert_eq!(sizes, [20, 20, 5]);
        assert!(moved.iter().all(|(pos, _)| pos.as_deref() == Some("t")));
        let order: Vec<String> = moved.into_iter().flat_map(|(_, ids)| ids).collect();
        assert_eq!(order, names);
    }

    #[tokio::test]
    async fn move_runs_steps_in_order() {
        let stub = StubPlaylist::default();
        let steps = [
            move_step(&["a1", "a2"], Some("t1")),
            move_step(&["b1"], None),
        ];
        let outcome = super::move_entries_via(&stub, &steps).await;
        assert_eq!(outcome.moved, 3);
        assert!(outcome.error.is_none());
        assert_eq!(
            *stub.moved.lock().unwrap(),
            vec![
                (Some("t1".to_string()), ids(&["a1", "a2"])),
                (None, ids(&["b1"])),
            ]
        );
    }

    #[tokio::test]
    async fn move_drops_repeated_entry_ids() {
        let stub = StubPlaylist::default();
        let steps = [
            move_step(&["a", "b", "a"], Some("t1")),
            move_step(&["b", "c"], None),
        ];
        let outcome = super::move_entries_via(&stub, &steps).await;
        assert_eq!(outcome.moved, 3);
        assert_eq!(
            *stub.moved.lock().unwrap(),
            vec![
                (Some("t1".to_string()), ids(&["a", "b"])),
                (None, ids(&["c"])),
            ]
        );
    }

    #[tokio::test]
    async fn move_refuses_target_inside_moved_set() {
        let stub = StubPlaylist::default();
        let steps = [
            move_step(&["a"], Some("t")),
            move_step(&["b", "c"], Some("c")),
        ];
        let outcome = super::move_entries_via(&stub, &steps).await;
        assert_eq!(outcome.moved, 0);
        assert!(outcome.error.is_some());
        assert!(stub.log.lock().unwrap().is_empty(), "nothing may be sent");
    }

    #[tokio::test]
    async fn move_stops_at_first_failed_chunk() {
        let stub = StubPlaylist {
            fail_move_call: Some(2),
            ..Default::default()
        };
        let names: Vec<String> = (0..45).map(|i| format!("m{}", i)).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let outcome = super::move_entries_via(&stub, &[move_step(&refs, Some("t"))]).await;
        assert_eq!(outcome.moved, 20);
        assert!(outcome.error.is_some());
        assert_eq!(
            *stub.log.lock().unwrap(),
            ["move 20", "move 20"],
            "chunk 3 must never be sent"
        );
    }

    #[test]
    fn removal_body_lists_every_entry() {
        let mut video = entry_ref(2, "i2", None);
        video.item_type = Some("video".to_string());
        let refs = vec![entry_ref(1, "i1", None), entry_ref(3, "i3", None), video];
        let body = super::playlist_items_removal_body(&[
            refs[0].clone(),
            refs[1].clone(),
            refs[2].clone(),
        ]);
        let data = body["data"].as_array().unwrap();
        assert_eq!(data.len(), 3);
        let types: Vec<&str> = data.iter().map(|d| d["type"].as_str().unwrap()).collect();
        assert_eq!(types, ["tracks", "tracks", "videos"]);
        for (d, r) in data.iter().zip(&refs) {
            assert_eq!(d["meta"]["itemId"], r.item_id.as_str());
            assert_eq!(d["id"], r.track_id.to_string());
        }
    }

    #[test]
    fn insert_body_carries_position_and_dates() {
        let mut dated = removed(5, 0);
        dated.added_at = Some("2024-05-01T10:00:00.000+0000".to_string());
        let mut video = removed(6, 1);
        video.item_type = Some("video".to_string());
        let body = super::playlist_items_insert_body(&[dated, video], Some("before-id"));
        assert_eq!(body["meta"]["positionBefore"], "before-id");
        assert_eq!(body["meta"]["onDuplicates"], "ADD");
        assert_eq!(body["data"][0]["id"], "5");
        assert_eq!(body["data"][0]["type"], "tracks");
        assert_eq!(
            body["data"][0]["meta"]["addedAt"],
            "2024-05-01T10:00:00.000+00:00"
        );
        assert_eq!(body["data"][1]["type"], "videos");
        assert!(body["data"][1]
            .get("meta")
            .and_then(|m| m.get("addedAt"))
            .is_none());

        let mut garbage = removed(7, 0);
        garbage.added_at = Some("last tuesday".to_string());
        let body = super::playlist_items_insert_body(&[garbage], None);
        assert!(body["meta"].get("positionBefore").is_none());
        assert_eq!(body["meta"]["onDuplicates"], "ADD");
        assert!(body["data"][0]
            .get("meta")
            .and_then(|m| m.get("addedAt"))
            .is_none());

        let mut zulu = removed(8, 0);
        zulu.added_at = Some("2024-05-01T10:00:00Z".to_string());
        let body = super::playlist_items_insert_body(&[zulu], None);
        assert_eq!(body["data"][0]["meta"]["addedAt"], "2024-05-01T10:00:00Z");
    }

    #[test]
    fn restore_plan_reinserts_at_original_indices() {
        // original [x, a, y, z, b, c]
        let gone = vec![removed(30, 3), removed(10, 0), removed(20, 2)];
        let plan = super::plan_restore(&gone, &cur(&["a", "b", "c"]));
        assert_eq!(
            plan_ids(&plan),
            vec![
                (Some("a"), vec![(10, 0)]),
                (Some("b"), vec![(20, 2), (30, 3)]),
            ]
        );
    }

    #[test]
    fn restore_plan_appends_past_the_end() {
        // original [a, b, x, y]
        let gone = vec![removed(10, 2), removed(20, 3)];
        let plan = super::plan_restore(&gone, &cur(&["a", "b"]));
        assert_eq!(plan_ids(&plan), vec![(None, vec![(10, 2), (20, 3)])]);
    }

    #[test]
    fn chunks_of_fifty() {
        let items: Vec<u32> = (0..120).collect();
        let sizes: Vec<usize> = super::chunked(&items, 50).map(|c| c.len()).collect();
        assert_eq!(sizes, [50, 50, 20]);
    }

    #[tokio::test]
    async fn repeated_entries_are_sent_once() {
        let stub = StubPlaylist::default();
        let refs = vec![
            entry_ref(1, "e1", Some(0)),
            entry_ref(2, "e2", Some(1)),
            entry_ref(1, "e1", Some(0)),
        ];
        let outcome = super::remove_entries_via(&stub, &refs).await;
        assert!(outcome.error.is_none());
        assert_eq!(outcome.removed.len(), 2);
        assert_eq!(*stub.deleted.lock().unwrap(), vec![ids(&["e1", "e2"])]);
    }

    #[tokio::test]
    async fn two_copies_of_one_song_stay_distinct() {
        let refs = vec![
            entry_ref(9, "copy-1", Some(0)),
            entry_ref(9, "copy-2", Some(4)),
        ];
        let body = super::playlist_items_removal_body(&refs);
        let data = body["data"].as_array().unwrap();
        assert_eq!(data.len(), 2);
        assert_eq!(data[0]["id"], "9");
        assert_eq!(data[1]["id"], "9");
        assert_eq!(data[0]["meta"]["itemId"], "copy-1");
        assert_eq!(data[1]["meta"]["itemId"], "copy-2");

        let stub = StubPlaylist::default();
        let outcome = super::remove_entries_via(&stub, &refs).await;
        let idx: Vec<u32> = outcome.removed.iter().map(|r| r.index).collect();
        assert_eq!(idx, [0, 4]);
        assert_eq!(
            *stub.deleted.lock().unwrap(),
            vec![ids(&["copy-1", "copy-2"])]
        );
    }

    #[test]
    fn restore_plan_puts_each_copy_back_in_its_own_place() {
        // original [s, a, s, b]
        let gone = vec![removed(7, 2), removed(7, 0)];
        let plan = super::plan_restore(&gone, &cur(&["a", "b"]));
        assert_eq!(
            plan_ids(&plan),
            vec![(Some("a"), vec![(7, 0)]), (Some("b"), vec![(7, 2)])]
        );
    }

    #[tokio::test]
    async fn partial_failure_reports_what_landed() {
        let stub = StubPlaylist {
            fail_delete_call: Some(2),
            ..Default::default()
        };
        let refs: Vec<_> = (0..120)
            .map(|i| entry_ref(i, &format!("u{}", i), Some(i as u32)))
            .collect();
        let outcome = super::remove_entries_via(&stub, &refs).await;
        assert_eq!(outcome.removed.len(), 50);
        assert!(outcome.error.is_some());
        let log = stub.log.lock().unwrap().clone();
        assert_eq!(
            log,
            ["delete 50", "delete 50"],
            "chunk 3 must never be sent"
        );
    }

    #[tokio::test]
    async fn indices_come_from_one_snapshot() {
        let stub = StubPlaylist::with_entries(150);
        let refs = vec![entry_ref(1120, "u120", None), entry_ref(1010, "u10", None)];
        let outcome = super::remove_entries_via(&stub, &refs).await;
        assert!(outcome.error.is_none());
        assert_eq!(
            *stub.log.lock().unwrap(),
            ["page 0", "page 100", "delete 2"],
            "all pages are fetched before the first delete"
        );
        let got: Vec<(u64, u32)> = outcome
            .removed
            .iter()
            .map(|r| (r.track_id, r.index))
            .collect();
        assert_eq!(got, [(1120, 120), (1010, 10)]);
        assert_eq!(
            outcome.removed[0].added_at.as_deref(),
            Some("2024-05-01T10:00:00.000+0000")
        );

        // Stops paging once every entry is found; unknown entries are dropped.
        let stub = StubPlaylist::with_entries(150);
        let refs = vec![entry_ref(1005, "u5", None), entry_ref(1, "gone", Some(3))];
        let outcome = super::remove_entries_via(&stub, &refs).await;
        assert_eq!(*stub.log.lock().unwrap(), ["page 0", "delete 2"]);
        assert_eq!(outcome.removed.len(), 2);

        let stub = StubPlaylist::with_entries(150);
        let refs = vec![entry_ref(1, "missing", None), entry_ref(1005, "u5", None)];
        let outcome = super::remove_entries_via(&stub, &refs).await;
        assert_eq!(
            *stub.log.lock().unwrap(),
            ["page 0", "page 100", "delete 1"]
        );
        assert_eq!(outcome.removed.len(), 1);
        assert_eq!(outcome.removed[0].track_id, 1005);
        assert_eq!(outcome.skipped, 1);
    }

    #[tokio::test]
    async fn restore_posts_each_group_before_its_neighbour() {
        // original [u0, x, u1, y, z, u2..]; current has x, y, z removed.
        let stub = StubPlaylist::with_entries(5);
        let gone = vec![
            removed(10, 1),
            removed(20, 3),
            removed(30, 4),
            removed(40, 9),
        ];
        let outcome = super::restore_entries_via(&stub, &gone).await;
        assert!(outcome.error.is_none());
        assert_eq!(outcome.restored, 4);
        assert_eq!(
            *stub.inserted.lock().unwrap(),
            vec![
                (Some("u1".to_string()), vec![10]),
                (Some("u2".to_string()), vec![20, 30]),
                (None, vec![40]),
            ]
        );
    }

    #[tokio::test]
    async fn entries_without_an_item_keep_their_place() {
        // Entry 50 comes back without `item`; later positions must not shift
        // and the next page must start at the raw offset.
        let mut stub = StubPlaylist::with_entries(150);
        stub.entries[50] = json!({ "type": "track" });
        let refs = vec![entry_ref(1120, "u120", None), entry_ref(1, "u-none", None)];
        let outcome = super::remove_entries_via(&stub, &refs).await;
        assert_eq!(
            *stub.log.lock().unwrap(),
            ["page 0", "page 100", "delete 1"]
        );
        let got: Vec<(u64, u32)> = outcome
            .removed
            .iter()
            .map(|r| (r.track_id, r.index))
            .collect();
        assert_eq!(got, [(1120, 120)]);
        assert_eq!(outcome.skipped, 1);

        // Restore counts the item-less entry too: index 52 goes before u52.
        let mut stub = StubPlaylist::with_entries(60);
        stub.entries[50] = json!({ "type": "track" });
        let outcome = super::restore_entries_via(&stub, &[removed(7, 52)]).await;
        assert_eq!(outcome.restored, 1);
        assert_eq!(
            *stub.inserted.lock().unwrap(),
            vec![(Some("u52".to_string()), vec![7])]
        );
    }

    #[test]
    fn restore_plan_keeps_unknown_entries_in_place() {
        let current = vec![Some("a".to_string()), None, Some("b".to_string())];
        let plan = super::plan_restore(&[removed(7, 2)], &current);
        assert_eq!(plan_ids(&plan), vec![(Some("b"), vec![(7, 2)])]);
    }

    #[tokio::test]
    async fn restore_failing_midway_reports_what_landed() {
        // original [x, a, y, b, z, c] -> current [a, b, c]: three groups.
        let mut stub = StubPlaylist::with_entries(3);
        stub.fail_insert_call = Some(2);
        let gone = vec![removed(10, 0), removed(20, 2), removed(30, 4)];
        let outcome = super::restore_entries_via(&stub, &gone).await;
        assert_eq!(outcome.restored, 1);
        assert!(outcome.error.is_some());
        assert_eq!(stub.calls("insert"), 2, "group 3 must never be sent");
        assert_eq!(
            *stub.inserted.lock().unwrap(),
            vec![(Some("u0".to_string()), vec![10])]
        );
    }

    #[tokio::test]
    async fn empty_input_sends_nothing() {
        let stub = StubPlaylist::with_entries(3);
        let outcome = super::remove_entries_via(&stub, &[]).await;
        assert!(outcome.removed.is_empty());
        assert_eq!(outcome.skipped, 0);
        assert!(outcome.error.is_none());
        let outcome = super::restore_entries_via(&stub, &[]).await;
        assert_eq!(outcome.restored, 0);
        assert!(outcome.error.is_none());
        assert!(stub.log.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn large_restore_group_is_chunked_in_order() {
        // 120 entries that all sat before u0.
        let stub = StubPlaylist::with_entries(1);
        let gone: Vec<_> = (0..120).map(|i| removed(i as u64, i)).collect();
        let outcome = super::restore_entries_via(&stub, &gone).await;
        assert_eq!(outcome.restored, 120);
        let inserted = stub.inserted.lock().unwrap().clone();
        let sizes: Vec<usize> = inserted.iter().map(|(_, ids)| ids.len()).collect();
        assert_eq!(sizes, [50, 50, 20]);
        assert!(inserted.iter().all(|(pos, _)| pos.as_deref() == Some("u0")));
        let order: Vec<u64> = inserted.into_iter().flat_map(|(_, ids)| ids).collect();
        assert_eq!(order, (0..120).collect::<Vec<u64>>());
    }
}

#[cfg(test)]
mod profile_tests {
    use super::*;
    use serde_json::json;

    fn artist_body_full() -> String {
        json!({
            "data": {
                "type": "artists",
                "id": "12345",
                "attributes": { "name": "Test Artist", "handle": "testartist" },
                "relationships": {
                    "profileArt": { "data": [{ "type": "artworks", "id": "art-1" }] },
                    "biography": { "data": { "type": "artistBiographies", "id": "bio-1" } },
                    "owners": { "data": [{ "type": "users", "id": "999" }] }
                }
            },
            "included": [
                {
                    "type": "artworks",
                    "id": "art-1",
                    "attributes": {
                        "blurHash": "L6Pj0^jE.AyE_3t7t7R**0o#DgR4",
                        "palette": ["#112233", "#445566"],
                        "files": [
                            { "href": "https://img/320.jpg", "meta": { "width": 320, "height": 320 } },
                            { "href": "https://img/1280.jpg", "meta": { "width": 1280, "height": 1280 } },
                            { "href": "https://img/640.jpg", "meta": { "width": 640, "height": 640 } }
                        ]
                    }
                },
                {
                    "type": "artistBiographies",
                    "id": "bio-1",
                    "attributes": { "text": "A short bio." }
                }
            ]
        })
        .to_string()
    }

    #[test]
    fn parse_artist_profile_full() {
        let parts = parse_artist_profile(&artist_body_full()).unwrap();
        assert_eq!(parts.name, "Test Artist");
        assert_eq!(parts.handle.as_deref(), Some("testartist"));
        assert_eq!(parts.bio.as_deref(), Some("A short bio."));
        assert_eq!(parts.bio_id.as_deref(), Some("bio-1"));
        assert_eq!(parts.artwork_id.as_deref(), Some("art-1"));
        assert_eq!(parts.blur_hash.as_deref(), Some("L6Pj0^jE.AyE_3t7t7R**0o#DgR4"));
        assert_eq!(parts.palette, vec!["#112233", "#445566"]);
        let widths: Vec<u32> = parts
            .picture_files
            .iter()
            .map(|f| f.width.unwrap())
            .collect();
        assert_eq!(widths, vec![1280, 640, 320]);
    }

    #[test]
    fn parse_artist_profile_no_bio_no_handle() {
        let body = json!({
            "data": {
                "type": "artists",
                "id": "12345",
                "attributes": { "name": "No Bio Artist" },
                "relationships": {
                    "profileArt": { "data": [] }
                }
            },
            "included": []
        })
        .to_string();
        let parts = parse_artist_profile(&body).unwrap();
        assert_eq!(parts.name, "No Bio Artist");
        assert_eq!(parts.handle, None);
        assert_eq!(parts.bio, None);
        assert_eq!(parts.bio_id, None);
        assert!(parts.picture_files.is_empty());
    }

    #[test]
    fn parse_public_playlists_filters_to_public() {
        let body = json!({
            "data": [
                {
                    "type": "playlists",
                    "id": "pub-uuid",
                    "attributes": { "name": "My Public Mix", "accessType": "PUBLIC", "numberOfItems": 17 },
                    "relationships": {
                        "coverArt": { "data": [{ "type": "artworks", "id": "cover-pub" }] }
                    }
                },
                {
                    "type": "playlists",
                    "id": "unlisted-uuid",
                    "attributes": { "name": "Secret", "accessType": "UNLISTED", "numberOfItems": 3 },
                    "relationships": {
                        "coverArt": { "data": [{ "type": "artworks", "id": "cover-unl" }] }
                    }
                }
            ],
            "included": [
                {
                    "type": "artworks",
                    "id": "cover-pub",
                    "attributes": {
                        "files": [
                            { "href": "https://cov/160.jpg", "meta": { "width": 160 } },
                            { "href": "https://cov/320.jpg", "meta": { "width": 320 } },
                            { "href": "https://cov/750.jpg", "meta": { "width": 750 } }
                        ]
                    }
                }
            ]
        })
        .to_string();
        let playlists = parse_public_playlists(&body).unwrap();
        assert_eq!(playlists.len(), 1);
        let p = &playlists[0];
        assert_eq!(p.id, "pub-uuid");
        assert_eq!(p.title, "My Public Mix");
        assert_eq!(p.access_type.as_deref(), Some("PUBLIC"));
        assert_eq!(p.number_of_tracks, Some(17));
        assert_eq!(p.cover_url.as_deref(), Some("https://cov/320.jpg"));
    }

    #[test]
    fn resolve_included_matches_type_and_id() {
        let included = vec![
            json!({ "type": "artworks", "id": "a1", "attributes": {} }),
            json!({ "type": "artistBiographies", "id": "b1", "attributes": {} }),
        ];
        let found = resolve_included(&included, "artistBiographies", "b1");
        assert!(found.is_some());
        assert_eq!(found.unwrap().get("id").unwrap(), "b1");
        assert!(resolve_included(&included, "artworks", "missing").is_none());
    }

    #[test]
    fn build_artist_meta_body_dry_run_with_both_fields() {
        let body = build_artist_meta_body(12345, Some("New Name"), Some("newhandle"), true);
        assert_eq!(body["data"]["type"], "artists");
        assert_eq!(body["data"]["id"], "12345");
        assert_eq!(body["data"]["attributes"]["name"], "New Name");
        assert_eq!(body["data"]["attributes"]["handle"], "newhandle");
        assert_eq!(body["meta"]["dryRun"], true);
    }

    #[test]
    fn build_artist_meta_body_commit_omits_meta_and_absent_fields() {
        let body = build_artist_meta_body(7, None, Some("onlyhandle"), false);
        assert_eq!(body["data"]["attributes"]["handle"], "onlyhandle");
        assert!(body["data"]["attributes"].get("name").is_none());
        assert!(body.get("meta").is_none());
    }

    #[test]
    fn build_external_links_body_maps_href_and_type() {
        let links = vec![
            ExternalLink { href: "https://instagram.com/me".into(), link_type: "INSTAGRAM".into() },
            ExternalLink { href: "https://me.com".into(), link_type: "OFFICIAL_HOMEPAGE".into() },
        ];
        let body = build_external_links_body(42, &links);
        assert_eq!(body["data"]["type"], "artists");
        assert_eq!(body["data"]["id"], "42");
        let arr = body["data"]["attributes"]["externalLinks"].as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["href"], "https://instagram.com/me");
        assert_eq!(arr[0]["meta"]["type"], "INSTAGRAM");
        assert_eq!(arr[1]["meta"]["type"], "OFFICIAL_HOMEPAGE");
    }

    #[test]
    fn build_external_links_body_empty_clears() {
        let body = build_external_links_body(42, &[]);
        let arr = body["data"]["attributes"]["externalLinks"].as_array().unwrap();
        assert!(arr.is_empty());
    }

    #[test]
    fn parse_artist_profile_reads_external_links() {
        let body = json!({
            "data": {
                "type": "artists",
                "id": "12345",
                "attributes": {
                    "name": "Linked Artist",
                    "externalLinks": [
                        { "href": "https://instagram.com/me", "meta": { "type": "INSTAGRAM" } },
                        { "href": "https://me.com", "meta": { "type": "OFFICIAL_HOMEPAGE" } }
                    ]
                },
                "relationships": { "profileArt": { "data": [] } }
            },
            "included": []
        })
        .to_string();
        let parts = parse_artist_profile(&body).unwrap();
        assert_eq!(parts.external_links.len(), 2);
        assert_eq!(parts.external_links[0].href, "https://instagram.com/me");
        assert_eq!(parts.external_links[0].link_type, "INSTAGRAM");
        assert_eq!(parts.external_links[1].link_type, "OFFICIAL_HOMEPAGE");
    }
}

#[cfg(test)]
mod profile_upload_tests {
    use super::*;
    use serde_json::json;

    fn status_body(s: &str) -> String {
        json!({
            "data": { "attributes": { "sourceFile": { "status": { "technicalFileStatus": s } } } }
        })
        .to_string()
    }

    #[test]
    fn artwork_status_ok() {
        assert!(matches!(
            artwork_status_from_body(&status_body("OK")).unwrap(),
            ArtworkPollOutcome::Ok
        ));
    }

    #[test]
    fn artwork_status_pending_states() {
        for s in ["UPLOAD_REQUESTED", "PROCESSING"] {
            assert!(matches!(
                artwork_status_from_body(&status_body(s)).unwrap(),
                ArtworkPollOutcome::Pending
            ));
        }
    }

    #[test]
    fn artwork_status_hard_fail_states() {
        for s in ["ERROR", "DELETED"] {
            assert!(matches!(
                artwork_status_from_body(&status_body(s)).unwrap(),
                ArtworkPollOutcome::Failed(_)
            ));
        }
    }

    #[test]
    fn normalize_square_jpeg_produces_square_capped_jpeg() {
        // a 200x100 red PNG, decoded by the image crate
        let mut buf = std::io::Cursor::new(Vec::new());
        let img = image::RgbImage::from_pixel(200, 100, image::Rgb([200, 30, 30]));
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut buf, image::ImageFormat::Png)
            .unwrap();
        let out = normalize_square_jpeg(&buf.into_inner()).unwrap();
        let decoded = image::load_from_memory(&out).unwrap();
        assert_eq!(decoded.width(), decoded.height());
        assert!(decoded.width() <= 1280);
        // JPEG SOI marker
        assert_eq!(&out[0..2], &[0xFF, 0xD8]);
    }

    #[test]
    fn artwork_relationship_body_sets_or_clears() {
        assert_eq!(
            artwork_relationship_body(Some("art-1")),
            json!({ "data": [{ "type": "artworks", "id": "art-1" }] })
        );
        assert_eq!(artwork_relationship_body(None), json!({ "data": [] }));
    }

    #[test]
    fn only_uploaded_covers_count_as_custom() {
        let body = |attributes: Value| {
            json!({ "data": [], "included": [{ "type": "artworks", "attributes": attributes }] })
                .to_string()
        };
        let uploaded = body(json!({ "files": [], "sourceFile": { "size": 1 } }));
        assert!(has_custom_cover(&uploaded).unwrap());
        assert!(!has_custom_cover(&body(json!({ "files": [] }))).unwrap());
        assert!(!has_custom_cover(r#"{"data":[]}"#).unwrap());
    }

    #[test]
    fn normalize_square_jpeg_rejects_garbage() {
        assert!(normalize_square_jpeg(b"not an image").is_err());
    }
}

#[cfg(test)]
mod rate_limit_error_tests {
    use super::rate_limited_error;
    use crate::SoneError;

    /// Pins the wire contract that src/lib/trackAvailability.ts parses:
    /// status 429, a numeric `retryAfterSecs`, and a non-empty `userMessage`.
    #[test]
    fn synthesized_429_carries_retry_after_and_a_human_message() {
        match rate_limited_error(7) {
            SoneError::Api { status, body } => {
                assert_eq!(status, 429);
                let v: serde_json::Value =
                    serde_json::from_str(&body).expect("body must be valid JSON");
                assert_eq!(v["status"].as_u64(), Some(429));
                assert_eq!(v["retryAfterSecs"].as_u64(), Some(7));
                assert!(!v["userMessage"].as_str().unwrap_or_default().is_empty());
            }
            other => panic!("expected SoneError::Api, got {:?}", other),
        }
    }
}

#[cfg(test)]
mod sub_status_tests {
    use super::{is_playbackinfo_sub_status, is_terminal_sub_status};

    #[test]
    fn terminal_codes_are_terminal() {
        for code in [4005u64, 4010, 4030, 4031, 4032, 4034, 4035] {
            let body = format!(r#"{{"status":401,"subStatus":{}}}"#, code);
            assert!(is_terminal_sub_status(&body), "{} should be terminal", code);
            assert!(is_playbackinfo_sub_status(&body));
        }
    }

    #[test]
    fn retryable_playbackinfo_codes_are_not_terminal() {
        // 4006 = privileges lost, 4033 = subscription up-sell. Both recover.
        for code in [4006u64, 4033] {
            let body = format!(r#"{{"status":401,"subStatus":{}}}"#, code);
            assert!(
                !is_terminal_sub_status(&body),
                "{} must not be terminal",
                code
            );
            // …but still must NOT trigger a token refresh.
            assert!(is_playbackinfo_sub_status(&body));
        }
    }

    #[test]
    fn auth_sub_statuses_and_junk_are_neither() {
        for body in [
            r#"{"status":401,"subStatus":11003}"#,
            r#"{"status":401,"subStatus":6001}"#,
            r#"{"subStatus":"4005"}"#, // string-typed, not a number
            "",
            "not json",
        ] {
            assert!(!is_playbackinfo_sub_status(body), "{body}");
            assert!(!is_terminal_sub_status(body), "{body}");
        }
    }

    #[test]
    fn float_encoded_sub_status_is_terminal() {
        // serde_json reads 4005.0 as f64, so as_u64() alone says None while the
        // frontend's `typeof sub === "number"` accepts it. Keep the two agreeing.
        let body = r#"{"status":401,"subStatus":4005.0}"#;
        assert!(is_terminal_sub_status(body));
        assert!(is_playbackinfo_sub_status(body));
    }
}

#[cfg(test)]
mod direct_hit_tests {
    use super::*;

    /// A real `directHits` entry captured from the suggestions endpoint. The
    /// value is a complete track entity, which is why the flat projection alone
    /// silently dropped the second artist, the explicit flag and the album's
    /// vibrant color.
    fn tv_off_hit() -> serde_json::Value {
        serde_json::json!({
            "type": "TRACKS",
            "value": {
                "id": 401317294,
                "title": "tv off",
                "duration": 221,
                "explicit": true,
                "artists": [
                    { "id": 3816041, "name": "Kendrick Lamar", "type": "MAIN",
                      "picture": "84d81b7a-a12e-4a3e-bda4-d0527cb1c8cf" },
                    { "id": 40179705, "name": "Lefty Gunplay", "type": "FEATURED",
                      "picture": null }
                ],
                "album": {
                    "id": 401317276,
                    "title": "GNX",
                    "cover": "faef7f4f-e362-484b-a46b-4e633c2a1ca3",
                    "vibrantColor": "#FFFFFF",
                    "releaseDate": "2024-11-22"
                },
                "audioQuality": "LOSSLESS",
                "mediaMetadata": { "tags": ["LOSSLESS", "HIRES_LOSSLESS"] },
                "mixes": { "TRACK_MIX": "001d13d399e86e948d03c21bcd15db" },
                "replayGain": -7.92,
                "peak": 0.959098,
                "trackNumber": 7,
                "volumeNumber": 1,
                "isrc": "USUG12408493"
            }
        })
    }

    #[test]
    fn track_hit_carries_every_artist() {
        let hit = DirectHitItem::from_typed_value(&tv_off_hit()).expect("TRACKS hit must parse");
        let artists = hit
            .track
            .as_ref()
            .and_then(|t| t.artists.as_ref())
            .expect("full track must carry artists[]");
        let names: Vec<&str> = artists.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, vec!["Kendrick Lamar", "Lefty Gunplay"]);
        assert_eq!(artists[1].artist_type.as_deref(), Some("FEATURED"));
    }

    #[test]
    fn track_hit_carries_explicit_flag() {
        let hit = DirectHitItem::from_typed_value(&tv_off_hit()).expect("TRACKS hit must parse");
        assert_eq!(hit.track.and_then(|t| t.explicit), Some(true));
    }

    #[test]
    fn track_hit_carries_album_vibrant_color() {
        let hit = DirectHitItem::from_typed_value(&tv_off_hit()).expect("TRACKS hit must parse");
        let album = hit
            .track
            .and_then(|t| t.album)
            .expect("full track must carry its album");
        assert_eq!(album.vibrant_color.as_deref(), Some("#FFFFFF"));
    }

    /// The payload has no singular `artist`, so it must be backfilled the same
    /// way every other track parse path does it.
    #[test]
    fn track_hit_backfills_the_singular_artist() {
        let hit = DirectHitItem::from_typed_value(&tv_off_hit()).expect("TRACKS hit must parse");
        let artist = hit
            .track
            .and_then(|t| t.artist)
            .expect("artist must be backfilled from artists[0]");
        assert_eq!(artist.name, "Kendrick Lamar");
    }

    /// The flat fields stay populated so the frontend fallback keeps working.
    #[test]
    fn track_hit_still_populates_the_flat_projection() {
        let hit = DirectHitItem::from_typed_value(&tv_off_hit()).expect("TRACKS hit must parse");
        assert_eq!(hit.artist_name.as_deref(), Some("Kendrick Lamar"));
        assert_eq!(hit.album_id, Some(401317276));
        assert_eq!(hit.album_title.as_deref(), Some("GNX"));
        assert_eq!(hit.duration, Some(221));
    }

    /// A value too partial to satisfy TidalTrack must not abort the hit — the
    /// flat projection is the fallback.
    #[test]
    fn partial_track_value_falls_back_to_the_flat_projection() {
        let partial = serde_json::json!({
            "type": "TRACKS",
            "value": { "id": 1, "title": "No Duration Here" }
        });
        let hit = DirectHitItem::from_typed_value(&partial).expect("hit must still parse");
        assert!(hit.track.is_none(), "TidalTrack needs a duration");
        assert_eq!(hit.title.as_deref(), Some("No Duration Here"));
    }

    /// The wire contract src/types.ts DirectHitItem.track relies on: the
    /// serialized hit must actually expose the three fields the flat projection
    /// dropped, under the camelCase names the frontend reads.
    #[test]
    fn serialized_hit_exposes_the_recovered_fields_to_the_frontend() {
        let hit = DirectHitItem::from_typed_value(&tv_off_hit()).expect("TRACKS hit must parse");
        let wire: serde_json::Value =
            serde_json::to_value(&hit).expect("hit must serialize for the frontend");

        let track = &wire["track"];
        assert_eq!(track["explicit"], serde_json::json!(true));
        assert_eq!(track["album"]["vibrantColor"], serde_json::json!("#FFFFFF"));
        let artists = track["artists"]
            .as_array()
            .expect("artists[] must survive to the wire");
        assert_eq!(artists.len(), 2);
        assert_eq!(artists[1]["name"], serde_json::json!("Lefty Gunplay"));
        // TidalArtist renames artist_type to `type`, so the wire carries `type`
        // (not `artistType`) — matching every other track path in the app.
        assert_eq!(artists[1]["type"], serde_json::json!("FEATURED"));
    }

    /// Non-track hits must not pay for a `track` key on the wire.
    #[test]
    fn serialized_non_track_hit_omits_the_track_key() {
        let album = serde_json::json!({
            "type": "ALBUMS",
            "value": { "id": 401317276, "title": "GNX", "cover": "faef7f4f" }
        });
        let hit = DirectHitItem::from_typed_value(&album).expect("ALBUMS hit must parse");
        let wire: serde_json::Value = serde_json::to_value(&hit).expect("must serialize");
        assert!(wire.get("track").is_none());
    }

    /// Shape recorded in docs/superpowers/plans/2026-07-13-video-search.md. Only
    /// `id`/`title` are required by TidalVideo, so a leaner payload still parses.
    fn video_hit(extra: serde_json::Value) -> serde_json::Value {
        let mut value = serde_json::json!({
            "id": 12345678,
            "title": "Not Like Us",
            "duration": 274,
            "imageId": "aabbccdd-1122-3344-5566-778899aabbcc",
            "artists": [
                { "id": 3816041, "name": "Kendrick Lamar", "type": "MAIN" },
                { "id": 40179705, "name": "Someone Else", "type": "FEATURED" }
            ]
        });
        if let (Some(base), Some(more)) = (value.as_object_mut(), extra.as_object()) {
            for (k, v) in more {
                base.insert(k.clone(), v.clone());
            }
        }
        serde_json::json!({ "type": "VIDEOS", "value": value })
    }

    #[test]
    fn video_hit_carries_every_artist() {
        let hit = DirectHitItem::from_typed_value(&video_hit(serde_json::json!({})))
            .expect("VIDEOS hit must parse");
        let artists = hit
            .video
            .as_ref()
            .and_then(|v| v.artists.as_ref())
            .expect("full video must carry artists[]");
        let names: Vec<&str> = artists.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, vec!["Kendrick Lamar", "Someone Else"]);
    }

    /// The plan doc lists `artists` but not `explicit` for VIDEOS top-hits, so
    /// both cases must behave: present means carried, absent means simply None.
    #[test]
    fn video_hit_carries_explicit_when_the_payload_has_it() {
        let hit = DirectHitItem::from_typed_value(&video_hit(serde_json::json!({
            "explicit": true
        })))
        .expect("VIDEOS hit must parse");
        assert_eq!(hit.video.and_then(|v| v.explicit), Some(true));
    }

    #[test]
    fn video_hit_without_explicit_still_parses() {
        let hit = DirectHitItem::from_typed_value(&video_hit(serde_json::json!({})))
            .expect("VIDEOS hit must parse");
        let video = hit.video.expect("video entity must still be carried");
        assert!(video.explicit.is_none());
        assert_eq!(video.title, "Not Like Us");
    }

    #[test]
    fn video_hit_still_populates_the_flat_projection() {
        let hit = DirectHitItem::from_typed_value(&video_hit(serde_json::json!({})))
            .expect("VIDEOS hit must parse");
        assert_eq!(hit.hit_type, "VIDEOS");
        assert_eq!(hit.artist_name.as_deref(), Some("Kendrick Lamar"));
        assert_eq!(
            hit.image.as_deref(),
            Some("aabbccdd-1122-3344-5566-778899aabbcc")
        );
        assert_eq!(hit.duration, Some(274));
        assert!(hit.track.is_none(), "a video is not a track");
    }

    /// The wire contract src/types.ts DirectHitItem.video relies on.
    #[test]
    fn serialized_video_hit_exposes_artists_and_explicit() {
        let hit = DirectHitItem::from_typed_value(&video_hit(serde_json::json!({
            "explicit": true
        })))
        .expect("VIDEOS hit must parse");
        let wire: serde_json::Value = serde_json::to_value(&hit).expect("must serialize");
        let video = &wire["video"];
        assert_eq!(video["explicit"], serde_json::json!(true));
        assert_eq!(
            video["imageId"],
            serde_json::json!("aabbccdd-1122-3344-5566-778899aabbcc")
        );
        let artists = video["artists"].as_array().expect("artists[] on the wire");
        assert_eq!(artists.len(), 2);
        assert_eq!(artists[1]["name"], serde_json::json!("Someone Else"));
        assert!(wire.get("track").is_none(), "a video carries no track key");
    }

    /// A value too partial to satisfy TidalVideo must not abort the hit.
    #[test]
    fn partial_video_value_falls_back_to_the_flat_projection() {
        let partial = serde_json::json!({
            "type": "VIDEOS",
            "value": { "title": "No Id Here", "artists": [{ "id": 1, "name": "A" }] }
        });
        let hit = DirectHitItem::from_typed_value(&partial).expect("hit must still parse");
        assert!(hit.video.is_none(), "TidalVideo needs an id");
        assert_eq!(hit.artist_name.as_deref(), Some("A"));
    }

    /// Non-track hit types have no track entity to carry.
    #[test]
    fn non_track_hits_carry_no_track() {
        let album = serde_json::json!({
            "type": "ALBUMS",
            "value": { "id": 401317276, "title": "GNX", "cover": "faef7f4f" }
        });
        let hit = DirectHitItem::from_typed_value(&album).expect("ALBUMS hit must parse");
        assert!(hit.track.is_none());
    }

    #[test]
    fn track_deserializes_ai_flag() {
        let t: TidalTrack = serde_json::from_value(serde_json::json!({
            "id": 440427618, "title": "Dust on the Wind", "duration": 174, "ai": true
        }))
        .unwrap();
        assert_eq!(t.ai, Some(true));
    }

    #[test]
    fn track_without_ai_flag_stays_none() {
        let t: TidalTrack = serde_json::from_value(serde_json::json!({
            "id": 1, "title": "x", "duration": 1
        }))
        .unwrap();
        assert_eq!(t.ai, None);
    }

    #[test]
    fn track_serializes_ai_for_the_frontend() {
        let t: TidalTrack = serde_json::from_value(serde_json::json!({
            "id": 1, "title": "x", "duration": 1, "ai": false
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(&t).unwrap()["ai"],
            serde_json::json!(false)
        );
    }

    #[test]
    fn album_detail_deserializes_ai_flag() {
        let a: TidalAlbumDetail = serde_json::from_value(serde_json::json!({
            "id": 446783288, "title": "Paper Sun Rebellion", "ai": true
        }))
        .unwrap();
        assert_eq!(a.ai, Some(true));
    }

    #[test]
    fn track_hit_carries_ai_flag() {
        let mut hit = tv_off_hit();
        hit["value"]["ai"] = serde_json::json!(true);
        let hit = DirectHitItem::from_typed_value(&hit).expect("TRACKS hit must parse");
        assert_eq!(hit.track.and_then(|t| t.ai), Some(true));
    }

    #[test]
    fn album_hit_carries_ai_flag() {
        let hit = DirectHitItem::from_typed_value(&serde_json::json!({
            "type": "ALBUMS",
            "value": { "id": 442725737, "title": "Dust and Silence", "ai": true }
        }))
        .expect("ALBUMS hit must parse");
        assert_eq!(hit.ai, Some(true));
        let json = serde_json::to_value(&hit).unwrap();
        assert_eq!(json["ai"], serde_json::json!(true));
    }
}

#[cfg(test)]
mod feed_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn feed_item_kind_serializes_lowercase() {
        assert_eq!(
            serde_json::to_string(&FeedItemKind::Mix).unwrap(),
            "\"mix\""
        );
        assert_eq!(
            serde_json::to_string(&FeedItemKind::Album).unwrap(),
            "\"album\""
        );
        assert_eq!(
            serde_json::to_string(&FeedItemKind::Unknown).unwrap(),
            "\"unknown\""
        );
    }

    #[test]
    fn flattens_history_mix_activity() {
        let activity = json!({
            "historyMix": {
                "id": "0011112222333344445555666677",
                "mixType": "HISTORY_MONTHLY_MIX",
                "title": "July 2026",
                "subTitle": "Some Artist and more",
                "images": {
                    "MEDIUM": { "width": 533, "height": 533, "url": "https://example.invalid/a.jpg" }
                }
            },
            "activityType": "NEW_HISTORY_MIX",
            "occurredAt": "2026-08-01T00:00:00.000Z"
        });

        let item = flatten_feed_activity(true, &activity).expect("should flatten");

        assert!(matches!(item.kind, FeedItemKind::Mix));
        assert_eq!(item.activity_type, "NEW_HISTORY_MIX");
        assert_eq!(item.occurred_at, "2026-08-01T00:00:00.000Z");
        assert!(item.seen);
        assert_eq!(item.item["mixType"], "HISTORY_MONTHLY_MIX");
        assert_eq!(
            item.item["images"]["MEDIUM"]["url"],
            "https://example.invalid/a.jpg"
        );
    }

    #[test]
    fn flattens_album_activity() {
        let activity = json!({
            "album": {
                "id": 1234,
                "title": "Some Single",
                "type": "SINGLE",
                "cover": "00000000-1111-2222-3333-444444444444",
                "artists": [ { "id": 9, "name": "Some Artist" } ]
            },
            "activityType": "NEW_ALBUM_RELEASE",
            "occurredAt": "2026-06-05T00:00:00.000Z"
        });

        let item = flatten_feed_activity(false, &activity).expect("should flatten");

        assert!(matches!(item.kind, FeedItemKind::Album));
        assert!(!item.seen);
        assert_eq!(item.item["id"], 1234);
        assert_eq!(item.item["artists"][0]["name"], "Some Artist");
    }

    #[test]
    fn unrecognized_payload_key_becomes_unknown() {
        let activity = json!({
            "somethingNew": { "id": 7, "title": "Mystery" },
            "activityType": "NEW_MYSTERY_THING",
            "occurredAt": "2026-01-01T00:00:00.000Z"
        });

        let item = flatten_feed_activity(true, &activity).expect("should still flatten");

        assert!(matches!(item.kind, FeedItemKind::Unknown));
        assert_eq!(item.item["title"], "Mystery");
    }

    #[test]
    fn activity_without_payload_object_is_dropped() {
        let activity = json!({
            "activityType": "NEW_NOTHING",
            "occurredAt": "2026-01-01T00:00:00.000Z"
        });

        assert!(flatten_feed_activity(true, &activity).is_none());
    }

    #[test]
    fn parses_envelope_with_both_kinds_and_unseen_count() {
        let body = json!({
            "activities": [
                {
                    "followableActivity": {
                        "historyMix": { "id": "abc", "mixType": "HISTORY_MONTHLY_MIX" },
                        "activityType": "NEW_HISTORY_MIX",
                        "occurredAt": "2026-08-01T00:00:00.000Z"
                    },
                    "seen": false
                },
                {
                    "followableActivity": {
                        "album": { "id": 1, "title": "T" },
                        "activityType": "NEW_ALBUM_RELEASE",
                        "occurredAt": "2026-06-05T00:00:00.000Z"
                    },
                    "seen": true
                }
            ],
            "stats": { "totalNotSeenActivities": 3 }
        })
        .to_string();

        let feed = parse_feed_body(&body).expect("should parse");

        assert_eq!(feed.items.len(), 2);
        assert_eq!(feed.unseen_count, 3);
        assert!(matches!(feed.items[0].kind, FeedItemKind::Mix));
        assert!(!feed.items[0].seen);
        assert!(matches!(feed.items[1].kind, FeedItemKind::Album));
    }

    #[test]
    fn missing_stats_yields_zero_unseen() {
        let body = json!({ "activities": [] }).to_string();
        let feed = parse_feed_body(&body).expect("should parse");
        assert_eq!(feed.unseen_count, 0);
        assert!(feed.items.is_empty());
    }

    /// A feed parse failure must surface as `SoneError::Parse`, whose wire
    /// `message` is a plain string. `SoneError::Api` serializes `message` as a
    /// `{status, body}` object, which the frontend cannot render as text.
    #[test]
    fn parse_failure_serializes_message_as_a_string() {
        let err = parse_feed_body("not json").expect_err("should fail to parse");
        let parse_err = SoneError::Parse(format!("feed parse error: {}", err));

        let wire = serde_json::to_value(&parse_err).unwrap();
        assert_eq!(wire["kind"], "Parse");
        assert!(wire["message"].is_string());

        let api_wire = serde_json::to_value(SoneError::Api {
            status: 200,
            body: "x".to_string(),
        })
        .unwrap();
        assert!(api_wire["message"].is_object());
    }
}

#[cfg(test)]
mod proxy_routing_tests {
    use super::*;
    use crate::proxy::{plan, HostCaps};
    use crate::proxy_http::ProxiedHttp;
    use crate::{ProxySettings, ProxyType};

    /// `TidalClient` holds the shared cell, not its own client, so there is no
    /// longer a field that could hold an unproxied one.
    #[test]
    fn a_blocked_cell_leaves_the_client_with_nothing_to_send_with() {
        let caps = HostCaps::assume_all_present();
        let blocked = plan(
            &ProxySettings {
                enabled: true,
                proxy_type: ProxyType::Socks5,
                host: "no-such-host.invalid".into(),
                port: 3128,
                username: None,
                password: None,
            },
            &caps,
        )
        .unwrap();

        let tc = TidalClient::new(ProxiedHttp::from_plan(&blocked, &caps));
        assert!(tc.raw_client().is_err(), "artwork/scrobble path must block");
        assert!(
            matches!(tc.client_at(), Err(SoneError::ProxyBlocked { .. })),
            "the API path must block as ProxyBlocked, not as a network error"
        );
    }

    /// One cell, many consumers: a central swap must reach a `TidalClient` that
    /// was constructed before it, because nothing re-creates the client now
    /// that `rebuild_client` is gone.
    #[test]
    fn replacing_the_shared_cell_reaches_an_already_built_client() {
        let caps = HostCaps::assume_all_present();
        let cell = ProxiedHttp::from_plan(&crate::proxy::ProxyPlan::Direct, &caps);
        let tc = TidalClient::new(cell.clone());
        assert!(tc.raw_client().is_ok());

        cell.block("proxy port must not be 0");
        assert!(
            tc.raw_client().is_err(),
            "a client built earlier must observe the swap"
        );
    }
}

#[cfg(test)]
mod playlist_add_tests {
    use super::*;

    #[test]
    fn added_item_ids_reflect_skipped_duplicates() {
        let body = r#"{"lastUpdated":1793530877736,"addedItemIds":[20115561]}"#;
        assert_eq!(parse_added_item_ids(body), Some(vec![20115561]));
        let all_dupes = r#"{"lastUpdated":1793530857547,"addedItemIds":[]}"#;
        assert_eq!(parse_added_item_ids(all_dupes), Some(vec![]));
        assert_eq!(parse_added_item_ids(""), None);
    }

    #[test]
    fn on_dupes_deserializes_from_frontend_strings() {
        let modes: Vec<OnDupes> = serde_json::from_str(r#"["FAIL","SKIP","ADD"]"#).unwrap();
        assert_eq!(modes, vec![OnDupes::Fail, OnDupes::Skip, OnDupes::Add]);
        assert_eq!(OnDupes::Fail.as_str(), "FAIL");
    }
}

#[cfg(test)]
mod view_all_tests {
    use super::*;

    #[test]
    fn only_an_empty_items_list_counts_as_empty() {
        let empty = serde_json::json!({"title": "Spotlighted Uploads", "items": []});
        assert!(TidalClient::has_no_items(&empty));
        let full = serde_json::json!({"items": [{"type": "TRACK", "data": {}}]});
        assert!(!TidalClient::has_no_items(&full));
        assert!(!TidalClient::has_no_items(&serde_json::json!({"rows": []})));
    }

    #[test]
    fn a_page_keeps_its_own_title() {
        let title = |json| TidalClient::parse_page_response(&json).unwrap().title;
        let items = serde_json::json!([{ "type": "ALBUM", "data": { "id": 8 } }]);
        assert_eq!(
            title(serde_json::json!({ "title": "Nowe albumy", "items": items.clone() })).as_deref(),
            Some("Nowe albumy")
        );
        assert_eq!(
            title(serde_json::json!({ "title": { "text": "Pop" }, "rows": [] })).as_deref(),
            Some("Pop")
        );
        assert_eq!(title(serde_json::json!({ "title": "", "items": items.clone() })), None);
        assert_eq!(title(serde_json::json!({ "items": items })), None);
    }
}

#[cfg(test)]
mod playlist_update_tests {
    use super::playlist_update_body;

    #[test]
    fn holds_only_what_is_changed() {
        let attributes = |title, description, access| {
            playlist_update_body("p", title, description, access)["data"]["attributes"].clone()
        };
        assert_eq!(attributes(Some("New"), None, None), serde_json::json!({ "name": "New" }));
        assert_eq!(attributes(None, Some(""), None), serde_json::json!({ "description": "" }));
        assert_eq!(
            attributes(None, None, Some("UNLISTED")),
            serde_json::json!({ "accessType": "UNLISTED" })
        );
    }
}

#[cfg(test)]
mod search_fallback_tests {
    use super::*;
    use crate::proxy::{plan, HostCaps};
    use crate::proxy_http::ProxiedHttp;
    use crate::{ProxySettings, ProxyType};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Offline, v1 would only fail the same way after a wait of its own, while
    /// every other request queues behind the client lock.
    #[tokio::test]
    async fn a_network_failure_on_v2_is_not_asked_again_on_v1() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let dials = Arc::new(AtomicUsize::new(0));
        let counted = dials.clone();
        tokio::spawn(async move {
            while let Ok((sock, _)) = l.accept().await {
                counted.fetch_add(1, Ordering::SeqCst);
                drop(sock);
            }
        });
        let caps = HostCaps::assume_all_present();
        let p = plan(
            &ProxySettings {
                enabled: true,
                proxy_type: ProxyType::Http,
                host: "127.0.0.1".into(),
                port,
                username: None,
                password: None,
            },
            &caps,
        )
        .unwrap();
        let mut tc = TidalClient::new(ProxiedHttp::from_plan(&p, &caps));
        tc.tokens = Some(AuthTokens {
            access_token: "a".into(),
            refresh_token: "r".into(),
            expires_in: 3600,
            token_type: "Bearer".into(),
            user_id: None,
        });

        let e = tc.search("x", 5).await.unwrap_err();
        assert!(e.is_network(), "{e}");
        assert_eq!(dials.load(Ordering::SeqCst), 1);
    }
}

#[cfg(test)]
mod local_id_guard_tests {
    use super::*;
    use crate::local::LOCAL_ID_BASE;
    use crate::proxy::{plan, HostCaps, ProxyPlan};
    use crate::proxy_http::ProxiedHttp;
    use crate::{ProxySettings, ProxyType};
    use std::net::SocketAddr;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn signed_in(plan: &ProxyPlan) -> TidalClient {
        let caps = HostCaps::assume_all_present();
        let mut tc = TidalClient::new(ProxiedHttp::from_plan(plan, &caps));
        tc.client_id = "c".into();
        tc.tokens = Some(AuthTokens {
            access_token: "a".into(),
            refresh_token: "r".into(),
            expires_in: 3600,
            token_type: "Bearer".into(),
            user_id: None,
        });
        tc
    }

    /// The proxy is a local server, so a request that gets out reaches it.
    fn signed_in_through(addr: SocketAddr) -> TidalClient {
        let settings = ProxySettings {
            enabled: true,
            proxy_type: ProxyType::Http,
            host: addr.ip().to_string(),
            port: addr.port(),
            username: None,
            password: None,
        };
        signed_in(&plan(&settings, &HostCaps::assume_all_present()).unwrap())
    }

    fn mentions(build: impl FnOnce(reqwest::Client) -> reqwest::RequestBuilder) -> bool {
        let (_, client) = signed_in(&ProxyPlan::Direct).client_at().unwrap();
        mentions_local_id(&build(client).build().unwrap())
    }

    fn url(path: &str) -> String {
        format!("{TIDAL_API_URL}{path}")
    }

    /// Answers every connection with an empty 200 and counts them.
    async fn counting_server() -> (SocketAddr, Arc<AtomicUsize>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let counted = hits.clone();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = l.accept().await {
                counted.fetch_add(1, Ordering::SeqCst);
                let _ = sock.read(&mut [0; 4096]).await;
                let _ = sock
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                    .await;
            }
        });
        (addr, hits)
    }

    #[test]
    fn a_local_id_is_found_wherever_a_request_can_carry_one() {
        let id = LOCAL_ID_BASE.to_string();
        let list = format!("1,{id}");

        assert!(mentions(|c| c.get(url(&format!("/tracks/{id}/lyrics")))));
        assert!(mentions(|c| c.get(url(&format!("/albums/1%2C{id}")))));
        assert!(mentions(
            |c| c.get(url(&format!("/pages/album?albumId={id}")))
        ));
        assert!(mentions(|c| c.get(url("/x")).query(&[("trackIds", &list)])));
        assert!(mentions(|c| c
            .put(url("/x"))
            .query(&[("trns", format!("trn:track:{id}"))])));
        assert!(mentions(|c| c.post(url("/x")).form(&[("trackIds", &list)])));
        assert!(mentions(|c| c
            .post(url("/x"))
            .json(&serde_json::json!({ "data": [{ "id": id }] }))));
        assert!(mentions(|c| c
            .post(url("/x"))
            .json(&serde_json::json!({ "id": LOCAL_ID_BASE }))));
    }

    #[test]
    fn a_local_id_is_found_at_the_end_of_a_very_long_list() {
        let mut ids: Vec<String> = (0..40_000).map(|n| (100_000_000 + n).to_string()).collect();
        assert!(!mentions(|c| c
            .post(url("/x"))
            .form(&[("trackIds", ids.join(","))])));
        ids.push(LOCAL_ID_BASE.to_string());
        assert!(mentions(|c| c
            .post(url("/x"))
            .form(&[("trackIds", ids.join(","))])));
    }

    #[test]
    fn ordinary_requests_pass() {
        for path in [
            "/tracks/123",
            "/playlists/4503599627370496a/items",
            "/playlists/abb75ff9-951f-4d14-b6f2-452736273704/items",
            "/mixes/0011112222333344445555666677/items",
            "/x?ts=1793530877736&us=1793530877736000&ns=1793530877736000000",
        ] {
            assert!(!mentions(|c| c.get(url(path))), "{path}");
        }
        assert!(!mentions(|c| c.post(url("/artworks")).json(
            &serde_json::json!({ "md5Hash": "50000000000000005000000000000000", "size": 81234 })
        )));
        assert!(!mentions(|c| c
            .put("https://uploads.invalid/a")
            .body(b"\xff\xd8 4503599627370496 ".to_vec())));
    }

    #[test]
    fn what_the_user_types_is_never_taken_for_an_id() {
        let typed = LOCAL_ID_BASE.to_string();
        assert!(!mentions(|c| c
            .get(url("/search"))
            .query(&[("query", &typed)])));
        assert!(!mentions(|c| c.put(url("/x")).query(&[("name", &typed)])));
        assert!(!mentions(|c| c.patch(url("/x")).json(
            &serde_json::json!({ "data": { "id": "1", "attributes": {
                "name": typed, "description": typed, "text": typed, "handle": typed,
                "externalLinks": [{ "href": format!("https://example.com/?id={typed}") }]
            }}})
        )));
        // An id beside such a text still counts.
        assert!(mentions(|c| c
            .put(url("/x"))
            .query(&[("name", "n"), ("trns", &typed)])));
    }

    #[test]
    fn server_cursors_and_logins_are_never_taken_for_an_id() {
        let digits = LOCAL_ID_BASE.to_string();
        for key in ["cursor", "page[cursor]"] {
            assert!(!mentions(|c| c.get(url("/x")).query(&[(key, &digits)])));
        }
        assert!(!mentions(|c| c
            .post(format!("{TIDAL_AUTH_URL}/token"))
            .form(&[("client_unique_key", &digits)])));
    }

    #[tokio::test]
    async fn dispatch_refuses_before_sending() {
        let (addr, hits) = counting_server().await;
        let tc = signed_in_through(addr);
        let (generation, client) = tc.client_at().unwrap();

        let local = client.get(format!("http://api.invalid/v1/tracks/{LOCAL_ID_BASE}"));
        let refused = tc.dispatch(generation, local).await.unwrap_err();
        assert!(matches!(refused, SoneError::LocalTrack), "{refused}");
        assert_eq!(hits.load(Ordering::SeqCst), 0);

        let ordinary = client.get("http://api.invalid/v1/tracks/123");
        assert!(tc.dispatch(generation, ordinary).await.is_ok());
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn api_calls_with_a_local_id_send_nothing_and_refresh_nothing() {
        let (addr, hits) = counting_server().await;
        let mut tc = signed_in_through(addr);
        let id = LOCAL_ID_BASE;
        let saved = SaveForLaterRef {
            item_type: "tracks".into(),
            id: id.to_string(),
        };

        for refused in [
            tc.get_track_lyrics(id).await.err(),
            tc.get_track_credits(id).await.err(),
            tc.get_stream_url(id, "LOSSLESS").await.err(),
            tc.get_album_tracks(id, 0, 50).await.err(),
            tc.add_favorite_track(1, id).await.err(),
            tc.remove_favorite_track(1, id).await.err(),
            tc.add_favorite_album(1, id).await.err(),
            tc.add_to_save_for_later(&[saved]).await.err(),
        ] {
            assert!(
                matches!(refused, Some(SoneError::LocalTrack)),
                "{refused:?}"
            );
        }
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        assert_eq!(tc.tokens.unwrap().access_token, "a");
    }
}

#[cfg(test)]
mod browse_session_tests {
    use super::*;
    use crate::proxy_http::ProxiedHttp;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn tokens(access: &str) -> AuthTokens {
        AuthTokens {
            access_token: access.into(),
            refresh_token: "r".into(),
            expires_in: 3600,
            token_type: "Bearer".into(),
            user_id: Some(7),
        }
    }

    fn signed_in() -> TidalClient {
        let mut tc = TidalClient::new(ProxiedHttp::blocked("test"));
        tc.tokens = Some(tokens("a"));
        tc
    }

    #[test]
    fn a_confirmed_session_opens_the_slot() {
        let mut tc = signed_in();
        tc.adopt_session(7, Some("GB".into()));
        let s = tc.browse_slot().get().unwrap();
        assert_eq!(s.user_id, 7);
        assert_eq!(s.access_token, "a");
        assert_eq!(s.country_code, "GB");
        assert_eq!(tc.country_code, "GB");
    }

    #[test]
    fn a_session_without_a_country_does_not_open_the_slot() {
        for country in [None, Some(String::new())] {
            let mut tc = signed_in();
            tc.adopt_session(7, country);
            assert!(tc.browse_slot().get().is_none());
            assert_eq!(tc.country_code, "US");
        }
    }

    #[test]
    fn starting_a_login_closes_the_slot() {
        let mut tc = signed_in();
        tc.adopt_session(7, Some("GB".into()));
        tc.set_credentials("id", "");
        assert!(tc.browse_slot().get().is_none());
    }

    #[test]
    fn a_refresh_updates_the_slot_and_is_saved() {
        let saved = Arc::new(AtomicUsize::new(0));
        let mut tc = signed_in();
        let counter = saved.clone();
        tc.set_token_persist(Arc::new(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
        }));
        tc.adopt_session(7, Some("GB".into()));
        tc.adopt_refreshed(tokens("b"));
        assert_eq!(tc.browse_slot().get().unwrap().access_token, "b");
        assert_eq!(tc.tokens.as_ref().unwrap().access_token, "b");
        assert_eq!(saved.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn signing_out_closes_the_slot() {
        let mut tc = signed_in();
        tc.adopt_session(7, Some("GB".into()));
        tc.end_session();
        assert!(tc.browse_slot().get().is_none());
        assert!(tc.tokens.is_none());
        assert_eq!(tc.country_code, "US");
    }
}

#[cfg(test)]
mod auth_reply_tests {
    use super::*;

    fn message(body: &str) -> String {
        parse_auth_reply::<AuthTokens>(body).unwrap_err().to_string()
    }

    #[test]
    fn unreadable_replies_never_show_the_tokens() {
        for body in [
            r#"{"access_token":"SECRET","expires_in":1,"token_type":"Bearer"}"#,
            r#"{"access_token":"a","refresh_token":"b","expires_in":"SECRET","token_type":"Bearer"}"#,
            r#""SECRET""#,
            r#"{"access_token":"SECRET"#,
            "SECRET",
        ] {
            let shown = message(body);
            assert!(!shown.contains("SECRET"), "{shown}");
        }
    }

    #[test]
    fn a_missing_field_is_named() {
        assert_eq!(
            message(r#"{"access_token":"a","expires_in":1,"token_type":"Bearer"}"#),
            "Parse error: missing field `refresh_token` at line 1 column 57"
        );
    }

    #[test]
    fn a_readable_reply_is_returned() {
        let body = r#"{"access_token":"a","refresh_token":"b","expires_in":1,"token_type":"Bearer"}"#;
        assert_eq!(parse_auth_reply::<AuthTokens>(body).unwrap().refresh_token, "b");
    }
}
