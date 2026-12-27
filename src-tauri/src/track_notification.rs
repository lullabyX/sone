use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};

use tokio::sync::OnceCell;
use zbus::zvariant::Value;

use crate::error::SoneError;

#[zbus::proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications"
)]
trait Notifications {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: &[&str],
        hints: HashMap<&str, Value<'_>>,
        expire_timeout: i32,
    ) -> zbus::Result<u32>;
}

// Kept open: some servers only let the connection that sent a notification
// replace it.
static BUS: OnceCell<zbus::Connection> = OnceCell::const_new();
static LAST_ID: AtomicU32 = AtomicU32::new(0);

/// The body may be read as markup, so "Simon & Garfunkel" must be escaped.
fn escape_markup(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

async fn send(title: &str, artist: &str) -> zbus::Result<()> {
    let bus = BUS.get_or_try_init(zbus::Connection::session).await?;
    let id = NotificationsProxy::new(bus)
        .await?
        .notify(
            "SONE",
            LAST_ID.load(Ordering::Relaxed),
            "io.github.lullabyX.sone",
            title,
            &escape_markup(artist),
            &[],
            HashMap::new(),
            -1,
        )
        .await?;
    LAST_ID.store(id, Ordering::Relaxed);
    Ok(())
}

/// Shows the new track, replacing the notification of the one before it.
#[tauri::command]
pub async fn notify_track(title: String, artist: String) -> Result<(), SoneError> {
    if let Err(e) = send(&title, &artist).await {
        log::warn!("Track notification failed: {e}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::escape_markup;

    #[test]
    fn markup_characters_are_escaped_once() {
        assert_eq!(escape_markup("A & B <live>"), "A &amp; B &lt;live&gt;");
    }
}
