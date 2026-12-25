use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, TryLockError};

use gst::prelude::*;
use gstreamer as gst;

use super::filter::{design, level, Band, Biquad};

const FADE_SECONDS: f64 = 0.03;

/// What the listener wants to hear.
#[derive(Clone, Default, PartialEq)]
pub struct EqTarget {
    /// Correction and taste together. Empty means off.
    pub bands: Vec<Band>,
    /// Play the original, as loud as the equalized sound.
    pub hold: bool,
}

/// Hands the newest target to the audio threads, which never wait for it.
#[derive(Default)]
pub struct EqSlot {
    rev: AtomicU64,
    active: AtomicBool,
    target: Mutex<EqTarget>,
}

impl EqSlot {
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    /// A target with an invalid band counts as empty.
    pub fn set(&self, mut t: EqTarget) {
        if !t.bands.iter().all(Band::in_range) {
            t.bands.clear();
        }
        let active = t.bands.iter().any(|b| b.gain != 0.0);
        let mut target = self.target.lock().unwrap_or_else(PoisonError::into_inner);
        *target = t;
        self.active.store(active, Ordering::Release);
        self.rev.fetch_add(1, Ordering::Release);
    }

    /// Whether the target would change the sound.
    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub fn newest(&self) -> (u64, EqTarget) {
        let target = self.target.lock().unwrap().clone();
        (self.rev.load(Ordering::Acquire), target)
    }
}

/// Interleaved little-endian samples.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SampleFormat {
    S16,
    S24,
    S24In32,
    S32,
    F32,
    F64,
}

impl SampleFormat {
    pub fn from_gst(name: &str) -> Option<Self> {
        Some(match name {
            "S16LE" => Self::S16,
            "S24LE" => Self::S24,
            "S24_32LE" => Self::S24In32,
            "S32LE" => Self::S32,
            "F32LE" => Self::F32,
            "F64LE" => Self::F64,
            _ => return None,
        })
    }

    pub fn bytes(self) -> usize {
        match self {
            Self::S16 => 2,
            Self::S24 => 3,
            Self::S24In32 | Self::S32 | Self::F32 => 4,
            Self::F64 => 8,
        }
    }

    /// Full scale is ±1.
    #[inline]
    fn read(self, b: &[u8]) -> f64 {
        let float = |v: f64| {
            // Also false for NaN. One bad sample would stay in the filter memory forever.
            if v.abs() < 1e100 {
                v
            } else {
                0.0
            }
        };
        match self {
            Self::S16 => i16::from_le_bytes([b[0], b[1]]) as f64 / 32_768.0,
            // The low 24 bits; what is above them can be anything.
            Self::S24 | Self::S24In32 => {
                (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f64 / 8_388_608.0
            }
            Self::S32 => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64 / 2_147_483_648.0,
            Self::F32 => float(f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64),
            Self::F64 => float(f64::from_le_bytes([
                b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
            ])),
        }
    }

    /// `dither` is in steps of the integer formats.
    #[inline]
    fn write(self, b: &mut [u8], v: f64, dither: f64, clamp_float: bool) {
        let int = |full: f64| (v * full + dither).round().clamp(-full, full - 1.0) as i32;
        let float = || if clamp_float { v.clamp(-1.0, 1.0) } else { v };
        match self {
            Self::S16 => b.copy_from_slice(&(int(32_768.0) as i16).to_le_bytes()),
            Self::S24 => b.copy_from_slice(&int(8_388_608.0).to_le_bytes()[..3]),
            Self::S24In32 => b.copy_from_slice(&int(8_388_608.0).to_le_bytes()),
            Self::S32 => b.copy_from_slice(&int(2_147_483_648.0).to_le_bytes()),
            Self::F32 => b.copy_from_slice(&(float() as f32).to_le_bytes()),
            Self::F64 => b.copy_from_slice(&float().to_le_bytes()),
        }
    }
}

/// One complete rendering of the first two channels.
struct Voice {
    chain: Vec<Biquad>,
    /// Two values for each channel, per filter.
    memory: Vec<[[f64; 2]; 2]>,
    gain: f64,
    /// Plays the input. The filters still run, to be settled when it ends.
    hold: bool,
}

impl Voice {
    fn new(target: &EqTarget, rate: u32) -> Self {
        let rate = rate as f64;
        let chain = design(&target.bands, rate);
        let level = level(&chain, rate);
        let db = if target.hold {
            level.loudness_db
        } else {
            level.headroom_db
        };
        Self {
            memory: vec![[[0.0; 2]; 2]; chain.len()],
            chain,
            gain: 10f64.powf(db / 20.0),
            hold: target.hold,
        }
    }

    fn is_dry(&self) -> bool {
        self.chain.is_empty()
    }

    /// Takes over the memory of the leading filters that are the same. Narrow bass filters need
    /// longer than a fade to settle, so they must not start over when another band changes.
    fn continue_from(&mut self, old: &Voice) {
        let same = self
            .chain
            .iter()
            .zip(&old.chain)
            .take_while(|(a, b)| a == b)
            .count();
        self.memory[..same].copy_from_slice(&old.memory[..same]);
    }

    /// Transposed direct form II.
    #[inline]
    fn render(&mut self, input: [f64; 2]) -> [f64; 2] {
        let mut x = input;
        // Decaying memory would end in subnormal numbers, which are very slow.
        let settle = |v: f64| if v.abs() < 1e-30 { 0.0 } else { v };
        for (c, [s1, s2]) in self.chain.iter().zip(&mut self.memory) {
            for ((x, s1), s2) in x.iter_mut().zip(s1).zip(s2) {
                let y = c.b0 * *x + *s1;
                *s1 = settle(c.b1 * *x - c.a1 * y + *s2);
                *s2 = settle(c.b2 * *x - c.a2 * y);
                *x = y;
            }
        }
        let output = if self.hold { input } else { x };
        output.map(|v| v * self.gain)
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Format {
    sample: SampleFormat,
    rate: u32,
    channels: usize,
}

impl Format {
    fn frame_bytes(&self) -> usize {
        self.sample.bytes() * self.channels
    }

    fn fade_frames(&self) -> usize {
        (self.rate as f64 * FADE_SECONDS).ceil() as usize
    }
}

struct Fade {
    to: Voice,
    /// Frames already played.
    at: usize,
}

/// Equalizes the audio of one pipeline or writer, in place.
pub struct EqProcessor {
    slot: Arc<EqSlot>,
    clamp_float: bool,
    format: Option<Format>,
    /// Revision of the slot that `target` is a copy of.
    seen: u64,
    target: EqTarget,
    voice: Voice,
    fade: Option<Fade>,
    /// Nothing was played since the last reset.
    fresh: bool,
    dither: u64,
}

impl EqProcessor {
    /// `clamp_float` is for the last step before the device. Elsewhere float may pass full scale.
    pub fn new(slot: Arc<EqSlot>, clamp_float: bool) -> Self {
        Self {
            slot,
            clamp_float,
            format: None,
            seen: 0,
            target: EqTarget::default(),
            voice: Voice::new(&EqTarget::default(), 48_000),
            fade: None,
            fresh: true,
            dither: 0x9E37_79B9_7F4A_7C15,
        }
    }

    /// `None` is a format we can't process. Resets if anything changed.
    pub fn set_format(&mut self, f: Option<SampleFormat>, rate: u32, channels: u32) {
        let format = f.filter(|_| rate > 0 && channels > 0).map(|sample| Format {
            sample,
            rate,
            channels: channels as usize,
        });
        if format != self.format {
            self.format = format;
            self.reset();
        }
    }

    /// Forgets the audio so far. The next block starts with the newest target, without a fade.
    pub fn reset(&mut self) {
        self.fresh = true;
    }

    /// True: `process` would leave the next block untouched and has nothing to catch up on.
    pub fn is_idle(&self) -> bool {
        self.format.is_none()
            || !self.fresh
                && self.fade.is_none()
                && self.voice.is_dry()
                && self.slot.rev.load(Ordering::Acquire) == self.seen
    }

    /// False: nothing was touched, and the volume is still to be applied.
    pub fn process(&mut self, data: &mut [u8], volume: f64) -> bool {
        let Some(format) = self.format else {
            return false;
        };
        let size = format.frame_bytes();
        let mut rest = &mut data[..];
        let mut touched = false;
        while rest.len() >= size {
            self.pick_up_target(format.rate);
            let mut frames = rest.len() / size;
            if let Some(fade) = &self.fade {
                frames = frames.min(format.fade_frames() - fade.at);
            }
            let (part, after) = rest.split_at_mut(frames * size);
            rest = after;

            if self.fade.is_some() || !self.voice.is_dry() {
                self.render(part, volume, format);
                touched = true;
            } else if touched {
                // A fade to dry ended within this block.
                self.scale(part, volume, format.sample);
            } else {
                return false;
            }
            if let Some(done) = self.fade.take_if(|f| f.at == format.fade_frames()) {
                self.voice = done.to;
            }
        }
        touched
    }

    /// During a fade the newest target waits in the slot.
    fn pick_up_target(&mut self, rate: u32) {
        if self.fresh {
            self.fresh = false;
            self.copy_target();
            self.voice = Voice::new(&self.target, rate);
            self.fade = None;
        } else if self.fade.is_none() && self.copy_target() {
            let mut to = Voice::new(&self.target, rate);
            to.continue_from(&self.voice);
            if !(self.voice.is_dry() && to.is_dry()) {
                self.fade = Some(Fade { to, at: 0 });
            }
        }
    }

    /// True if there is a different target. If the slot is locked, the next call tries again.
    fn copy_target(&mut self) -> bool {
        if self.slot.rev.load(Ordering::Acquire) == self.seen {
            return false;
        }
        let newest = match self.slot.target.try_lock() {
            Ok(target) => target,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => return false,
        };
        self.seen = self.slot.rev.load(Ordering::Acquire);
        let changed = *newest != self.target;
        if changed {
            self.target = newest.clone();
        }
        changed
    }

    fn render(&mut self, data: &mut [u8], volume: f64, format: Format) {
        let sample = format.sample;
        let bytes = sample.bytes();
        let filtered = format.channels.min(2);
        let step = 1.0 / format.fade_frames() as f64;
        for frame in data.chunks_exact_mut(format.frame_bytes()) {
            let (front, others) = frame.split_at_mut(filtered * bytes);
            let mut x = [0.0; 2];
            for (x, b) in x.iter_mut().zip(front.chunks_exact(bytes)) {
                *x = sample.read(b);
            }
            let mut y = self.voice.render(x);
            if let Some(fade) = &mut self.fade {
                let share = fade.at as f64 * step;
                for (y, to) in y.iter_mut().zip(fade.to.render(x)) {
                    *y += (to - *y) * share;
                }
                fade.at += 1;
            }
            for (b, y) in front.chunks_exact_mut(bytes).zip(y) {
                let dither = if sample == SampleFormat::S16 && volume != 0.0 {
                    self.next_dither()
                } else {
                    0.0
                };
                sample.write(b, y * volume, dither, self.clamp_float);
            }
            self.scale(others, volume, sample);
        }
    }

    /// What the caller does with untouched audio: only the volume, without dither.
    fn scale(&self, data: &mut [u8], volume: f64, sample: SampleFormat) {
        if volume == 1.0 {
            return;
        }
        for b in data.chunks_exact_mut(sample.bytes()) {
            sample.write(b, sample.read(b) * volume, 0.0, self.clamp_float);
        }
    }

    /// Triangular, within ±1.
    fn next_dither(&mut self) -> f64 {
        self.dither ^= self.dither << 13;
        self.dither ^= self.dither >> 7;
        self.dither ^= self.dither << 17;
        let half = |v: u64| (v & 0xFFFF_FFFF) as f64 / 4_294_967_296.0;
        half(self.dither) - half(self.dither >> 32)
    }
}

/// Puts the equalizer into a normal-mode pipeline that is linked but not started.
pub fn add_normal_eq(
    pipeline: &gst::Pipeline,
    resample: &gst::Element,
    [norm_vol, user_vol, sink]: [&gst::Element; 3],
    slot: Arc<EqSlot>,
) -> Result<(), gst::glib::BoolError> {
    if let Some(caps) = normal_eq_caps(slot.is_active()) {
        // Not every output takes float.
        let convert = gst::ElementFactory::make("audioconvert").build()?;
        pipeline.add(&convert)?;
        user_vol.unlink(sink);
        gst::Element::link_many([user_vol, &convert, sink])?;
        resample.unlink(norm_vol);
        resample.link_filtered(norm_vol, &caps)?;
    }
    if let Some(pad) = resample.static_pad("src") {
        attach_eq_probe(&pad, slot);
    }
    Ok(())
}

/// What a normal-mode pipeline built while the equalizer changes the sound is limited to.
pub fn normal_eq_caps(active: bool) -> Option<gst::Caps> {
    active.then(|| {
        gst::Caps::builder("audio/x-raw")
            .field("format", "F32LE")
            .build()
    })
}

/// Equalizes in place what leaves `pad`. Attach it before the first caps.
pub fn attach_eq_probe(pad: &gst::Pad, slot: Arc<EqSlot>) {
    use gst::{EventView, PadProbeData, PadProbeType};

    // Never waited for: only this probe has it, and a pad sends caps, buffers and FLUSH_STOP one
    // at a time.
    let eq = Mutex::new(EqProcessor::new(slot, false));
    let mask = PadProbeType::BUFFER | PadProbeType::EVENT_DOWNSTREAM | PadProbeType::EVENT_FLUSH;
    pad.add_probe(mask, move |_, info| {
        let eq = || eq.lock().unwrap_or_else(PoisonError::into_inner);
        match &mut info.data {
            Some(PadProbeData::Event(event)) => match event.view() {
                EventView::Caps(c) => match interleaved(c.caps()) {
                    Some((sample, rate, channels)) => {
                        eq().set_format(Some(sample), rate, channels);
                    }
                    None => eq().set_format(None, 0, 0),
                },
                EventView::FlushStop(_) => eq().reset(),
                _ => {}
            },
            Some(PadProbeData::Buffer(buffer)) => {
                let mut eq = eq();
                if !eq.is_idle() {
                    let buffer = buffer.make_mut();
                    let touched = buffer
                        .map_writable()
                        .is_ok_and(|mut data| eq.process(&mut data, 1.0));
                    if touched {
                        // The volume elements skip buffers marked as silence.
                        buffer.unset_flags(gst::BufferFlags::GAP);
                    }
                }
            }
            _ => {}
        }
        gst::PadProbeReturn::Ok
    });
}

fn interleaved(caps: &gst::CapsRef) -> Option<(SampleFormat, u32, u32)> {
    let s = caps.structure(0)?;
    if s.get::<&str>("layout").ok()? != "interleaved" {
        return None;
    }
    let number = |field| u32::try_from(s.get::<i32>(field).ok()?).ok();
    let sample = SampleFormat::from_gst(s.get("format").ok()?)?;
    Some((sample, number("rate")?, number("channels")?))
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use gstreamer_app as gst_app;

    use super::SampleFormat::*;
    use super::*;
    use crate::eq::filter::{response_db, taste_bands, Shape, Taste};

    const ALL: [SampleFormat; 6] = [S16, S24, S24In32, S32, F32, F64];

    fn peak(freq: f64, gain: f64, q: f64) -> Band {
        Band {
            shape: Shape::Peak,
            freq,
            gain,
            q,
        }
    }

    fn on(bands: &[Band]) -> EqTarget {
        EqTarget {
            bands: bands.to_vec(),
            hold: false,
        }
    }

    fn taste(t: Taste) -> EqTarget {
        on(&taste_bands(&t))
    }

    fn start(
        target: EqTarget,
        f: SampleFormat,
        rate: u32,
        channels: u32,
    ) -> (Arc<EqSlot>, EqProcessor) {
        let slot = EqSlot::new();
        slot.set(target);
        let mut eq = EqProcessor::new(slot.clone(), false);
        eq.set_format(Some(f), rate, channels);
        (slot, eq)
    }

    fn encode(f: SampleFormat, samples: &[f64]) -> Vec<u8> {
        let int = |v: f64, bits: u32| {
            let full = 2f64.powi(bits as i32 - 1);
            (v * full).round().clamp(-full, full - 1.0) as i32
        };
        samples
            .iter()
            .flat_map(|&v| match f {
                S16 => (int(v, 16) as i16).to_le_bytes().to_vec(),
                S24 => int(v, 24).to_le_bytes()[..3].to_vec(),
                S24In32 => int(v, 24).to_le_bytes().to_vec(),
                S32 => int(v, 32).to_le_bytes().to_vec(),
                F32 => (v as f32).to_le_bytes().to_vec(),
                F64 => v.to_le_bytes().to_vec(),
            })
            .collect()
    }

    fn decode(f: SampleFormat, data: &[u8]) -> Vec<f64> {
        data.chunks_exact(f.bytes())
            .map(|b| match f {
                S16 => i16::from_le_bytes([b[0], b[1]]) as f64 / 2f64.powi(15),
                S24 => i32::from_le_bytes([0, b[0], b[1], b[2]]) as f64 / 2f64.powi(31),
                S24In32 => i32::from_le_bytes(b.try_into().unwrap()) as f64 / 2f64.powi(23),
                S32 => i32::from_le_bytes(b.try_into().unwrap()) as f64 / 2f64.powi(31),
                F32 => f32::from_le_bytes(b.try_into().unwrap()) as f64,
                F64 => f64::from_le_bytes(b.try_into().unwrap()),
            })
            .collect()
    }

    /// The same sine in every channel.
    fn sine(freq: f64, amp: f64, rate: u32, channels: usize, frames: usize) -> Vec<f64> {
        (0..frames * channels)
            .map(|i| amp * (TAU * freq * (i / channels) as f64 / rate as f64).sin())
            .collect()
    }

    fn noise(amp: f64, samples: usize) -> Vec<f64> {
        let mut seed = 1u32;
        (0..samples)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                amp * (seed as f64 / 2f64.powi(31) - 1.0)
            })
            .collect()
    }

    fn first_channel(samples: &[f64]) -> Vec<f64> {
        samples.iter().step_by(2).copied().collect()
    }

    /// Runs F64 stereo and returns the result.
    fn run(eq: &mut EqProcessor, input: &[f64]) -> Vec<f64> {
        let mut data = encode(F64, input);
        eq.process(&mut data, 1.0);
        decode(F64, &data)
    }

    #[track_caller]
    fn same(a: &[f64], b: &[f64], tolerance: f64) {
        assert_eq!(a.len(), b.len());
        for (i, (a, b)) in a.iter().zip(b).enumerate() {
            assert!((a - b).abs() <= tolerance, "sample {i}: {a} and {b}");
        }
    }

    #[test]
    fn formats() {
        let names = ["S16LE", "S24LE", "S24_32LE", "S32LE", "F32LE", "F64LE"];
        for ((name, format), bytes) in names.into_iter().zip(ALL).zip([2, 3, 4, 4, 4, 8]) {
            assert_eq!(SampleFormat::from_gst(name), Some(format));
            assert_eq!(format.bytes(), bytes);
        }
        assert_eq!(SampleFormat::from_gst("S8"), None);
    }

    #[test]
    fn active_means_some_band_has_gain() {
        let slot = EqSlot::new();
        assert!(!slot.is_active());
        for (gain, hold, active) in [
            (6.0, false, true),
            (6.0, true, true),
            (0.0, false, false),
            (0.0, true, false),
            (f64::NAN, false, false),
        ] {
            slot.set(EqTarget {
                bands: vec![peak(1000.0, gain, 1.0)],
                hold,
            });
            assert_eq!(slot.is_active(), active, "{gain} {hold}");
        }
    }

    #[test]
    fn off_or_flat_touches_nothing() {
        let random: Vec<u8> = noise(1.0, 4800)
            .iter()
            .map(|v| ((v + 1.0) * 128.0) as u8)
            .collect();
        for format in ALL {
            let mut bytes = random.clone();
            if matches!(format, F32 | F64) {
                let special = encode(format, &[f64::NAN, f64::INFINITY, f64::NEG_INFINITY]);
                bytes[..special.len()].copy_from_slice(&special);
            }
            for bands in [vec![], vec![peak(1000.0, 0.0, 1.0); 3]] {
                for hold in [false, true] {
                    let target = EqTarget {
                        bands: bands.clone(),
                        hold,
                    };
                    let (slot, mut eq) = start(target.clone(), format, 48_000, 2);
                    let mut data = bytes.clone();
                    assert!(!eq.process(&mut data, 0.5));
                    slot.set(on(&[]));
                    assert!(!eq.process(&mut data, 0.5));
                    slot.set(target);
                    assert!(!eq.process(&mut data, 0.5));
                    assert!(data == bytes, "{format:?}");
                }
            }
        }
    }

    #[test]
    fn no_format_touches_nothing() {
        let (_, mut eq) = start(taste([6.0; 5]), S16, 48_000, 2);
        let bytes = encode(S16, &noise(0.5, 200));
        for (format, rate, channels) in
            [(None, 48_000, 2), (Some(S16), 0, 2), (Some(S16), 48_000, 0)]
        {
            eq.set_format(format, rate, channels);
            let mut data = bytes.clone();
            assert!(!eq.process(&mut data, 1.0));
            assert!(data == bytes);
        }
    }

    #[test]
    fn returns_to_untouched_after_switching_off() {
        let (slot, mut eq) = start(taste([6.0; 5]), S16, 48_000, 2);
        let bytes = encode(S16, &noise(0.3, 9600));
        let mut data = bytes.clone();
        assert!(eq.process(&mut data, 1.0));
        assert!(data != bytes);
        slot.set(on(&[]));
        assert!(eq.process(&mut bytes.clone(), 1.0));
        let mut data = bytes.clone();
        assert!(!eq.process(&mut data, 1.0));
        assert!(data == bytes);
    }

    #[test]
    fn response_is_right() {
        let bands = [peak(1000.0, 6.0, 1.0)];
        for rate in [44_100, 96_000, 192_000] {
            let expected = 6.0 + level(&design(&bands, rate as f64), rate as f64).headroom_db;
            for format in [S16, S24, S24In32, S32, F32] {
                let (_, mut eq) = start(on(&bands), format, rate, 2);
                let input = sine(1000.0, 0.1, rate, 2, rate as usize / 2);
                let mut data = encode(format, &input);
                assert!(eq.process(&mut data, 1.0));
                let settled = rate as usize / 10;
                let output = first_channel(&decode(format, &data));
                let (mut re, mut im) = (0.0, 0.0);
                for (i, v) in output.iter().enumerate().skip(settled) {
                    let (sin, cos) = (TAU * 1000.0 * i as f64 / rate as f64).sin_cos();
                    re += v * cos;
                    im += v * sin;
                }
                let amp = 2.0 * f64::hypot(re, im) / (output.len() - settled) as f64;
                let change = 20.0 * (amp / 0.1).log10();
                assert!(
                    (change - expected).abs() < 0.05,
                    "{format:?} at {rate}: {change} dB, expected {expected}"
                );
            }
        }
    }

    #[test]
    fn chunk_size_does_not_matter() {
        let (a, b) = (
            taste([6.0, 0.0, -4.0, 0.0, 3.0]),
            taste([0.0, 5.0, 0.0, -2.0, 0.0]),
        );
        let changes = [
            (on(&[]), a.clone()),
            (a.clone(), b),
            (a.clone(), on(&[])),
            (a.clone(), EqTarget { hold: true, ..a }),
        ];
        for format in [S16, S24, F64] {
            let frame = 2 * format.bytes();
            let input = encode(format, &noise(0.5, 96_000));
            for (from, to) in &changes {
                let runs = [1, 37, 4096, 48_000].map(|frames| {
                    let (slot, mut eq) = start(from.clone(), format, 48_000, 2);
                    let mut data = input.clone();
                    let (first, rest) = data.split_at_mut(frame);
                    eq.process(first, 1.0);
                    slot.set(to.clone());
                    for block in rest.chunks_mut(frames * frame) {
                        eq.set_format(Some(format), 48_000, 2);
                        eq.process(block, 1.0);
                    }
                    data
                });
                assert!(runs.iter().all(|r| *r == runs[0]), "{format:?}");
                assert!(runs[0] != input);
            }
        }
    }

    #[test]
    fn mono_and_multichannel() {
        let target = taste([6.0, 0.0, 0.0, 0.0, 6.0]);
        for format in ALL {
            let mono = noise(0.3, 2400);
            let (_, mut eq) = start(target.clone(), format, 48_000, 1);
            let input = encode(format, &mono);
            let mut mono_out = input.clone();
            assert!(eq.process(&mut mono_out, 1.0));
            assert!(mono_out != input);

            let (_, mut eq) = start(target.clone(), format, 48_000, 6);
            let wide: Vec<f64> = mono.iter().flat_map(|&v| [v; 6]).collect();
            let input = encode(format, &wide);
            let mut data = input.clone();
            assert!(eq.process(&mut data, 1.0));
            let (before, after) = (decode(format, &input), decode(format, &data));
            let mono_out = decode(format, &mono_out);
            let dither = if format == S16 { 3.0 / 32_768.0 } else { 0.0 };
            for (i, (b, a)) in before.chunks(6).zip(after.chunks(6)).enumerate() {
                assert!((a[0] - mono_out[i]).abs() <= dither);
                assert!((a[1] - mono_out[i]).abs() <= dither);
                assert_eq!(a[2..], b[2..], "{format:?}");
            }

            let mut data = input.clone();
            eq.process(&mut data, 0.5);
            let half = decode(
                format,
                &encode(format, &before.iter().map(|v| v / 2.0).collect::<Vec<_>>()),
            );
            for (h, a) in half.chunks(6).zip(decode(format, &data).chunks(6)) {
                assert_eq!(a[2..], h[2..], "{format:?}");
            }
        }
    }

    #[test]
    fn a_partial_frame_is_left_alone() {
        let (_, mut eq) = start(taste([6.0; 5]), S16, 48_000, 2);
        let mut data = encode(S16, &[0.5; 9]);
        assert!(eq.process(&mut data, 0.5));
        assert_eq!(data[16..], encode(S16, &[0.5])[..]);
        assert!(!eq.process(&mut data[..3], 0.5));
    }

    #[test]
    fn volume_is_applied_once() {
        let target = on(&[peak(1000.0, 6.0, 1.0)]);
        let mut data = encode(S16, &noise(0.5, 48_000));
        let input = decode(S16, &data);
        let (_, mut eq) = start(target.clone(), S16, 48_000, 2);
        assert!(eq.process(&mut data, 0.5));
        let (_, mut eq) = start(target, F64, 48_000, 2);
        let reference: Vec<f64> = run(&mut eq, &input).iter().map(|v| v / 2.0).collect();
        same(&decode(S16, &data), &reference, 1.5 / 32_768.0 + 1e-12);
    }

    #[test]
    fn volume_zero_is_silent() {
        for input in [sine(1000.0, 0.5, 48_000, 2, 4800), vec![0.0; 9600]] {
            let (_, mut eq) = start(taste([6.0; 5]), S16, 48_000, 2);
            let mut data = encode(S16, &input);
            assert!(eq.process(&mut data, 0.0));
            assert!(data.iter().all(|b| *b == 0));
        }
    }

    #[test]
    fn clamping() {
        let square: Vec<f64> = (0..19_200)
            .map(|i| if i / 1600 % 2 == 0 { 1.0 } else { -1.0 })
            .collect();
        let target = taste([-10.0, 0.0, 0.0, 0.0, 0.0]);
        let (_, mut eq) = start(target.clone(), F64, 48_000, 2);
        let free = run(&mut eq, &square);
        assert!(free.iter().any(|v| *v > 1.3) && free.iter().any(|v| *v < -1.3));
        let clamped: Vec<f64> = free.iter().map(|v| v.clamp(-1.0, 1.0)).collect();

        for (format, bits) in [(S16, 16), (S24, 24), (S24In32, 24), (S32, 32)] {
            let (_, mut eq) = start(target.clone(), format, 48_000, 2);
            let mut data = encode(format, &square);
            eq.process(&mut data, 1.0);
            // Integers stop one step short of 1, so the input is not quite the same.
            let steps = 2f64.powi(1 - bits);
            same(&decode(format, &data), &clamped, 5.0 * steps);
        }
        for clamp in [false, true] {
            let slot = EqSlot::new();
            slot.set(target.clone());
            let mut eq = EqProcessor::new(slot, clamp);
            eq.set_format(Some(F32), 48_000, 2);
            let mut data = encode(F32, &square);
            eq.process(&mut data, 1.0);
            same(
                &decode(F32, &data),
                if clamp { &clamped } else { &free },
                1e-6,
            );
        }
    }

    #[test]
    fn s24in32_ignores_the_top_byte() {
        let (_, mut eq) = start(taste([6.0; 5]), S24In32, 48_000, 2);
        let mut clean = encode(S24In32, &noise(0.5, 2000));
        let mut dirty = clean.clone();
        for (i, b) in dirty.chunks_exact_mut(4).enumerate() {
            b[3] = i as u8;
        }
        eq.process(&mut clean, 1.0);
        eq.reset();
        eq.process(&mut dirty, 1.0);
        assert!(clean == dirty);
        for b in clean.chunks_exact(4) {
            assert_eq!(b[3], if b[2] >= 128 { 255 } else { 0 });
        }
    }

    /// RMS above 1 kHz, in dBFS, over the loudest 30 ms: 8th order Butterworth.
    fn click_dbfs(output: &[f64], rate: f64) -> f64 {
        let mut x = output.to_vec();
        for k in 0..4 {
            let (sin, cos) = (TAU * 1000.0 / rate).sin_cos();
            let alpha = sin * (TAU * (2 * k + 1) as f64 / 32.0).cos();
            let (mut s1, mut s2) = (0.0, 0.0);
            for v in &mut x {
                let b = (1.0 + cos) / 2.0 / (1.0 + alpha);
                let y = b * *v + s1;
                s1 = -2.0 * b * *v + 2.0 * cos / (1.0 + alpha) * y + s2;
                s2 = b * *v - (1.0 - alpha) / (1.0 + alpha) * y;
                *v = y;
            }
        }
        // The first 100 ms are the start of the sine, not the change.
        x[rate as usize / 10..]
            .windows((0.03 * rate) as usize)
            .step_by(100)
            .map(|w| w.iter().map(|v| v * v).sum::<f64>() / w.len() as f64)
            .fold(0.0, f64::max)
            .log10()
            * 10.0
    }

    #[test]
    fn no_click() {
        let preset = |sign: f64| {
            let bands: Vec<Band> = (0..10)
                .map(|i| {
                    let gain = sign * if i % 2 == 0 { 6.0 } else { -4.0 };
                    peak(31.25 * 2f64.powi(i), gain, 1.4)
                })
                .collect();
            on(&bands)
        };
        let deep = |gain| taste([gain, 0.0, 0.0, 0.0, 0.0]);
        let rate = 48_000;
        let input = sine(45.0, 0.5, rate, 2, 24_000);
        for (name, from, to) in [
            ("off to deep", on(&[]), deep(10.0)),
            ("deep to off", deep(10.0), on(&[])),
            ("half a step", deep(6.0), deep(6.5)),
            ("presets", preset(1.0), preset(-1.0)),
        ] {
            // Eight points of the sine.
            for at in (0..8).map(|i| 2 * (9600 + i * 133)) {
                let (slot, mut eq) = start(from.clone(), F64, rate, 2);
                let mut output = run(&mut eq, &input[..at]);
                slot.set(to.clone());
                output.extend(run(&mut eq, &input[at..]));
                let click = click_dbfs(&first_channel(&output), rate as f64);
                assert!(click < -65.0, "{name}: {click} dBFS");
            }
        }

        // The measurement does notice a hard switch.
        let mut hard = first_channel(&input);
        hard[9733..].iter_mut().for_each(|v| *v *= 0.7);
        assert!(click_dbfs(&hard, rate as f64) > -65.0);
    }

    #[test]
    fn a_change_during_a_fade_does_not_click() {
        let deep = |gain| taste([gain, 0.0, 0.0, 0.0, 0.0]);
        let input = sine(45.0, 0.5, 48_000, 2, 24_000);
        let (slot, mut eq) = start(on(&[]), F64, 48_000, 2);
        let mut output = Vec::new();
        for (i, block) in input.chunks(960).enumerate() {
            match i {
                20 => slot.set(deep(10.0)),
                22 => slot.set(deep(-10.0)),
                _ => {}
            }
            output.extend(run(&mut eq, block));
        }
        let click = click_dbfs(&first_channel(&output), 48_000.0);
        assert!(click < -65.0, "{click} dBFS");
    }

    #[test]
    fn dragging_a_dot_keeps_the_bass_steady() {
        const PERIOD: usize = 1600;
        const STEP: usize = 2400;
        const FADE: usize = 1440;
        let rate = 48_000.0;
        let bands = |i: usize| {
            let mut bands = vec![peak(30.0, 8.0, 6.0)];
            bands.extend(taste_bands(&[0.0, 0.0, 0.0, 0.0, i as f64 / 2.0]));
            bands
        };
        // What the target itself does to the tone.
        let gain = |i: usize| {
            let chain = design(&bands(i), rate);
            let db = response_db(&chain, 30.0, rate) + level(&chain, rate).headroom_db;
            10f64.powf(db / 20.0)
        };
        let settling = 60 * PERIOD;
        let input = sine(30.0, 0.25, 48_000, 2, settling + 21 * STEP);
        let (slot, mut eq) = start(on(&bands(0)), F64, 48_000, 2);
        run(&mut eq, &input[..2 * settling]);

        let mut level_only = Vec::new();
        for (i, block) in input[2 * settling..].chunks(2 * STEP).enumerate() {
            if i > 0 {
                slot.set(on(&bands(i)));
            }
            let (from, to) = (gain(i.saturating_sub(1)), gain(i));
            for (n, y) in run(&mut eq, block).chunks(2).enumerate() {
                assert_eq!(y[0], y[1]);
                level_only.push(y[0] / (from + (to - from) * (n as f64 / FADE as f64).min(1.0)));
            }
        }
        for (n, period) in level_only.chunks_exact(PERIOD).enumerate() {
            let power = period.iter().map(|v| v * v).sum::<f64>() / PERIOD as f64;
            let off = 10.0 * (2.0 * power).log10() - 20.0 * 0.25f64.log10();
            assert!(off.abs() < 0.1, "period {n}: {off} dB off");
        }
    }

    #[test]
    fn only_unchanged_leading_filters_keep_their_memory() {
        let voice = |gain| {
            let bands = [
                peak(30.0, 8.0, 6.0),
                peak(1000.0, gain, 1.0),
                peak(5000.0, 3.0, 1.0),
            ];
            Voice::new(&on(&bands), 48_000)
        };
        let mut old = voice(3.0);
        old.render([0.5, -0.25]);
        let mut new = voice(4.0);
        new.continue_from(&old);
        assert_ne!(old.memory[0], [[0.0; 2]; 2]);
        assert_eq!(new.memory, [old.memory[0], [[0.0; 2]; 2], [[0.0; 2]; 2]]);
    }

    #[test]
    fn rapid_changes_settle_on_the_last() {
        let input = noise(0.5, 2 * 48 * 700);
        let (slot, mut eq) = start(on(&[]), F64, 48_000, 2);
        let target = |i: usize| taste([i as f64 / 10.0, 0.0, -(i as f64) / 20.0, 0.0, 3.0]);
        let mut output = Vec::new();
        for (i, block) in input.chunks(96).enumerate() {
            if i < 100 {
                slot.set(target(i));
            }
            output.extend(run(&mut eq, block));
        }
        let (_, mut eq) = start(target(99), F64, 48_000, 2);
        let expected = run(&mut eq, &input);
        same(&output[96 * 600..], &expected[96 * 600..], 1e-9);
    }

    #[test]
    fn hold_plays_dry_at_matched_loudness() {
        let bands = taste_bands(&[8.0, 0.0, 0.0, 0.0, 4.0]);
        let gain = 10f64.powf(level(&design(&bands, 48_000.0), 48_000.0).loudness_db / 20.0);
        assert!(gain < 0.9);
        let (_, mut eq) = start(EqTarget { bands, hold: true }, F64, 48_000, 2);
        let input = noise(0.5, 4800);
        let expected: Vec<f64> = input.iter().map(|v| v * gain).collect();
        same(&run(&mut eq, &input), &expected, 1e-12);
    }

    #[test]
    fn releasing_hold_returns_to_the_settled_sound() {
        const FADE: usize = 1440;
        const PRESS: usize = 96_000;
        let bands = vec![peak(30.0, 8.0, 6.0)];
        let target = |hold| EqTarget {
            bands: bands.clone(),
            hold,
        };
        let input = sine(30.0, 0.25, 48_000, 2, 4 * 48_000);
        let expected = run(&mut start(target(false), F64, 48_000, 2).1, &input);
        let gain = 10f64.powf(level(&design(&bands, 48_000.0), 48_000.0).loudness_db / 20.0);
        let original: Vec<f64> = input.iter().map(|v| v * gain).collect();

        // Frames after the press at which the button is released, pressed, released and so on.
        for (changes, settled) in [
            (vec![48_000], 48_000 + FADE),
            (vec![480], 2 * FADE),
            (vec![48_000, 48_480, 48_960], 48_000 + FADE),
            (vec![480, 960, 2000], 2000 + FADE),
        ] {
            let (slot, mut eq) = start(target(false), F64, 48_000, 2);
            let mut output = run(&mut eq, &input[..2 * PRESS]);
            let mut hold = true;
            for at in changes.iter().map(|at| PRESS + at) {
                slot.set(target(hold));
                output.extend(run(&mut eq, &input[output.len()..2 * at]));
                hold = !hold;
            }
            assert!(!hold);
            slot.set(target(hold));
            output.extend(run(&mut eq, &input[output.len()..]));

            if changes[0] > FADE {
                let held = 2 * (PRESS + FADE)..2 * (PRESS + changes[0]);
                same(&output[held.clone()], &original[held], 1e-12);
            }
            let settled = 2 * (PRESS + settled);
            same(&output[settled..], &expected[settled..], 1e-9);
        }
    }

    #[test]
    fn a_held_lock_never_blocks() {
        let (a, b) = (taste([6.0; 5]), taste([-6.0; 5]));
        let input = noise(0.5, 256);
        let (slot, mut eq) = start(a.clone(), F64, 48_000, 2);
        let (_, mut only_a) = start(a, F64, 48_000, 2);
        assert_eq!(run(&mut eq, &input), run(&mut only_a, &input));
        slot.set(b);

        let (locked_tx, locked) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let holder = std::thread::spawn({
            let slot = slot.clone();
            move || {
                let _guard = slot.target.lock().unwrap();
                locked_tx.send(()).unwrap();
                let _ = released.recv_timeout(Duration::from_secs(5));
            }
        });
        locked.recv().unwrap();
        // The quickest of several, so that a busy computer doesn't fail the test.
        let mut quickest = Duration::MAX;
        for _ in 0..10 {
            let began = Instant::now();
            let output = run(&mut eq, &input);
            quickest = quickest.min(began.elapsed());
            assert_eq!(output, run(&mut only_a, &input));
        }
        assert!(!holder.is_finished());
        assert!(quickest < Duration::from_millis(5), "{quickest:?}");

        release.send(()).unwrap();
        holder.join().unwrap();
        assert_ne!(run(&mut eq, &input), run(&mut only_a, &input));
    }

    #[test]
    fn reset_clears_memory() {
        let (_, mut eq) = start(taste([6.0; 5]), F32, 48_000, 2);
        let mut impulse = vec![0.0; 200];
        impulse[..2].fill(1.0);
        let silence = vec![0u8; 800];
        eq.process(&mut encode(F32, &impulse), 1.0);
        let mut tail = silence.clone();
        eq.process(&mut tail, 1.0);
        assert!(tail != silence);
        eq.reset();
        let mut after = silence.clone();
        assert!(eq.process(&mut after, 1.0));
        assert!(after == silence);
    }

    #[test]
    fn reset_jumps_to_the_newest_target() {
        let input = noise(0.5, 4800);
        let (a, b) = (taste([6.0; 5]), taste([-6.0, 0.0, 2.0, 0.0, 0.0]));
        let expected = run(&mut start(b.clone(), F64, 48_000, 2).1, &input);

        let (slot, mut eq) = start(a.clone(), F64, 48_000, 2);
        run(&mut eq, &input);
        slot.set(b.clone());
        eq.reset();
        assert_eq!(run(&mut eq, &input), expected);

        // In the middle of a fade.
        slot.set(a);
        run(&mut eq, &input[..200]);
        slot.set(b);
        eq.reset();
        assert_eq!(run(&mut eq, &input), expected);
    }

    #[test]
    fn a_new_rate_gets_its_own_filters() {
        let input = noise(0.5, 4800);
        let target = taste([6.0, 0.0, 0.0, 0.0, 6.0]);
        let expected = run(&mut start(target.clone(), F64, 96_000, 2).1, &input);
        let (_, mut eq) = start(target, F64, 44_100, 2);
        run(&mut eq, &input);
        eq.set_format(Some(F64), 96_000, 2);
        assert_eq!(run(&mut eq, &input), expected);
    }

    #[test]
    fn idle_only_with_nothing_to_do() {
        let block = || encode(S16, &[0.1; 200]);
        let fade = || encode(S16, &[0.1; 2 * 1440]);
        let (slot, mut eq) = start(on(&[]), S16, 48_000, 2);
        assert!(!eq.is_idle(), "new format");
        eq.process(&mut block(), 1.0);
        assert!(eq.is_idle());

        eq.reset();
        assert!(!eq.is_idle(), "reset");
        eq.process(&mut block(), 1.0);
        assert!(eq.is_idle());
        eq.set_format(Some(S16), 48_000, 2);
        assert!(eq.is_idle(), "same format");
        eq.set_format(Some(S16), 44_100, 2);
        assert!(!eq.is_idle(), "other rate");
        eq.set_format(Some(S16), 48_000, 2);
        eq.process(&mut block(), 1.0);

        slot.set(on(&[peak(1000.0, 0.0, 1.0)]));
        assert!(!eq.is_idle(), "unseen revision");
        {
            let _guard = slot.target.lock().unwrap();
            assert!(!eq.is_idle());
            eq.process(&mut block(), 1.0);
            assert!(!eq.is_idle(), "still unseen");
        }
        eq.process(&mut block(), 1.0);
        assert!(eq.is_idle(), "flat");

        slot.set(taste([6.0; 5]));
        eq.process(&mut fade(), 1.0);
        assert!(eq.fade.is_none() && !eq.is_idle(), "playing");
        slot.set(on(&[]));
        eq.process(&mut block(), 1.0);
        assert!(!eq.is_idle(), "fading to off");
        eq.process(&mut fade(), 1.0);
        assert!(eq.is_idle(), "off again");

        slot.set(taste([6.0; 5]));
        eq.set_format(None, 48_000, 2);
        assert!(eq.is_idle(), "a format that is never processed");
    }

    #[test]
    fn skipping_idle_blocks_changes_nothing() {
        let (a, b) = (taste([6.0; 5]), taste([-3.0, 0.0, 2.0, 0.0, 0.0]));
        for format in [S16, F64] {
            let input = encode(format, &noise(0.5, 96_000));
            let play = |skip: bool| {
                let (slot, mut eq) = start(on(&[]), format, 48_000, 2);
                let (mut data, mut skipped) = (input.clone(), 0);
                for (i, block) in data.chunks_mut(2 * 500 * format.bytes()).enumerate() {
                    match i {
                        10 | 70 => slot.set(a.clone()),
                        30 => slot.set(b.clone()),
                        50 => slot.set(on(&[])),
                        _ => {}
                    }
                    if skip && eq.is_idle() {
                        skipped += 1;
                    } else {
                        eq.process(block, 1.0);
                    }
                }
                (data, skipped)
            };
            let (always, _) = play(false);
            let (skipping, skipped) = play(true);
            assert!(always == skipping, "{format:?}");
            // 9 before the first change and 17 between the 3 of the fade to off and the last one.
            assert_eq!(skipped, 26);
        }
    }

    #[test]
    fn invalid_targets_count_as_empty() {
        for bad in [
            peak(f64::NAN, 6.0, 1.0),
            peak(1000.0, f64::INFINITY, 1.0),
            peak(1000.0, 6.0, 0.0),
            peak(1000.0, 1e9, 1.0),
            peak(-1.0, 6.0, 1.0),
        ] {
            let target = on(&[peak(1000.0, 6.0, 1.0), bad]);
            for format in ALL {
                let (slot, mut eq) = start(target.clone(), format, 48_000, 2);
                let input = encode(format, &noise(0.5, 9600));
                let mut data = input.clone();
                assert!(!eq.process(&mut data, 1.0));
                assert!(data == input, "{bad:?}");

                // Coming from a working curve it fades to the original.
                slot.set(taste([6.0; 5]));
                eq.process(&mut data, 1.0);
                slot.set(target.clone());
                let mut data = input.clone();
                assert!(eq.process(&mut data, 1.0));
                assert!(decode(format, &data).iter().all(|v| v.abs() <= 1.5));
                assert!(!eq.process(&mut data, 1.0));
            }
        }
    }

    #[test]
    fn broken_float_samples_do_not_stick() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            for format in [F32, F64] {
                let (_, mut eq) = start(taste([6.0; 5]), format, 48_000, 2);
                let mut data = encode(format, &[bad, bad, 0.1, 0.1]);
                eq.process(&mut data, 1.0);
                assert!(decode(format, &data).iter().all(|v| v.is_finite()));
            }
        }
    }

    // Subnormal numbers are many times slower to calculate with.
    #[test]
    fn silence_ends_in_zeros() {
        let (_, mut eq) = start(on(&[peak(1000.0, 6.0, 1.0)]), F64, 48_000, 2);
        run(&mut eq, &noise(0.5, 200));
        run(&mut eq, &vec![0.0; 20_000]);
        assert_eq!(eq.voice.memory, [[[0.0; 2]; 2]]);
    }

    #[test]
    #[ignore = "needs an optimized build"]
    fn throughput() {
        // Time on the CPU, whatever else the computer is doing.
        let cpu_ns = || -> u64 {
            let stat = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap();
            stat.split(' ').next().unwrap().parse().unwrap()
        };
        let bands: Vec<Band> = (0..37)
            .map(|i| {
                peak(
                    30.0 * 1.18f64.powi(i),
                    if i % 2 == 0 { 4.0 } else { -4.0 },
                    2.0,
                )
            })
            .collect();
        let (_, mut eq) = start(on(&bands), S32, 192_000, 2);
        let second = encode(S32, &sine(1000.0, 0.4, 192_000, 2, 192_000));
        let mut used = 0;
        for _ in 0..10 {
            let mut data = second.clone();
            let began = cpu_ns();
            for block in data.chunks_mut(8 * 4096) {
                eq.process(block, 0.5);
            }
            used += cpu_ns() - began;
        }
        println!("10 s of audio in {} ms", used / 1_000_000);
        assert!(used < 1_000_000_000);
    }

    /// The end of a normal-mode pipeline.
    struct Chain {
        pipeline: gst::Pipeline,
        src: gst_app::AppSrc,
        sink: gst_app::AppSink,
        caps_events: Arc<AtomicU64>,
        pushed: Vec<(gst::Buffer, Vec<u8>)>,
    }

    impl Chain {
        /// With only the probe, if there is a slot.
        fn new(slot: Option<&Arc<EqSlot>>, format: &str, rate: i32) -> Self {
            Self::wired(format, rate, |pipeline| {
                if let Some(slot) = slot {
                    let resample = pipeline.by_name("resample").unwrap();
                    attach_eq_probe(&resample.static_pad("src").unwrap(), Arc::clone(slot));
                }
            })
        }

        /// As SONE builds it, for a sink that takes only these formats.
        fn built(slot: &Arc<EqSlot>, format: &str, sink_formats: &[&str]) -> Self {
            Self::wired(format, 48_000, |pipeline| {
                let get = |name: &str| pipeline.by_name(name).unwrap();
                let sink = get("sink");
                let caps = gst::Caps::builder("audio/x-raw")
                    .field("format", gst::List::new(sink_formats))
                    .build();
                sink.set_property("caps", caps);
                let volumes_and_sink = [&get("norm"), &get("user"), &sink];
                add_normal_eq(pipeline, &get("resample"), volumes_and_sink, slot.clone()).unwrap();
            })
        }

        fn wired(format: &str, rate: i32, wire: impl FnOnce(&gst::Pipeline)) -> Self {
            gst::init().unwrap();
            let pipeline = gst::parse::launch(
                "appsrc name=src format=time ! audioconvert ! audioresample name=resample \
                 ! volume name=norm ! volume name=user ! appsink name=sink sync=false",
            )
            .unwrap()
            .downcast::<gst::Pipeline>()
            .unwrap();
            let get = |name: &str| pipeline.by_name(name).unwrap();
            wire(&pipeline);
            let src = get("src").downcast::<gst_app::AppSrc>().unwrap();
            let sink = get("sink").downcast::<gst_app::AppSink>().unwrap();
            let caps_events = Arc::new(AtomicU64::new(0));
            let count = Arc::clone(&caps_events);
            sink.static_pad("sink").unwrap().add_probe(
                gst::PadProbeType::EVENT_DOWNSTREAM,
                move |_, info| {
                    if info
                        .event()
                        .is_some_and(|e| e.type_() == gst::EventType::Caps)
                    {
                        count.fetch_add(1, Ordering::SeqCst);
                    }
                    gst::PadProbeReturn::Ok
                },
            );
            let chain = Self {
                pipeline,
                src,
                sink,
                caps_events,
                pushed: Vec::new(),
            };
            chain.set_caps(format, rate);
            chain.pipeline.set_state(gst::State::Playing).unwrap();
            chain
        }

        /// What goes into the element.
        fn format_at(&self, element: &str) -> String {
            let pad = self.pipeline.by_name(element).unwrap().static_pad("sink");
            let caps = pad.unwrap().current_caps().unwrap();
            caps.structure(0).unwrap().get("format").unwrap()
        }

        fn set_caps(&self, format: &str, rate: i32) {
            self.src.set_caps(Some(
                &gst::Caps::builder("audio/x-raw")
                    .field("format", format)
                    .field("rate", rate)
                    .field("channels", 2)
                    .field("layout", "interleaved")
                    .build(),
            ));
        }

        /// Sends one buffer of 10 ms through. Keeps a reference to it, so it isn't writable.
        fn pass_buffer(&mut self, mut buffer: gst::Buffer) -> gst::Sample {
            let time = gst::ClockTime::from_mseconds(10 * self.pushed.len() as u64);
            let b = buffer.make_mut();
            b.set_pts(time);
            b.set_duration(gst::ClockTime::from_mseconds(10));
            let bytes = buffer.map_readable().unwrap().to_vec();
            self.pushed.push((buffer.clone(), bytes));
            self.src.push_buffer(buffer).unwrap();
            self.sink
                .try_pull_sample(gst::ClockTime::from_seconds(10))
                .expect("every buffer arrives")
        }

        fn pass(&mut self, data: &[u8]) -> Vec<u8> {
            bytes_of(&self.pass_buffer(gst::Buffer::from_slice(data.to_vec())))
        }
    }

    impl Drop for Chain {
        fn drop(&mut self) {
            self.pipeline.set_state(gst::State::Null).unwrap();
            for (i, (buffer, bytes)) in self.pushed.iter().enumerate() {
                let same = buffer.map_readable().unwrap().as_slice() == &bytes[..];
                assert!(same || std::thread::panicking(), "buffer {i} is not ours");
            }
        }
    }

    fn bytes_of(sample: &gst::Sample) -> Vec<u8> {
        sample.buffer().unwrap().map_readable().unwrap().to_vec()
    }

    /// 10 ms blocks of stereo noise at 48 kHz.
    fn blocks(format: SampleFormat, count: usize) -> Vec<Vec<u8>> {
        let data = encode(format, &noise(0.3, 960 * count));
        data.chunks(data.len() / count)
            .map(<[u8]>::to_vec)
            .collect()
    }

    #[test]
    fn idle_probe_is_transparent() {
        let flat = on(&[peak(1000.0, 0.0, 1.0)]);
        for (name, format) in [("S16LE", S16), ("S32LE", S32)] {
            for target in [EqTarget::default(), flat.clone()] {
                let slot = EqSlot::new();
                slot.set(target);
                let mut with = Chain::new(Some(&slot), name, 48_000);
                let mut without = Chain::new(None, name, 48_000);
                for (i, block) in blocks(format, 10).into_iter().enumerate() {
                    let mut gap = gst::Buffer::from_slice(block.clone());
                    gap.make_mut().set_flags(gst::BufferFlags::GAP);
                    let a = with.pass_buffer(gap.copy());
                    let b = without.pass_buffer(gap);
                    assert!(bytes_of(&a) == block && bytes_of(&b) == block);
                    assert_eq!(a.caps(), b.caps());
                    let (a, b) = (a.buffer().unwrap(), b.buffer().unwrap());
                    // Set when a copy gets new memory.
                    let copied = gst::BufferFlags::TAG_MEMORY;
                    assert_eq!(a.flags() - copied, b.flags() - copied);
                    assert_eq!((a.pts(), a.duration()), (b.pts(), b.duration()));
                    let sent = with.pushed[i].0.as_ptr();
                    // appsrc marks the first buffer as discontinuous, which copies it.
                    assert!(i == 0 || a.as_ptr() == sent, "buffer {i} was copied");
                }
            }
        }
    }

    #[test]
    fn probe_equalizes_and_keeps_caps() {
        for (name, format) in [("S16LE", S16), ("S32LE", S32), ("F32LE", F32)] {
            let slot = EqSlot::new();
            let mut with = Chain::new(Some(&slot), name, 48_000);
            let mut without = Chain::new(None, name, 48_000);
            for (i, block) in blocks(format, 20).into_iter().enumerate() {
                match i {
                    5 => slot.set(taste([6.0; 5])),
                    12 => slot.set(EqTarget::default()),
                    _ => {}
                }
                // Three buffers for the fade to off.
                let equalized = (5..15).contains(&i);
                let mut gap = gst::Buffer::from_slice(block);
                gap.make_mut().set_flags(gst::BufferFlags::GAP);
                let a = with.pass_buffer(gap.copy());
                let b = without.pass_buffer(gap);
                let changed = bytes_of(&a) != bytes_of(&b);
                assert_eq!(changed, equalized, "{name} buffer {i}");
                assert_eq!(a.caps(), b.caps());
                let (a, b) = (a.buffer().unwrap(), b.buffer().unwrap());
                // Volume elements don't touch a buffer that says it is silent.
                assert_eq!(a.flags().contains(gst::BufferFlags::GAP), !equalized);
                assert_eq!(a.size(), b.size());
                assert_eq!((a.pts(), a.duration()), (b.pts(), b.duration()));
            }
            assert_eq!(with.caps_events.load(Ordering::SeqCst), 1);
            assert_eq!(without.caps_events.load(Ordering::SeqCst), 1);
        }
    }

    #[test]
    fn probe_resets_on_flush_and_new_caps() {
        let slot = EqSlot::new();
        slot.set(taste([6.0; 5]));
        let blocks = blocks(F32, 10);
        let (before, after) = blocks.split_at(5);
        let play = |c: &mut Chain, b: &[Vec<u8>]| b.iter().map(|b| c.pass(b)).collect::<Vec<_>>();
        let fresh = |rate| play(&mut Chain::new(Some(&slot), "F32LE", rate), after);

        let mut chain = Chain::new(Some(&slot), "F32LE", 48_000);
        play(&mut chain, before);
        assert!(play(&mut chain, after) != fresh(48_000));

        assert!(chain.src.send_event(gst::event::FlushStart::new()));
        assert!(chain.src.send_event(gst::event::FlushStop::new(true)));
        assert!(play(&mut chain, after) == fresh(48_000));

        chain.set_caps("F32LE", 44_100);
        assert!(play(&mut chain, after) == fresh(44_100));
    }

    #[test]
    fn probe_leaves_unknown_formats_alone() {
        let slot = EqSlot::new();
        slot.set(taste([6.0; 5]));
        let mut chain = Chain::new(Some(&slot), "S8", 48_000);
        for (i, block) in blocks(S16, 5).into_iter().enumerate() {
            let sample = chain.pass_buffer(gst::Buffer::from_slice(block.clone()));
            assert!(bytes_of(&sample) == block);
            let sent = chain.pushed.last().unwrap().0.as_ptr();
            assert!(i == 0 || sample.buffer().unwrap().as_ptr() == sent);
        }
    }

    #[test]
    fn probe_copes_with_odd_buffers() {
        let slot = EqSlot::new();
        slot.set(taste([6.0; 5]));
        let mut whole = Chain::new(Some(&slot), "F32LE", 48_000);
        let mut odd = Chain::new(Some(&slot), "F32LE", 48_000);
        for block in blocks(F32, 5) {
            let expected = whole.pass(&block);
            assert!(expected != block);

            // Two memories, split inside a sample.
            let mut parts = gst::Buffer::new();
            for part in [&block[..1001], &block[1001..]] {
                let memory = gst::Memory::from_slice(part.to_vec());
                parts.make_mut().append_memory(memory);
            }
            assert!(bytes_of(&odd.pass_buffer(parts)) == expected);

            assert!(odd.pass(&[]).is_empty());
            assert!(odd.pass(&[1, 2, 3]) == [1, 2, 3]);
        }
        let mut block = blocks(F32, 1).remove(0);
        let expected = whole.pass(&block);
        block.extend([1, 2, 3]);
        let output = odd.pass(&block);
        assert!(output[..expected.len()] == expected && output[expected.len()..] == [1, 2, 3]);
    }

    #[test]
    fn float_only_when_active() {
        gst::init().unwrap();
        assert!(normal_eq_caps(false).is_none());
        let caps = normal_eq_caps(true).unwrap();
        assert_eq!(caps.to_string(), "audio/x-raw, format=(string)F32LE");
    }

    #[test]
    fn plays_on_a_sink_without_float() {
        for (name, format) in [("S16LE", S16), ("S32LE", S32)] {
            let slot = EqSlot::new();
            slot.set(taste([6.0; 5]));
            let mut chain = Chain::built(&slot, name, &["S16LE"]);
            for block in blocks(format, 5) {
                let output = chain.pass(&block);
                assert_eq!(output.len() / 2, block.len() / format.bytes());
                assert!(output != block);
            }
            assert_eq!(chain.format_at("norm"), "F32LE");
            assert_eq!(chain.format_at("user"), "F32LE");
            assert_eq!(chain.format_at("sink"), "S16LE");
            assert_eq!(chain.caps_events.load(Ordering::SeqCst), 1);
        }
    }

    /// Converting changes a few bits too, so this looks at the level.
    #[test]
    fn what_is_built_is_equalized() {
        let quieter = taste([-12.0; 5]);
        let peak = |data: &[u8]| {
            let samples = decode(S16, data);
            samples
                .into_iter()
                .fold(0.0, |max: f64, v| max.max(v.abs()))
        };
        for is_on_before in [true, false] {
            let slot = EqSlot::new();
            if is_on_before {
                slot.set(quieter.clone());
            }
            let mut chain = Chain::built(&slot, "S16LE", &["S16LE"]);
            slot.set(quieter.clone());
            let mut ratio = 0.0;
            for block in blocks(S16, 10) {
                ratio = peak(&chain.pass(&block)) / peak(&block);
            }
            assert!((0.15..0.45).contains(&ratio), "{is_on_before}: {ratio}");
        }
    }

    #[test]
    fn a_sink_with_float_gets_float() {
        let slot = EqSlot::new();
        slot.set(taste([6.0; 5]));
        let mut chain = Chain::built(&slot, "S16LE", &["S16LE", "F32LE"]);
        for (i, block) in blocks(S16, 10).into_iter().enumerate() {
            if i == 5 {
                slot.set(EqTarget::default());
            }
            assert_eq!(chain.pass(&block).len(), 2 * block.len());
        }
        for element in ["norm", "user", "sink"] {
            assert_eq!(chain.format_at(element), "F32LE");
        }
        assert_eq!(chain.caps_events.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn built_while_off_adds_nothing() {
        let slot = EqSlot::new();
        let mut chain = Chain::built(&slot, "S16LE", &["S16LE", "F32LE"]);
        assert_eq!(chain.pipeline.children().len(), 6);
        for block in blocks(S16, 5) {
            assert!(chain.pass(&block) == block);
        }
        for element in ["norm", "user", "sink"] {
            assert_eq!(chain.format_at(element), "S16LE");
        }
    }
}
