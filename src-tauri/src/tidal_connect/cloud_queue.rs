//! TIDAL cloud queue service + `loadCloudQueue` payload builder.
//!
//! [Maintainer walkthrough] This is the standard TIDAL Connect transport used
//! by the official desktop client (decoded by Tideway, PRs #443/#444, verified
//! on LinkPlay-class hardware): Sone creates a queue on
//! `connectqueue.tidal.com` and hands its opaque ids to the receiver over the
//! WSS control session with `loadCloudQueue`. The receiver then resolves and
//! fetches the audio from TIDAL's CDN itself - no local manifest server, no
//! LinkPlay httpapi - so ANY `_tidalconnect._tcp` receiver can cast, not just
//! LinkPlay ones.
//!
//! The endpoints are an observed protocol, not a published SDK contract.
//! Item ids are opaque, server-assigned strings: parallel `item_ids` /
//! `track_ids` arrays are the only correct way to address duplicates.
//! Credentials live ONLY inside the WSS payload (encrypted per-device TLS
//! session) and must never be logged.

use serde_json::{json, Value};

pub const QUEUE_URL: &str = "https://connectqueue.tidal.com/v1/queues";
pub const CONTENT_URL: &str = "https://api.tidal.com/v1";
pub const AUTH_TOKEN_URL: &str = "https://auth.tidal.com/v1/oauth2/token";

/// Batch size the cloud API accepts for create and item operations.
pub const BATCH_SIZE: usize = 100;

/// Error taxonomy for the queue service. `Unauthorized` is retryable after a
/// token refresh; everything else is terminal for the attempt.
#[derive(Debug)]
pub enum CloudQueueError {
    /// HTTP 401 from connectqueue.tidal.com. Body text is never attached:
    /// server error payloads can echo request material.
    Unauthorized,
    /// Any other failure. `detail` carries only safe context (method, HTTP
    /// status, queue id) - never request bodies, tokens, or response bodies.
    Other(String),
}

impl std::fmt::Display for CloudQueueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CloudQueueError::Unauthorized => write!(f, "cloud queue unauthorized (401)"),
            CloudQueueError::Other(d) => write!(f, "cloud queue operation failed: {}", d),
        }
    }
}

/// Everything `loadCloudQueue` needs about the playback, before metadata.
pub struct QueueSpec {
    /// Playback order, duplicates allowed; `start_index` addresses this array.
    pub track_ids: Vec<u64>,
    pub start_index: usize,
    /// Resume offset in milliseconds (0 for a cold start).
    pub position_ms: u64,
    /// "off" | "all" | "one" (Sone's repeat atom); mapped to OFF/ALL/ONE.
    pub repeat_mode: String,
    pub shuffled: bool,
    /// User-selected audio quality; propagated to the receiver verbatim.
    pub quality: String,
}

/// The built queue plus the bookkeeping a cast session needs afterwards.
pub struct CloudQueueLoad {
    /// Complete `loadCloudQueue` command body (minus `command`/`requestId`).
    /// Contains OAuth tokens; never log, never derive Debug from this field.
    payload: Value,
    pub queue_id: String,
    /// Opaque server-assigned item ids, parallel to `track_ids`.
    pub item_ids: Vec<String>,
    pub track_ids: Vec<u64>,
}

impl std::fmt::Debug for CloudQueueLoad {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Payload redacted on purpose: it carries the user's OAuth tokens.
        f.debug_struct("CloudQueueLoad")
            .field("queue_id", &self.queue_id)
            .field("items", &self.item_ids.len())
            .field("tracks", &self.track_ids.len())
            .finish_non_exhaustive()
    }
}

impl CloudQueueLoad {
    pub fn payload(&self) -> &Value {
        &self.payload
    }

    /// Opaque item id for the track at playback position `index`.
    pub fn item_id_at(&self, index: usize) -> Option<&str> {
        self.item_ids.get(index).map(|s| s.as_str())
    }
}

/// One queue-create plan. The cloud API accepts at most 100 items per call,
/// so a long queue uploads the 100 items centered on `start_index` first and
/// appends/prepends the rest in batches (Tideway `create_playback_queue`).
#[derive(Debug, PartialEq, Eq)]
pub struct BatchPlan {
    /// Index of the first item uploaded in the initial POST.
    pub head: usize,
    /// Number of items in the initial POST (`BATCH_SIZE` at most).
    pub initial_len: usize,
}

/// Plan the create calls for `len` items with playback starting at
/// `start_index`. Centering on the start keeps the selected track's
/// neighborhood on the receiver before the tail uploads finish.
pub fn batch_plan(len: usize, start_index: usize) -> BatchPlan {
    let start_index = start_index.min(len.saturating_sub(1));
    let head = start_index.saturating_sub(BATCH_SIZE / 2);
    let initial_len = (len - head).min(BATCH_SIZE);
    BatchPlan { head, initial_len }
}

/// Cloud-API item shape. `properties.active` is always "false" at upload;
/// the server flips the active item itself.
pub fn raw_items(ids: &[u64], offset: usize) -> Vec<Value> {
    ids.iter()
        .enumerate()
        .map(|(i, tid)| {
            json!({
                "media_id": tid.to_string(),
                "type": "track",
                "properties": {
                    "active": "false",
                    "original_order": (offset + i).to_string(),
                    "source_id": tid.to_string(),
                    "source_type": "TRACK",
                }
            })
        })
        .collect()
}

/// Validate the server-assigned item ids: exactly `count` unique non-empty
/// strings, returned in response order.
pub fn parse_item_ids(items: &Value, count: usize) -> Result<Vec<String>, CloudQueueError> {
    let list = items
        .get("items")
        .and_then(|v| v.as_array())
        .ok_or_else(|| CloudQueueError::Other("queue response missing items".into()))?;
    let ids: Vec<String> = list
        .iter()
        .map(|item| {
            item.get("id")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .ok_or_else(|| CloudQueueError::Other("queue item id missing".into()))
        })
        .collect::<Result<_, _>>()?;
    if ids.len() != count
        || ids.iter().any(|s| s.is_empty())
        || ids.iter().collect::<std::collections::HashSet<_>>().len() != count
    {
        return Err(CloudQueueError::Other(
            "queue response item ids incomplete or duplicated".into(),
        ));
    }
    Ok(ids)
}

/// Sone's repeat atom ("off"/"all"/"one") to the TIDAL Connect RepeatMode.
/// WiiM firmware silently ignores "SINGLE"; "ONE" is the value the desktop
/// client sends (Tideway #444 review finding).
pub fn repeat_to_wire(repeat_mode: &str) -> &'static str {
    match repeat_mode {
        "all" => "ALL",
        "one" => "ONE",
        _ => "OFF",
    }
}

/// Clamp the user's quality to the values the desktop client sends. An
/// unknown/empty value falls back to HI_RES_LOSSLESS (the app default), never
/// a hardcoded downgrade of a valid selection.
pub fn sanitize_quality(quality: &str) -> String {
    match quality {
        "HI_RES_LOSSLESS" | "LOSSLESS" | "HIGH" | "LOW" => quality.to_string(),
        _ => "HI_RES_LOSSLESS".to_string(),
    }
}

/// `currentMediaInfo` for one track (Tideway `_media_info` shape).
pub fn media_info(track: &Value, track_id: u64, item_id: &str) -> Value {
    let album = track.get("album");
    let cover = album
        .and_then(|a| a.get("cover"))
        .and_then(|c| c.as_str())
        .unwrap_or("");
    let images = if cover.is_empty() {
        json!({})
    } else {
        let base = format!(
            "https://resources.tidal.com/images/{}",
            cover.replace('-', "/")
        );
        json!({
            "high":   { "url": format!("{}/1280x1280.jpg", base), "width": 1280, "height": 1280 },
            "medium": { "url": format!("{}/640x640.jpg", base),   "width": 640,  "height": 640 },
            "low":    { "url": format!("{}/320x320.jpg", base),   "width": 320,  "height": 320 },
        })
    };
    let artists: Vec<String> = track
        .get("artists")
        .and_then(|v| v.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                .map(|n| n.to_string())
                .collect()
        })
        .unwrap_or_default();
    let duration_ms = (track
        .get("duration")
        .and_then(|d| d.as_f64())
        .unwrap_or(0.0)
        .max(0.0)
        * 1000.0) as u64;
    json!({
        "itemId": item_id,
        "mediaId": track_id.to_string(),
        "mediaType": 0,
        "metadata": {
            "title": track.get("title").and_then(|t| t.as_str()).unwrap_or(""),
            "albumTitle": album.and_then(|a| a.get("title")).and_then(|t| t.as_str()).unwrap_or(""),
            "artists": artists,
            "duration": duration_ms,
            "images": images,
        }
    })
}

/// One serverInfo block (Tideway `server_info` shape). `with_quality` adds
/// the receiver's fetch parameters (audiomode/audioquality) for the content
/// server; the queue server carries none.
fn server_info(
    url: &str,
    with_quality: bool,
    quality: &str,
    access_token: &str,
    refresh_token: &str,
) -> Value {
    json!({
        "serverUrl": url,
        "authInfo": { "oauthServerInfo": {
            "authInfo": {
                "headerAuth": format!("Bearer {}", access_token),
                "oauthParameters": {
                    "accessToken": access_token,
                    "refreshToken": refresh_token,
                },
            },
            "formParameters": { "grant_type": "switch_client", "scope": "r_usr" },
            "httpHeaderFields": [],
            "serverUrl": AUTH_TOKEN_URL,
        }},
        "httpHeaderFields": [],
        "queryParameters": if with_quality {
            json!({ "audiomode": "STEREO", "audioquality": quality })
        } else {
            json!({})
        },
    })
}

/// Pure payload assembly: cloud-returned ids plus session context into the
/// exact `loadCloudQueue` body the desktop client sends. `command` and
/// `requestId` are added by the WS client at dispatch time.
#[allow(clippy::too_many_arguments)]
pub fn build_payload(
    queue_id: &str,
    item_ids: &[String],
    track_ids: &[u64],
    start_index: usize,
    position_ms: u64,
    repeat_mode: &str,
    quality: &str,
    access_token: &str,
    refresh_token: &str,
    current_track: &Value,
) -> Value {
    let start_index = start_index.min(track_ids.len().saturating_sub(1));
    let current_item_id = item_ids
        .get(start_index)
        .cloned()
        .unwrap_or_default();
    json!({
        "autoplay": true,
        // Native ms position: this is what makes a mid-song handoff resume at
        // the wall offset on any receiver (LinkPlay push-URL needed a trimmed
        // manifest for the same job).
        "position": position_ms,
        "queueInfo": {
            "queueId": queue_id,
            "repeatMode": repeat_to_wire(repeat_mode),
            "shuffled": false,
            "maxBeforeSize": 10,
            "maxAfterSize": 10,
        },
        "currentMediaInfo": media_info(current_track, track_ids[start_index], &current_item_id),
        "contentServerInfo": server_info(
            CONTENT_URL, true, quality, access_token, refresh_token,
        ),
        "queueServerInfo": server_info(
            QUEUE_URL, false, quality, access_token, refresh_token,
        ),
    })
}

/// One authenticated queue-service request. Returns (json body, etag).
async fn queue_request(
    http: &reqwest::Client,
    method: reqwest::Method,
    url: &str,
    access_token: &str,
    locale: &str,
    body: Option<Value>,
    etag: &str,
) -> Result<(Value, String), CloudQueueError> {
    let mut req = http
        .request(method.clone(), url)
        .query(&[("locale", locale), ("deviceType", "DESKTOP")])
        .header("Authorization", format!("Bearer {}", access_token))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json");
    if !etag.is_empty() {
        req = req.header("If-Match", etag);
    }
    if let Some(b) = body {
        req = req.json(&b);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| CloudQueueError::Other(format!("{} {} transport: {}", method, url, e)))?;
    let status = resp.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(CloudQueueError::Unauthorized);
    }
    let etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if !status.is_success() {
        // Status code only: response bodies can echo request material.
        return Err(CloudQueueError::Other(format!(
            "{} {} -> HTTP {}",
            method, url, status
        )));
    }
    let parsed = resp
        .json::<Value>()
        .await
        .map_err(|e| CloudQueueError::Other(format!("queue response parse: {}", e)))?;
    Ok((parsed, etag))
}

/// Create the cloud queue for `spec` and assemble the `loadCloudQueue`
/// payload. Uploads in batches of 100 (centered on the start, then append the
/// tail and prepend the head), capturing server etags along the way.
pub async fn create_playback_queue(
    http: &reqwest::Client,
    access_token: &str,
    refresh_token: &str,
    locale: &str,
    spec: &QueueSpec,
    current_track: &Value,
) -> Result<CloudQueueLoad, CloudQueueError> {
    if spec.track_ids.is_empty() {
        return Err(CloudQueueError::Other("empty queue".into()));
    }
    if spec.start_index >= spec.track_ids.len() {
        return Err(CloudQueueError::Other("start index out of range".into()));
    }
    let quality = sanitize_quality(&spec.quality);
    let plan = batch_plan(spec.track_ids.len(), spec.start_index);

    let initial = &spec.track_ids[plan.head..plan.head + plan.initial_len];
    let (first, mut etag) = queue_request(
        http,
        reqwest::Method::POST,
        QUEUE_URL,
        access_token,
        locale,
        Some(json!({
            "items": raw_items(initial, plan.head),
            "properties": { "position": spec.start_index - plan.head },
            "repeat_mode": spec.repeat_mode,
            "shuffled": false,
        })),
        "",
    )
    .await?;
    let queue_id = first
        .get("id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CloudQueueError::Other("queue create returned no id".into()))?
        .to_string();
    let mut item_ids = parse_item_ids(&first, plan.initial_len)?;
    let items_url = format!("{}/{}/items", QUEUE_URL, queue_id);

    // Append the tail after the initial window.
    let mut offset = plan.head + plan.initial_len;
    while offset < spec.track_ids.len() {
        let batch = &spec.track_ids[offset..(offset + BATCH_SIZE).min(spec.track_ids.len())];
        let (resp, next_etag) = queue_request(
            http,
            reqwest::Method::PUT,
            &items_url,
            access_token,
            locale,
            Some(json!({
                "item_id": item_ids.last().cloned().unwrap_or_default(),
                "items": raw_items(batch, offset),
                "mode": "append",
            })),
            &etag,
        )
        .await?;
        item_ids.extend(parse_item_ids(&resp, batch.len())?);
        etag = next_etag;
        offset += batch.len();
    }

    // Prepend the head before the initial window.
    let mut head = plan.head;
    while head > 0 {
        let batch_start = head.saturating_sub(BATCH_SIZE);
        let batch = &spec.track_ids[batch_start..head];
        let (resp, next_etag) = queue_request(
            http,
            reqwest::Method::PUT,
            &items_url,
            access_token,
            locale,
            Some(json!({
                "items": raw_items(batch, batch_start),
                "mode": "prepend",
            })),
            &etag,
        )
        .await?;
        let mut added = parse_item_ids(&resp, batch.len())?;
        added.extend(item_ids);
        item_ids = added;
        etag = next_etag;
        head = batch_start;
    }

    let payload = build_payload(
        &queue_id,
        &item_ids,
        &spec.track_ids,
        spec.start_index,
        spec.position_ms,
        &spec.repeat_mode,
        &quality,
        access_token,
        refresh_token,
        current_track,
    );
    Ok(CloudQueueLoad {
        payload,
        queue_id,
        item_ids,
        track_ids: spec.track_ids.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec(track_ids: Vec<u64>, start: usize) -> QueueSpec {
        QueueSpec {
            track_ids,
            start_index: start,
            position_ms: 0,
            repeat_mode: "off".into(),
            shuffled: false,
            quality: "LOSSLESS".into(),
        }
    }

    fn track() -> Value {
        json!({
            "title": "Song",
            "duration": 213.0,
            "artists": [{ "name": "Artist A" }, { "name": "Artist B" }],
            "album": { "title": "Album", "cover": "abc-def" },
        })
    }

    #[test]
    fn batch_plan_centers_on_start_index() {
        // 250 items starting at 0: head 0, first 100.
        assert_eq!(batch_plan(250, 0), BatchPlan { head: 0, initial_len: 100 });
        // Starting at 120: head 70, first 100 (70..170).
        assert_eq!(batch_plan(250, 120), BatchPlan { head: 70, initial_len: 100 });
        // Small queue: everything in one call.
        assert_eq!(batch_plan(5, 2), BatchPlan { head: 0, initial_len: 5 });
        // Start near the end clamps the window, never past the end.
        assert_eq!(batch_plan(110, 105), BatchPlan { head: 55, initial_len: 55 });
    }

    #[test]
    fn raw_items_shape_matches_cloud_api() {
        let items = raw_items(&[42, 43], 7);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["media_id"], "42");
        assert_eq!(items[0]["type"], "track");
        assert_eq!(items[0]["properties"]["active"], "false");
        assert_eq!(items[0]["properties"]["original_order"], "7");
        assert_eq!(items[0]["properties"]["source_id"], "42");
        assert_eq!(items[0]["properties"]["source_type"], "TRACK");
        assert_eq!(items[1]["properties"]["original_order"], "8");
    }

    #[test]
    fn parse_item_ids_validates_count_and_uniqueness() {
        let resp = json!({ "items": [ { "id": "a1" }, { "id": "b2" } ] });
        assert_eq!(parse_item_ids(&resp, 2).unwrap(), vec!["a1", "b2"]);
        // Count mismatch.
        assert!(parse_item_ids(&resp, 3).is_err());
        // Duplicate opaque ids.
        let dup = json!({ "items": [ { "id": "a1" }, { "id": "a1" } ] });
        assert!(parse_item_ids(&dup, 2).is_err());
        // Missing id field.
        let missing = json!({ "items": [ { "id": "a1" }, {} ] });
        assert!(parse_item_ids(&missing, 2).is_err());
    }

    #[test]
    fn repeat_maps_to_ONE_not_SINGLE() {
        assert_eq!(repeat_to_wire("off"), "OFF");
        assert_eq!(repeat_to_wire("all"), "ALL");
        // Hardware quirk: WiiM silently ignores "SINGLE".
        assert_eq!(repeat_to_wire("one"), "ONE");
        assert_eq!(repeat_to_wire("garbage"), "OFF");
    }

    #[test]
    fn payload_carries_position_repeat_and_quality() {
        let payload = build_payload(
            "q-1",
            &["i1".into(), "i2".into()],
            &[10, 11],
            1,
            61_500,
            "one",
            "LOSSLESS",
            "ACCESS_TOKEN",
            "REFRESH_TOKEN",
            &track(),
        );
        assert_eq!(payload["position"], 61_500);
        assert_eq!(payload["autoplay"], true);
        assert_eq!(payload["queueInfo"]["queueId"], "q-1");
        assert_eq!(payload["queueInfo"]["repeatMode"], "ONE");
        assert_eq!(payload["queueInfo"]["shuffled"], false);
        assert_eq!(payload["queueInfo"]["maxBeforeSize"], 10);
        assert_eq!(payload["queueInfo"]["maxAfterSize"], 10);
        // Content server carries the user-selected quality, not a hardcoded tier.
        assert_eq!(payload["contentServerInfo"]["queryParameters"]["audioquality"], "LOSSLESS");
        assert_eq!(payload["contentServerInfo"]["queryParameters"]["audiomode"], "STEREO");
        // Queue server carries none.
        assert_eq!(payload["queueServerInfo"]["queryParameters"], json!({}));
        assert_eq!(payload["queueServerInfo"]["serverUrl"], QUEUE_URL);
        // OAuth handshake for the receiver's token switch.
        let oauth = &payload["contentServerInfo"]["authInfo"]["oauthServerInfo"];
        assert_eq!(oauth["formParameters"]["grant_type"], "switch_client");
        assert_eq!(oauth["formParameters"]["scope"], "r_usr");
        assert_eq!(oauth["serverUrl"], AUTH_TOKEN_URL);
        assert_eq!(oauth["authInfo"]["headerAuth"], "Bearer ACCESS_TOKEN");
        assert_eq!(oauth["authInfo"]["oauthParameters"]["accessToken"], "ACCESS_TOKEN");
        assert_eq!(oauth["authInfo"]["oauthParameters"]["refreshToken"], "REFRESH_TOKEN");
        // Current media is addressed by the OPAQUE item id, never by track id.
        assert_eq!(payload["currentMediaInfo"]["itemId"], "i2");
        assert_eq!(payload["currentMediaInfo"]["mediaId"], "11");
    }

    #[test]
    fn position_is_an_unsigned_ms_offset() {
        // position_ms is u64, so a negative offset is unrepresentable; a huge
        // value passes through and the receiver clamps to the track end.
        let payload = build_payload(
            "q", &["i".to_string()], &[5], 0, u64::MAX, "off", "HIGH", "a", "r", &track(),
        );
        assert_eq!(payload["position"], u64::MAX);
        let zero = build_payload(
            "q", &["i".to_string()], &[5], 0, 0, "off", "HIGH", "a", "r", &track(),
        );
        assert_eq!(zero["position"], 0);
    }

    #[test]
    fn media_info_maps_metadata_and_cover_urls() {
        let info = media_info(&track(), 99, "opaque-1");
        let meta = &info["metadata"];
        assert_eq!(info["itemId"], "opaque-1");
        assert_eq!(info["mediaId"], "99");
        assert_eq!(info["mediaType"], 0);
        assert_eq!(meta["title"], "Song");
        assert_eq!(meta["albumTitle"], "Album");
        assert_eq!(meta["duration"], 213_000); // seconds -> ms
        assert_eq!(meta["artists"], json!(["Artist A", "Artist B"]));
        // resources.tidal.com image ladder at 1280/640/320.
        assert_eq!(
            meta["images"]["high"]["url"],
            "https://resources.tidal.com/images/abc/def/1280x1280.jpg"
        );
        assert_eq!(
            meta["images"]["low"]["url"],
            "https://resources.tidal.com/images/abc/def/320x320.jpg"
        );
    }

    #[test]
    fn debug_output_never_contains_credentials() {
        let load = CloudQueueLoad {
            payload: build_payload(
                "q", &["i".to_string()], &[5], 0, 0, "off", "HIGH", "SECRET_ACCESS", "SECRET_REFRESH", &track(),
            ),
            queue_id: "q".into(),
            item_ids: vec!["i".into()],
            track_ids: vec![5],
        };
        let rendered = format!("{:?}", load);
        assert!(!rendered.contains("SECRET_ACCESS"));
        assert!(!rendered.contains("SECRET_REFRESH"));
    }

    #[test]
    fn sanitize_quality_accepts_known_tiers_only() {
        assert_eq!(sanitize_quality("HI_RES_LOSSLESS"), "HI_RES_LOSSLESS");
        assert_eq!(sanitize_quality("LOSSLESS"), "LOSSLESS");
        assert_eq!(sanitize_quality("HIGH"), "HIGH");
        assert_eq!(sanitize_quality("LOW"), "LOW");
        assert_eq!(sanitize_quality(""), "HI_RES_LOSSLESS");
        assert_eq!(sanitize_quality("MAX_PLUS_ULTRA"), "HI_RES_LOSSLESS");
    }

    #[test]
    fn duplicate_track_ids_survive_via_opaque_items() {
        // The queue holds the same track twice; opaque server ids are the
        // only way to address each instance. Our parallel-array invariant:
        // item_ids[k] always belongs to track_ids[k].
        let ids = vec![7u64, 7, 8];
        let items = raw_items(&ids, 0);
        for (i, item) in items.iter().enumerate() {
            assert_eq!(item["media_id"], ids[i].to_string());
            assert_eq!(item["properties"]["original_order"], i.to_string());
        }
    }
}
