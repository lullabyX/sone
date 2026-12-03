//! Playback details for a listen: what SONE streamed and decoded, which device
//! played it and how the queue picked it.
//!
//! ListenBrainz ignores these. A server such as Tapedeck reads them from the
//! `tapedeck_*` keys of a listen's `additional_info`, so they are sent only to a
//! ListenBrainz-compatible server whose user turned them on. Every part is
//! optional, and a part SONE does not know is left out rather than guessed.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::signal_path::SignalPath;

/// The file in the config directory that keeps this install's machine id.
const MACHINE_ID_FILE: &str = "scrobble_machine_id";

/// What SONE knows about a listen beyond its metadata.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct ListenDetails {
    /// A random id this install made once. Never the host name.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub machine_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio: Option<AudioDetails>,
    /// The device the sound came out of, as ALSA or the sound server names it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_device: Option<String>,
    /// How that device is attached: `usb`, `bluetooth` or `hdmi`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interface: Option<String>,
    /// Whether shuffle was on when the track came up.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shuffle: Option<bool>,
    /// The name of the album, playlist, mix or artist the queue was filled from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue_source: Option<String>,
}

/// The stream as TIDAL served it and SONE decoded it.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct AudioDetails {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codec: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_lossless: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bit_depth: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channels: Option<u32>,
    /// The TIDAL tier the stream was served at, such as `HI_RES_LOSSLESS`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_quality: Option<String>,
    /// The rate SONE resampled to before output. `None` when it did not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery_sample_rate: Option<u32>,
    /// The bit depth SONE converted to because the DAC refused the source's.
    /// `None` when it did not. Zero-padding into a wider container is not a
    /// conversion and is not reported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery_bit_depth: Option<u32>,
}

/// What TIDAL said about a stream when SONE resolved it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StreamFacts {
    /// As `StreamInfo::codec` gives it: `FLAC`, `MP4A`, `MP4A.40.2`…
    pub codec: Option<String>,
    pub bit_depth: Option<u32>,
    pub sample_rate: Option<u32>,
    pub audio_quality: Option<String>,
    /// `STEREO` or `DOLBY_ATMOS`.
    pub audio_mode: Option<String>,
}

/// The codec's name for `tapedeck_audio` and whether it is lossless, from the
/// codec string TIDAL's manifest gives. An unknown codec keeps its own name in
/// lower case, with losslessness left unknown.
pub fn codec(raw: &str) -> Option<(String, Option<bool>)> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    let known = if lower.contains("flac") {
        Some(("flac", true))
    } else if lower.contains("alac") {
        Some(("alac", true))
    } else if lower.starts_with("mp4a") || lower.starts_with("aac") {
        Some(("aac", false))
    } else if lower.starts_with("ec-3") || lower.starts_with("eac3") {
        Some(("eac3", false))
    } else if lower.starts_with("ac-4") || lower.starts_with("ac4") {
        Some(("ac4", false))
    } else {
        None
    };
    Some(match known {
        Some((name, lossless)) => (name.to_string(), Some(lossless)),
        None => (lower, None),
    })
}

/// The bit depth a GStreamer sample format carries: `S16LE` → 16, `S24LE` and
/// `S24_32LE` → 24, `S32LE` → 32, `F32LE` → 32.
fn format_depth(format: &str) -> Option<u32> {
    let upper = format.to_ascii_uppercase();
    let digits: String = upper
        .trim_start_matches(['S', 'U', 'F'])
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok().filter(|depth| *depth > 0)
}

/// The listen's audio, from what TIDAL served and, once the engine has opened
/// the track, what it decoded and whether it changed the sound on the way out.
/// `None` when nothing is known.
pub fn audio(stream: Option<&StreamFacts>, signal: Option<&SignalPath>) -> Option<AudioDetails> {
    let named = stream
        .and_then(|stream| stream.codec.as_deref())
        .and_then(codec);
    let lossy = matches!(named, Some((_, Some(false))));
    let decoded_rate = signal.and_then(|signal| signal.decoded_rate);
    let decoded_channels = signal.and_then(|signal| signal.decoded_channels);
    let stereo = stream
        .and_then(|stream| stream.audio_mode.as_deref())
        .is_some_and(|mode| mode.eq_ignore_ascii_case("STEREO"));

    // SONE's own resampling, when the DAC could not take the source's rate.
    let delivery_sample_rate = signal.and_then(|signal| match signal.resampled_to {
        Some(to) if signal.resampled_from != Some(to) => Some(to),
        _ => None,
    });
    // A fallback to another sample format when the DAC refused the source's.
    let delivery_bit_depth = signal.and_then(|signal| {
        let from = format_depth(signal.format_fallback_from.as_deref()?)?;
        let to = format_depth(signal.format_fallback_to.as_deref()?)?;
        (from != to).then_some(to)
    });

    let audio = AudioDetails {
        codec: named.as_ref().map(|(name, _)| name.clone()),
        is_lossless: named.as_ref().and_then(|(_, lossless)| *lossless),
        sample_rate: decoded_rate
            .or_else(|| stream.and_then(|stream| stream.sample_rate))
            .filter(|rate| *rate > 0),
        // a lossy codec has no bit depth of its own, whatever the tier says
        bit_depth: stream
            .and_then(|stream| stream.bit_depth)
            .filter(|depth| *depth > 0 && !lossy),
        channels: decoded_channels
            .filter(|channels| *channels > 0)
            .or(stereo.then_some(2)),
        source_quality: stream
            .and_then(|stream| stream.audio_quality.clone())
            .filter(|quality| !quality.is_empty()),
        delivery_sample_rate,
        delivery_bit_depth,
    };
    (audio != AudioDetails::default()).then_some(audio)
}

/// The device the sound came out of: the ALSA device SONE opened in exclusive
/// or bit-perfect mode, and otherwise the sound server's sink SONE's stream
/// feeds, which the pipeline probe fills in.
pub fn output_device(signal: &SignalPath) -> Option<String> {
    let direct = signal.backend.as_deref() == Some("DirectAlsa");
    let name = if direct {
        signal.output_device.clone()
    } else {
        signal.os_mixer.as_ref().map(|mixer| {
            if mixer.sink_name.is_empty() {
                mixer.default_sink_name.clone()
            } else {
                mixer.sink_name.clone()
            }
        })
    };
    name.map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
}

/// How a device is attached, from its name. PipeWire and PulseAudio put the
/// bus in their sink names (`alsa_output.usb-…`, `bluez_output.…`).
pub fn interface_from_name(device: &str) -> Option<&'static str> {
    let lower = device.to_ascii_lowercase();
    if lower.contains("bluez") || lower.contains("bluetooth") {
        Some("bluetooth")
    } else if lower.contains("usb") {
        Some("usb")
    } else if lower.contains("hdmi") {
        Some("hdmi")
    } else {
        None
    }
}

/// How a device is attached. An ALSA device string names its card rather than
/// its bus, so a card the kernel lists with a USB id counts as USB.
pub fn interface(device: &str) -> Option<&'static str> {
    if let Some(found) = interface_from_name(device) {
        return Some(found);
    }
    let card = crate::pipeline_probe::parse_alsa_card_from_device(device)?;
    Path::new("/proc/asound")
        .join(card)
        .join("usbid")
        .exists()
        .then_some("usb")
}

/// Whether `id` is one this module made: `sone:` and 32 hex digits.
fn is_machine_id(id: &str) -> bool {
    id.strip_prefix("sone:")
        .is_some_and(|hex| hex.len() == 32 && hex.chars().all(|c| c.is_ascii_hexdigit()))
}

/// This install's machine id, made the first time it is asked for and kept in
/// the config directory from then on, so it stays the same across restarts.
/// It is random and names no machine and no person. Should the file not be
/// writable, the id lasts for this run only.
pub fn machine_id(config_dir: &Path) -> String {
    let path = config_dir.join(MACHINE_ID_FILE);
    if let Ok(kept) = std::fs::read_to_string(&path) {
        let kept = kept.trim();
        if is_machine_id(kept) {
            return kept.to_string();
        }
    }
    let made = format!("sone:{}", uuid::Uuid::new_v4().simple());
    if let Err(e) = std::fs::write(&path, &made) {
        log::warn!("scrobble: cannot keep the machine id: {e}");
    }
    made
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline_probe::OsMixerInfo;

    fn flac_stream() -> StreamFacts {
        StreamFacts {
            codec: Some("FLAC".into()),
            bit_depth: Some(24),
            sample_rate: Some(96000),
            audio_quality: Some("HI_RES_LOSSLESS".into()),
            audio_mode: Some("STEREO".into()),
        }
    }

    fn mixer(sink: &str) -> OsMixerInfo {
        OsMixerInfo {
            server: "PulseAudio (on PipeWire 1.2.0)".into(),
            default_sink_name: "alsa_output.pci-0000_00_1f.3.analog-stereo".into(),
            sink_name: sink.into(),
            sink_format: String::new(),
            sink_rate: None,
            sink_channels: 2,
            sink_volume: 1.0,
            sink_volume_percent: 100,
            sink_muted: false,
            virtual_route: Vec::new(),
            device_rate: None,
        }
    }

    #[test]
    fn names_tidal_codecs() {
        assert_eq!(codec("FLAC"), Some(("flac".into(), Some(true))));
        assert_eq!(codec("MP4A"), Some(("aac".into(), Some(false))));
        assert_eq!(codec("MP4A.40.2"), Some(("aac".into(), Some(false))));
        assert_eq!(codec("EC-3"), Some(("eac3".into(), Some(false))));
        assert_eq!(codec("MHM1"), Some(("mhm1".into(), None)));
        assert_eq!(codec("  "), None);
    }

    #[test]
    fn reads_depth_from_sample_formats() {
        assert_eq!(format_depth("S16LE"), Some(16));
        assert_eq!(format_depth("S24LE"), Some(24));
        assert_eq!(format_depth("S24_32LE"), Some(24));
        assert_eq!(format_depth("S32LE"), Some(32));
        assert_eq!(format_depth("F32LE"), Some(32));
        assert_eq!(format_depth("garbage"), None);
    }

    #[test]
    fn audio_from_the_stream_alone() {
        let audio = audio(Some(&flac_stream()), None).unwrap();
        assert_eq!(audio.codec.as_deref(), Some("flac"));
        assert_eq!(audio.is_lossless, Some(true));
        assert_eq!(audio.sample_rate, Some(96000));
        assert_eq!(audio.bit_depth, Some(24));
        assert_eq!(audio.channels, Some(2));
        assert_eq!(audio.source_quality.as_deref(), Some("HI_RES_LOSSLESS"));
        assert_eq!(audio.delivery_sample_rate, None);
        assert_eq!(audio.delivery_bit_depth, None);
    }

    #[test]
    fn decoded_figures_win_over_the_manifest() {
        let signal = SignalPath {
            decoded_rate: Some(88200),
            decoded_channels: Some(1),
            ..Default::default()
        };
        let audio = audio(Some(&flac_stream()), Some(&signal)).unwrap();
        assert_eq!(audio.sample_rate, Some(88200));
        assert_eq!(audio.channels, Some(1));
    }

    #[test]
    fn a_lossy_stream_has_no_bit_depth() {
        let stream = StreamFacts {
            codec: Some("MP4A".into()),
            bit_depth: Some(16),
            sample_rate: Some(44100),
            audio_quality: Some("HIGH".into()),
            audio_mode: None,
        };
        let audio = audio(Some(&stream), None).unwrap();
        assert_eq!(audio.codec.as_deref(), Some("aac"));
        assert_eq!(audio.is_lossless, Some(false));
        assert_eq!(audio.bit_depth, None);
        assert_eq!(audio.channels, None);
    }

    #[test]
    fn delivery_only_when_sone_changed_the_sound() {
        let untouched = SignalPath {
            promoted_from: Some("S24LE".into()),
            promoted_to: Some("S32LE".into()),
            ..Default::default()
        };
        let audio_untouched = audio(Some(&flac_stream()), Some(&untouched)).unwrap();
        assert_eq!(audio_untouched.delivery_sample_rate, None);
        assert_eq!(audio_untouched.delivery_bit_depth, None);

        let changed = SignalPath {
            resampled_from: Some(96000),
            resampled_to: Some(48000),
            format_fallback_from: Some("S24LE".into()),
            format_fallback_to: Some("S16LE".into()),
            ..Default::default()
        };
        let audio_changed = audio(Some(&flac_stream()), Some(&changed)).unwrap();
        assert_eq!(audio_changed.delivery_sample_rate, Some(48000));
        assert_eq!(audio_changed.delivery_bit_depth, Some(16));
    }

    #[test]
    fn nothing_known_is_none() {
        assert_eq!(audio(None, None), None);
        assert_eq!(audio(None, Some(&SignalPath::default())), None);
    }

    #[test]
    fn output_device_by_backend() {
        let direct = SignalPath {
            backend: Some("DirectAlsa".into()),
            output_device: Some("hw:CARD=D90,DEV=0".into()),
            os_mixer: Some(mixer("ignored")),
            ..Default::default()
        };
        assert_eq!(output_device(&direct).as_deref(), Some("hw:CARD=D90,DEV=0"));

        let normal = SignalPath {
            backend: Some("Normal".into()),
            os_mixer: Some(mixer("alsa_output.usb-Topping_D90-00.analog-stereo")),
            ..Default::default()
        };
        assert_eq!(
            output_device(&normal).as_deref(),
            Some("alsa_output.usb-Topping_D90-00.analog-stereo")
        );

        let fallback = SignalPath {
            backend: Some("Normal".into()),
            os_mixer: Some(mixer("")),
            ..Default::default()
        };
        assert_eq!(
            output_device(&fallback).as_deref(),
            Some("alsa_output.pci-0000_00_1f.3.analog-stereo")
        );

        let unknown = SignalPath {
            backend: Some("Normal".into()),
            ..Default::default()
        };
        assert_eq!(output_device(&unknown), None);
    }

    #[test]
    fn interface_from_sink_names() {
        assert_eq!(
            interface_from_name("alsa_output.usb-Topping_D90-00.analog-stereo"),
            Some("usb")
        );
        assert_eq!(
            interface_from_name("bluez_output.AA_BB_CC_DD_EE_FF.1"),
            Some("bluetooth")
        );
        assert_eq!(
            interface_from_name("alsa_output.pci-0000_01_00.1.hdmi-stereo"),
            Some("hdmi")
        );
        assert_eq!(
            interface_from_name("alsa_output.pci-0000_00_1f.3.analog-stereo"),
            None
        );
    }

    #[test]
    fn machine_id_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("sone-mid-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = machine_id(&dir);
        assert!(is_machine_id(&first), "{first}");
        assert_eq!(machine_id(&dir), first);
        std::fs::write(dir.join(MACHINE_ID_FILE), "not an id").unwrap();
        let remade = machine_id(&dir);
        assert!(is_machine_id(&remade));
        assert_ne!(remade, first);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn details_round_trip_through_the_queue() {
        let details = ListenDetails {
            machine_id: "sone:0123456789abcdef0123456789abcdef".into(),
            audio: audio(Some(&flac_stream()), None),
            output_device: Some("hw:CARD=D90,DEV=0".into()),
            interface: Some("usb".into()),
            shuffle: Some(true),
            queue_source: Some("Late night".into()),
        };
        let json = serde_json::to_string(&details).unwrap();
        let back: ListenDetails = serde_json::from_str(&json).unwrap();
        assert_eq!(back, details);
        assert_eq!(
            serde_json::from_str::<ListenDetails>("{}").unwrap(),
            ListenDetails::default()
        );
    }
}
