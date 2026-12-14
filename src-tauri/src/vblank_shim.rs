//! Refresh-rate-aware fallback for WebKitGTK's display link on NVIDIA.
//!
//! WebKitGTK paces `requestAnimationFrame` and compositing from a vblank
//! thread in the UI process (`DisplayVBlankMonitorDRM`), which blocks in
//! libdrm's `drmWaitVBlank` on the monitor's CRTC. The NVIDIA driver answers
//! that legacy ioctl with `EOPNOTSUPP`, and WebKit then falls back to
//! `DisplayVBlankMonitorTimer`, which is hard-coded to 60 Hz. On a 120/144 Hz
//! monitor every animation and scroll is then capped at 60 fps and judders.
//!
//! This binary exports its own `drmWaitVBlank` (see build.rs), which the
//! dynamic linker resolves libwebkit2gtk's call to. It forwards to libdrm
//! first and only steps in when the driver reports `EOPNOTSUPP` for a plain
//! relative wait: it then sleeps until the next tick of a clock running at the
//! CRTC's current mode refresh rate. Every other request, result and error is
//! passed through unchanged, and if the refresh rate cannot be determined the
//! original error is returned, so WebKit keeps its own 60 Hz timer.
//!
//! WebKitGTK 2.54.4 also finds the monitor's DRM connector by the name GTK
//! reports for it (`gdk_screen_get_monitor_plug_name`, e.g. "HDMI-A-2"),
//! and falls back to the 60 Hz timer when none matches. Mutter names HDMI-A
//! connectors "HDMI-N", so on GNOME no HDMI display ever matches. The binary
//! exports that function too and renames such outputs to the kernel's name
//! when a connector by that name exists.
//!
//! Set `SONE_DISABLE_VBLANK_SHIM` to turn both off.

use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void, CStr, CString};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

const DRM_VBLANK_RELATIVE: c_uint = 0x1;
const DRM_VBLANK_EVENT: c_uint = 0x0400_0000;
const DRM_VBLANK_SECONDARY: c_uint = 0x2000_0000;
const DRM_VBLANK_HIGH_CRTC_MASK: c_uint = 0x0000_003e;
const DRM_VBLANK_HIGH_CRTC_SHIFT: c_uint = 1;

/// libdrm's `drmVBlank`: a union of the request and reply layouts.
#[repr(C)]
pub union DrmVBlank {
    request: DrmVBlankRequest,
    reply: DrmVBlankReply,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DrmVBlankRequest {
    kind: c_uint,
    sequence: c_uint,
    signal: c_ulong,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DrmVBlankReply {
    kind: c_uint,
    sequence: c_uint,
    tval_sec: c_long,
    tval_usec: c_long,
}

// Leading fields of libdrm's drmModeRes / drmModeCrtc / drmModeModeInfo.
#[allow(dead_code)]
#[repr(C)]
struct DrmModeRes {
    count_fbs: c_int,
    fbs: *mut u32,
    count_crtcs: c_int,
    crtcs: *mut u32,
}

#[allow(dead_code)]
#[repr(C)]
struct DrmModeModeInfo {
    clock: u32,
    hdisplay: u16,
    hsync_start: u16,
    hsync_end: u16,
    htotal: u16,
    hskew: u16,
    vdisplay: u16,
    vsync_start: u16,
    vsync_end: u16,
    vtotal: u16,
    vscan: u16,
    vrefresh: u32,
    flags: u32,
}

#[allow(dead_code)]
#[repr(C)]
struct DrmModeCrtc {
    crtc_id: u32,
    buffer_id: u32,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    mode_valid: c_int,
    mode: DrmModeModeInfo,
}

const DRM_MODE_FLAG_INTERLACE: u32 = 1 << 4;
const DRM_MODE_FLAG_DBLSCAN: u32 = 1 << 5;

type WaitVBlankFn = unsafe extern "C" fn(c_int, *mut DrmVBlank) -> c_int;
type GetResourcesFn = unsafe extern "C" fn(c_int) -> *mut DrmModeRes;
type FreeResourcesFn = unsafe extern "C" fn(*mut DrmModeRes);
type GetCrtcFn = unsafe extern "C" fn(c_int, u32) -> *mut DrmModeCrtc;
type FreeCrtcFn = unsafe extern "C" fn(*mut DrmModeCrtc);

unsafe fn lookup(handle: *mut c_void, name: &CStr) -> *mut c_void {
    libc::dlsym(handle, name.as_ptr() as *const c_char)
}

fn real_wait_vblank() -> Option<WaitVBlankFn> {
    static REAL: OnceLock<usize> = OnceLock::new();
    let ptr = *REAL.get_or_init(|| unsafe { lookup(libc::RTLD_NEXT, c"drmWaitVBlank") as usize });
    (ptr != 0).then(|| unsafe { std::mem::transmute::<usize, WaitVBlankFn>(ptr) })
}

fn shim_disabled() -> bool {
    static DISABLED: OnceLock<bool> = OnceLock::new();
    *DISABLED.get_or_init(|| std::env::var_os("SONE_DISABLE_VBLANK_SHIM").is_some())
}

/// Refresh period in nanoseconds of each CRTC index's current mode.
/// 0 = not looked up yet, u64::MAX = unavailable.
static PERIODS_NS: [AtomicU64; 32] = [const { AtomicU64::new(0) }; 32];

fn crtc_index(kind: c_uint) -> usize {
    let high = (kind & DRM_VBLANK_HIGH_CRTC_MASK) >> DRM_VBLANK_HIGH_CRTC_SHIFT;
    if high != 0 {
        high as usize
    } else if kind & DRM_VBLANK_SECONDARY != 0 {
        1
    } else {
        0
    }
}

/// Refresh rate in mHz of a mode, computed the way WebKit's WPE port does.
fn mode_refresh_mhz(mode: &DrmModeModeInfo) -> u64 {
    if mode.htotal == 0 || mode.vtotal == 0 {
        return 0;
    }
    let (htotal, vtotal) = (mode.htotal as u64, mode.vtotal as u64);
    let mut refresh = (mode.clock as u64 * 1_000_000 / htotal + vtotal / 2) / vtotal;
    if mode.flags & DRM_MODE_FLAG_INTERLACE != 0 {
        refresh *= 2;
    }
    if mode.flags & DRM_MODE_FLAG_DBLSCAN != 0 {
        refresh /= 2;
    }
    if mode.vscan > 1 {
        refresh /= mode.vscan as u64;
    }
    refresh
}

unsafe fn query_period_ns(fd: c_int, index: usize) -> Option<u64> {
    let get_res = lookup(libc::RTLD_DEFAULT, c"drmModeGetResources");
    let free_res = lookup(libc::RTLD_DEFAULT, c"drmModeFreeResources");
    let get_crtc = lookup(libc::RTLD_DEFAULT, c"drmModeGetCrtc");
    let free_crtc = lookup(libc::RTLD_DEFAULT, c"drmModeFreeCrtc");
    if get_res.is_null() || free_res.is_null() || get_crtc.is_null() || free_crtc.is_null() {
        return None;
    }
    let get_res: GetResourcesFn = std::mem::transmute(get_res);
    let free_res: FreeResourcesFn = std::mem::transmute(free_res);
    let get_crtc: GetCrtcFn = std::mem::transmute(get_crtc);
    let free_crtc: FreeCrtcFn = std::mem::transmute(free_crtc);

    let res = get_res(fd);
    if res.is_null() {
        return None;
    }
    let crtc_id = ((*res).count_crtcs > index as c_int && !(*res).crtcs.is_null())
        .then(|| *(*res).crtcs.add(index));
    free_res(res);

    let crtc = get_crtc(fd, crtc_id?);
    if crtc.is_null() {
        return None;
    }
    let mhz = if (*crtc).mode_valid != 0 {
        mode_refresh_mhz(&(*crtc).mode)
    } else {
        0
    };
    free_crtc(crtc);

    // Sanity range: 24 Hz .. 1000 Hz.
    (24_000..=1_000_000)
        .contains(&mhz)
        .then(|| 1_000_000_000_000 / mhz)
}

fn period_ns(fd: c_int, index: usize) -> Option<u64> {
    let slot = &PERIODS_NS[index.min(PERIODS_NS.len() - 1)];
    match slot.load(Ordering::Relaxed) {
        0 => {
            let found = unsafe { query_period_ns(fd, index) };
            slot.store(found.unwrap_or(u64::MAX), Ordering::Relaxed);
            found
        }
        u64::MAX => None,
        p => Some(p),
    }
}

fn monotonic_ns() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

fn sleep_until_ns(deadline: u64) {
    let ts = libc::timespec {
        tv_sec: (deadline / 1_000_000_000) as libc::time_t,
        tv_nsec: (deadline % 1_000_000_000) as c_long,
    };
    unsafe {
        while libc::clock_nanosleep(libc::CLOCK_MONOTONIC, libc::TIMER_ABSTIME, &ts, std::ptr::null_mut())
            == libc::EINTR
        {}
    }
}

/// Emulates a relative vblank wait on a virtual clock at the CRTC's refresh
/// rate. Returns false if the rate is unknown.
fn emulate(fd: c_int, vbl: &mut DrmVBlank) -> bool {
    let request = unsafe { vbl.request };
    let Some(period) = period_ns(fd, crtc_index(request.kind)) else {
        return false;
    };
    let now = monotonic_ns();
    let target_tick = if request.sequence == 0 {
        now / period
    } else {
        now / period + request.sequence as u64
    };
    let deadline = target_tick * period;
    if deadline > now {
        sleep_until_ns(deadline);
    }
    vbl.reply = DrmVBlankReply {
        kind: request.kind,
        sequence: target_tick as c_uint,
        tval_sec: (deadline / 1_000_000_000) as c_long,
        tval_usec: ((deadline % 1_000_000_000) / 1_000) as c_long,
    };
    true
}

/// # Safety
/// Same contract as libdrm's `drmWaitVBlank`.
#[no_mangle]
pub unsafe extern "C" fn drmWaitVBlank(fd: c_int, vbl: *mut DrmVBlank) -> c_int {
    let Some(real) = real_wait_vblank() else {
        *libc::__errno_location() = libc::ENOSYS;
        return -1;
    };
    let kind = if vbl.is_null() { 0 } else { (*vbl).request.kind };
    let ret = real(fd, vbl);
    if ret == 0 || vbl.is_null() || shim_disabled() {
        return ret;
    }
    let errno = *libc::__errno_location();
    let plain_relative = kind & DRM_VBLANK_RELATIVE != 0 && kind & DRM_VBLANK_EVENT == 0;
    if errno != libc::EOPNOTSUPP || !plain_relative {
        return ret;
    }
    if emulate(fd, &mut *vbl) {
        0
    } else {
        *libc::__errno_location() = errno;
        ret
    }
}

/// Connector type names Mutter uses where the kernel (and libdrm's
/// `drmModeGetConnectorTypeName`) uses another.
const CONNECTOR_TYPE_ALIASES: [(&str, &str); 2] = [("HDMI", "HDMI-A"), ("None", "Unknown")];

/// The kernel's name for an output GTK named with a Mutter alias, if a
/// connector by that name exists.
fn kernel_connector_name(name: &str, exists: impl Fn(&str) -> bool) -> Option<String> {
    let (kind, id) = name.rsplit_once('-')?;
    id.parse::<u32>().ok()?;
    let (_, kernel_kind) = CONNECTOR_TYPE_ALIASES.iter().find(|(alias, _)| *alias == kind)?;
    let renamed = format!("{kernel_kind}-{id}");
    exists(&renamed).then_some(renamed)
}

/// Whether /sys/class/drm has a `card<N>-<name>` connector.
fn drm_connector_exists(name: &str) -> bool {
    let suffix = format!("-{name}");
    std::fs::read_dir("/sys/class/drm").is_ok_and(|dir| {
        dir.flatten().any(|entry| {
            let file = entry.file_name();
            let file = file.to_string_lossy();
            file.starts_with("card") && file.ends_with(&suffix)
        })
    })
}

type PlugNameFn = unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_char;

fn real_plug_name() -> Option<PlugNameFn> {
    static REAL: OnceLock<usize> = OnceLock::new();
    let ptr = *REAL.get_or_init(|| unsafe {
        lookup(libc::RTLD_NEXT, c"gdk_screen_get_monitor_plug_name") as usize
    });
    (ptr != 0).then(|| unsafe { std::mem::transmute::<usize, PlugNameFn>(ptr) })
}

/// # Safety
/// Same contract as GTK 3's `gdk_screen_get_monitor_plug_name`.
#[no_mangle]
pub unsafe extern "C" fn gdk_screen_get_monitor_plug_name(
    screen: *mut c_void,
    monitor_num: c_int,
) -> *mut c_char {
    let Some(real) = real_plug_name() else {
        return std::ptr::null_mut();
    };
    let name = real(screen, monitor_num);
    if name.is_null() || shim_disabled() {
        return name;
    }
    let renamed = CStr::from_ptr(name)
        .to_str()
        .ok()
        .and_then(|s| kernel_connector_name(s, drm_connector_exists))
        .and_then(|s| CString::new(s).ok());
    match renamed {
        Some(renamed) => {
            gtk::glib::ffi::g_free(name as *mut c_void);
            gtk::glib::ffi::g_strdup(renamed.as_ptr())
        }
        None => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutter_hdmi_names_map_to_the_kernel_connector() {
        let present = |n: &str| n == "HDMI-A-2" || n == "Unknown-1";
        assert_eq!(kernel_connector_name("HDMI-2", present).as_deref(), Some("HDMI-A-2"));
        assert_eq!(kernel_connector_name("None-1", present).as_deref(), Some("Unknown-1"));
        // No such connector: leave GTK's name alone.
        assert_eq!(kernel_connector_name("HDMI-3", present), None);
        // Already the kernel's name, or not an alias.
        assert_eq!(kernel_connector_name("HDMI-A-2", present), None);
        assert_eq!(kernel_connector_name("DP-1", |_| true), None);
        assert_eq!(kernel_connector_name("HDMI", |_| true), None);
        assert_eq!(kernel_connector_name("HDMI-x", |_| true), None);
    }

    #[test]
    fn crtc_index_decodes_the_request_type() {
        assert_eq!(crtc_index(DRM_VBLANK_RELATIVE), 0);
        assert_eq!(crtc_index(DRM_VBLANK_RELATIVE | DRM_VBLANK_SECONDARY), 1);
        assert_eq!(crtc_index(DRM_VBLANK_RELATIVE | (2 << DRM_VBLANK_HIGH_CRTC_SHIFT)), 2);
        assert_eq!(crtc_index(DRM_VBLANK_RELATIVE | (5 << DRM_VBLANK_HIGH_CRTC_SHIFT)), 5);
    }

    #[test]
    fn refresh_rate_of_a_144hz_mode() {
        // 3840x2160 @ 143.988 Hz (CVT-RB style timings).
        let mode = DrmModeModeInfo {
            clock: 1_342_150,
            hdisplay: 3840,
            hsync_start: 3888,
            hsync_end: 3920,
            htotal: 4000,
            hskew: 0,
            vdisplay: 2160,
            vsync_start: 2163,
            vsync_end: 2168,
            vtotal: 2330,
            vscan: 0,
            vrefresh: 144,
            flags: 0,
        };
        let mhz = mode_refresh_mhz(&mode);
        assert!((143_900..144_100).contains(&mhz), "{mhz}");
    }
}
