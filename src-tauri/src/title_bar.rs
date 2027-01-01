//! The "System" title bar. The window library puts its own GTK header bar on
//! Wayland windows, so compositors that draw title bars (KDE) are asked for
//! theirs instead. Others (GNOME) keep the GTK header, trimmed to the height
//! of a normal title bar.

use gtk::glib::translate::ToGlibPtr;
use gtk::prelude::*;
use std::sync::atomic::Ordering;
use tauri::{Manager, WebviewWindow};

use crate::{AppState, SoneError};

// Breeze puts 8px above and below the buttons.
const HEADER_CSS: &[u8] = b"headerbar button.titlebutton { margin-top: 0; margin-bottom: 0; }";

fn compositor_draws(window: &gtk::ApplicationWindow) -> bool {
    let display = WidgetExt::display(window);
    if !display.backend().is_wayland() {
        return false;
    }
    let ptr: *mut gdk::ffi::GdkDisplay = display.to_glib_none().0;
    unsafe { gdk_wayland_sys::gdk_wayland_display_prefers_ssd(ptr as *mut _) != 0 }
}

/// Wayland windows only. Does nothing until the window has a surface.
fn request_from_compositor(window: &gtk::ApplicationWindow, enabled: bool) {
    let Some(gdk_window) = window.window() else {
        return;
    };
    let ptr: *mut gdk::ffi::GdkWindow = gdk_window.to_glib_none().0;
    unsafe {
        if enabled {
            gdk_wayland_sys::gdk_wayland_window_announce_ssd(ptr as *mut _);
        } else {
            gdk_wayland_sys::gdk_wayland_window_announce_csd(ptr as *mut _);
        }
    }
}

fn trim_gtk_header(window: &gtk::ApplicationWindow) {
    let Some(header) = window
        .titlebar()
        .and_then(|bar| bar.downcast::<gtk::EventBox>().ok())
        .and_then(|event_box| event_box.child())
        .and_then(|child| child.downcast::<gtk::HeaderBar>().ok())
    else {
        return;
    };
    header.set_has_subtitle(false);

    let Some(screen) = WidgetExt::screen(window) else {
        return;
    };
    let provider = gtk::CssProvider::new();
    if let Err(e) = provider.load_from_data(HEADER_CSS) {
        log::warn!("Title bar style failed to load: {e}");
        return;
    }
    gtk::StyleContext::add_provider_for_screen(
        &screen,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

/// Call once, on the main thread, before the window is first shown.
pub fn init(window: &WebviewWindow, enabled: bool) {
    let Ok(gtk_window) = window.gtk_window() else {
        return;
    };
    if !compositor_draws(&gtk_window) {
        trim_gtk_header(&gtk_window);
        if enabled {
            window.set_decorations(true).ok();
        }
        return;
    }
    // Every show creates a new surface, which starts without the request.
    let app = window.app_handle().clone();
    gtk_window.connect_map(move |w| {
        let enabled = app.state::<AppState>().decorations.load(Ordering::Relaxed);
        request_from_compositor(w, enabled);
    });
}

pub fn set(window: &WebviewWindow, enabled: bool) -> Result<(), SoneError> {
    let win = window.clone();
    window.run_on_main_thread(move || {
        let Ok(gtk_window) = win.gtk_window() else {
            return;
        };
        if compositor_draws(&gtk_window) {
            request_from_compositor(&gtk_window, enabled);
        } else if let Err(e) = win.set_decorations(enabled) {
            log::warn!("Title bar change failed: {e}");
        }
    })?;
    Ok(())
}

/// GTK's header ignores clicks after hide() + show() on Wayland until it is
/// rebuilt (tauri-apps/tauri#11856).
pub fn refresh_after_show(window: &WebviewWindow) {
    let win = window.clone();
    let _ = window.run_on_main_thread(move || {
        let Ok(gtk_window) = win.gtk_window() else {
            return;
        };
        if WidgetExt::display(&gtk_window).backend().is_wayland() && !compositor_draws(&gtk_window)
        {
            let _ = win.set_decorations(false);
            let _ = win.set_decorations(true);
        }
    });
}
