use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RenderMode {
    #[default]
    Auto,
    Gpu,
    Cpu,
}

impl RenderMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(Self::Auto),
            "gpu" => Some(Self::Gpu),
            "cpu" => Some(Self::Cpu),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Gpu => "gpu",
            Self::Cpu => "cpu",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EffectivePath {
    Gpu,
    Cpu,
}

impl EffectivePath {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "gpu" => Some(Self::Gpu),
            "cpu" => Some(Self::Cpu),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Gpu => "gpu",
            Self::Cpu => "cpu",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Sidecar {
    pub mode: RenderMode,
    pub pending: Option<RenderMode>,
    pub trial: Option<RenderMode>,
    pub revert: Option<RenderMode>,
    pub last: Option<EffectivePath>,
}

/// Plaintext because `main.rs` must read it before GTK starts, long before the
/// encrypted settings can be decrypted.
pub fn sidecar_path(config_dir: &Path) -> PathBuf {
    config_dir.join("render.mode")
}

pub fn parse_sidecar(body: &str) -> Sidecar {
    let mut s = Sidecar::default();
    for line in body.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "mode" => {
                if let Some(m) = RenderMode::parse(value) {
                    s.mode = m;
                }
            }
            "pending" => s.pending = RenderMode::parse(value),
            "trial" => s.trial = RenderMode::parse(value),
            "revert" => s.revert = RenderMode::parse(value),
            "last" => s.last = EffectivePath::parse(value),
            _ => {}
        }
    }
    s
}

pub fn serialize_sidecar(s: &Sidecar) -> String {
    let mut body = format!("mode={}\n", s.mode.as_str());
    for (key, value) in [
        ("pending", s.pending),
        ("trial", s.trial),
        ("revert", s.revert),
    ] {
        if let Some(m) = value {
            body.push_str(&format!("{key}={}\n", m.as_str()));
        }
    }
    if let Some(p) = s.last {
        body.push_str(&format!("last={}\n", p.as_str()));
    }
    body
}

pub fn read_sidecar(config_dir: &Path) -> Sidecar {
    std::fs::read_to_string(sidecar_path(config_dir))
        .map(|body| parse_sidecar(&body))
        .unwrap_or_default()
}

pub fn write_sidecar(config_dir: &Path, s: &Sidecar) -> bool {
    match write_sidecar_file(&sidecar_path(config_dir), &serialize_sidecar(s)) {
        Ok(()) => true,
        Err(e) => {
            log::warn!("[render] could not write mode sidecar: {e}");
            false
        }
    }
}

/// `OpenOptions::mode` applies only on create, so the permissions are set again
/// to tighten a file left behind under a looser umask.
fn write_sidecar_file(path: &Path, body: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(body.as_bytes())?;
    f.set_permissions(std::fs::Permissions::from_mode(0o600))
}

pub const RENDER_DEVICE_VAR: &str = "WEBKIT_WEB_RENDER_DEVICE_FILE";

/// Whether each variable was present at launch, whatever its value.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct EnvPreset {
    pub dmabuf_disabled: bool,
    pub compositing_disabled: bool,
    pub render_device: bool,
}

pub fn env_preset(env: &[(OsString, OsString)]) -> EnvPreset {
    let has = |name: &str| env.iter().any(|(k, _)| k == name);
    EnvPreset {
        dmabuf_disabled: has("WEBKIT_DISABLE_DMABUF_RENDERER"),
        compositing_disabled: has("WEBKIT_DISABLE_COMPOSITING_MODE"),
        render_device: has(RENDER_DEVICE_VAR),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GpuVendor {
    Amd,
    Intel,
}

impl GpuVendor {
    pub fn name(self) -> &'static str {
        match self {
            Self::Amd => "AMD",
            Self::Intel => "Intel",
        }
    }
}

/// A Mesa-driven GPU that can render the web view instead of NVIDIA.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RenderNode {
    pub minor: u32,
    pub vendor: GpuVendor,
}

impl RenderNode {
    pub fn path(self) -> String {
        format!("/dev/dri/renderD{}", self.minor)
    }
}

fn vendor_for_driver(driver: &str) -> Option<GpuVendor> {
    match driver {
        "amdgpu" | "radeon" => Some(GpuVendor::Amd),
        "i915" | "xe" => Some(GpuVendor::Intel),
        _ => None,
    }
}

/// Takes `(node name, kernel driver)` pairs, e.g. `("renderD129", "amdgpu")`,
/// and picks the lowest-numbered usable AMD or Intel node.
pub fn offload_node_from<'a>(
    nodes: impl IntoIterator<Item = (&'a str, &'a str)>,
    usable: impl Fn(&str) -> bool,
) -> Option<RenderNode> {
    nodes
        .into_iter()
        .filter_map(|(name, driver)| {
            let minor = name.strip_prefix("renderD")?.parse().ok()?;
            let vendor = vendor_for_driver(driver)?;
            usable(name).then_some(RenderNode { minor, vendor })
        })
        .min_by_key(|n| n.minor)
}

pub fn offload_node() -> Option<RenderNode> {
    let nodes: Vec<(String, String)> = std::fs::read_dir("/dev/dri")
        .ok()?
        .filter_map(|e| {
            let name = e.ok()?.file_name().into_string().ok()?;
            if !name.starts_with("renderD") {
                return None;
            }
            let link = std::fs::read_link(format!("/sys/class/drm/{name}/device/driver")).ok()?;
            let driver = link.file_name()?.to_str()?.to_owned();
            Some((name, driver))
        })
        .collect();
    offload_node_from(
        nodes.iter().map(|(n, d)| (n.as_str(), d.as_str())),
        |name| {
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(format!("/dev/dri/{name}"))
                .is_ok()
        },
    )
}

/// Mirrors GTK 3's backend pick (`gdk_display_manager_open_display` walks
/// `GDK_BACKEND`, default `*` = Wayland before X11; `wl_display_connect(NULL)`
/// falls back to `$XDG_RUNTIME_DIR/wayland-0`). Unreachable entries are skipped
/// as GTK skips backends that fail to open.
pub fn gtk_backend_is_x11(env: &[(OsString, OsString)], default_wayland_socket: bool) -> bool {
    let get = |name: &str| {
        env.iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.to_string_lossy().into_owned())
    };
    let x11 = get("DISPLAY").is_some_and(|v| !v.is_empty());
    let wayland = get("WAYLAND_SOCKET").is_some()
        || get("WAYLAND_DISPLAY").map_or(default_wayland_socket, |v| !v.is_empty());
    let backends = get("GDK_BACKEND").unwrap_or_else(|| "*".to_string());
    for backend in backends.split(',') {
        match backend {
            "*" => return x11 && !wayland,
            "wayland" if wayland => return false,
            "x11" if x11 => return true,
            _ => {}
        }
    }
    false
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EnvAction {
    Leave,
    SetDisableDmabuf,
    RemoveBoth,
}

/// The GPU WebKit renders with on the GPU path.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RenderDevice {
    /// WebKit's own pick: the device behind GTK's EGL display.
    Default,
    /// SONE sets `WEBKIT_WEB_RENDER_DEVICE_FILE` to this node.
    Offload(RenderNode),
    /// `WEBKIT_WEB_RENDER_DEVICE_FILE` came from the launch environment.
    Preset,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Resolution {
    pub action: EnvAction,
    pub path: EffectivePath,
    pub env_override: bool,
    pub nvidia: bool,
    pub device: RenderDevice,
}

/// `offload` is another GPU to render on when NVIDIA is present: rendering on
/// NVIDIA itself needs the shared-memory transport, which costs more CPU than
/// the CPU path, while the other GPU's DMA-BUFs work as they are.
pub fn resolve(
    mode: RenderMode,
    env: EnvPreset,
    nvidia: bool,
    offload: Option<RenderNode>,
) -> Resolution {
    use EffectivePath::{Cpu, Gpu};
    let offload = offload.filter(|_| nvidia && !env.render_device);
    let gpu_device = match offload {
        _ if env.render_device => RenderDevice::Preset,
        Some(node) => RenderDevice::Offload(node),
        None => RenderDevice::Default,
    };
    let (action, path, env_override, device) = match mode {
        RenderMode::Auto if env.dmabuf_disabled || env.compositing_disabled => {
            (EnvAction::Leave, Cpu, true, RenderDevice::Default)
        }
        RenderMode::Auto if env.render_device => (EnvAction::Leave, Gpu, true, gpu_device),
        RenderMode::Auto if offload.is_some() => (EnvAction::Leave, Gpu, false, gpu_device),
        RenderMode::Auto if nvidia => (
            EnvAction::SetDisableDmabuf,
            Cpu,
            false,
            RenderDevice::Default,
        ),
        RenderMode::Auto => (EnvAction::Leave, Gpu, false, gpu_device),
        RenderMode::Gpu => (EnvAction::RemoveBoth, Gpu, false, gpu_device),
        RenderMode::Cpu => (
            EnvAction::SetDisableDmabuf,
            Cpu,
            false,
            RenderDevice::Default,
        ),
    };
    Resolution {
        action,
        path,
        env_override,
        nvidia,
        device,
    }
}

pub const FORCE_SHM_VAR: &str = "WEBKIT_DMABUF_RENDERER_FORCE_SHM";

/// GTK3 WebKitGTK hands DMA-BUFs over as LINEAR buffers created and imported
/// with GBM_BO_USE_RENDERING, which NVIDIA's GBM rejects, leaving the view
/// blank. Debian/Ubuntu patch WebKit to use shared memory on NVIDIA; upstream
/// builds, like the AppImage's, need this variable for the same result. Only
/// for WebKit's default device: an offload GPU takes the buffers, and a preset
/// device is the user's call.
pub fn force_shm(resolution: Resolution, shm_preset: bool) -> bool {
    resolution.nvidia
        && resolution.action == EnvAction::RemoveBoth
        && resolution.device == RenderDevice::Default
        && !shm_preset
}

pub const DISABLE_ATLAS_VAR: &str = "WEBKIT_DISABLE_DMABUF_ATLAS";

/// With shared-memory transport the page process draws on a surfaceless EGL
/// display, which is NVIDIA's, but allocates its image atlas on the window's
/// GPU. On a laptop whose window is on the other GPU, NVIDIA can't sample the
/// atlas and images paint black. On NVIDIA alone WebKit already has it off.
pub fn disable_image_atlas(resolution: Resolution, atlas_preset: bool) -> bool {
    resolution.nvidia
        && resolution.path == EffectivePath::Gpu
        && resolution.device == RenderDevice::Default
        && !atlas_preset
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Trial {
    pub mode: RenderMode,
    pub revert_to: RenderMode,
    pub unprompted: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LaunchPlan {
    pub apply: RenderMode,
    pub trial: Option<Trial>,
    pub reverted_to: Option<RenderMode>,
    pub sidecar_after: Sidecar,
}

/// A trial still recorded at launch means the previous run never confirmed it,
/// so it is treated as failed and rolled back.
///
/// Unprompted trials only guard a move onto the GPU path; reverting a move onto
/// the CPU would pin `gpu`, which removes both WebKit variables for good. With
/// no path recorded, only Snap and Flatpak (`first_launch_trial`) get a trial,
/// since native installs were already on the GPU path.
pub fn plan_launch(
    before: Sidecar,
    first_launch_trial: bool,
    resolve_path: impl Fn(RenderMode) -> EffectivePath,
) -> LaunchPlan {
    let mut after = before.clone();

    if before.trial.is_some() {
        let apply = before.revert.unwrap_or(before.mode);
        after.mode = apply;
        after.trial = None;
        after.revert = None;
        after.last = Some(resolve_path(apply));
        return LaunchPlan {
            apply,
            trial: None,
            reverted_to: Some(apply),
            sidecar_after: after,
        };
    }

    if let Some(pending) = before.pending {
        after.pending = None;
        after.trial = Some(pending);
        after.revert = Some(before.mode);
        after.last = Some(resolve_path(pending));
        let trial = Trial {
            mode: pending,
            revert_to: before.mode,
            unprompted: false,
        };
        return LaunchPlan {
            apply: pending,
            trial: Some(trial),
            reverted_to: None,
            sidecar_after: after,
        };
    }

    let path = resolve_path(before.mode);
    let onto_gpu = path == EffectivePath::Gpu
        && match before.last {
            Some(last) => last == EffectivePath::Cpu,
            None => first_launch_trial,
        };
    let trial = onto_gpu.then(|| {
        after.trial = Some(before.mode);
        after.revert = Some(RenderMode::Cpu);
        Trial {
            mode: before.mode,
            revert_to: RenderMode::Cpu,
            unprompted: true,
        }
    });
    after.last = Some(path);
    LaunchPlan {
        apply: before.mode,
        trial,
        reverted_to: None,
        sidecar_after: after,
    }
}

pub fn nvidia_from(modules: &str, dev_nvidia0_exists: bool) -> bool {
    dev_nvidia0_exists
        || modules.lines().any(|line| {
            line.split_whitespace()
                .next()
                .is_some_and(|name| name == "nvidia" || name.starts_with("nvidia_"))
        })
}

pub fn nvidia_present() -> bool {
    let modules = std::fs::read_to_string("/proc/modules").unwrap_or_default();
    nvidia_from(&modules, Path::new("/dev/nvidia0").exists())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LaunchInfo {
    pub resolution: Resolution,
    pub trial: Option<Trial>,
    pub reverted_to: Option<RenderMode>,
    pub mode: RenderMode,
}

static LAUNCH_INFO: OnceLock<LaunchInfo> = OnceLock::new();
static LAUNCH_ENV: OnceLock<Vec<(OsString, OsString)>> = OnceLock::new();

pub fn remember_launch(info: LaunchInfo) {
    let _ = LAUNCH_INFO.set(info);
}

pub fn launch_info() -> Option<LaunchInfo> {
    LAUNCH_INFO.get().copied()
}

pub fn remember_launch_env(env: Vec<(OsString, OsString)>) {
    let _ = LAUNCH_ENV.set(env);
}

/// The environment SONE was started with, before `main` edited it.
pub fn launch_env() -> Vec<(OsString, OsString)> {
    LAUNCH_ENV
        .get()
        .cloned()
        .unwrap_or_else(|| std::env::vars_os().collect())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveTrial {
    pub mode: RenderMode,
    pub revert_to: RenderMode,
    pub unprompted: bool,
    pub deadline_ms: u64,
}

pub fn confirmed_sidecar(before: Sidecar, trial: &ActiveTrial) -> Sidecar {
    Sidecar {
        mode: trial.mode,
        pending: None,
        trial: None,
        revert: None,
        ..before
    }
}

static PRIMARY_LOCK: OnceLock<std::fs::File> = OnceLock::new();
static RESTART_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Held for the process lifetime, so a second launch that is about to hand off
/// to the running instance never consumes or rolls back that instance's trial.
pub fn claim_primary(config_dir: &Path) -> bool {
    let _ = std::fs::create_dir_all(config_dir);
    match try_lock_file(&config_dir.join("render.lock")) {
        Some(file) => PRIMARY_LOCK.set(file).is_ok(),
        None => false,
    }
}

fn try_lock_file(path: &Path) -> Option<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;

    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
        .ok()?;
    // SAFETY: the fd is owned by `file`, which outlives the call.
    let locked = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    locked.then_some(file)
}

pub fn request_restart(app: &tauri::AppHandle) {
    RESTART_REQUESTED.store(true, Ordering::SeqCst);
    app.exit(0);
}

pub fn restart_requested() -> bool {
    RESTART_REQUESTED.load(Ordering::SeqCst)
}

fn relaunch_binary(snapshot: &[(OsString, OsString)], current_exe: PathBuf) -> PathBuf {
    snapshot
        .iter()
        .find(|(k, v)| k == "APPIMAGE" && !v.is_empty())
        .map(|(_, v)| PathBuf::from(v))
        .unwrap_or(current_exe)
}

/// Replaces this process in place, so the relaunch keeps its PID, sandbox and
/// AppImage mount, and runs with the launch environment rather than the one
/// `main` edited. Returns only if the exec failed.
pub fn exec_relaunch() {
    use std::os::unix::process::CommandExt;

    let env = launch_env();
    let current_exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            log::error!("[render] could not resolve current executable: {e}");
            return;
        }
    };
    let binary = relaunch_binary(&env, current_exe);
    let mut command = std::process::Command::new(&binary);
    command
        .args(std::env::args_os().skip(1))
        .env_clear()
        .envs(env);
    log::logger().flush();
    let err = command.exec();
    log::error!("[render] relaunch of {} failed: {err}", binary.display());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn garbage_sidecar_reads_as_defaults() {
        assert_eq!(
            parse_sidecar("mode=banana\nwhat=ever\n\n=\n"),
            Sidecar::default()
        );
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_sidecar(dir.path()), Sidecar::default());
    }

    #[test]
    fn sidecar_roundtrips() {
        let s = Sidecar {
            mode: RenderMode::Gpu,
            pending: Some(RenderMode::Cpu),
            trial: None,
            revert: None,
            last: Some(EffectivePath::Gpu),
        };
        assert_eq!(parse_sidecar(&serialize_sidecar(&s)), s);
        let dir = tempfile::tempdir().unwrap();
        assert!(write_sidecar(dir.path(), &s));
        assert_eq!(read_sidecar(dir.path()), s);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(sidecar_path(dir.path()))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    #[test]
    fn a_failed_sidecar_write_reports_false() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!write_sidecar(
            &dir.path().join("missing"),
            &Sidecar::default()
        ));
    }

    #[test]
    fn auto_respects_env_then_nvidia() {
        let none = EnvPreset {
            dmabuf_disabled: false,
            compositing_disabled: false,
            render_device: false,
        };
        assert_eq!(
            resolve(RenderMode::Auto, none, false, None),
            Resolution {
                action: EnvAction::Leave,
                path: EffectivePath::Gpu,
                env_override: false,
                nvidia: false,
                device: RenderDevice::Default
            }
        );
        assert_eq!(
            resolve(RenderMode::Auto, none, true, None).action,
            EnvAction::SetDisableDmabuf
        );
        let comp = EnvPreset {
            dmabuf_disabled: false,
            compositing_disabled: true,
            render_device: false,
        };
        let r = resolve(RenderMode::Auto, comp, false, None);
        assert_eq!(
            (r.action, r.path, r.env_override),
            (EnvAction::Leave, EffectivePath::Cpu, true)
        );
    }

    #[test]
    fn explicit_gpu_removes_both_vars() {
        let both = EnvPreset {
            dmabuf_disabled: true,
            compositing_disabled: true,
            render_device: false,
        };
        let r = resolve(RenderMode::Gpu, both, true, None);
        assert_eq!(
            (r.action, r.path, r.env_override),
            (EnvAction::RemoveBoth, EffectivePath::Gpu, false)
        );
    }

    #[test]
    fn gpu_on_nvidia_forces_shared_memory_unless_preset() {
        let none = EnvPreset {
            dmabuf_disabled: false,
            compositing_disabled: false,
            render_device: false,
        };
        assert!(force_shm(resolve(RenderMode::Gpu, none, true, None), false));
        assert!(!force_shm(resolve(RenderMode::Gpu, none, true, None), true));
        assert!(!force_shm(
            resolve(RenderMode::Gpu, none, false, None),
            false
        ));
        assert!(!force_shm(
            resolve(RenderMode::Auto, none, true, None),
            false
        ));
        assert!(!force_shm(
            resolve(RenderMode::Auto, none, false, None),
            false
        ));
        assert!(!force_shm(
            resolve(RenderMode::Cpu, none, true, None),
            false
        ));
    }

    #[test]
    fn gpu_on_nvidia_turns_the_image_atlas_off_unless_preset() {
        let none = EnvPreset::default();
        let device = EnvPreset {
            render_device: true,
            ..none
        };
        let amd = RenderNode {
            minor: 129,
            vendor: GpuVendor::Amd,
        };
        let gpu = resolve(RenderMode::Gpu, none, true, None);
        assert!(disable_image_atlas(gpu, false));
        assert!(!disable_image_atlas(gpu, true));
        for (mode, env, nvidia, offload) in [
            (RenderMode::Gpu, none, true, Some(amd)),
            (RenderMode::Gpu, device, true, None),
            (RenderMode::Gpu, none, false, None),
            (RenderMode::Auto, none, true, None),
            (RenderMode::Auto, none, true, Some(amd)),
            (RenderMode::Auto, none, false, None),
            (RenderMode::Cpu, none, true, None),
        ] {
            assert!(
                !disable_image_atlas(resolve(mode, env, nvidia, offload), false),
                "{mode:?} {env:?} nvidia={nvidia} offload={offload:?}"
            );
        }
    }

    #[test]
    fn explicit_cpu_sets_disable() {
        let none = EnvPreset {
            dmabuf_disabled: false,
            compositing_disabled: false,
            render_device: false,
        };
        assert_eq!(
            resolve(RenderMode::Cpu, none, false, None).action,
            EnvAction::SetDisableDmabuf
        );
    }

    #[test]
    fn a_pending_choice_starts_a_prompted_trial() {
        let before = Sidecar {
            mode: RenderMode::Auto,
            pending: Some(RenderMode::Gpu),
            last: Some(EffectivePath::Cpu),
            ..Default::default()
        };
        let p = plan_launch(before, false, |_| EffectivePath::Gpu);
        assert_eq!(p.apply, RenderMode::Gpu);
        assert_eq!(
            p.trial,
            Some(Trial {
                mode: RenderMode::Gpu,
                revert_to: RenderMode::Auto,
                unprompted: false
            })
        );
        assert_eq!(
            p.sidecar_after,
            Sidecar {
                mode: RenderMode::Auto,
                pending: None,
                trial: Some(RenderMode::Gpu),
                revert: Some(RenderMode::Auto),
                last: Some(EffectivePath::Gpu)
            }
        );
    }

    #[test]
    fn a_leftover_trial_reverts_and_clears() {
        let before = Sidecar {
            mode: RenderMode::Auto,
            trial: Some(RenderMode::Gpu),
            revert: Some(RenderMode::Auto),
            last: Some(EffectivePath::Gpu),
            ..Default::default()
        };
        let p = plan_launch(before, false, |_| EffectivePath::Cpu);
        assert_eq!(p.apply, RenderMode::Auto);
        assert_eq!(p.trial, None);
        assert_eq!(p.reverted_to, Some(RenderMode::Auto));
        assert_eq!(p.sidecar_after.trial, None);
        assert_eq!(p.sidecar_after.last, Some(EffectivePath::Cpu));
    }

    #[test]
    fn a_path_change_without_a_choice_starts_an_unprompted_trial() {
        let before = Sidecar {
            mode: RenderMode::Auto,
            last: Some(EffectivePath::Cpu),
            ..Default::default()
        };
        let p = plan_launch(before, false, |_| EffectivePath::Gpu);
        assert_eq!(
            p.trial,
            Some(Trial {
                mode: RenderMode::Auto,
                revert_to: RenderMode::Cpu,
                unprompted: true
            })
        );
        assert_eq!(p.sidecar_after.revert, Some(RenderMode::Cpu));
    }

    #[test]
    fn a_change_towards_cpu_starts_no_trial() {
        let before = Sidecar {
            mode: RenderMode::Auto,
            last: Some(EffectivePath::Gpu),
            ..Default::default()
        };
        let p = plan_launch(before, true, |_| EffectivePath::Cpu);
        assert_eq!(p.trial, None);
        assert_eq!(p.sidecar_after.trial, None);
        assert_eq!(p.sidecar_after.revert, None);
        assert_eq!(p.sidecar_after.last, Some(EffectivePath::Cpu));
    }

    #[test]
    fn first_launch_on_cpu_is_quiet() {
        assert_eq!(
            plan_launch(Sidecar::default(), true, |_| EffectivePath::Cpu).trial,
            None
        );
    }

    #[test]
    fn first_sandboxed_launch_on_gpu_is_a_trial() {
        let p = plan_launch(Sidecar::default(), true, |_| EffectivePath::Gpu);
        assert!(p.trial.unwrap().unprompted);
        assert_eq!(p.sidecar_after.last, Some(EffectivePath::Gpu));
    }

    #[test]
    fn first_native_launch_on_gpu_only_records_the_path() {
        let p = plan_launch(Sidecar::default(), false, |_| EffectivePath::Gpu);
        assert_eq!(p.trial, None);
        assert_eq!(
            p.sidecar_after,
            Sidecar {
                last: Some(EffectivePath::Gpu),
                ..Default::default()
            }
        );
    }

    #[test]
    fn the_running_mode_is_the_one_applied() {
        let pending = Sidecar {
            mode: RenderMode::Cpu,
            pending: Some(RenderMode::Gpu),
            ..Default::default()
        };
        let p = plan_launch(pending, false, |_| EffectivePath::Gpu);
        assert_eq!(p.apply, RenderMode::Gpu);
        assert_eq!(p.sidecar_after.mode, RenderMode::Cpu);
    }

    #[test]
    fn nvidia_detection_reads_modules_or_device_node() {
        assert!(nvidia_from("nvidia_drm 1 0 - Live 0x0\n", false));
        assert!(nvidia_from("nvidia 1 0 - Live 0x0\n", false));
        assert!(!nvidia_from("nvidiafb 1 0\ni915 1 0\n", false));
        assert!(nvidia_from("", true));
    }

    #[test]
    fn the_lock_is_exclusive_while_held() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("render.lock");
        let first = try_lock_file(&path).expect("first lock");
        assert!(try_lock_file(&path).is_none());
        drop(first);
        assert!(try_lock_file(&path).is_some());
    }

    #[test]
    fn claim_primary_creates_a_missing_config_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("sone");
        assert!(claim_primary(&dir));
        assert!(dir.join("render.lock").exists());
    }

    #[test]
    fn relaunch_prefers_the_appimage_over_the_current_exe() {
        let exe = PathBuf::from("/tmp/.mount_sone/usr/bin/sone");
        let with = [
            (OsString::from("HOME"), OsString::from("/home/u")),
            (
                OsString::from("APPIMAGE"),
                OsString::from("/home/u/SONE.AppImage"),
            ),
        ];
        assert_eq!(
            relaunch_binary(&with, exe.clone()),
            PathBuf::from("/home/u/SONE.AppImage")
        );
        let without = [(OsString::from("HOME"), OsString::from("/home/u"))];
        assert_eq!(relaunch_binary(&without, exe.clone()), exe);
    }

    fn active(mode: RenderMode, revert_to: RenderMode) -> ActiveTrial {
        ActiveTrial {
            mode,
            revert_to,
            unprompted: false,
            deadline_ms: 0,
        }
    }

    #[test]
    fn confirming_keeps_the_trial_mode_and_clears_the_rest() {
        let before = Sidecar {
            mode: RenderMode::Auto,
            pending: None,
            trial: Some(RenderMode::Gpu),
            revert: Some(RenderMode::Auto),
            last: Some(EffectivePath::Gpu),
        };
        assert_eq!(
            confirmed_sidecar(before, &active(RenderMode::Gpu, RenderMode::Auto)),
            Sidecar {
                mode: RenderMode::Gpu,
                last: Some(EffectivePath::Gpu),
                ..Default::default()
            }
        );
    }

    #[test]
    fn a_trial_left_in_the_sidecar_reverts_to_the_reverted_modes_path() {
        let before = Sidecar {
            mode: RenderMode::Auto,
            trial: Some(RenderMode::Gpu),
            revert: Some(RenderMode::Auto),
            last: Some(EffectivePath::Gpu),
            ..Default::default()
        };
        let p = plan_launch(before, false, |m| match m {
            RenderMode::Gpu => EffectivePath::Gpu,
            _ => EffectivePath::Cpu,
        });
        assert_eq!(p.reverted_to, Some(RenderMode::Auto));
        assert_eq!(p.sidecar_after.mode, RenderMode::Auto);
        assert_eq!(p.sidecar_after.last, Some(EffectivePath::Cpu));
    }

    #[test]
    fn env_preset_reports_presence_whatever_the_value() {
        let env = [(
            OsString::from("WEBKIT_DISABLE_COMPOSITING_MODE"),
            OsString::from("0"),
        )];
        assert_eq!(
            env_preset(&env),
            EnvPreset {
                dmabuf_disabled: false,
                compositing_disabled: true,
                render_device: false
            }
        );
    }

    #[test]
    fn an_unchanged_path_starts_nothing() {
        let before = Sidecar {
            last: Some(EffectivePath::Gpu),
            ..Default::default()
        };
        assert_eq!(
            plan_launch(before, true, |_| EffectivePath::Gpu).trial,
            None
        );
    }

    const AMD: RenderNode = RenderNode {
        minor: 129,
        vendor: GpuVendor::Amd,
    };

    #[test]
    fn offload_picks_the_first_usable_amd_or_intel_node() {
        let nodes = [
            ("renderD128", "nvidia"),
            ("renderD130", "i915"),
            ("renderD129", "amdgpu"),
        ];
        assert_eq!(offload_node_from(nodes, |_| true), Some(AMD));
        assert_eq!(
            offload_node_from(nodes, |n| n != "renderD129"),
            Some(RenderNode {
                minor: 130,
                vendor: GpuVendor::Intel
            })
        );
        assert_eq!(
            offload_node_from([("renderD128", "xe"), ("renderD129", "radeon")], |_| true)
                .map(|n| (n.path(), n.vendor)),
            Some(("/dev/dri/renderD128".to_string(), GpuVendor::Intel))
        );
    }

    #[test]
    fn offload_skips_nvidia_virtual_and_unknown_nodes() {
        let nodes = [
            ("renderD128", "nvidia"),
            ("renderD129", "nouveau"),
            ("renderD130", "virtio_gpu"),
            ("renderD131", "vmwgfx"),
            ("renderD132", "vgem"),
            ("card0", "amdgpu"),
            ("renderDx", "amdgpu"),
        ];
        assert_eq!(offload_node_from(nodes, |_| true), None);
    }

    fn env(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs
            .iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v)))
            .collect()
    }

    #[test]
    fn gtk_backend_follows_gdk_backend_then_wayland_then_x11() {
        assert!(gtk_backend_is_x11(&env(&[("DISPLAY", ":0")]), false));
        assert!(!gtk_backend_is_x11(&env(&[("DISPLAY", ":0")]), true));
        assert!(!gtk_backend_is_x11(
            &env(&[("DISPLAY", ":0"), ("WAYLAND_DISPLAY", "wayland-0")]),
            false
        ));
        assert!(gtk_backend_is_x11(
            &env(&[("DISPLAY", ":0"), ("WAYLAND_DISPLAY", "")]),
            true
        ));
        assert!(!gtk_backend_is_x11(
            &env(&[("DISPLAY", ":0"), ("WAYLAND_SOCKET", "5")]),
            false
        ));
        assert!(gtk_backend_is_x11(
            &env(&[
                ("DISPLAY", ":0"),
                ("WAYLAND_DISPLAY", "wayland-0"),
                ("GDK_BACKEND", "x11")
            ]),
            true
        ));
        assert!(!gtk_backend_is_x11(
            &env(&[
                ("DISPLAY", ":0"),
                ("WAYLAND_DISPLAY", "wayland-0"),
                ("GDK_BACKEND", "wayland,x11")
            ]),
            false
        ));
        assert!(gtk_backend_is_x11(
            &env(&[("DISPLAY", ":0"), ("GDK_BACKEND", "wayland,x11")]),
            false
        ));
        assert!(!gtk_backend_is_x11(&env(&[("GDK_BACKEND", "x11")]), false));
        assert!(!gtk_backend_is_x11(&env(&[]), false));
    }

    #[test]
    fn auto_on_nvidia_renders_on_the_other_gpu() {
        let r = resolve(RenderMode::Auto, EnvPreset::default(), true, Some(AMD));
        assert_eq!(
            r,
            Resolution {
                action: EnvAction::Leave,
                path: EffectivePath::Gpu,
                env_override: false,
                nvidia: true,
                device: RenderDevice::Offload(AMD)
            }
        );
        assert!(!force_shm(r, false));
    }

    #[test]
    fn offload_only_applies_with_nvidia() {
        let r = resolve(RenderMode::Auto, EnvPreset::default(), false, Some(AMD));
        assert_eq!(
            (r.action, r.path, r.device),
            (EnvAction::Leave, EffectivePath::Gpu, RenderDevice::Default)
        );
        let r = resolve(RenderMode::Gpu, EnvPreset::default(), false, Some(AMD));
        assert_eq!(r.device, RenderDevice::Default);
    }

    #[test]
    fn explicit_gpu_on_nvidia_prefers_the_other_gpu() {
        let r = resolve(RenderMode::Gpu, EnvPreset::default(), true, Some(AMD));
        assert_eq!(
            (r.action, r.path, r.device),
            (
                EnvAction::RemoveBoth,
                EffectivePath::Gpu,
                RenderDevice::Offload(AMD)
            )
        );
        assert!(!force_shm(r, false));
    }

    #[test]
    fn explicit_cpu_stays_on_the_cpu_with_another_gpu() {
        let r = resolve(RenderMode::Cpu, EnvPreset::default(), true, Some(AMD));
        assert_eq!(
            (r.action, r.path, r.device),
            (
                EnvAction::SetDisableDmabuf,
                EffectivePath::Cpu,
                RenderDevice::Default
            )
        );
    }

    #[test]
    fn launch_env_wins_over_the_other_gpu() {
        let dmabuf = EnvPreset {
            dmabuf_disabled: true,
            ..Default::default()
        };
        let r = resolve(RenderMode::Auto, dmabuf, true, Some(AMD));
        assert_eq!(
            (r.action, r.path, r.env_override, r.device),
            (
                EnvAction::Leave,
                EffectivePath::Cpu,
                true,
                RenderDevice::Default
            )
        );

        let device = EnvPreset {
            render_device: true,
            ..Default::default()
        };
        let r = resolve(RenderMode::Auto, device, true, Some(AMD));
        assert_eq!(
            (r.action, r.path, r.env_override, r.device),
            (
                EnvAction::Leave,
                EffectivePath::Gpu,
                true,
                RenderDevice::Preset
            )
        );
        let r = resolve(RenderMode::Gpu, device, true, Some(AMD));
        assert_eq!(r.device, RenderDevice::Preset);
        assert!(!force_shm(r, false));
    }

    #[test]
    fn env_preset_sees_a_render_device() {
        let preset = env_preset(&env(&[(RENDER_DEVICE_VAR, "/dev/dri/renderD128")]));
        assert!(preset.render_device);
        assert!(!env_preset(&env(&[])).render_device);
    }

    #[test]
    fn auto_moving_onto_the_other_gpu_is_a_trial() {
        let before = Sidecar {
            mode: RenderMode::Auto,
            last: Some(EffectivePath::Cpu),
            ..Default::default()
        };
        let p = plan_launch(before, false, |m| {
            resolve(m, EnvPreset::default(), true, Some(AMD)).path
        });
        assert!(p.trial.unwrap().unprompted);
        assert_eq!(p.sidecar_after.last, Some(EffectivePath::Gpu));
    }
}
