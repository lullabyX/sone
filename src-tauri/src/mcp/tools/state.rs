use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::schemars::JsonSchema;
use rmcp::{ErrorData, tool_router};
use serde::Deserialize;
use tauri::Manager;

use crate::AppState;
use crate::mcp::server::SoneMcpServer;
use crate::mcp::state_mirror::McpState;
use crate::signal_path::SignalPath;

use super::util::NoArgs;

#[derive(Deserialize, JsonSchema)]
pub struct GetQueueArgs {
    /// Max items to return (default 20, max 50).
    pub limit: Option<u32>,
}

fn signal_path_json(state: &McpState, path: &SignalPath) -> serde_json::Value {
    serde_json::json!({
        "trackId": state.now_playing.as_ref().and_then(|np| np.track_id),
        "source": state.source,
        "signalPath": path,
    })
}

#[tool_router(router = state_tools, vis = "pub(crate)")]
impl SoneMcpServer {
    #[rmcp::tool(
        name = "get_now_playing",
        description = "Get the currently-playing track, each credited artist, its ISRC, what it is played from (playingFrom: the album, playlist, mix or other list), position, duration, and play state. Returns nowPlaying:null if nothing is playing."
    )]
    async fn get_now_playing(
        &self,
        Parameters(_): Parameters<NoArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let state = self.app_handle.state::<AppState>();
        let s = state.mcp_state.read().await;
        let json = match &s.now_playing {
            Some(np) => serde_json::json!({ "nowPlaying": np }),
            None => serde_json::json!({ "nowPlaying": null }),
        };
        Ok(CallToolResult::success(vec![rmcp::model::ContentBlock::text(
            json.to_string(),
        )]))
    }

    #[rmcp::tool(
        name = "get_signal_path",
        description = "Get how the current track's audio travels from TIDAL to the output device. `source` is the stream TIDAL serves (codec, sampleRate in Hz, bitDepth, audioQuality), null while a track loads. `signalPath` has the decoded and output formats, output device, exclusive and bit-perfect mode, any resampling or format change, volume (1.0 = unchanged), and the DAC and system mixer. Unknown values are null."
    )]
    async fn get_signal_path(
        &self,
        Parameters(_): Parameters<NoArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let state = self.app_handle.state::<AppState>();
        // Runs pactl, so off the async threads.
        let probe = state.pipeline_probe.clone();
        tokio::task::spawn_blocking(move || probe.refresh())
            .await
            .map_err(|e| ErrorData::internal_error(format!("signal path probe: {e}"), None))?;
        let s = state.mcp_state.read().await;
        let json = signal_path_json(&s, &state.signal_path.snapshot());
        Ok(CallToolResult::success(vec![rmcp::model::ContentBlock::text(
            json.to_string(),
        )]))
    }

    #[rmcp::tool(
        name = "get_queue",
        description = "Get the upcoming tracks in the play queue. Returns up to `limit` items from the front of the queue."
    )]
    async fn get_queue(
        &self,
        Parameters(args): Parameters<GetQueueArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let limit = args.limit.unwrap_or(20).min(50) as usize;
        let state = self.app_handle.state::<AppState>();
        let s = state.mcp_state.read().await;
        let take: Vec<_> = s.queue.iter().take(limit).cloned().collect();
        let total = s.queue.len();
        let json = serde_json::json!({ "queue": take, "totalSnapshot": total });
        Ok(CallToolResult::success(vec![rmcp::model::ContentBlock::text(
            json.to_string(),
        )]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::{NowPlayingSnapshot, SourceSnapshot};

    #[test]
    fn a_playing_track_has_its_source_and_its_path() {
        let state = McpState {
            now_playing: Some(NowPlayingSnapshot {
                track_id: Some(7),
                ..Default::default()
            }),
            source: Some(SourceSnapshot {
                codec: Some("flac".into()),
                sample_rate: Some(96_000),
                bit_depth: Some(24),
                audio_quality: Some("HI_RES_LOSSLESS".into()),
            }),
            ..Default::default()
        };
        let path = SignalPath {
            backend: Some("DirectAlsa".into()),
            output_rate: Some(48_000),
            resampled_from: Some(96_000),
            resampled_to: Some(48_000),
            ..Default::default()
        };
        let json = signal_path_json(&state, &path);
        assert_eq!(json["trackId"], 7);
        assert_eq!(
            json["source"],
            serde_json::json!({
                "codec": "flac",
                "sampleRate": 96_000,
                "bitDepth": 24,
                "audioQuality": "HI_RES_LOSSLESS",
            })
        );
        assert_eq!(json["signalPath"]["backend"], "DirectAlsa");
        assert_eq!(json["signalPath"]["resampledFrom"], 96_000);
        assert_eq!(json["signalPath"]["outputRate"], 48_000);
    }

    #[test]
    fn what_is_unknown_is_null_and_not_left_out() {
        let json = signal_path_json(&McpState::default(), &SignalPath::default());
        for (of, key) in [
            (&json, "trackId"),
            (&json, "source"),
            (&json["signalPath"], "decodedFormat"),
            (&json["signalPath"], "dac"),
        ] {
            assert!(of.get(key).is_some_and(|v| v.is_null()), "{key}");
        }
    }
}
