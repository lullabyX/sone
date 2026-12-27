//! The bouncing bars of the playing row, drawn on a surface of their own.
//!
//! WebKitGTK on GTK 3 presents the whole window again for every frame that
//! changes, so three small bars bouncing at 60 fps cost as much as redrawing
//! everything (#352). While the page is still the frontend hands the bars to
//! this module, which draws the same bounce in a tiny popup laid over the row:
//! on Wayland GTK maps it as a subsurface, presented by itself.

use serde::Deserialize;

/// One bounce, as `barBounce` in App.css.
const PERIOD_MS: f64 = 1000.0;
/// Each bar starts this much after the one before it.
const STAGGER_MS: f64 = 200.0;
/// The bars shrink to this share of their height.
const MIN_SCALE: f64 = 0.4;
/// A longer trip from the page than this is a clock change, not a delay.
const MAX_TRIP_MS: f64 = 250.0;

/// Where the page's bars are, in window pixels, and where their bounce is.
#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Placement {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub bar_width: f64,
    /// Red, green, blue 0–255 and alpha 0–1.
    pub color: [f64; 4],
    /// Where the first bar's bounce was at `at_epoch_ms`.
    pub phase_ms: f64,
    pub at_epoch_ms: f64,
}

/// CSS `ease-in-out`, `cubic-bezier(0.42, 0, 0.58, 1)`.
fn ease_in_out(x: f64) -> f64 {
    const X1: f64 = 0.42;
    const X2: f64 = 0.58;
    // The curve's x rises with t, so halve the interval until t gives x.
    let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
    for _ in 0..40 {
        let t = (lo + hi) / 2.0;
        let u = 1.0 - t;
        if 3.0 * u * u * t * X1 + 3.0 * u * t * t * X2 + t * t * t < x {
            lo = t;
        } else {
            hi = t;
        }
    }
    let t = (lo + hi) / 2.0;
    // y1 = 0 and y2 = 1.
    3.0 * (1.0 - t) * t * t + t * t * t
}

/// How tall a bar is, as a share of its full height, `progress` (0–1) of the
/// way through a bounce.
pub fn bar_scale(progress: f64) -> f64 {
    // Up over the first half, back down over the second, each half eased.
    let (from, to, t) = if progress < 0.5 {
        (MIN_SCALE, 1.0, progress * 2.0)
    } else {
        (1.0, MIN_SCALE, progress * 2.0 - 1.0)
    };
    from + (to - from) * ease_in_out(t)
}

/// How far bar `index` is through its bounce when the first bar is at
/// `phase_ms`.
pub fn bar_progress(phase_ms: f64, index: usize) -> f64 {
    (phase_ms - STAGGER_MS * index as f64).rem_euclid(PERIOD_MS) / PERIOD_MS
}

/// The first bar's phase now, given the one the page measured before sending.
pub fn phase_on_arrival(placement: &Placement, now_epoch_ms: f64) -> f64 {
    let trip = (now_epoch_ms - placement.at_epoch_ms).clamp(0.0, MAX_TRIP_MS);
    placement.phase_ms + trip
}

/// The popup's whole-pixel box and where the bars start inside it.
#[derive(Debug, PartialEq)]
pub struct SurfaceBox {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub dx: f64,
    pub dy: f64,
}

/// A pixel of margin all round, so bars at a fractional position keep their
/// soft edges.
pub fn surface_box(placement: &Placement) -> SurfaceBox {
    let x = placement.x.floor() - 1.0;
    let y = placement.y.floor() - 1.0;
    let right = (placement.x + placement.width).ceil() + 1.0;
    let bottom = (placement.y + placement.height).ceil() + 1.0;
    SurfaceBox {
        x: x as i32,
        y: y as i32,
        width: (right - x) as i32,
        height: (bottom - y) as i32,
        dx: placement.x - x,
        dy: placement.y - y,
    }
}

/// `SONE_PLAYING_BARS_SURFACE=0` keeps the bars in the page.
pub const OPT_OUT_VAR: &str = "SONE_PLAYING_BARS_SURFACE";

/// Only GTK's Wayland backend maps a popup as a subsurface.
pub fn display_supported(display_type: &str, opt_out: Option<&str>) -> bool {
    display_type == "GdkWaylandDisplay" && opt_out != Some("0")
}

/// How many frames the page presents before the popup goes, once the page has
/// its bars back. The first may have been drawn before the page showed them.
const PAGE_FRAMES_BEFORE_HIDE: u8 = 2;

/// When to hide the popup after the page asked for its bars back.
///
/// The page's frame with its own bars takes a few frames to reach the window.
/// Hiding at once leaves that long with no bars at all, so the popup stays
/// until the page has presented, or a timeout passes with no frame.
#[derive(Default)]
pub struct PendingHide {
    frames_left: std::cell::Cell<u8>,
    serial: std::cell::Cell<u32>,
}

impl PendingHide {
    /// Starts the wait; the answer names it for `expire`.
    pub fn request(&self) -> u32 {
        self.frames_left.set(PAGE_FRAMES_BEFORE_HIDE);
        self.serial.set(self.serial.get().wrapping_add(1));
        self.serial.get()
    }

    /// The popup is wanted again.
    pub fn cancel(&self) {
        self.frames_left.set(0);
    }

    /// The page presented a frame: whether to hide now.
    pub fn page_frame(&self) -> bool {
        let left = self.frames_left.get();
        self.frames_left.set(left.saturating_sub(1));
        left == 1
    }

    /// The timeout of wait `serial` passed: whether to hide now.
    pub fn expire(&self, serial: u32) -> bool {
        let waiting = self.frames_left.get() > 0 && self.serial.get() == serial;
        if waiting {
            self.frames_left.set(0);
        }
        waiting
    }
}

#[cfg(target_os = "linux")]
mod surface {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use gtk::cairo;
    use gtk::glib;
    use gtk::prelude::*;

    use super::{
        bar_progress, bar_scale, display_supported, phase_on_arrival, surface_box, PendingHide,
        Placement, OPT_OUT_VAR,
    };

    /// A hidden window presents no frames to count, so the popup goes after
    /// this long whatever happens.
    const HIDE_TIMEOUT: Duration = Duration::from_millis(150);

    /// What the popup is drawing.
    struct Shown {
        placement: Placement,
        dx: f64,
        dy: f64,
        phase_ms: f64,
        since: Instant,
    }

    struct Overlay {
        popup: gtk::Window,
        shown: Rc<RefCell<Option<Shown>>>,
        pending_hide: Rc<PendingHide>,
    }

    thread_local! {
        // GTK objects stay on the main thread; every function here runs there.
        static OVERLAY: RefCell<Option<Overlay>> = const { RefCell::new(None) };
    }

    fn toplevel(webview: &webkit2gtk::WebView) -> Option<gtk::Window> {
        webview.toplevel()?.downcast::<gtk::Window>().ok()
    }

    pub fn supported(webview: &webkit2gtk::WebView) -> bool {
        let opt_out = std::env::var(OPT_OUT_VAR).ok();
        display_supported(webview.display().type_().name(), opt_out.as_deref())
    }

    fn draw(cr: &cairo::Context, shown: &Shown) {
        // cairo records a failed call on the context; there is nothing to do
        // about one here but draw the next frame.
        cr.set_operator(cairo::Operator::Source);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
        let _ = cr.paint();
        cr.set_operator(cairo::Operator::Over);

        let p = &shown.placement;
        let [r, g, b, a] = p.color;
        cr.set_source_rgba(r / 255.0, g / 255.0, b / 255.0, a);
        let phase_ms = shown.phase_ms + shown.since.elapsed().as_secs_f64() * 1000.0;
        let gap = (p.width - 3.0 * p.bar_width) / 2.0;
        let radius = p.bar_width.min(p.height) / 2.0;
        let (half, right) = (p.height / 2.0, p.bar_width);
        for index in 0..3 {
            // As the page does: a full-height pill squeezed about its middle.
            let _ = cr.save();
            cr.translate(
                shown.dx + index as f64 * (p.bar_width + gap),
                shown.dy + half,
            );
            cr.scale(1.0, bar_scale(bar_progress(phase_ms, index)));
            let quarter = std::f64::consts::FRAC_PI_2;
            cr.new_sub_path();
            cr.arc(right - radius, -half + radius, radius, -quarter, 0.0);
            cr.arc(right - radius, half - radius, radius, 0.0, quarter);
            cr.arc(radius, half - radius, radius, quarter, 2.0 * quarter);
            cr.arc(radius, -half + radius, radius, 2.0 * quarter, 3.0 * quarter);
            cr.close_path();
            let _ = cr.fill();
            let _ = cr.restore();
        }
    }

    fn hide_now(popup: &gtk::Window, shown: &RefCell<Option<Shown>>) {
        popup.hide();
        *shown.borrow_mut() = None;
    }

    fn build(parent: &gtk::Window, webview: &webkit2gtk::WebView) -> Overlay {
        // A tooltip-type popup with a parent is what GTK maps as a Wayland
        // subsurface: it keeps its place over the window and commits alone.
        let popup = gtk::Window::new(gtk::WindowType::Popup);
        popup.set_type_hint(gdk::WindowTypeHint::Tooltip);
        popup.set_transient_for(Some(parent));
        popup.set_accept_focus(false);
        popup.set_app_paintable(true);
        if let Some(visual) = WidgetExt::screen(&popup).and_then(|s| s.rgba_visual()) {
            popup.set_visual(Some(&visual));
        }

        let shown: Rc<RefCell<Option<Shown>>> = Rc::new(RefCell::new(None));
        let drawn = shown.clone();
        popup.connect_draw(move |_, cr| {
            if let Some(shown) = drawn.borrow().as_ref() {
                draw(cr, shown);
            }
            glib::Propagation::Stop
        });
        // Only runs while the popup is mapped.
        popup.add_tick_callback(|popup, _| {
            popup.queue_draw();
            glib::ControlFlow::Continue
        });
        // The page takes its bars back when the window goes away, but only
        // once it hears of it.
        let pending_hide = Rc::new(PendingHide::default());
        let (weak, pending, gone) = (popup.downgrade(), pending_hide.clone(), shown.clone());
        parent.connect_unmap(move |_| {
            if let Some(popup) = weak.upgrade() {
                pending.cancel();
                hide_now(&popup, &gone);
            }
        });
        // Every frame the page presents is a draw of the web view. Hiding
        // from here puts the popup's going in the same commit as that frame.
        let (weak, pending, gone) = (popup.downgrade(), pending_hide.clone(), shown.clone());
        webview.connect_draw(move |_, _| {
            if pending.page_frame() {
                if let Some(popup) = weak.upgrade() {
                    hide_now(&popup, &gone);
                }
            }
            glib::Propagation::Proceed
        });
        Overlay {
            popup,
            shown,
            pending_hide,
        }
    }

    pub fn show(webview: &webkit2gtk::WebView, placement: Placement) -> Result<(), String> {
        if !supported(webview) {
            return Err("no surface for the playing bars on this display".into());
        }
        let parent = toplevel(webview).ok_or("the web view has no window")?;
        let (view_x, view_y) = webview
            .translate_coordinates(&parent, 0, 0)
            .ok_or("the web view is not in its window")?;
        // On Wayland the window's origin is the origin popups are placed from.
        let (_, origin_x, origin_y) = parent
            .window()
            .ok_or("the window is not realized")?
            .origin();
        let area = surface_box(&placement);

        OVERLAY.with(|cell| {
            let mut slot = cell.borrow_mut();
            if slot
                .as_ref()
                .is_some_and(|o| o.popup.transient_for().as_ref() != Some(&parent))
            {
                *slot = None;
            }
            let overlay = slot.get_or_insert_with(|| build(&parent, webview));
            overlay.pending_hide.cancel();
            *overlay.shown.borrow_mut() = Some(Shown {
                placement,
                dx: area.dx,
                dy: area.dy,
                phase_ms: phase_on_arrival(&placement, crate::now_ms() as f64),
                since: Instant::now(),
            });
            // Mapped anew each time: a subsurface takes its place when mapped.
            overlay.popup.hide();
            overlay
                .popup
                .move_(origin_x + view_x + area.x, origin_y + view_y + area.y);
            overlay.popup.resize(area.width, area.height);
            overlay.popup.show();
            if let Some(window) = overlay.popup.window() {
                // Clicks go through to the row.
                window.input_shape_combine_region(&cairo::Region::create(), 0, 0);
            }
        });
        Ok(())
    }

    /// Hides the popup once the page has presented its own bars: see
    /// `PendingHide`.
    pub fn hide() {
        OVERLAY.with(|cell| {
            let slot = cell.borrow();
            let Some(overlay) = slot.as_ref().filter(|o| o.popup.is_visible()) else {
                return;
            };
            let wait = overlay.pending_hide.request();
            let (weak, pending, gone) = (
                overlay.popup.downgrade(),
                overlay.pending_hide.clone(),
                overlay.shown.clone(),
            );
            glib::timeout_add_local_once(HIDE_TIMEOUT, move || {
                if pending.expire(wait) {
                    if let Some(popup) = weak.upgrade() {
                        hide_now(&popup, &gone);
                    }
                }
            });
        });
    }
}

/// Runs `f` with the main web view on the GTK thread and waits for its answer.
#[cfg(target_os = "linux")]
async fn on_webview<T: Send + 'static>(
    window: &tauri::WebviewWindow,
    f: impl FnOnce(&webkit2gtk::WebView) -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    window
        .with_webview(move |webview| {
            let _ = tx.send(f(&webview.inner()));
        })
        .ok()?;
    rx.await.ok()
}

#[tauri::command]
pub async fn playing_bars_supported(window: tauri::WebviewWindow) -> bool {
    #[cfg(target_os = "linux")]
    return on_webview(&window, surface::supported)
        .await
        .unwrap_or(false);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = window;
        false
    }
}

/// Resolves once the surface is up, so the page hides its own bars after.
#[tauri::command]
pub async fn playing_bars_show(
    window: tauri::WebviewWindow,
    placement: Placement,
) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let result = on_webview(&window, move |webview| surface::show(webview, placement))
            .await
            .unwrap_or_else(|| Err("the web view is gone".into()));
        match &result {
            Ok(()) => log::debug!(
                "[playing-bars] surface shown at {:.1},{:.1}",
                placement.x,
                placement.y
            ),
            Err(e) => log::warn!("[playing-bars] surface not shown: {e}"),
        }
        result
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (window, placement);
        Err("no surface for the playing bars on this system".into())
    }
}

#[tauri::command]
pub async fn playing_bars_hide(window: tauri::WebviewWindow) {
    #[cfg(target_os = "linux")]
    if on_webview(&window, |_| surface::hide()).await.is_some() {
        log::debug!("[playing-bars] surface handed back");
    }
    #[cfg(not(target_os = "linux"))]
    let _ = window;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placement() -> Placement {
        Placement {
            x: 350.5,
            y: 560.0,
            width: 15.0,
            height: 16.0,
            bar_width: 3.0,
            color: [0.0, 255.0, 255.0, 1.0],
            phase_ms: 1234.0,
            at_epoch_ms: 10_000.0,
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn placement_reads_what_the_page_sends() {
        let sent = r#"{"x":350.5,"y":560,"width":15,"height":16,"barWidth":3,
            "color":[0,255,255,1],"phaseMs":1234,"atEpochMs":10000}"#;
        assert_eq!(
            serde_json::from_str::<Placement>(sent).unwrap(),
            placement()
        );
    }

    #[test]
    fn ease_in_out_matches_css() {
        assert!(close(ease_in_out(0.0), 0.0));
        assert!(close(ease_in_out(0.25), 0.1291));
        assert!(close(ease_in_out(0.5), 0.5));
        assert!(close(ease_in_out(0.75), 0.8709));
        assert!(close(ease_in_out(1.0), 1.0));
    }

    #[test]
    fn a_bar_is_short_at_the_ends_of_a_bounce_and_full_in_the_middle() {
        assert!(close(bar_scale(0.0), 0.4));
        assert!(close(bar_scale(0.5), 1.0));
        assert!(close(bar_scale(0.999_999), 0.4));
    }

    #[test]
    fn a_bar_eases_up_and_back_down() {
        // A quarter of the way is half of the way up, eased.
        assert!(close(bar_scale(0.125), 0.4 + 0.6 * 0.1291));
        assert!(close(bar_scale(0.25), 0.7));
        assert!(close(bar_scale(0.75), 0.7));
        assert!(close(bar_scale(0.875), 0.4 + 0.6 * 0.1291));
    }

    #[test]
    fn each_bar_runs_a_fifth_of_a_bounce_behind_the_one_before() {
        assert!(close(bar_progress(1234.0, 0), 0.234));
        assert!(close(bar_progress(1234.0, 1), 0.034));
        assert!(close(bar_progress(1234.0, 2), 0.834));
    }

    #[test]
    fn the_phase_moves_on_by_the_trip_from_the_page() {
        assert!(close(phase_on_arrival(&placement(), 10_012.0), 1246.0));
    }

    #[test]
    fn a_clock_change_is_not_taken_for_a_trip() {
        assert!(close(phase_on_arrival(&placement(), 9_000.0), 1234.0));
        assert!(close(
            phase_on_arrival(&placement(), 99_000.0),
            1234.0 + 250.0
        ));
    }

    #[test]
    fn the_box_is_whole_pixels_with_a_margin() {
        assert_eq!(
            surface_box(&placement()),
            SurfaceBox {
                x: 349,
                y: 559,
                width: 18,
                height: 18,
                dx: 1.5,
                dy: 1.0,
            }
        );
    }

    #[test]
    fn the_popup_stays_until_the_page_has_presented_twice() {
        let pending = PendingHide::default();
        pending.request();
        assert!(!pending.page_frame());
        assert!(pending.page_frame());
        assert!(!pending.page_frame());
    }

    #[test]
    fn page_frames_do_not_hide_a_popup_nobody_asked_to_hide() {
        assert!(!PendingHide::default().page_frame());
    }

    #[test]
    fn the_timeout_hides_a_popup_the_page_never_presented_for() {
        let pending = PendingHide::default();
        let wait = pending.request();
        assert!(pending.expire(wait));
        assert!(!pending.page_frame());
    }

    #[test]
    fn the_timeout_leaves_a_popup_that_page_frames_already_hid() {
        let pending = PendingHide::default();
        let wait = pending.request();
        pending.page_frame();
        pending.page_frame();
        assert!(!pending.expire(wait));
    }

    #[test]
    fn showing_again_calls_the_hide_off() {
        let pending = PendingHide::default();
        let wait = pending.request();
        pending.cancel();
        assert!(!pending.page_frame());
        assert!(!pending.page_frame());
        assert!(!pending.expire(wait));
    }

    #[test]
    fn an_old_timeout_does_not_end_a_newer_wait() {
        let pending = PendingHide::default();
        let old = pending.request();
        pending.cancel();
        let new = pending.request();
        assert!(!pending.expire(old));
        assert!(pending.expire(new));
    }

    #[test]
    fn only_wayland_has_the_surface() {
        assert!(display_supported("GdkWaylandDisplay", None));
        assert!(!display_supported("GdkX11Display", None));
    }

    #[test]
    fn the_variable_turns_the_surface_off() {
        assert!(!display_supported("GdkWaylandDisplay", Some("0")));
        assert!(display_supported("GdkWaylandDisplay", Some("1")));
    }
}
