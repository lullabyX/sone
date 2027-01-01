use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::RwLock;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct NowPlayingSnapshot {
    pub track_id: Option<u64>,
    pub title: String,
    pub artist: String,
    /// Each credited artist by name.
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub isrc: Option<String>,
    pub playing_from: Option<PlayingFromSnapshot>,
    pub duration_seconds: u32,
    pub position_seconds: u32,
    pub is_playing: bool,
}

/// The album, playlist, mix or other list the track is played from.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct PlayingFromSnapshot {
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct QueueTrackSnapshot {
    pub id: u64,
    pub title: String,
    pub artist: String,
}

/// The format of the stream TIDAL serves for the current track.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct SourceSnapshot {
    pub codec: Option<String>,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u32>,
    pub audio_quality: Option<String>,
}

#[derive(Default, Debug)]
pub struct McpState {
    pub now_playing: Option<NowPlayingSnapshot>,
    /// None until the current track's stream is known.
    pub source: Option<SourceSnapshot>,
    pub queue: Vec<QueueTrackSnapshot>,
}

pub type McpStateRef = Arc<RwLock<McpState>>;

pub fn new_state() -> McpStateRef {
    Arc::new(RwLock::new(McpState::default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn now_playing_reads_and_writes_what_the_frontend_publishes() {
        let published = serde_json::json!({
            "trackId": 7,
            "title": "Partita",
            "artist": "Bach, Hilary Hahn",
            "artists": ["Bach", "Hilary Hahn"],
            "album": null,
            "isrc": "GBAYE0601498",
            "playingFrom": { "type": "playlist", "name": "Evening" },
            "durationSeconds": 200,
            "positionSeconds": 3,
            "isPlaying": true,
        });
        let snapshot: NowPlayingSnapshot = serde_json::from_value(published.clone()).unwrap();
        assert_eq!(serde_json::to_value(snapshot).unwrap(), published);
    }
}
