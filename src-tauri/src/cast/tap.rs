use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use gstreamer as gst;
use serde_json::Value;

use super::encoder::{pcm_layout, FlacEncoder};
use super::rules::StreamFormat;
use super::stream_server::{StreamFeed, StreamServer};

pub const MAX_LEAD_SECS: f64 = 10.0;
const GATE_RECHECK: Duration = Duration::from_millis(100);

#[derive(Clone, Debug, PartialEq)]
pub enum TapEvent {
    NewStream {
        path: String,
        format: Option<StreamFormat>,
        start_secs: f64,
        track_id: Option<u64>,
    },
    Boundary {
        sample: u64,
        payload: Value,
    },
    Ended {
        total_samples: u64,
    },
    /// Stream `generation` was dropped: the device must not play out what it holds.
    Abandoned {
        generation: u64,
    },
    Restart,
}

/// What a cast stream opens with: its first track, that track's format, and
/// where in the track the stream starts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StreamStart {
    pub format: Option<StreamFormat>,
    pub start_secs: f64,
    pub track_id: u64,
}

#[derive(Default)]
struct TapState {
    feed: Option<Arc<StreamFeed>>,
    encoder: Option<FlacEncoder>,
    /// Bumped by every `begin_stream`; audio pushed for an older one is dropped.
    generation: u64,
    /// The current stream takes no more audio: it ended or was abandoned.
    sealed: bool,
    /// The current stream was dropped rather than ended with its audio.
    abandoned: bool,
    /// This stream's encoder could not be built; not retried per buffer.
    encoder_failed: bool,
    samples: u64,
    rate: Option<u32>,
    /// Track ends seen in the audio, and advance payloads from the worker,
    /// paired in order: either may come first.
    marks: VecDeque<u64>,
    advances: VecDeque<Value>,
    /// Tracks the encoder crossed into that the device has not reached, in order.
    upcoming: VecDeque<Option<u64>>,
    device_secs: f64,
    /// When the current stream began.
    began: Option<Instant>,
    closed: bool,
}

impl TapState {
    fn accepts(&self, generation: u64) -> bool {
        !self.closed && !self.sealed && self.generation == generation && self.feed.is_some()
    }

    fn paired_boundaries(&mut self) -> Vec<TapEvent> {
        let mut out = Vec::new();
        while !self.marks.is_empty() && !self.advances.is_empty() {
            if let (Some(sample), Some(payload)) =
                (self.marks.pop_front(), self.advances.pop_front())
            {
                out.push(TapEvent::Boundary { sample, payload });
            }
        }
        out
    }

    fn ahead_of_device(&self) -> bool {
        match self.rate {
            Some(rate) if rate > 0 => {
                // A device cannot have played more than the time since its
                // stream began, whatever it reports.
                let since = self.began.map_or(0.0, |at| at.elapsed().as_secs_f64());
                let played = self.device_secs.min(since);
                self.samples as f64 / rate as f64 - played > MAX_LEAD_SECS
            }
            _ => false,
        }
    }

    /// Detaches the current stream's encoder and feed. The caller closes the
    /// feed before dropping the encoder, so a callback blocked on the feed
    /// lets the encoder stop.
    fn take_stream(&mut self) -> (Option<FlacEncoder>, Option<Arc<StreamFeed>>) {
        (self.encoder.take(), self.feed.clone())
    }
}

fn shut(encoder: Option<FlacEncoder>, feed: Option<Arc<StreamFeed>>) {
    if let Some(feed) = feed {
        feed.close();
    }
    drop(encoder);
}

pub struct CastTap {
    server: Arc<StreamServer>,
    device_name: String,
    events: Sender<TapEvent>,
    state: Mutex<TapState>,
    gate: Condvar,
}

impl CastTap {
    pub fn new(
        server: Arc<StreamServer>,
        device_name: String,
        events: Sender<TapEvent>,
    ) -> Arc<CastTap> {
        Arc::new(CastTap {
            server,
            device_name,
            events,
            state: Mutex::default(),
            gate: Condvar::new(),
        })
    }

    pub fn device_name(&self) -> &str {
        &self.device_name
    }

    /// Opens a new stream. Its encoder is built from the first audio pushed,
    /// whose caps say exactly what the stream carries.
    pub fn begin_stream(&self, start: Option<StreamStart>) -> Option<StreamFormat> {
        let (path, feed) = self.server.open();
        let mut state = self.state.lock().unwrap();
        let old_encoder = state.encoder.take();
        let old_feed = state.feed.replace(Arc::new(feed));
        state.generation += 1;
        state.sealed = false;
        state.abandoned = false;
        state.encoder_failed = false;
        state.samples = 0;
        state.rate = None;
        state.marks.clear();
        state.advances.clear();
        state.upcoming.clear();
        state.device_secs = 0.0;
        state.began = Some(Instant::now());
        drop(state);
        shut(old_encoder, old_feed);
        self.gate.notify_all();

        let format = start.and_then(|s| s.format);
        let _ = self.events.send(TapEvent::NewStream {
            path,
            format,
            start_secs: start.map_or(0.0, |s| s.start_secs),
            track_id: start.map(|s| s.track_id),
        });
        format
    }

    /// The stream audio pushed now belongs to; pass it back to `push_pcm`.
    pub fn stream_generation(&self) -> u64 {
        self.state.lock().unwrap().generation
    }

    /// Raw PCM for stream `generation`. Waits while the encoder is more than
    /// `MAX_LEAD_SECS` ahead of the device, then encodes and counts it. Returns
    /// once the stream is replaced, abandoned or closed, or its client is gone.
    /// Call it from a thread of its own, never a GStreamer streaming thread.
    pub fn push_pcm(&self, generation: u64, data: &[u8], caps: &gst::Caps) {
        let Some((frame_bytes, rate)) = pcm_layout(caps) else {
            log::warn!("[cast] unsupported PCM caps: {caps}");
            return;
        };
        let mut state = self.state.lock().unwrap();
        let Some(feed) = state.feed.clone() else {
            return;
        };
        loop {
            if !state.accepts(generation) || feed.ended() {
                return;
            }
            if !state.ahead_of_device() {
                break;
            }
            state = self.gate.wait_timeout(state, GATE_RECHECK).unwrap().0;
        }
        if state.encoder_failed {
            return;
        }
        if state.encoder.is_none() {
            let bytes_feed = Arc::clone(&feed);
            let end_feed = Arc::clone(&feed);
            match FlacEncoder::new(
                caps,
                move |chunk| {
                    bytes_feed.push(chunk);
                },
                move || end_feed.close(),
            ) {
                Ok(encoder) => state.encoder = Some(encoder),
                Err(e) => {
                    log::error!("[cast] {e}");
                    state.encoder_failed = true;
                    return;
                }
            }
        }
        let Some(encoder) = &state.encoder else {
            return;
        };
        if encoder.caps() != caps {
            log::warn!("[cast] PCM format changed mid-stream; dropping {caps}");
            return;
        }
        if encoder.push_pcm(data) {
            state.samples += data.len() as u64 / frame_bytes;
            state.rate = Some(rate);
        }
    }

    pub fn add_samples(&self, frames: u64, rate: u32) {
        let mut state = self.state.lock().unwrap();
        state.samples += frames;
        state.rate = Some(rate);
    }

    pub fn samples_out(&self) -> u64 {
        self.state.lock().unwrap().samples
    }

    /// A track of stream `generation` ends here: everything pushed so far is
    /// before the boundary. Paired in order with `defer_advance`.
    pub fn mark_boundary(&self, generation: u64) {
        let events = {
            let mut state = self.state.lock().unwrap();
            if !state.accepts(generation) {
                return;
            }
            let sample = state.samples;
            state.marks.push_back(sample);
            state.paired_boundaries()
        };
        self.send_all(events);
    }

    /// The `track-advanced` payload for the next marked boundary.
    pub fn defer_advance(&self, payload: Value) {
        let events = {
            let mut state = self.state.lock().unwrap();
            if !state.closed && !state.abandoned {
                state.upcoming.push_back(payload["trackId"].as_u64());
            }
            state.advances.push_back(payload);
            state.paired_boundaries()
        };
        self.send_all(events);
    }

    /// The next track the encoder crossed into and the device has not reached.
    pub fn upcoming_track(&self) -> Option<u64> {
        self.state
            .lock()
            .unwrap()
            .upcoming
            .front()
            .copied()
            .flatten()
    }

    /// The device reached the next `count` boundaries of stream `generation`.
    pub fn advances_reached(&self, generation: u64, count: usize) {
        let mut state = self.state.lock().unwrap();
        if state.generation == generation {
            let count = count.min(state.upcoming.len());
            state.upcoming.drain(..count);
        }
    }

    fn send_all(&self, events: Vec<TapEvent>) {
        for event in events {
            let _ = self.events.send(event);
        }
    }

    /// Stream `generation`'s audio is complete: the encoder finishes the FLAC
    /// stream and the feed closes once all of it has been handed over. Does
    /// nothing for a stream already ended, abandoned or replaced.
    pub fn stream_ended(&self, generation: u64) {
        let mut state = self.state.lock().unwrap();
        if !state.accepts(generation) {
            return;
        }
        state.sealed = true;
        let (encoder, feed) = state.take_stream();
        let total_samples = state.samples;
        drop(state);
        self.gate.notify_all();
        match encoder {
            Some(encoder) => encoder.finish(),
            None => shut(None, feed),
        }
        let _ = self.events.send(TapEvent::Ended { total_samples });
    }

    /// Drops the current stream: a push waiting at the gate returns, and later
    /// audio for it is discarded.
    pub fn abandon_stream(&self) {
        let mut state = self.state.lock().unwrap();
        let newly = !state.abandoned && !state.closed;
        state.sealed = true;
        state.abandoned = true;
        state.upcoming.clear();
        let (encoder, feed) = state.take_stream();
        let generation = state.generation;
        drop(state);
        self.gate.notify_all();
        shut(encoder, feed);
        if newly {
            let _ = self.events.send(TapEvent::Abandoned { generation });
        }
    }

    /// The device asked for the current stream in any way: it reached SONE.
    pub fn stream_requested(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.feed.as_ref().is_some_and(|feed| feed.requested())
    }

    /// The device has requested the current stream.
    pub fn stream_fetched(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.feed.as_ref().is_some_and(|feed| feed.fetched())
    }

    /// The device's request for the current stream is still open.
    pub fn stream_connected(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.feed.as_ref().is_some_and(|feed| feed.connected())
    }

    /// The device stopped reading the current stream before its end.
    pub fn stream_cut(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.feed.as_ref().is_some_and(|feed| feed.cut())
    }

    /// The device asked for a part of the current stream the server can't serve.
    pub fn stream_range_refused(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.feed.as_ref().is_some_and(|feed| feed.range_refused())
    }

    /// The current stream must start over where the listener is.
    pub fn request_restart(&self) {
        let _ = self.events.send(TapEvent::Restart);
    }

    /// The current stream was abandoned, so its end is not the end of its audio.
    pub fn stream_abandoned(&self) -> bool {
        self.state.lock().unwrap().abandoned
    }

    pub fn set_device_secs(&self, secs: f64) {
        if !secs.is_finite() {
            return;
        }
        self.state.lock().unwrap().device_secs = secs.max(0.0);
        self.gate.notify_all();
    }

    #[cfg(test)]
    pub fn began_ago(&self, ago: Duration) {
        self.state.lock().unwrap().began = Instant::now().checked_sub(ago);
    }

    #[cfg(test)]
    pub fn send_event(&self, event: TapEvent) {
        let _ = self.events.send(event);
    }

    pub fn close(&self) {
        let mut state = self.state.lock().unwrap();
        state.closed = true;
        state.upcoming.clear();
        let (encoder, feed) = state.take_stream();
        drop(state);
        self.gate.notify_all();
        shut(encoder, feed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::Receiver;
    use serde_json::json;
    use std::time::Duration;

    async fn tap() -> (Arc<CastTap>, Receiver<TapEvent>) {
        let _ = gst::init();
        let server = StreamServer::start().await.unwrap();
        let (tx, rx) = crossbeam_channel::unbounded();
        (CastTap::new(server, "Living Room".into(), tx), rx)
    }

    fn new_stream(event: TapEvent) -> (String, Option<StreamFormat>, f64, Option<u64>) {
        match event {
            TapEvent::NewStream {
                path,
                format,
                start_secs,
                track_id,
            } => (path, format, start_secs, track_id),
            other => panic!("expected NewStream, got {other:?}"),
        }
    }

    fn http() -> reqwest::Client {
        crate::proxy_http::build_client(
            &crate::proxy::ProxyPlan::Direct,
            &crate::proxy::HostCaps::assume_all_present(),
        )
        .unwrap()
    }

    async fn fetch(port: u16, path: &str) -> Vec<u8> {
        let resp = http()
            .get(format!("http://127.0.0.1:{port}{path}"))
            .send()
            .await
            .unwrap();
        resp.bytes().await.unwrap().to_vec()
    }

    fn raw_caps() -> gst::Caps {
        gst::Caps::builder("audio/x-raw")
            .field("format", "S16LE")
            .field("layout", "interleaved")
            .field("rate", 44_100i32)
            .field("channels", 2i32)
            .field("channel-mask", gst::Bitmask::new(0x3))
            .build()
    }

    fn pcm(frames: usize) -> Vec<u8> {
        vec![0; frames * 4]
    }

    fn push(tap: &CastTap, frames: usize) {
        tap.push_pcm(tap.stream_generation(), &pcm(frames), &raw_caps());
    }

    fn spawn_push(tap: &Arc<CastTap>, generation: u64, frames: usize) -> Receiver<()> {
        let (done_tx, done_rx) = crossbeam_channel::bounded(1);
        let tap = Arc::clone(tap);
        std::thread::spawn(move || {
            tap.push_pcm(generation, &pcm(frames), &raw_caps());
            done_tx.send(()).unwrap();
        });
        done_rx
    }

    fn decoded_frames(flac: Vec<u8>) -> usize {
        assert!(
            flac.starts_with(b"fLaC"),
            "a stream opens with its FLAC header"
        );
        let (format, bytes) = crate::cast::encoder::test_support::decode_flac(flac);
        assert_eq!(format.as_deref(), Some("S16LE"));
        bytes.len() / 4
    }

    #[tokio::test]
    async fn tap_reports_device_name() {
        let (tap, _rx) = tap().await;
        assert_eq!(tap.device_name(), "Living Room");
    }

    #[tokio::test]
    async fn tap_boundary_records_sample_count() {
        let (tap, rx) = tap().await;
        tap.begin_stream(None);
        let generation = tap.stream_generation();
        tap.add_samples(441_000, 44_100);
        tap.mark_boundary(generation);
        tap.defer_advance(json!({"trackId": 2}));
        tap.add_samples(1_000, 44_100);
        tap.stream_ended(generation);
        tap.stream_ended(generation);

        new_stream(rx.try_recv().unwrap());
        assert_eq!(
            rx.try_recv().unwrap(),
            TapEvent::Boundary {
                sample: 441_000,
                payload: json!({"trackId": 2})
            }
        );
        assert_eq!(
            rx.try_recv().unwrap(),
            TapEvent::Ended {
                total_samples: 442_000
            }
        );
        assert!(rx.try_recv().is_err(), "a stream ends once");
        assert_eq!(tap.samples_out(), 442_000);
    }

    #[tokio::test]
    async fn boundaries_pair_marks_and_advances_in_order() {
        let (tap, rx) = tap().await;
        tap.begin_stream(None);
        new_stream(rx.try_recv().unwrap());
        let generation = tap.stream_generation();
        tap.defer_advance(json!({"trackId": 2}));
        tap.add_samples(10_000, 44_100);
        assert!(rx.try_recv().is_err(), "an advance waits for its mark");
        tap.mark_boundary(generation);
        tap.add_samples(3_000, 44_100);
        tap.mark_boundary(generation);
        tap.mark_boundary(generation - 1);
        tap.defer_advance(json!({"trackId": 3}));
        let boundary = |event| match event {
            TapEvent::Boundary { sample, payload } => (sample, payload),
            other => panic!("expected Boundary, got {other:?}"),
        };
        assert_eq!(
            boundary(rx.try_recv().unwrap()),
            (10_000, json!({"trackId": 2}))
        );
        assert_eq!(
            boundary(rx.try_recv().unwrap()),
            (13_000, json!({"trackId": 3}))
        );
        assert!(rx.try_recv().is_err(), "a stale stream's mark is ignored");
    }

    #[tokio::test]
    async fn each_stream_opens_with_its_own_start() {
        let (tap, rx) = tap().await;
        let cd = StreamFormat {
            sample_rate: 44_100,
            bit_depth: 16,
        };
        let hires = StreamFormat {
            sample_rate: 96_000,
            bit_depth: 24,
        };
        let first = StreamStart {
            format: Some(cd),
            start_secs: 12.0,
            track_id: 7,
        };
        let second = StreamStart {
            format: Some(hires),
            start_secs: 40.0,
            track_id: 8,
        };

        assert_eq!(tap.begin_stream(Some(first)), Some(cd));
        let (first_path, f, start, id) = new_stream(rx.try_recv().unwrap());
        assert!(first_path.starts_with("/cast/"));
        assert_eq!((f, start, id), (Some(cd), 12.0, Some(7)));

        tap.add_samples(500, 44_100);
        assert_eq!(tap.begin_stream(Some(second)), Some(hires));
        let (second_path, f, start, id) = new_stream(rx.try_recv().unwrap());
        assert_ne!(first_path, second_path);
        assert_eq!((f, start, id), (Some(hires), 40.0, Some(8)));
        assert_eq!(tap.samples_out(), 0);

        assert_eq!(tap.begin_stream(None), None);
        let (_, f, start, id) = new_stream(rx.try_recv().unwrap());
        assert_eq!((f, start, id), (None, 0.0, None));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn tap_pcm_reaches_stream_as_flac() {
        let (tap, rx) = tap().await;
        tap.begin_stream(None);
        let (path, ..) = new_stream(rx.try_recv().unwrap());
        let pusher = Arc::clone(&tap);
        tokio::task::spawn_blocking(move || {
            push(&pusher, 30_000);
            push(&pusher, 14_100);
            pusher.stream_ended(pusher.stream_generation());
        })
        .await
        .unwrap();

        let flac = fetch(tap.server.port(), &path).await;
        assert_eq!(decoded_frames(flac), 44_100);
        assert_eq!(tap.samples_out(), 44_100);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn lead_gate_releases_when_client_disconnects() {
        let (tap, rx) = tap().await;
        tap.begin_stream(None);
        let (path, ..) = new_stream(rx.try_recv().unwrap());
        push(&tap, 44_100);
        let mut resp = http()
            .get(format!("http://127.0.0.1:{}{path}", tap.server.port()))
            .send()
            .await
            .unwrap();
        assert!(resp.chunk().await.unwrap().is_some());

        tap.add_samples(44_100 * 11, 44_100);
        let done = spawn_push(&tap, tap.stream_generation(), 16);
        assert!(done.recv_timeout(Duration::from_millis(200)).is_err());
        drop(resp);
        let released =
            tokio::task::spawn_blocking(move || done.recv_timeout(Duration::from_secs(5)).is_ok());
        assert!(released.await.unwrap());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn blocked_push_does_not_leak_into_next_stream() {
        let (tap, rx) = tap().await;
        tap.begin_stream(None);
        new_stream(rx.try_recv().unwrap());
        let old = tap.stream_generation();
        tap.add_samples(44_100 * 11, 44_100);
        let done = spawn_push(&tap, old, 20_000);
        assert!(done.recv_timeout(Duration::from_millis(200)).is_err());

        tap.begin_stream(None);
        let (path, ..) = new_stream(rx.try_recv().unwrap());
        done.recv_timeout(Duration::from_secs(5)).unwrap();
        tap.push_pcm(old, &pcm(20_000), &raw_caps());
        let pusher = Arc::clone(&tap);
        tokio::task::spawn_blocking(move || {
            push(&pusher, 10_000);
            pusher.stream_ended(pusher.stream_generation());
        })
        .await
        .unwrap();
        assert_eq!(
            decoded_frames(fetch(tap.server.port(), &path).await),
            10_000
        );
    }

    #[tokio::test]
    async fn lead_gate_blocks_until_device_catches_up() {
        let (tap, _rx) = tap().await;
        tap.begin_stream(None);
        tap.began_ago(Duration::from_secs(5));
        tap.add_samples(44_100 * 11, 44_100);
        let done = spawn_push(&tap, tap.stream_generation(), 16);
        assert!(done.recv_timeout(Duration::from_millis(200)).is_err());
        tap.set_device_secs(2.0);
        done.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    /// A device cannot have played more than the time since its stream began:
    /// a position past that must not let the whole queue be encoded ahead.
    #[tokio::test]
    async fn a_position_ahead_of_the_clock_keeps_the_gate_shut() {
        let (tap, _rx) = tap().await;
        tap.begin_stream(None);
        tap.add_samples(44_100 * 11, 44_100);
        let done = spawn_push(&tap, tap.stream_generation(), 16);
        tap.set_device_secs(1e9);
        assert!(done.recv_timeout(Duration::from_millis(300)).is_err());
        tap.close();
    }

    #[tokio::test]
    async fn a_position_that_is_no_number_is_ignored() {
        let (tap, _rx) = tap().await;
        tap.begin_stream(None);
        tap.began_ago(Duration::from_secs(60));
        tap.add_samples(44_100 * 11, 44_100);
        let done = spawn_push(&tap, tap.stream_generation(), 16);
        for bad in [f64::NAN, f64::INFINITY] {
            tap.set_device_secs(bad);
            assert!(done.recv_timeout(Duration::from_millis(200)).is_err());
        }
        tap.set_device_secs(2.0);
        done.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[tokio::test]
    async fn lead_gate_open_within_the_lead() {
        let (tap, _rx) = tap().await;
        tap.begin_stream(None);
        spawn_push(&tap, tap.stream_generation(), 16)
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
    }

    #[tokio::test]
    async fn close_releases_gate() {
        let (tap, _rx) = tap().await;
        tap.begin_stream(None);
        tap.add_samples(44_100 * 11, 44_100);
        let done = spawn_push(&tap, tap.stream_generation(), 16);
        assert!(done.recv_timeout(Duration::from_millis(200)).is_err());
        tap.close();
        done.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[tokio::test]
    async fn audio_the_encoder_refuses_is_not_counted() {
        let (tap, _rx) = tap().await;
        tap.begin_stream(None);
        let s32 = gst::Caps::builder("audio/x-raw")
            .field("format", "S32LE")
            .field("layout", "interleaved")
            .field("rate", 44_100i32)
            .field("channels", 2i32)
            .field("channel-mask", gst::Bitmask::new(0x3))
            .build();
        let generation = tap.stream_generation();
        tap.push_pcm(generation, &vec![0; 8 * 1_000], &s32);
        tap.push_pcm(generation, &vec![0; 8 * 1_000], &s32);
        assert_eq!(tap.samples_out(), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn feed_status_follows_the_current_stream() {
        let (tap, rx) = tap().await;
        assert!(!tap.stream_fetched() && !tap.stream_connected());
        tap.begin_stream(None);
        let (path, ..) = new_stream(rx.try_recv().unwrap());
        assert!(!tap.stream_fetched() && !tap.stream_abandoned());

        let mut resp = http()
            .get(format!("http://127.0.0.1:{}{path}", tap.server.port()))
            .send()
            .await
            .unwrap();
        assert!(tap.stream_fetched() && tap.stream_connected());
        tap.stream_ended(tap.stream_generation());
        while resp.chunk().await.unwrap().is_some() {}
        drop(resp);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while tap.stream_connected() && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(tap.stream_fetched() && !tap.stream_connected());
        assert!(!tap.stream_abandoned(), "an ended stream was not abandoned");

        tap.abandon_stream();
        assert!(tap.stream_abandoned());
        tap.begin_stream(None);
        assert!(!tap.stream_fetched() && !tap.stream_abandoned());
    }

    #[tokio::test]
    async fn abandon_releases_blocked_push() {
        let (tap, _rx) = tap().await;
        tap.begin_stream(None);
        let generation = tap.stream_generation();
        tap.add_samples(44_100 * 11, 44_100);
        let done = spawn_push(&tap, generation, 16);
        assert!(done.recv_timeout(Duration::from_millis(200)).is_err());
        tap.abandon_stream();
        done.recv_timeout(Duration::from_secs(5)).unwrap();

        let before = tap.samples_out();
        spawn_push(&tap, generation, 1_000)
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        assert_eq!(
            tap.samples_out(),
            before,
            "an abandoned stream takes no audio"
        );
    }
}
