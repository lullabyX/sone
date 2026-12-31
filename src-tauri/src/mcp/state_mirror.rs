use crate::local::is_local_id;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::RwLock;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct NowPlayingSnapshot {
    pub track_id: Option<u64>,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_seconds: u32,
    pub position_seconds: u32,
    pub is_playing: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct QueueTrackSnapshot {
    pub id: u64,
    pub title: String,
    pub artist: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local: bool,
}

#[derive(Default, Debug)]
pub struct McpState {
    pub now_playing: Option<NowPlayingSnapshot>,
    pub queue: Vec<QueueTrackSnapshot>,
}

impl McpState {
    pub fn forget_local(&mut self) {
        self.now_playing
            .take_if(|playing| playing.track_id.is_some_and(is_local_id));
        self.queue.retain(|track| !is_local_id(track.id));
    }
}

pub type McpStateRef = Arc<RwLock<McpState>>;

pub fn new_state() -> McpStateRef {
    Arc::new(RwLock::new(McpState::default()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::LOCAL_ID_BASE;
    use serde_json::{json, Value};

    fn state(playing: Option<u64>, queue: &[u64]) -> McpState {
        McpState {
            now_playing: Some(NowPlayingSnapshot {
                track_id: playing,
                ..Default::default()
            }),
            queue: queue
                .iter()
                .map(|&id| QueueTrackSnapshot {
                    id,
                    ..Default::default()
                })
                .collect(),
        }
    }

    fn queued(state: &McpState) -> Vec<u64> {
        state.queue.iter().map(|track| track.id).collect()
    }

    /// What the page publishes, as an MCP client gets to read it.
    fn round_trip<T: Serialize + serde::de::DeserializeOwned>(page: Value) -> Value {
        serde_json::to_value(serde_json::from_value::<T>(page).unwrap()).unwrap()
    }

    #[test]
    fn only_local_songs_are_marked_local() {
        let playing = |mark: Value| {
            let mut page = json!({
                "trackId": 1, "title": "t", "artist": "a", "album": null,
                "durationSeconds": 1, "positionSeconds": 0, "isPlaying": true,
            });
            page["local"] = mark;
            round_trip::<NowPlayingSnapshot>(page)
        };
        assert_eq!(playing(json!(true))["local"], true);
        assert!(playing(json!(false)).get("local").is_none());

        let queued = json!({ "id": 1, "title": "t", "artist": "a", "local": true });
        assert_eq!(round_trip::<QueueTrackSnapshot>(queued.clone()), queued);
        let unmarked = json!({ "id": 1, "title": "t", "artist": "a" });
        assert_eq!(round_trip::<QueueTrackSnapshot>(unmarked.clone()), unmarked);
    }

    #[test]
    fn forgetting_local_songs_keeps_the_others() {
        let mut playing_local = state(Some(LOCAL_ID_BASE), &[1, LOCAL_ID_BASE + 1, 2]);
        playing_local.forget_local();
        assert!(playing_local.now_playing.is_none());
        assert_eq!(queued(&playing_local), [1, 2]);

        for other in [Some(3), None] {
            let mut playing_other = state(other, &[LOCAL_ID_BASE]);
            playing_other.forget_local();
            assert_eq!(playing_other.now_playing.unwrap().track_id, other);
            assert!(playing_other.queue.is_empty());
        }
    }
}
