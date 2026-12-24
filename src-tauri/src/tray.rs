use std::sync::RwLock;

use ksni::menu::{MenuItem, StandardItem};
use ksni::TrayMethods;
use tauri::{Emitter, Manager};

#[derive(Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayLabels {
    show: String,
    play_pause: String,
    next: String,
    previous: String,
    quit: String,
}

impl Default for TrayLabels {
    fn default() -> Self {
        Self {
            show: "Show".into(),
            play_pause: "Play / Pause".into(),
            next: "Next Track".into(),
            previous: "Previous Track".into(),
            quit: "Quit".into(),
        }
    }
}

/// The menu's texts, kept apart from the tray because the app sends them
/// before the tray is registered.
#[derive(Default)]
pub struct TrayLabelsState(RwLock<TrayLabels>);

impl TrayLabelsState {
    pub fn set(&self, labels: TrayLabels) {
        *self.0.write().unwrap_or_else(|p| p.into_inner()) = labels;
    }

    fn get(&self) -> TrayLabels {
        self.0.read().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

/// Redraws the menu if there is a tray yet; it reads the labels itself.
pub async fn refresh(app: &tauri::AppHandle) {
    if let Some(tray) = app.try_state::<TrayHandle>() {
        tray.0.update(|_| {}).await;
    }
}

/// Wrapper around ksni::Handle for tooltip updates.
/// Stored in Tauri managed state via `app.manage()`.
pub struct TrayHandle(ksni::Handle<SoneTray>);

impl TrayHandle {
    pub async fn update_tooltip(&self, text: String) {
        self.0
            .update(move |tray| {
                tray.tooltip = text;
            })
            .await;
    }
}

struct SoneTray {
    app_handle: tauri::AppHandle,
    tooltip: String,
    icon: ksni::Icon,
}

impl std::fmt::Debug for SoneTray {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SoneTray")
            .field("tooltip", &self.tooltip)
            .finish()
    }
}

/// Convert RGBA8 pixel data to ARGB32 in network byte order (big-endian),
/// as required by the StatusNotifierItem D-Bus protocol.
fn rgba_to_argb(rgba: &[u8]) -> Vec<u8> {
    let mut argb = Vec::with_capacity(rgba.len());
    for pixel in rgba.chunks_exact(4) {
        argb.push(pixel[3]); // A
        argb.push(pixel[0]); // R
        argb.push(pixel[1]); // G
        argb.push(pixel[2]); // B
    }
    argb
}

pub(crate) fn restore_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();

        // Wayland GTK CSD workaround: after hide()+show(), GTK client-side
        // decoration hit-test regions go stale — buttons render but ignore
        // pointer events.  Toggling decorations forces GTK to recalculate.
        //
        // Only relevant when native chrome is active (the escape-hatch path).
        // The custom React titlebar isn't subject to this hit-test staleness,
        // so we skip the flicker entirely in the default case.
        //
        // Per tauri-apps/tauri#11856 the bug reproduces on KDE Wayland too,
        // so no desktop-specific skip.
        if std::env::var("WAYLAND_DISPLAY").is_ok() {
            let state = app.state::<crate::AppState>();
            let wants = state
                .decorations
                .load(std::sync::atomic::Ordering::Relaxed);
            if wants {
                let _ = window.set_decorations(false);
                let _ = window.set_decorations(true);
            }
        }
    }
}

impl ksni::Tray for SoneTray {
    fn id(&self) -> String {
        "sone".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![self.icon.clone()]
    }

    fn title(&self) -> String {
        self.tooltip.clone()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: self.tooltip.clone(),
            description: String::new(),
            icon_name: String::new(),
            icon_pixmap: Vec::new(),
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        restore_window(&self.app_handle);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        menu_items(self.app_handle.state::<TrayLabelsState>().get())
    }
}

fn menu_items(labels: TrayLabels) -> Vec<MenuItem<SoneTray>> {
    vec![
        StandardItem {
            label: labels.show,
            activate: Box::new(|this: &mut SoneTray| {
                restore_window(&this.app_handle);
            }),
            ..Default::default()
        }
        .into(),
        MenuItem::Separator,
        StandardItem {
            label: labels.play_pause,
            activate: Box::new(|this: &mut SoneTray| {
                this.app_handle.emit("tray:toggle-play", ()).ok();
            }),
            ..Default::default()
        }
        .into(),
        StandardItem {
            label: labels.next,
            activate: Box::new(|this: &mut SoneTray| {
                this.app_handle.emit("tray:next-track", ()).ok();
            }),
            ..Default::default()
        }
        .into(),
        StandardItem {
            label: labels.previous,
            activate: Box::new(|this: &mut SoneTray| {
                this.app_handle.emit("tray:prev-track", ()).ok();
            }),
            ..Default::default()
        }
        .into(),
        MenuItem::Separator,
        StandardItem {
            label: labels.quit,
            activate: Box::new(|this: &mut SoneTray| {
                this.app_handle.exit(0);
            }),
            ..Default::default()
        }
        .into(),
    ]
}

/// Spawn the ksni tray on the tokio runtime. Non-blocking — registers the
/// tray handle in Tauri state once the D-Bus connection is established.
/// If it fails, logs a warning and disables minimize-to-tray.
pub fn setup(app: &tauri::App) {
    let icon_bytes = include_bytes!("../icons/icon.png");
    let icon = match image::load_from_memory(icon_bytes) {
        Ok(img) => {
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            ksni::Icon {
                width: w as i32,
                height: h as i32,
                data: rgba_to_argb(rgba.as_raw()),
            }
        }
        Err(e) => {
            log::warn!("Failed to decode tray icon: {e}");
            return;
        }
    };

    let tray = SoneTray {
        app_handle: app.handle().clone(),
        tooltip: "Sone".into(),
        icon,
    };

    let app_handle = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        // In Flatpak/Snap sandbox, ksni can't own a well-known D-Bus name
        // (would need --own-name with a dynamic PID-based name).
        // disable_dbus_name makes it register via the unique connection name instead.
        let is_sandboxed =
            std::env::var("FLATPAK_ID").is_ok() || std::env::var("SNAP").is_ok();
        match tray.disable_dbus_name(is_sandboxed).spawn().await {
            Ok(handle) => {
                app_handle.manage(TrayHandle(handle));
                // Labels may have arrived while it was being registered.
                refresh(&app_handle).await;
                log::info!("ksni tray icon registered");
            }
            Err(e) => {
                log::warn!("Failed to create ksni tray: {e}");
                let state = app_handle.state::<crate::AppState>();
                state
                    .minimize_to_tray
                    .store(false, std::sync::atomic::Ordering::Relaxed);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(state: &TrayLabelsState) -> Vec<String> {
        menu_items(state.get())
            .into_iter()
            .filter_map(|item| match item {
                MenuItem::Standard(item) => Some(item.label),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn menu_is_english_until_labels_arrive() {
        let state = TrayLabelsState::default();
        assert_eq!(
            texts(&state),
            [
                "Show",
                "Play / Pause",
                "Next Track",
                "Previous Track",
                "Quit"
            ]
        );
    }

    #[test]
    fn labels_sent_before_the_tray_exists_are_in_its_menu() {
        let state = TrayLabelsState::default();
        let sent = serde_json::json!({
            "show": "Anzeigen",
            "playPause": "Wiedergabe / Pause",
            "next": "Weiter",
            "previous": "Zurück",
            "quit": "Beenden",
        });
        state.set(serde_json::from_value(sent).unwrap());
        assert_eq!(
            texts(&state),
            [
                "Anzeigen",
                "Wiedergabe / Pause",
                "Weiter",
                "Zurück",
                "Beenden"
            ]
        );
    }
}
