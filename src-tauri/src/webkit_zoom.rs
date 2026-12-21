//! WebKitGTK 2.54 turned on `EvaluationTimeZoom`, the standardized CSS
//! `zoom`: rem inside a zoomed element and vw/vh under the root zoom get
//! multiplied by it. The UI zoom and the TV scaling are written for the old
//! behaviour, so the main webview turns it off. It must be set before the
//! page's first style pass: a later change does not restyle the page.

use std::ffi::{c_char, c_void, CStr};

use webkit2gtk::glib::translate::ToGlibPtr;

const EVALUATION_TIME_ZOOM: &str = "EvaluationTimeZoom";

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

pub fn disable_evaluation_time_zoom(webview: &webkit2gtk::WebView) {
    use webkit2gtk::WebViewExt;
    let Some(settings) = webview.settings() else {
        return;
    };
    if set_feature_enabled(&settings, EVALUATION_TIME_ZOOM, false) {
        log::info!("[webkit] {EVALUATION_TIME_ZOOM} disabled");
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
