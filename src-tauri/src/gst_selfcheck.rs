use gstreamer as gst;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

pub const REQUIRED_ELEMENTS: &[&str] = &[
    "concat",
    "uridecodebin",
    "dashdemux",
    "curlhttpsrc",
    "alsasink",
    "pulsesink",
    "pipewiresink",
    "flacdec",
    "avdec_aac",
    "avdec_h264",
    "autoaudiosink",
];

pub const MIN_GST: (u32, u32, u32) = (1, 26, 10);

fn dotted((a, b, c): (u32, u32, u32)) -> String {
    format!("{a}.{b}.{c}")
}

pub fn evaluate(version: (u32, u32, u32), present: &dyn Fn(&str) -> bool) -> Vec<String> {
    let mut problems = Vec::new();
    if version < MIN_GST {
        problems.push(format!(
            "GStreamer {} is older than the required {}",
            dotted(version),
            dotted(MIN_GST)
        ));
    }
    problems.extend(
        REQUIRED_ELEMENTS
            .iter()
            .filter(|e| !present(e))
            .map(|e| format!("element {e} is missing")),
    );
    problems
}

pub fn run() -> i32 {
    if let Err(e) = gst::init() {
        println!("FAIL GStreamer did not initialise: {e}");
        return 1;
    }
    let (a, b, c, _) = gst::version();
    let version = (a, b, c);
    println!("gst {}", dotted(version));

    let present = |e: &str| gst::ElementFactory::find(e).is_some();
    for e in REQUIRED_ELEMENTS {
        println!("{} {e}", if present(e) { "ok" } else { "missing" });
    }
    let problems = evaluate(version, &present);
    for p in &problems {
        println!("FAIL {p}");
    }
    i32::from(!problems.is_empty())
}

pub fn private_registry_path(
    appimage: Option<&OsStr>,
    cache_dir: Option<&Path>,
) -> Option<PathBuf> {
    appimage.filter(|a| !a.is_empty())?;
    Some(
        cache_dir?
            .join("sone")
            .join(format!("gstreamer-registry-{}.bin", std::env::consts::ARCH)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_present_and_new_enough_is_clean() {
        assert!(evaluate((1, 28, 9), &|_| true).is_empty());
    }

    #[test]
    fn old_version_is_reported_with_both_versions() {
        let p = evaluate((1, 26, 9), &|_| true);
        assert_eq!(p.len(), 1);
        assert!(p[0].contains("1.26.9") && p[0].contains("1.26.10"));
    }

    #[test]
    fn each_missing_element_is_named() {
        let p = evaluate((1, 28, 0), &|e| e != "curlhttpsrc" && e != "avdec_aac");
        assert!(p.iter().any(|s| s.contains("curlhttpsrc")));
        assert!(p.iter().any(|s| s.contains("avdec_aac")));
        assert_eq!(p.len(), 2);
    }

    #[test]
    fn registry_is_private_only_inside_an_appimage() {
        let cache = Path::new("/home/u/.cache");
        assert_eq!(private_registry_path(None, Some(cache)), None);
        assert_eq!(
            private_registry_path(Some(OsStr::new("")), Some(cache)),
            None
        );
        assert_eq!(
            private_registry_path(Some(OsStr::new("/a/SONE.AppImage")), Some(cache)),
            Some(PathBuf::from(format!(
                "/home/u/.cache/sone/gstreamer-registry-{}.bin",
                std::env::consts::ARCH
            )))
        );
    }
}
