//! Bit-perfect only: tells real 32-bit audio from 24-bit audio that its decoder
//! put in 32-bit slots, and refuses what the DAC would cut.

use super::{cuts_bit_depth, parse_pcm_format, BIT_DEPTH_32_UNSUPPORTED, BIT_DEPTH_UNSUPPORTED};
use gst::prelude::*;
use gstreamer as gst;
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether a source labelled `source` has to be checked sample by sample on this DAC:
/// S32LE, and a DAC without S32LE. The label does not say how deep the audio is.
pub(super) fn needs_sample_check(source: &str, dac_supported: &[String]) -> bool {
    source == "S32LE" && !dac_supported.iter().any(|f| f == "S32LE")
}

/// Whether any S32LE sample in `data` uses its lowest byte.
pub(super) fn has_real_32_bit(data: &[u8]) -> bool {
    data.iter().step_by(4).any(|lowest| *lowest != 0)
}

fn refuse(pad: &gst::Pad, marker: &str) {
    log::warn!("[audio] bit-perfect: {marker}");
    if let Some(convert) = pad.parent_element() {
        gst::element_error!(convert, gst::StreamError::Format, ("{}", marker));
    }
}

/// Bit-perfect only: refuses the stream at its first sample that would lose bits,
/// and lets no audio after it through. A DAC with 16-bit only can play none of
/// it, so there nothing gets through at all, and the first sample that is not
/// silent decides which refusal it is.
pub(super) fn refuse_real_32_bit(sink_pad: &gst::Pad, dac_supported: Vec<String>) {
    let applies = AtomicBool::new(false);
    let unplayable = AtomicBool::new(false);
    let refused = AtomicBool::new(false);
    sink_pad.add_probe(
        gst::PadProbeType::EVENT_DOWNSTREAM | gst::PadProbeType::BUFFER,
        move |pad, info| {
            // `Handled`, not `Drop`: the binding has already taken the data, so
            // GStreamer would unref NULL and log a CRITICAL.
            match info.data {
                Some(gst::PadProbeData::Event(ref event)) => match event.view() {
                    gst::EventView::Caps(caps) => {
                        let source = parse_pcm_format(caps.caps())
                            .map(|fmt| fmt.gst_format)
                            .filter(|source| needs_sample_check(source, &dac_supported));
                        let cut = source
                            .as_ref()
                            .is_some_and(|source| cuts_bit_depth(source, &dac_supported));
                        applies.store(source.is_some(), Ordering::Relaxed);
                        unplayable.store(cut, Ordering::Relaxed);
                        if cut {
                            return gst::PadProbeReturn::Handled;
                        }
                    }
                    // Silent to the end: it must not pass for a track that played.
                    gst::EventView::Eos(_)
                        if unplayable.load(Ordering::Relaxed)
                            && !refused.swap(true, Ordering::Relaxed) =>
                    {
                        refuse(pad, BIT_DEPTH_UNSUPPORTED);
                    }
                    _ => {}
                },
                Some(gst::PadProbeData::Buffer(ref buffer)) => {
                    let unplayable = unplayable.load(Ordering::Relaxed);
                    if applies.load(Ordering::Relaxed) && !refused.load(Ordering::Relaxed) {
                        let marker = buffer.map_readable().ok().and_then(|data| {
                            if has_real_32_bit(&data) {
                                Some(BIT_DEPTH_32_UNSUPPORTED)
                            } else if unplayable && data.iter().any(|b| *b != 0) {
                                Some(BIT_DEPTH_UNSUPPORTED)
                            } else {
                                None
                            }
                        });
                        if let Some(marker) = marker {
                            refused.store(true, Ordering::Relaxed);
                            refuse(pad, marker);
                        }
                    }
                    if unplayable || refused.load(Ordering::Relaxed) {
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
    use crate::audio::dac::sim::Wrote;
    use crate::audio::handoff::rig::*;
    use crate::audio::{pipeline_error_message, worker_error, WriterCommand};
    use crate::error::SoneError;
    use std::sync::{Arc, Mutex};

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
        rig.play(&source.uri());
        let error = rig.wait("audio-error");
        assert_eq!(error["message"], refusal());
        assert!(
            written(&rig.dac.log()).iter().all(|b| *b == 0),
            "changed samples reached the DAC"
        );
        assert_eq!(
            rig.count("audio-bit-depth-changed"),
            0,
            "announced as playing, then refused"
        );
    }

    /// Plays `source`, a 44.1 kHz file, on a DAC with 16-bit only, and returns
    /// the code it is refused with. None of it may get as far as the writer,
    /// which would open the DAC at the file's rate.
    fn refused_by_a_16_bit_dac(source: &Clip) -> serde_json::Value {
        let rig = Rig::new(&["S16LE"], &[44_100, 48_000]).bit_perfect();
        rig.play(&source.uri());
        let error = rig.wait("audio-error");
        let log = rig.dac.log();
        assert!(written(&log).iter().all(|b| *b == 0), "it was heard");
        assert!(
            !log.iter()
                .any(|w| matches!(w, Wrote::Open { rate: 44_100, .. })),
            "the DAC was opened for it"
        );
        assert_eq!(rig.count("audio-bit-depth-changed"), 0);
        assert_eq!(rig.count("track-finished"), 0);
        error["message"]["message"]["code"].clone()
    }

    #[test]
    fn real_32_bit_audio_is_refused_as_32_bit_by_a_16_bit_dac() {
        let source = clip(32, 44_100, 400, 11);
        assert_eq!(
            refused_by_a_16_bit_dac(&source),
            "audio.bitDepth32Unsupported"
        );
    }

    #[test]
    fn a_32_bit_file_that_starts_silent_is_refused_as_32_bit_by_a_16_bit_dac() {
        let mut pcm = vec![0u8; 44_100 * 8 / 5]; // 200 ms of digital silence
        pcm.extend_from_slice(&clip(32, 44_100, 200, 12).pcm);
        assert_eq!(
            refused_by_a_16_bit_dac(&clip_of(32, 44_100, pcm)),
            "audio.bitDepth32Unsupported"
        );
    }

    #[test]
    fn audio_that_is_24_bit_in_32_bit_slots_is_refused_as_24_bit_by_a_16_bit_dac() {
        let mut pcm = vec![0u8; 44_100 * 8 / 5];
        pcm.extend_from_slice(&in_32_bit_slots(&clip(24, 44_100, 200, 13).pcm));
        assert_eq!(
            refused_by_a_16_bit_dac(&clip_of(32, 44_100, pcm)),
            "audio.bitDepthUnsupported"
        );
    }

    #[test]
    fn a_silent_file_in_32_bit_slots_is_refused_by_a_16_bit_dac_too() {
        let source = clip_of(32, 44_100, vec![0; 44_100 * 8 / 5]);
        assert_eq!(
            refused_by_a_16_bit_dac(&source),
            "audio.bitDepthUnsupported"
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
            rig.play(&padded.uri());
            rig.wait("track-finished");
            assert_eq!(rig.count("audio-error"), 0, "{dac}");
            assert_eq!(rig.count("audio-bit-depth-changed"), 1, "{dac}");
            assert!(
                find(&written(&rig.dac.log()), &sent).is_some(),
                "{dac}: samples changed"
            );
        }
    }

    #[test]
    fn a_format_change_is_announced_for_a_track_started_partway_through() {
        let source = clip(24, 48_000, 1_000, 6);
        let padded = clip_of(32, 48_000, in_32_bit_slots(&source.pcm));
        let rig = Rig::new(&["S24LE", "S16LE"], &[48_000]).bit_perfect();
        rig.play_from(&padded.uri(), 0.5);
        rig.wait("track-finished");
        let second_half = &source.pcm[source.pcm.len() / 2..];
        assert!(find(&written(&rig.dac.log()), second_half).is_some());
        assert_eq!(rig.count("audio-bit-depth-changed"), 1);
    }

    #[test]
    fn a_32_bit_file_that_starts_silent_is_refused_at_its_first_real_sample() {
        // The queues hold about 11 s (277 buffers of 40 ms): with more than that,
        // some has to be played before the real sample is reached.
        const SECOND: usize = 48_000 * 8;
        let mut pcm = vec![0u8; 12 * SECOND];
        pcm.extend_from_slice(&clip(32, 48_000, 200, 3).pcm);
        let source = clip_of(32, 48_000, pcm);
        let rig = Rig::new(&["S24_32LE"], &[48_000]).bit_perfect();
        rig.play(&source.uri());
        let error = rig.wait("audio-error");
        assert_eq!(error["message"], refusal());
        let written = written(&rig.dac.log());
        assert!(written.len() >= SECOND / 2, "the silence did not play");
        assert!(written.iter().all(|b| *b == 0));
    }

    /// What the check lets through to a DAC with these formats, of an S32LE
    /// stream: whether its caps, and which audio. On a bare pad, because in a
    /// player the teardown can hide what slipped through.
    fn let_through(dac: &[&str], stream: &[Vec<u8>]) -> (bool, Vec<u8>) {
        gst::init().unwrap();
        let caps_passed = Arc::new(AtomicBool::new(false));
        let passed = Arc::new(Mutex::new(Vec::new()));
        let (caps_seen, seen) = (Arc::clone(&caps_passed), Arc::clone(&passed));
        let pad = gst::Pad::builder(gst::PadDirection::Sink)
            .chain_function(move |_, _, buffer| {
                seen.lock()
                    .unwrap()
                    .extend_from_slice(&buffer.map_readable().unwrap());
                Ok(gst::FlowSuccess::Ok)
            })
            .event_function(move |_, _, event| {
                caps_seen.fetch_or(event.type_() == gst::EventType::Caps, Ordering::Relaxed);
                true
            })
            .build();
        refuse_real_32_bit(&pad, dac.iter().map(|f| f.to_string()).collect());
        pad.set_active(true).unwrap();
        let caps = gst::Caps::builder("audio/x-raw")
            .field("format", "S32LE")
            .field("layout", "interleaved")
            .field("rate", 48_000)
            .field("channels", 2)
            .build();
        pad.send_event(gst::event::StreamStart::new("test"));
        pad.send_event(gst::event::Caps::new(&caps));
        let segment = gst::FormattedSegment::<gst::ClockTime>::new();
        pad.send_event(gst::event::Segment::new(&segment));
        for data in stream {
            pad.chain(gst::Buffer::from_slice(data.clone())).unwrap();
        }
        let audio = passed.lock().unwrap().clone();
        (caps_passed.load(Ordering::Relaxed), audio)
    }

    #[test]
    fn nothing_after_the_refused_sample_gets_through() {
        let padded = |seed| in_32_bit_slots(&clip(24, 48_000, 20, seed).pcm);
        let stream = [padded(7), clip(32, 48_000, 20, 8).pcm, padded(9)];
        let (caps, audio) = let_through(&["S24_32LE", "S16LE"], &stream);
        assert!(caps);
        assert!(audio == stream[0]);
    }

    #[test]
    fn nothing_at_all_gets_through_to_a_16_bit_dac() {
        let padded = in_32_bit_slots(&clip(24, 48_000, 20, 14).pcm);
        let stream = [vec![0; 3_840], padded, clip(32, 48_000, 20, 15).pcm];
        let (caps, audio) = let_through(&["S16LE"], &stream);
        assert!(!caps, "its format got through");
        assert!(audio.is_empty(), "{} bytes got through", audio.len());
    }

    /// A start position is a seek: audio from before it may never be played.
    #[test]
    fn a_seek_before_the_first_audio_does_not_lose_the_announcement() {
        let fmt = pcm_format("S24LE", 48_000);
        let rig = WriterRig::new(&["S24LE"], &[48_000], &fmt, true);
        rig.tx
            .send(WriterCommand::PendingPromotion {
                from: "S32LE".into(),
                generation: 0,
            })
            .unwrap();
        rig.tx
            .send(WriterCommand::FormatHint(fmt.clone(), 0))
            .unwrap();
        rig.tx.send(WriterCommand::SeekFlush).unwrap();
        let audio = clip(24, 48_000, 100, 10).pcm;
        rig.tx.send(data(&audio, &fmt, 0)).unwrap();
        rig.wait_written(&audio);
        assert_eq!(rig.count("audio-bit-depth-changed"), 1);
    }

    #[test]
    fn a_32_bit_dac_plays_32_bit_audio_untouched() {
        let a = clip(32, 48_000, 300, 4);
        let rig = Rig::new(&["S32LE"], &[48_000]).bit_perfect();
        rig.play(&a.uri());
        rig.wait("track-finished");
        assert!(find(&written(&rig.dac.log()), &a.pcm).is_some());
    }

    #[test]
    fn plain_exclusive_still_reduces_32_bit_audio() {
        let source = clip(32, 48_000, 300, 5);
        let rig = Rig::new(&["S24_32LE", "S16LE"], &[48_000]);
        rig.play(&source.uri());
        rig.wait("track-finished");
        assert_eq!(rig.count("audio-error"), 0);
    }

    #[test]
    fn only_a_32_bit_label_on_a_dac_without_32_bit_is_checked() {
        let dac = |f: &[&str]| f.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(needs_sample_check("S32LE", &dac(&["S24_32LE", "S16LE"])));
        assert!(needs_sample_check("S32LE", &dac(&["F32LE", "S16LE"])));
        assert!(!needs_sample_check("S32LE", &dac(&["S32LE", "S24LE"])));
        assert!(needs_sample_check("S32LE", &dac(&["S16LE"])));
        for other in ["S16LE", "S24LE", "S24_32LE", "F32LE"] {
            assert!(!needs_sample_check(other, &dac(&["S24_32LE"])), "{other}");
            assert!(!needs_sample_check(other, &dac(&["S16LE"])), "{other}");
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
