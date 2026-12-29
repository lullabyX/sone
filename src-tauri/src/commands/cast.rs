use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tauri::State;

use crate::audio::{OutputTarget, StoppedPlayback};
use crate::cast::client::connect_tls;
use crate::cast::discovery::{discover, CastDeviceInfo};
use crate::cast::rules::ReceiverKind;
use crate::cast::session::{CastSession, Emitter};
use crate::cast::stream_server::StreamServer;
use crate::AppState;
use crate::SoneError;

const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CastStatus {
    pub device: Option<CastDeviceInfo>,
    /// "sone" | "default"
    pub receiver: Option<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CastConnected {
    #[serde(flatten)]
    pub status: CastStatus,
    /// The playback the switch stopped, to go on with on the device.
    pub stopped: Option<StoppedPlayback>,
}

fn status_of(session: Option<&CastSession>) -> CastStatus {
    CastStatus {
        device: session.map(|s| s.device().clone()),
        receiver: session.map(|s| {
            match s.receiver() {
                ReceiverKind::Sone => "sone",
                ReceiverKind::Default => "default",
            }
            .to_string()
        }),
    }
}

fn cast_error(e: impl std::fmt::Display) -> SoneError {
    SoneError::Network(e.to_string())
}

/// Ends `session` off the async runtime: STOP waits for the device's reply.
async fn stop_session(session: Arc<CastSession>) {
    if let Err(e) = tokio::task::spawn_blocking(move || session.stop()).await {
        log::warn!("[cast] stopping the session failed: {e}");
    }
}

/// Returns the playback the switch stopped.
async fn set_output_target(state: &AppState, target: OutputTarget) -> Option<StoppedPlayback> {
    let player = state.audio_player.clone();
    match tokio::task::spawn_blocking(move || player.set_output_target(target)).await {
        Ok(Ok(stopped_at)) => stopped_at,
        Ok(Err(e)) => {
            log::warn!("[cast] stopping playback for the output switch: {e}");
            None
        }
        Err(e) => {
            log::warn!("[cast] switching the output failed: {e}");
            None
        }
    }
}

#[tauri::command]
pub async fn cast_discover(state: State<'_, AppState>) -> Result<Vec<CastDeviceInfo>, SoneError> {
    let devices = tokio::task::spawn_blocking(|| discover(DISCOVERY_TIMEOUT))
        .await
        .map_err(cast_error)?;
    *state.cast.devices.lock().unwrap() = devices.clone();
    Ok(devices)
}

/// Moves output to the device. Playback stops; the caller replays at the position.
/// Leaving another device, output is on this computer until this one is up.
#[tauri::command(rename_all = "camelCase")]
pub async fn cast_connect(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    device_id: String,
) -> Result<CastConnected, SoneError> {
    let _switching = state.cast.switching.lock().await;
    let device = state
        .cast
        .devices
        .lock()
        .unwrap()
        .iter()
        .find(|d| d.id == device_id)
        .cloned()
        .ok_or_else(|| cast_error(format!("cast device {device_id} not found")))?;

    let previous = state.cast.session.lock().unwrap().take();
    *state.cast.run.lock().unwrap() = None;
    if let Some(previous) = previous {
        // Before STOP, which waits on the old device: until output is here, a
        // play would stream into its closed tap.
        set_output_target(state.inner(), OutputTarget::Local).await;
        stop_session(previous).await;
    }

    let started = async {
        let server = state
            .cast
            .server
            .get_or_try_init(StreamServer::start)
            .await
            .map(Arc::clone)
            .map_err(cast_error)?;
        let meta = Arc::clone(&state.cast.meta);
        let hosts = Arc::clone(&state.cast.stream_hosts);
        let emitter: Arc<dyn Emitter> = Arc::new(app);
        tokio::task::spawn_blocking(move || {
            let conn = connect_tls(device.host, device.port)?;
            CastSession::start(conn, device, server, emitter, meta, hosts)
        })
        .await
        .map_err(cast_error)?
        .map_err(cast_error)
    }
    .await;

    let session = started?;
    let stopped = set_output_target(state.inner(), OutputTarget::Cast(session.tap())).await;
    let status = status_of(Some(&session));
    *state.cast.session.lock().unwrap() = Some(session);
    Ok(CastConnected { status, stopped })
}

#[tauri::command]
pub async fn cast_disconnect(state: State<'_, AppState>) -> Result<(), SoneError> {
    let _switching = state.cast.switching.lock().await;
    let Some(session) = state.cast.session.lock().unwrap().take() else {
        return Ok(());
    };
    stop_session(session).await;
    *state.cast.run.lock().unwrap() = None;
    set_output_target(state.inner(), OutputTarget::Local).await;
    Ok(())
}

#[tauri::command]
pub fn cast_status(state: State<'_, AppState>) -> CastStatus {
    status_of(state.cast.session().as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_without_a_session_is_empty() {
        let status = serde_json::to_value(status_of(None)).unwrap();
        assert_eq!(
            status,
            serde_json::json!({"device": null, "receiver": null})
        );
    }

    #[test]
    fn connected_reports_the_playback_it_stopped() {
        let connected = CastConnected {
            status: status_of(None),
            stopped: Some(StoppedPlayback {
                track_id: Some(5),
                position_secs: Some(61.5),
            }),
        };
        assert_eq!(
            serde_json::to_value(connected).unwrap(),
            serde_json::json!({
                "device": null,
                "receiver": null,
                "stopped": {"trackId": 5, "positionSecs": 61.5},
            })
        );
    }
}
