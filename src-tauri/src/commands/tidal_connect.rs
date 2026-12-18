use tauri::State;
use crate::AppState;
use crate::tidal_connect::linkplay::PlayerStatusRaw;
use crate::tidal_connect::models::{ConnectDevice, PlaybackCommand, ReceiverNowPlaying};

#[tauri::command]
pub async fn tidal_connect_start_discovery(state: State<'_, AppState>) -> Result<(), String> {
    let mut engine = state.tidal_connect.discovery.write().await;
    engine.start().await
}

#[tauri::command]
pub async fn tidal_connect_stop_discovery(state: State<'_, AppState>) -> Result<(), String> {
    let mut engine = state.tidal_connect.discovery.write().await;
    engine.stop().await
}

#[tauri::command]
pub async fn tidal_connect_get_available_devices(
    state: State<'_, AppState>,
) -> Result<Vec<ConnectDevice>, String> {
    let engine = state.tidal_connect.discovery.read().await;
    Ok(engine.get_devices().await)
}

#[tauri::command]
pub async fn tidal_connect_select_device(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    device_id: String,
) -> Result<(), String> {
    if device_id == "local" {
        crate::tidal_connect::teardown_cast(&state.tidal_connect).await;
        state.tidal_connect.client.set_cast_active(false);
        state.tidal_connect.client.disconnect().await;
        let mut active = state.tidal_connect.active_device.write().await;
        *active = None;
        return Ok(());
    }

    let engine = state.tidal_connect.discovery.read().await;
    let devices = engine.get_devices().await;
    let selected = devices.into_iter().find(|d| d.id == device_id);

    match selected {
        Some(dev) => {
            let dev_for_notify = dev.clone();
            let target_host = dev
                .addresses
                .iter()
                .find(|a| !a.contains(':')) // Prefer IPv4
                .unwrap_or(&dev.host);

            state
                .tidal_connect
                .client
                .connect(&dev.id, target_host, dev.port, Some(app.clone()))
                .await?;

            let _ = state.audio_player.stop();

            // Receiver-state adoption probe (juanluisbaptiste report,
            // 2026-11-25): selecting a receiver that is already playing its
            // own content used to look idle to Sone. The LinkPlay path cannot
            // adopt the receiver's own queue into a cast (its source may not
            // even be TIDAL), but Sone must not pretend the receiver is
            // idle: probe once and surface the now-playing state. Best
            // effort: non-LinkPlay receivers (no httpapi on 443, e.g. the
            // Samsung HW-Q990H report) fail the probe silently and selection
            // proceeds unaffected.
            if let Ok(body) = state
                .tidal_connect
                .linkplay
                .raw(target_host, "getPlayerStatus")
                .await
            {
                if let Ok(raw) = serde_json::from_str::<PlayerStatusRaw>(&body) {
                    if raw.status == "play" || raw.status == "pause" {
                        let payload = ReceiverNowPlaying {
                            status: raw.status,
                            title: raw.title,
                            artist: raw.artist,
                            album: raw.album,
                            // `curpos` may be microsecond-scaled and frozen
                            // after a receiver seek (A98 firmware quirk);
                            // clamp into the track so a bogus reading cannot
                            // display as past-the-end.
                            position_secs: (raw.curpos as f64 / 1000.0)
                                .clamp(0.0, raw.totlen as f64 / 1000.0),
                            duration_secs: raw.totlen as f64 / 1000.0,
                        };
                        use tauri::Emitter;
                        let _ = app.emit("tidal-connect:receiver-now-playing", &payload);
                    }
                }
            }

            let mut active = state.tidal_connect.active_device.write().await;
            *active = Some(dev);
            drop(active);
            // A deliberate selection starts the idle countdown fresh.
            crate::tidal_connect::touch_cast_activity(&state.tidal_connect).await;

            // Notify the renderer so activeDeviceAtom mirrors backend-driven
            // selection (SONE_CAST_DEVICE autoselect, or any future backend
            // path). Without this the frontend still holds localDevice and
            // routes set_volume to the local DAC instead of the receiver.
            {
                use tauri::Emitter;
                let _ = app.emit("tidal-connect:device-selected", &dev_for_notify);
            }

            // The 1 s poller drives push-URL cast events (track end, knob
            // volume changes via LinkPlay's own status). Cheap while idle.
            // Takes ownership of app; the emit above must happen first.
            crate::tidal_connect::ensure_cast_poller(app, &state.tidal_connect).await;

            Ok(())
        }
        None => Err("Device not found".to_string()),
    }
}

#[tauri::command]
pub async fn tidal_connect_get_active_device(
    state: State<'_, AppState>,
) -> Result<Option<ConnectDevice>, String> {
    // Predicates are read BEFORE the write lock: holding active_device.write()
    // across `is_connected()` (session RwLock) and the cast_host read made this
    // the one command a wedged client could use to stall every renderer
    // refresh behind a foreign lock, while the lock carries no await of its
    // own once the predicates are known.
    let active = state.tidal_connect.active_device.write().await;
    // Deliberate selections must survive the receiver's normal lifecycle:
    // certified receivers idle-close the WebSocket session ~30 s in, which
    // is routine for push-URL casts (the session only matters at cast
    // setup). Clearing the selection on `!connected && !cast_alive` used to
    // wipe a just-selected device on the next renderer poll, so every
    // transport command silently routed to the local GStreamer path while
    // the receiver kept streaming (2026-10-24 smoke run: MPRIS
    // pause/stop were no-ops and the harness could not stop media).
    // Selection is now cleared ONLY by an explicit local select or device
    // teardown; loss and change surface through on-demand reconnection.
    Ok(active.clone())
}

#[tauri::command]
pub async fn tidal_connect_send_command(
    state: State<'_, AppState>,
    command: PlaybackCommand,
) -> Result<(), String> {
    let active = state.tidal_connect.active_device.read().await;
    match &*active {
        Some(dev) => {
            log::info!("Sending command {:?} to remote device {}", command, dev.name);
            if !state.tidal_connect.client.is_connected().await {
                log::info!("TIDAL Connect session inactive, reconnecting to {}...", dev.name);
                let target_host = dev
                    .addresses
                    .iter()
                    .find(|a| !a.contains(':'))
                    .unwrap_or(&dev.host);
                let _ = state.tidal_connect.client.connect(&dev.id, target_host, dev.port, None).await;
            }
            match command {
                PlaybackCommand::Play => state.tidal_connect.client.play().await,
                PlaybackCommand::Pause => state.tidal_connect.client.pause().await,
                PlaybackCommand::Stop => state.tidal_connect.client.stop().await,
                PlaybackCommand::Next | PlaybackCommand::Previous => Ok(()),
                PlaybackCommand::Seek { position_ms } => {
                    state.tidal_connect.client.seek(position_ms as f64 / 1000.0).await
                }
                PlaybackCommand::SetVolume { volume } => {
                    state.tidal_connect.client.set_volume(volume).await
                }
                PlaybackCommand::SetMute { mute } => {
                    state.tidal_connect.client.set_mute(mute).await
                }
            }
        }
        None => Err("No active remote device selected".to_string()),
    }
}
