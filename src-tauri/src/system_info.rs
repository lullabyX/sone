//! A plain-text summary of the machine for bug reports. It names nothing that
//! identifies the user: no host name, user name or home path.

use std::path::{Path, PathBuf};

use crate::commands::render::{RenderReason, RenderStatus};
use crate::render_mode::EffectivePath;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Package {
    Flatpak,
    Snap,
    AppImage,
    Nix,
    Native,
}

impl Package {
    fn label(self) -> &'static str {
        match self {
            Self::Flatpak => "Flatpak",
            Self::Snap => "Snap",
            Self::AppImage => "AppImage",
            Self::Nix => "Nix",
            Self::Native => "native package",
        }
    }
}

pub fn package_from(flatpak: bool, snap: bool, appimage: bool, exe: Option<&Path>) -> Package {
    if flatpak {
        Package::Flatpak
    } else if snap {
        Package::Snap
    } else if appimage {
        Package::AppImage
    } else if exe.is_some_and(|p| p.starts_with("/nix/store")) {
        Package::Nix
    } else {
        Package::Native
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Gpu {
    pub vendor: u16,
    pub device: u16,
    pub driver: String,
    pub driver_version: Option<String>,
    pub name: Option<String>,
    pub primary: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Report {
    pub version: String,
    pub package: Package,
    pub os: Option<String>,
    pub kernel: Option<String>,
    pub desktop: Option<String>,
    pub session: String,
    pub cpu: Option<String>,
    pub memory_gb: Option<u64>,
    pub gpus: Vec<Gpu>,
    pub rendering: String,
    pub webkit: [u32; 3],
    pub gstreamer: (u32, u32, u32),
}

pub fn os_pretty_name(os_release: &str) -> Option<String> {
    os_release.lines().find_map(|line| {
        let name = line.strip_prefix("PRETTY_NAME=")?.trim().trim_matches('"');
        (!name.is_empty()).then(|| name.to_owned())
    })
}

/// Snap confinement hides the host's os-release; its own names the base snap.
pub fn os_line(package: Package, pretty_name: Option<String>) -> Option<String> {
    match (package, pretty_name) {
        (Package::Snap, Some(base)) => Some(format!("hidden by Snap (base: {base})")),
        (Package::Snap, None) => Some("hidden by Snap".to_owned()),
        (_, name) => name,
    }
}

pub fn session_line(session_type: Option<&str>, backend_x11: bool) -> String {
    match session_type.map(str::to_ascii_lowercase).as_deref() {
        Some("wayland") if backend_x11 => "Wayland (SONE runs through XWayland)".to_owned(),
        Some("wayland") => "Wayland".to_owned(),
        Some("x11") => "X11".to_owned(),
        _ if backend_x11 => "X11".to_owned(),
        _ => "Wayland".to_owned(),
    }
}

pub fn cpu_line(cpuinfo: &str) -> Option<String> {
    let model = cpuinfo.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key.trim() == "model name").then(|| value.trim().to_owned())
    })?;
    let threads = cpuinfo
        .lines()
        .filter(|line| {
            line.split(':')
                .next()
                .is_some_and(|k| k.trim() == "processor")
        })
        .count();
    Some(format!("{model} ({threads} threads)"))
}

pub fn memory_gb(meminfo: &str) -> Option<u64> {
    let kb: u64 = meminfo
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    Some((kb + 524_288) / 1_048_576)
}

fn parse_hex_id(text: &str) -> Option<u16> {
    u16::from_str_radix(text.trim().trim_start_matches("0x"), 16).ok()
}

/// `(vendor name, device name)` from a `pci.ids` database.
pub fn pci_names(ids: &str, vendor: u16, device: u16) -> (Option<String>, Option<String>) {
    let vendor_id = format!("{vendor:04x}");
    let device_id = format!("{device:04x}");
    let mut vendor_name = None;
    for line in ids.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match (line.strip_prefix('\t'), &vendor_name) {
            (Some(rest), Some(_)) if !rest.starts_with('\t') => {
                if let Some(name) = rest.strip_prefix(device_id.as_str()) {
                    return (vendor_name, Some(name.trim().to_owned()));
                }
            }
            (Some(_), _) => {}
            (None, Some(_)) => break,
            (None, None) => {
                vendor_name = line
                    .strip_prefix(vendor_id.as_str())
                    .map(|name| name.trim().to_owned());
            }
        }
    }
    (vendor_name, None)
}

/// The `Model:` line of `/proc/driver/nvidia/gpus/<address>/information`.
pub fn nvidia_model(information: &str) -> Option<String> {
    information.lines().find_map(|line| {
        let model = line.strip_prefix("Model:")?.trim();
        (!model.is_empty()).then(|| model.to_owned())
    })
}

/// The version number in the first line of `/proc/driver/nvidia/version`.
pub fn nvidia_version(proc_version: &str) -> Option<String> {
    proc_version
        .lines()
        .next()?
        .split_whitespace()
        .find(|token| token.contains('.') && token.chars().all(|c| c.is_ascii_digit() || c == '.'))
        .map(str::to_owned)
}

fn short_vendor(vendor: u16) -> Option<&'static str> {
    match vendor {
        0x10de => Some("NVIDIA"),
        0x1002 => Some("AMD"),
        0x8086 => Some("Intel"),
        _ => None,
    }
}

pub fn gpu_name(
    vendor: u16,
    nvidia_model: Option<String>,
    pci: (Option<String>, Option<String>),
) -> Option<String> {
    if nvidia_model.is_some() {
        return nvidia_model;
    }
    let (pci_vendor, pci_device) = pci;
    let vendor_name = short_vendor(vendor).map(str::to_owned).or(pci_vendor);
    match (vendor_name, pci_device) {
        (Some(v), Some(d)) => Some(format!("{v} {d}")),
        (Some(name), None) | (None, Some(name)) => Some(name),
        (None, None) => None,
    }
}

fn gpu_line(gpu: &Gpu) -> String {
    let mut line = String::from("GPU: ");
    if let Some(name) = &gpu.name {
        line.push_str(name);
        line.push(' ');
    }
    line.push_str(&format!("[{:04x}:{:04x}]", gpu.vendor, gpu.device));
    if !gpu.driver.is_empty() {
        line.push_str(&format!(", driver {}", gpu.driver));
        if let Some(version) = &gpu.driver_version {
            line.push_str(&format!(" {version}"));
        }
    }
    if gpu.primary {
        line.push_str(", primary");
    }
    line
}

pub fn rendering_line(status: &RenderStatus) -> String {
    let path = match status.path {
        EffectivePath::Gpu => "GPU",
        EffectivePath::Cpu => "CPU",
    };
    let on = status
        .gpu_vendor
        .map(|vendor| format!(" on {vendor}"))
        .unwrap_or_default();
    let reason = match status.reason {
        RenderReason::Default => "default",
        RenderReason::Environment => "set by environment variable",
        RenderReason::Settings => "chosen in Settings",
        RenderReason::Nvidia => "NVIDIA detected",
    };
    format!("{path}{on} (mode: {}, {reason})", status.mode.as_str())
}

pub fn format_report(report: &Report) -> String {
    let unknown = || "unknown".to_owned();
    let mut lines = vec![
        format!("SONE {} ({})", report.version, report.package.label()),
        format!("OS: {}", report.os.clone().unwrap_or_else(unknown)),
        format!("Kernel: {}", report.kernel.clone().unwrap_or_else(unknown)),
        format!(
            "Desktop: {}",
            report.desktop.clone().unwrap_or_else(unknown)
        ),
        format!("Session: {}", report.session),
        format!("CPU: {}", report.cpu.clone().unwrap_or_else(unknown)),
        match report.memory_gb {
            Some(gb) => format!("Memory: {gb} GB"),
            None => "Memory: unknown".to_owned(),
        },
    ];
    if report.gpus.is_empty() {
        lines.push("GPU: unknown".to_owned());
    }
    lines.extend(report.gpus.iter().map(gpu_line));
    lines.push(format!("Rendering: {}", report.rendering));
    let [major, minor, micro] = report.webkit;
    lines.push(format!("WebKitGTK: {major}.{minor}.{micro}"));
    let (major, minor, micro) = report.gstreamer;
    lines.push(format!("GStreamer: {major}.{minor}.{micro}"));
    lines.join("\n")
}

fn read(path: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn read_pci_ids() -> Option<String> {
    ["/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids"]
        .into_iter()
        .find_map(read)
}

fn nvidia_driver_version() -> Option<String> {
    read("/sys/module/nvidia/version")
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .or_else(|| nvidia_version(&read("/proc/driver/nvidia/version")?))
}

fn gpus() -> Vec<Gpu> {
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
        return Vec::new();
    };
    let mut cards: Vec<(u32, PathBuf)> = entries
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            let index = name.strip_prefix("card")?.parse().ok()?;
            Some((
                index,
                PathBuf::from(format!("/sys/class/drm/{name}/device")),
            ))
        })
        .collect();
    cards.sort();

    let pci_ids = read_pci_ids();
    cards
        .into_iter()
        .filter_map(|(_, dir)| {
            let vendor = parse_hex_id(&read(dir.join("vendor"))?)?;
            let device = parse_hex_id(&read(dir.join("device"))?)?;
            let driver = std::fs::read_link(dir.join("driver"))
                .ok()
                .and_then(|link| Some(link.file_name()?.to_str()?.to_owned()))
                .unwrap_or_default();
            let nvidia = driver == "nvidia";
            let model = nvidia
                .then(|| {
                    let address = std::fs::canonicalize(&dir).ok()?;
                    let address = address.file_name()?.to_str()?;
                    nvidia_model(&read(format!(
                        "/proc/driver/nvidia/gpus/{address}/information"
                    ))?)
                })
                .flatten();
            let pci = pci_ids
                .as_deref()
                .map(|ids| pci_names(ids, vendor, device))
                .unwrap_or_default();
            Some(Gpu {
                vendor,
                device,
                name: gpu_name(vendor, model, pci),
                driver_version: nvidia.then(nvidia_driver_version).flatten(),
                driver,
                primary: read(dir.join("boot_vga")).is_some_and(|v| v.trim() == "1"),
            })
        })
        .collect()
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

pub fn gather() -> Report {
    let package = package_from(
        std::env::var_os("FLATPAK_ID").is_some(),
        std::env::var_os("SNAP").is_some(),
        crate::updater::active_appimage().is_some(),
        std::env::current_exe().ok().as_deref(),
    );
    // A Flatpak's own os-release describes its runtime; the host's is here.
    let os_release = match package {
        Package::Flatpak => read("/run/host/os-release"),
        _ => None,
    }
    .or_else(|| read("/etc/os-release"))
    .or_else(|| read("/usr/lib/os-release"));

    let launch_env = crate::render_mode::launch_env();
    let default_socket = std::env::var_os("XDG_RUNTIME_DIR")
        .is_some_and(|dir| Path::new(&dir).join("wayland-0").exists());
    let backend_x11 = crate::render_mode::gtk_backend_is_x11(&launch_env, default_socket);
    let (major, minor, micro, _) = gstreamer::version();

    Report {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        package,
        os: os_line(package, os_release.as_deref().and_then(os_pretty_name)),
        kernel: read("/proc/sys/kernel/osrelease").map(|k| k.trim().to_owned()),
        desktop: env("XDG_CURRENT_DESKTOP"),
        session: session_line(env("XDG_SESSION_TYPE").as_deref(), backend_x11),
        cpu: read("/proc/cpuinfo").as_deref().and_then(cpu_line),
        memory_gb: read("/proc/meminfo").as_deref().and_then(memory_gb),
        gpus: gpus(),
        rendering: rendering_line(&crate::commands::render::get_render_status()),
        webkit: crate::commands::utility::get_webkit_version(),
        gstreamer: (major, minor, micro),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render_mode::RenderMode;

    const PCI_IDS: &str = "# comment\n\
1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\
\t164e  Raphael\n\
\t\t1043 8877  Some board\n\
\t73bf  Navi 21 [Radeon RX 6800/6800 XT / 6900 XT]\n\
10de  NVIDIA Corporation\n\
\t2684  AD102 [GeForce RTX 4090]\n\
1af4  Red Hat, Inc.\n\
\t1050  Virtio 1.0 GPU\n";

    #[test]
    fn package_prefers_the_sandbox_that_is_running() {
        assert_eq!(package_from(true, false, false, None), Package::Flatpak);
        assert_eq!(package_from(false, true, false, None), Package::Snap);
        assert_eq!(package_from(false, false, true, None), Package::AppImage);
        assert_eq!(
            package_from(
                false,
                false,
                false,
                Some(Path::new("/nix/store/abc-sone/bin/sone"))
            ),
            Package::Nix
        );
        assert_eq!(
            package_from(false, false, false, Some(Path::new("/usr/bin/sone"))),
            Package::Native
        );
    }

    #[test]
    fn os_name_comes_from_pretty_name() {
        let text = "NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 24.04.5 LTS\"\nID=ubuntu\n";
        assert_eq!(os_pretty_name(text).as_deref(), Some("Ubuntu 24.04.5 LTS"));
        assert_eq!(
            os_pretty_name("PRETTY_NAME=NixOS\n").as_deref(),
            Some("NixOS")
        );
        assert_eq!(os_pretty_name("ID=arch\n"), None);
    }

    #[test]
    fn snap_says_the_host_is_hidden() {
        assert_eq!(
            os_line(Package::Snap, Some("Ubuntu Core 24".into())).as_deref(),
            Some("hidden by Snap (base: Ubuntu Core 24)")
        );
        assert_eq!(
            os_line(Package::Flatpak, Some("Fedora Linux 45".into())).as_deref(),
            Some("Fedora Linux 45")
        );
        assert_eq!(os_line(Package::Native, None), None);
    }

    #[test]
    fn session_names_xwayland() {
        assert_eq!(session_line(Some("wayland"), false), "Wayland");
        assert_eq!(
            session_line(Some("wayland"), true),
            "Wayland (SONE runs through XWayland)"
        );
        assert_eq!(session_line(Some("x11"), true), "X11");
        assert_eq!(session_line(None, true), "X11");
        assert_eq!(session_line(Some("tty"), false), "Wayland");
    }

    #[test]
    fn cpu_is_the_model_with_its_thread_count() {
        let text = "processor\t: 0\nmodel name\t: AMD Ryzen 9 7900X 12-Core Processor\n\n\
processor\t: 1\nmodel name\t: AMD Ryzen 9 7900X 12-Core Processor\n";
        assert_eq!(
            cpu_line(text).as_deref(),
            Some("AMD Ryzen 9 7900X 12-Core Processor (2 threads)")
        );
        assert_eq!(cpu_line("processor\t: 0\nBogoMIPS\t: 108.00\n"), None);
    }

    #[test]
    fn memory_rounds_to_whole_gigabytes() {
        assert_eq!(
            memory_gb("MemTotal:       64908692 kB\nMemFree: 1 kB\n"),
            Some(62)
        );
        assert_eq!(memory_gb("MemTotal:       16303412 kB\n"), Some(16));
        assert_eq!(memory_gb("MemFree: 1 kB\n"), None);
    }

    #[test]
    fn pci_names_find_the_device_under_its_vendor() {
        assert_eq!(
            pci_names(PCI_IDS, 0x10de, 0x2684),
            (
                Some("NVIDIA Corporation".into()),
                Some("AD102 [GeForce RTX 4090]".into())
            )
        );
        assert_eq!(
            pci_names(PCI_IDS, 0x1002, 0x164e).1.as_deref(),
            Some("Raphael")
        );
        // A device id that exists only under another vendor is not a match.
        assert_eq!(
            pci_names(PCI_IDS, 0x1002, 0x2684),
            (Some("Advanced Micro Devices, Inc. [AMD/ATI]".into()), None)
        );
        assert_eq!(pci_names(PCI_IDS, 0x1234, 0x1111), (None, None));
    }

    #[test]
    fn nvidia_details_parse_from_proc() {
        assert_eq!(
            nvidia_model("Model: \t\t NVIDIA GeForce RTX 4090\nIRQ:   \t\t 143\n").as_deref(),
            Some("NVIDIA GeForce RTX 4090")
        );
        assert_eq!(nvidia_model("IRQ: 143\n"), None);
        assert_eq!(
            nvidia_version(
                "NVRM version: NVIDIA UNIX Open Kernel Module for x86_64  595.99.02  Release Build  (dvs-builder@U22-I3-AF05-06-2)  Wed Aug 26 05:20:50 UTC 2026\nGCC version: gcc 13.3.0\n"
            )
            .as_deref(),
            Some("595.99.02")
        );
        assert_eq!(nvidia_version(""), None);
    }

    #[test]
    fn gpu_name_falls_back_from_model_to_pci_names() {
        assert_eq!(
            gpu_name(0x10de, Some("NVIDIA GeForce RTX 4090".into()), (None, None)).as_deref(),
            Some("NVIDIA GeForce RTX 4090")
        );
        assert_eq!(
            gpu_name(0x1002, None, pci_names(PCI_IDS, 0x1002, 0x164e)).as_deref(),
            Some("AMD Raphael")
        );
        assert_eq!(
            gpu_name(0x1af4, None, pci_names(PCI_IDS, 0x1af4, 0x1050)).as_deref(),
            Some("Red Hat, Inc. Virtio 1.0 GPU")
        );
        assert_eq!(
            gpu_name(0x8086, None, (None, None)).as_deref(),
            Some("Intel")
        );
        assert_eq!(gpu_name(0x1234, None, (None, None)), None);
    }

    #[test]
    fn rendering_names_the_path_and_why() {
        let status = |path, mode, reason, gpu_vendor| RenderStatus {
            mode,
            path,
            env_override: false,
            nvidia: false,
            reason,
            gpu_vendor,
        };
        assert_eq!(
            rendering_line(&status(
                EffectivePath::Cpu,
                RenderMode::Auto,
                RenderReason::Nvidia,
                None
            )),
            "CPU (mode: auto, NVIDIA detected)"
        );
        assert_eq!(
            rendering_line(&status(
                EffectivePath::Gpu,
                RenderMode::Gpu,
                RenderReason::Settings,
                Some("AMD")
            )),
            "GPU on AMD (mode: gpu, chosen in Settings)"
        );
    }

    #[test]
    fn report_reads_as_one_block() {
        let report = Report {
            version: "0.24.0".into(),
            package: Package::Flatpak,
            os: Some("Ubuntu 24.04.5 LTS".into()),
            kernel: Some("7.0.0-44-generic".into()),
            desktop: Some("KDE".into()),
            session: "X11".into(),
            cpu: Some("AMD Ryzen 9 7900X 12-Core Processor (24 threads)".into()),
            memory_gb: Some(62),
            gpus: vec![
                Gpu {
                    vendor: 0x10de,
                    device: 0x2684,
                    driver: "nvidia".into(),
                    driver_version: Some("595.99.02".into()),
                    name: Some("NVIDIA GeForce RTX 4090".into()),
                    primary: true,
                },
                Gpu {
                    vendor: 0x1002,
                    device: 0x164e,
                    driver: "amdgpu".into(),
                    ..Gpu::default()
                },
            ],
            rendering: "CPU (mode: auto, NVIDIA detected)".into(),
            webkit: [2, 52, 1],
            gstreamer: (1, 26, 2),
        };
        assert_eq!(
            format_report(&report),
            "SONE 0.24.0 (Flatpak)\n\
OS: Ubuntu 24.04.5 LTS\n\
Kernel: 7.0.0-44-generic\n\
Desktop: KDE\n\
Session: X11\n\
CPU: AMD Ryzen 9 7900X 12-Core Processor (24 threads)\n\
Memory: 62 GB\n\
GPU: NVIDIA GeForce RTX 4090 [10de:2684], driver nvidia 595.99.02, primary\n\
GPU: [1002:164e], driver amdgpu\n\
Rendering: CPU (mode: auto, NVIDIA detected)\n\
WebKitGTK: 2.52.1\n\
GStreamer: 1.26.2"
        );
    }

    #[test]
    fn report_says_unknown_for_what_could_not_be_read() {
        let report = Report {
            version: "0.24.0".into(),
            package: Package::Native,
            os: None,
            kernel: None,
            desktop: None,
            session: "Wayland".into(),
            cpu: None,
            memory_gb: None,
            gpus: Vec::new(),
            rendering: "GPU (mode: auto, default)".into(),
            webkit: [2, 50, 4],
            gstreamer: (1, 24, 2),
        };
        let text = format_report(&report);
        assert!(text.starts_with("SONE 0.24.0 (native package)\nOS: unknown\nKernel: unknown\n"));
        assert!(text.contains("\nCPU: unknown\nMemory: unknown\nGPU: unknown\n"));
    }
}
