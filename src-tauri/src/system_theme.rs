//! Whether the desktop is set to dark, read from the XDG settings portal,
//! which works the same inside Flatpak and Snap.

use futures_util::StreamExt;
use tauri::Emitter;
use zbus::zvariant::{OwnedValue, Value};

const NAMESPACE: &str = "org.freedesktop.appearance";
const KEY: &str = "color-scheme";

#[zbus::proxy(
    interface = "org.freedesktop.portal.Settings",
    default_service = "org.freedesktop.portal.Desktop",
    default_path = "/org/freedesktop/portal/desktop"
)]
trait PortalSettings {
    fn read(&self, namespace: &str, key: &str) -> zbus::Result<OwnedValue>;
    #[zbus(signal)]
    fn setting_changed(&self, namespace: &str, key: &str, value: Value<'_>) -> zbus::Result<()>;
}

/// 1 is dark, 2 is light and 0 is no preference, which is what GNOME reports
/// for its light style. `Read` wraps the number in a second variant.
fn is_dark(value: &Value<'_>) -> Option<bool> {
    match value {
        Value::Value(inner) => is_dark(inner),
        Value::U32(scheme) => Some(*scheme == 1),
        _ => None,
    }
}

/// `None` when the desktop does not say.
#[tauri::command]
pub async fn get_system_dark() -> Option<bool> {
    let conn = zbus::Connection::session().await.ok()?;
    let portal = PortalSettingsProxy::new(&conn).await.ok()?;
    let value = portal.read(NAMESPACE, KEY).await.ok()?;
    is_dark(&value)
}

pub fn spawn_watcher(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        if let Err(e) = watch(&app).await {
            log::debug!("[theme] cannot follow the desktop's color scheme: {e}");
        }
    });
}

async fn watch(app: &tauri::AppHandle) -> zbus::Result<()> {
    let conn = zbus::Connection::session().await?;
    let portal = PortalSettingsProxy::new(&conn).await?;
    let mut changes = portal.receive_setting_changed().await?;
    while let Some(change) = changes.next().await {
        let args = change.args()?;
        if args.namespace == NAMESPACE && args.key == KEY {
            if let Some(dark) = is_dark(&args.value) {
                app.emit("system-dark-changed", dark).ok();
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_color_scheme_through_both_variants() {
        assert_eq!(is_dark(&Value::U32(1)), Some(true));
        assert_eq!(is_dark(&Value::Value(Box::new(Value::U32(2)))), Some(false));
        assert_eq!(is_dark(&Value::U32(0)), Some(false));
        assert_eq!(is_dark(&Value::from("dark")), None);
    }
}
