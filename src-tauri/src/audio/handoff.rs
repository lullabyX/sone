//! Gapless hand-over between tracks in exclusive and bit-perfect mode.
//!
//! The next track waits as a `Deck`: a channel of its own that already holds
//! its first audio. The writer carries on into it when the playing track ends,
//! and the worker follows.

use super::{AudioCommand, PcmFormat, WriterCommand};
use crate::pipeline_probe::PadCaps;
use crossbeam_channel::{Receiver, RecvTimeoutError, Select, TryRecvError};
use gstreamer as gst;
use gstreamer::prelude::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

#[cfg(test)]
pub(in crate::audio) mod rig;
#[cfg(test)]
mod tests;

/// One per worker, handed to every writer it spawns.
pub(super) struct DeckShared {
    /// No device I/O and no other wait while it is held. Taken before
    /// `open_fmt`, never after it.
    pub slot: Mutex<Handoff>,
    /// User volume as an amplitude (f32 bits), so the writer can apply the
    /// next track's normalization itself.
    pub user_amp: AtomicU32,
    /// The format the device is open in, once the playing track has had audio
    /// written in it, or at once if it took over without any. None between
    /// tracks.
    pub open_fmt: Mutex<Option<PcmFormat>>,
    /// Wakes the worker after a switch.
    pub wake: Box<dyn Fn() + Send + Sync>,
}

pub(super) struct Handoff {
    pub armed: Option<Deck>,
    /// The deck the writer switched to, until the worker has followed.
    pub promoted: Option<u64>,
}

/// The writer's half of the next track.
pub(super) struct Deck {
    pub id: u64,
    pub rx: Receiver<WriterCommand>,
    /// The deck pipeline's own generation clock.
    pub gen: Arc<AtomicU64>,
    pub norm_gain: f64,
    /// The `track-advanced` payload.
    pub announce: serde_json::Value,
    /// Commands taken out of `rx` while looking for the first audio.
    pub prefetched: VecDeque<WriterCommand>,
    /// What its decoder puts out, once known.
    pub decoded: CapsCell,
}

/// What a deck has to offer so far.
#[derive(Debug, PartialEq)]
pub(super) enum Peek {
    Audio(PcmFormat),
    /// It ends without any audio.
    Ended,
    Waiting,
    /// Its pipeline is gone.
    Gone,
}

/// What the writer does next at the end of a track.
pub(super) enum Step {
    /// The track is over and nothing follows it.
    End,
    /// Taken out of the slot; its first audio is what is written next.
    Switch(Deck),
    PlayOutTail,
    /// Open the device in this format for the deck with this id.
    Reopen(u64, PcmFormat),
}

impl DeckShared {
    pub fn new(wake: Box<dyn Fn() + Send + Sync>) -> Arc<Self> {
        Arc::new(DeckShared {
            slot: Mutex::new(Handoff {
                armed: None,
                promoted: None,
            }),
            user_amp: AtomicU32::new(1.0_f32.to_bits()),
            open_fmt: Mutex::new(None),
            wake,
        })
    }

    /// The slot, or None once `moot`. The worker holds it for whole commands
    /// and some of those wait for the writer, so this never blocks on it.
    pub fn lock_slot(&self, moot: impl Fn() -> bool) -> Option<MutexGuard<'_, Handoff>> {
        while !moot() {
            if let Some(slot) = self.try_slot() {
                return Some(slot);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        None
    }

    fn try_slot(&self) -> Option<MutexGuard<'_, Handoff>> {
        match self.slot.try_lock() {
            Ok(slot) => Some(slot),
            Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    /// Whether the armed deck can follow at once on a device open in `open`.
    /// "No" while the worker has the slot: ask again a period later.
    pub fn joins_now(&self, open: &PcmFormat) -> bool {
        self.try_slot()
            .is_some_and(|mut slot| slot.armed.as_mut().is_some_and(|d| d.peek().joins(open)))
    }

    /// Notes what the device is open in; true if that is news.
    pub fn set_open_fmt(&self, fmt: Option<&PcmFormat>) -> bool {
        let mut open = self.open_fmt.lock().unwrap_or_else(|p| p.into_inner());
        let news = open.as_ref() != fmt;
        if news {
            *open = fmt.cloned();
        }
        news
    }
}

impl Handoff {
    /// `heard`: the ending track has been played to its last sample.
    /// `refused`: the deck whose format the device turned down.
    pub fn next_step(&mut self, open: &PcmFormat, heard: bool, refused: Option<u64>) -> Step {
        let no_deck = if heard { Step::End } else { Step::PlayOutTail };
        let Some(mut deck) = self.armed.take() else {
            return no_deck;
        };
        if refused == Some(deck.id) {
            self.armed = Some(deck);
            return no_deck;
        }
        match deck.peek() {
            Peek::Gone => no_deck,
            // Late: it takes over anyway and loads as the playing track.
            Peek::Waiting if heard => self.switch(deck),
            peek if peek.joins(open) => self.switch(deck),
            peek => {
                let id = deck.id;
                self.armed = Some(deck);
                match peek {
                    Peek::Audio(fmt) if heard => Step::Reopen(id, fmt),
                    _ => Step::PlayOutTail,
                }
            }
        }
    }

    fn switch(&mut self, deck: Deck) -> Step {
        self.promoted = Some(deck.id);
        Step::Switch(deck)
    }
}

impl Peek {
    /// Whether its first audio can follow with the device left as it is.
    fn joins(&self, open: &PcmFormat) -> bool {
        match self {
            Peek::Audio(fmt) => fmt == open,
            Peek::Ended => true,
            Peek::Waiting | Peek::Gone => false,
        }
    }
}

impl Deck {
    pub fn new(
        id: u64,
        rx: Receiver<WriterCommand>,
        gen: Arc<AtomicU64>,
        norm_gain: f64,
        announce: serde_json::Value,
    ) -> Deck {
        Deck {
            id,
            rx,
            gen,
            norm_gain,
            announce,
            prefetched: VecDeque::new(),
            decoded: Arc::new(Mutex::new(None)),
        }
    }

    /// Pulls into `prefetched` until its first audio or its end is there.
    pub fn peek(&mut self) -> Peek {
        loop {
            // Pulling stops at either, so only the last one can be it.
            match self.prefetched.back() {
                Some(WriterCommand::Data(chunk)) => return Peek::Audio(chunk.format.clone()),
                Some(WriterCommand::EndOfTrack { .. }) => return Peek::Ended,
                _ => {}
            }
            match self.rx.try_recv() {
                Ok(cmd) => self.prefetched.push_back(cmd),
                Err(TryRecvError::Empty) => return Peek::Waiting,
                Err(TryRecvError::Disconnected) => return Peek::Gone,
            }
        }
    }

    /// The format its audio comes in, as far as it is known.
    pub fn format(&self) -> Option<&PcmFormat> {
        self.prefetched.iter().rev().find_map(|cmd| match cmd {
            WriterCommand::Data(chunk) => Some(&chunk.format),
            WriterCommand::FormatHint(fmt, _) => Some(fmt),
            _ => None,
        })
    }

    /// Whether `peek` has found audio.
    pub fn has_audio(&self) -> bool {
        matches!(self.prefetched.back(), Some(WriterCommand::Data(_)))
    }

    /// `prefetched` without any `FormatHint` ahead of the first `Data`: that
    /// chunk's format is what counts, and a stale hint would reopen the device.
    pub fn take_pending(&mut self) -> VecDeque<WriterCommand> {
        let mut pending = std::mem::take(&mut self.prefetched);
        let mut audio_seen = false;
        pending.retain(|cmd| {
            audio_seen |= matches!(cmd, WriterCommand::Data(_));
            audio_seen || !matches!(cmd, WriterCommand::FormatHint(..))
        });
        pending
    }
}

/// The next track as the interface asks for it.
pub(super) struct NextTrack {
    pub uri: String,
    pub is_dash: bool,
    pub track_id: u64,
    pub qid: String,
    /// 1.0 in bit-perfect.
    pub norm_gain: f64,
    pub replay_gain: f64,
    pub peak_amplitude: f64,
}

/// The writer a next track is built for.
pub(super) struct Output<'a> {
    pub exclusive: bool,
    pub bit_perfect: bool,
    /// The equalizer's format, if it changes the sound now.
    pub eq_format: Option<String>,
    pub fmt: &'a PcmFormat,
    pub formats: &'a [&'static str],
    pub rates: &'a [u32],
}

pub(super) type CapsCell = Arc<Mutex<Option<PadCaps>>>;

/// Copies a deck's caps into the player's cell if that is still empty; false
/// while neither has any.
pub(super) fn pass_on(from: &CapsCell, to: &CapsCell) -> bool {
    let mut to = to.lock().unwrap_or_else(|p| p.into_inner());
    if to.is_none() {
        *to = from.lock().unwrap_or_else(|p| p.into_inner()).clone();
    }
    to.is_some()
}

/// The worker's half of the next track.
pub(super) struct NextDeck {
    pub id: u64,
    pub pipeline: gst::Pipeline,
    pub sink_closing: Arc<AtomicBool>,
    pub seek_gen: Arc<AtomicU64>,
    pub eos_gen: Arc<AtomicU64>,
    pub eos: Arc<AtomicBool>,
    pub gen: Arc<AtomicU64>,
    pub uri: String,
    pub track_id: u64,
    pub qid: String,
    pub norm_gain: f64,
    pub decoded_cell: CapsCell,
    pub output_cell: CapsCell,
}

impl NextTrack {
    /// The `track-advanced` payload.
    pub fn announce(&self) -> serde_json::Value {
        serde_json::json!({
            "trackId": self.track_id,
            "qid": self.qid,
            "replayGain": self.replay_gain,
            "peakAmplitude": self.peak_amplitude,
        })
    }
}

impl NextDeck {
    /// Builds and starts the pipeline of a next track; it decodes until its
    /// channel is full and waits there. `generation` is the worker's current one.
    pub fn start(
        id: u64,
        track: NextTrack,
        route: crate::proxy::Route,
        output: Output,
        generation: u64,
        shared: &Arc<DeckShared>,
        worker: mpsc::Sender<AudioCommand>,
    ) -> Result<(NextDeck, Deck), String> {
        let announce = track.announce();
        let (tx, rx) = crossbeam_channel::bounded(256);
        let sink_closing = Arc::new(AtomicBool::new(false));
        let seek_gen = Arc::new(AtomicU64::new(0));
        let eos_gen = Arc::new(AtomicU64::new(0));
        let eos = Arc::new(AtomicBool::new(false));
        let gen = Arc::new(AtomicU64::new(generation));
        let decoded_cell = Arc::new(Mutex::new(None));
        let output_cell = Arc::new(Mutex::new(None));
        let (pipeline, ..) = super::build_appsink_pipeline(
            &track.uri,
            track.is_dash,
            route,
            output.exclusive,
            output.bit_perfect,
            output.eq_format,
            tx.clone(),
            Arc::clone(&gen),
            Arc::clone(&sink_closing),
            Arc::clone(&seek_gen),
            Arc::clone(&eos_gen),
            output.fmt,
            output.formats,
            output.rates,
            Arc::clone(&decoded_cell),
            Arc::clone(&output_cell),
            (!output.bit_perfect).then(|| Arc::clone(shared)),
        )?;
        if let Err(e) = pipeline.set_state(gst::State::Playing) {
            close_pipeline(pipeline, &sink_closing);
            return Err(format!("Failed to start playback: {e}"));
        }
        super::watch_direct_bus(
            &pipeline,
            Arc::clone(&eos),
            tx,
            Arc::clone(&gen),
            Arc::clone(&eos_gen),
            worker,
            &track.uri,
        );
        let mut deck = Deck::new(id, rx, Arc::clone(&gen), track.norm_gain, announce);
        deck.decoded = Arc::clone(&decoded_cell);
        let next = NextDeck {
            id,
            pipeline,
            sink_closing,
            seek_gen,
            eos_gen,
            eos,
            gen,
            uri: track.uri,
            track_id: track.track_id,
            qid: track.qid,
            norm_gain: track.norm_gain,
            decoded_cell,
            output_cell,
        };
        Ok((next, deck))
    }
}

/// Takes a DirectAlsa pipeline down without waiting for it: its streaming
/// thread can be inside the appsink callback for a while yet.
pub(super) fn close_pipeline(pipeline: gst::Pipeline, sink_closing: &AtomicBool) {
    if let Some(bus) = pipeline.bus() {
        bus.set_flushing(true);
    }
    sink_closing.store(true, Ordering::Release);
    std::thread::spawn(move || {
        pipeline.set_state(gst::State::Null).ok();
    });
}

/// Where the writer's commands come from: the worker's channel and, after a
/// switch, the channel of the track that took over.
pub(super) struct Inbox {
    main: Receiver<WriterCommand>,
    /// Taken out of `deck` before the switch.
    pending: VecDeque<WriterCommand>,
    deck: Option<Receiver<WriterCommand>>,
    /// Generations below this on `main` belong to a track already switched
    /// from; the clock of the one that took over can be behind them.
    main_floor: u64,
}

impl Inbox {
    pub fn new(main: Receiver<WriterCommand>) -> Inbox {
        Inbox {
            main,
            pending: VecDeque::new(),
            deck: None,
            main_floor: 0,
        }
    }

    /// Reads on from `deck`, which took over from a track of generation `old`.
    pub fn follow(&mut self, mut deck: Deck, old: u64) {
        self.pending = deck.take_pending();
        self.deck = Some(deck.rx);
        self.main_floor = self.main_floor.max(old + 1);
    }

    pub fn forget_deck(&mut self) {
        self.pending.clear();
        self.deck = None;
    }

    /// The worker's channel comes first: a stop, a seek or a new track must
    /// not wait behind audio. Disconnected only when the worker is gone.
    pub fn try_recv(&mut self) -> Result<WriterCommand, TryRecvError> {
        loop {
            match self.main.try_recv() {
                Ok(cmd) if generation_of(&cmd).is_some_and(|g| g < self.main_floor) => {}
                Ok(cmd) => return Ok(cmd),
                Err(TryRecvError::Disconnected) => return Err(TryRecvError::Disconnected),
                Err(TryRecvError::Empty) => break,
            }
        }
        if let Some(cmd) = self.pending.pop_front() {
            return Ok(cmd);
        }
        let received = self.deck.as_ref().map(|deck| deck.try_recv());
        match received {
            Some(Ok(cmd)) => Ok(cmd),
            Some(Err(TryRecvError::Disconnected)) => {
                self.deck = None;
                Err(TryRecvError::Empty)
            }
            Some(Err(TryRecvError::Empty)) | None => Err(TryRecvError::Empty),
        }
    }

    pub fn recv_timeout(&mut self, timeout: Duration) -> Result<WriterCommand, RecvTimeoutError> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.try_recv() {
                Ok(cmd) => return Ok(cmd),
                Err(TryRecvError::Disconnected) => return Err(RecvTimeoutError::Disconnected),
                Err(TryRecvError::Empty) => {}
            }
            let mut either = Select::new();
            either.recv(&self.main);
            if let Some(deck) = &self.deck {
                either.recv(deck);
            }
            if either.ready_deadline(deadline).is_err() {
                return Err(RecvTimeoutError::Timeout);
            }
        }
    }
}

fn generation_of(cmd: &WriterCommand) -> Option<u64> {
    match cmd {
        WriterCommand::Data(chunk) => Some(chunk.generation),
        WriterCommand::FormatHint(_, generation)
        | WriterCommand::Resampling { generation, .. }
        | WriterCommand::EndOfTrack { generation, .. }
        | WriterCommand::PendingPromotion { generation, .. } => Some(*generation),
        WriterCommand::Flush | WriterCommand::SeekFlush | WriterCommand::Shutdown => None,
    }
}

/// How long the next track holds its audio back for the playing one's first.
const OPEN_FMT_WAIT: Duration = Duration::from_secs(5);

/// Bits a format carries. Float has no fixed depth; `holds` says what it can
/// take in.
pub(super) fn depth(format: &str) -> Option<u32> {
    match format {
        "S16LE" => Some(16),
        "S24LE" | "S24_32LE" => Some(24),
        "S32LE" => Some(32),
        _ => None,
    }
}

/// Whether a device open in `open` gets every bit of audio sent as `own`.
/// Float holds 24-bit integers exactly.
pub(super) fn holds(open: &str, own: &str) -> bool {
    let room = if open == "F32LE" {
        Some(24)
    } else {
        depth(open)
    };
    open == own || depth(own).is_some_and(|bits| room >= Some(bits))
}

/// The rate exclusive mode sends a track at: its own if the DAC has it, else
/// the closest one.
pub(super) fn own_rate(source: u32, dac_rates: &[u32]) -> u32 {
    if dac_rates.contains(&source) {
        return source;
    }
    dac_rates
        .iter()
        .copied()
        .min_by_key(|&r| r.abs_diff(source))
        .unwrap_or(48_000)
}

/// Whether exclusive may send a track that on its own would go out as `own`
/// in the open format instead. `source`: the format it is decoded to, which
/// can be less deep than the container `own` pads it into. With `eq`, `own`
/// is the format the equalizer's output needs, whatever the source's depth.
pub(super) fn pin(source: &str, own: &PcmFormat, open: &PcmFormat, eq: bool) -> bool {
    own.sample_rate == open.sample_rate
        && own.channels == open.channels
        && (holds(&open.gst_format, &own.gst_format)
            || (!eq && holds(&open.gst_format, source)))
}

/// The format the device is open in, waiting up to `limit` for the playing
/// track's first audio. None when `closing` is set or time runs out.
pub(super) fn wait_open_fmt(
    shared: &DeckShared,
    closing: &AtomicBool,
    limit: Duration,
) -> Option<PcmFormat> {
    let deadline = Instant::now() + limit;
    while !closing.load(Ordering::Acquire) {
        let open = shared.open_fmt.lock().unwrap_or_else(|p| p.into_inner());
        if open.is_some() {
            return open.clone();
        }
        drop(open);
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    None
}

/// The open format, if the next track may go out in it to join; on its own it
/// would be sent as `format`. `source` as in `pin`. Blocks its streaming
/// thread until the playing track has had audio written.
pub(super) fn format_to_join(
    shared: &DeckShared,
    source: &str,
    format: &str,
    source_rate: u32,
    channels: u32,
    dac_rates: &[u32],
    eq: bool,
    closing: &AtomicBool,
) -> Option<PcmFormat> {
    let own = PcmFormat {
        sample_rate: own_rate(source_rate, dac_rates),
        channels,
        gst_format: format.to_string(),
        bytes_per_sample: match format {
            "S16LE" => 2,
            "S24LE" => 3,
            _ => 4,
        },
    };
    let open = wait_open_fmt(shared, closing, OPEN_FMT_WAIT)?;
    let joins = pin(source, &own, &open, eq);
    log::info!(
        "[audio] next track: {source}, {own:?} on its own, device open in {open:?}, joins={joins}"
    );
    joins.then_some(open)
}

pub(super) fn pinned_caps(fmt: &PcmFormat) -> gst::Caps {
    gst::Caps::builder("audio/x-raw")
        .field("format", fmt.gst_format.as_str())
        .field("rate", fmt.sample_rate as i32)
        .field("channels", fmt.channels as i32)
        .field("layout", "interleaved")
        .build()
}

#[cfg(test)]
mod rules {
    use super::rig::{data, pcm_format};
    use super::*;
    use crossbeam_channel::{bounded, Sender};

    fn deck(id: u64) -> (Sender<WriterCommand>, Deck) {
        let (tx, rx) = bounded(256);
        let gen = Arc::new(AtomicU64::new(0));
        (tx, Deck::new(id, rx, gen, 1.0, serde_json::Value::Null))
    }

    fn end(generation: u64) -> WriterCommand {
        WriterCommand::EndOfTrack {
            emit_finished: true,
            generation,
        }
    }

    fn step_name(step: Step) -> String {
        match step {
            Step::End => "end".into(),
            Step::Switch(deck) => format!("switch {}", deck.id),
            Step::PlayOutTail => "tail".into(),
            Step::Reopen(id, fmt) => format!("reopen {id} {}", fmt.sample_rate),
        }
    }

    #[test]
    fn peeking_stops_at_the_first_audio_and_drops_the_hints_before_it() {
        let (low, high) = (pcm_format("S16LE", 96_000), pcm_format("S16LE", 192_000));
        let (tx, mut fed) = deck(1);
        assert_eq!(fed.peek(), Peek::Waiting);
        for cmd in [
            WriterCommand::Resampling {
                from: 192_000,
                to: 96_000,
                generation: 0,
            },
            WriterCommand::FormatHint(high, 0),
            WriterCommand::FormatHint(low.clone(), 0),
            data(&[1; 4], &low, 0),
            data(&[2; 4], &low, 0),
        ] {
            tx.send(cmd).unwrap();
        }
        assert_eq!(fed.peek(), Peek::Audio(low.clone()));
        assert_eq!(fed.peek(), Peek::Audio(low.clone()), "peeking again");
        assert_eq!(fed.format(), Some(&low));
        let pending = fed.take_pending();
        assert!(matches!(pending[0], WriterCommand::Resampling { .. }));
        assert!(matches!(&pending[1], WriterCommand::Data(c) if c.data == [1; 4]));
        assert!(!pending
            .iter()
            .any(|cmd| matches!(cmd, WriterCommand::FormatHint(..))));
        assert_eq!(
            pending.len() + fed.rx.len(),
            3,
            "every other command is still there"
        );

        let (tx, mut ended) = deck(2);
        tx.send(end(0)).unwrap();
        assert_eq!(ended.peek(), Peek::Ended);

        let (tx, mut gone) = deck(3);
        drop(tx);
        assert_eq!(gone.peek(), Peek::Gone);
    }

    #[test]
    fn a_deck_that_took_over_without_audio_keeps_no_hint_but_its_format_is_known() {
        let fmt = pcm_format("S16LE", 96_000);
        let (tx, mut slow) = deck(1);
        tx.send(WriterCommand::FormatHint(pcm_format("S16LE", 192_000), 0))
            .unwrap();
        tx.send(WriterCommand::FormatHint(fmt.clone(), 0)).unwrap();
        assert_eq!(slow.peek(), Peek::Waiting);
        assert_eq!(slow.format(), Some(&fmt));
        assert!(slow.take_pending().is_empty());
    }

    #[test]
    fn the_next_step_follows_what_the_deck_has_and_what_has_been_heard() {
        let (open, other) = (pcm_format("S16LE", 48_000), pcm_format("S16LE", 96_000));
        type Feed = Vec<WriterCommand>;
        let cases: Vec<(&str, Feed, &str, &str)> = vec![
            (
                "audio in the open format",
                vec![data(&[1; 4], &open, 0)],
                "switch 7",
                "switch 7",
            ),
            (
                "audio in another",
                vec![data(&[1; 4], &other, 0)],
                "tail",
                "reopen 7 96000",
            ),
            ("no audio at all", vec![end(0)], "switch 7", "switch 7"),
            ("nothing yet", vec![], "tail", "switch 7"),
        ];
        for (what, feed, before, after) in cases {
            for (heard, expected) in [(false, before), (true, after)] {
                let (tx, armed) = deck(7);
                for cmd in &feed {
                    tx.send(match cmd {
                        WriterCommand::Data(c) => data(&c.data, &c.format, c.generation),
                        _ => end(0),
                    })
                    .unwrap();
                }
                let mut slot = Handoff {
                    armed: Some(armed),
                    promoted: None,
                };
                let step = step_name(slot.next_step(&open, heard, None));
                assert_eq!(step, expected, "{what}, heard={heard}");
                let switched = expected.starts_with("switch");
                assert_eq!(slot.promoted, switched.then_some(7), "{what}");
                assert_eq!(slot.armed.is_none(), switched, "{what}");
            }
        }
    }

    #[test]
    fn a_track_ends_when_nothing_can_follow_it() {
        let open = pcm_format("S16LE", 48_000);
        let mut slot = Handoff {
            armed: None,
            promoted: None,
        };
        assert_eq!(step_name(slot.next_step(&open, false, None)), "tail");
        assert_eq!(step_name(slot.next_step(&open, true, None)), "end");

        let (tx, gone) = deck(1);
        drop(tx);
        slot.armed = Some(gone);
        assert_eq!(step_name(slot.next_step(&open, true, None)), "end");
        assert!(slot.armed.is_none(), "a dead deck is cleared");

        let (_tx, refused) = deck(2);
        slot.armed = Some(refused);
        assert_eq!(step_name(slot.next_step(&open, true, Some(2))), "end");
        assert!(slot.armed.is_some() && slot.promoted.is_none());
        assert_eq!(
            step_name(slot.next_step(&open, true, Some(1))),
            "switch 2",
            "only the deck that was refused is passed over"
        );
    }

    #[test]
    fn the_worker_is_heard_first_and_nothing_old_gets_through() {
        let fmt = pcm_format("S16LE", 48_000);
        let (main_tx, main_rx) = bounded(16);
        let mut inbox = Inbox::new(main_rx);
        let (tx, mut next) = deck(1);
        tx.send(data(&[1; 4], &fmt, 0)).unwrap();
        tx.send(data(&[2; 4], &fmt, 0)).unwrap();
        assert_eq!(next.peek(), Peek::Audio(fmt.clone()));
        inbox.follow(next, 5);

        main_tx.send(end(5)).unwrap();
        main_tx.send(WriterCommand::SeekFlush).unwrap();
        main_tx.send(end(6)).unwrap();
        let wait = Duration::from_millis(20);
        assert!(matches!(
            inbox.recv_timeout(wait),
            Ok(WriterCommand::SeekFlush)
        ));
        assert!(matches!(
            inbox.recv_timeout(wait),
            Ok(WriterCommand::EndOfTrack { generation: 6, .. })
        ));
        for expected in [[1; 4], [2; 4]] {
            let Ok(WriterCommand::Data(chunk)) = inbox.recv_timeout(wait) else {
                panic!("the deck's audio comes in order");
            };
            assert_eq!(chunk.data, expected);
        }

        // Its own clock may be behind the old track's: the floor never drops.
        let (_tx, third) = deck(2);
        inbox.follow(third, 0);
        main_tx.send(end(5)).unwrap();
        assert!(matches!(
            inbox.recv_timeout(wait),
            Err(RecvTimeoutError::Timeout)
        ));
    }

    #[test]
    fn a_channel_that_went_away_is_forgotten_unless_it_is_the_workers() {
        let (main_tx, main_rx) = bounded(16);
        let mut inbox = Inbox::new(main_rx);
        let (tx, next) = deck(1);
        inbox.follow(next, 0);
        drop(tx);
        let start = Instant::now();
        assert!(matches!(
            inbox.recv_timeout(Duration::from_millis(50)),
            Err(RecvTimeoutError::Timeout)
        ));
        assert!(
            start.elapsed() >= Duration::from_millis(50),
            "a dead channel must not turn the wait into a spin"
        );
        assert!(inbox.deck.is_none());
        drop(main_tx);
        assert!(matches!(
            inbox.recv_timeout(Duration::from_millis(50)),
            Err(RecvTimeoutError::Disconnected)
        ));
    }

    #[test]
    fn the_slot_is_never_waited_for_once_it_is_moot() {
        let shared = DeckShared::new(Box::new(|| {}));
        let held = shared.slot.lock().unwrap();
        let tries = std::cell::Cell::new(0);
        let moot = || {
            tries.set(tries.get() + 1);
            tries.get() > 3
        };
        assert!(shared.lock_slot(moot).is_none());
        assert!(!shared.joins_now(&pcm_format("S16LE", 48_000)));
        drop(held);

        let poisoner = Arc::clone(&shared);
        std::thread::spawn(move || {
            let _held = poisoner.slot.lock().unwrap();
            panic!("poisons the slot, on purpose");
        })
        .join()
        .unwrap_err();
        assert!(shared.lock_slot(|| false).is_some());
    }

    #[test]
    fn the_exclusive_join_table() {
        let f = rig::pcm_format;
        for (own, open, join) in [
            (f("S16LE", 44_100), f("S16LE", 44_100), true), // same depth and rate
            (f("S16LE", 96_000), f("S24LE", 96_000), true), // 24 then 16: padded
            (f("S16LE", 96_000), f("S24_32LE", 96_000), true),
            (f("S24LE", 96_000), f("S16LE", 96_000), false), // 16 then 24: joining would cut it
            (f("S32LE", 48_000), f("S32LE", 48_000), true), // DAC only takes 32-bit: both are S32LE
            (f("S24LE", 192_000), f("S24LE", 96_000), false), // rate changes
            (f("S24LE", 96_000), f("S24LE", 96_000), true), // 192 resampled to 96 on its own: own already says 96
            (f("S24_32LE", 48_000), f("S24LE", 48_000), true), // same bits, narrower slot
            (f("S16LE", 48_000), f("F32LE", 48_000), true), // after AAC on a float DAC
            (f("S24LE", 48_000), f("F32LE", 48_000), true),
            (f("S32LE", 48_000), f("F32LE", 48_000), false),
            (f("F32LE", 48_000), f("S32LE", 48_000), false), // AAC joins only into its own format
            (f("F32LE", 48_000), f("F32LE", 48_000), true),
        ] {
            assert_eq!(
                pin(&own.gst_format, &own, &open, false),
                join,
                "{own:?} into {open:?}"
            );
        }
        // The DAC lacks the source's format, so its own is a wider container.
        for (source, own, open, join) in [
            ("S24LE", "S32LE", "F32LE", true), // after AAC: float holds 24 bits
            ("S16LE", "S32LE", "F32LE", true),
            ("S32LE", "S32LE", "F32LE", false),
            ("F32LE", "S32LE", "S24LE", false), // AAC
        ] {
            let (own, open) = (f(own, 48_000), f(open, 48_000));
            assert_eq!(pin(source, &own, &open, false), join, "{source} into {open:?}");
        }
        assert!(!pin("S24LE", &f("S32LE", 48_000), &f("F32LE", 44_100), false));
        let six_channels = PcmFormat {
            channels: 6,
            ..f("S16LE", 44_100)
        };
        assert!(!pin("S16LE", &f("S16LE", 44_100), &six_channels, false));
        // With the equalizer on, a track needs the format picked for it.
        let (narrow, wide) = (f("S16LE", 48_000), f("S32LE", 48_000));
        assert!(pin("S16LE", &wide, &narrow, false));
        assert!(!pin("S16LE", &wide, &narrow, true));
        assert!(pin("S16LE", &wide, &wide, true));
        assert!(pin("S16LE", &narrow, &wide, true));
    }

    #[test]
    fn a_rate_the_dac_lacks_goes_to_the_closest() {
        assert_eq!(own_rate(192_000, &[44_100, 48_000, 96_000]), 96_000);
        assert_eq!(own_rate(96_000, &[44_100, 48_000, 96_000]), 96_000);
        assert_eq!(own_rate(44_100, &[48_000]), 48_000);
    }
}
