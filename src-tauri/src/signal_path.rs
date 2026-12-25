//! Signal path transparency tracker.
//!
//! Collects what is known at runtime about how audio flows from TIDAL to the
//! DAC: which backend is active, what GStreamer decoded to, what ALSA
//! actually negotiated, and any alterations along the way (resampling,
//! bit-depth promotion, format fallback, software volume, ReplayGain).
//!
//! The tracker is the single source of truth for the frontend
//! "transparency panel". Mutations emit a `signal-path-changed` event so
//! the UI can reactively update without polling.

use serde::Serialize;
use std::sync::Mutex;
use tauri::Emitter;

use crate::eq::store::Unnamed;

/// The equalizer, while it changes the sound that plays.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EqPath {
    /// The preset's. `None` without a preset, or for one nobody named.
    pub name: Option<String>,
    pub unnamed: Option<Unnamed>,
    /// Estimated loudness it takes away, in whole dB: a drag would be an event per step otherwise.
    pub quieter_db: f64,
}

/// Snapshot of the runtime signal path. Sent to the frontend as the payload
/// of `signal-path-changed` events and as the return of `get_signal_path`.
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SignalPath {
    /// "Normal" (autoaudiosink → system mixer) or "DirectAlsa" (exclusive ALSA).
    pub backend: Option<String>,

    /// PCM format the GStreamer pipeline decodes to (DirectAlsa only — the
    /// system mixer hides this in Normal mode).
    pub decoded_format: Option<String>,
    pub decoded_rate: Option<u32>,
    pub decoded_channels: Option<u32>,

    /// What ALSA actually negotiated. DirectAlsa only.
    pub output_format: Option<String>,
    pub output_rate: Option<u32>,
    pub output_channels: Option<u32>,
    pub output_device: Option<String>,
    /// The Cast device receiving the stream; None when playing locally.
    pub cast_device: Option<String>,

    /// Mode flags reflected from settings.
    pub exclusive_mode: bool,
    pub bit_perfect: bool,
    pub volume_normalization: bool,

    /// User-set volume multiplier (1.0 = unity, no software attenuation).
    pub user_volume: f32,
    /// Linear ReplayGain multiplier currently applied (1.0 = none).
    pub norm_gain_factor: f32,

    /// Resampling that occurred (DAC-supported rate fallback in non-bit-perfect mode).
    pub resampled_from: Option<u32>,
    pub resampled_to: Option<u32>,

    /// Bit-depth container promotion (bit-perfect: source widened to nearest
    /// DAC-supported container; pure bit op via zero-padding).
    pub promoted_from: Option<String>,
    pub promoted_to: Option<String>,

    /// Format fallback (non-bit-perfect: DAC didn't accept requested format).
    pub format_fallback_from: Option<String>,
    pub format_fallback_to: Option<String>,

    /// Ground-truth kernel hw_params for the active DAC. Populated by
    /// pipeline_probe; None until first refresh or when no DAC active.
    pub dac: Option<crate::pipeline_probe::DacHwParams>,

    /// OS-mixer info (PulseAudio/PipeWire). None when probe failed or
    /// pactl is unavailable.
    pub os_mixer: Option<crate::pipeline_probe::OsMixerInfo>,

    pub eq: Option<EqPath>,
    /// The equalizer's `rev` that `eq` is from.
    #[serde(skip)]
    eq_rev: u64,
}

impl SignalPath {
    /// Not `eq`: the equalizer reports every end itself, and `set_eq` is silent about the same again.
    fn reset_for_track(&mut self) {
        self.decoded_format = None;
        self.decoded_rate = None;
        self.decoded_channels = None;
        self.output_format = None;
        self.output_rate = None;
        self.output_channels = None;
        self.resampled_from = None;
        self.resampled_to = None;
        self.promoted_from = None;
        self.promoted_to = None;
        self.format_fallback_from = None;
        self.format_fallback_to = None;
        self.norm_gain_factor = 1.0; // next track may have no RG; don't carry old gain
    }

    /// False if nothing changed. The equalizer's states can come out of order.
    fn take_eq(&mut self, rev: u64, eq: Option<EqPath>) -> bool {
        if rev < self.eq_rev {
            return false;
        }
        self.eq_rev = rev;
        let changed = self.eq != eq;
        self.eq = eq;
        changed
    }
}

fn apply_backend(s: &mut SignalPath, backend: &str, device: Option<String>) {
    s.backend = Some(backend.to_string());
    s.cast_device = device.clone().filter(|_| backend == "Cast");
    s.output_device = device;
}

pub struct SignalPathTracker {
    state: Mutex<SignalPath>,
    /// None only in tests.
    app_handle: Option<tauri::AppHandle>,
}

impl SignalPathTracker {
    pub fn new(app_handle: tauri::AppHandle) -> Self {
        Self::with_handle(Some(app_handle))
    }

    /// Emits nowhere.
    #[cfg(test)]
    pub fn detached() -> Self {
        Self::with_handle(None)
    }

    fn with_handle(app_handle: Option<tauri::AppHandle>) -> Self {
        Self {
            state: Mutex::new(SignalPath {
                user_volume: 1.0,
                norm_gain_factor: 1.0,
                ..Default::default()
            }),
            app_handle,
        }
    }

    pub fn snapshot(&self) -> SignalPath {
        self.state.lock().unwrap().clone()
    }

    fn emit(&self, snap: SignalPath) {
        if let Some(app_handle) = &self.app_handle {
            let _ = app_handle.emit("signal-path-changed", snap);
        }
    }

    /// Clear per-track signal info but keep mode flags / volume / device.
    /// Called at the start of each `PlayUrl`.
    pub fn reset_for_track(&self) {
        let snap = {
            let mut s = self.state.lock().unwrap();
            s.reset_for_track();
            s.clone()
        };
        self.emit(snap);
    }

    pub fn set_backend(&self, backend: &str, device: Option<String>) {
        let snap = {
            let mut s = self.state.lock().unwrap();
            apply_backend(&mut s, backend, device);
            s.clone()
        };
        self.emit(snap);
    }

    pub fn set_audio_modes(&self, exclusive: bool, bit_perfect: bool) {
        let snap = {
            let mut s = self.state.lock().unwrap();
            s.exclusive_mode = exclusive;
            s.bit_perfect = bit_perfect;
            s.clone()
        };
        self.emit(snap);
    }

    pub fn set_normalization_enabled(&self, enabled: bool) {
        let snap = {
            let mut s = self.state.lock().unwrap();
            s.volume_normalization = enabled;
            if !enabled {
                // RG is off → factor irrelevant, render as 1.0 (unity).
                s.norm_gain_factor = 1.0;
            }
            s.clone()
        };
        self.emit(snap);
    }

    pub fn set_decoded(&self, fmt: &str, rate: u32, channels: u32) {
        let snap = {
            let mut s = self.state.lock().unwrap();
            s.decoded_format = Some(fmt.to_string());
            s.decoded_rate = Some(rate);
            s.decoded_channels = Some(channels);
            s.clone()
        };
        self.emit(snap);
    }

    pub fn set_output(&self, fmt: &str, rate: u32, channels: u32) {
        let snap = {
            let mut s = self.state.lock().unwrap();
            s.output_format = Some(fmt.to_string());
            s.output_rate = Some(rate);
            s.output_channels = Some(channels);
            s.clone()
        };
        self.emit(snap);
    }

    pub fn set_user_volume(&self, vol: f32) {
        let snap = {
            let mut s = self.state.lock().unwrap();
            if (s.user_volume - vol).abs() < 1e-3 {
                return; // dedup: slider drag fires hundreds of events
            }
            s.user_volume = vol;
            s.clone()
        };
        self.emit(snap);
    }

    pub fn set_norm_gain_factor(&self, factor: f32) {
        let snap = {
            let mut s = self.state.lock().unwrap();
            s.norm_gain_factor = factor;
            s.clone()
        };
        self.emit(snap);
    }

    pub fn record_resample(&self, from: u32, to: u32) {
        let snap = {
            let mut s = self.state.lock().unwrap();
            s.resampled_from = Some(from);
            s.resampled_to = Some(to);
            s.clone()
        };
        self.emit(snap);
    }

    pub fn record_bit_depth_promotion(&self, from: &str, to: &str) {
        let snap = {
            let mut s = self.state.lock().unwrap();
            s.promoted_from = Some(from.to_string());
            s.promoted_to = Some(to.to_string());
            s.clone()
        };
        self.emit(snap);
    }

    pub fn record_format_fallback(&self, from: &str, to: &str) {
        let snap = {
            let mut s = self.state.lock().unwrap();
            s.format_fallback_from = Some(from.to_string());
            s.format_fallback_to = Some(to.to_string());
            s.clone()
        };
        self.emit(snap);
    }

    pub fn clear_resample(&self) {
        let snap = {
            let mut s = self.state.lock().unwrap();
            if s.resampled_from.is_none() && s.resampled_to.is_none() { return; }
            s.resampled_from = None;
            s.resampled_to = None;
            s.clone()
        };
        self.emit(snap);
    }

    pub fn clear_format_fallback(&self) {
        let snap = {
            let mut s = self.state.lock().unwrap();
            if s.format_fallback_from.is_none() && s.format_fallback_to.is_none() { return; }
            s.format_fallback_from = None;
            s.format_fallback_to = None;
            s.clone()
        };
        self.emit(snap);
    }

    /// Stays over a change of track, as the equalizer does: it reports every end itself.
    pub fn set_eq(&self, rev: u64, eq: Option<EqPath>) {
        let snap = {
            let mut s = self.state.lock().unwrap();
            if !s.take_eq(rev, eq) {
                return;
            }
            s.clone()
        };
        self.emit(snap);
    }

    /// One refresh's probe results, published as one event so the UI never
    /// pairs new caps with a stale mixer or DAC.
    pub fn apply_probe(
        &self,
        decoded: Option<crate::pipeline_probe::PadCaps>,
        output: Option<crate::pipeline_probe::PadCaps>,
        mixer: Option<crate::pipeline_probe::OsMixerInfo>,
        dac: Option<crate::pipeline_probe::DacHwParams>,
    ) {
        let split = |c: Option<crate::pipeline_probe::PadCaps>| match c {
            Some(c) => (Some(c.format), Some(c.rate), Some(c.channels)),
            None => (None, None, None),
        };
        let (dec_fmt, dec_rate, dec_ch) = split(decoded);
        let (out_fmt, out_rate, out_ch) = split(output);
        let snap = {
            let mut s = self.state.lock().unwrap();
            if s.decoded_format == dec_fmt
                && s.decoded_rate == dec_rate
                && s.decoded_channels == dec_ch
                && s.output_format == out_fmt
                && s.output_rate == out_rate
                && s.output_channels == out_ch
                && s.os_mixer == mixer
                && s.dac == dac
            {
                return; // dedup
            }
            s.decoded_format = dec_fmt;
            s.decoded_rate = dec_rate;
            s.decoded_channels = dec_ch;
            s.output_format = out_fmt;
            s.output_rate = out_rate;
            s.output_channels = out_ch;
            s.os_mixer = mixer;
            s.dac = dac;
            s.clone()
        };
        self.emit(snap);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cast_backend_names_the_cast_device() {
        let mut s = SignalPath::default();
        apply_backend(&mut s, "Cast", Some("Living Room TV".into()));
        assert_eq!(s.backend.as_deref(), Some("Cast"));
        assert_eq!(s.cast_device.as_deref(), Some("Living Room TV"));
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["castDevice"], "Living Room TV");
    }

    #[test]
    fn local_backend_clears_the_cast_device() {
        let mut s = SignalPath::default();
        apply_backend(&mut s, "Cast", Some("Living Room TV".into()));
        apply_backend(&mut s, "DirectAlsa", Some("hw:1".into()));
        assert_eq!(s.cast_device, None);
        assert_eq!(s.output_device.as_deref(), Some("hw:1"));
        apply_backend(&mut s, "Cast", Some("Kitchen".into()));
        apply_backend(&mut s, "Normal", None);
        assert_eq!(s.cast_device, None);
        assert!(serde_json::to_value(&s).unwrap()["castDevice"].is_null());
    }

    fn eq(name: &str) -> Option<EqPath> {
        Some(EqPath {
            name: Some(name.into()),
            unnamed: None,
            quieter_db: 5.0,
        })
    }

    #[test]
    fn an_older_state_of_the_equalizer_never_comes_back() {
        let mut path = SignalPath::default();
        assert!(path.take_eq(3, eq("HD 650")));
        assert!(path.take_eq(5, None));
        assert!(!path.take_eq(4, eq("HD 650")));
        assert_eq!(path.eq, None);
        assert!(path.take_eq(6, eq("HD 800")));
        assert_eq!(path.eq, eq("HD 800"));
    }

    #[test]
    fn the_same_again_is_nothing_new() {
        let mut path = SignalPath::default();
        assert!(!path.take_eq(1, None));
        assert!(path.take_eq(2, eq("HD 650")));
        assert!(!path.take_eq(3, eq("HD 650")));
        // It is still newer than what came before.
        assert!(!path.take_eq(2, None));
        assert_eq!(path.eq, eq("HD 650"));
    }

    #[test]
    fn the_equalizer_stays_over_a_change_of_track() {
        let mut path = SignalPath {
            output_format: Some("F32LE".into()),
            norm_gain_factor: 0.5,
            ..Default::default()
        };
        path.take_eq(3, eq("HD 650"));
        path.reset_for_track();
        assert_eq!(path.output_format, None);
        assert_eq!(path.norm_gain_factor, 1.0);
        assert_eq!(path.eq, eq("HD 650"));
        assert!(!path.take_eq(2, None));
    }

    #[test]
    fn the_interface_gets_null_without_an_equalizer() {
        let json = serde_json::to_value(SignalPath::default()).unwrap();
        assert_eq!(json.get("eq"), Some(&serde_json::Value::Null));
        assert_eq!(json.get("eqRev"), None);
    }
}
