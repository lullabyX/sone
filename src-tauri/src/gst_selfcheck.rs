use gstreamer as gst;
use gstreamer::prelude::*;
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

const PLAY_TIMEOUT_SECS: u64 = 30;

pub fn encode_description(location: &str) -> String {
    format!(
        "audiotestsrc num-buffers=20 ! audioconvert ! flacenc ! filesink location=\"{location}\""
    )
}

pub fn play_description(uri: &str) -> String {
    format!("uridecodebin uri=\"{uri}\" ! audioconvert ! fakesink sync=false")
}

pub fn concat_description(uri: &str) -> String {
    format!(
        "concat name=c ! audioconvert ! fakesink sync=false \
         uridecodebin uri=\"{uri}\" ! queue ! c. uridecodebin uri=\"{uri}\" ! queue ! c."
    )
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub playing: bool,
    pub eos: bool,
    pub error: Option<String>,
}

pub fn verdict(outcome: &Outcome) -> Result<(), String> {
    match outcome {
        Outcome { error: Some(e), .. } => Err(e.clone()),
        Outcome { playing: false, .. } => Err("never reached PLAYING".into()),
        Outcome { eos: false, .. } => Err(format!("no EOS within {PLAY_TIMEOUT_SECS}s")),
        _ => Ok(()),
    }
}

fn run_to_eos(description: &str) -> Outcome {
    let mut outcome = Outcome::default();
    let pipeline = match gst::parse::launch(description) {
        Ok(p) => p,
        Err(e) => {
            outcome.error = Some(format!("pipeline did not build: {e}"));
            return outcome;
        }
    };
    let Some(bus) = pipeline.bus() else {
        outcome.error = Some("pipeline has no bus".into());
        return outcome;
    };
    if let Err(e) = pipeline.set_state(gst::State::Playing) {
        outcome.error = Some(format!("could not start: {e}"));
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(PLAY_TIMEOUT_SECS);
    while outcome.error.is_none() && !outcome.eos {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            break;
        }
        let Some(msg) = bus.timed_pop(gst::ClockTime::from_mseconds(left.as_millis() as u64))
        else {
            break;
        };
        match msg.view() {
            gst::MessageView::StateChanged(sc)
                if sc.current() == gst::State::Playing
                    && msg.src() == Some(pipeline.upcast_ref()) =>
            {
                outcome.playing = true;
            }
            gst::MessageView::Eos(_) => outcome.eos = true,
            gst::MessageView::Error(e) => {
                outcome.error = Some(format!("{} ({:?})", e.error(), e.debug()));
            }
            _ => {}
        }
    }
    outcome.playing |= pipeline.current_state() == gst::State::Playing;
    let _ = pipeline.set_state(gst::State::Null);
    outcome
}

fn report(name: &str, outcome: &Outcome) -> bool {
    match verdict(outcome) {
        Ok(()) => {
            println!("ok {name}");
            true
        }
        Err(e) => {
            println!("FAIL {name}: {e}");
            false
        }
    }
}

pub fn playcheck() -> i32 {
    if let Err(e) = gst::init() {
        println!("FAIL GStreamer did not initialise: {e}");
        return 1;
    }
    let file = std::env::temp_dir().join(format!("sone-playcheck-{}.flac", std::process::id()));
    let ok = 'check: {
        if !report(
            "encode",
            &run_to_eos(&encode_description(&file.to_string_lossy())),
        ) {
            break 'check false;
        }
        let uri = match gst::glib::filename_to_uri(&file, None) {
            Ok(u) => u.to_string(),
            Err(e) => {
                println!("FAIL no file URI for {}: {e}", file.display());
                break 'check false;
            }
        };
        let play = report("uridecodebin", &run_to_eos(&play_description(&uri)));
        let concat = report("concat", &run_to_eos(&concat_description(&uri)));
        play && concat
    };
    let _ = std::fs::remove_file(&file);
    i32::from(!ok)
}

pub fn private_registry_path(
    active_appimage: Option<&Path>,
    cache_dir: Option<&Path>,
) -> Option<PathBuf> {
    active_appimage?;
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
    fn registry_is_private_only_inside_the_running_appimage() {
        let cache = Path::new("/home/u/.cache");
        assert_eq!(private_registry_path(None, Some(cache)), None);
        assert_eq!(
            private_registry_path(Some(Path::new("/a/SONE.AppImage")), None),
            None
        );
        assert_eq!(
            private_registry_path(Some(Path::new("/a/SONE.AppImage")), Some(cache)),
            Some(PathBuf::from(format!(
                "/home/u/.cache/sone/gstreamer-registry-{}.bin",
                std::env::consts::ARCH
            )))
        );
    }

    #[test]
    fn play_passes_only_on_playing_then_eos_without_error() {
        let ok = Outcome {
            playing: true,
            eos: true,
            error: None,
        };
        assert_eq!(verdict(&ok), Ok(()));
        assert!(verdict(&Outcome {
            playing: false,
            ..ok
        })
        .unwrap_err()
        .contains("PLAYING"));
        let ok = Outcome {
            playing: true,
            eos: true,
            error: None,
        };
        assert!(verdict(&Outcome { eos: false, ..ok })
            .unwrap_err()
            .contains("EOS"));
        let failed = Outcome {
            playing: true,
            eos: true,
            error: Some("no decoder".into()),
        };
        assert_eq!(verdict(&failed), Err("no decoder".into()));
    }

    #[test]
    fn play_pipelines_decode_through_uridecodebin_and_concat() {
        let uri = "file:///tmp/a%20b.flac";
        assert_eq!(
            play_description(uri),
            "uridecodebin uri=\"file:///tmp/a%20b.flac\" ! audioconvert ! fakesink sync=false"
        );
        let concat = concat_description(uri);
        assert!(concat.starts_with("concat name=c ! audioconvert ! fakesink sync=false"));
        assert_eq!(
            concat
                .matches("uridecodebin uri=\"file:///tmp/a%20b.flac\" ! queue ! c.")
                .count(),
            2
        );
        assert!(encode_description("/tmp/x.flac")
            .ends_with("flacenc ! filesink location=\"/tmp/x.flac\""));
    }

    #[test]
    fn playcheck_plays_a_generated_flac() {
        assert_eq!(playcheck(), 0);
    }
}
