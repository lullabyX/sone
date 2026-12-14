//! WebKitGTK runtime feature flags the webkit2gtk crate does not bind
//! (webkit_settings_set_feature_enabled, WebKitGTK 2.42+). Looked up at
//! runtime so an older WebKitGTK simply skips them.

use std::ffi::{c_char, c_int, c_void, CStr};

use gtk::glib::translate::ToGlibPtr;
use webkit2gtk::Settings;

type GetAllFeaturesFn = unsafe extern "C" fn() -> *mut c_void;
type ListLengthFn = unsafe extern "C" fn(*mut c_void) -> usize;
type ListGetFn = unsafe extern "C" fn(*mut c_void, usize) -> *mut c_void;
type ListUnrefFn = unsafe extern "C" fn(*mut c_void);
type FeatureIdFn = unsafe extern "C" fn(*mut c_void) -> *const c_char;
type SetFeatureEnabledFn = unsafe extern "C" fn(*mut c_void, *mut c_void, c_int);

unsafe fn sym(name: &CStr) -> Option<*mut c_void> {
    let p = libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr());
    (!p.is_null()).then_some(p)
}

/// Sets the feature with the given identifier; returns false if this
/// WebKitGTK has no feature API or no such feature.
pub fn set_feature_enabled(settings: &Settings, identifier: &str, enabled: bool) -> bool {
    unsafe {
        let (Some(all), Some(len), Some(get), Some(unref), Some(id), Some(set)) = (
            sym(c"webkit_settings_get_all_features"),
            sym(c"webkit_feature_list_get_length"),
            sym(c"webkit_feature_list_get"),
            sym(c"webkit_feature_list_unref"),
            sym(c"webkit_feature_get_identifier"),
            sym(c"webkit_settings_set_feature_enabled"),
        ) else {
            return false;
        };
        let all: GetAllFeaturesFn = std::mem::transmute(all);
        let len: ListLengthFn = std::mem::transmute(len);
        let get: ListGetFn = std::mem::transmute(get);
        let unref: ListUnrefFn = std::mem::transmute(unref);
        let id: FeatureIdFn = std::mem::transmute(id);
        let set: SetFeatureEnabledFn = std::mem::transmute(set);

        let list = all();
        if list.is_null() {
            return false;
        }
        let mut found = false;
        for i in 0..len(list) {
            let feature = get(list, i);
            let ident = id(feature);
            if !ident.is_null() && CStr::from_ptr(ident).to_bytes() == identifier.as_bytes() {
                let raw: *mut webkit2gtk::ffi::WebKitSettings = settings.to_glib_none().0;
                set(raw as *mut c_void, feature, enabled as c_int);
                found = true;
                break;
            }
        }
        unref(list);
        found
    }
}
