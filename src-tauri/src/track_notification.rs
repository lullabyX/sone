use std::collections::HashMap;

use tokio::sync::{Mutex, OnceCell};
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

    fn close_notification(&self, id: u32) -> zbus::Result<()>;
}

// Kept open: some servers only let the connection that sent a notification
// close it.
static BUS: OnceCell<zbus::Connection> = OnceCell::const_new();
// Held while sending, so quick skips can't leave two notifications open.
static LAST_ID: Mutex<u32> = Mutex::const_new(0);

/// The body may be read as markup, so "Simon & Garfunkel" must be escaped.
fn escape_markup(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

async fn send(title: &str, artist: &str) -> zbus::Result<()> {
    let bus = BUS.get_or_try_init(zbus::Connection::session).await?;
    let server = NotificationsProxy::new(bus).await?;
    let mut last_id = LAST_ID.lock().await;
    if *last_id != 0 {
        // Closed, not replaced: Plasma shows no popup when it replaces an
        // expired notification. Servers may refuse to close an expired one.
        let _ = server.close_notification(*last_id).await;
    }
    *last_id = server
        .notify(
            "SONE",
            0,
            "io.github.lullabyX.sone",
            title,
            &escape_markup(artist),
            &[],
            HashMap::new(),
            -1,
        )
        .await?;
    Ok(())
}

/// Shows the new track and closes the notification of the one before it.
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
