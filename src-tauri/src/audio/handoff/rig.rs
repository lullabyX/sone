//! Runs the exclusive writer, or the whole player, on a simulated DAC with no
//! app around it.

use super::{Deck, DeckShared};
use crate::audio::dac::sim::{SimDac, Wrote};
use crate::audio::{
    build_appsink_pipeline, shutdown_writer, spawn_alsa_writer, AudioChunk, AudioCommand,
    AudioPlayer, EventSink, PcmFormat, WriterCommand,
};
use crate::eq::engine::EqSlot;
use crate::eq::hub::{Equalizer, Modes};
use crate::eq::output::exclusive_output;
use crate::eq::store::EqStore;
use crate::signal_path::SignalPathTracker;
use gstreamer as gst;
use gstreamer::prelude::*;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How long a rig waits for something that should happen.
const PATIENCE: Duration = Duration::from_secs(10);

/// Held by every rig. The simulated DAC plays in real time, which tests running
/// side by side would disturb, and every player start resets the process-wide
/// rank of the curl source. One rig per thread at a time, a second one waits
/// for the first forever; a test on a bare `Dac` takes this lock itself.
pub fn one_rig_at_a_time() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Registers a simulated DAC and returns the device name that opens it. Never
/// a bare number: `device_reserve` would take `sim:3` for sound card 3.
pub fn sim_device(formats: &[&'static str], rates: &[u32]) -> (String, Arc<SimDac>) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let key = format!("rig-{}", NEXT.fetch_add(1, Ordering::Relaxed));
    let dac = SimDac::register(&key, formats, rates);
    (format!("sim:{key}"), dac)
}

pub struct Clip {
    /// The WAV's sample bytes.
    pub pcm: Vec<u8>,
    file: tempfile::NamedTempFile,
}

/// A stereo WAV of noise that uses every bit of its depth and has no all-zero
/// frame.
pub fn clip(bits: u16, rate: u32, millis: u32, seed: u32) -> Clip {
    let frame = 2 * bits as usize / 8;
    let frames = (u64::from(rate) * u64::from(millis) / 1000) as usize;
    // Splitmix64: neighbouring seeds give unrelated noise.
    let mut state = u64::from(seed);
    let mut pcm = Vec::with_capacity(frames * frame);
    for _ in 0..frames {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        let mut bytes = z.to_le_bytes();
        if bytes[..frame].iter().all(|b| *b == 0) {
            bytes[0] = 1;
        }
        pcm.extend_from_slice(&bytes[..frame]);
    }
    clip_of(bits, rate, pcm)
}

/// A stereo WAV holding exactly these sample bytes.
pub fn clip_of(bits: u16, rate: u32, pcm: Vec<u8>) -> Clip {
    wav(1, bits, rate, pcm)
}

/// A stereo WAV of 32-bit float noise: it decodes to F32LE, as AAC does.
pub fn clip_float(rate: u32, millis: u32, seed: u32) -> Clip {
    let noise = clip(32, rate, millis, seed).pcm;
    let pcm = noise.chunks(4).flat_map(|s| {
        let s = i32::from_le_bytes([s[0], s[1], s[2], s[3]]);
        (s as f32 / 2.0_f32.powi(32)).to_le_bytes()
    });
    wav(3, 32, rate, pcm.collect())
}

/// A WAV with this many channels holding exactly these sample bytes: the
/// shapes only a file of the user's own has.
pub fn clip_shaped(channels: u16, bits: u16, rate: u32, pcm: Vec<u8>) -> Clip {
    wav_of(1, channels, bits, rate, pcm)
}

/// `encoding` is the WAV format tag: 1 is integer PCM, 3 is float.
fn wav(encoding: u16, bits: u16, rate: u32, pcm: Vec<u8>) -> Clip {
    wav_of(encoding, 2, bits, rate, pcm)
}

fn wav_of(encoding: u16, channels: u16, bits: u16, rate: u32, pcm: Vec<u8>) -> Clip {
    let frame = channels * bits / 8;
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&encoding.to_le_bytes());
    wav.extend_from_slice(&channels.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * u32::from(frame)).to_le_bytes());
    wav.extend_from_slice(&frame.to_le_bytes());
    wav.extend_from_slice(&bits.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(&pcm);
    let file = tempfile::NamedTempFile::new().expect("temp dir is writable");
    std::fs::write(file.path(), wav).expect("write wav");
    Clip { pcm, file }
}

impl Clip {
    pub fn uri(&self) -> String {
        format!("file://{}", self.file.path().display())
    }

    /// The same WAV as a URI that is not a file's.
    pub fn data_uri(&self) -> String {
        use base64::Engine;
        let wav = std::fs::read(self.file.path()).expect("read wav");
        let encoded = base64::engine::general_purpose::STANDARD.encode(wav);
        format!("data:audio/x-wav;base64,{encoded}")
    }
}

/// Every `Bytes` entry joined, in order.
pub fn written(log: &[Wrote]) -> Vec<u8> {
    log.iter()
        .filter_map(|w| match w {
            Wrote::Bytes(bytes) => Some(bytes.as_slice()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .concat()
}

/// Position of `needle` in `hay`, if it is there in one piece.
pub fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// What the audio threads emitted.
#[derive(Default)]
struct Events {
    seen: Mutex<Seen>,
    arrived: Condvar,
}

#[derive(Default)]
struct Seen {
    all: Vec<(String, Value, usize)>,
    /// Per name, how many `wait` has returned.
    returned: HashMap<String, usize>,
}

impl Events {
    fn lock(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn sink(self: &Arc<Self>, dac: &Arc<SimDac>) -> EventSink {
        let (events, dac) = (Arc::clone(self), Arc::clone(dac));
        EventSink(Arc::new(move |event, payload| {
            let accepted = dac.written_len();
            events
                .lock()
                .all
                .push((event.to_string(), payload, accepted));
            events.arrived.notify_all();
        }))
    }

    fn wait(&self, event: &str) -> Value {
        let deadline = Instant::now() + PATIENCE;
        let mut seen = self.lock();
        loop {
            let nth = seen.returned.get(event).copied().unwrap_or(0);
            let next = seen.all.iter().filter(|(name, ..)| name == event).nth(nth);
            if let Some((_, payload, _)) = next {
                let payload = payload.clone();
                seen.returned.insert(event.to_string(), nth + 1);
                return payload;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                !left.is_zero(),
                "no `{event}` within {PATIENCE:?}; seen: {:?}",
                seen.all
            );
            seen = self
                .arrived
                .wait_timeout(seen, left)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }

    /// Whether one of that name came that `wait` has not returned.
    fn unseen(&self, event: &str) -> bool {
        let returned = self.lock().returned.get(event).copied().unwrap_or(0);
        self.count(event) > returned
    }

    fn count(&self, event: &str) -> usize {
        let seen = self.lock();
        seen.all.iter().filter(|(name, ..)| name == event).count()
    }

    fn all(&self) -> Vec<(String, Value, usize)> {
        self.lock().all.clone()
    }
}

/// The card ALSA's null device reports, which a simulated DAC is opened on.
const NULL_CARD: u32 = u32::MAX;

/// A whole player in exclusive mode on its own simulated DAC, gapless on.
pub struct Rig {
    pub player: AudioPlayer,
    equalizer: Arc<Equalizer>,
    eq_dir: tempfile::TempDir,
    device: String,
    pub dac: Arc<SimDac>,
    pub path: Arc<SignalPathTracker>,
    events: Arc<Events>,
    _turn: MutexGuard<'static, ()>,
}

impl Rig {
    pub fn new(formats: &[&'static str], rates: &[u32]) -> Rig {
        let turn = one_rig_at_a_time();
        let (device, dac) = sim_device(formats, rates);
        let events = Arc::new(Events::default());
        let path = Arc::new(SignalPathTracker::detached());
        let eq_dir = tempfile::tempdir().unwrap();
        // A USB DAC the equalizer can tell from others.
        let usb = eq_dir.path().join(format!("sys/class/sound/card{NULL_CARD}/device"));
        std::fs::create_dir_all(&usb).unwrap();
        for (file, text) in [("idVendor", "1234\n"), ("idProduct", "0001\n"), ("serial", "RIG\n")] {
            std::fs::write(usb.join(file), text).unwrap();
        }
        let equalizer = Equalizer::new(
            EqStore::open(eq_dir.path().join("equalizer.json")),
            eq_dir.path().join("sys"),
            eq_dir.path().join("proc"),
            Box::new(|_| {}),
        );
        let player = AudioPlayer::with_events(
            events.sink(&dac),
            Arc::clone(&path),
            crate::ProxySettings::default(),
            Arc::clone(&equalizer),
        );
        // First of all: outside exclusive mode a player uses the speakers.
        player.set_exclusive_mode(true, Some(device.clone())).unwrap();
        player.set_gapless(true).unwrap();
        // Answered only once the worker runs, and with it past the curl rank.
        player.is_finished().unwrap();
        Rig {
            player,
            equalizer,
            eq_dir,
            device,
            dac,
            path,
            events,
            _turn: turn,
        }
    }

    /// Switches the equalizer on for the simulated DAC.
    pub fn equalize(&self) {
        let (sys, proc) = (self.eq_dir.path().join("sys"), self.eq_dir.path().join("proc"));
        let key = exclusive_output(&sys, &proc, NULL_CARD, 0).key;
        self.equalizer.set_modes(Modes {
            exclusive: true,
            bit_perfect: false,
            device: Some(self.device.clone()),
        });
        self.equalizer.edit(|store| store.set_taste(&key, [-6.0, 0.0, -3.0, 0.0, -4.0]));
    }

    /// Blocks (up to 10 s) until the DAC has been sent `bytes`.
    pub fn wait_written(&self, bytes: &[u8]) {
        let deadline = Instant::now() + PATIENCE;
        while find(&written(&self.dac.log()), bytes).is_none() {
            assert!(Instant::now() < deadline, "not written; events: {:?}", self.events());
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn bit_perfect(self) -> Rig {
        self.player.set_bit_perfect(true).unwrap();
        self
    }

    pub fn play(&self, uri: &str) {
        self.start(uri, None);
    }

    pub fn play_from(&self, uri: &str, secs: f32) {
        self.start(uri, Some(secs));
    }

    fn start(&self, uri: &str, secs: Option<f32>) {
        let started = self.player.queue_url(uri, secs).unwrap();
        started.recv().expect("the audio thread lives").unwrap();
    }

    /// Arms `clip` as the next track.
    pub fn arm(&self, clip: &Clip, id: u64) {
        self.arm_with(&clip.uri(), id, 1.0, false);
    }

    /// Panics if it came too late: the playing track must not have ended or
    /// been followed yet, apart from what the test has waited for.
    pub fn arm_with(&self, uri: &str, id: u64, norm_gain: f64, is_dash: bool) {
        let none = f64::NAN;
        self.player
            .set_next_track(
                uri.into(),
                norm_gain,
                id,
                id.to_string(),
                none,
                none,
                is_dash,
            )
            .unwrap();
        for event in ["track-finished", "track-advanced"] {
            assert!(
                !self.events.unseen(event),
                "armed too late: {:?}",
                self.events()
            );
        }
    }

    /// Waits up to 10 s for the next not yet returned event of that name;
    /// panics listing the events seen.
    pub fn wait(&self, event: &str) -> Value {
        self.events.wait(event)
    }

    pub fn count(&self, event: &str) -> usize {
        self.events.count(event)
    }

    /// Every event so far: name, payload, and how many bytes the DAC had
    /// accepted when it was emitted.
    pub fn events(&self) -> Vec<(String, Value, usize)> {
        self.events.all()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        // Not `stop()`: it panics when the audio thread is dead, and a panic
        // while a failed test unwinds would abort the whole run.
        let stopped = self
            .player
            .query_cmd(PATIENCE, |reply| AudioCommand::Stop { only: None, reply });
        if let Err(e) = stopped {
            eprintln!("rig: the player did not stop: {e}");
        }
    }
}

/// Runs `f` on its own thread and panics if it has not returned within `limit`.
pub fn within<T: Send + 'static>(limit: Duration, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    let running = std::thread::spawn(move || {
        tx.send(f()).ok();
    });
    match rx.recv_timeout(limit) {
        Ok(value) => value,
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("not done within {limit:?}"),
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            std::panic::resume_unwind(running.join().expect_err("it sends unless it panics"))
        }
    }
}

/// A bare ALSA writer on a simulated DAC, fed by hand.
pub struct WriterRig {
    pub tx: crossbeam_channel::Sender<WriterCommand>,
    pub dac: Arc<SimDac>,
    pub writer_gen: Arc<AtomicU64>,
    pub paused: Arc<AtomicBool>,
    pub combined_vol: Arc<AtomicU32>,
    pub frames_written: Arc<AtomicU64>,
    pub shared: Arc<DeckShared>,
    /// How often the writer has woken the worker.
    pub wakes: Arc<AtomicU64>,
    /// What the writer tells the worker.
    pub worker: mpsc::Receiver<AudioCommand>,
    events: Arc<Events>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    _turn: MutexGuard<'static, ()>,
}

impl WriterRig {
    pub fn new(
        formats: &[&'static str],
        rates: &[u32],
        open: &PcmFormat,
        bit_perfect: bool,
    ) -> WriterRig {
        Self::with_eq(formats, rates, open, bit_perfect, None)
    }

    pub fn with_eq(
        formats: &[&'static str],
        rates: &[u32],
        open: &PcmFormat,
        bit_perfect: bool,
        eq: Option<Arc<EqSlot>>,
    ) -> WriterRig {
        let turn = one_rig_at_a_time();
        let (device, dac) = sim_device(formats, rates);
        let events = Arc::new(Events::default());
        let writer_gen = Arc::new(AtomicU64::new(0));
        let paused = Arc::new(AtomicBool::new(false));
        let combined_vol = Arc::new(AtomicU32::new(1.0_f32.to_bits()));
        let frames_written = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let wakes = Arc::new(AtomicU64::new(0));
        let shared = DeckShared::new({
            let wakes = Arc::clone(&wakes);
            Box::new(move || {
                wakes.fetch_add(1, Ordering::Relaxed);
            })
        });
        let (worker_tx, worker) = mpsc::channel();
        let (tx, thread, ..) = spawn_alsa_writer(
            &device,
            open,
            events.sink(&dac),
            Arc::new(AtomicBool::new(false)),
            Arc::clone(&frames_written),
            Arc::new(AtomicU32::new(open.sample_rate)),
            Arc::clone(&writer_gen),
            Arc::new(AtomicU64::new(u64::MAX)),
            Arc::clone(&paused),
            Arc::clone(&stop),
            bit_perfect,
            Arc::clone(&combined_vol),
            Arc::new(SignalPathTracker::detached()),
            Arc::new(Mutex::new(None)),
            Arc::new(Mutex::new(None)),
            Arc::clone(&shared),
            eq,
            worker_tx,
        )
        .expect("the simulated DAC opens");
        WriterRig {
            tx,
            dac,
            writer_gen,
            paused,
            combined_vol,
            frames_written,
            shared,
            wakes,
            worker,
            events,
            stop,
            thread: Some(thread),
            _turn: turn,
        }
    }

    /// Arms a deck holding up to 256 commands; returns its sender and its
    /// generation clock.
    pub fn arm(
        &self,
        id: u64,
        gen: u64,
        norm_gain: f64,
    ) -> (crossbeam_channel::Sender<WriterCommand>, Arc<AtomicU64>) {
        let (tx, rx) = crossbeam_channel::bounded(256);
        let gen = Arc::new(AtomicU64::new(gen));
        let announce = serde_json::json!({
            "trackId": id,
            "qid": id.to_string(),
            "replayGain": null,
            "peakAmplitude": null,
        });
        let deck = Deck::new(id, rx, Arc::clone(&gen), norm_gain, announce);
        self.shared.slot.lock().unwrap().armed = Some(deck);
        (tx, gen)
    }

    /// As `Rig::wait`.
    pub fn wait(&self, event: &str) -> Value {
        self.events.wait(event)
    }

    pub fn count(&self, event: &str) -> usize {
        self.events.count(event)
    }

    /// As `Rig::events`.
    pub fn events(&self) -> Vec<(String, Value, usize)> {
        self.events.all()
    }

    /// Blocks (up to 10 s) until `written` contains `bytes`.
    pub fn wait_written(&self, bytes: &[u8]) {
        let deadline = Instant::now() + PATIENCE;
        while find(&written(&self.dac.log()), bytes).is_none() {
            assert!(
                Instant::now() < deadline,
                "{} bytes not written within {PATIENCE:?}; {} written in all; events: {:?}",
                bytes.len(),
                self.dac.written_len(),
                self.events()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for WriterRig {
    fn drop(&mut self) {
        let left_running = shutdown_writer(
            Some(self.tx.clone()),
            self.thread.take(),
            Some(Arc::clone(&self.stop)),
            &self.paused,
            PATIENCE,
        );
        if left_running.is_some() {
            eprintln!("rig: the writer did not stop");
        }
    }
}

/// A stereo format.
pub fn pcm_format(format: &str, rate: u32) -> PcmFormat {
    PcmFormat {
        sample_rate: rate,
        channels: 2,
        gst_format: format.to_string(),
        bytes_per_sample: match format {
            "S16LE" => 2,
            "S24LE" => 3,
            "S24_32LE" | "S32LE" | "F32LE" => 4,
            other => panic!("{other} is not a format the writer knows"),
        },
    }
}

pub fn data(bytes: &[u8], fmt: &PcmFormat, generation: u64) -> WriterCommand {
    WriterCommand::Data(AudioChunk {
        data: bytes.to_vec(),
        format: fmt.clone(),
        generation,
    })
}

/// How a next track's pipeline is built, with an unbounded channel in place of
/// the writer.
pub struct NextPipeline<'a> {
    pub dac_formats: &'a [&'a str],
    pub dac_rates: &'a [u32],
    /// Picks how it is wired; what it plays is a file either way.
    pub dash: bool,
    pub bit_perfect: bool,
    /// The equalizer's format while it is on.
    pub eq_format: Option<&'a str>,
}

impl NextPipeline<'_> {
    pub fn build(
        &self,
        clip: &Clip,
        pin: Option<Arc<DeckShared>>,
        closing: Arc<AtomicBool>,
    ) -> (gst::Pipeline, crossbeam_channel::Receiver<WriterCommand>) {
        gst::init().unwrap();
        let (tx, rx) = crossbeam_channel::unbounded();
        let (pipe, ..) = build_appsink_pipeline(
            &clip.uri(),
            self.dash,
            crate::proxy::Route::NoProxy,
            true,
            self.bit_perfect,
            self.eq_format.map(str::to_string),
            tx,
            Arc::new(AtomicU64::new(0)),
            closing,
            Arc::new(AtomicU64::new(0)),
            Arc::new(AtomicU64::new(0)),
            &pcm_format(self.dac_formats[0], self.dac_rates[0]),
            self.dac_formats,
            self.dac_rates,
            Arc::new(Mutex::new(None)),
            Arc::new(Mutex::new(None)),
            pin,
        )
        .expect("pipeline builds");
        (pipe, rx)
    }
}

/// Waits for the stream to end, then takes the pipeline down.
pub fn run_to_the_end(pipe: &gst::Pipeline) {
    let msg = pipe.bus().expect("bus").timed_pop_filtered(
        gst::ClockTime::from_seconds(20),
        &[gst::MessageType::Eos, gst::MessageType::Error],
    );
    pipe.set_state(gst::State::Null).ok();
    if let gst::MessageView::Error(e) = msg.expect("the stream ends or fails").view() {
        panic!("{} ({:?})", e.error(), e.debug());
    }
}

/// Everything a pipeline sends the writer for `clip`. `open`: the format the
/// device is open in, for a next track. Takes the rigs' lock.
pub fn sent_by(
    clip: &Clip,
    dac_formats: &[&str],
    dac_rates: &[u32],
    dash: bool,
    bit_perfect: bool,
    open: Option<&PcmFormat>,
) -> Vec<WriterCommand> {
    let _turn = one_rig_at_a_time();
    let pin = open.map(|fmt| {
        let shared = DeckShared::new(Box::new(|| {}));
        shared.set_open_fmt(Some(fmt));
        shared
    });
    let next = NextPipeline {
        dac_formats,
        dac_rates,
        dash,
        bit_perfect,
        eq_format: None,
    };
    sent_through(&next, clip, pin)
}

/// As `sent_by`, for a pipeline made by hand. Without the rigs' lock.
pub fn sent_through(
    next: &NextPipeline,
    clip: &Clip,
    pin: Option<Arc<DeckShared>>,
) -> Vec<WriterCommand> {
    let (pipe, rx) = next.build(clip, pin, Arc::new(AtomicBool::new(false)));
    pipe.set_state(gst::State::Playing).expect("starts");
    run_to_the_end(&pipe);
    rx.try_iter().collect()
}

/// The chunks' formats as `format@rate`, repeats left out, and their audio.
pub fn audio_of(sent: impl Iterator<Item = WriterCommand>) -> (Vec<String>, Vec<u8>) {
    let (mut formats, mut audio) = (Vec::new(), Vec::new());
    for cmd in sent {
        if let WriterCommand::Data(chunk) = cmd {
            let format = format!("{}@{}", chunk.format.gst_format, chunk.format.sample_rate);
            if formats.last() != Some(&format) {
                formats.push(format);
            }
            audio.extend_from_slice(&chunk.data);
        }
    }
    (formats, audio)
}

/// `audio_of` what `sent_by` returns.
pub fn decoded(
    clip: &Clip,
    dac_formats: &[&str],
    dac_rates: &[u32],
    dash: bool,
    bit_perfect: bool,
    open: Option<&PcmFormat>,
) -> (Vec<String>, Vec<u8>) {
    audio_of(sent_by(clip, dac_formats, dac_rates, dash, bit_perfect, open).into_iter())
}
