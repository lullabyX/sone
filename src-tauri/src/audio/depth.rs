//! Bit-perfect only: tells real 32-bit audio from 24-bit audio that its decoder
//! put in 32-bit slots, and refuses the first when the DAC would cut it.

use super::{cuts_bit_depth, parse_pcm_format, BIT_DEPTH_32_UNSUPPORTED};
use gst::prelude::*;
use gstreamer as gst;
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether a source labelled `source` has to be checked sample by sample on this DAC:
/// S32LE, a DAC without S32LE, and not the 16-bit-only case `cuts_bit_depth` already refuses.
pub(super) fn needs_sample_check(source: &str, dac_supported: &[String]) -> bool {
    source == "S32LE"
        && !dac_supported.iter().any(|f| f == "S32LE")
        && !cuts_bit_depth(source, dac_supported)
}

/// Whether any S32LE sample in `data` uses its lowest byte.
pub(super) fn has_real_32_bit(data: &[u8]) -> bool {
    data.iter().step_by(4).any(|lowest| *lowest != 0)
}

/// Bit-perfect only: refuses the stream at its first sample that would lose bits,
/// and lets no audio after it through.
pub(super) fn refuse_real_32_bit(sink_pad: &gst::Pad, dac_supported: Vec<String>) {
    let applies = AtomicBool::new(false);
    let refused = AtomicBool::new(false);
    sink_pad.add_probe(
        gst::PadProbeType::EVENT_DOWNSTREAM | gst::PadProbeType::BUFFER,
        move |pad, info| {
            match info.data {
                Some(gst::PadProbeData::Event(ref event)) => {
                    if let gst::EventView::Caps(caps) = event.view() {
                        let check = parse_pcm_format(caps.caps())
                            .is_some_and(|fmt| needs_sample_check(&fmt.gst_format, &dac_supported));
                        applies.store(check, Ordering::Relaxed);
                    }
                }
                Some(gst::PadProbeData::Buffer(ref buffer)) => {
                    if !refused.load(Ordering::Relaxed)
                        && applies.load(Ordering::Relaxed)
                        && buffer
                            .map_readable()
                            .is_ok_and(|data| has_real_32_bit(&data))
                    {
                        refused.store(true, Ordering::Relaxed);
                        log::warn!("[audio] bit-perfect: 32-bit audio doesn't fit this DAC");
                        if let Some(convert) = pad.parent_element() {
                            gst::element_error!(
                                convert,
                                gst::StreamError::Format,
                                ("{}", BIT_DEPTH_32_UNSUPPORTED)
                            );
                        }
                    }
                    if refused.load(Ordering::Relaxed) {
                        // Not `Drop`: the binding has already taken the buffer, so
                        // GStreamer would unref NULL and log a CRITICAL.
                        return gst::PadProbeReturn::Handled;
                    }
                }
                _ => {}
            }
            gst::PadProbeReturn::Ok
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::handoff::rig::*;
    use crate::audio::{pipeline_error_message, worker_error};
    use crate::error::SoneError;

    const REFUSAL: &str =
        r#"{"kind":"User","message":{"code":"audio.bitDepth32Unsupported","detail":null}}"#;

    fn refusal() -> serde_json::Value {
        serde_json::from_str(REFUSAL).unwrap()
    }

    fn in_32_bit_slots(pcm24: &[u8]) -> Vec<u8> {
        pcm24
            .chunks(3)
            .flat_map(|s| [0, s[0], s[1], s[2]])
            .collect()
    }

    #[test]
    fn real_32_bit_audio_is_refused_on_a_24_bit_dac() {
        let rig = Rig::new(&["S24_32LE", "S16LE"], &[48_000]).bit_perfect();
        let source = clip(32, 48_000, 400, 1);
        rig.player.play_url(&source.uri(), None).unwrap();
        let error = rig.wait("audio-error");
        assert_eq!(error["message"], refusal());
        assert!(
            written(&rig.dac.log()).iter().all(|b| *b == 0),
            "changed samples reached the DAC"
        );
    }

    #[test]
    fn audio_that_is_24_bit_in_32_bit_slots_plays_untouched() {
        let source = clip(24, 48_000, 400, 2);
        let padded = clip_of(32, 48_000, in_32_bit_slots(&source.pcm));
        let sign_extended = source
            .pcm
            .chunks(3)
            .flat_map(|s| [s[0], s[1], s[2], if s[2] & 0x80 != 0 { 0xff } else { 0 }])
            .collect();
        let as_float = source
            .pcm
            .chunks(3)
            .flat_map(|s| {
                (i32::from_le_bytes([0, s[0], s[1], s[2]]) as f32 / 2_147_483_648.0).to_le_bytes()
            })
            .collect();
        for (dac, sent) in [
            ("S24LE", source.pcm.clone()),
            ("S24_32LE", sign_extended),
            ("F32LE", as_float),
        ] {
            let rig = Rig::new(&[dac, "S16LE"], &[48_000]).bit_perfect();
            rig.player.play_url(&padded.uri(), None).unwrap();
            rig.wait("track-finished");
            assert_eq!(rig.count("audio-error"), 0, "{dac}");
            assert!(
                find(&written(&rig.dac.log()), &sent).is_some(),
                "{dac}: samples changed"
            );
        }
    }

    #[test]
    fn a_32_bit_file_that_starts_silent_is_refused_at_its_first_real_sample() {
        let mut pcm = vec![0u8; 48_000 * 8 / 5]; // 200 ms of digital silence
        pcm.extend_from_slice(&clip(32, 48_000, 200, 3).pcm);
        let source = clip_of(32, 48_000, pcm);
        let rig = Rig::new(&["S24_32LE"], &[48_000]).bit_perfect();
        rig.player.play_url(&source.uri(), None).unwrap();
        let error = rig.wait("audio-error");
        assert_eq!(error["message"], refusal());
        assert!(written(&rig.dac.log()).iter().all(|b| *b == 0));
    }

    #[test]
    fn a_32_bit_dac_plays_32_bit_audio_untouched() {
        let a = clip(32, 48_000, 300, 4);
        let rig = Rig::new(&["S32LE"], &[48_000]).bit_perfect();
        rig.player.play_url(&a.uri(), None).unwrap();
        rig.wait("track-finished");
        assert!(find(&written(&rig.dac.log()), &a.pcm).is_some());
    }

    #[test]
    fn plain_exclusive_still_reduces_32_bit_audio() {
        let source = clip(32, 48_000, 300, 5);
        let rig = Rig::new(&["S24_32LE", "S16LE"], &[48_000]);
        rig.player.play_url(&source.uri(), None).unwrap();
        rig.wait("track-finished");
        assert_eq!(rig.count("audio-error"), 0);
    }

    #[test]
    fn only_a_32_bit_label_on_a_dac_without_32_bit_is_checked() {
        let dac = |f: &[&str]| f.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(needs_sample_check("S32LE", &dac(&["S24_32LE", "S16LE"])));
        assert!(needs_sample_check("S32LE", &dac(&["F32LE", "S16LE"])));
        assert!(!needs_sample_check("S32LE", &dac(&["S32LE", "S24LE"])));
        assert!(
            !needs_sample_check("S32LE", &dac(&["S16LE"])),
            "refused already, by its label"
        );
        for other in ["S16LE", "S24LE", "S24_32LE", "F32LE"] {
            assert!(!needs_sample_check(other, &dac(&["S24_32LE"])), "{other}");
        }
        assert!(has_real_32_bit(&[0, 1, 2, 3, 1, 0, 0, 0]));
        assert!(!has_real_32_bit(&[0, 1, 2, 3, 0, 0xff, 0xff, 0x7f]));
    }

    #[test]
    fn the_refusal_reaches_the_interface_as_its_own_code() {
        assert_eq!(pipeline_error_message(BIT_DEPTH_32_UNSUPPORTED), refusal());
        assert!(matches!(
            worker_error(BIT_DEPTH_32_UNSUPPORTED.into()),
            SoneError::User { .. }
        ));
    }
}
