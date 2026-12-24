//! WebKitGTK feature flags the `webkit2gtk` crate doesn't bind. They must be
//! set before the page's first style pass: later changes have no effect.

use std::ffi::{c_char, c_void, CStr};

use webkit2gtk::glib::translate::ToGlibPtr;

/// On since 2.54: the standardized CSS `zoom`, where rem inside a zoomed
/// element and vw/vh under the root zoom get multiplied by it. The UI zoom and
/// the TV scaling are written for the old behaviour.
const EVALUATION_TIME_ZOOM: &str = "EvaluationTimeZoom";

/// On by default: divides an even multiple of 60 Hz back down, so a 120 or
/// 240 Hz monitor gets 60 fps and a 144 Hz one 72.
const NEAR_60_FPS: &str = "PreferPageRenderingUpdatesNear60FPS";

type GetAllFeatures = unsafe extern "C" fn() -> *mut c_void;
type ListGetLength = unsafe extern "C" fn(*mut c_void) -> usize;
type ListGet = unsafe extern "C" fn(*mut c_void, usize) -> *mut c_void;
type ListUnref = unsafe extern "C" fn(*mut c_void);
type GetIdentifier = unsafe extern "C" fn(*mut c_void) -> *const c_char;
type SetEnabled = unsafe extern "C" fn(*mut c_void, *mut c_void, i32);

/// Resolved at run time: the feature API is WebKitGTK 2.42+.
unsafe fn sym<T>(name: &CStr) -> Option<T> {
    let p = libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr());
    (!p.is_null()).then(|| std::mem::transmute_copy(&p))
}

/// Runs `f` on the feature named `identifier`; `None` when the library has no
/// feature API or no such feature.
fn with_feature<R>(
    settings: &webkit2gtk::Settings,
    identifier: &str,
    f: impl FnOnce(*mut c_void, *mut c_void) -> R,
) -> Option<R> {
    // SAFETY: signatures as documented for WebKitGTK 2.42+; the list is owned
    // here and outlives every feature pointer taken from it.
    unsafe {
        let all: GetAllFeatures = sym(c"webkit_settings_get_all_features")?;
        let len: ListGetLength = sym(c"webkit_feature_list_get_length")?;
        let get: ListGet = sym(c"webkit_feature_list_get")?;
        let unref: ListUnref = sym(c"webkit_feature_list_unref")?;
        let ident: GetIdentifier = sym(c"webkit_feature_get_identifier")?;

        let list = all();
        if list.is_null() {
            return None;
        }
        let settings_ptr: *mut webkit2gtk::ffi::WebKitSettings = settings.to_glib_none().0;
        let found = (0..len(list)).map(|i| get(list, i)).find(|&feat| {
            let id = ident(feat);
            !id.is_null() && CStr::from_ptr(id).to_bytes() == identifier.as_bytes()
        });
        let result = found.map(|feat| f(settings_ptr.cast(), feat));
        unref(list);
        result
    }
}

fn set_feature_enabled(settings: &webkit2gtk::Settings, identifier: &str, enabled: bool) -> bool {
    // SAFETY: valid settings and feature pointers from `with_feature`.
    unsafe { sym::<SetEnabled>(c"webkit_settings_set_feature_enabled") }
        .and_then(|set| {
            with_feature(settings, identifier, |s, feat| unsafe { set(s, feat, enabled as i32) })
        })
        .is_some()
}

/// `full_frame_rate` is for GPU rendering in the AppImage only: painting on the
/// CPU costs about twice as much at 120 fps as at 60, and stock GTK 3 mostly
/// shows 60 whatever the page does.
pub fn apply(webview: &webkit2gtk::WebView, full_frame_rate: bool) {
    use webkit2gtk::WebViewExt;
    let Some(settings) = webview.settings() else {
        return;
    };
    let near_60 = full_frame_rate.then_some(NEAR_60_FPS);
    for feature in [Some(EVALUATION_TIME_ZOOM), near_60].into_iter().flatten() {
        if set_feature_enabled(&settings, feature, false) {
            log::info!("[webkit] {feature} disabled");
        }
    }
}

#[cfg(test)]
fn feature_enabled(settings: &webkit2gtk::Settings, identifier: &str) -> Option<bool> {
    type GetEnabled = unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32;
    // SAFETY: valid settings and feature pointers from `with_feature`.
    let get: GetEnabled = unsafe { sym(c"webkit_settings_get_feature_enabled") }?;
    with_feature(settings, identifier, |s, feat| unsafe { get(s, feat) != 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_settings() -> webkit2gtk::Settings {
        // The binding's `Settings::new` demands gtk::init; the object does not.
        unsafe {
            webkit2gtk::glib::translate::from_glib_full(webkit2gtk::ffi::webkit_settings_new())
        }
    }

    // One test: WebKit is not safe to drive from parallel test threads.
    #[test]
    fn toggles_features_by_identifier() {
        // WebKit needs a display; CI runners have none.
        if gtk::init().is_err() {
            eprintln!("skipped: no display");
            return;
        }
        let settings = new_settings();
        assert!(set_feature_enabled(&settings, EVALUATION_TIME_ZOOM, true));
        assert_eq!(feature_enabled(&settings, EVALUATION_TIME_ZOOM), Some(true));
        assert!(set_feature_enabled(&settings, EVALUATION_TIME_ZOOM, false));
        assert_eq!(feature_enabled(&settings, EVALUATION_TIME_ZOOM), Some(false));

        assert!(!set_feature_enabled(&settings, "NoSuchFeature", false));
        assert_eq!(feature_enabled(&settings, "NoSuchFeature"), None);
    }
}
