//! A simulated DAC: its own formats and rates, a ring buffer that plays in real
//! time, and a log of everything it was given or made to throw away.
//!
//! Like many real ones it cannot pause, unless a test lets it.

use crate::audio::{rate_unsupported, PcmFormat};
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

static DACS: Mutex<BTreeMap<String, Arc<SimDac>>> = Mutex::new(BTreeMap::new());

/// How often a write that found the ring full looks again.
const FULL_POLL: Duration = Duration::from_millis(5);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub struct SimDac {
    formats: Vec<&'static str>,
    rates: Vec<u32>,
    pauses: AtomicBool,
    failing_opens: AtomicU32,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    open: bool,
    /// False between a `drop()` and the next `prepare()`.
    prepared: bool,
    /// None until the first open is configured.
    ring: Option<Ring>,
    log: Vec<Wrote>,
    written: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Wrote {
    Open {
        format: String,
        rate: u32,
        channels: u32,
    },
    /// Bytes accepted by a write, in order.
    Bytes(Vec<u8>),
    /// Bytes accepted earlier that a `drop()` or closing the device threw away
    /// before they were played.
    Dropped(Vec<u8>),
    /// A write found that everything before it had been played: a gap was
    /// heard. On hardware, an underrun.
    RanDry,
}

impl SimDac {
    pub fn register(key: &str, formats: &[&'static str], rates: &[u32]) -> Arc<SimDac> {
        let dac = Arc::new(SimDac {
            formats: formats.to_vec(),
            rates: rates.to_vec(),
            pauses: AtomicBool::new(false),
            failing_opens: AtomicU32::new(0),
            state: Mutex::default(),
        });
        lock(&DACS).insert(key.to_string(), Arc::clone(&dac));
        dac
    }

    /// Makes it a DAC with hardware pause.
    pub fn let_it_pause(&self) {
        self.pauses.store(true, Ordering::Relaxed);
    }

    /// The next `n` opens fail, as on a device that went wrong.
    pub fn fail_opens(&self, n: u32) {
        self.failing_opens.store(n, Ordering::Relaxed);
    }

    /// Bytes accepted and not played yet.
    pub fn unplayed(&self) -> usize {
        lock(&self.state).ring.as_mut().map_or(0, |ring| {
            ring.advance();
            ring.waiting.len()
        })
    }

    pub fn log(&self) -> Vec<Wrote> {
        lock(&self.state).log.clone()
    }

    /// Bytes accepted so far, over all opens.
    pub fn written_len(&self) -> usize {
        lock(&self.state).written
    }
}

/// Accepted audio that has not been played yet.
struct Ring {
    frame_bytes: usize,
    rate: u32,
    capacity: usize,
    waiting: VecDeque<u8>,
    /// When it last started playing, and the frames played since. None while
    /// it is dry.
    playing: Option<(Instant, u64)>,
    /// It played its last and has been given nothing since.
    ran_dry: bool,
    /// Paused: it plays nothing until it is resumed or dropped.
    frozen: bool,
}

impl Ring {
    /// Takes out what has been played by now.
    fn advance(&mut self) {
        let Some((since, played)) = &mut self.playing else {
            return;
        };
        let due = (since.elapsed().as_nanos() * u128::from(self.rate) / 1_000_000_000) as u64;
        let bytes = (due - *played) as usize * self.frame_bytes;
        if bytes >= self.waiting.len() {
            self.waiting.clear();
            self.playing = None;
            self.ran_dry = true;
        } else {
            self.waiting.drain(..bytes);
            *played = due;
        }
    }

    /// Takes as much of `buf` as there is room for; returns the bytes taken.
    fn accept(&mut self, buf: &[u8]) -> usize {
        self.advance();
        let taken = buf.len().min(self.capacity - self.waiting.len());
        if taken > 0 {
            self.waiting.extend(&buf[..taken]);
            if !self.frozen {
                self.playing.get_or_insert_with(|| (Instant::now(), 0));
            }
        }
        taken
    }
}

/// A simulated DAC held open. Dropping it closes the device.
pub(super) struct Attached(Arc<SimDac>);

impl Attached {
    pub(super) fn to(key: &str) -> alsa::Result<Self> {
        let dac = lock(&DACS)
            .get(key)
            .cloned()
            .ok_or_else(|| alsa::Error::new("sim_open", libc::ENODEV))?;
        let one_less = |n: u32| n.checked_sub(1);
        let failing = &dac.failing_opens;
        if failing
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, one_less)
            .is_ok()
        {
            return Err(alsa::Error::new("sim_open", libc::EIO));
        }
        if std::mem::replace(&mut lock(&dac.state).open, true) {
            return Err(alsa::Error::new("sim_open", libc::EBUSY));
        }
        Ok(Attached(dac))
    }

    pub(super) fn limit_formats(&self, mut probed: Vec<&'static str>) -> Vec<&'static str> {
        probed.retain(|f| self.0.formats.contains(f));
        probed
    }

    pub(super) fn limit_rates(&self, mut probed: Vec<u32>) -> Vec<u32> {
        probed.retain(|r| self.0.rates.contains(r));
        probed
    }

    pub(super) fn accepts(&self, hz: u32, bit_perfect: bool) -> Result<(), String> {
        if self.0.rates.contains(&hz) {
            Ok(())
        } else if bit_perfect {
            Err(rate_unsupported(hz))
        } else {
            Err(format!("set_rate({hz}): not supported"))
        }
    }

    pub(super) fn configured(&self, fmt: &PcmFormat, buffer_frames: usize) {
        let frame_bytes = (fmt.channels * fmt.bytes_per_sample) as usize;
        let mut state = lock(&self.0.state);
        state.log.push(Wrote::Open {
            format: fmt.gst_format.clone(),
            rate: fmt.sample_rate,
            channels: fmt.channels,
        });
        state.prepared = true;
        state.ring = Some(Ring {
            frame_bytes,
            rate: fmt.sample_rate,
            capacity: buffer_frames * frame_bytes,
            waiting: VecDeque::new(),
            playing: None,
            ran_dry: false,
            frozen: false,
        });
    }

    pub(super) fn prepare(&self) {
        let mut state = lock(&self.0.state);
        state.prepared = true;
        if let Some(ring) = &mut state.ring {
            ring.advance();
            ring.ran_dry = false;
        }
    }

    /// Blocks until all whole frames of `buf` are in the ring, as a blocking
    /// `writei` does. Returns the frames written.
    pub(super) fn write(&self, buf: &[u8]) -> alsa::Result<usize> {
        let mut entry = None;
        let mut offset = 0;
        loop {
            {
                let mut state = lock(&self.0.state);
                let State {
                    prepared,
                    ring,
                    log,
                    written,
                    ..
                } = &mut *state;
                let ring = ring.as_mut().expect("written to before it was configured");
                if !*prepared {
                    return Err(alsa::Error::new("sim_writei", libc::EBADFD));
                }
                let buf = &buf[..buf.len() - buf.len() % ring.frame_bytes];
                let taken = &buf[offset..][..ring.accept(&buf[offset..])];
                if !taken.is_empty() {
                    if std::mem::take(&mut ring.ran_dry) {
                        log.push(Wrote::RanDry);
                        entry = None;
                    }
                    let at = *entry.get_or_insert_with(|| {
                        log.push(Wrote::Bytes(Vec::with_capacity(buf.len())));
                        log.len() - 1
                    });
                    if let Wrote::Bytes(bytes) = &mut log[at] {
                        bytes.extend_from_slice(taken);
                    }
                    *written += taken.len();
                    offset += taken.len();
                }
                if offset == buf.len() {
                    return Ok(offset / ring.frame_bytes);
                }
            }
            std::thread::sleep(FULL_POLL);
        }
    }

    pub(super) fn is_running(&self) -> bool {
        lock(&self.0.state).ring.as_mut().is_some_and(|ring| {
            ring.advance();
            ring.playing.is_some()
        })
    }

    pub(super) fn can_pause(&self) -> bool {
        self.0.pauses.load(Ordering::Relaxed) && self.is_running()
    }

    /// As on hardware, only what plays can be paused and only what is paused
    /// can be resumed.
    pub(super) fn pause(&self, pause: bool) -> alsa::Result<()> {
        let mut state = lock(&self.0.state);
        let ring = state
            .ring
            .as_mut()
            .expect("paused before it was configured");
        ring.advance();
        let possible = if pause {
            ring.playing.is_some()
        } else {
            ring.frozen
        };
        if !possible {
            return Err(alsa::Error::new("sim_pause", libc::EBADFD));
        }
        ring.frozen = pause;
        ring.playing = (!pause).then(|| (Instant::now(), 0));
        Ok(())
    }

    /// Frames accepted and not played yet.
    pub(super) fn delay(&self) -> alsa::pcm::Frames {
        lock(&self.0.state).ring.as_mut().map_or(0, |ring| {
            ring.advance();
            (ring.waiting.len() / ring.frame_bytes) as alsa::pcm::Frames
        })
    }

    /// Throws away what has not been played yet, and takes no more until it
    /// is prepared again.
    pub(super) fn cut(&self) {
        let mut state = lock(&self.0.state);
        state.prepared = false;
        let Some(ring) = state.ring.as_mut() else {
            return;
        };
        ring.advance();
        ring.playing = None;
        ring.frozen = false;
        let lost = Vec::from(std::mem::take(&mut ring.waiting));
        if !lost.is_empty() {
            state.log.push(Wrote::Dropped(lost));
        }
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        self.cut();
        lock(&self.0.state).open = false;
    }
}
