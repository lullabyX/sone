use crate::cast::rules::StreamFormat;
use crate::cast::tap::{CastTap, StreamStart};
use crate::eq::engine::{add_normal_eq, EqProcessor, EqSlot, SampleFormat};
use crate::eq::hub::{Equalizer, Playing};
use crate::error::SoneError;
use crate::signal_path::SignalPathTracker;
use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app as gst_app;
use serde::Serialize;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use tauri::Emitter;

mod dac;
mod depth;
mod handoff;

use dac::Dac;

/// Where the audio threads send events for the interface.
#[derive(Clone)]
#[allow(clippy::type_complexity)]
pub struct EventSink(Arc<dyn Fn(&str, serde_json::Value) + Send + Sync>);

impl EventSink {
    pub fn app(handle: tauri::AppHandle) -> Self {
        Self(Arc::new(move |event, payload| {
            handle.emit(event, payload).ok();
        }))
    }

    /// Same shape as tauri's `emit`, so call sites keep their text.
    pub fn emit<S: Serialize>(&self, event: &str, payload: S) -> Result<(), ()> {
        (self.0)(event, serde_json::to_value(payload).map_err(drop)?);
        Ok(())
    }
}

/// Read the real GStreamer registry.
///
/// `gst::init()` is idempotent, and `main.rs` sets `GST_PLUGIN_PATH` before
/// `run()`, so calling this from `AppState::new` sees the same registry the
/// audio thread will. Note this adds a registry scan to the startup path,
/// where today `gst::init()` runs only on the audio thread.
pub fn probe_host_caps() -> crate::proxy::HostCaps {
    if let Err(e) = gst::init() {
        // A registry that cannot be read is not a reason to assume the best.
        // Reporting nothing present makes `route()` refuse the audio
        // capabilities, so the user is told rather than played unproxied.
        log::error!("[audio] GStreamer init failed; reporting no audio capability: {e}");
        return crate::proxy::HostCaps {
            has_dashdemux: false,
            has_curlhttpsrc: false,
            gst_version: (0, 0, 0),
        };
    }
    let (major, minor, micro, _nano) = gst::version();
    crate::proxy::HostCaps {
        has_dashdemux: gst::ElementFactory::find("dashdemux").is_some(),
        has_curlhttpsrc: gst::ElementFactory::find("curlhttpsrc").is_some(),
        gst_version: (major, minor, micro),
    }
}

/// Which audio tier a pipeline is playing. Both build sites already carry
/// `is_dash`, so nothing re-sniffs the URI — one source of truth.
fn capability_of(is_dash: bool) -> crate::proxy::Capability {
    if is_dash {
        crate::proxy::Capability::Dash
    } else {
        crate::proxy::Capability::Lossy
    }
}

/// The audio thread's proxy decision, held as settings plus capabilities so a
/// refusal stays a refusal.
///
/// Deliberately NOT a stored `Route`. A `Route` has two states and the answer
/// has three: proxied, direct, and refused. Collapsing the third into
/// `Route::NoProxy` is the defect the spec's stage 1a calls out by name, and
/// it would let a blocked tier stream on the user's own address.
#[derive(Clone)]
struct AudioProxy {
    settings: crate::ProxySettings,
    caps: crate::proxy::HostCaps,
    /// A bypass list that was in the environment at launch and stayed there.
    /// Read once from the process-global recorded in `main.rs`, then carried
    /// per-instance so the tests can set it without touching a `OnceLock`.
    launch_bypass: bool,
}

impl AudioProxy {
    fn new(settings: crate::ProxySettings, caps: crate::proxy::HostCaps) -> Self {
        Self {
            settings,
            caps,
            launch_bypass: crate::proxy::launch_bypass_was_set(),
        }
    }

    /// Test-only override. Production always takes the launch-time value;
    /// nothing may call `remember_launch_bypass` from a test, because it is a
    /// `OnceLock` shared by every test in the process and the first call wins
    /// for all of them.
    ///
    /// Compiled unconditionally rather than gated on the test cfg: that
    /// attribute is the anchor `audio_rs_production_source` splits this file
    /// on, and a second one partway up would move the boundary here and
    /// silently stop guarding every line below it. The attribute below keeps
    /// the dead-code check live in test builds, where the method is used.
    #[cfg_attr(not(test), allow(dead_code))]
    fn with_launch_bypass(mut self, v: bool) -> Self {
        self.launch_bypass = v;
        self
    }

    fn route_for(
        &self,
        c: crate::proxy::Capability,
    ) -> Result<crate::proxy::Route, crate::proxy::BlockReason> {
        let plan = crate::proxy::plan(&self.settings, &self.caps)
            .map_err(|e| crate::proxy::BlockReason::new(&e.to_string()))?;

        // After the `Direct` check, never before it. `Direct` hands routing
        // back to the system, bypass list included, so a user with no proxy
        // configured and an ambient `no_proxy` must keep playing.
        //
        // The mechanism this guards against is `curlhttpsrc`: it reads
        // `no_proxy` when the element is constructed and forwards it as
        // CURLOPT_NOPROXY, which beats the `proxy` property we set, and the
        // variable cannot be removed once GTK's threads exist — so only a
        // restart clears it.
        //
        // The refusal is deliberately WIDER than that mechanism, and this is
        // the note that says so rather than a claim the two line up. Curl wins
        // source selection only while credentials are in play
        // (`promote_curl_source` restores its rank otherwise), and F6 records
        // `souphttpsrc` as immune to `no_proxy` — so a credential-free proxy
        // would in all likelihood route correctly through soup. It is refused
        // regardless, because nothing here verifies which factory will win at
        // build time: the rank is process-global, this module mutates it, and
        // the spec chose fail-closed over an argument about autoplugging.
        if self.launch_bypass && !matches!(plan, crate::proxy::ProxyPlan::Direct) {
            return Err(crate::proxy::BlockReason::new(
                "a proxy bypass list was set in the environment when SONE \
                 started; restart SONE to route audio through the proxy",
            ));
        }

        plan.route(c, &self.caps)
    }
}

/// Whether a settings change alters what the audio thread may do.
///
/// Compares the `Result` across **both** capabilities. Three reasons, each of
/// which broke an earlier draft:
///
/// 1. "no proxy" and "blocked" are different answers that a bare `Route` cannot
///    tell apart, and the transition between them must force a teardown.
/// 2. Below GStreamer 1.26.10 every credentialed proxy leaves `Lossy` permanently
///    `Err`, and `BlockReason` carries no host — so two different proxies produce
///    byte-identical refusals there. Comparing only `Lossy` would report "no
///    change" when the user switches proxies mid-track; the `Dash` arm is what
///    catches it.
/// 3. Checking both removes the need to know which tier is playing — the worker
///    does not retain one, and inventing it was how the draft went wrong.
///
/// Strictly conservative: a spurious teardown costs one rebuild at the saved
/// position, and nothing else.
fn audio_route_differs(before: &AudioProxy, after: &AudioProxy) -> bool {
    [
        crate::proxy::Capability::Lossy,
        crate::proxy::Capability::Dash,
    ]
    .into_iter()
    .any(|c| before.route_for(c) != after.route_for(c))
}

/// The HTTP source elements this application can configure. Anything else the
/// hook sees — the `data:` URI source for a manifest, decoders, queues — is
/// left alone, because `set_property` panics on a property an element lacks.
const HTTP_SOURCE_FACTORIES: [&str; 2] = ["curlhttpsrc", "souphttpsrc"];

/// Apply one `Route` to one HTTP source element.
fn apply_route_to_source(source: &gst::Element, route: &crate::proxy::Route) {
    let Some(factory) = source.factory().map(|f| f.name().to_string()) else {
        return;
    };
    if !HTTP_SOURCE_FACTORIES.contains(&factory.as_str()) {
        return;
    }

    // `NoProxy` means the system's own configuration applies; these elements
    // read the environment themselves, so setting nothing is correct here.
    let crate::proxy::Route::Via { uri, creds } = route else {
        return;
    };

    source.set_property("proxy", uri);

    if let Some(c) = creds {
        source.set_property("proxy-id", &c.user);
        source.set_property("proxy-pw", &c.pass);
    }

    if factory == "curlhttpsrc" {
        // Both are `gint` on this element — a `u32` panics. Its defaults of 0
        // and -1 mean a dead-but-reachable proxy never produces a bus error.
        source.set_property("timeout", 15i32);
        source.set_property("retries", 3i32);
    }
}

/// Watch a whole pipeline for HTTP sources and configure each as it appears.
///
/// Pipeline-level rather than per-`uridecodebin`: the gapless path adds a second
/// branch later, and a per-element hook was measured leaving that branch's
/// source direct. One track also yields more than one source — a manifest
/// source and a per-stream segment source — so this must not be one-shot.
///
/// Takes the `Route` by value: the route is decided once, before the pipeline
/// exists, so the handler never locks on the streaming thread (the spec measured
/// a 13x preroll cost for a mutex here).
///
/// The captured value is therefore a snapshot. A pipeline that outlives a
/// settings change keeps it until `SetProxySettings` tears that pipeline down
/// and rebuilds it — this hook does not re-point a live source, and nothing
/// here should be read as claiming it does.
fn watch_pipeline_sources(pipeline: &gst::Pipeline, route: crate::proxy::Route) {
    pipeline.connect_deep_element_added(move |_pipeline, _bin, element| {
        // Check the factory first: this fires for every element in the graph.
        let is_source = element
            .factory()
            .map(|f| HTTP_SOURCE_FACTORIES.contains(&f.name().as_str()))
            .unwrap_or(false);
        if is_source {
            apply_route_to_source(element, &route);
        }
    });
}

/// Whether the element GStreamer would autoplug for an https URI is one this
/// application knows how to point at a proxy.
///
/// `apply_route_to_source` skips any factory outside `HTTP_SOURCE_FACTORIES`,
/// and for a *source* "skipped" means "unproxied". The allowlist is exhaustive
/// on a stock system, but which factory wins is decided by process-global rank,
/// which this very module mutates. Rather than trust that, ask — and let the
/// build sites refuse when the answer is no.
fn http_source_is_configurable() -> bool {
    let Ok(element) =
        gst::Element::make_from_uri(gst::URIType::Src, "https://example.invalid/probe", None)
    else {
        return false;
    };
    element
        .factory()
        .map(|f| HTTP_SOURCE_FACTORIES.contains(&f.name().as_str()))
        .unwrap_or(false)
}

/// Prefer the curl source only while credentials are in play.
///
/// Not optional: the soup source never answers a proxy's authentication
/// challenge on a CONNECT tunnel, and every streamed segment is HTTPS.
fn promote_curl_source(route: &crate::proxy::Route, original: Option<gst::Rank>) {
    let Some(factory) = gst::ElementFactory::find("curlhttpsrc") else {
        return;
    };
    if matches!(route, crate::proxy::Route::Via { creds: Some(_), .. }) {
        factory.set_rank(gst::Rank::PRIMARY + 100);
    } else if let Some(rank) = original {
        factory.set_rank(rank);
    }
}

type Reply<T> = mpsc::Sender<T>;

#[derive(Debug, Clone, Serialize)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
}

// ── PCM types ──────────────────────────────────────────────────────────

/// Raw PCM chunk from GStreamer appsink
struct AudioChunk {
    data: Vec<u8>,
    format: PcmFormat,
    generation: u64,
}

#[derive(Clone, Debug, PartialEq)]
struct PcmFormat {
    sample_rate: u32,
    channels: u32,
    gst_format: String,
    bytes_per_sample: u32,
}

// NOTE (2b): the old `NextTrack` / `PendingAdvance` slot structs (used by the
// 2a `about-to-finish` machinery) were removed in 2b-A1.

/// 2b-A2: the prerolled next-track branch. Built on the attach executor thread
/// and stored in the shared `Arc<Mutex<Option<NextBinState>>>` that the worker
/// (dedup/replace/gating), the executor (attach/detach), and the notify
/// handler (2b-A3 advance) all read.
struct NextBinState {
    /// The branch id stamped into both element names (`branch_element_name`).
    id: u64,
    /// The legacy `uridecodebin` for the next track. Linked through
    /// `branch_queue` → `concat sink_1`. Owned here so detach can null + remove it.
    bin: gst::Element,
    /// The per-branch upstream queue (C1) decoupling this decoder from concat's
    /// gate so it pre-buffers while the current track plays.
    branch_queue: gst::Element,
    /// The URI this branch is decoding. Read on promotion so the worker's
    /// `current_uri` follows a gapless advance — without it a route change after
    /// an advance would re-issue the previous track.
    uri: String,
    track_id: u64,
    qid: String,
    // Read by HandleGaplessAdvance to apply gain + emit `track-advanced` on the switch.
    norm_gain: f64,
    replay_gain: f64,
    peak_amplitude: f64,
}

/// Every decoder branch gets a process-unique id, stamped into the names of its
/// `uridecodebin` and branch queue so an error can be traced to its branch.
fn new_branch_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn branch_element_name(id: u64, part: &str) -> String {
    format!("sone-branch-{id}-{part}")
}

fn branch_id_of(element: &gst::Element) -> Option<u64> {
    element
        .name()
        .strip_prefix("sone-branch-")?
        .split('-')
        .next()?
        .parse()
        .ok()
}

/// Where an error was posted from, resolved in the posting thread while the
/// element is still in the tree (uridecodebin drops its old source on re-setup).
#[derive(Debug, Clone, Copy, PartialEq)]
enum ErrorOrigin {
    /// Inside one decoder branch.
    Branch(u64),
    /// The pipeline itself, the shared chain, or an unnamed source.
    Shared,
    /// An element already removed from the pipeline.
    Detached,
}

fn error_origin(pipeline: &gst::Pipeline, src: Option<&gst::Object>) -> ErrorOrigin {
    let pipeline = pipeline.upcast_ref::<gst::Object>();
    let Some(mut cur) = src.cloned() else {
        return ErrorOrigin::Shared;
    };
    loop {
        if &cur == pipeline {
            return ErrorOrigin::Shared;
        }
        match cur.parent() {
            None => return ErrorOrigin::Detached,
            Some(parent) if &parent == pipeline => {
                return match cur.downcast_ref::<gst::Element>().and_then(branch_id_of) {
                    Some(id) => ErrorOrigin::Branch(id),
                    None => ErrorOrigin::Shared,
                };
            }
            Some(parent) => cur = parent,
        }
    }
}

/// A start position a `PlayUrl` has yet to land; see `pending_start`.
#[derive(Clone, Copy)]
struct PendingStart {
    token: u64,
    secs: f32,
    /// When the seek to `secs` was accepted. The position query reads nothing
    /// until the pipeline has prerolled at the new position, so the target is
    /// still what gets reported until then.
    seeked_at: Option<std::time::Instant>,
}

/// Why playback failed, as far as the pipeline can tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ErrorCause {
    /// Downloading the stream failed: no connection, or one that dropped.
    Network,
    /// The stream ended well before the track did. A server or proxy that
    /// answers a segment request with an HTTP error makes `dashdemux` give up
    /// and post a normal end of stream, not an error.
    EndedEarly,
    /// Decoding, the output device, or anything else.
    Other,
}

impl ErrorCause {
    fn as_str(self) -> &'static str {
        match self {
            ErrorCause::Network => "network",
            ErrorCause::EndedEarly => "ended_early",
            ErrorCause::Other => "other",
        }
    }

    fn of_error(src: Option<&gst::Object>, message: &str, debug: &str) -> Self {
        if is_stream_error(src, message, debug) {
            ErrorCause::Network
        } else {
            ErrorCause::Other
        }
    }
}

/// A stream that ends this far short of its own duration did not play out.
const EARLY_END_MARGIN_SECS: f64 = 5.0;

/// Whether an end of stream at `position_secs` came before the track's end.
/// An unknown duration never counts: there is nothing to measure against.
fn ended_early(position_secs: f64, duration: Option<gst::ClockTime>) -> bool {
    duration.is_some_and(|d| d.nseconds() as f64 / 1e9 - position_secs > EARLY_END_MARGIN_SECS)
}

/// Streams that are not the whole track (30-second previews). What duration
/// their manifests declare is not established, so they are never measured.
static PARTIAL_STREAMS: Mutex<std::collections::VecDeque<u64>> =
    Mutex::new(std::collections::VecDeque::new());

fn stream_key(uri: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    uri.hash(&mut hasher);
    hasher.finish()
}

/// Marks `uri` as a stream that ends before its track does by design.
pub fn note_partial_stream(uri: &str) {
    let mut seen = PARTIAL_STREAMS.lock().unwrap_or_else(|p| p.into_inner());
    if seen.len() >= 64 {
        seen.pop_front();
    }
    seen.push_back(stream_key(uri));
}

fn is_partial_stream(uri: &str) -> bool {
    PARTIAL_STREAMS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains(&stream_key(uri))
}

/// Reports a branch whose stream ends well short of its own duration, and
/// holds that end of stream back: let through, concat would finish the track
/// on it or move on to the next one, and either reads as a track played out.
fn watch_branch_end(
    id: u64,
    uri: &str,
    udb: &gst::Element,
    branch_queue: &gst::Element,
    pipeline: &gst::Pipeline,
    worker: mpsc::Sender<AudioCommand>,
) {
    if is_partial_stream(uri) {
        return;
    }
    let Some(src) = branch_queue.static_pad("src") else {
        return;
    };
    // End of the last buffer through, in running order since the last flush.
    const NONE: u64 = u64::MAX;
    let last_end = Arc::new(AtomicU64::new(NONE));
    let seen = Arc::clone(&last_end);
    src.add_probe(gst::PadProbeType::BUFFER, move |_pad, info| {
        if let Some(pts) = info.buffer().and_then(|b| Some(b.pts()? + b.duration().unwrap_or_default())) {
            seen.store(pts.nseconds(), Ordering::Relaxed);
        }
        gst::PadProbeReturn::Ok
    });
    let udb = udb.downgrade();
    let pipeline = pipeline.downgrade();
    // The worker's sender is not `Sync`; the probe may run on any thread.
    let worker = Mutex::new(worker);
    src.add_probe(
        gst::PadProbeType::EVENT_DOWNSTREAM | gst::PadProbeType::EVENT_FLUSH,
        move |pad, info| {
            let Some(event) = info.event() else {
                return gst::PadProbeReturn::Ok;
            };
            match event.view() {
                // Nothing has come through since a seek: no position to judge by.
                gst::EventView::FlushStop(..) => last_end.store(NONE, Ordering::Relaxed),
                gst::EventView::Eos(..) => {
                    let end = last_end.load(Ordering::Relaxed);
                    let end = (end != NONE).then(|| gst::ClockTime::from_nseconds(end));
                    // With nothing through since the start or a seek, the
                    // stream stopped where its segment begins.
                    let position = pad
                        .sticky_event::<gst::event::Segment>(0)
                        .and_then(|e| {
                            let seg = e.segment().downcast_ref::<gst::ClockTime>()?;
                            seg.to_stream_time(end.or(seg.start())?)
                        })
                        .or(end)
                        .map(|t| t.nseconds() as f64 / 1e9);
                    let duration = udb
                        .upgrade()
                        .and_then(|udb| udb.query_duration::<gst::ClockTime>());
                    if let Some(position) = position.filter(|p| ended_early(*p, duration)) {
                        let message = format!(
                            "Stream ended early at {position:.1}s of {:.1}s",
                            duration.map_or(0.0, |d| d.nseconds() as f64 / 1e9)
                        );
                        log::error!("[audio] branch {id}: {message}");
                        let _ = worker.lock().unwrap_or_else(|p| p.into_inner()).send(
                            AudioCommand::PipelineError {
                                pipeline: pipeline.clone(),
                                origin: ErrorOrigin::Branch(id),
                                message,
                                debug: String::new(),
                                cause: ErrorCause::EndedEarly,
                            },
                        );
                        return gst::PadProbeReturn::Drop;
                    }
                }
                _ => {}
            }
            gst::PadProbeReturn::Ok
        },
    );
}

/// Whether an error came from downloading the stream rather than from decoding
/// or the output: an HTTP source, or the DASH demuxer, which re-posts its own
/// source's errors as its own. A format mismatch reported by a source is not a
/// download failure.
fn is_stream_error(src: Option<&gst::Object>, message: &str, debug: &str) -> bool {
    if message.contains("not-negotiated") || debug.contains("not-negotiated") {
        return false;
    }
    let mut cur = src.cloned();
    while let Some(obj) = cur {
        let factory = obj
            .downcast_ref::<gst::Element>()
            .and_then(|e| e.factory())
            .map(|f| f.name().to_string());
        if let Some(name) = factory {
            if HTTP_SOURCE_FACTORIES.contains(&name.as_str())
                || name == "dashdemux"
                || name == "dashdemux2"
            {
                return true;
            }
        }
        cur = obj.parent();
    }
    false
}

/// Re-applies what the user last asked for. Any child ERROR latches a failed
/// state return on the bin, after which a flushing seek never completes; a new
/// `set_state` clears it. The reported state can't stand in for the wanted
/// one: while a next branch prerolls the pipeline reads PAUSED as it plays.
fn reapply_wanted_state(pipeline: &gst::Pipeline, playing: bool) {
    let target = if playing {
        gst::State::Playing
    } else {
        gst::State::Paused
    };
    if let Err(e) = pipeline.set_state(target) {
        log::warn!("[audio] re-applying {target:?} failed: {e}");
    }
}

/// Jobs for the serialized attach/detach executor thread (C3). Pad-slot
/// operations on `concat` must never race, so they are all funneled through
/// this single thread's mpsc. The worker dispatches and returns immediately;
/// the executor does the blocking `pipeline.add` / `sync_state_with_parent` /
/// `set_state(Null)` work off the worker thread.
enum AttachJob {
    /// Build a second `uridecodebin → branch_queue → concat sink_1`, preroll it,
    /// and store the resulting `NextBinState` into the shared slot.
    Attach {
        pipeline: gst::Pipeline,
        concat: gst::Element,
        /// The `route_generation` the target pipeline was built under — i.e.
        /// the route its `watch_pipeline_sources` hook applies. The executor
        /// compares it against the current generation and refuses when they
        /// differ: the hook is what actually configures this branch's source,
        /// so a pipeline older than the route would fetch the next track on
        /// the route the user just replaced.
        build_generation: u64,
        /// The branch id; stored only while it is still the wanted next branch.
        id: u64,
        uri: String,
        is_dash: bool,
        track_id: u64,
        qid: String,
        norm_gain: f64,
        replay_gain: f64,
        peak_amplitude: f64,
    },
    /// Tear down a specific bin (+ its branch queue): set Null, release the
    /// concat request pad whose peer is the queue, and remove from the pipeline.
    /// Captured `pipeline`/`concat` clones are Normal-only (per C5 — the worker
    /// never dispatches this on DirectAlsa).
    Detach {
        pipeline: gst::Pipeline,
        concat: gst::Element,
        bin: gst::Element,
        branch_queue: gst::Element,
    },
}

/// Commands to the ALSA writer thread
enum WriterCommand {
    Data(AudioChunk),
    EndOfTrack {
        emit_finished: bool,
        generation: u64,
    },
    /// The format, and the generation it was sent in.
    FormatHint(PcmFormat, u64),
    Resampling { from: u32, to: u32, generation: u64 },
    PendingPromotion { from: String, generation: u64 },
    Flush,
    /// A seek's flush: drops what the device holds and nothing queued. The
    /// generation tells pre-seek audio from the audio the seek asked for.
    SeekFlush,
    Shutdown,
}

const WRITER_SEND_POLL: std::time::Duration = std::time::Duration::from_millis(50);

/// Hands a chunk to the writer, waiting while it is busy but giving up once
/// this pipeline is being torn down. A plain blocking send here stalls the
/// pipeline's state change forever behind a writer that is not reading (#233).
/// Keyed on teardown, not the generation: a seek bumps the generation while
/// the pipeline keeps running, and giving up there pauses the stream.
fn send_chunk(
    tx: &crossbeam_channel::Sender<WriterCommand>,
    chunk: AudioChunk,
    closing: &AtomicBool,
    poll: std::time::Duration,
) -> Result<(), gst::FlowError> {
    let mut cmd = WriterCommand::Data(chunk);
    loop {
        match tx.send_timeout(cmd, poll) {
            Ok(()) => return Ok(()),
            Err(crossbeam_channel::SendTimeoutError::Disconnected(_)) => {
                return Err(gst::FlowError::Error)
            }
            Err(crossbeam_channel::SendTimeoutError::Timeout(back)) => {
                if closing.load(Ordering::Acquire) {
                    return Err(gst::FlowError::Flushing);
                }
                cmd = back;
            }
        }
    }
}

const WRITER_SHUTDOWN_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(500);

/// Stops an ALSA writer without ever blocking past `timeout`. The stop flag is
/// authoritative: a Shutdown can be refused by a full queue, and the bus
/// watcher's sender means the writer never sees a disconnect. A writer still
/// running at the deadline is handed back.
fn shutdown_writer(
    tx: Option<crossbeam_channel::Sender<WriterCommand>>,
    handle: Option<JoinHandle<()>>,
    stop: Option<Arc<AtomicBool>>,
    paused: &AtomicBool,
    timeout: std::time::Duration,
) -> Option<JoinHandle<()>> {
    if let Some(stop) = &stop {
        stop.store(true, Ordering::Release);
    }
    paused.store(false, Ordering::Release);
    if let Some(tx) = &tx {
        let _ = tx.try_send(WriterCommand::Shutdown);
    }
    let handle = handle?;
    let deadline = std::time::Instant::now() + timeout;
    while !handle.is_finished() {
        if std::time::Instant::now() >= deadline {
            log::warn!("[audio] writer did not exit within {timeout:?}, leaving it to finish");
            return Some(handle);
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    handle.join().ok();
    None
}

/// Stops the exclusive writer and hands its card back to the sound server.
fn leave_exclusive_output(
    writer_tx: &mut Option<crossbeam_channel::Sender<WriterCommand>>,
    writer_thread: &mut Option<JoinHandle<()>>,
    writer_stop: &mut Option<Arc<AtomicBool>>,
    paused: &AtomicBool,
    lingering_writers: &mut Vec<JoinHandle<()>>,
    release_card: impl FnOnce(),
) {
    lingering_writers.extend(shutdown_writer(
        writer_tx.take(),
        writer_thread.take(),
        writer_stop.take(),
        paused,
        WRITER_SHUTDOWN_TIMEOUT,
    ));
    release_card();
}

fn release_parked_card() {
    #[cfg(target_os = "linux")]
    crate::device_reserve::release_parked();
}

const WRITER_REAP_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(1000);

/// Gives writers that missed their shutdown deadline a bounded chance to exit
/// before the device is opened again. Their stop flag is already set, so a
/// writer stuck in one slow ALSA call leaves as soon as that call returns.
fn reap_lingering_writers(lingering: &mut Vec<JoinHandle<()>>, timeout: std::time::Duration) {
    if lingering.is_empty() {
        return;
    }
    let deadline = std::time::Instant::now() + timeout;
    while lingering.iter().any(|h| !h.is_finished()) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let (done, running): (Vec<_>, Vec<_>) = std::mem::take(lingering)
        .into_iter()
        .partition(|h| h.is_finished());
    for h in done {
        h.join().ok();
    }
    *lingering = running;
    if !lingering.is_empty() {
        log::warn!(
            "[audio] {} previous exclusive writer(s) still running; the device may be busy",
            lingering.len()
        );
    }
}

#[cfg(target_os = "linux")]
#[derive(Debug, PartialEq)]
enum ResumeOutcome {
    Resumed,
    Failed,
    Stopped,
}

/// Waits out a suspended device (`resume` keeps returning EAGAIN until the
/// system wakes), but gives up as soon as the writer is told to stop.
#[cfg(target_os = "linux")]
fn retry_resume(mut resume: impl FnMut() -> Result<(), i32>, stop: &AtomicBool) -> ResumeOutcome {
    loop {
        match resume() {
            Ok(()) => return ResumeOutcome::Resumed,
            Err(libc::EAGAIN) => {
                if stop.load(Ordering::Acquire) {
                    return ResumeOutcome::Stopped;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(_) => return ResumeOutcome::Failed,
        }
    }
}

/// Active playback backend — determines command dispatch.
/// The ALSA writer sender + thread handle live as separate state variables
/// so they persist across PlayUrl calls (track changes keep DAC open).
enum PlaybackBackend {
    /// Normal: full GStreamer pipeline with autoaudiosink.
    /// `concat` sits at the head (per-branch `queue` → concat → chain → sink)
    /// so the next track's decoder can preroll ahead for gapless (2b).
    Normal {
        pipeline: gst::Pipeline,
        concat: gst::Element,
        user_volume_el: Option<gst::Element>,
        norm_volume_el: Option<gst::Element>,
        /// Set when this pipeline plays to a cast device.
        cast: Option<CastLink>,
    },
    /// Exclusive/Bit-perfect: GStreamer decode → appsink, ALSA writer is external
    DirectAlsa {
        pipeline: gst::Pipeline,
        user_volume_el: Option<gst::Element>,
        norm_volume_el: Option<gst::Element>,
        /// This pipeline's appsink gives up waiting on the writer once set.
        sink_closing: Arc<AtomicBool>,
    },
}

impl PlaybackBackend {
    fn user_volume_el(&self) -> Option<&gst::Element> {
        match self {
            PlaybackBackend::Normal { user_volume_el, .. }
            | PlaybackBackend::DirectAlsa { user_volume_el, .. } => user_volume_el.as_ref(),
        }
    }

    fn norm_volume_el(&self) -> Option<&gst::Element> {
        match self {
            PlaybackBackend::Normal { norm_volume_el, .. }
            | PlaybackBackend::DirectAlsa { norm_volume_el, .. } => norm_volume_el.as_ref(),
        }
    }

    /// The backend's GStreamer pipeline. Both variants own a `gst::Pipeline`.
    fn pipeline(&self) -> &gst::Pipeline {
        match self {
            PlaybackBackend::Normal { pipeline, .. }
            | PlaybackBackend::DirectAlsa { pipeline, .. } => pipeline,
        }
    }

    /// The head `concat` element. Normal-only — gapless never runs on
    /// DirectAlsa (the mode gate prevents this path), so calling it on
    /// DirectAlsa is a programming error.
    #[allow(dead_code)]
    fn concat(&self) -> &gst::Element {
        match self {
            PlaybackBackend::Normal { concat, .. } => concat,
            PlaybackBackend::DirectAlsa { .. } => {
                panic!("PlaybackBackend::concat() called on DirectAlsa — gapless is normal-only")
            }
        }
    }
}

// ── Helper functions ───────────────────────────────────────────────────

fn parse_pcm_format(caps: &gst::CapsRef) -> Option<PcmFormat> {
    let s = caps.structure(0)?;
    if !s.name().as_str().starts_with("audio/") {
        return None;
    }
    let format = s.get::<&str>("format").ok()?;
    let rate = s.get::<i32>("rate").ok()? as u32;
    let channels = s.get::<i32>("channels").ok()? as u32;
    let bps = match format {
        "S16LE" => 2,
        "S24LE" => 3,
        "S24_32LE" | "S32LE" | "F32LE" => 4,
        other => {
            log::warn!("[audio] unsupported PCM format: {other}");
            return None;
        }
    };
    Some(PcmFormat {
        sample_rate: rate,
        channels,
        gst_format: format.to_string(),
        bytes_per_sample: bps,
    })
}

#[cfg(target_os = "linux")]
fn gst_format_to_alsa(gst_format: &str) -> alsa::pcm::Format {
    match gst_format {
        "S16LE" => alsa::pcm::Format::S16LE,
        "S24LE" => alsa::pcm::Format::S243LE,
        "S24_32LE" => alsa::pcm::Format::S24LE,
        "S32LE" => alsa::pcm::Format::S32LE,
        "F32LE" => alsa::pcm::Format::FloatLE,
        _ => alsa::pcm::Format::S32LE,
    }
}

#[cfg(target_os = "linux")]
fn alsa_format_to_gst(alsa_fmt: alsa::pcm::Format) -> (&'static str, u32) {
    // Inverse of gst_format_to_alsa. The ALSA/GStreamer 24-bit naming is swapped:
    //   ALSA S24LE  = 24-in-32 container = GStreamer S24_32LE (4 bytes/sample)
    //   ALSA S243LE = packed 24-bit       = GStreamer S24LE   (3 bytes/sample)
    match alsa_fmt {
        alsa::pcm::Format::S32LE => ("S32LE", 4),
        alsa::pcm::Format::S24LE => ("S24_32LE", 4),
        alsa::pcm::Format::S243LE => ("S24LE", 3),
        alsa::pcm::Format::S16LE => ("S16LE", 2),
        alsa::pcm::Format::FloatLE => ("F32LE", 4),
        _ => ("S32LE", 4),
    }
}

/// Converts perceptual linear volume (0.0 to 1.0 from the UI)
/// into an audio amplitude curve (cubic taper, ~50 dB range).
#[inline]
fn slider_to_amplitude(slider_val: f64) -> f64 {
    slider_val.clamp(0.0, 1.0).powi(3)
}

/// Applies a normalization gain across all volume sinks: the GStreamer
/// `norm_vol` element (if present), the local `current_norm_gain` mirror, the
/// combined-volume atom (read by the ALSA writer), and the signal-path tracker.
/// Shared by `SetNormalizationGain` and the gapless `HandleGaplessAdvance` path.
fn apply_normalization_gain(
    gain: f64,
    current_norm_gain: &mut f64,
    norm_volume_el: Option<&gst::Element>,
    combined_vol: &Arc<AtomicU32>,
    current_volume: f64,
    signal_path: &SignalPathTracker,
) {
    *current_norm_gain = gain;
    if let Some(el) = norm_volume_el {
        el.set_property("volume", gain);
    }
    let amp = slider_to_amplitude(current_volume);
    combined_vol.store(((amp * gain) as f32).to_bits(), Ordering::Relaxed);
    signal_path.set_norm_gain_factor(gain as f32);
}

/// Compressed lookahead per stream. DASH buffers after `qtdemux` on timestamped
/// data, so the duration binds there. Progressive bytes carry no timestamps, so
/// the byte budget binds instead. Unset, `buffer-size` falls back to 2 MB.
const STREAM_BUFFER_DURATION_NS: i64 = 30_000_000_000;
/// Covers 30 s of uncompressed 24/192 stereo (34.56 MB), so on DASH the
/// duration, not this, is what binds.
const STREAM_BUFFER_SIZE_BYTES: i32 = 40 * 1024 * 1024;

fn make_stream_decodebin(uri: &str, name: Option<&str>) -> Result<gst::Element, String> {
    let mut builder = gst::ElementFactory::make("uridecodebin")
        .property("uri", uri)
        .property("buffer-duration", STREAM_BUFFER_DURATION_NS)
        .property("buffer-size", STREAM_BUFFER_SIZE_BYTES)
        .property("use-buffering", true);
    if let Some(name) = name {
        builder = builder.name(name);
    }
    builder
        .build()
        .map_err(|e| format!("Failed to create uridecodebin: {e}"))
}

/// 2b-A2: build + preroll the next-track branch on the executor thread.
///
/// Mirrors the first branch's wiring (sink_0): legacy `uridecodebin` →
/// per-branch `queue` → `concat sink_1`. The branch queue (C1) decouples this
/// decoder from concat's back-pressure on the inactive sink pad so it
/// pre-buffers ahead while the current track plays.
///
/// Returns the constructed elements so the caller can stash them in
/// `NextBinState`. On any error the partially-added elements are removed so the
/// pipeline isn't left with a dangling half-attached bin.
fn attach_next_bin(
    pipeline: &gst::Pipeline,
    concat: &gst::Element,
    id: u64,
    uri: &str,
    is_dash: bool,
    worker: &mpsc::Sender<AudioCommand>,
) -> Result<(gst::Element, gst::Element), String> {
    let udb = make_stream_decodebin(uri, Some(&branch_element_name(id, "udb")))?;
    // No route here: this bin joins a pipeline whose `watch_pipeline_sources`
    // hook already configures every HTTP source that appears under it.
    // Same props as the first branch's queue: 15s of decoded reservoir ahead of
    // concat — comfortable cushion against slow-internet rebuffering.
    let branch_queue = gst::ElementFactory::make("queue")
        .name(branch_element_name(id, "queue"))
        .property("max-size-time", 15_000_000_000u64)
        .property("max-size-buffers", 0u32)
        .property("max-size-bytes", 0u32)
        .build()
        .map_err(|e| format!("Failed to create next branch queue: {e}"))?;
    watch_branch_end(id, uri, &udb, &branch_queue, pipeline, worker.clone());

    // Locked until it is linked and prerolled: the worker re-applies the
    // pipeline's state at any time, and that would otherwise bring this branch
    // straight to PLAYING (the not-linked race the preroll below avoids).
    udb.set_locked_state(true);
    branch_queue.set_locked_state(true);
    if let Err(e) = pipeline.add_many([&udb, &branch_queue]) {
        return Err(format!("Failed to add next bin elements: {e}"));
    }

    // Link branch_queue.src → concat sink_1 (sink_0 is taken by the first
    // branch, so this request deterministically gets sink_1).
    let concat_sink = match concat.request_pad_simple("sink_%u") {
        Some(p) => p,
        None => {
            let _ = pipeline.remove_many([&udb, &branch_queue]);
            return Err("concat refused next sink pad".to_string());
        }
    };
    let queue_src = match branch_queue.static_pad("src") {
        Some(p) => p,
        None => {
            concat.release_request_pad(&concat_sink);
            let _ = pipeline.remove_many([&udb, &branch_queue]);
            return Err("next branch queue has no src pad".to_string());
        }
    };
    if let Err(e) = queue_src.link(&concat_sink) {
        concat.release_request_pad(&concat_sink);
        let _ = pipeline.remove_many([&udb, &branch_queue]);
        return Err(format!("Failed to link next queue→concat: {e}"));
    }

    // uridecodebin(B) → branch_queue (dynamic). Mirror sink_0's pad_added guard:
    // skip already-linked + non-audio pads.
    let branch_queue_weak = branch_queue.downgrade();
    udb.connect_pad_added(move |_src, src_pad| {
        let Some(branch_queue) = branch_queue_weak.upgrade() else {
            return;
        };
        let Some(sink_pad) = branch_queue.static_pad("sink") else {
            return;
        };
        if sink_pad.is_linked() {
            return;
        }
        if let Some(caps) = src_pad.current_caps() {
            if let Some(s) = caps.structure(0) {
                if !s.name().as_str().starts_with("audio/") {
                    return;
                }
            }
        }
        if let Err(e) = src_pad.link(&sink_pad) {
            log::error!("Failed to link next uridecodebin pad: {e:?}");
        }
    });

    // Preroll-before-PLAYING (fixes the `not-linked` race on async/network/DASH
    // sources). Going straight to PLAYING via `sync_state_with_parent` lets the
    // demuxer's streaming thread emit its decoded src pad AND push the first
    // buffer before the `pad_added` handler above links it into `branch_queue` —
    // the buffer hits an unlinked pad and `not-linked` (-1) propagates up to the
    // demuxer ("GstDashDemux: streaming stopped, reason not-linked"). Local files
    // decode instantly so the link always wins, masking the bug.
    //
    // Instead, bring B up to PAUSED only and BLOCK until the async preroll
    // settles (`get_state` returns once the state change is ASYNC-DONE). In
    // PAUSED no data flows past the prerolled pad, so `pad_added` fires and links
    // during preroll — guaranteeing the link is in place before any buffer moves.
    // Only then promote to PLAYING. `concat` back-pressures the inactive sink pad,
    // so the branch holds prerolled and switches in gap-free at sink_0's EOS.
    if let Err(e) = branch_queue.set_state(gst::State::Paused) {
        log::error!("next branch queue set Paused failed: {e}");
    }
    if let Err(e) = udb.set_state(gst::State::Paused) {
        log::error!("next uridecodebin set Paused failed: {e}");
    }
    // Wait for the preroll to complete so pad_added has fired + linked. Bounded
    // so a stalled network source can't hang the executor thread.
    let (ret, cur, pend) = udb.state(gst::ClockTime::from_seconds(15));
    log::debug!(
        "[audio] gapless: next bin preroll state ret={ret:?} cur={cur:?} pend={pend:?}"
    );
    // A failed or still-pending preroll is a dead branch. Stored, concat would
    // switch to it at the boundary and play silence under the next title.
    // Bringing it up anyway would also restart its source for a second try.
    if !matches!(
        ret,
        Ok(gst::StateChangeSuccess::Success | gst::StateChangeSuccess::NoPreroll)
    ) {
        detach_bin(pipeline, concat, &udb, &branch_queue);
        return Err(format!("next track preroll did not complete ({ret:?})"));
    }

    // Preroll done + pad linked: now safe to promote to PLAYING.
    udb.set_locked_state(false);
    branch_queue.set_locked_state(false);
    if let Err(e) = branch_queue.sync_state_with_parent() {
        log::error!("next branch queue sync_state failed: {e}");
    }
    if let Err(e) = udb.sync_state_with_parent() {
        log::error!("next uridecodebin sync_state failed: {e}");
    }
    log::debug!("[audio] gapless: attached next bin (is_dash={is_dash})");

    Ok((udb, branch_queue))
}

/// 2b-A2: tear down a next-track branch on the executor thread.
///
/// Sets the bin + its branch queue to Null, finds the `concat` sink pad whose
/// peer's parent is this bin's queue, unlinks + releases that request pad, then
/// removes both elements from the pipeline. Only ever called with Normal-mode
/// `pipeline`/`concat` clones (the worker gates dispatch — never DirectAlsa, C5).
fn detach_bin(
    pipeline: &gst::Pipeline,
    concat: &gst::Element,
    bin: &gst::Element,
    branch_queue: &gst::Element,
) {
    // Out of the pipeline's state changes first: unlinking makes the branch
    // post not-linked errors, the worker answers those by re-applying the
    // pipeline's state, and an unlocked branch would be brought back up between
    // its NULL and its removal, then left running outside the pipeline.
    bin.set_locked_state(true);
    branch_queue.set_locked_state(true);
    // Order matters. Unlink + release the concat request pad FIRST, BEFORE
    // nulling the bin. The branch queue's src is linked to concat's INACTIVE sink
    // pad, which concat hard-blocks (it only pulls from the active pad). If we
    // null the bin while still linked, its streaming threads are stuck pushing
    // into that blocked pad and the NULL transition can't complete — the
    // `set_state(Null)` call blocks the executor thread indefinitely on a live
    // network source. Releasing the pad first unblocks them so NULL completes.
    let sink_pads: Vec<gst::Pad> = concat
        .sink_pads()
        .into_iter()
        .filter(|pad| {
            pad.peer()
                .and_then(|peer| peer.parent_element())
                .is_some_and(|parent| &parent == branch_queue)
        })
        .collect();
    for pad in sink_pads {
        if let Some(peer) = pad.peer() {
            let _ = peer.unlink(&pad);
        }
        concat.release_request_pad(&pad);
    }

    // Now drive both elements to NULL and BLOCK until the (possibly async)
    // transition actually completes. Removing/dropping an element still mid-
    // transition disposes it in a non-NULL state, which emits GStreamer
    // CRITICALs ("Trying to dispose element … in PLAYING instead of the NULL
    // state") + GST_IS_ELEMENT assertion failures. `get_state` with a bounded
    // timeout guarantees we only `remove_many` once both are truly NULL.
    let _ = bin.set_state(gst::State::Null);
    let _ = branch_queue.set_state(gst::State::Null);
    let (br, bcur, _) = bin.state(gst::ClockTime::from_seconds(10));
    let (qr, qcur, _) = branch_queue.state(gst::ClockTime::from_seconds(10));
    log::debug!(
        "[audio] gapless: next bin NULL wait bin={br:?}/{bcur:?} queue={qr:?}/{qcur:?}"
    );

    let _ = pipeline.remove_many([bin, branch_queue]);
    log::debug!("[audio] gapless: detached next bin");
}

/// 2b-A2: the serialized attach/detach executor loop (C3). One dedicated thread
/// owns this so pad-slot operations on `concat` are strictly ordered and never
/// block the worker command thread. `next_bin` is the shared slot the worker /
/// executor / notify handler (2b-A3) all read.
///
/// `next_wanted` names the branch the worker still wants in the slot. The
/// worker changes it only under the `next_bin` mutex, and this thread stores
/// only under that mutex after checking it, so a branch the worker replaced,
/// cleared or tore down while it prerolled is detached instead of armed.
/// Every detach is reported back so the worker can re-apply the wanted state.
struct ExecutorShared {
    next_bin: Arc<Mutex<Option<NextBinState>>>,
    next_wanted: Arc<AtomicU64>,
    errored_branches: Arc<Mutex<HashSet<u64>>>,
    audio_proxy: Arc<Mutex<AudioProxy>>,
    route_generation: Arc<AtomicU64>,
    worker: mpsc::Sender<AudioCommand>,
}

fn run_attach_executor(job_rx: mpsc::Receiver<AttachJob>, shared: ExecutorShared) {
    let ExecutorShared {
        next_bin,
        next_wanted,
        errored_branches,
        audio_proxy,
        route_generation,
        worker,
    } = shared;
    let detached = |pipeline: &gst::Pipeline| {
        let _ = worker.send(AudioCommand::BranchDetached {
            pipeline: pipeline.downgrade(),
        });
    };
    for job in job_rx {
        match job {
            AttachJob::Attach {
                pipeline,
                concat,
                build_generation,
                id,
                uri,
                is_dash,
                track_id,
                qid,
                norm_gain,
                replay_gain,
                peak_amplitude,
            } => {
                if next_wanted.load(Ordering::Acquire) != id {
                    log::debug!("[audio] gapless: next branch {id} cancelled before preroll");
                    continue;
                }
                // Snapshot before the route is even read: if a settings change
                // lands from here on, this branch is built under a route that is
                // no longer current and must not be armed.
                let generation_at_start = route_generation.load(Ordering::Acquire);
                // The route below is recomputed from the current settings, but
                // it is not what configures this branch: the target pipeline's
                // hook is, and that hook holds the route of `build_generation`.
                // Refuse before `attach_next_bin`, because that call prerolls —
                // up to fifteen seconds of the next track on the old route.
                if build_generation != generation_at_start {
                    log::warn!(
                        "[proxy] refusing to preroll onto a pipeline built under the previous route"
                    );
                    continue;
                }
                let route = {
                    let ap = audio_proxy.lock().unwrap_or_else(|p| p.into_inner());
                    ap.route_for(capability_of(is_dash))
                };
                if let Err(blocked) = route {
                    // A branch we may not proxy is a branch we must not preroll.
                    log::warn!("[proxy] refusing to preroll next track: {}", blocked.cause);
                    continue;
                }

                match attach_next_bin(&pipeline, &concat, id, &uri, is_dash, &worker) {
                    Ok((bin, branch_queue)) => {
                        // Every check and the store happen under ONE hold of the
                        // `next_bin` mutex, the one `SetProxySettings` bumps the
                        // generation under and the worker moves `next_wanted`
                        // under. Split apart, a branch the worker just let go of
                        // could be armed as the next playing track.
                        let mut guard = next_bin.lock().unwrap_or_else(|p| p.into_inner());
                        let errored = errored_branches
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .remove(&id);
                        let refusal = if route_generation.load(Ordering::Acquire)
                            != generation_at_start
                        {
                            Some("prerolled under the previous route")
                        } else if next_wanted.load(Ordering::Acquire) != id {
                            Some("no longer the wanted next track")
                        } else if errored {
                            Some("its stream failed after preroll")
                        } else {
                            None
                        };
                        if let Some(why) = refusal {
                            // A dead branch frees the wanted slot so the same
                            // track can be asked for again.
                            let _ = next_wanted.compare_exchange(
                                id,
                                0,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            );
                            // Already linked to concat, which would switch to it
                            // at the boundary whether or not the slot names it.
                            drop(guard);
                            log::warn!("[audio] gapless: discarding next branch {id}: {why}");
                            detach_bin(&pipeline, &concat, &bin, &branch_queue);
                            detached(&pipeline);
                            continue;
                        }
                        let replaced = guard.replace(NextBinState {
                            id,
                            bin,
                            branch_queue,
                            uri,
                            track_id,
                            qid,
                            norm_gain,
                            replay_gain,
                            peak_amplitude,
                        });
                        drop(guard);
                        if let Some(old) = replaced {
                            detach_bin(&pipeline, &concat, &old.bin, &old.branch_queue);
                            detached(&pipeline);
                        }
                    }
                    Err(e) => {
                        // Non-fatal: the slot stays empty, so the natural track
                        // boundary falls back to playNext. `attach_next_bin`
                        // already took the branch back out.
                        log::warn!("[audio] gapless: attach_next_bin failed: {e}");
                        {
                            let _guard = next_bin.lock().unwrap_or_else(|p| p.into_inner());
                            let _ = next_wanted.compare_exchange(
                                id,
                                0,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            );
                        }
                        errored_branches
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .remove(&id);
                        detached(&pipeline);
                    }
                }
            }
            AttachJob::Detach {
                pipeline,
                concat,
                bin,
                branch_queue,
            } => {
                detach_bin(&pipeline, &concat, &bin, &branch_queue);
                detached(&pipeline);
            }
        }
    }
}

/// Probe which GStreamer format strings an ALSA device supports.
/// Returns a list like `["S32LE", "S24_32LE", "S16LE"]`.
#[cfg(target_os = "linux")]
fn probe_supported_gst_formats(pcm: &alsa::PCM) -> Vec<&'static str> {
    use alsa::pcm::{Format, HwParams};

    let Ok(hwp) = HwParams::any(pcm) else {
        return vec!["S32LE"]; // safe fallback
    };
    let probe: &[(Format, &str)] = &[
        (Format::S32LE, "S32LE"),
        (Format::S24LE, "S24_32LE"),  // ALSA S24LE = GStreamer S24_32LE
        (Format::S243LE, "S24LE"),    // ALSA S243LE = GStreamer S24LE
        (Format::FloatLE, "F32LE"),
        (Format::S16LE, "S16LE"),
    ];
    let supported: Vec<&str> = probe
        .iter()
        .filter(|(f, _)| hwp.test_format(*f).is_ok())
        .map(|(_, name)| *name)
        .collect();
    if supported.is_empty() {
        vec!["S32LE"] // safe fallback
    } else {
        supported
    }
}

/// Pick the bit-perfect capsfilter format for a given source.
/// Priority:
///   1. Pass-through if the DAC supports the source format directly (zero conversion work).
///   2. Narrowest lossless promotion the DAC supports (container widening or, for S24_32LE,
///      shrinking to S24LE which holds the same 24 audio bits in 3 bytes).
///   3. Lossy fallback: DAC's first probed format (widest per probe order).
///      Bit-perfect refuses to play when this would cut a 24-bit source: see `cuts_bit_depth`.
#[cfg(target_os = "linux")]
fn pick_capsfilter_format(source: &str, dac_supported: &[String]) -> String {
    // 1. Pass-through.
    if dac_supported.iter().any(|f| f == source) {
        return source.to_string();
    }
    // 2. Narrowest lossless promotion. audioconvert with dithering=none does pure
    //    integer bit-shift conversions between these formats — no quantization.
    //    S24_32LE → S24LE is safe because audioconvert writes a zero pad byte
    //    upstream; stripping it preserves the 24 audio bits exactly.
    let promotions: &[&str] = match source {
        "S16LE"    => &["S24LE", "S24_32LE", "S32LE"],
        "S24LE"    => &["S24_32LE", "S32LE"],
        "S24_32LE" => &["S24LE", "S32LE"], // S24LE = same 24 bits, narrower container
        _          => &[], // S32LE, F32LE, unknowns: no lossless integer alternative
    };
    if let Some(p) = promotions.iter().find(|p| dac_supported.iter().any(|f| f == *p)) {
        return (*p).to_string();
    }
    // 3. Lossy fallback — DAC's preferred (widest) format.
    dac_supported
        .first()
        .cloned()
        .unwrap_or_else(|| "S32LE".to_string())
}

/// Whether playing `source` on this DAC would drop audio bits. Float sources
/// (decoded AAC) have no fixed bit depth, so they never count. A 32-bit
/// source counts too, real or padded: `depth` finds out which it is.
#[cfg(target_os = "linux")]
fn cuts_bit_depth(source: &str, dac_supported: &[String]) -> bool {
    matches!(source, "S24LE" | "S24_32LE" | "S32LE") && dac_supported.iter().all(|f| f == "S16LE")
}

/// The DAC's best 32- or 24-bit format.
#[cfg(target_os = "linux")]
fn eq_writer_format(dac_supported: &[String]) -> Option<String> {
    ["S32LE", "S24_32LE", "S24LE"]
        .iter()
        .find_map(|wide| dac_supported.iter().find(|f| f == wide).cloned())
}

/// The formats the DAC takes at all of `rates`.
#[cfg(target_os = "linux")]
fn formats_at_every_rate(
    formats: &[&str],
    rates: &[u32],
    takes: impl Fn(&str, u32) -> bool,
) -> Vec<String> {
    formats
        .iter()
        .filter(|f| rates.iter().all(|&rate| takes(f, rate)))
        .map(|f| f.to_string())
        .collect()
}

/// Asked the way `configure_alsa_hwparams` will.
#[cfg(target_os = "linux")]
fn takes_format_at_rate(pcm: &alsa::PCM, format: &str, rate: u32) -> bool {
    use alsa::pcm::{Access, HwParams};

    HwParams::any(pcm).is_ok_and(|hwp| {
        hwp.set_access(Access::RWInterleaved).is_ok()
            && hwp.set_format(gst_format_to_alsa(format)).is_ok()
            && hwp.test_rate(rate).is_ok()
    })
}

/// The formats an exclusive pipeline may deliver. `eq_format` is the
/// equalizer's, if it is active when the pipeline is built.
#[cfg(target_os = "linux")]
fn exclusive_formats(dac: &[String], bit_perfect: bool, eq_format: Option<&str>) -> Vec<String> {
    match eq_format {
        Some(wide) if !bit_perfect => vec![wide.to_string()],
        _ => dac.to_vec(),
    }
}

#[cfg(target_os = "linux")]
fn exclusive_format(
    source: &str,
    dac: &[String],
    bit_perfect: bool,
    eq_format: Option<&str>,
) -> String {
    pick_capsfilter_format(source, &exclusive_formats(dac, bit_perfect, eq_format))
}

/// Probe which standard sample rates an ALSA device supports.
/// Tests common audiophile rates and returns those that pass.
#[cfg(target_os = "linux")]
fn probe_supported_rates(pcm: &alsa::PCM) -> Vec<u32> {
    use alsa::pcm::HwParams;

    let Ok(hwp) = HwParams::any(pcm) else {
        return vec![44100, 48000]; // safe fallback
    };
    let candidates: &[u32] = &[
        44100, 48000, 88200, 96000, 176400, 192000, 352800, 384000, 705600, 768000,
    ];
    let supported: Vec<u32> = candidates
        .iter()
        .copied()
        .filter(|&r| hwp.test_rate(r).is_ok())
        .collect();
    if supported.is_empty() {
        vec![44100, 48000] // safe fallback
    } else {
        supported
    }
}

// ── ALSA writer thread ─────────────────────────────────────────────────

const FORMAT_UNSUPPORTED: &str = "format_unsupported";
const RATE_UNSUPPORTED: &str = "rate_unsupported:";
const BIT_DEPTH_UNSUPPORTED: &str = "bit_depth_unsupported";
const BIT_DEPTH_32_UNSUPPORTED: &str = "bit_depth_32_unsupported";

fn rate_unsupported(hz: u32) -> String {
    format!("{RATE_UNSUPPORTED}{}", f64::from(hz) / 1000.0)
}

/// The worker reports plain strings. Those written for the user are markers,
/// turned into codes here; the rest are technical and shown as they are.
pub(crate) fn worker_error(e: String) -> SoneError {
    if e == FORMAT_UNSUPPORTED {
        SoneError::user("audio.formatUnsupported")
    } else if e == BIT_DEPTH_UNSUPPORTED {
        SoneError::user("audio.bitDepthUnsupported")
    } else if e == BIT_DEPTH_32_UNSUPPORTED {
        SoneError::user("audio.bitDepth32Unsupported")
    } else if let Some(khz) = e.strip_prefix(RATE_UNSUPPORTED) {
        SoneError::user_with("audio.rateUnsupported", khz)
    } else {
        SoneError::Audio(e)
    }
}

/// A pipeline error as the frontend gets it: our own as a code to translate,
/// GStreamer's as plain text.
fn pipeline_error_message(message: &str) -> serde_json::Value {
    if message == BIT_DEPTH_UNSUPPORTED || message == BIT_DEPTH_32_UNSUPPORTED {
        serde_json::json!(worker_error(message.to_string()))
    } else {
        serde_json::json!(message)
    }
}

#[cfg(target_os = "linux")]
fn configure_alsa_hwparams(
    pcm: &Dac,
    fmt: &PcmFormat,
    bit_perfect: bool,
) -> Result<PcmFormat, String> {
    use alsa::pcm::{Access, Format, HwParams};
    use alsa::ValueOr;

    pcm.accepts(fmt, bit_perfect)?;
    let hwp = HwParams::any(pcm).map_err(|e| format!("HwParams::any failed: {e}"))?;
    hwp.set_access(Access::RWInterleaved)
        .map_err(|e| format!("set_access: {e}"))?;

    // Probe and log all supported formats
    let probe_formats: &[(Format, &str)] = &[
        (Format::S32LE, "S32LE (32-bit)"),
        (Format::S24LE, "S24LE (24-in-32)"),
        (Format::S243LE, "S24_3LE (24-bit packed)"),
        (Format::FloatLE, "F32LE (float)"),
        (Format::S16LE, "S16LE (16-bit)"),
    ];
    let supported: Vec<&str> = probe_formats
        .iter()
        .filter(|(f, _)| hwp.test_format(*f).is_ok())
        .map(|(_, name)| *name)
        .collect();
    log::debug!("[audio] DAC supported formats: [{}]", supported.join(", "));

    let requested = gst_format_to_alsa(&fmt.gst_format);

    let alsa_fmt = if bit_perfect {
        hwp.set_format(requested)
            .map_err(|e| format!("set_format({}): {e}", fmt.gst_format))?;
        requested
    } else {
        // Ranked fallback: requested first, then descending quality
        let fallbacks: &[Format] = &[
            Format::S32LE,
            Format::S24LE,   // 24-in-32 container
            Format::S243LE,  // 24-bit packed
            Format::FloatLE,
            Format::S16LE,
        ];
        let mut candidates: Vec<Format> = Vec::with_capacity(6);
        candidates.push(requested);
        for &f in fallbacks {
            if f != requested {
                candidates.push(f);
            }
        }
        let mut chosen = None;
        for &candidate in &candidates {
            if hwp.test_format(candidate).is_ok() {
                hwp.set_format(candidate)
                    .map_err(|e| format!("set_format after test: {e}"))?;
                chosen = Some(candidate);
                break;
            }
        }
        chosen.ok_or_else(|| FORMAT_UNSUPPORTED.to_string())?
    };

    if bit_perfect {
        hwp.set_rate_resample(false)
            .map_err(|e| format!("set_rate_resample: {e}"))?;
    }
    hwp.set_rate(fmt.sample_rate, ValueOr::Nearest)
        .map_err(|e| {
            if bit_perfect {
                log::warn!("[audio] bit-perfect set_rate({}) failed: {e}", fmt.sample_rate);
                rate_unsupported(fmt.sample_rate)
            } else {
                format!("set_rate({}): {e}", fmt.sample_rate)
            }
        })?;
    if bit_perfect {
        let actual_rate = hwp.get_rate().map_err(|e| format!("get_rate: {e}"))?;
        if actual_rate != fmt.sample_rate {
            log::warn!(
                "[audio] bit-perfect rate mismatch: DAC negotiated {}Hz, track requires {}Hz",
                actual_rate, fmt.sample_rate
            );
            return Err(rate_unsupported(fmt.sample_rate));
        }
    }
    // Negotiate channel count. Some DACs (USB pro interfaces like Focusrite /
    // Audient) expose only a fixed channel count and reject 2ch stereo. Test the
    // requested count; if unsupported, fall back to the device's native minimum.
    let hw_channels = if hwp.test_channels(fmt.channels).is_ok() {
        fmt.channels
    } else {
        match hwp.get_channels_min() {
            Ok(n) if n > 0 => {
                log::info!(
                    "[audio] DAC rejects {}ch, using device-native {}ch",
                    fmt.channels, n
                );
                n
            }
            _ => {
                return Err(format!(
                    "DAC rejects {}ch and exposes no usable channel count",
                    fmt.channels
                ))
            }
        }
    };
    hwp.set_channels(hw_channels)
        .map_err(|e| format!("set_channels({hw_channels}): {e}"))?;
    hwp.set_buffer_time_near(500_000, ValueOr::Nearest)
        .map_err(|e| format!("set_buffer_time: {e}"))?;
    hwp.set_period_time_near(50_000, ValueOr::Nearest)
        .map_err(|e| format!("set_period_time: {e}"))?;
    pcm.hw_params(&hwp).map_err(|e| format!("hw_params: {e}"))?;

    // Configure sw_params: pre-fill buffer before DMA starts.
    // snd_pcm_hw_params() resets start_threshold to 1 (immediate start on first
    // writei), which causes underruns when the writer can't keep up from frame one.
    // Match GStreamer alsasink: start_threshold = buffer_size (full pre-fill).
    {
        let swp = pcm.sw_params_current()
            .map_err(|e| format!("sw_params_current: {e}"))?;
        let hwp_active = pcm.hw_params_current()
            .map_err(|e| format!("hw_params_current for sw: {e}"))?;
        let buffer_frames = hwp_active.get_buffer_size()
            .map_err(|e| format!("get_buffer_size: {e}"))?;
        let period_frames = hwp_active.get_period_size()
            .map_err(|e| format!("get_period_size: {e}"))?;
        // start_threshold: largest period-aligned value ≤ buffer_size.
        // With our time-near requests this equals buffer_size, but the
        // rounding guards against odd driver negotiations.
        let start = (buffer_frames / period_frames) * period_frames;
        swp.set_start_threshold(start as alsa::pcm::Frames)
            .map_err(|e| format!("set_start_threshold: {e}"))?;
        swp.set_avail_min(period_frames as alsa::pcm::Frames)
            .map_err(|e| format!("set_avail_min: {e}"))?;
        pcm.sw_params(&swp)
            .map_err(|e| format!("sw_params: {e}"))?;
        log::debug!(
            "[audio] sw_params committed: start_threshold={}, avail_min={}",
            start, period_frames
        );
    }

    // Log final negotiated hw_params
    if let Ok(active) = pcm.hw_params_current() {
        let rate = active.get_rate().unwrap_or(0);
        let channels = active.get_channels().unwrap_or(0);
        let buffer_frames = active.get_buffer_size().unwrap_or(0);
        let period_frames = active.get_period_size().unwrap_or(0);
        log::debug!(
            "[audio] hw_params committed: rate={}Hz, channels={}, buffer={} frames, period={} frames",
            rate, channels, buffer_frames, period_frames
        );
    }

    let (gst_fmt_str, bps) = alsa_format_to_gst(alsa_fmt);
    if alsa_fmt != requested {
        log::info!(
            "[audio] format fallback: {} -> {} (DAC doesn't support {})",
            fmt.gst_format, gst_fmt_str, fmt.gst_format
        );
    }
    let actual_rate = pcm.hw_params_current()
        .and_then(|p| p.get_rate())
        .unwrap_or(fmt.sample_rate);
    Ok(PcmFormat {
        sample_rate: actual_rate,
        channels: hw_channels,
        gst_format: gst_fmt_str.to_string(),
        bytes_per_sample: bps,
    })
}

#[cfg(target_os = "linux")]
const RESERVED_OPEN_RETRIES: u32 = 40;

#[cfg(target_os = "linux")]
fn open_pcm_retrying(device: &str, busy_retries: u32) -> alsa::Result<Dac> {
    let mut retries = busy_retries;
    loop {
        match Dac::open(device) {
            Err(e) if e.errno() == libc::EBUSY && retries > 0 => {
                retries -= 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            result => {
                if busy_retries > 0 && result.is_ok() {
                    log::debug!(
                        "[alsa-writer] opened {device} after {} busy retries",
                        busy_retries - retries
                    );
                }
                return result;
            }
        }
    }
}

/// Scale raw PCM samples in-place by a volume multiplier.
#[cfg(target_os = "linux")]
fn apply_volume(data: &mut [u8], fmt: &PcmFormat, vol: f32) {
    if (vol - 1.0).abs() < f32::EPSILON {
        return; // unity gain — no-op
    }
    match fmt.gst_format.as_str() {
        "S16LE" => {
            for chunk in data.chunks_exact_mut(2) {
                let s = i16::from_le_bytes([chunk[0], chunk[1]]);
                let v = (s as f32 * vol).round() as i32;
                let clamped = v.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                chunk.copy_from_slice(&clamped.to_le_bytes());
            }
        }
        "S32LE" => {
            for chunk in data.chunks_exact_mut(4) {
                let s = i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                let v = (s as f64 * vol as f64).round() as i64;
                let clamped = v.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
                chunk.copy_from_slice(&clamped.to_le_bytes());
            }
        }
        "S24_32LE" => {
            for chunk in data.chunks_exact_mut(4) {
                let s = i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                let v = (s as f64 * vol as f64).round() as i64;
                let clamped = v.clamp(-8_388_608, 8_388_607) as i32;
                chunk.copy_from_slice(&clamped.to_le_bytes());
            }
        }
        "S24LE" => {
            for chunk in data.chunks_exact_mut(3) {
                let raw = chunk[0] as i32 | (chunk[1] as i32) << 8 | (chunk[2] as i8 as i32) << 16;
                let v = (raw as f64 * vol as f64).round() as i64;
                let clamped = v.clamp(-8_388_608, 8_388_607) as i32;
                chunk[0] = clamped as u8;
                chunk[1] = (clamped >> 8) as u8;
                chunk[2] = (clamped >> 16) as u8;
            }
        }
        "F32LE" => {
            for chunk in data.chunks_exact_mut(4) {
                let s = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                chunk.copy_from_slice(&(s * vol).clamp(-1.0, 1.0).to_le_bytes());
            }
        }
        _ => {}
    }
}

/// Equalizer and volume in one step, so the samples are rounded once.
#[cfg(target_os = "linux")]
fn scale_chunk(eq: Option<&mut EqProcessor>, data: &mut [u8], fmt: &PcmFormat, vol: f32) {
    if let Some(eq) = eq {
        let sample = SampleFormat::from_gst(&fmt.gst_format);
        eq.set_format(sample, fmt.sample_rate, fmt.channels);
        if eq.process(data, vol as f64) {
            return;
        }
    }
    apply_volume(data, fmt, vol);
}

/// `eq` is a processor and the generation it heard last. Audio of another
/// generation doesn't continue that one.
#[cfg(target_os = "linux")]
fn scale_next(
    eq: &mut Option<(EqProcessor, u64)>,
    chunk: &mut AudioChunk,
    fmt: &PcmFormat,
    vol: f32,
) {
    if let Some((eq, heard)) = eq {
        if *heard != chunk.generation {
            *heard = chunk.generation;
            eq.reset();
        }
    }
    scale_chunk(eq.as_mut().map(|(eq, _)| eq), &mut chunk.data, fmt, vol);
}

/// Tells the worker that nothing is heard any more: at the end of a track, and
/// when dropped, however the writer ends. Never waits.
struct SilenceReport {
    worker: mpsc::Sender<AudioCommand>,
    /// Of the track that plays.
    generation: std::cell::Cell<u64>,
}

impl SilenceReport {
    fn send(&self) {
        let _ = self.worker.send(AudioCommand::WriterSilent {
            generation: self.generation.get(),
        });
    }
}

impl Drop for SilenceReport {
    fn drop(&mut self) {
        self.send();
    }
}

#[cfg(target_os = "linux")]
#[allow(clippy::too_many_arguments)]
fn spawn_alsa_writer(
    device: &str,
    initial_format: &PcmFormat,
    app_handle: EventSink,
    tearing_down: Arc<AtomicBool>,
    frames_written: Arc<AtomicU64>,
    current_sample_rate: Arc<AtomicU32>,
    writer_gen: Arc<AtomicU64>,
    // The generation of the last track that was played out to its end without
    // another taking over.
    played_out_gen: Arc<AtomicU64>,
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    bit_perfect: bool,
    combined_vol: Arc<AtomicU32>,
    signal_path: Arc<SignalPathTracker>,
    decoded_cell: Arc<Mutex<Option<crate::pipeline_probe::PadCaps>>>,
    output_cell: Arc<Mutex<Option<crate::pipeline_probe::PadCaps>>>,
    shared: Arc<handoff::DeckShared>,
    // `None` in bit-perfect mode.
    eq: Option<Arc<EqSlot>>,
    worker: mpsc::Sender<AudioCommand>,
) -> Result<(crossbeam_channel::Sender<WriterCommand>, JoinHandle<()>, PcmFormat, Vec<&'static str>, Vec<u32>, (u32, u32), Option<String>), String> {
    let device = device.to_string();
    let initial_format = initial_format.clone();
    let (tx, rx) = crossbeam_channel::bounded::<WriterCommand>(256);

    // Declared before `pcm` so every early return closes the device first.
    let reservation = crate::device_reserve::CardReservation::acquire(&device, Arc::clone(&stop));

    // Open device eagerly to detect EBUSY immediately. The sound server
    // answers the release request before it has closed the device, so a
    // reserved card gets a moment to come free rather than being handed back.
    let busy_retries = if reservation.as_ref().is_some_and(|r| r.just_taken()) {
        RESERVED_OPEN_RETRIES
    } else {
        0
    };
    let pcm = match open_pcm_retrying(&device, busy_retries) {
        Ok(pcm) => pcm,
        Err(e) => {
            let msg = e.to_string();
            if msg.contains("busy") || msg.contains("EBUSY") {
                // Possibly SONE's previous writer, still closing: handing the
                // card back now would have the sound server open it busy.
                drop(reservation.map(crate::device_reserve::CardReservation::linger));
                return Err("device_busy".to_string());
            }
            return Err(format!("Failed to open ALSA device: {e}"));
        }
    };

    // Card and PCM. Card is ALSA's -1, so `u32::MAX`, for a device that isn't on one.
    let opened_pcm = pcm
        .info()
        .map_or((u32::MAX, 0), |i| (i.get_card() as u32, i.get_device()));

    let supported_gst_formats = pcm.limit_formats(probe_supported_gst_formats(&pcm));
    log::debug!("[alsa-writer] DAC supported GStreamer formats: {:?}", supported_gst_formats);

    let supported_rates = pcm.limit_rates(probe_supported_rates(&pcm));
    log::debug!("[alsa-writer] DAC supported rates: {:?}", supported_rates);

    // Some DACs take their wide formats only at some rates, and the equalizer
    // must not change the rate or keep a track from playing.
    let eq_format = eq.as_ref().and_then(|_| {
        eq_writer_format(&formats_at_every_rate(
            &supported_gst_formats,
            &supported_rates,
            |format, rate| takes_format_at_rate(&pcm, format, rate),
        ))
    });

    // Adjust initial format to something the DAC actually supports.
    // This is a placeholder — the real format arrives via FormatHint/pad_added
    // once GStreamer decodes the stream. We just need the DAC to accept it.
    let initial_format = {
        let mut fmt = initial_format;
        if !supported_gst_formats.contains(&fmt.gst_format.as_str()) {
            let best = supported_gst_formats[0]; // probe orders by quality (S32>S24>S16)
            let (_, bps) = alsa_format_to_gst(gst_format_to_alsa(best));
            log::info!(
                "[alsa-writer] DAC doesn't support {}, using {} for initial config",
                fmt.gst_format, best
            );
            fmt.gst_format = best.to_string();
            fmt.bytes_per_sample = bps;
        }
        if !supported_rates.is_empty() && !supported_rates.contains(&fmt.sample_rate) {
            let fallback = supported_rates[0]; // first probed rate (44100 typically)
            log::info!(
                "[alsa-writer] DAC doesn't support {}Hz, using {}Hz for initial config",
                fmt.sample_rate, fallback
            );
            fmt.sample_rate = fallback;
        }
        fmt
    };

    let requested_for_fallback = initial_format.clone();
    let initial_format = configure_alsa_hwparams(&pcm, &initial_format, bit_perfect)?;
    pcm.configured(&initial_format);
    pcm.prepare().map_err(|e| format!("pcm.prepare: {e}"))?;
    current_sample_rate.store(initial_format.sample_rate, Ordering::Relaxed);
    let negotiated_fmt = initial_format.clone();

    signal_path.set_output(
        &initial_format.gst_format,
        initial_format.sample_rate,
        initial_format.channels,
    );
    if !bit_perfect && requested_for_fallback.gst_format != initial_format.gst_format {
        signal_path.record_format_fallback(
            &requested_for_fallback.gst_format,
            &initial_format.gst_format,
        );
    }

    // A writer that was stopped mid-track leaves its format behind.
    shared.set_open_fmt(None);

    let signal_path_thread = Arc::clone(&signal_path);
    let dac_rates = supported_rates.clone();
    // One capture, so a thread that never starts still closes the device
    // before handing the card back (tuple fields drop in order).
    let opened = (pcm, reservation);
    let handle = std::thread::Builder::new()
        .name("alsa-writer".into())
        .spawn(move || {
            let (pcm, reservation) = opened;
            // Dropped after `pcm`: the card goes back to the sound server only
            // once the device is closed.
            let _reservation = reservation.map(crate::device_reserve::CardReservation::linger);
            let sp = signal_path_thread;
            let mut pcm = pcm; // rebind as mutable for format-change reopen
            let mut writer_gen = writer_gen; // a switch brings the next track's
            let mut inbox = handoff::Inbox::new(rx);
            let mut current_fmt = initial_format;
            let mut eq = eq.map(|slot| (EqProcessor::new(slot, true), u64::MAX));
            let silence_report = SilenceReport { worker, generation: u64::MAX.into() };
            let period_duration = std::time::Duration::from_millis(50);

            let silence_frames = (current_fmt.sample_rate as usize * 50) / 1000;
            let mut silence_buf = vec![0u8; silence_frames * current_fmt.channels as usize * current_fmt.bytes_per_sample as usize];

            // Bit-perfect promotion announcement: pad_added sends only the source format,
            // writer emits the toast with the first chunk played: a refused track never gets one.
            let mut pending_promotion_from: Option<String> = None;
            let resolve_pending = |pending: &mut Option<String>, current: &PcmFormat| {
                if let Some(from) = pending.take() {
                    if from != current.gst_format {
                        log::info!("[alsa-writer] bit-depth promotion: {from} -> {}", current.gst_format);
                        sp.record_bit_depth_promotion(&from, &current.gst_format);
                        app_handle.emit(
                            "audio-bit-depth-changed",
                            serde_json::json!({ "from": from, "to": current.gst_format }),
                        ).ok();
                    } else {
                        log::debug!("[alsa-writer] bit-perfect: no promotion needed ({from})");
                    }
                }
            };

            // Recover from ALSA errors (XRUN, suspend, etc.)
            /// A write that ended because the writer is stopping. Never an
            /// `audio-error`: the device is fine, the writer is just leaving.
            const WRITE_STOPPED: &str = "stopped";

            /// Reports a writer fault unless the writer is stopping: its errors
            /// then belong to no track, and `tearing_down` already belongs to
            /// the next one (it suppresses that track's `track-finished`).
            fn report_fault(
                app: &EventSink,
                tearing_down: &AtomicBool,
                stop: &AtomicBool,
                payload: serde_json::Value,
                tear_down: bool,
            ) {
                if stop.load(Ordering::Acquire) { return; }
                app.emit("audio-error", payload).ok();
                if tear_down { tearing_down.store(true, Ordering::SeqCst); }
            }

            enum Recovery { Recovered, Unrecoverable, Stopped }

            fn alsa_recover(pcm: &Dac, errno: i32, stop: &AtomicBool) -> Recovery {
                if errno == libc::EPIPE {
                    log::warn!("[alsa-writer] XRUN, recovering");
                    pcm.prepare().ok();
                    Recovery::Recovered
                } else if errno == libc::ESTRPIPE {
                    match retry_resume(|| pcm.resume().map_err(|e| e.errno()), stop) {
                        ResumeOutcome::Resumed => Recovery::Recovered,
                        ResumeOutcome::Stopped => Recovery::Stopped,
                        ResumeOutcome::Failed if pcm.prepare().is_ok() => Recovery::Recovered,
                        ResumeOutcome::Failed => Recovery::Unrecoverable,
                    }
                } else {
                    Recovery::Unrecoverable
                }
            }

            fn write_bytes(pcm: &Dac, data: &[u8], fmt: &PcmFormat, fw: &AtomicU64, silence_buf: &[u8], stop: &AtomicBool) -> Result<(), &'static str> {
                let frame_size = fmt.channels as usize * fmt.bytes_per_sample as usize;
                if frame_size == 0 { return Ok(()); }
                let mut offset = 0;
                while offset < data.len() {
                    if stop.load(Ordering::Acquire) { return Err(WRITE_STOPPED); }
                    let result = {
                        let io = pcm.io_bytes();
                        io.writei(&data[offset..])
                    }; // io dropped here — flag cleared before any recovery
                    // `frames_written` belongs to the next writer once we are stopping.
                    if stop.load(Ordering::Acquire) { return Err(WRITE_STOPPED); }
                    match result {
                        Ok(0) => break, // sub-frame remnant
                        Ok(frames) => {
                            offset += frames * frame_size;
                            fw.fetch_add(frames as u64, Ordering::Relaxed);
                        }
                        Err(e) => {
                            let errno = e.errno();
                            match alsa_recover(pcm, errno, stop) {
                                Recovery::Recovered => {
                                    let kick_frames = (fmt.sample_rate as usize * 50) / 1000;
                                    let kick_bytes = kick_frames * frame_size;
                                    let io = pcm.io_bytes();
                                    let _ = io.writei(&silence_buf[..kick_bytes.min(silence_buf.len())]);
                                }
                                Recovery::Stopped => return Err(WRITE_STOPPED),
                                Recovery::Unrecoverable if errno == libc::ENODEV => {
                                    return Err("device_disconnected");
                                }
                                Recovery::Unrecoverable => {
                                    log::error!("[alsa-writer] write error: {e}");
                                    return Err("write_error");
                                }
                            }
                        }
                    }
                }
                Ok(())
            }

            fn write_silence(pcm: &Dac, buf: &[u8], stop: &AtomicBool) -> Result<(), &'static str> {
                let result = {
                    let io = pcm.io_bytes();
                    io.writei(buf)
                }; // io dropped here
                if stop.load(Ordering::Acquire) { return Err(WRITE_STOPPED); }
                match result {
                    Ok(_) => Ok(()),
                    Err(e) => match alsa_recover(pcm, e.errno(), stop) {
                        Recovery::Recovered => {
                            let io = pcm.io_bytes();
                            let _ = io.writei(buf);
                            Ok(())
                        }
                        Recovery::Stopped => Err(WRITE_STOPPED),
                        Recovery::Unrecoverable => {
                            log::error!("[alsa-writer] silence write error: {e}");
                            Err("device_disconnected")
                        }
                    },
                }
            }

            /// Close and reopen ALSA device with new format.
            /// Some hardware (e.g. XMOS USB controllers) can't reconfigure
            /// HW params in-place after snd_pcm_drop() — need full close+reopen.
            fn reopen_alsa(
                device: &str,
                fmt: &PcmFormat,
                sr: &AtomicU32,
                sbuf: &mut Vec<u8>,
                bit_perfect: bool,
            ) -> Result<(Dac, PcmFormat), String> {
                let pcm = Dac::open(device)
                    .map_err(|e| format!("Failed to reopen ALSA device: {e}"))?;
                let negotiated = configure_alsa_hwparams(&pcm, fmt, bit_perfect)?;
                pcm.configured(&negotiated);
                pcm.prepare().map_err(|e| format!("pcm.prepare: {e}"))?;
                sr.store(negotiated.sample_rate, Ordering::Relaxed);
                let silence_frames = (negotiated.sample_rate as usize * 50) / 1000;
                *sbuf = vec![0u8; silence_frames * negotiated.channels as usize * negotiated.bytes_per_sample as usize];
                Ok((pcm, negotiated))
            }

            /// Holds the ending of a track while `paused`, with the device
            /// frozen if it can be: what it still has queued is this track's.
            /// Returns on a resume, on `stop` or on a moved generation.
            fn hold_while_paused(pcm: &Dac, stop: &AtomicBool, paused: &AtomicBool, writer_gen: &AtomicU64, generation: u64) {
                let frozen = pcm.can_pause() && pcm.pause(true).is_ok();
                while paused.load(Ordering::Acquire)
                    && !stop.load(Ordering::Acquire)
                    && generation >= writer_gen.load(Ordering::Acquire)
                {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                // On a stop it is closed as it is: resumed, it would be heard.
                if frozen && !stop.load(Ordering::Acquire) { pcm.pause(false).ok(); }
            }

            /// How a wait at the end of a track ended.
            enum Tail {
                Played,
                /// The generation moved.
                Stale,
                Stopped,
                Fault,
                /// `keep_going` said no.
                Interrupted,
            }

            /// Writes one device buffer plus one period of silence, a period
            /// at a time, so everything written before it has been played.
            /// Holds instead while `paused`. Leaves early on `stop`, on a
            /// moved generation, or when `keep_going` says no.
            #[allow(clippy::too_many_arguments)]
            fn play_out_tail(
                pcm: &Dac,
                silence_buf: &[u8],
                fmt: &PcmFormat,
                stop: &AtomicBool,
                paused: &AtomicBool,
                writer_gen: &AtomicU64,
                generation: u64,
                keep_going: &mut dyn FnMut() -> bool,
            ) -> Tail {
                let period = silence_buf.len() / (fmt.channels * fmt.bytes_per_sample) as usize;
                let buffer = pcm.hw_params_current().and_then(|p| p.get_buffer_size()).unwrap_or(0);
                let mut left = buffer as usize + period;
                loop {
                    if stop.load(Ordering::Acquire) { return Tail::Stopped; }
                    if generation < writer_gen.load(Ordering::Acquire) { return Tail::Stale; }
                    if paused.load(Ordering::Acquire) {
                        hold_while_paused(pcm, stop, paused, writer_gen, generation);
                        continue;
                    }
                    if !keep_going() { return Tail::Interrupted; }
                    // Last, so that a pause or a seek during the last write counts.
                    if left == 0 { return Tail::Played; }
                    match write_silence(pcm, silence_buf, stop) {
                        Ok(()) => left = left.saturating_sub(period),
                        Err(WRITE_STOPPED) => return Tail::Stopped,
                        Err(_) => return Tail::Fault,
                    }
                }
            }

            log::info!(
                "[alsa-writer] started, device={device}, format={}, rate={}Hz, channels={}, bps={}, combined_vol={}",
                current_fmt.gst_format, current_fmt.sample_rate, current_fmt.channels, current_fmt.bytes_per_sample,
                f32::from_bits(combined_vol.load(Ordering::Relaxed))
            );

            'main: loop {
                if stop.load(Ordering::Acquire) { break 'main; }
                let received = inbox.recv_timeout(period_duration);
                // Before acting on it: a stopping writer must not reopen the
                // device or touch state the next writer now owns.
                if stop.load(Ordering::Acquire) { break 'main; }
                match received {
                    Ok(WriterCommand::Data(mut chunk)) => {
                        if chunk.generation < writer_gen.load(Ordering::Acquire) {
                            continue; // discard stale data from old pipeline
                        }
                        silence_report.generation.set(chunk.generation);

                        // Pause: freeze output immediately, spin until resumed
                        if paused.load(Ordering::Acquire) {
                            let can_hw = pcm.can_pause();
                            if can_hw { pcm.pause(true).ok(); }
                            let mut silent_periods = 0;

                            while paused.load(Ordering::Acquire) && !stop.load(Ordering::Acquire) {
                                if can_hw {
                                    // HW pause: DAC frozen, nothing to feed — just sleep
                                    std::thread::sleep(std::time::Duration::from_millis(50));
                                } else {
                                    // SW pause: blocking writei paces the thread (~50ms per period)
                                    match write_silence(&pcm, &silence_buf, &stop) {
                                        Ok(()) => silent_periods += 1,
                                        Err(WRITE_STOPPED) => break 'main,
                                        Err(_) => {
                                            *decoded_cell.lock().unwrap() = None;
                                            *output_cell.lock().unwrap() = None;
                                            report_fault(&app_handle, &tearing_down, &stop, serde_json::json!({ "kind": "device_disconnected" }), true);
                                            break 'main;
                                        }
                                    }
                                }
                            }
                            // Leave without un-pausing the DAC into a stale buffer.
                            if stop.load(Ordering::Acquire) { break 'main; }

                            // Re-check generation — may have changed during pause (track change)
                            let stale = chunk.generation < writer_gen.load(Ordering::Acquire);
                            if can_hw {
                                pcm.pause(false).ok();
                            } else {
                                // Clear the pause's silence from the ring buffer. After a
                                // short pause audio is still queued ahead of it: that
                                // plays, unless a seek or a new track has replaced it.
                                let frame_size = (current_fmt.channels * current_fmt.bytes_per_sample) as usize;
                                let silent = silent_periods * silence_buf.len() / frame_size;
                                let audio_queued = pcm.delay().is_ok_and(|queued| queued > silent as alsa::pcm::Frames);
                                if stale || !audio_queued {
                                    pcm.drop().ok();
                                    pcm.prepare().ok();
                                }
                            }

                            if stale {
                                continue;
                            }
                        }

                        if chunk.format != current_fmt {
                            log::info!("[alsa-writer] format change: {current_fmt:?} -> {:?}", chunk.format);
                            sp.set_decoded(&chunk.format.gst_format, chunk.format.sample_rate, chunk.format.channels);
                            drop(pcm);
                            match reopen_alsa(&device, &chunk.format, &current_sample_rate, &mut silence_buf, bit_perfect) {
                                Ok((new_pcm, negotiated)) => {
                                    pcm = new_pcm;
                                    if negotiated.gst_format != chunk.format.gst_format
                                        || negotiated.channels != chunk.format.channels {
                                        log::error!(
                                            "[alsa-writer] format mismatch after reopen: chunk={}/{}ch, ALSA={}/{}ch",
                                            chunk.format.gst_format, chunk.format.channels,
                                            negotiated.gst_format, negotiated.channels
                                        );
                                        report_fault(&app_handle, &tearing_down, &stop, serde_json::json!({ "kind": "device_changed" }), true);
                                        return;
                                    }
                                    sp.set_output(&negotiated.gst_format, negotiated.sample_rate, negotiated.channels);
                                    if !bit_perfect && chunk.format.gst_format != negotiated.gst_format {
                                        sp.record_format_fallback(&chunk.format.gst_format, &negotiated.gst_format);
                                    } else {
                                        sp.clear_format_fallback();
                                    }
                                    current_fmt = negotiated;
                                }
                                Err(e) => {
                                    let e = worker_error(e);
                                    log::error!("[alsa-writer] reopen failed: {e}");
                                    report_fault(&app_handle, &tearing_down, &stop, serde_json::json!({ "kind": "format_change_failed", "message": e }), true);
                                    return; // pcm already dropped, just exit thread
                                }
                            }
                        }
                        resolve_pending(&mut pending_promotion_from, &current_fmt);
                        if shared.set_open_fmt(Some(&current_fmt)) {
                            current_sample_rate.store(current_fmt.sample_rate, Ordering::Relaxed);
                        }
                        let vol = f32::from_bits(combined_vol.load(Ordering::Relaxed));
                        scale_next(&mut eq, &mut chunk, &current_fmt, vol);
                        match write_bytes(&pcm, &chunk.data, &current_fmt, &frames_written, &silence_buf, &stop) {
                            Ok(()) => {}
                            Err(WRITE_STOPPED) => break 'main,
                            Err(kind) => {
                                report_fault(&app_handle, &tearing_down, &stop, serde_json::json!({ "kind": kind }), true);
                                break;
                            }
                        }
                    }

                    Ok(WriterCommand::FormatHint(new_fmt, generation)) => {
                        if generation < writer_gen.load(Ordering::Acquire) {
                            continue;
                        }
                        sp.set_decoded(&new_fmt.gst_format, new_fmt.sample_rate, new_fmt.channels);
                        if new_fmt != current_fmt {
                            log::info!("[alsa-writer] format hint: {current_fmt:?} -> {new_fmt:?}");
                            let requested = new_fmt.clone();
                            drop(pcm);
                            match reopen_alsa(&device, &new_fmt, &current_sample_rate, &mut silence_buf, bit_perfect) {
                                Ok((new_pcm, negotiated)) => {
                                    pcm = new_pcm;
                                    // Format fallback is allowed here (handled below); a
                                    // CHANNEL mismatch is not — it would misframe writes.
                                    if negotiated.channels != requested.channels {
                                        log::error!(
                                            "[alsa-writer] channel mismatch after format-hint reopen: requested={}ch, ALSA={}ch",
                                            requested.channels, negotiated.channels
                                        );
                                        report_fault(&app_handle, &tearing_down, &stop, serde_json::json!({ "kind": "device_changed" }), true);
                                        return;
                                    }
                                    sp.set_output(&negotiated.gst_format, negotiated.sample_rate, negotiated.channels);
                                    if !bit_perfect && requested.gst_format != negotiated.gst_format {
                                        sp.record_format_fallback(&requested.gst_format, &negotiated.gst_format);
                                    } else {
                                        sp.clear_format_fallback();
                                    }
                                    current_fmt = negotiated;
                                }
                                Err(e) => {
                                    let e = worker_error(e);
                                    log::error!("[alsa-writer] reopen for format hint failed: {e}");
                                    report_fault(&app_handle, &tearing_down, &stop, serde_json::json!({ "kind": "format_change_failed", "message": e }), true);
                                    return;
                                }
                            }
                        }
                    }

                    Ok(WriterCommand::Resampling { from, to, generation }) => {
                        if generation < writer_gen.load(Ordering::Acquire) {
                            continue;
                        }
                        log::info!("[alsa-writer] resampling: {}kHz -> {}kHz", from / 1000, to / 1000);
                        sp.record_resample(from, to);
                        app_handle.emit("audio-resampled",
                            serde_json::json!({ "from": from, "to": to })).ok();
                    }

                    Ok(WriterCommand::PendingPromotion { from, generation }) => {
                        if generation < writer_gen.load(Ordering::Acquire) {
                            continue; // stale promotion from old pipeline
                        }
                        // Last-write-wins: overwrites any prior unresolved pending.
                        // resolve_pending will fire sp.record_bit_depth_promotion()
                        // with the first chunk played.
                        pending_promotion_from = Some(from);
                    }

                    Ok(WriterCommand::EndOfTrack { emit_finished, generation }) => {
                        if generation < writer_gen.load(Ordering::Acquire) {
                            continue; // stale EOS from old pipeline
                        }
                        // Carry on into the next track if one is armed, else
                        // play this one out: the interface answers
                        // `track-finished` by closing the device, which drops
                        // what has not been played.
                        let mut heard = false;
                        // Silence was written after this track's last audio.
                        let mut tail_written = false;
                        // The deck whose format the device turned down, or
                        // whose rate it lacks.
                        let mut refused = None;
                        let finish = || {
                            played_out_gen.store(generation, Ordering::Release);
                            shared.set_open_fmt(None);
                            silence_report.generation.set(generation);
                            if emit_finished && !tearing_down.load(Ordering::SeqCst) {
                                silence_report.send();
                                log::debug!("[alsa-writer] emitting track-finished");
                                app_handle.emit("track-finished", ()).ok();
                            }
                        };
                        loop {
                            if stop.load(Ordering::Acquire) { break 'main; }
                            // A seek meanwhile: what is queued now is the
                            // track playing on.
                            if generation < writer_gen.load(Ordering::Acquire) { continue 'main; }
                            if paused.load(Ordering::Acquire) {
                                hold_while_paused(&pcm, &stop, &paused, &writer_gen, generation);
                                continue;
                            }
                            let overtaken = || {
                                stop.load(Ordering::Acquire)
                                    || generation < writer_gen.load(Ordering::Acquire)
                            };
                            let Some(mut slot) = shared.lock_slot(overtaken) else { continue };
                            // Again: the worker may have had the slot until now.
                            if overtaken() || paused.load(Ordering::Acquire) { continue; }
                            let step = slot.next_step(&current_fmt, heard, refused);
                            match step {
                                handoff::Step::End => break,
                                handoff::Step::Switch(deck) => {
                                    log::info!("[alsa-writer] carrying on into deck {}", deck.id);
                                    writer_gen = Arc::clone(&deck.gen);
                                    let joined = writer_gen.load(Ordering::Acquire);
                                    silence_report.generation.set(joined);
                                    // Audio that continues this track's keeps
                                    // the filters' state; after silence they
                                    // start over.
                                    if let Some((_, heard)) = &mut eq {
                                        *heard = if tail_written { u64::MAX } else { joined };
                                    }
                                    played_out_gen.store(u64::MAX, Ordering::Release);
                                    frames_written.store(0, Ordering::Relaxed);
                                    current_sample_rate.store(current_fmt.sample_rate, Ordering::Relaxed);
                                    pending_promotion_from = None;
                                    // Without audio yet, it may be waiting
                                    // for this to choose its format.
                                    shared.set_open_fmt((!deck.has_audio()).then_some(&current_fmt));
                                    if !bit_perfect {
                                        let amp = f32::from_bits(shared.user_amp.load(Ordering::Relaxed));
                                        combined_vol.store(((amp as f64 * deck.norm_gain) as f32).to_bits(), Ordering::Relaxed);
                                    }
                                    sp.reset_for_track();
                                    // Its audio comes in the open format; the
                                    // decoder may have put out less.
                                    let decoded = deck.decoded.lock().unwrap_or_else(|p| p.into_inner()).clone();
                                    if let Some(caps) = decoded {
                                        sp.set_decoded(&caps.format, caps.rate, caps.channels);
                                    } else if let Some(fmt) = deck.format() {
                                        sp.set_decoded(&fmt.gst_format, fmt.sample_rate, fmt.channels);
                                    }
                                    sp.set_output(&current_fmt.gst_format, current_fmt.sample_rate, current_fmt.channels);
                                    app_handle.emit("track-advanced", &deck.announce).ok();
                                    inbox.follow(deck, generation);
                                    drop(slot);
                                    (shared.wake)();
                                    continue 'main;
                                }
                                handoff::Step::PlayOutTail => {
                                    drop(slot);
                                    tail_written = true;
                                    let mut keep_going = || !shared.joins_now(&current_fmt);
                                    match play_out_tail(&pcm, &silence_buf, &current_fmt, &stop, &paused, &writer_gen, generation, &mut keep_going) {
                                        Tail::Played => heard = true,
                                        Tail::Interrupted | Tail::Stale => {}
                                        Tail::Stopped => break 'main,
                                        Tail::Fault => {
                                            *decoded_cell.lock().unwrap() = None;
                                            *output_cell.lock().unwrap() = None;
                                            report_fault(&app_handle, &tearing_down, &stop, serde_json::json!({ "kind": "device_disconnected" }), true);
                                            break 'main;
                                        }
                                    }
                                }
                                handoff::Step::Reopen(id, next_fmt) => {
                                    drop(slot);
                                    // Its own start will report it.
                                    if bit_perfect && !dac_rates.is_empty() && !dac_rates.contains(&next_fmt.sample_rate) {
                                        log::info!("[alsa-writer] the DAC lacks the next track's {}Hz", next_fmt.sample_rate);
                                        refused = Some(id);
                                        continue;
                                    }
                                    log::info!("[alsa-writer] format change for the next track: {current_fmt:?} -> {next_fmt:?}");
                                    // Not `current_sample_rate`: until the switch the
                                    // worker counts this track's position with it.
                                    let rate = AtomicU32::new(0);
                                    drop(pcm);
                                    let opened = reopen_alsa(&device, &next_fmt, &rate, &mut silence_buf, bit_perfect)
                                        .and_then(|(new_pcm, got)| {
                                            if got == next_fmt { Ok(new_pcm) } else { Err(format!("opened as {got:?}")) }
                                        });
                                    match opened {
                                        Ok(new_pcm) => {
                                            pcm = new_pcm;
                                            current_fmt = next_fmt;
                                            sp.set_output(&current_fmt.gst_format, current_fmt.sample_rate, current_fmt.channels);
                                            sp.clear_format_fallback();
                                        }
                                        Err(e) => {
                                            // Its own start will report it.
                                            log::warn!("[alsa-writer] the next track's format was refused: {e}");
                                            refused = Some(id);
                                            if stop.load(Ordering::Acquire) { break 'main; }
                                            match reopen_alsa(&device, &current_fmt, &rate, &mut silence_buf, bit_perfect) {
                                                Ok((new_pcm, negotiated)) => {
                                                    pcm = new_pcm;
                                                    current_fmt = negotiated;
                                                }
                                                Err(e) => {
                                                    let e = worker_error(e);
                                                    log::error!("[alsa-writer] reopen after a refused format failed: {e}");
                                                    if stop.load(Ordering::Acquire) { return; }
                                                    if generation < writer_gen.load(Ordering::Acquire) {
                                                        // A seek meanwhile: the track was to play on.
                                                        report_fault(&app_handle, &tearing_down, &stop, serde_json::json!({ "kind": "format_change_failed", "message": e }), true);
                                                    } else {
                                                        // Heard to its end; starting the next
                                                        // track reports what is wrong.
                                                        finish();
                                                    }
                                                    return;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        finish();

                        // Idle silence loop — keep DAC clock alive between tracks
                        log::debug!("[alsa-writer] entering idle silence loop");
                        loop {
                            match write_silence(&pcm, &silence_buf, &stop) {
                                Ok(()) => {}
                                Err(WRITE_STOPPED) => break 'main,
                                Err(_) => {
                                    *decoded_cell.lock().unwrap() = None;
                                    *output_cell.lock().unwrap() = None;
                                    report_fault(&app_handle, &tearing_down, &stop, serde_json::json!({ "kind": "device_disconnected" }), true);
                                    break 'main;
                                }
                            }
                            let received = inbox.try_recv();
                            if stop.load(Ordering::Acquire) { break 'main; }
                            match received {
                                Ok(WriterCommand::Data(mut chunk)) => {
                                    if chunk.generation < writer_gen.load(Ordering::Acquire) {
                                        continue; // discard stale data, stay in idle
                                    }
                                    silence_report.generation.set(chunk.generation);
                                    if chunk.format != current_fmt {
                                        sp.set_decoded(&chunk.format.gst_format, chunk.format.sample_rate, chunk.format.channels);
                                        // reopen_alsa drops old PCM — buffer cleared implicitly
                                        drop(pcm);
                                        match reopen_alsa(&device, &chunk.format, &current_sample_rate, &mut silence_buf, bit_perfect) {
                                            Ok((new_pcm, negotiated)) => {
                                                pcm = new_pcm;
                                                if negotiated.gst_format != chunk.format.gst_format
                                                    || negotiated.channels != chunk.format.channels {
                                                    log::error!(
                                                        "[alsa-writer] format mismatch after reopen (idle): chunk={}/{}ch, ALSA={}/{}ch",
                                                        chunk.format.gst_format, chunk.format.channels,
                                                        negotiated.gst_format, negotiated.channels
                                                    );
                                                    report_fault(&app_handle, &tearing_down, &stop, serde_json::json!({ "kind": "device_changed" }), true);
                                                    return;
                                                }
                                                sp.set_output(&negotiated.gst_format, negotiated.sample_rate, negotiated.channels);
                                                if !bit_perfect && chunk.format.gst_format != negotiated.gst_format {
                                                    sp.record_format_fallback(&chunk.format.gst_format, &negotiated.gst_format);
                                                } else {
                                                    sp.clear_format_fallback();
                                                }
                                                current_fmt = negotiated;
                                            }
                                            Err(e) => {
                                                let e = worker_error(e);
                                                log::error!("[alsa-writer] reopen failed in idle: {e}");
                                                report_fault(&app_handle, &tearing_down, &stop, serde_json::json!({ "kind": "format_change_failed", "message": e }), false);
                                                return;
                                            }
                                        }
                                    } else {
                                        // Same format — flush stale silence from ring buffer
                                        pcm.drop().ok();
                                        pcm.prepare().ok();
                                    }
                                    resolve_pending(&mut pending_promotion_from, &current_fmt);
                                    if shared.set_open_fmt(Some(&current_fmt)) {
                                        current_sample_rate.store(current_fmt.sample_rate, Ordering::Relaxed);
                                    }
                                    let vol = f32::from_bits(combined_vol.load(Ordering::Relaxed));
                                    scale_next(&mut eq, &mut chunk, &current_fmt, vol);
                                    match write_bytes(&pcm, &chunk.data, &current_fmt, &frames_written, &silence_buf, &stop) {
                                        Ok(()) => {}
                                        Err(WRITE_STOPPED) => break 'main,
                                        Err(kind) => {
                                            report_fault(&app_handle, &tearing_down, &stop, serde_json::json!({ "kind": kind }), false);
                                            break 'main;
                                        }
                                    }
                                    break; // back to main loop
                                }
                                Ok(WriterCommand::Shutdown) => break 'main,
                                Ok(WriterCommand::Flush) => {
                                    pcm.drop().ok();
                                    pcm.prepare().ok();
                                    pending_promotion_from = None;
                                    inbox.forget_deck();
                                    shared.set_open_fmt(None);
                                    break;
                                }
                                Ok(WriterCommand::SeekFlush) => {
                                    pcm.drop().ok();
                                    pcm.prepare().ok();
                                    break;
                                }
                                Ok(WriterCommand::FormatHint(new_fmt, generation)) => {
                                    if generation < writer_gen.load(Ordering::Acquire) {
                                        continue;
                                    }
                                    sp.set_decoded(&new_fmt.gst_format, new_fmt.sample_rate, new_fmt.channels);
                                    if new_fmt != current_fmt {
                                        log::info!("[alsa-writer] format hint (idle): {current_fmt:?} -> {new_fmt:?}");
                                        let requested = new_fmt.clone();
                                        drop(pcm);
                                        match reopen_alsa(&device, &new_fmt, &current_sample_rate, &mut silence_buf, bit_perfect) {
                                            Ok((new_pcm, negotiated)) => {
                                                pcm = new_pcm;
                                                if negotiated.channels != requested.channels {
                                                    log::error!(
                                                        "[alsa-writer] channel mismatch after format-hint reopen (idle): requested={}ch, ALSA={}ch",
                                                        requested.channels, negotiated.channels
                                                    );
                                                    report_fault(&app_handle, &tearing_down, &stop, serde_json::json!({ "kind": "device_changed" }), true);
                                                    return;
                                                }
                                                sp.set_output(&negotiated.gst_format, negotiated.sample_rate, negotiated.channels);
                                                if !bit_perfect && requested.gst_format != negotiated.gst_format {
                                                    sp.record_format_fallback(&requested.gst_format, &negotiated.gst_format);
                                                } else {
                                                    sp.clear_format_fallback();
                                                }
                                                current_fmt = negotiated;
                                            }
                                            Err(e) => {
                                                let e = worker_error(e);
                                                log::error!("[alsa-writer] reopen for format hint failed (idle): {e}");
                                                report_fault(&app_handle, &tearing_down, &stop, serde_json::json!({ "kind": "format_change_failed", "message": e }), false);
                                                return;
                                            }
                                        }
                                    }
                                }
                                Ok(WriterCommand::Resampling { from, to, generation }) => {
                                    if generation < writer_gen.load(Ordering::Acquire) {
                                        continue;
                                    }
                                    sp.record_resample(from, to);
                                }
                                Ok(WriterCommand::PendingPromotion { from, generation }) => {
                                    if generation < writer_gen.load(Ordering::Acquire) {
                                        continue;
                                    }
                                    pending_promotion_from = Some(from);
                                }
                                Ok(_) => {}
                                Err(crossbeam_channel::TryRecvError::Empty) => {}
                                Err(crossbeam_channel::TryRecvError::Disconnected) => break 'main,
                            }
                        }
                    }

                    Ok(WriterCommand::Flush) => {
                        // Nothing leaves the queue: the next track may be in
                        // it already, and stale audio is told by generation.
                        pcm.drop().ok();
                        pcm.prepare().ok();
                        pending_promotion_from = None;
                        inbox.forget_deck();
                        shared.set_open_fmt(None);
                    }

                    Ok(WriterCommand::SeekFlush) => {
                        pcm.drop().ok();
                        pcm.prepare().ok();
                    }

                    Ok(WriterCommand::Shutdown) => {
                        log::debug!("[alsa-writer] shutdown");
                        pcm.drop().ok();
                        break;
                    }

                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                        // Silence now would be a hole in the track if more
                        // audio is only a moment late. A device that has not
                        // started needs it to start.
                        let reserve = (current_fmt.sample_rate / 4) as alsa::pcm::Frames;
                        if pcm.is_running() && pcm.delay().is_ok_and(|queued| queued >= reserve) {
                            continue;
                        }
                        match write_silence(&pcm, &silence_buf, &stop) {
                            Ok(()) => {}
                            Err(WRITE_STOPPED) => break 'main,
                            Err(_) => {
                                *decoded_cell.lock().unwrap() = None;
                                *output_cell.lock().unwrap() = None;
                                report_fault(&app_handle, &tearing_down, &stop, serde_json::json!({ "kind": "device_disconnected" }), true);
                                break 'main;
                            }
                        }
                    }

                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                        log::debug!("[alsa-writer] channel disconnected");
                        pcm.drop().ok();
                        break;
                    }
                }
            }

            log::info!("[alsa-writer] thread exiting");
        })
        .map_err(|e| format!("Failed to spawn ALSA writer thread: {e}"))?;

    Ok((tx, handle, negotiated_fmt, supported_gst_formats, supported_rates, opened_pcm, eq_format))
}

/// Whether a DirectAlsa EOS ends the track. EOS arrives while the writer still
/// holds seconds of audio, and is posted again by a resume at the end or after
/// a seek back. A repeat with no seek between is not a second ending; one a
/// seek overtook (`generation` no longer current) belongs to audio the seek
/// discarded, and the real ending is still to come.
fn claim_end_of_track(eos: &AtomicBool, writer_gen: &AtomicU64, generation: u64) -> bool {
    if eos.swap(true, Ordering::SeqCst) {
        return false;
    }
    if writer_gen.load(Ordering::Acquire) != generation {
        eos.store(false, Ordering::SeqCst);
        return false;
    }
    true
}

/// Bus watcher: EOS → writer, errors → worker. Polls so it can leave once the
/// pipeline is gone: a flushing bus never wakes an unbounded pop.
#[cfg(target_os = "linux")]
fn watch_direct_bus(
    pipe: &gst::Pipeline,
    eos: Arc<AtomicBool>,
    writer_tx: crossbeam_channel::Sender<WriterCommand>,
    writer_gen: Arc<AtomicU64>,
    eos_gen: Arc<AtomicU64>,
    cmd_tx: mpsc::Sender<AudioCommand>,
    uri: &str,
) {
    let measured = !is_partial_stream(uri);
    let pipe_weak = pipe.downgrade();
    if let Some(bus) = pipe.bus() {
        std::thread::spawn(move || {
            loop {
                let Some(msg) = bus.timed_pop(
                    gst::ClockTime::from_mseconds(250),
                ) else {
                    if pipe_weak.upgrade().is_none() {
                        break;
                    }
                    continue;
                };
                match msg.view() {
                    gst::MessageView::Eos(..) => {
                        // A seek since this EOS passed the
                        // appsink: the track plays on.
                        let generation =
                            eos_gen.load(Ordering::Acquire);
                        if generation != writer_gen.load(Ordering::Acquire) {
                            continue;
                        }
                        // The appsink has taken all the
                        // stream delivered, so the position
                        // is where the stream stopped.
                        let early = pipe_weak.upgrade().filter(|_| measured).and_then(|p| {
                            let pos = p
                                .query_position::<gst::ClockTime>()?
                                .nseconds()
                                as f64
                                / 1e9;
                            let dur =
                                p.query_duration::<gst::ClockTime>();
                            ended_early(pos, dur).then_some((pos, dur))
                        });
                        // The position is the seek target
                        // if a seek got in since.
                        let early = early.filter(|_| {
                            generation == writer_gen.load(Ordering::Acquire)
                        });
                        if let Some((pos, dur)) = early {
                            let message = format!(
                                "Stream ended early at {pos:.1}s of {:.1}s",
                                dur.map_or(0.0, |d| d.nseconds() as f64 / 1e9)
                            );
                            log::error!("[audio] {message}");
                            let _ = cmd_tx.send(
                                AudioCommand::PipelineError {
                                    pipeline: pipe_weak.clone(),
                                    origin: ErrorOrigin::Shared,
                                    message,
                                    debug: String::new(),
                                    cause: ErrorCause::EndedEarly,
                                },
                            );
                            break;
                        }
                        // Keeps watching: a seek back from
                        // here discards this EndOfTrack and
                        // plays on to another EOS.
                        if claim_end_of_track(&eos, &writer_gen, generation) {
                            writer_tx
                                .send(WriterCommand::EndOfTrack {
                                    emit_finished: true,
                                    generation,
                                })
                                .ok();
                        }
                    }
                    gst::MessageView::Error(err) => {
                        let err_msg = err.error().to_string();
                        let debug_str = err
                            .debug()
                            .map(|s| s.to_string())
                            .unwrap_or_default();
                        let cause = ErrorCause::of_error(
                            err.src(),
                            &err_msg,
                            &debug_str,
                        );
                        log::error!(
                            "GStreamer error (cause {}): {} (debug: {})",
                            cause.as_str(),
                            err_msg,
                            debug_str
                        );
                        // The worker reports it and tears the
                        // pipeline, writer and device down.
                        let _ = cmd_tx.send(
                            AudioCommand::PipelineError {
                                pipeline: pipe_weak.clone(),
                                origin: ErrorOrigin::Shared,
                                message: err_msg,
                                debug: debug_str,
                                cause,
                            },
                        );
                        break;
                    }
                    gst::MessageView::Buffering(b) => {
                        log::debug!(
                            "[audio] direct-alsa: buffering {}%",
                            b.percent()
                        );
                    }
                    _ => {}
                }
            }
        });
    }
}

/// Rebuilds the live track at `position_secs` by re-issuing `PlayUrl` on the
/// worker's own channel: there is no `PlayUrl` function to call, the arm is an
/// inline closure. The reply is watched off-thread purely so a refusal reaches
/// the user rather than stopping playback in silence. A paused track comes
/// back paused (see `PlayUrl`).
fn requeue_track(
    cmd_tx: &mpsc::Sender<AudioCommand>,
    app_handle: &EventSink,
    live: gst::glib::WeakRef<gst::Pipeline>,
    uri: String,
    position_secs: f32,
    context: &'static str,
) {
    let (rebuilt_tx, rebuilt_rx) = mpsc::channel::<Result<(), String>>();
    let app_handle = app_handle.clone();
    std::thread::spawn(move || {
        if let Ok(Err(e)) = rebuilt_rx.recv() {
            let e = worker_error(e);
            log::warn!("{context}: {e}");
            app_handle
                .emit(
                    "audio-error",
                    serde_json::json!({
                        "kind": "playback_error",
                        "message": e,
                        "position": position_secs,
                    }),
                )
                .ok();
        }
    });
    let _ = cmd_tx.send(AudioCommand::PlayUrl {
        uri,
        start_secs: Some(position_secs),
        replaces: Some(live),
        cast: None,
        track_id: None,
        reply: rebuilt_tx,
    });
}

/// What a cast stream built by a `PlayUrl` opens with. A play brings its own;
/// a rebuild carries on the stream it replaces, from where the track now is.
fn cast_stream_start(
    requested: Option<StreamStart>,
    replaced: Option<StreamStart>,
    rebuild: bool,
    start_secs: Option<f32>,
) -> Option<StreamStart> {
    if !rebuild {
        return requested;
    }
    replaced.map(|start| StreamStart {
        start_secs: start_secs.map_or(0.0, f64::from),
        ..start
    })
}

/// Flushing seek on a DirectAlsa pipeline. `frames_written` is the only
/// position this backend reports, and the writer has to be unpaused to take
/// the Flush and to keep draining the appsink while the seek waits on the
/// streaming thread. A paused track stays paused.
fn direct_alsa_seek(
    pipeline: &gst::Pipeline,
    position_secs: f32,
    paused: &AtomicBool,
    writer_tx: Option<&crossbeam_channel::Sender<WriterCommand>>,
    frames_written: &AtomicU64,
    sample_rate: &AtomicU32,
) -> Result<(), String> {
    let was_paused = paused.load(Ordering::Acquire);
    paused.store(false, Ordering::Release);
    if let Some(tx) = writer_tx {
        let _ = tx.send_timeout(WriterCommand::SeekFlush, WRITER_SHUTDOWN_TIMEOUT);
    }
    let pos = gst::ClockTime::from_nseconds((position_secs as f64 * 1_000_000_000.0) as u64);
    let seek_frames = (position_secs as f64 * sample_rate.load(Ordering::Relaxed) as f64) as u64;
    frames_written.store(seek_frames, Ordering::Relaxed);
    let result = pipeline
        .seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, pos)
        .map_err(|e| format!("Seek failed: {e}"));
    if was_paused {
        paused.store(true, Ordering::Release);
    }
    result
}

// ── Audio command protocol ─────────────────────────────────────────────

enum AudioCommand {
    PlayUrl {
        uri: String,
        /// Where the new pipeline should start. `None` starts at the top; `Some`
        /// resumes where an earlier pipeline stopped: a rebuild after a route
        /// change or after leaving exclusive mode, or Play after an error tore
        /// the track down.
        start_secs: Option<f32>,
        /// A rebuild names the pipeline it replaces and is skipped once that
        /// pipeline is gone: whatever replaced it is the user's newer choice.
        replaces: Option<gst::glib::WeakRef<gst::Pipeline>>,
        /// The cast stream this play opens, when casting.
        cast: Option<StreamStart>,
        /// The track this play is of; a rebuild keeps the playing one.
        track_id: Option<u64>,
        reply: Reply<Result<(), String>>,
    },
    Pause {
        reply: Reply<Result<(), String>>,
    },
    Resume {
        reply: Reply<Result<(), String>>,
    },
    Stop {
        /// Set when the worker queues a Stop for itself: only that pipeline.
        only: Option<gst::glib::WeakRef<gst::Pipeline>>,
        reply: Reply<Result<(), String>>,
    },
    SetVolume {
        level: f32,
        reply: Reply<Result<(), String>>,
    },
    SetNormalizationGain {
        gain: f64,
        reply: Reply<Result<(), String>>,
    },
    Seek {
        position_secs: f32,
        reply: Reply<Result<(), String>>,
    },
    /// Posted by a DirectAlsa rebuild's preroll waiter: the seek back to where
    /// the torn-down pipeline was. Abandoned if `generation` is no longer
    /// current.
    ResumeSeek {
        generation: u64,
        position_secs: f32,
    },
    GetPosition {
        reply: Reply<Result<f32, String>>,
    },
    IsFinished {
        reply: Reply<Result<bool, String>>,
    },
    HasPipeline {
        reply: Reply<Result<bool, String>>,
    },
    IsPlaying {
        reply: Reply<Result<bool, String>>,
    },
    SetExclusiveMode {
        enabled: bool,
        device: Option<String>,
        reply: Reply<Result<(), String>>,
    },
    SetBitPerfect {
        enabled: bool,
        reply: Reply<Result<(), String>>,
    },
    SetProxySettings {
        settings: crate::ProxySettings,
        reply: Reply<()>,
    },
    SetGapless {
        enabled: bool,
        reply: Reply<Result<(), String>>,
    },
    // 2b-A2: fields drive the preroll attach (uri, gating metadata, qid).
    SetNextTrack {
        uri: String,
        norm_gain: f64,
        track_id: u64,
        qid: String,
        replay_gain: f64,
        peak_amplitude: f64,
        is_dash: bool,
        reply: Reply<Result<(), String>>,
    },
    ClearNextTrack {
        reply: Reply<Result<(), String>>,
    },
    /// 2b-A3: emitted by concat's notify::active-pad handler once it has verified
    /// (by pad identity) that concat switched to the prerolled next branch.
    /// Fieldless (C6) — the handler reads everything from the `next_bin` slot.
    HandleGaplessAdvance,
    /// Posted by the exclusive writer once it has switched to the armed deck.
    DeckSwitched,
    /// An ERROR posted on a pipeline's bus, with where it came from. The worker
    /// decides whether it ends playback, since only it knows which branch is
    /// playing, which is next, and whether that pipeline is still current.
    PipelineError {
        pipeline: gst::glib::WeakRef<gst::Pipeline>,
        origin: ErrorOrigin,
        message: String,
        debug: String,
        cause: ErrorCause,
    },
    /// The Normal pipeline's terminal EOS.
    PipelineEos {
        pipeline: gst::glib::WeakRef<gst::Pipeline>,
    },
    /// The executor finished taking a branch out of this pipeline.
    BranchDetached {
        pipeline: gst::glib::WeakRef<gst::Pipeline>,
    },
    /// A Normal pipeline built to resume mid-track prerolls paused, so its
    /// opening is never heard; this follows once its seek has landed.
    PlayRebuilt {
        pipeline: gst::glib::WeakRef<gst::Pipeline>,
    },
    /// The exclusive writer has nothing left to play of this generation.
    WriterSilent {
        generation: u64,
    },
    ListDevices {
        reply: Reply<Result<Vec<AudioDevice>, String>>,
    },
    SetOutputTarget {
        target: OutputTarget,
        reply: Reply<Result<Option<StoppedPlayback>, String>>,
    },
}

// ── AudioPlayer (public API unchanged) ─────────────────────────────────

#[derive(Clone)]
pub struct AudioPlayer {
    cmd_tx: mpsc::Sender<AudioCommand>,
    /// Latest exclusive ALSA device set via `SetExclusiveMode`. Mirrored from
    /// the audio thread so the pipeline probe can read it without messaging.
    exclusive_device: Arc<Mutex<Option<String>>>,
    decoded_caps_cell: Arc<Mutex<Option<crate::pipeline_probe::PadCaps>>>,
    output_caps_cell: Arc<Mutex<Option<crate::pipeline_probe::PadCaps>>>,
}

impl AudioPlayer {
    pub fn new(
        app_handle: tauri::AppHandle,
        signal_path: Arc<SignalPathTracker>,
        proxy_settings: crate::ProxySettings,
        equalizer: Arc<Equalizer>,
    ) -> Self {
        Self::with_events(EventSink::app(app_handle), signal_path, proxy_settings, equalizer)
    }

    pub(crate) fn with_events(
        app_handle: EventSink,
        signal_path: Arc<SignalPathTracker>,
        proxy_settings: crate::ProxySettings,
        equalizer: Arc<Equalizer>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<AudioCommand>();
        // Clone a self-sender into the worker so the Normal bus thread can send
        // HandleGaplessAdvance back to this loop (Task 3). `cmd_tx` itself is
        // owned by AudioPlayer, not the worker closure.
        let cmd_tx_worker = cmd_tx.clone();
        let exclusive_device: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let exclusive_device_thread = exclusive_device.clone();
        let decoded_caps_cell: Arc<Mutex<Option<crate::pipeline_probe::PadCaps>>> =
            Arc::new(Mutex::new(None));
        let output_caps_cell: Arc<Mutex<Option<crate::pipeline_probe::PadCaps>>> =
            Arc::new(Mutex::new(None));
        let decoded_cell_thread = Arc::clone(&decoded_caps_cell);
        let output_cell_thread = Arc::clone(&output_caps_cell);

        std::thread::spawn(move || {
            // GST_PLUGIN_PATH is set in main(), before any thread exists.
            gst::init().expect("Failed to initialize GStreamer");

            // Captured once, before anything promotes it. Re-reading this at a
            // later call site would bake the promoted rank in as "original" and
            // the rank would never come back down.
            let original_curl_rank =
                gst::ElementFactory::find("curlhttpsrc").map(|factory| factory.rank());
            let probed = probe_host_caps();

            // Seed from the settings the constructor already received. Without
            // this, nothing pushes a route until the user next presses Save, and
            // a launch with a saved proxy would play every track direct. Moved in
            // by value: `audio_proxy` below is the one live copy the worker reads,
            // and `SetProxySettings` replaces it, so a second shared cell would
            // only be written and never read.
            let audio_proxy = Arc::new(Mutex::new(AudioProxy::new(proxy_settings, probed)));

            // Promotion follows whichever tier is routable; when both are, the
            // routes are identical, so either answers the credentials question.
            {
                let ap = audio_proxy
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let probe_route = ap
                    .route_for(crate::proxy::Capability::Lossy)
                    .or_else(|_| ap.route_for(crate::proxy::Capability::Dash))
                    .unwrap_or(crate::proxy::Route::NoProxy);
                promote_curl_source(&probe_route, original_curl_rank);
            }

            let mut backend: Option<PlaybackBackend> = None;
            // ALSA writer state — lives outside PlaybackBackend so it persists across track changes
            let mut writer_tx: Option<crossbeam_channel::Sender<WriterCommand>> = None;
            let mut writer_thread: Option<JoinHandle<()>> = None;
            let mut writer_stop: Option<Arc<AtomicBool>> = None;
            // Writers that missed their shutdown deadline, kept so the next
            // open of the device can wait for them to let go of it.
            let mut lingering_writers: Vec<JoinHandle<()>> = Vec::new();
            let mut writer_fmt: Option<PcmFormat> = None;
            let mut writer_supported_fmts: Option<Vec<&'static str>> = None;
            let mut writer_supported_rates: Option<Vec<u32>> = None;
            let mut writer_device: Option<String> = None;
            // Track the mode the live writer was spawned in. `bit_perfect` is
            // baked into the writer thread at spawn (it drives reopen format
            // negotiation), so a same-device exclusive↔bit-perfect toggle must
            // force a respawn rather than reuse a stale-mode writer.
            let mut writer_bit_perfect: Option<bool> = None;
            // `None` for a bit-perfect writer. With the slot, the format for
            // pipelines built while the equalizer is active.
            let mut writer_eq: Option<(Arc<EqSlot>, Option<String>)> = None;
            let frames_written = Arc::new(AtomicU64::new(0));
            let current_sample_rate = Arc::new(AtomicU32::new(48000));
            let mut writer_gen = Arc::new(AtomicU64::new(0));
            let paused = Arc::new(AtomicBool::new(false));
            let combined_vol = Arc::new(AtomicU32::new(1.0_f32.to_bits()));
            let deck_shared = handoff::DeckShared::new({
                let worker = cmd_tx_worker.clone();
                Box::new(move || {
                    let _ = worker.send(AudioCommand::DeckSwitched);
                })
            });
            // The worker's half of the armed next track (exclusive).
            let mut next_deck: Option<handoff::NextDeck> = None;
            // The caps cells of a deck that took over, until both have been
            // passed on: a slow one took over before it had any.
            let mut joined_caps: Option<[handoff::CapsCell; 2]> = None;
            // The deck slot, held for the whole of each command: the writer
            // switches tracks only between two commands, never during one.
            let mut held: Option<std::sync::MutexGuard<'_, handoff::Handoff>> = None;
            macro_rules! drop_deck {
                () => {
                    if let Some(deck) = next_deck.take() {
                        // Closed first: without its receiver the pipeline fails.
                        handoff::close_pipeline(deck.pipeline, &deck.sink_closing);
                        if let Some(slot) = held.as_mut() {
                            slot.armed = None;
                        }
                    }
                };
            }

            let mut eos = Arc::new(AtomicBool::new(false));
            // DirectAlsa sets `eos` when the stream is decoded, seconds before
            // the writer has played it out; the track has finished only then.
            let played_out_gen = Arc::new(AtomicU64::new(u64::MAX));
            macro_rules! track_ended {
                () => {
                    match backend.as_ref() {
                        Some(PlaybackBackend::DirectAlsa { .. }) => {
                            played_out_gen.load(Ordering::Acquire)
                                == writer_gen.load(Ordering::Acquire)
                                // A writer that died after the stream ran out
                                // plays nothing more: only a reload does.
                                || (eos.load(Ordering::SeqCst)
                                    && writer_thread.as_ref().is_none_or(|h| h.is_finished()))
                        }
                        _ => eos.load(Ordering::SeqCst),
                    }
                };
            }
            // DirectAlsa, per pipeline: the generation a seek's flush moves the
            // writer to, 0 when no seek is waiting for its flush.
            let mut seek_gen = Arc::new(AtomicU64::new(0));
            // DirectAlsa, per pipeline: the generation the latest EOS belongs to.
            let mut eos_gen = Arc::new(AtomicU64::new(0));
            let tearing_down = Arc::new(AtomicBool::new(false));
            let has_uri = AtomicBool::new(false);

            let mut exclusive = false;
            let mut bit_perfect = false;
            let mut device: Option<String> = None;
            let mut output_target = OutputTarget::Local;

            let mut current_volume: f64 = 1.0;
            let mut current_norm_gain: f64 = 1.0;
            // The gain last asked for, while a joined track's is in its place.
            let mut gain_before_join: Option<f64> = None;
            let mut track_generation: u64 = 0;
            // 2b: under `concat` (adjust-base=true), `query_position(TIME)` re-bases
            // to ~0 at each track boundary — it is per-track, NOT cumulative. So the
            // 2a `position_offset_ns` capture/subtract mechanism is gone (C2).

            // Gapless state. `gapless_setting` defaults to true and is pushed
            // from saved settings at startup via `set_gapless` (the worker has
            // no access to AppState). `cmd_tx_worker` is the self-sender the
            // Normal bus thread clones for gapless advance handling (2b-A3).
            let mut gapless_setting: bool = true;
            let cmd_tx_worker = cmd_tx_worker;

            // 2b-A2: the prerolled next bin. Shared between this worker (dedup /
            // replace / gating), the attach executor (which fills it), and the
            // notify::active-pad handler (2b-A3 advance). Locking is brief and
            // never held across a blocking GStreamer call: the worker locks only
            // to read `track_id`/`qid` for dedup or to overwrite the slot on
            // dispatch; the executor locks only to store/clear after the
            // (off-thread) attach completes. No lock is held across `pipeline.add`
            // / `sync_state_with_parent` / `set_state(Null)` → no deadlock path.
            let next_bin: Arc<Mutex<Option<NextBinState>>> = Arc::new(Mutex::new(None));
            // Set true by 2b-A3's notify handler while concat is switching to the
            // next bin; gates detach/replace (C5) so we never tear down a bin
            // mid-advance. Read by 2b-A3.
            let next_active = Arc::new(AtomicBool::new(false));
            // 2b-A3: the (uridecodebin, branch_queue) of the CURRENTLY-PLAYING
            // track's branch (concat sink_0 at build time). On a gapless advance
            // this finished branch is detached and replaced by the promoted next
            // branch. None when no Normal pipeline is live (or DirectAlsa).
            let mut current_branch: Option<(u64, gst::Element, gst::Element)> = None;
            // The branch id the worker still wants armed as next (0 = none).
            // Changed only under the `next_bin` mutex; see `ExecutorShared`.
            let next_wanted = Arc::new(AtomicU64::new(0));
            // Branch ids that posted an ERROR, filled by the bus sync handler
            // so the executor can refuse to arm a branch that died while it
            // was prerolling.
            let errored_branches: Arc<Mutex<HashSet<u64>>> =
                Arc::new(Mutex::new(HashSet::new()));
            // Whether the user last asked for playing (PlayUrl/Resume) or
            // paused (Pause). Re-applied after branch errors and detaches.
            let mut want_playing = false;
            // The URI of whatever is playing now. The worker otherwise retains
            // none: `uri` is local to the `PlayUrl` arm, and the only surviving
            // state is `has_uri`. Without it a route change mid-track has nothing
            // to re-issue, and this whole path is a no-op.
            let mut current_uri: Option<String> = None;
            // What the playing cast stream opened with, kept for a rebuild.
            let mut current_cast: Option<StreamStart> = None;
            // The track playing now, as its play or gapless advance named it.
            let mut current_track: Option<u64> = None;
            // A start position a `PlayUrl` has yet to land. Reported as the
            // position until it does: the pipeline reads ~0 or nothing while it
            // prerolls, and an error in that window must not lose where the
            // track was.
            let pending_start: Arc<Mutex<Option<PendingStart>>> = Arc::new(Mutex::new(None));
            let mut start_token: u64 = 0;
            // When the last gapless advance happened: for a moment after it the
            // position query still reads the previous track's runtime.
            let mut advanced_at: Option<std::time::Instant> = None;
            // Bumped by every `SetProxySettings`. The executor snapshots it before
            // it starts prerolling and re-reads it under the `next_bin` mutex
            // before storing, so a branch built under the previous route is
            // discarded instead of being armed as the next playing track.
            let route_generation = Arc::new(AtomicU64::new(0));
            // The generation the live pipeline's hook was built under. Sampled
            // at each build in `PlayUrl`, carried in every `AttachJob::Attach`,
            // and compared there: `SetProxySettings` bumps the generation and
            // only then queues the rebuild on the self-sender, so a
            // `SetNextTrack` landing in that gap is served by the pipeline that
            // is about to be replaced.
            let mut pipeline_route_generation: u64 = 0;

            // Serialized attach/detach executor thread (C3). The worker dispatches
            // jobs here and returns immediately — it never blocks on pad-slot ops.
            let (attach_tx, attach_rx) = mpsc::channel::<AttachJob>();
            {
                let shared = ExecutorShared {
                    next_bin: Arc::clone(&next_bin),
                    next_wanted: Arc::clone(&next_wanted),
                    errored_branches: Arc::clone(&errored_branches),
                    audio_proxy: Arc::clone(&audio_proxy),
                    route_generation: Arc::clone(&route_generation),
                    worker: cmd_tx_worker.clone(),
                };
                std::thread::spawn(move || run_attach_executor(attach_rx, shared));
            }

            // Takes the prerolled next branch out of the slot and cancels any
            // preroll still in flight, as one step under the slot's mutex.
            // Unless `force`, leaves it alone once concat is switching to it:
            // `next_active` is set under this mutex, so checking it here closes
            // the window a check before locking leaves open.
            let release_next = |next_bin: &Arc<Mutex<Option<NextBinState>>>, force: bool| {
                let mut guard = next_bin.lock().unwrap_or_else(|p| p.into_inner());
                if !force && next_active.load(Ordering::Acquire) {
                    return None;
                }
                next_wanted.store(0, Ordering::Release);
                guard.take()
            };
            // Whether a weak pipeline reference names the live backend's
            // pipeline. Both sides gone is not a match: nothing is playing.
            let is_live = |weak: &gst::glib::WeakRef<gst::Pipeline>,
                           backend: &Option<PlaybackBackend>| {
                matches!(
                    (weak.upgrade(), backend.as_ref()),
                    (Some(p), Some(b)) if &p == b.pipeline()
                )
            };
            // The next track the worker last dispatched for preroll, so a
            // repeat request while it prerolls is not prerolled twice.
            let mut wanted_next: Option<(u64, u64, String)> = None;

            // The playing track's position in seconds; 0 with nothing playing.
            macro_rules! position_now {
                () => {{
                    let mut guard = pending_start.lock().unwrap_or_else(|p| p.into_inner());
                    let pending = match (*guard, backend.as_ref()) {
                        (Some(start), Some(PlaybackBackend::Normal { pipeline, .. })) => {
                            match (start.seeked_at, pipeline.query_position::<gst::ClockTime>()) {
                                // Landed: within reach of the target, or long
                                // enough ago that the query is to be believed.
                                (Some(at), Some(pos))
                                    if pos.nseconds() as f32 / 1e9 >= start.secs - 2.0
                                        || at.elapsed() > std::time::Duration::from_secs(3) =>
                                {
                                    *guard = None;
                                    None
                                }
                                _ => Some(start.secs),
                            }
                        }
                        (Some(start), Some(_)) => Some(start.secs),
                        _ => None,
                    };
                    drop(guard);
                    match (pending, backend.as_ref()) {
                        (Some(secs), _) => secs,
                        // 2b (C2): under concat (adjust-base=true) query_position
                        // re-bases per track, so it is already B-relative.
                        (_, Some(PlaybackBackend::Normal { pipeline, .. })) => pipeline
                            .query_position::<gst::ClockTime>()
                            .map(|pos| pos.nseconds() as f32 / 1_000_000_000.0)
                            .unwrap_or(0.0),
                        (_, Some(PlaybackBackend::DirectAlsa { .. })) => {
                            let frames = frames_written.load(Ordering::Relaxed);
                            let rate = current_sample_rate.load(Ordering::Relaxed);
                            if rate > 0 {
                                frames as f32 / rate as f32
                            } else {
                                0.0
                            }
                        }
                        (_, None) => 0.0,
                    }
                }};
            }

            // Ends playback and releases the pipeline (and, in exclusive mode,
            // the writer and the device). Shared by `Stop` and a fatal
            // `PipelineError`.
            macro_rules! stop_playback {
                () => {{
                    drop_deck!();
                    joined_caps = None;
                    *pending_start.lock().unwrap_or_else(|p| p.into_inner()) = None;
                    // 2b-A3 (detach matrix): the whole pipeline goes, so the
                    // next-bin + current-branch elements die with it. Just null
                    // the gapless slots (no executor detach — moot, and it would
                    // race the impending set_state(Null)).
                    drop(release_next(&next_bin, true));
                    next_active.store(false, Ordering::Release);
                    current_branch = None;
                    want_playing = false;
                    // Cleared with `has_uri` below: nothing is playing, so a
                    // later route change has nothing to resume.
                    current_uri = None;
                    current_cast = None;
                    current_track = None;
                    equalizer.set_playing(Playing::Nothing);
                    match backend.take() {
                        Some(PlaybackBackend::Normal {
                            pipeline, cast, ..
                        }) => {
                            if let Some(bus) = pipeline.bus() {
                                bus.set_flushing(true);
                            }
                            if let Some(cast) = cast {
                                cast.retire();
                            }
                            eos.store(false, Ordering::SeqCst);
                            has_uri.store(false, Ordering::SeqCst);
                            std::thread::spawn(move || {
                                pipeline.set_state(gst::State::Null).ok();
                            });
                            *decoded_cell_thread.lock().unwrap() = None;
                            *output_cell_thread.lock().unwrap() = None;
                            Ok(())
                        }
                        Some(PlaybackBackend::DirectAlsa { pipeline, sink_closing, .. }) => {
                            // Bump generation so writer discards stale data,
                            // then unblock and shut down
                            paused.store(false, Ordering::Release);
                            track_generation += 1;
                            writer_gen.store(track_generation, Ordering::Release);
                            if let Some(bus) = pipeline.bus() {
                                bus.set_flushing(true);
                            }
                            // Lets a blocked appsink callback give up, so the
                            // pipeline reaches Null even while the writer is
                            // not reading.
                            sink_closing.store(true, Ordering::Release);
                            pipeline.set_state(gst::State::Null).ok();
                            let _ = pipeline.state(gst::ClockTime::from_mseconds(500));
                            drop(pipeline);
                            lingering_writers.extend(shutdown_writer(
                                writer_tx.take(),
                                writer_thread.take(),
                                writer_stop.take(),
                                &paused,
                                WRITER_SHUTDOWN_TIMEOUT,
                            ));
                            eos.store(false, Ordering::SeqCst);
                            has_uri.store(false, Ordering::SeqCst);
                            *decoded_cell_thread.lock().unwrap() = None;
                            *output_cell_thread.lock().unwrap() = None;
                            Ok::<(), String>(())
                        }
                        None => {
                            // Clean up orphaned writer (e.g. pipeline build failed after spawn)
                            lingering_writers.extend(shutdown_writer(
                                writer_tx.take(),
                                writer_thread.take(),
                                writer_stop.take(),
                                &paused,
                                WRITER_SHUTDOWN_TIMEOUT,
                            ));
                            Ok(())
                        }
                    }
                }};
            }

            macro_rules! pause_playback {
                () => {{
                    let result: Result<(), String> = match backend.as_ref() {
                        Some(PlaybackBackend::Normal { pipeline, .. }) => pipeline
                            .set_state(gst::State::Paused)
                            .map(|_| ())
                            .map_err(|e| format!("Failed to pause: {e}")),
                        Some(PlaybackBackend::DirectAlsa { pipeline, .. }) => {
                            // The writer must keep draining until the pipeline
                            // is paused: the appsink callback blocks in `send`
                            // while holding the sink's preroll lock, which the
                            // PLAYING→PAUSED transition needs. Freezing the
                            // writer first deadlocks this thread (#233).
                            let (_, cur, pending) = pipeline.state(gst::ClockTime::ZERO);
                            let target =
                                if pending == gst::State::VoidPending { cur } else { pending };
                            if target != gst::State::Paused {
                                paused.store(false, Ordering::Release);
                            }
                            let result = pipeline
                                .set_state(gst::State::Paused)
                                .map(|_| ())
                                .map_err(|e| format!("Failed to pause decode: {e}"));
                            if result.is_ok() {
                                paused.store(true, Ordering::Release);
                            }
                            result
                        }
                        // Nothing is playing (stopped, or torn down after an
                        // error), so paused is already true. An error here
                        // left the play button stuck on "playing".
                        None => Ok(()),
                    };
                    if result.is_ok() {
                        want_playing = false;
                    }
                    result
                }};
            }

            while let Ok(cmd) = {
                drop(held.take());
                cmd_rx.recv()
            } {
                held = Some(deck_shared.slot.lock().unwrap_or_else(|p| p.into_inner()));
                // The writer has moved on to the next track: follow it before
                // anything else, so that every command acts on what is playing.
                if let Some(id) = held.as_mut().and_then(|slot| slot.promoted.take()) {
                    match next_deck.take() {
                        Some(deck) if deck.id == id => {
                            log::debug!("[audio] gapless: following to track {} ({})", deck.track_id, deck.qid);
                            if let Some(PlaybackBackend::DirectAlsa { pipeline, sink_closing, .. }) = backend.take() {
                                handoff::close_pipeline(pipeline, &sink_closing);
                            }
                            backend = Some(PlaybackBackend::DirectAlsa {
                                pipeline: deck.pipeline,
                                user_volume_el: None,
                                norm_volume_el: None,
                                sink_closing: deck.sink_closing,
                            });
                            writer_gen = deck.gen;
                            eos = deck.eos;
                            seek_gen = deck.seek_gen;
                            eos_gen = deck.eos_gen;
                            track_generation += 1;
                            current_uri = Some(deck.uri);
                            current_track = Some(deck.track_id);
                            *decoded_cell_thread.lock().unwrap() = None;
                            *output_cell_thread.lock().unwrap() = None;
                            joined_caps = Some([deck.decoded_cell, deck.output_cell]);
                            if !bit_perfect {
                                gain_before_join.get_or_insert(current_norm_gain);
                                apply_normalization_gain(
                                    deck.norm_gain,
                                    &mut current_norm_gain,
                                    None,
                                    &combined_vol,
                                    current_volume,
                                    &signal_path,
                                );
                            }
                            has_uri.store(true, Ordering::SeqCst);
                            *pending_start.lock().unwrap_or_else(|p| p.into_inner()) = None;
                            wanted_next = None;
                            advanced_at = None;
                        }
                        other => {
                            log::warn!("[audio] gapless: switched to deck {id}, which is not the one armed");
                            next_deck = other;
                        }
                    }
                }
                if let Some([decoded, output]) = &joined_caps {
                    let decoded = handoff::pass_on(decoded, &decoded_cell_thread);
                    let output = handoff::pass_on(output, &output_cell_thread);
                    if decoded && output {
                        joined_caps = None;
                    }
                }
                match cmd {
                    AudioCommand::PlayUrl {
                        uri,
                        start_secs,
                        replaces,
                        cast,
                        track_id,
                        reply,
                    } => {
                        // A rebuild of a paused track comes back paused. Read
                        // here, not when the rebuild was queued: a Pause or
                        // Resume handled in between is the newer intent.
                        let rebuild = replaces.is_some();
                        let start_paused = rebuild && !want_playing;
                        let mut start_secs = start_secs;
                        if let Some(replaces) = replaces {
                            if !is_live(&replaces, &backend) {
                                // Rebuilding a pipeline that has since been stopped
                                // or replaced would restart playback nobody asked
                                // for. Ok, so the rebuild watcher stays silent.
                                log::debug!("[audio] rebuild skipped: its pipeline is gone");
                                reply.send(Ok(())).ok();
                                continue;
                            }
                            // Likewise the position: a Seek handled since the
                            // rebuild was queued moved the track.
                            start_secs = Some(position_now!());
                        } else if let Some(gain) = gain_before_join.take() {
                            // Its gain is sent ahead of it, and a join came in
                            // between: that gain is this track's, not the one
                            // the join put in its place.
                            apply_normalization_gain(
                                gain,
                                &mut current_norm_gain,
                                None,
                                &combined_vol,
                                current_volume,
                                &signal_path,
                            );
                        }
                        let cast_start = cast_stream_start(cast, current_cast, rebuild, start_secs);
                        drop_deck!();
                        joined_caps = None;
                        start_token += 1;
                        let token = start_token;
                        advanced_at = None;
                        *pending_start.lock().unwrap_or_else(|p| p.into_inner()) =
                            start_secs.map(|secs| PendingStart { token, secs, seeked_at: None });
                        let result = (|| -> Result<(), String> {
                            // ── Teardown old backend (GStreamer pipeline only) ──
                            if let Some(old_backend) = backend.take() {
                                tearing_down.store(true, Ordering::SeqCst);

                                match old_backend {
                                    PlaybackBackend::Normal {
                                        pipeline,
                                        user_volume_el,
                                        cast,
                                        ..
                                    } => {
                                        if let Some(bus) = pipeline.bus() {
                                            bus.set_flushing(true);
                                        }
                                        if let Some(cast) = cast {
                                            cast.retire();
                                        }
                                        let old_pipe = pipeline;
                                        std::thread::spawn(move || {
                                            // Fade out
                                            if let Some(ref vol) = user_volume_el {
                                                for i in (0..=10).rev() {
                                                    vol.set_property("volume", slider_to_amplitude(current_volume) * (i as f64 / 10.0));
                                                    std::thread::sleep(std::time::Duration::from_millis(10));
                                                }
                                            }
                                            old_pipe.set_state(gst::State::Null).ok();
                                        });
                                    }
                                    PlaybackBackend::DirectAlsa { pipeline, sink_closing, .. } => {
                                        // Unblock writer if paused, then bump generation —
                                        // writer instantly discards stale Data, channel
                                        // drains fast, pipeline can reach Null without blocking.
                                        paused.store(false, Ordering::Release);
                                        // First, or late audio of this pipeline
                                        // could carry the new generation.
                                        sink_closing.store(true, Ordering::Release);
                                        track_generation += 1;
                                        writer_gen.store(track_generation, Ordering::Release);
                                        if let Some(ref tx) = writer_tx {
                                            let _ = tx.send_timeout(
                                                WriterCommand::Flush,
                                                std::time::Duration::from_millis(200),
                                            );
                                        }
                                        if let Some(bus) = pipeline.bus() {
                                            bus.set_flushing(true);
                                        }
                                        pipeline.set_state(gst::State::Null).ok();
                                        let _ = pipeline.state(gst::ClockTime::from_mseconds(500));
                                        drop(pipeline);
                                    }
                                }

                                log::debug!("[audio] teardown: complete");
                            }
                            // 2b-A3 (detach matrix): the whole old pipeline is being
                            // torn down (its elements die with it), so we don't dispatch
                            // an executor detach — just null the gapless slots. The
                            // executor detach would be moot (and could race the new
                            // pipeline). Clearing `next_active` releases any in-flight
                            // advance gate, which is correct on a hard re-play.
                            drop(release_next(&next_bin, true));
                            next_active.store(false, Ordering::Release);
                            current_branch = None;
                            errored_branches
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .clear();

                            tearing_down.store(false, Ordering::SeqCst);
                            eos.store(false, Ordering::SeqCst);
                            has_uri.store(true, Ordering::SeqCst);
                            frames_written.store(0, Ordering::Relaxed);

                            // Exclusive and bit-perfect are not used while casting.
                            let casting = matches!(output_target, OutputTarget::Cast(_));
                            let direct = !casting && (exclusive || bit_perfect);

                            // Leaving exclusive output frees the DAC before
                            // anything below can refuse the track.
                            if !direct {
                                lingering_writers.extend(shutdown_writer(
                                    writer_tx.take(),
                                    writer_thread.take(),
                                    writer_stop.take(),
                                    &paused,
                                    WRITER_SHUTDOWN_TIMEOUT,
                                ));
                                // The old writer's last report must not count for this track.
                                track_generation += 1;
                                writer_gen.store(track_generation, Ordering::Release);
                                // The sound server can't take a DAC an old writer still holds.
                                reap_lingering_writers(&mut lingering_writers, WRITER_REAP_TIMEOUT);
                                #[cfg(target_os = "linux")]
                                crate::device_reserve::release_parked();
                            }

                            *decoded_cell_thread.lock().unwrap() = None;
                            *output_cell_thread.lock().unwrap() = None;
                            signal_path.reset_for_track();
                            // Its gain was sent ahead of it.
                            signal_path.set_norm_gain_factor(current_norm_gain as f32);
                            if let OutputTarget::Cast(tap) = &output_target {
                                signal_path
                                    .set_backend("Cast", Some(tap.device_name().to_string()));
                            } else if direct {
                                signal_path.set_backend("DirectAlsa", device.clone());
                            } else {
                                signal_path.set_backend("Normal", None);
                            }
                            signal_path.set_audio_modes(direct && exclusive, direct && bit_perfect);

                            // One decision for both arms below. Each used to
                            // sniff the URI for itself, and neither could see
                            // the other's answer.
                            let is_dash = uri.starts_with("data:application/dash");
                            let route = {
                                let ap = audio_proxy.lock().unwrap_or_else(|p| p.into_inner());
                                ap.route_for(capability_of(is_dash))
                            };
                            let route = match route {
                                Ok(r) => r,
                                Err(blocked) => {
                                    // Refuse rather than play direct. This is the
                                    // containment boundary: the gapless advance
                                    // path reaches no Tauri command, so a
                                    // command-layer check cannot cover it.
                                    log::warn!("[proxy] refusing playback: {}", blocked.cause);
                                    return Err(format!("proxy blocked: {}", blocked.cause));
                                }
                            };
                            if matches!(route, crate::proxy::Route::Via { .. })
                                && !http_source_is_configurable()
                            {
                                return Err("proxy blocked: this system's https source \
                                            cannot be pointed at a proxy"
                                    .to_string());
                            }
                            // Stamp the pipeline both arms below are about to
                            // build with the generation this route came from.
                            pipeline_route_generation = route_generation.load(Ordering::Acquire);

                            if direct {
                                // ── DirectAlsa path ──
                                #[cfg(not(target_os = "linux"))]
                                return Err("Exclusive/bit-perfect mode requires Linux".into());

                                #[cfg(target_os = "linux")]
                                {
                                    let dev = device.as_deref().ok_or_else(|| {
                                        "No audio device selected for exclusive mode".to_string()
                                    })?;

                                    let default_fmt = PcmFormat {
                                        sample_rate: 48000,
                                        channels: 2,
                                        gst_format: "S32LE".to_string(),
                                        bytes_per_sample: 4,
                                    };

                                    // Also when nothing was torn down above: a start that
                                    // failed can have left commands in the queue, and this
                                    // makes them stale.
                                    track_generation += 1;
                                    writer_gen.store(track_generation, Ordering::Release);

                                    // Reuse writer if alive, otherwise spawn new one
                                    let writer_alive = writer_thread
                                        .as_ref()
                                        .map(|h| !h.is_finished())
                                        .unwrap_or(false);

                                    let device_changed = writer_device.as_deref() != Some(dev);
                                    let mode_changed = writer_bit_perfect != Some(bit_perfect);

                                    if !writer_alive || writer_tx.is_none() || device_changed || mode_changed {
                                        lingering_writers.extend(shutdown_writer(
                                            writer_tx.take(),
                                            writer_thread.take(),
                                            writer_stop.take(),
                                            &paused,
                                            WRITER_SHUTDOWN_TIMEOUT,
                                        ));
                                        reap_lingering_writers(
                                            &mut lingering_writers,
                                            WRITER_REAP_TIMEOUT,
                                        );
                                        let stop = Arc::new(AtomicBool::new(false));
                                        let eq = (!bit_perfect).then(EqSlot::new);
                                        let (tx, handle, negotiated_fmt, supported_gst_fmts, supported_rates, (card, pcm), eq_format) = spawn_alsa_writer(
                                            dev,
                                            &default_fmt,
                                            app_handle.clone(),
                                            Arc::clone(&tearing_down),
                                            Arc::clone(&frames_written),
                                            Arc::clone(&current_sample_rate),
                                            Arc::clone(&writer_gen),
                                            Arc::clone(&played_out_gen),
                                            Arc::clone(&paused),
                                            Arc::clone(&stop),
                                            bit_perfect,
                                            Arc::clone(&combined_vol),
                                            Arc::clone(&signal_path),
                                            Arc::clone(&decoded_cell_thread),
                                            Arc::clone(&output_cell_thread),
                                            Arc::clone(&deck_shared),
                                            eq.clone(),
                                            cmd_tx_worker.clone(),
                                        )?;
                                        writer_tx = Some(tx);
                                        writer_thread = Some(handle);
                                        writer_stop = Some(stop);
                                        writer_fmt = Some(negotiated_fmt);
                                        writer_supported_fmts = Some(supported_gst_fmts);
                                        writer_supported_rates = Some(supported_rates);
                                        writer_device = Some(dev.to_string());
                                        writer_bit_perfect = Some(bit_perfect);
                                        if let Some(slot) = &eq {
                                            equalizer.bind_exclusive(slot, dev, card, pcm);
                                        }
                                        writer_eq = eq.map(|slot| (slot, eq_format));
                                    }

                                    let wtx = writer_tx.as_ref().unwrap().clone();

                                    // Build appsink pipeline
                                    let fmt_for_pipeline = writer_fmt.as_ref().unwrap_or(&default_fmt);
                                    let supported_fmts_for_pipeline = writer_supported_fmts.as_deref().unwrap_or(&["S32LE"]);
                                    let supported_rates_for_pipeline = writer_supported_rates.as_deref().unwrap_or(&[44100, 48000]);
                                    let sink_closing = Arc::new(AtomicBool::new(false));
                                    seek_gen = Arc::new(AtomicU64::new(0));
                                    eos_gen = Arc::new(AtomicU64::new(0));
                                    let (pipe, u_vol, n_vol) = build_appsink_pipeline(
                                        &uri,
                                        is_dash,
                                        route,
                                        exclusive,
                                        bit_perfect,
                                        writer_eq
                                            .as_ref()
                                            .filter(|(slot, _)| slot.is_active())
                                            .and_then(|(_, format)| format.clone()),
                                        wtx.clone(),
                                        Arc::clone(&writer_gen),
                                        Arc::clone(&sink_closing),
                                        Arc::clone(&seek_gen),
                                        Arc::clone(&eos_gen),
                                        fmt_for_pipeline,
                                        supported_fmts_for_pipeline,
                                        supported_rates_for_pipeline,
                                        Arc::clone(&decoded_cell_thread),
                                        Arc::clone(&output_cell_thread),
                                        None,
                                    )?;

                                    // Start pipeline directly — errors come via bus watcher
                                    pipe.set_state(gst::State::Playing)
                                        .map_err(|e| format!("Failed to start playback: {e}"))?;

                                    watch_direct_bus(
                                        &pipe,
                                        Arc::clone(&eos),
                                        wtx,
                                        Arc::clone(&writer_gen),
                                        Arc::clone(&eos_gen),
                                        cmd_tx_worker.clone(),
                                        &uri,
                                    );

                                    backend = Some(PlaybackBackend::DirectAlsa {
                                        pipeline: pipe,
                                        user_volume_el: u_vol,
                                        norm_volume_el: n_vol,
                                        sink_closing,
                                    });
                                    equalizer.set_playing(if bit_perfect {
                                        Playing::BitPerfect
                                    } else {
                                        Playing::Exclusive
                                    });
                                }
                            } else {
                                // ── Normal path (unchanged) ──
                                let pipe = gst::Pipeline::new();
                                watch_pipeline_sources(&pipe, route);
                                // 2b: legacy `uridecodebin` per branch. `concat` does the
                                // gapless switching, so we no longer need uridecodebin3 /
                                // about-to-finish. Legacy uridecodebin handles Tidal
                                // `data:application/dash+xml` URIs and works on GStreamer
                                // < 1.24.
                                let branch_id = new_branch_id();
                                let uridecodebin = make_stream_decodebin(
                                    &uri,
                                    Some(&branch_element_name(branch_id, "udb")),
                                )?;
                                // Per-branch upstream queue (C1): decouples the decoder from
                                // concat's gate so the next branch can pre-buffer ahead while
                                // the current track plays. With one branch it's a passthrough.
                                // 15s of decoded reservoir for slow-internet cushion.
                                let branch_queue = gst::ElementFactory::make("queue")
                                    .name(branch_element_name(branch_id, "queue"))
                                    .property("max-size-time", 15_000_000_000u64)
                                    .property("max-size-buffers", 0u32)
                                    .property("max-size-bytes", 0u32)
                                    .build()
                                    .map_err(|e| format!("Failed to create branch queue: {e}"))?;
                                // `concat` at the head of the chain. With a single sink pad it
                                // is a passthrough (identical signal path to the old direct
                                // chain); the gapless second branch attaches in 2b-A2.
                                let concat = gst::ElementFactory::make("concat")
                                    .name("gapless-concat")
                                    .build()
                                    .map_err(|e| format!("Failed to create concat: {e}"))?;
                                let (audioconvert, sink, user_vol, norm_vol, cast) =
                                    if let OutputTarget::Cast(tap) = &output_target {
                                        pipe.add_many([&uridecodebin, &branch_queue, &concat])
                                            .map_err(|e| format!("Failed to add elements: {e}"))?;
                                        let tail = build_cast_tail(
                                            &pipe,
                                            tap.begin_stream(cast_start),
                                            current_norm_gain,
                                            Arc::clone(tap),
                                        )?;
                                        concat.link(&tail.head).map_err(|e| {
                                            format!("Failed to link cast chain: {e}")
                                        })?;
                                        mark_cast_boundaries(&concat, tail.boundary);
                                        let cast = CastLink {
                                            tap: Arc::clone(tap),
                                            pump: tail.pump,
                                        };
                                        (tail.head, None, None, tail.norm_vol, Some(cast))
                                    } else {
                                        let audioconvert =
                                            gst::ElementFactory::make("audioconvert")
                                                .build()
                                                .map_err(|e| {
                                                    format!("Failed to create audioconvert: {e}")
                                                })?;
                                        let audioresample =
                                            gst::ElementFactory::make("audioresample")
                                                .build()
                                                .map_err(|e| {
                                                    format!("Failed to create audioresample: {e}")
                                                })?;
                                        let norm_vol = gst::ElementFactory::make("volume")
                                            .property("volume", current_norm_gain)
                                            .build()
                                            .map_err(|e| {
                                                format!("Failed to create norm volume: {e}")
                                            })?;
                                        let user_vol = gst::ElementFactory::make("volume")
                                            .property("volume", slider_to_amplitude(current_volume))
                                            .build()
                                            .map_err(|e| {
                                                format!("Failed to create user volume: {e}")
                                            })?;
                                        let sink = gst::ElementFactory::make("autoaudiosink")
                                            .build()
                                            .map_err(|e| {
                                                format!("Failed to create autoaudiosink: {e}")
                                            })?;

                                        pipe.add_many([
                                            &uridecodebin,
                                            &branch_queue,
                                            &concat,
                                            &audioconvert,
                                            &audioresample,
                                            &norm_vol,
                                            &user_vol,
                                            &sink,
                                        ])
                                        .map_err(|e| format!("Failed to add elements: {e}"))?;
                                        // Static chain: concat → audioconvert → … → sink.
                                        // (uridecodebin → branch_queue is dynamic via pad_added;
                                        // branch_queue.src → concat sink_0 is linked below.)
                                        gst::Element::link_many([
                                            &concat,
                                            &audioconvert,
                                            &audioresample,
                                            &norm_vol,
                                            &user_vol,
                                            &sink,
                                        ])
                                        .map_err(|e| format!("Failed to link chain: {e}"))?;
                                        add_normal_eq(
                                            &pipe,
                                            &audioresample,
                                            [&norm_vol, &user_vol, &sink],
                                            equalizer.normal_slot(),
                                        )
                                        .map_err(|e| format!("Failed to add equalizer: {e}"))?;
                                        (audioconvert, Some(sink), Some(user_vol), norm_vol, None)
                                    };

                                // N2: connect notify::active-pad BEFORE requesting sink_0.
                                // gstconcat fires `notify` synchronously inside
                                // request_pad_simple when current_sinkpad is NULL; the
                                // first-fire-suppressing counter absorbs that.
                                //
                                // 2b-A3 (C4): on every subsequent fire we gate on
                                // active-pad IDENTITY, not a bare counter. We read
                                // `concat.active-pad` and only treat it as a gapless
                                // advance when its peer's parent is the currently-prerolled
                                // next bin's `branch_queue`. A transition to `None` (final
                                // EOS) or to a stale/unknown pad is ignored. This makes the
                                // handler robust across attach/detach churn.
                                let notify_count = Arc::new(AtomicU32::new(0));
                                let next_bin_notify = Arc::clone(&next_bin);
                                let next_active_notify = Arc::clone(&next_active);
                                let cmd_tx_notify = cmd_tx_worker.clone();
                                concat.connect_notify(Some("active-pad"), move |concat, _pspec| {
                                    let prev = notify_count.fetch_add(1, Ordering::AcqRel);
                                    if prev == 0 {
                                        // Initial sink_0 activation from request_pad_simple.
                                        log::debug!("[gapless-diag] notify active-pad fire #1 (initial sink_0), suppressed");
                                        return;
                                    }
                                    // Read the new active pad. None → final EOS transition; ignore.
                                    let Some(active_pad) = concat.property::<Option<gst::Pad>>("active-pad")
                                    else {
                                        // Dump concat's sink-pad situation so we can tell WHY it
                                        // went terminal: did sink_1 exist at all (timing), and was
                                        // it linked / already-EOS?
                                        let pads: Vec<String> = concat
                                            .sink_pads()
                                            .into_iter()
                                            .map(|p| {
                                                let linked = p.peer().is_some();
                                                format!("{}(linked={linked})", p.name())
                                            })
                                            .collect();
                                        log::debug!(
                                            "[gapless-diag] notify active-pad fire #{} → None (terminal). concat sink pads: [{}]",
                                            prev + 1,
                                            pads.join(", ")
                                        );
                                        return;
                                    };
                                    log::debug!("[gapless-diag] notify active-pad fire #{} → pad {}", prev + 1, active_pad.name());
                                    // Identity: the active pad's peer (a queue src) must belong
                                    // to the prerolled next bin's branch_queue. This is the only
                                    // transition we treat as a gapless advance.
                                    let peer_parent =
                                        active_pad.peer().and_then(|p| p.parent_element());
                                    // `next_active` is set under the slot's mutex, so
                                    // the worker never takes this branch out of the
                                    // slot after concat has switched to it.
                                    let is_next = {
                                        match next_bin_notify.lock() {
                                            Ok(guard) => {
                                                let is_next = guard.as_ref().is_some_and(|nb| {
                                                    peer_parent
                                                        .as_ref()
                                                        .is_some_and(|parent| parent == &nb.branch_queue)
                                                });
                                                if is_next {
                                                    next_active_notify.store(true, Ordering::Release);
                                                }
                                                is_next
                                            }
                                            Err(_) => false,
                                        }
                                    };
                                    if !is_next {
                                        // Stale pad / not our next bin → not an advance.
                                        log::debug!("[gapless-diag] notify active-pad: peer_parent does NOT match next_bin.branch_queue (next_bin present={}); not an advance", next_bin_notify.lock().map(|g| g.is_some()).unwrap_or(false));
                                        return;
                                    }
                                    log::debug!("[gapless-diag] notify active-pad: MATCH next bin → dispatching HandleGaplessAdvance");
                                    // Hand off to the worker. Keep this minimal — we're on
                                    // the streaming thread.
                                    let _ = cmd_tx_notify.send(AudioCommand::HandleGaplessAdvance);
                                });

                                // Request concat sink_0 and link the branch queue into it.
                                let concat_sink_0 = concat
                                    .request_pad_simple("sink_%u")
                                    .ok_or_else(|| "concat refused initial sink pad".to_string())?;
                                let queue_src = branch_queue
                                    .static_pad("src")
                                    .ok_or_else(|| "branch queue has no src pad".to_string())?;
                                queue_src
                                    .link(&concat_sink_0)
                                    .map_err(|e| format!("Failed to link queue→concat: {e}"))?;

                                // Pad probe on audioconvert.sink — captures the codec's raw output
                                // (pre-conversion). audioconvert.src would show the post-promotion
                                // format when the downstream capsfilter is locked, which is misleading.
                                if let Some(sink_pad) = audioconvert.static_pad("sink") {
                                    let cell = Arc::clone(&decoded_cell_thread);
                                    sink_pad.add_probe(gst::PadProbeType::EVENT_DOWNSTREAM, move |_pad, info| {
                                        if let Some(gst::PadProbeData::Event(ref event)) = info.data {
                                            if let gst::EventView::Caps(caps_event) = event.view() {
                                                let caps = caps_event.caps();
                                                if let Some(fmt) = parse_pcm_format(caps) {
                                                    if let Ok(mut guard) = cell.lock() {
                                                        *guard = Some(crate::pipeline_probe::PadCaps {
                                                            format: fmt.gst_format.clone(),
                                                            rate: fmt.sample_rate,
                                                            channels: fmt.channels,
                                                        });
                                                    }
                                                }
                                            }
                                        }
                                        gst::PadProbeReturn::Ok
                                    });
                                }

                                // autoaudiosink is a bin — its real child sink
                                // (pulsesink/pipewiresink/alsasink) is added asynchronously.
                                // Hook child-added to attach a CAPS probe on the real sink's pad.
                                // Race trade-off: if the child is added BEFORE this signal handler
                                // is connected, the initial CAPS event is missed and output_cell
                                // stays None until the next caps event (e.g., format renegotiation)
                                // or until the 2s heartbeat triggers a refresh; the diagram
                                // gracefully shows "—" until then. In practice the connect happens
                                // before the pipeline transitions to PAUSED, so the race is rare.
                                if let Some(sink_bin) =
                                    sink.and_then(|s| s.dynamic_cast::<gst::Bin>().ok())
                                {
                                    let output_cell = Arc::clone(&output_cell_thread);
                                    sink_bin.connect_element_added(move |_bin, element| {
                                        let cell = Arc::clone(&output_cell);
                                        if let Some(sink_pad) = element.static_pad("sink") {
                                            sink_pad.add_probe(gst::PadProbeType::EVENT_DOWNSTREAM, move |_pad, info| {
                                                if let Some(gst::PadProbeData::Event(ref event)) = info.data {
                                                    if let gst::EventView::Caps(caps_event) = event.view() {
                                                        let caps = caps_event.caps();
                                                        if let Some(fmt) = parse_pcm_format(caps) {
                                                            if let Ok(mut guard) = cell.lock() {
                                                                *guard = Some(crate::pipeline_probe::PadCaps {
                                                                    format: fmt.gst_format.clone(),
                                                                    rate: fmt.sample_rate,
                                                                    channels: fmt.channels,
                                                                });
                                                            }
                                                        }
                                                    }
                                                }
                                                gst::PadProbeReturn::Ok
                                            });
                                        }
                                    });
                                }

                                // uridecodebin(A) → branch_queue (dynamic). The branch
                                // queue's src is already linked to concat sink_0.
                                let branch_queue_weak = branch_queue.downgrade();
                                uridecodebin.connect_pad_added(move |_src, src_pad| {
                                    let Some(branch_queue) = branch_queue_weak.upgrade() else {
                                        return;
                                    };
                                    let Some(sink_pad) = branch_queue.static_pad("sink") else {
                                        return;
                                    };
                                    if sink_pad.is_linked() {
                                        return;
                                    }
                                    if let Some(caps) = src_pad.current_caps() {
                                        if let Some(s) = caps.structure(0) {
                                            if !s.name().as_str().starts_with("audio/") {
                                                return;
                                            }
                                        }
                                    }
                                    if let Err(e) = src_pad.link(&sink_pad) {
                                        log::error!("Failed to link uridecodebin pad: {e:?}");
                                    }
                                });

                                watch_branch_end(
                                    branch_id,
                                    &uri,
                                    &uridecodebin,
                                    &branch_queue,
                                    &pipe,
                                    cmd_tx_worker.clone(),
                                );

                                // Bus messages are handled in the posting thread: an
                                // ERROR's source is resolved to its branch while it is
                                // still in the tree, and the worker gets ERROR / EOS as
                                // commands, in order with everything else it does. No
                                // watcher thread, so none is left behind per pipeline.
                                // Installed before PLAYING so start-up errors are seen.
                                // Holds the pipeline weakly: the bus lives inside it.
                                if let Some(bus) = pipe.bus() {
                                    let pipe_weak = pipe.downgrade();
                                    let errored = Arc::clone(&errored_branches);
                                    let cmd_tx_bus = cmd_tx_worker.clone();
                                    bus.set_sync_handler(move |_bus, msg| {
                                        let Some(pipeline) = pipe_weak.upgrade() else {
                                            return gst::BusSyncReply::Drop;
                                        };
                                        let send = |cmd| {
                                            let _ = cmd_tx_bus.send(cmd);
                                        };
                                        match msg.view() {
                                            gst::MessageView::Eos(..) => {
                                                log::debug!("[gapless-diag] bus EOS (terminal): concat did NOT switch to a next branch");
                                                send(AudioCommand::PipelineEos {
                                                    pipeline: pipe_weak.clone(),
                                                });
                                            }
                                            gst::MessageView::Error(err) => {
                                                let origin = error_origin(&pipeline, err.src());
                                                let message = err.error().to_string();
                                                let debug = err
                                                    .debug()
                                                    .map(|s| s.to_string())
                                                    .unwrap_or_default();
                                                let cause =
                                                    ErrorCause::of_error(err.src(), &message, &debug);
                                                log::error!(
                                                    "GStreamer error ({origin:?}, cause {}): {message} (debug: {debug})",
                                                    cause.as_str()
                                                );
                                                if let ErrorOrigin::Branch(id) = origin {
                                                    errored
                                                        .lock()
                                                        .unwrap_or_else(|p| p.into_inner())
                                                        .insert(id);
                                                }
                                                send(AudioCommand::PipelineError {
                                                    pipeline: pipe_weak.clone(),
                                                    origin,
                                                    message,
                                                    debug,
                                                    cause,
                                                });
                                            }
                                            gst::MessageView::Buffering(b) => {
                                                log::debug!(
                                                    "[audio] normal: buffering {}%",
                                                    b.percent()
                                                );
                                            }
                                            _ => {}
                                        }
                                        gst::BusSyncReply::Drop
                                    });
                                }

                                // A resume prerolls paused: playing at once would
                                // let the track's opening be heard before its seek.
                                let start_state = if start_secs.is_some() {
                                    gst::State::Paused
                                } else {
                                    gst::State::Playing
                                };
                                if let Err(e) = pipe.set_state(start_state) {
                                    pipe.set_state(gst::State::Null).ok();
                                    return Err(format!("Failed to start playback: {e}"));
                                }

                                backend = Some(PlaybackBackend::Normal {
                                    pipeline: pipe,
                                    concat,
                                    user_volume_el: user_vol,
                                    norm_volume_el: Some(norm_vol),
                                    cast,
                                });
                                // The equalizer belongs to this computer's outputs.
                                equalizer.set_playing(match output_target {
                                    OutputTarget::Cast(_) => Playing::Nothing,
                                    OutputTarget::Local => Playing::Normal,
                                });

                                // 2b-A3: this is the sink_0 branch — the currently
                                // playing track. On a gapless advance it gets detached
                                // and replaced by the promoted next branch.
                                current_branch = Some((branch_id, uridecodebin, branch_queue));
                            }

                            // Resume where an earlier pipeline stopped (a rebuild,
                            // or Play after an error). An ordinary track start
                            // passes `None` and reaches none of this.
                            //
                            // The wait is the load-bearing half. Both paths above
                            // start the pipeline and fall straight through,
                            // and a seek issued against a pipeline that has not
                            // prerolled is silently dropped — measured, not
                            // assumed — which looks exactly like this feature
                            // working while every track restarts at 0:00.
                            // `state()` returns once the asynchronous state change
                            // has settled, and that is the first moment a seek is
                            // accepted.
                            //
                            // It waits on a thread of its own because the worker is
                            // the sole receiver of its own command channel: waiting
                            // here froze play/pause, next/prev, seek, position
                            // polling and MPRIS for the whole bound — and against an
                            // unreachable proxy, which is precisely what enabling a
                            // proxy invites, it ran the bound out in full and the
                            // seek was refused anyway. Off-thread the bound costs
                            // the UI nothing, so it stays generous enough for a slow
                            // link to finish prerolling.
                            if let Some(position_secs) = start_secs {
                                let pending = Arc::clone(&pending_start);
                                let seek_to = move |pipeline: &gst::Pipeline| {
                                    let ours = |p: &Option<PendingStart>| {
                                        matches!(p, Some(p) if p.token == token)
                                    };
                                    let mut failures = 0;
                                    let mut waits = 0;
                                    loop {
                                        let (ret, cur, pend) =
                                            pipeline.state(gst::ClockTime::from_seconds(10));
                                        log::debug!(
                                            "[audio] resume: preroll {ret:?} {cur:?} {pend:?}"
                                        );
                                        // A stop or newer track since owns the
                                        // position now; a seek only moves the target.
                                        let target = match *pending
                                            .lock()
                                            .unwrap_or_else(|p| p.into_inner())
                                        {
                                            Some(p) if p.token == token => p.secs,
                                            _ => return,
                                        };
                                        // Still prerolling on a slow link: a seek
                                        // now would be dropped, so keep waiting.
                                        if matches!(ret, Ok(gst::StateChangeSuccess::Async)) {
                                            waits += 1;
                                            if waits < 6 {
                                                continue;
                                            }
                                        }
                                        let pos = gst::ClockTime::from_nseconds(
                                            (target as f64 * 1_000_000_000.0) as u64,
                                        );
                                        match pipeline.seek_simple(
                                            gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
                                            pos,
                                        ) {
                                            Ok(()) => {
                                                let mut guard = pending
                                                    .lock()
                                                    .unwrap_or_else(|p| p.into_inner());
                                                match guard.as_mut() {
                                                    Some(p) if p.token == token => {
                                                        // Moved while this seek ran.
                                                        if p.secs != target {
                                                            continue;
                                                        }
                                                        p.seeked_at =
                                                            Some(std::time::Instant::now());
                                                    }
                                                    _ => {}
                                                }
                                                return;
                                            }
                                            Err(e) => {
                                                log::warn!(
                                                    "[audio] resume at {target}s failed: {e}"
                                                );
                                                failures += 1;
                                                // A failed preroll is either fatal, and
                                                // the teardown takes the resume point
                                                // with it, or a next-track branch that
                                                // failed and was dropped, after which
                                                // the track prerolls again.
                                                if ret.is_ok() || failures >= 3 {
                                                    break;
                                                }
                                                std::thread::sleep(
                                                    std::time::Duration::from_millis(500),
                                                );
                                            }
                                        }
                                    }
                                    // The track plays from the start, so report that.
                                    let mut guard =
                                        pending.lock().unwrap_or_else(|p| p.into_inner());
                                    if ours(&guard) {
                                        *guard = None;
                                    }
                                };
                                match backend.as_ref() {
                                    Some(PlaybackBackend::Normal { pipeline, .. }) => {
                                        // A strong ref, so a teardown that beats the
                                        // preroll only delays the final unref past
                                        // the NULL the worker already drove it to —
                                        // where the seek is a refused no-op.
                                        let pipeline = pipeline.clone();
                                        let cmd_tx_play = cmd_tx_worker.clone();
                                        std::thread::spawn(move || {
                                            seek_to(&pipeline);
                                            // The seek re-prerolls; play once it has.
                                            let _ =
                                                pipeline.state(gst::ClockTime::from_seconds(10));
                                            let _ = cmd_tx_play.send(AudioCommand::PlayRebuilt {
                                                pipeline: pipeline.downgrade(),
                                            });
                                        });
                                    }
                                    Some(PlaybackBackend::DirectAlsa { pipeline, .. }) => {
                                        // The generation is bumped here, on the
                                        // worker, because it is worker-local state;
                                        // only the *publishing* of it waits for the
                                        // preroll, which is what makes the writer
                                        // discard the pre-seek chunks in flight.
                                        track_generation += 1;
                                        let resume_gen = track_generation;
                                        let pipeline = pipeline.clone();
                                        let writer_gen = Arc::clone(&writer_gen);
                                        let cmd_tx_resume = cmd_tx_worker.clone();
                                        std::thread::spawn(move || {
                                            let (ret, cur, pend) =
                                                pipeline.state(gst::ClockTime::from_seconds(10));
                                            log::debug!(
                                                "[audio] resume: preroll {ret:?} {cur:?} {pend:?}"
                                            );
                                            // `fetch_max` never walks the generation
                                            // backwards: if a newer track claimed the
                                            // writer while this one prerolled, it owns
                                            // the position and the seek is abandoned.
                                            if writer_gen.fetch_max(resume_gen, Ordering::AcqRel)
                                                > resume_gen
                                            {
                                                return;
                                            }
                                            // A failed preroll means an error is on
                                            // its way; the resume point stays for it
                                            // to report.
                                            if ret.is_err() {
                                                return;
                                            }
                                            // The seek itself runs on the worker so its
                                            // save/restore of `paused` is ordered with
                                            // Pause and Resume; done here, a Resume
                                            // landing mid-seek left `paused` set on a
                                            // playing pipeline.
                                            let _ = cmd_tx_resume.send(AudioCommand::ResumeSeek {
                                                generation: resume_gen,
                                                position_secs,
                                            });
                                        });
                                    }
                                    None => {}
                                }
                            }
                            Ok(())
                        })();
                        // Retained only on success: a failed build leaves no
                        // pipeline, and re-issuing a URI that never played would
                        // resume something that was never torn down.
                        if result.is_err() {
                            equalizer.set_playing(Playing::Nothing);
                            *pending_start.lock().unwrap_or_else(|p| p.into_inner()) = None;
                            // The device may have loaded a stream nothing will fill.
                            if let OutputTarget::Cast(tap) = &output_target {
                                tap.abandon_stream();
                            }
                        }
                        if result.is_ok() {
                            current_uri = Some(uri);
                            current_cast = cast_start;
                            if !rebuild {
                                current_track = track_id;
                            }
                            want_playing = true;
                            if start_paused {
                                if let Err(e) = pause_playback!() {
                                    log::warn!("[audio] rebuilt track did not pause: {e}");
                                }
                            }
                        }
                        reply.send(result).ok();
                    }

                    AudioCommand::Pause { reply } => {
                        let result = pause_playback!();
                        reply.send(result).ok();
                    }

                    AudioCommand::Resume { reply } => {
                        let result = match backend.as_ref() {
                            Some(PlaybackBackend::Normal { pipeline, .. }) => pipeline
                                .set_state(gst::State::Playing)
                                .map(|_| ())
                                .map_err(|e| format!("Failed to resume: {e}")),
                            Some(PlaybackBackend::DirectAlsa { pipeline, .. }) => {
                                paused.store(false, Ordering::Release);
                                pipeline
                                    .set_state(gst::State::Playing)
                                    .map(|_| ())
                                    .map_err(|e| format!("Failed to resume decode: {e}"))
                            }
                            None => Err("No active pipeline".into()),
                        };
                        if result.is_ok() {
                            want_playing = true;
                        }
                        reply.send(result).ok();
                    }

                    AudioCommand::Stop { only, reply } => {
                        // A Stop the worker queued for itself is meant for one
                        // pipeline; a track the user started since then stays.
                        let stale = only.is_some_and(|only| !is_live(&only, &backend));
                        let result = if stale { Ok(()) } else { stop_playback!() };
                        // A stop in exclusive mode is usually a track change; the
                        // card stays reserved for the next writer.
                        #[cfg(target_os = "linux")]
                        if !exclusive && !bit_perfect {
                            crate::device_reserve::release_parked();
                        }
                        reply.send(result).ok();
                    }

                    AudioCommand::SetVolume { level, reply } => {
                        current_volume = level as f64;
                        let amplitude = slider_to_amplitude(current_volume);
                        if let Some(vol) = backend.as_ref().and_then(|b| b.user_volume_el()) {
                            vol.set_property("volume", amplitude);
                        }
                        combined_vol.store(
                            ((amplitude * current_norm_gain) as f32).to_bits(),
                            Ordering::Relaxed,
                        );
                        deck_shared.user_amp.store((amplitude as f32).to_bits(), Ordering::Relaxed);
                        signal_path.set_user_volume(amplitude as f32);
                        reply.send(Ok(())).ok();
                    }

                    AudioCommand::SetNormalizationGain { gain, reply } => {
                        gain_before_join = None;
                        apply_normalization_gain(
                            gain,
                            &mut current_norm_gain,
                            backend.as_ref().and_then(|b| b.norm_volume_el()),
                            &combined_vol,
                            current_volume,
                            &signal_path,
                        );
                        reply.send(Ok(())).ok();
                    }

                    AudioCommand::Seek {
                        position_secs,
                        reply,
                    } => {
                        advanced_at = None;
                        {
                            let mut guard =
                                pending_start.lock().unwrap_or_else(|p| p.into_inner());
                            if let Some(p) = guard.as_mut().filter(|p| p.seeked_at.is_none()) {
                                // A resume still prerolling: a seek now would be
                                // dropped, so move its target instead.
                                p.secs = position_secs;
                                drop(guard);
                                reply.send(Ok(())).ok();
                                continue;
                            }
                            *guard = None;
                        }
                        // 2b-A3 (detach matrix): a flush seek must NOT detach the
                        // prerolled next branch. Empirically verified on GStreamer
                        // 1.24.2 (python-gi, concat + dual uridecodebin→queue): a
                        // `seek_simple(FLUSH|ACCURATE)` on the pipeline forwards the
                        // FLUSH_START/FLUSH_STOP + new SEGMENT only to concat's ACTIVE
                        // sink pad (sink_0). The inactive prerolled branch on sink_1
                        // sees ZERO flush events, stays linked + PLAYING, and concat
                        // still switches to it at the active branch's EOS (gapless
                        // advance intact). Detaching here was the bug: it threw away a
                        // valid preroll on every seek, forcing a frontend rebuild (gap)
                        // at the boundary. Concat re-bases running time per active
                        // segment, so the seek touches only the current track; the next
                        // branch's relationship to concat is unaffected. Leave it armed.
                        let result = match backend.as_ref() {
                            Some(PlaybackBackend::Normal { pipeline, .. }) => {
                                let pos = gst::ClockTime::from_nseconds(
                                    (position_secs as f64 * 1_000_000_000.0) as u64,
                                );
                                // A branch error or detach since the last state
                                // change leaves a failed state latched, and a
                                // flushing seek then never completes.
                                reapply_wanted_state(pipeline, want_playing);
                                // ACCURATE, not KEY_UNIT: on DASH a key-unit seek
                                // snaps back to the segment start (seconds early).
                                pipeline
                                    .seek_simple(
                                        gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
                                        pos,
                                    )
                                    .map_err(|e| format!("Seek failed: {e}"))
                            }
                            Some(PlaybackBackend::DirectAlsa { pipeline, .. }) => {
                                // Two generations: one makes everything
                                // queued so far stale, the next is for the
                                // audio after the flush (set by its probe).
                                track_generation += 2;
                                seek_gen.store(track_generation, Ordering::Release);
                                writer_gen.store(track_generation - 1, Ordering::Release);
                                let result = direct_alsa_seek(
                                    pipeline,
                                    position_secs,
                                    &paused,
                                    writer_tx.as_ref(),
                                    &frames_written,
                                    &current_sample_rate,
                                );
                                // No flush came, or the probe already did this.
                                seek_gen.store(0, Ordering::Release);
                                writer_gen.fetch_max(track_generation, Ordering::AcqRel);
                                // Whatever ending was queued is stale now, so
                                // the track is playing again.
                                eos.store(false, Ordering::SeqCst);
                                result
                            }
                            None => Err("No active pipeline".into()),
                        };
                        reply.send(result).ok();
                    }

                    AudioCommand::ResumeSeek {
                        generation,
                        position_secs,
                    } => {
                        // A seek, stop or new track since the rebuild bumped the
                        // generation and owns the position now.
                        if generation == track_generation {
                            if let Some(PlaybackBackend::DirectAlsa { pipeline, .. }) =
                                backend.as_ref()
                            {
                                // A seek while it prerolled moved the target.
                                let position_secs = pending_start
                                    .lock()
                                    .unwrap_or_else(|p| p.into_inner())
                                    .take()
                                    .map_or(position_secs, |p| p.secs);
                                // As in Seek: the audio from before the
                                // flush is a generation behind.
                                track_generation += 1;
                                seek_gen.store(track_generation, Ordering::Release);
                                let result = direct_alsa_seek(
                                    pipeline,
                                    position_secs,
                                    &paused,
                                    writer_tx.as_ref(),
                                    &frames_written,
                                    &current_sample_rate,
                                );
                                seek_gen.store(0, Ordering::Release);
                                writer_gen.fetch_max(track_generation, Ordering::AcqRel);
                                eos.store(false, Ordering::SeqCst);
                                if let Err(e) = result {
                                    log::warn!("[audio] resume at {position_secs}s failed: {e}");
                                }
                            }
                        }
                    }

                    AudioCommand::GetPosition { reply } => {
                        reply.send(Ok(position_now!())).ok();
                    }

                    AudioCommand::IsFinished { reply } => {
                        // No pipeline is finished too: a build that failed after
                        // tearing the previous one down leaves `has_uri` set.
                        let finished = track_ended!()
                            || !has_uri.load(Ordering::SeqCst)
                            || backend.is_none();
                        reply.send(Ok(finished)).ok();
                    }

                    AudioCommand::HasPipeline { reply } => {
                        let has = has_uri.load(Ordering::SeqCst) && backend.is_some();
                        reply.send(Ok(has)).ok();
                    }

                    AudioCommand::IsPlaying { reply } => {
                        let pipeline = match backend.as_ref() {
                            Some(PlaybackBackend::Normal { pipeline, .. })
                            | Some(PlaybackBackend::DirectAlsa { pipeline, .. }) => Some(pipeline),
                            None => None,
                        };
                        let playing = pipeline.is_some_and(|p| {
                            let (_, cur, pending) = p.state(gst::ClockTime::ZERO);
                            let target =
                                if pending == gst::State::VoidPending { cur } else { pending };
                            target == gst::State::Playing
                        }) && !eos.load(Ordering::SeqCst);
                        reply.send(Ok(playing)).ok();
                    }

                    AudioCommand::SetExclusiveMode {
                        enabled,
                        device: dev,
                        reply,
                    } => {
                        drop_deck!();
                        exclusive = enabled;
                        if let Some(d) = dev {
                            device = Some(d);
                        }
                        if !enabled {
                            bit_perfect = false;
                        }
                        // Mirror the device into the shared cell so the
                        // pipeline probe can read it without messaging.
                        if let Ok(mut cell) = exclusive_device_thread.lock() {
                            *cell = if enabled { device.clone() } else { None };
                        }
                        // Leaving exclusive mode hands the DAC back now, not at
                        // the next track: the writer holds it open even while
                        // paused. A track still being heard is rebuilt on the
                        // normal output where it stands. Once the writer has
                        // played it out (or nothing is playing) it is only
                        // holding the DAC, and is shut down directly.
                        if !exclusive && !bit_perfect {
                            let live = match backend.as_ref() {
                                Some(PlaybackBackend::DirectAlsa { pipeline, .. }) => {
                                    Some(pipeline.downgrade())
                                }
                                _ => None,
                            };
                            match (live, current_uri.clone()) {
                                (Some(live), Some(uri)) if !track_ended!() => {
                                    let position_secs = position_now!();
                                    log::info!(
                                        "[audio] exclusive off: moving the track to the normal output at {position_secs:.1}s"
                                    );
                                    requeue_track(
                                        &cmd_tx_worker,
                                        &app_handle,
                                        live,
                                        uri,
                                        position_secs,
                                        "[audio] rebuild after leaving exclusive mode",
                                    );
                                }
                                _ => leave_exclusive_output(
                                    &mut writer_tx,
                                    &mut writer_thread,
                                    &mut writer_stop,
                                    &paused,
                                    &mut lingering_writers,
                                    release_parked_card,
                                ),
                            }
                        }
                        // 2b-A3 (detach matrix): enabling exclusive invalidates any
                        // Normal-pipeline next bin. Detach it (gated on !next_active).
                        // Casting ignores exclusive mode, so its next bin stays.
                        if enabled
                            && !matches!(output_target, OutputTarget::Cast(_))
                            && !next_active.load(Ordering::Acquire)
                        {
                            if let (Some(stale), Some(PlaybackBackend::Normal {
                                pipeline,
                                concat,
                                ..
                            })) = (
                                release_next(&next_bin, false),
                                backend.as_ref(),
                            ) {
                                let _ = attach_tx.send(AttachJob::Detach {
                                    pipeline: pipeline.clone(),
                                    concat: concat.clone(),
                                    bin: stale.bin,
                                    branch_queue: stale.branch_queue,
                                });
                            }
                        }
                        reply.send(Ok(())).ok();
                    }

                    AudioCommand::SetBitPerfect { enabled, reply } => {
                        drop_deck!();
                        bit_perfect = enabled;
                        if enabled {
                            exclusive = true;
                        }
                        // 2b-A3 (detach matrix): enabling bit-perfect invalidates any
                        // Normal-pipeline next bin. Detach it (gated on !next_active).
                        // Casting ignores bit-perfect, so its next bin stays.
                        if enabled
                            && !matches!(output_target, OutputTarget::Cast(_))
                            && !next_active.load(Ordering::Acquire)
                        {
                            if let (Some(stale), Some(PlaybackBackend::Normal {
                                pipeline,
                                concat,
                                ..
                            })) = (
                                release_next(&next_bin, false),
                                backend.as_ref(),
                            ) {
                                let _ = attach_tx.send(AttachJob::Detach {
                                    pipeline: pipeline.clone(),
                                    concat: concat.clone(),
                                    bin: stale.bin,
                                    branch_queue: stale.branch_queue,
                                });
                            }
                        }
                        reply.send(Ok(())).ok();
                    }

                    AudioCommand::SetProxySettings { settings, reply } => {
                        drop_deck!();
                        let probed = probe_host_caps();
                        // Kept to answer one question below: does this change alter
                        // what the audio thread may do? Taken by replacement so the
                        // cell is never briefly empty.
                        let previous = {
                            let mut ap = audio_proxy
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            std::mem::replace(&mut *ap, AudioProxy::new(settings, probed))
                        };

                        {
                            // Promotion follows whichever tier is routable. On 1.24
                            // with credentials that is Dash, so curlhttpsrc is
                            // promoted process-wide on a host where its progressive
                            // seek is broken -- harmless only because Lossy refuses
                            // separately at the build site. The promotion and the
                            // refusal are load-bearing for each other.
                            let ap = audio_proxy.lock().unwrap_or_else(|p| p.into_inner());
                            let probe_route = ap
                                .route_for(crate::proxy::Capability::Lossy)
                                .or_else(|_| ap.route_for(crate::proxy::Capability::Dash))
                                .unwrap_or(crate::proxy::Route::NoProxy);
                            promote_curl_source(&probe_route, original_curl_rank);
                        }

                        // Detach unconditionally. A branch prerolled under the
                        // previous settings already holds an open source with up
                        // to fifteen seconds buffered; left alone it becomes the
                        // next playing track, still routed the old way.
                        //
                        // Deliberately not conditional on "did the route change".
                        // Comparing routes cannot see off -> blocked (both would
                        // have to be spelled the same), and a spurious detach
                        // costs one re-preroll and nothing else.
                        //
                        // The bump and the take are one critical section on the
                        // `next_bin` mutex, and the executor reads that generation
                        // and stores under the same one. Split apart, the executor
                        // can store a branch built under the old route immediately
                        // after this take found the slot empty — and nothing
                        // downstream would ever refuse it: the gapless advance that
                        // promotes it reaches no Tauri command, and `SetNextTrack`'s
                        // dedup makes it sticky once it is armed.
                        let stale = {
                            let mut guard = match next_bin.lock() {
                                Ok(g) => g,
                                Err(poisoned) => poisoned.into_inner(),
                            };
                            route_generation.fetch_add(1, Ordering::AcqRel);
                            // Mid-advance the slot belongs to HandleGaplessAdvance
                            // (C5) — the generation still has to move, so the bump
                            // sits outside this gate.
                            if next_active.load(Ordering::Acquire) {
                                None
                            } else {
                                next_wanted.store(0, Ordering::Release);
                                guard.take()
                            }
                        };
                        if let (
                            Some(stale),
                            Some(PlaybackBackend::Normal { pipeline, concat, .. }),
                        ) = (stale, backend.as_ref())
                        {
                            let _ = attach_tx.send(AttachJob::Detach {
                                pipeline: pipeline.clone(),
                                concat: concat.clone(),
                                bin: stale.bin,
                                branch_queue: stale.branch_queue,
                            });
                        }

                        // The playing pipeline carries the route it was built with:
                        // `watch_pipeline_sources` snapshotted it by value, and no
                        // later command re-applies one. So the only way to stop a
                        // track streaming on the previous route is to rebuild it —
                        // which is also what replaces the stale hook, and with it
                        // every branch that would have been attached under it.
                        //
                        // Gated on `backend.is_some()`, not on a play/pause flag: a
                        // paused pipeline still holds an open source.
                        //
                        // A track that has ended is the one exception (`eos`, or in
                        // DirectAlsa the writer having played it out; an error tears
                        // the pipeline down instead). The frontend's `track-finished`
                        // listener stops it within milliseconds; rebuilding it would
                        // re-open the stream, seek to the duration, EOS again and
                        // emit a second `track-finished` — autoplay starting while
                        // the UI reads stopped. Driving it to NULL releases the
                        // stale-route source and resumes nothing.
                        //
                        // Both the Stop and the rebuild land at the BACK of the
                        // worker queue, so each names the pipeline it is for and is
                        // skipped if a track the user started got there first.
                        let current = audio_proxy
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        let route_changed = audio_route_differs(&previous, &current);
                        drop(current);
                        if !route_changed {
                            // No rebuild is coming, and the hook on the live
                            // pipeline still carries what a fresh build would
                            // compute — so the bump above did not make it stale.
                            // Without this, a save that changes nothing would
                            // refuse every later preroll on the playing track.
                            pipeline_route_generation = route_generation.load(Ordering::Acquire);
                        }
                        let live = backend.as_ref().map(|b| b.pipeline().downgrade());
                        if let (true, Some(_), OutputTarget::Cast(tap)) =
                            (route_changed, &live, &output_target)
                        {
                            // The device is behind the encoder, and may still be on
                            // an earlier track: it restarts where the listener is.
                            // An ended stream is left to play out on the device.
                            if !track_ended!() {
                                tap.request_restart();
                            }
                        } else if let (true, Some(live)) = (route_changed, live) {
                            if track_ended!() {
                                let (stop_tx, _stop_rx) = mpsc::channel();
                                let _ = cmd_tx_worker.send(AudioCommand::Stop {
                                    only: Some(live),
                                    reply: stop_tx,
                                });
                            } else if let Some(uri) = current_uri.clone() {
                                let position_secs = position_now!();
                                log::info!(
                                    "[proxy] route changed mid-track: rebuilding at {position_secs:.1}s"
                                );
                                // A paused track is torn down like any other (it
                                // holds an open source), but it must not come back
                                // playing: the frontend still says paused, and the
                                // two would disagree out loud.
                                requeue_track(
                                    &cmd_tx_worker,
                                    &app_handle,
                                    live,
                                    uri,
                                    position_secs,
                                    "[proxy] rebuild after route change",
                                );
                            }
                        }

                        reply.send(()).ok();
                    }

                    AudioCommand::SetGapless { enabled, reply } => {
                        if !enabled { drop_deck!(); }
                        // 2b-A2: drives SetNextTrack's effective-gapless gate.
                        gapless_setting = enabled;
                        // 2b-A3 (detach matrix): disabling gapless invalidates any
                        // prerolled next bin. Detach it (gated on !next_active).
                        if !enabled && !next_active.load(Ordering::Acquire) {
                            if let (Some(stale), Some(PlaybackBackend::Normal {
                                pipeline,
                                concat,
                                ..
                            })) = (
                                release_next(&next_bin, false),
                                backend.as_ref(),
                            ) {
                                let _ = attach_tx.send(AttachJob::Detach {
                                    pipeline: pipeline.clone(),
                                    concat: concat.clone(),
                                    bin: stale.bin,
                                    branch_queue: stale.branch_queue,
                                });
                            }
                        }
                        let _ = reply.send(Ok(()));
                    }

                    // 2b-A2: preroll the next track via a second uridecodebin
                    // attached to concat sink_1, OFF the worker thread (C3). The
                    // worker only validates gating + dedup + records intent, then
                    // dispatches to the attach executor and replies immediately.
                    AudioCommand::SetNextTrack {
                        uri,
                        norm_gain,
                        track_id,
                        qid,
                        replay_gain,
                        peak_amplitude,
                        is_dash,
                        reply,
                    } => {
                        // Exclusive: a pipeline of its own that the writer carries
                        // on into. A track that can't be one is dropped quietly:
                        // it is started, and refused, when its turn comes.
                        if matches!(backend, Some(PlaybackBackend::DirectAlsa { .. })) {
                            let writer_fits = writer_thread.as_ref().is_some_and(|h| !h.is_finished())
                                && writer_device == device
                                && writer_bit_perfect == Some(bit_perfect);
                            let route = {
                                let ap = audio_proxy.lock().unwrap_or_else(|p| p.into_inner());
                                ap.route_for(capability_of(is_dash))
                            };
                            let route = route.ok().filter(|route| {
                                !matches!(route, crate::proxy::Route::Via { .. })
                                    || http_source_is_configurable()
                            });
                            let output = match (&writer_fmt, &writer_supported_fmts, &writer_supported_rates) {
                                (Some(fmt), Some(formats), Some(rates)) => {
                                    let eq_format = writer_eq
                                        .as_ref()
                                        .filter(|(slot, _)| slot.is_active())
                                        .and_then(|(_, format)| format.clone());
                                    Some(handoff::Output { exclusive, bit_perfect, eq_format, fmt, formats, rates })
                                }
                                _ => None,
                            };
                            let track = handoff::NextTrack {
                                uri,
                                is_dash,
                                track_id,
                                qid,
                                norm_gain: if bit_perfect { 1.0 } else { norm_gain },
                                replay_gain,
                                peak_amplitude,
                            };
                            match (route, output) {
                                (Some(route), Some(output))
                                    if gapless_setting && (exclusive || bit_perfect) && writer_fits =>
                                {
                                    let armed = held.as_mut().and_then(|slot| slot.armed.as_mut());
                                    match (next_deck.as_mut(), armed) {
                                        (Some(next), Some(deck))
                                            if next.id == deck.id && next.track_id == track_id =>
                                        {
                                            deck.announce = track.announce();
                                            deck.norm_gain = track.norm_gain;
                                            next.norm_gain = track.norm_gain;
                                            next.qid = track.qid;
                                        }
                                        _ => {
                                            drop_deck!();
                                            match handoff::NextDeck::start(
                                                new_branch_id(),
                                                track,
                                                route,
                                                output,
                                                track_generation,
                                                &deck_shared,
                                                cmd_tx_worker.clone(),
                                            ) {
                                                Ok((next, deck)) => {
                                                    next_deck = Some(next);
                                                    if let Some(slot) = held.as_mut() {
                                                        slot.armed = Some(deck);
                                                    }
                                                }
                                                Err(e) => log::warn!("[audio] gapless: next track not prepared: {e}"),
                                            }
                                        }
                                    }
                                }
                                _ => drop_deck!(),
                            }
                            let _ = reply.send(Ok(()));
                            continue;
                        }

                        // Effective gapless = setting on AND normal mode (C5: never
                        // attach a concat branch under exclusive/bit-perfect — the
                        // DirectAlsa path has no concat).
                        // Casting always builds the normal topology.
                        let casting = matches!(output_target, OutputTarget::Cast(_));
                        let effective_gapless =
                            gapless_setting && (casting || (!exclusive && !bit_perfect));

                        // Normal-mode pipeline/concat clones for the executor. If the
                        // backend isn't Normal (or absent), we can't (and mustn't,
                        // C5) touch concat — treat as "no preroll".
                        let normal_clones = match backend.as_ref() {
                            Some(PlaybackBackend::Normal {
                                pipeline, concat, ..
                            }) => Some((pipeline.clone(), concat.clone())),
                            _ => None,
                        };
                        log::debug!("[gapless-diag] SetNextTrack track={track_id}: effective_gapless={effective_gapless} (setting={gapless_setting} excl={exclusive} bp={bit_perfect}), backend_normal={}", normal_clones.is_some());

                        if !effective_gapless || normal_clones.is_none() {
                            // Gapless off / wrong mode: detach any existing next_bin
                            // (gated on !next_active per C5) and do nothing else.
                            if !next_active.load(Ordering::Acquire) {
                                if let Some(stale) = release_next(&next_bin, false) {
                                    if let Some(PlaybackBackend::Normal {
                                        pipeline, concat, ..
                                    }) = backend.as_ref()
                                    {
                                        let _ = attach_tx.send(AttachJob::Detach {
                                            pipeline: pipeline.clone(),
                                            concat: concat.clone(),
                                            bin: stale.bin,
                                            branch_queue: stale.branch_queue,
                                        });
                                    }
                                    // If not Normal we can't detach via concat; the
                                    // bin was attached under Normal so backend is
                                    // Normal here in practice. Drop silently otherwise.
                                }
                            }
                            let _ = reply.send(Ok(()));
                            continue;
                        }

                        let (pipeline, concat) = normal_clones.unwrap();

                        // Dedup (C5): if an existing next_bin targets the same track,
                        // just refresh its stored qid (so the eventual track-advanced
                        // payload matches the frontend queue) — no re-attach.
                        {
                            let mut guard = next_bin.lock().unwrap();
                            if let Some(existing) = guard.as_mut() {
                                if existing.track_id == track_id {
                                    existing.qid = qid.clone();
                                    drop(guard);
                                    let _ = reply.send(Ok(()));
                                    continue;
                                }
                            } else if wanted_next.as_ref().is_some_and(|(id, t, q)| {
                                *id == next_wanted.load(Ordering::Acquire)
                                    && *t == track_id
                                    && *q == qid
                            }) {
                                // Already prerolling; a second preroll would be
                                // refused at the store and fetched all over again.
                                drop(guard);
                                let _ = reply.send(Ok(()));
                                continue;
                            }
                        }

                        // A different next track is requested. Only replace if concat
                        // isn't already switching (C5) — otherwise let 2b-A3's advance
                        // complete and skip.
                        if next_active.load(Ordering::Acquire) {
                            let _ = reply.send(Ok(()));
                            continue;
                        }

                        // Detach the stale (different) bin, then attach the new one.
                        // Both jobs are serialized on the executor, so detach-then-
                        // attach is ordered correctly. Naming the new branch as the
                        // wanted one, in the same step, cancels any preroll still in
                        // flight: the executor detaches it instead of arming it.
                        let id = new_branch_id();
                        let stale = {
                            let mut guard = next_bin.lock().unwrap_or_else(|p| p.into_inner());
                            if next_active.load(Ordering::Acquire) {
                                drop(guard);
                                let _ = reply.send(Ok(()));
                                continue;
                            }
                            next_wanted.store(id, Ordering::Release);
                            guard.take()
                        };
                        wanted_next = Some((id, track_id, qid.clone()));
                        if let Some(stale) = stale {
                            let _ = attach_tx.send(AttachJob::Detach {
                                pipeline: pipeline.clone(),
                                concat: concat.clone(),
                                bin: stale.bin,
                                branch_queue: stale.branch_queue,
                            });
                        }

                        log::debug!("[gapless-diag] SetNextTrack: dispatching ATTACH for track {track_id}");
                        let _ = attach_tx.send(AttachJob::Attach {
                            pipeline,
                            concat,
                            build_generation: pipeline_route_generation,
                            id,
                            uri,
                            is_dash,
                            track_id,
                            qid,
                            norm_gain,
                            replay_gain,
                            peak_amplitude,
                        });
                        let _ = reply.send(Ok(()));
                    }

                    // 2b-A2: detach the prerolled next bin (gated on !next_active per
                    // C5 — if concat is already switching, leave it for 2b-A3).
                    AudioCommand::ClearNextTrack { reply } => {
                        drop_deck!();
                        if !next_active.load(Ordering::Acquire) {
                            if let Some(stale) = release_next(&next_bin, false) {
                                if let Some(PlaybackBackend::Normal {
                                    pipeline, concat, ..
                                }) = backend.as_ref()
                                {
                                    let _ = attach_tx.send(AttachJob::Detach {
                                        pipeline: pipeline.clone(),
                                        concat: concat.clone(),
                                        bin: stale.bin,
                                        branch_queue: stale.branch_queue,
                                    });
                                }
                            }
                        }
                        let _ = reply.send(Ok(()));
                    }

                    // 2b-A3: concat switched its active pad to the prerolled next
                    // branch (verified by the notify identity gate). Run the
                    // now-playing cascade: detach the finished branch, promote the
                    // next branch to current, apply its normalization gain, and emit
                    // `track-advanced`. Fieldless (C6): all data comes from the
                    // single `next_bin` slot, which we `take()` — the empty-take
                    // guard makes a double-advance a no-op.
                    AudioCommand::HandleGaplessAdvance => {
                        let promoted = match next_bin.lock().ok().and_then(|mut g| g.take()) {
                            Some(p) => {
                                *pending_start.lock().unwrap_or_else(|p| p.into_inner()) = None;
                                advanced_at = Some(std::time::Instant::now());
                                p
                            }
                            None => {
                                // Spurious / double advance (e.g. a stray notify, or
                                // the slot was already taken/cleared). Release the gate
                                // and ignore.
                                log::debug!(
                                    "[audio] gapless: HandleGaplessAdvance with empty next_bin — ignoring"
                                );
                                next_active.store(false, Ordering::Release);
                                continue;
                            }
                        };

                        // Detach the now-finished current branch (sink_0). Safe to
                        // detach now that concat has switched away from it. Gated to
                        // Normal (C5) — the worker never reaches here on DirectAlsa
                        // (gapless is mode-gated off), but be defensive.
                        if let (Some((_, old_bin, old_queue)), Some(PlaybackBackend::Normal {
                            pipeline,
                            concat,
                            ..
                        })) = (current_branch.take(), backend.as_ref())
                        {
                            let _ = attach_tx.send(AttachJob::Detach {
                                pipeline: pipeline.clone(),
                                concat: concat.clone(),
                                bin: old_bin,
                                branch_queue: old_queue,
                            });
                        }

                        // Promote the next branch to current. The URI moves with
                        // it: this branch is the playing track now, and a route
                        // change from here must rebuild *this* one.
                        current_branch = Some((promoted.id, promoted.bin, promoted.branch_queue));
                        current_uri = Some(promoted.uri);
                        current_cast = current_cast.map(|start| StreamStart {
                            track_id: promoted.track_id,
                            ..start
                        });
                        current_track = Some(promoted.track_id);

                        // Apply the promoted track's normalization gain across the
                        // shared volume chain (concat is upstream of norm_vol, so the
                        // gain applies to the now-active branch).
                        apply_normalization_gain(
                            promoted.norm_gain,
                            &mut current_norm_gain,
                            backend.as_ref().and_then(|b| b.norm_volume_el()),
                            &combined_vol,
                            current_volume,
                            &signal_path,
                        );
                        signal_path.reset_for_track();

                        // Emit track-advanced (unchanged payload, C4). The lib.rs
                        // listener stores rg/peak + scrobbles; the frontend reconciles
                        // its queue by trackId/qid.
                        let payload = serde_json::json!({
                            "trackId": promoted.track_id,
                            "qid": promoted.qid,
                            "replayGain": promoted.replay_gain,
                            "peakAmplitude": promoted.peak_amplitude,
                        });
                        // Casting, the device reaches the boundary later than
                        // the encoder; the tap emits it when the device does.
                        match &output_target {
                            OutputTarget::Cast(tap) => tap.defer_advance(payload),
                            OutputTarget::Local => {
                                let _ = app_handle.emit("track-advanced", payload);
                            }
                        }

                        // A new track is now playing on the same pipeline: clear EOS,
                        // keep has_uri true. The boundary is resolved.
                        eos.store(false, Ordering::SeqCst);
                        has_uri.store(true, Ordering::SeqCst);
                        next_active.store(false, Ordering::Release);
                    }

                    // Followed above, as before any command.
                    AudioCommand::DeckSwitched => {}

                    // An ERROR from the bus. Only the playing path ends playback:
                    // the current branch (until concat leaves it), the next branch
                    // once concat is switching to it, and the shared chain. A
                    // queued, prerolling or detached branch erroring is routine —
                    // detaching a healthy next branch posts "not-linked" — and the
                    // track keeps playing.
                    AudioCommand::PipelineError {
                        pipeline: errored,
                        origin,
                        message,
                        debug,
                        cause,
                    } => {
                        let Some(errored) = errored.upgrade() else {
                            continue;
                        };
                        if next_deck.as_ref().is_some_and(|deck| deck.pipeline == errored) {
                            log::warn!("[audio] gapless: the next track failed, dropping it: {message}");
                            drop_deck!();
                            continue;
                        }
                        if backend.as_ref().map(|b| b.pipeline()) != Some(&errored) {
                            log::debug!("[audio] error from a pipeline no longer playing: {message}");
                            continue;
                        }
                        let fatal = match (backend.as_ref(), origin) {
                            (Some(PlaybackBackend::DirectAlsa { .. }), _) => true,
                            (_, ErrorOrigin::Shared) => true,
                            (_, ErrorOrigin::Detached) => false,
                            (_, ErrorOrigin::Branch(id))
                                if current_branch.as_ref().is_some_and(|(cur, ..)| *cur == id) =>
                            {
                                // Once concat has switched to the next branch, the
                                // finished one's error changes nothing.
                                !next_active.load(Ordering::Acquire)
                            }
                            (_, ErrorOrigin::Branch(id)) => {
                                let mut guard = next_bin.lock().unwrap_or_else(|p| p.into_inner());
                                let slotted = guard.as_ref().is_some_and(|nb| nb.id == id);
                                if slotted && next_active.load(Ordering::Acquire) {
                                    // concat is switching to this very branch. Let the
                                    // queued advance promote it first, so the error and
                                    // a later Play land on the track that failed.
                                    // Ends: the notify handler sends the advance
                                    // right after setting `next_active`, and the
                                    // advance clears both it and the slot.
                                    drop(guard);
                                    let _ = cmd_tx_worker.send(AudioCommand::PipelineError {
                                        pipeline: errored.downgrade(),
                                        origin,
                                        message,
                                        debug,
                                        cause,
                                    });
                                    continue;
                                } else if slotted {
                                    next_wanted.store(0, Ordering::Release);
                                    let stale = guard.take();
                                    drop(guard);
                                    if let (
                                        Some(stale),
                                        Some(PlaybackBackend::Normal { pipeline, concat, .. }),
                                    ) = (stale, backend.as_ref())
                                    {
                                        let _ = attach_tx.send(AttachJob::Detach {
                                            pipeline: pipeline.clone(),
                                            concat: concat.clone(),
                                            bin: stale.bin,
                                            branch_queue: stale.branch_queue,
                                        });
                                    }
                                    false
                                } else {
                                    // Prerolling (the executor refuses to arm it),
                                    // being detached, or already finished.
                                    false
                                }
                            }
                        };
                        // Its end of stream left its queue, so concat was playing
                        // it, whatever the slots say, and that end was held
                        // back: nothing else will end the track.
                        let fatal = fatal || cause == ErrorCause::EndedEarly;
                        if fatal {
                            if !tearing_down.load(Ordering::SeqCst) {
                                let is_busy = message.contains("busy")
                                    || debug.contains("busy")
                                    || message.contains("EBUSY")
                                    || debug.contains("EBUSY");
                                let kind = if is_busy { "device_busy" } else { "playback_error" };
                                // Where Play picks up again. Read before the
                                // teardown below, which leaves nothing to query.
                                // Right after a gapless advance the query
                                // still reads the previous track's runtime.
                                let other_branch = matches!(origin, ErrorOrigin::Branch(id)
                                    if current_branch.as_ref().is_none_or(|(cur, ..)| *cur != id));
                                let position = if other_branch
                                    || advanced_at.is_some_and(|at| {
                                        at.elapsed() < std::time::Duration::from_secs(3)
                                    })
                                {
                                    0.0
                                } else {
                                    position_now!()
                                };
                                // Casting, the listener is behind the encoder once
                                // audio flows; before that it is at the start.
                                let ahead = matches!(&output_target,
                                    OutputTarget::Cast(tap) if tap.samples_out() > 0);
                                app_handle
                                    .emit(
                                        "audio-error",
                                        serde_json::json!({
                                            "kind": kind,
                                            "message": pipeline_error_message(&message),
                                            "cause": cause.as_str(),
                                            "position": (!ahead).then_some(position),
                                        }),
                                    )
                                    .ok();
                            }
                            // Left standing, the pipeline keeps playing what it has
                            // buffered and holds the device, and Play/Pause no
                            // longer reach it (#295).
                            if let Err(e) = stop_playback!() {
                                log::warn!("[audio] teardown after error: {e}");
                            }
                            #[cfg(target_os = "linux")]
                            if !exclusive && !bit_perfect {
                                crate::device_reserve::release_parked();
                            }
                        } else {
                            log::warn!("[audio] non-fatal error ({origin:?}), playback continues: {message}");
                            if let Some(PlaybackBackend::Normal { pipeline, .. }) = backend.as_ref() {
                                reapply_wanted_state(pipeline, want_playing);
                            }
                        }
                    }

                    AudioCommand::PipelineEos { pipeline } => {
                        let current = pipeline
                            .upgrade()
                            .is_some_and(|p| backend.as_ref().map(|b| b.pipeline()) == Some(&p));
                        // Once per track: a pause/resume or seek after the end
                        // posts EOS again, and each would skip a track.
                        if current
                            && !eos.swap(true, Ordering::SeqCst)
                            && !tearing_down.load(Ordering::SeqCst)
                        {
                            equalizer.set_playing(Playing::Nothing);
                            // Casting, the pump ends the stream once it has
                            // drained the appsink, and the device reports the
                            // end once it has played it.
                            if matches!(output_target, OutputTarget::Local) {
                                app_handle.emit("track-finished", ()).ok();
                            }
                        }
                    }

                    AudioCommand::BranchDetached { pipeline } => {
                        if let (Some(detached), Some(PlaybackBackend::Normal { pipeline: live, .. })) =
                            (pipeline.upgrade(), backend.as_ref())
                        {
                            if &detached == live {
                                reapply_wanted_state(live, want_playing);
                            }
                        }
                    }

                    AudioCommand::PlayRebuilt { pipeline } => {
                        // A Pause, Stop or newer track since then is the newer intent.
                        if want_playing && is_live(&pipeline, &backend) {
                            if let Some(PlaybackBackend::Normal { pipeline, .. }) = backend.as_ref()
                            {
                                if let Err(e) = pipeline.set_state(gst::State::Playing) {
                                    log::warn!("[audio] resumed track did not start: {e}");
                                }
                            }
                        }
                    }

                    AudioCommand::WriterSilent { generation } => {
                        // A newer track has made its own report.
                        if generation == writer_gen.load(Ordering::Acquire) {
                            equalizer.set_playing(Playing::Nothing);
                        }
                    }

                    AudioCommand::ListDevices { reply } => {
                        let result = list_alsa_devices_inner();
                        reply.send(result).ok();
                    }

                    AudioCommand::SetOutputTarget { target, reply } => {
                        let had_writer = writer_thread.is_some();
                        let stopped =
                            (has_uri.load(Ordering::SeqCst) && backend.is_some()).then(|| {
                                // Right after a gapless advance the query still
                                // reads the previous track's runtime.
                                let advancing = advanced_at.is_some_and(|at| {
                                    at.elapsed() < std::time::Duration::from_secs(3)
                                });
                                StoppedPlayback {
                                    track_id: current_track,
                                    position_secs: if track_ended!() {
                                        None
                                    } else if advancing {
                                        Some(0.0)
                                    } else {
                                        Some(position_now!())
                                    },
                                }
                            });
                        let result = stop_playback!();
                        // Closing releases an appsink callback blocked on the
                        // old device, so the stopped pipeline can reach Null.
                        if let OutputTarget::Cast(old) = &output_target {
                            let same =
                                matches!(&target, OutputTarget::Cast(new) if Arc::ptr_eq(old, new));
                            if !same {
                                old.close();
                            }
                        }
                        if matches!(target, OutputTarget::Cast(_))
                            && (had_writer || exclusive || bit_perfect)
                        {
                            leave_exclusive_output(
                                &mut writer_tx,
                                &mut writer_thread,
                                &mut writer_stop,
                                &paused,
                                &mut lingering_writers,
                                release_parked_card,
                            );
                        }
                        output_target = target;
                        reply.send(result.map(|()| stopped)).ok();
                    }
                }
            }
        });

        Self {
            cmd_tx,
            exclusive_device,
            decoded_caps_cell,
            output_caps_cell,
        }
    }

    fn send_cmd<T>(&self, build: impl FnOnce(Reply<T>) -> AudioCommand) -> T {
        let (tx, rx) = mpsc::channel();
        let cmd = build(tx);
        self.cmd_tx.send(cmd).expect("Audio thread dead");
        rx.recv().expect("Audio thread dead")
    }

    /// For commands whose reply is always `Ok`: queued in order without waiting,
    /// so a busy or stalled audio thread can't block the caller.
    fn post_cmd(
        &self,
        build: impl FnOnce(Reply<Result<(), String>>) -> AudioCommand,
    ) -> Result<(), String> {
        let (tx, _rx) = mpsc::channel();
        self.cmd_tx
            .send(build(tx))
            .map_err(|_| "Audio thread dead".to_string())
    }

    /// For read-only queries: gives up after `timeout` instead of hanging. The
    /// late reply goes to a dropped receiver, which the worker ignores.
    fn query_cmd<T>(
        &self,
        timeout: std::time::Duration,
        build: impl FnOnce(Reply<Result<T, String>>) -> AudioCommand,
    ) -> Result<T, String> {
        let (tx, rx) = mpsc::channel();
        self.cmd_tx
            .send(build(tx))
            .map_err(|_| "Audio thread dead".to_string())?;
        match rx.recv_timeout(timeout) {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Timeout) => Err("Audio thread busy".into()),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("Audio thread dead".into()),
        }
    }

    pub fn play_url(
        &self,
        uri: &str,
        start_secs: Option<f32>,
        cast: Option<StreamStart>,
        track_id: u64,
    ) -> Result<(), String> {
        self.send_cmd(|reply| AudioCommand::PlayUrl {
            replaces: None,
            uri: uri.to_string(),
            start_secs,
            cast,
            track_id: Some(track_id),
            reply,
        })
    }
    pub fn pause(&self) -> Result<(), String> {
        self.send_cmd(|reply| AudioCommand::Pause { reply })
    }
    pub fn resume(&self) -> Result<(), String> {
        self.send_cmd(|reply| AudioCommand::Resume { reply })
    }
    pub fn stop(&self) -> Result<(), String> {
        self.send_cmd(|reply| AudioCommand::Stop { only: None, reply })
    }
    pub fn set_volume(&self, level: f32) -> Result<(), String> {
        self.post_cmd(|reply| AudioCommand::SetVolume { level, reply })
    }
    pub fn set_normalization_gain(&self, gain: f64) -> Result<(), String> {
        self.post_cmd(|reply| AudioCommand::SetNormalizationGain { gain, reply })
    }
    pub fn seek(&self, position_secs: f32) -> Result<(), String> {
        self.send_cmd(|reply| AudioCommand::Seek {
            position_secs,
            reply,
        })
    }
    pub fn get_position(&self) -> Result<f32, String> {
        self.query_cmd(std::time::Duration::from_secs(2), |reply| {
            AudioCommand::GetPosition { reply }
        })
    }
    pub fn is_finished(&self) -> Result<bool, String> {
        // Generous: a timeout here fails a resume outright.
        self.query_cmd(std::time::Duration::from_secs(5), |reply| {
            AudioCommand::IsFinished { reply }
        })
    }
    pub fn has_pipeline(&self) -> Result<bool, String> {
        self.query_cmd(std::time::Duration::from_secs(5), |reply| {
            AudioCommand::HasPipeline { reply }
        })
    }
    pub fn is_playing(&self) -> Result<bool, String> {
        self.query_cmd(std::time::Duration::from_secs(2), |reply| {
            AudioCommand::IsPlaying { reply }
        })
    }
    pub fn set_exclusive_mode(&self, enabled: bool, device: Option<String>) -> Result<(), String> {
        self.post_cmd(|reply| AudioCommand::SetExclusiveMode {
            enabled,
            device,
            reply,
        })
    }
    pub fn set_bit_perfect(&self, enabled: bool) -> Result<(), String> {
        self.post_cmd(|reply| AudioCommand::SetBitPerfect { enabled, reply })
    }
    pub fn set_proxy_settings(&self, settings: crate::ProxySettings) {
        self.send_cmd(|reply| AudioCommand::SetProxySettings { settings, reply });
    }
    pub fn set_gapless(&self, enabled: bool) -> Result<(), String> {
        self.post_cmd(|reply| AudioCommand::SetGapless { enabled, reply })
    }
    #[allow(clippy::too_many_arguments)]
    pub fn set_next_track(
        &self,
        uri: String,
        norm_gain: f64,
        track_id: u64,
        qid: String,
        replay_gain: f64,
        peak_amplitude: f64,
        is_dash: bool,
    ) -> Result<(), String> {
        self.send_cmd(|reply| AudioCommand::SetNextTrack {
            uri,
            norm_gain,
            track_id,
            qid,
            replay_gain,
            peak_amplitude,
            is_dash,
            reply,
        })
    }
    pub fn clear_next_track(&self) -> Result<(), String> {
        self.post_cmd(|reply| AudioCommand::ClearNextTrack { reply })
    }
    /// Like `clear_next_track`, but returns once the worker has handled the
    /// clear, so an advance it made first has already happened.
    pub fn clear_next_track_settled(&self) -> Result<(), String> {
        self.send_cmd(|reply| AudioCommand::ClearNextTrack { reply })
    }
    pub fn list_devices(&self) -> Result<Vec<AudioDevice>, String> {
        self.send_cmd(|reply| AudioCommand::ListDevices { reply })
    }
    pub fn set_output_target(
        &self,
        target: OutputTarget,
    ) -> Result<Option<StoppedPlayback>, String> {
        self.send_cmd(|reply| AudioCommand::SetOutputTarget { target, reply })
    }

    pub fn snapshot_decoded_caps(&self) -> Option<crate::pipeline_probe::PadCaps> {
        self.decoded_caps_cell.lock().ok()?.clone()
    }

    pub fn snapshot_output_caps(&self) -> Option<crate::pipeline_probe::PadCaps> {
        self.output_caps_cell.lock().ok()?.clone()
    }

    /// Returns the ALSA device string for DirectAlsa, or None for Normal mode.
    pub fn exclusive_device(&self) -> Option<String> {
        self.exclusive_device.lock().ok()?.clone()
    }
}

// ── Appsink pipeline builder ───────────────────────────────────────────

/// audioconvert `mix-matrix` that maps a stereo source (in0=L, in1=R) onto the
/// first two of `out_channels` outputs at unity gain, silencing the rest. This
/// keeps L/R bit-exact on the device's first output pair (the monitor outs) and
/// fills the extra channels with digital silence — the GStreamer equivalent of
/// an ALSA `ttable.0.0 1; ttable.1.1 1` route. Coefficient leaves MUST be f32
/// (the property's leaf type is G_TYPE_FLOAT; f64 is rejected).
#[cfg(target_os = "linux")]
fn stereo_pad_mix_matrix(out_channels: u32) -> gst::Array {
    let rows = (0..out_channels).map(|o| {
        let cols = (0..2u32).map(move |i| if o == i { 1.0f32 } else { 0.0f32 });
        gst::Array::new(cols)
    });
    gst::Array::new(rows)
}

#[cfg(target_os = "linux")]
fn fixed_caps(pad: &gst::Pad) -> Option<gst::Caps> {
    pad.current_caps()
        .or_else(|| Some(pad.query_caps(None)).filter(|caps| caps.is_fixed()))
}

#[cfg(target_os = "linux")]
fn build_appsink_pipeline(
    uri: &str,
    // Both decided by the caller: one tier decision serves this arm and the
    // normal one, so nothing here re-sniffs the URI.
    is_dash: bool,
    route: crate::proxy::Route,
    exclusive: bool,
    bit_perfect: bool,
    // The equalizer's format, if it is active.
    eq_format: Option<String>,
    writer_tx: crossbeam_channel::Sender<WriterCommand>,
    writer_gen: Arc<AtomicU64>,
    // Set by teardown before Null, so the appsink stops waiting on the writer.
    sink_closing: Arc<AtomicBool>,
    // Set by a seek until its flush reaches the appsink: the generation the
    // audio after the flush belongs to.
    seek_gen: Arc<AtomicU64>,
    // The generation the stream was in when its EOS passed the appsink.
    eos_gen: Arc<AtomicU64>,
    // The ALSA writer's negotiated device format. Its channel count drives the
    // stereo→Nch upmix (mix-matrix) and the capsfilter / appsink channel pin
    // when the DAC exposes only a fixed channel count (> 2).
    negotiated_fmt: &PcmFormat,
    supported_gst_formats: &[&str],
    supported_rates: &[u32],
    decoded_cell: Arc<Mutex<Option<crate::pipeline_probe::PadCaps>>>,
    output_cell: Arc<Mutex<Option<crate::pipeline_probe::PadCaps>>>,
    // For a next track: it goes out in the format the device is open in where
    // the join rule allows. None for a track that is played at once.
    pin: Option<Arc<handoff::DeckShared>>,
) -> Result<(gst::Pipeline, Option<gst::Element>, Option<gst::Element>), String> {
    use gst_app::prelude::*;

    let pipe = gst::Pipeline::new();
    watch_pipeline_sources(&pipe, route);
    let uridecodebin = make_stream_decodebin(uri, None)?;
    let device_channels = negotiated_fmt.channels;
    let audioconvert = gst::ElementFactory::make("audioconvert")
        .build()
        .map_err(|e| format!("Failed to create audioconvert: {e}"))?;
    // Fixed-channel DAC: the device opened at > 2ch but the source is stereo.
    // Install a stereo→Nch silence-pad mix-matrix at BUILD time (before caps
    // negotiate) so the first caps event resolves directly to the device count
    // — avoids a 2ch transient that would thrash the ALSA writer.
    if device_channels > 2 {
        audioconvert.set_property("mix-matrix", stereo_pad_mix_matrix(device_channels));
        log::info!(
            "[audio] stereo→{device_channels}ch silence-pad mix-matrix installed for fixed-channel DAC"
        );
    }

    let appsink = gst_app::AppSink::builder()
        .max_buffers(20)
        .sync(false)
        .build();

    let supported_fmts_for_closure: Vec<String> = supported_gst_formats.iter().map(|s| s.to_string()).collect();
    // DASH: constrain appsink to DAC-supported formats (and, for non-bit-perfect,
    // rates) for BOTH modes. The pad_added capsfilter relock is gated by
    // `if !is_dash` (DASH renegotiates caps mid-stream and would fight the lock),
    // so without this constraint a non-bit-perfect DASH chain has no protection
    // and source-format chunks (e.g. S24_32LE on a DAC that only supports S32LE)
    // reach the writer, triggering the strict format-mismatch teardown in the
    // Data handler.
    //
    // RATE is constrained ONLY in non-bit-perfect mode. There, an audioresample
    // element bridges any source rate to a DAC-supported one, so the constraint
    // is always satisfiable. In bit-perfect mode there is deliberately NO
    // resampler (audioconvert can't change rate), so pinning the rate to the
    // DAC's list makes GStreamer fail negotiation outright when the source rate
    // isn't supported — surfacing as the opaque "Internal data stream error" on
    // the bus instead of the actionable "turn off bit-perfect" message. Leaving
    // rate unconstrained lets the source rate pass through to the appsink; its
    // CAPS probe then hands the writer a FormatHint, the writer attempts the ALSA
    // reopen at that exact rate, and configure_alsa_hwparams emits the friendly
    // "DAC doesn't support XkHz — turn off bit-perfect mode" toast (matching the
    // non-DASH/BTS path).
    if is_dash {
        let formats = exclusive_formats(
            &supported_fmts_for_closure,
            bit_perfect,
            eq_format.as_deref(),
        );
        let mut caps_builder = gst::Caps::builder("audio/x-raw")
            .field("format", gst::List::new(&formats))
            .field("channels", device_channels as i32);
        let rate_list: Vec<i32> = supported_rates.iter().map(|&r| r as i32).collect();
        if !bit_perfect && !rate_list.is_empty() {
            caps_builder = caps_builder.field("rate", gst::List::new(rate_list));
        }
        appsink.set_caps(Some(&caps_builder.build()));
        log::debug!(
            "[audio] DASH appsink caps = formats:{:?} rates:{} (bit_perfect={bit_perfect})",
            formats,
            if bit_perfect { "passthrough".to_string() } else { format!("{supported_rates:?}") }
        );
    }

    log::debug!(
        "[audio] building appsink pipeline: exclusive={exclusive} bit_perfect={bit_perfect}"
    );

    let (u_vol, n_vol, capsfilter_weak_from_build): (Option<gst::Element>, Option<gst::Element>, Option<gst::glib::WeakRef<gst::Element>>) = if bit_perfect {
        audioconvert.set_property_from_str("dithering", "none");
        audioconvert.set_property_from_str("noise-shaping", "none");

        if is_dash {
            // DASH: no capsfilter — appsink caps constrain format,
            // audioconvert passes through rate changes
            pipe.add_many([&uridecodebin, &audioconvert, appsink.upcast_ref()])
                .map_err(|e| format!("Failed to add elements: {e}"))?;
            gst::Element::link_many([&audioconvert, appsink.upcast_ref()])
                .map_err(|e| format!("Failed to link bit-perfect DASH chain: {e}"))?;
            (None, None, None)
        } else {
            // BTS: capsfilter for dynamic locking (preserves exact decoded format)
            let capsfilter = gst::ElementFactory::make("capsfilter")
                .build()
                .map_err(|e| format!("Failed to create capsfilter: {e}"))?;
            let cf_weak = capsfilter.downgrade();
            pipe.add_many([
                &uridecodebin,
                &audioconvert,
                &capsfilter,
                appsink.upcast_ref(),
            ])
            .map_err(|e| format!("Failed to add elements: {e}"))?;
            gst::Element::link_many([&audioconvert, &capsfilter, appsink.upcast_ref()])
                .map_err(|e| format!("Failed to link bit-perfect chain: {e}"))?;
            (None, None, Some(cf_weak))
        }
    } else {
        // Exclusive (non-bit-perfect): volume applied in ALSA writer thread.
        // Rate constrained to DAC-supported rates — audioresample converts unsupported rates.
        let audioresample = gst::ElementFactory::make("audioresample")
            .build()
            .map_err(|e| format!("Failed to create audioresample: {e}"))?;
        // Construct capsfilter EMPTY so it imposes no FORMAT constraint until
        // pad_added relocks it with the chosen format. Seeding a format here
        // makes src_pad.link() trigger downstream negotiation against the seed
        // BEFORE the relock runs — audioconvert then commits to converting (e.g.
        // S16LE→S32LE) and the writer reopens ALSA at the wrong format. (The
        // channel count is handled separately by the build-time mix-matrix,
        // which is orthogonal to format negotiation.) Matches the bit-perfect
        // BTS pattern where the capsfilter is also built empty.
        let capsfilter = gst::ElementFactory::make("capsfilter")
            .build()
            .map_err(|e| format!("Failed to create capsfilter: {e}"))?;
        let cf_weak = capsfilter.downgrade();

        pipe.add_many([
            &uridecodebin,
            &audioconvert,
            &audioresample,
            &capsfilter,
            appsink.upcast_ref(),
        ])
        .map_err(|e| format!("Failed to add elements: {e}"))?;
        gst::Element::link_many([
            &audioconvert,
            &audioresample,
            &capsfilter,
            appsink.upcast_ref(),
        ])
        .map_err(|e| format!("Failed to link exclusive chain: {e}"))?;

        (None, None, Some(cf_weak))
    };

    // Capsfilter weak ref captured at element creation (line ~1903/1925).
    // DON'T use audioconvert.src.peer.parent_element — the chain length differs
    // between bit-perfect (audioconvert→capsfilter) and non-bit-perfect
    // (audioconvert→audioresample→capsfilter), so peer-walk would target the
    // wrong element in non-bit-perfect mode.
    let capsfilter_weak = capsfilter_weak_from_build;

    // Pad probe on audioconvert.sink — captures the codec's raw output
    // (pre-conversion). audioconvert.src would show the post-promotion
    // format when the downstream capsfilter is locked, which is misleading.
    // Also where bit-perfect refuses a track the DAC can only play cut down:
    // nothing has been converted yet, and both stream types pass here.
    if let Some(sink_pad) = audioconvert.static_pad("sink") {
        let cell = Arc::clone(&decoded_cell);
        let dac_formats: Vec<String> = supported_gst_formats.iter().map(|s| s.to_string()).collect();
        sink_pad.add_probe(gst::PadProbeType::EVENT_DOWNSTREAM, move |pad, info| {
            if let Some(gst::PadProbeData::Event(ref event)) = info.data {
                if let gst::EventView::Caps(caps_event) = event.view() {
                    let caps = caps_event.caps();
                    if let Some(fmt) = parse_pcm_format(caps) {
                        if let Ok(mut guard) = cell.lock() {
                            *guard = Some(crate::pipeline_probe::PadCaps {
                                format: fmt.gst_format.clone(),
                                rate: fmt.sample_rate,
                                channels: fmt.channels,
                            });
                        }
                        if bit_perfect && cuts_bit_depth(&fmt.gst_format, &dac_formats) && !depth::needs_sample_check(&fmt.gst_format, &dac_formats) {
                            log::warn!("[audio] bit-perfect: {} doesn't fit a 16-bit DAC", fmt.gst_format);
                            if let Some(convert) = pad.parent_element() {
                                gst::element_error!(convert, gst::StreamError::Format, ("{}", BIT_DEPTH_UNSUPPORTED));
                            }
                            // Not `Drop`: the binding has already taken the event, so
                            // GStreamer would unref NULL and log a CRITICAL.
                            return gst::PadProbeReturn::Handled;
                        }
                    }
                }
            }
            gst::PadProbeReturn::Ok
        });
        if bit_perfect {
            depth::refuse_real_32_bit(&sink_pad, supported_gst_formats.iter().map(|s| s.to_string()).collect());
        }
    }

    // Connect uridecodebin's dynamic pad to audioconvert
    let convert_weak = audioconvert.downgrade();
    let supported_rates_for_closure: Vec<u32> = supported_rates.to_vec();
    let resample_tx = writer_tx.clone();
    let is_bit_perfect = bit_perfect;
    // pad_added runs on the GStreamer streaming thread; clone writer_gen up front
    // since `writer_gen` itself is moved into the appsink callback later.
    let pad_gen = Arc::clone(&writer_gen);
    let pad_closing = Arc::clone(&sink_closing);
    let appsink_weak = appsink.downgrade();
    uridecodebin.connect_pad_added(move |_src, src_pad| {
        let Some(convert) = convert_weak.upgrade() else {
            return;
        };
        let Some(sink_pad) = convert.static_pad("sink") else {
            return;
        };
        if sink_pad.is_linked() {
            return;
        }

        if let Some(caps) = src_pad.current_caps() {
            if let Some(s) = caps.structure(0) {
                if !s.name().as_str().starts_with("audio/") {
                    return;
                }
            }
        }

        // Bit-perfect joins only in the format it would send anyway.
        let format_to_join = |source: &str, format: &str, rate: u32| {
            handoff::format_to_join(
                pin.as_ref().filter(|_| !is_bit_perfect)?,
                source,
                format,
                rate,
                device_channels,
                &supported_rates_for_closure,
                eq_format.is_some(),
                &pad_closing,
            )
        };

        // DASH has no capsfilter to lock: its appsink decides, before linking.
        if is_dash && pin.is_some() {
            let source = fixed_caps(src_pad).and_then(|caps| parse_pcm_format(&caps));
            let open = source.and_then(|source| {
                let own = exclusive_format(
                    &source.gst_format,
                    &supported_fmts_for_closure,
                    is_bit_perfect,
                    eq_format.as_deref(),
                );
                format_to_join(&source.gst_format, &own, source.sample_rate)
            });
            if let (Some(open), Some(sink)) = (open, appsink_weak.upgrade()) {
                sink.set_caps(Some(&handoff::pinned_caps(&open)));
            }
        }

        if let Err(e) = src_pad.link(&sink_pad) {
            log::error!("Failed to link uridecodebin pad: {e:?}");
        }

        // Closed means the generation is about to move on, and what is sent
        // from here on could carry the next track's.
        let tell_writer = |cmd| {
            if !pad_closing.load(Ordering::Acquire) {
                let _ = resample_tx.try_send(cmd);
            }
        };

        // Detect if resampling will occur (non-bit-perfect exclusive only)
        if !is_bit_perfect {
            if let Some(caps) = src_pad.current_caps() {
                if let Some(s) = caps.structure(0) {
                    if let Ok(native_rate) = s.get::<i32>("rate") {
                        let native = native_rate as u32;
                        if !supported_rates_for_closure.contains(&native) {
                            let closest = handoff::own_rate(native, &supported_rates_for_closure);
                            tell_writer(
                                WriterCommand::Resampling {
                                    from: native,
                                    to: closest,
                                    generation: pad_gen.load(Ordering::Acquire),
                                },
                            );
                        }
                    }
                }
            }
        }

        // Format selection: both bit-perfect AND non-bit-perfect prefer the
        // narrowest lossless option from pick_capsfilter_format. Difference:
        // bit-perfect also emits PendingPromotion so the writer can fire a
        // truthful from→to toast; non-bit-perfect just relies on FormatHint.
        if !is_dash {
            if let Some(caps) = fixed_caps(src_pad) {
                if let Some(s) = caps.structure(0) {
                    if let (Ok(rate), Ok(channels), Ok(format)) = (
                        s.get::<i32>("rate"),
                        s.get::<i32>("channels"),
                        s.get::<&str>("format"),
                    ) {
                        // The build-time mix-matrix assumes a stereo source (SONE
                        // only ever streams stereo). Surface it loudly if a
                        // non-stereo source ever reaches a multichannel-only DAC,
                        // where the [device][2] matrix would fail to negotiate.
                        if device_channels > 2 && channels != 2 {
                            log::error!(
                                "[audio] {channels}ch source on a {device_channels}ch-only DAC: \
                                 stereo-pad mix-matrix cannot negotiate this layout"
                            );
                        }

                        // Bit-perfect: announce source format so the writer
                        // can emit a truthful promotion toast once negotiation lands.
                        if is_bit_perfect {
                            tell_writer(WriterCommand::PendingPromotion {
                                from: format.to_string(),
                                generation: pad_gen.load(Ordering::Acquire),
                            });
                        }

                        let chosen = exclusive_format(
                            format,
                            &supported_fmts_for_closure,
                            is_bit_perfect,
                            eq_format.as_deref(),
                        );

                        if let Some(ref cf_weak) = capsfilter_weak {
                            if let Some(cf) = cf_weak.upgrade() {
                                let pinned = format_to_join(format, &chosen, rate as u32);
                                let locked = if is_bit_perfect {
                                    // Bit-perfect: single rate (no audioresample work).
                                    gst::Caps::builder("audio/x-raw")
                                        .field("format", chosen.as_str())
                                        .field("rate", rate)
                                        .field("channels", device_channels as i32)
                                        .build()
                                } else if let Some(open) = &pinned {
                                    handoff::pinned_caps(open)
                                } else {
                                    // Non-bit-perfect: rate stays a list so audioresample
                                    // can pick a DAC-supported rate when source rate isn't.
                                    let rate_list: Vec<i32> = supported_rates_for_closure
                                        .iter()
                                        .map(|&r| r as i32)
                                        .collect();
                                    gst::Caps::builder("audio/x-raw")
                                        .field("format", chosen.as_str())
                                        .field("channels", device_channels as i32)
                                        .field("rate", gst::List::new(rate_list))
                                        .build()
                                };
                                log::info!("[audio] capsfilter locked to {locked}");
                                cf.set_property("caps", &locked);

                                // Belt-and-braces: notify the writer explicitly so it
                                // reopens ALSA at the chosen format. The appsink CAPS
                                // probe will also fire FormatHint when the new caps
                                // event reaches it; both arrive at the writer's mpsc
                                // and the writer dedups via the current_fmt comparison.
                                if !is_bit_perfect {
                                    let bps: u32 = match chosen.as_str() {
                                        "S16LE" => 2,
                                        "S24LE" => 3,
                                        "S24_32LE" | "S32LE" | "F32LE" => 4,
                                        _ => 4,
                                    };
                                    let hint_fmt = pinned.unwrap_or(PcmFormat {
                                        gst_format: chosen.clone(),
                                        sample_rate: rate as u32,
                                        channels: device_channels,
                                        bytes_per_sample: bps,
                                    });
                                    // Resampled: only the probe knows the rate.
                                    if supported_rates_for_closure.contains(&hint_fmt.sample_rate) {
                                        tell_writer(WriterCommand::FormatHint(
                                            hint_fmt,
                                            pad_gen.load(Ordering::Acquire),
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    });

    // Pad probe: intercept CAPS events for preemptive ALSA format changes (DASH renegotiation)
    let probe_tx = writer_tx.clone();
    // A seek marks the audio queued so far stale, which frees the writer's
    // queue and lets the old stream run on until the seek's flush gets here:
    // more old audio, and near the end an EOS the seek is about to undo. The
    // flush is the exact boundary, so the writer moves to the seek's generation
    // here, and an EOS before it is dropped.
    if let Some(sink_pad) = appsink.static_pad("sink") {
        let flush_gen = Arc::clone(&writer_gen);
        let flush_tx = writer_tx.clone();
        let flush_closing = Arc::clone(&sink_closing);
        sink_pad.add_probe(
            gst::PadProbeType::EVENT_DOWNSTREAM | gst::PadProbeType::EVENT_FLUSH,
            move |_pad, info| {
                match info.event().map(|e| e.type_()) {
                    Some(gst::EventType::FlushStop) => {
                        let target = seek_gen.swap(0, Ordering::AcqRel);
                        if target != 0 {
                            flush_gen.fetch_max(target, Ordering::AcqRel);
                            // Old audio written since the seek began.
                            let mut cmd = WriterCommand::SeekFlush;
                            while let Err(crossbeam_channel::SendTimeoutError::Timeout(back)) =
                                flush_tx.send_timeout(cmd, WRITER_SEND_POLL)
                            {
                                if flush_closing.load(Ordering::Acquire) {
                                    break;
                                }
                                cmd = back;
                            }
                        }
                    }
                    Some(gst::EventType::Eos) => {
                        // Read first: with no seek waiting after this, the
                        // value is from before any seek that follows, and
                        // marks this EOS as stale to the watcher.
                        let generation = flush_gen.load(Ordering::Acquire);
                        if seek_gen.load(Ordering::Acquire) != 0 {
                            return gst::PadProbeReturn::Drop;
                        }
                        eos_gen.store(generation, Ordering::Release);
                    }
                    _ => {}
                }
                gst::PadProbeReturn::Ok
            },
        );
    }
    if let Some(sink_pad) = appsink.static_pad("sink") {
        let output_cell_for_probe = Arc::clone(&output_cell);
        let probe_closing = Arc::clone(&sink_closing);
        let probe_gen = Arc::clone(&writer_gen);
        sink_pad.add_probe(gst::PadProbeType::EVENT_DOWNSTREAM, move |_pad, info| {
            if let Some(gst::PadProbeData::Event(ref event)) = info.data {
                if let gst::EventView::Caps(caps_event) = event.view() {
                    let caps = caps_event.caps();
                    if let Some(fmt) = parse_pcm_format(caps) {
                        log::debug!("[audio] CAPS event on appsink: {fmt:?}");
                        if let Ok(mut guard) = output_cell_for_probe.lock() {
                            *guard = Some(crate::pipeline_probe::PadCaps {
                                format: fmt.gst_format.clone(),
                                rate: fmt.sample_rate,
                                channels: fmt.channels,
                            });
                        }
                        // Read first, as in the appsink callback.
                        let generation = probe_gen.load(Ordering::Acquire);
                        if !probe_closing.load(Ordering::Acquire) {
                            let _ = probe_tx.try_send(WriterCommand::FormatHint(fmt, generation));
                        }
                    }
                }
            }
            gst::PadProbeReturn::Ok
        });
    }

    // Appsink callback: extract PCM and forward to ALSA writer
    let chunk_gen = Arc::clone(&writer_gen);
    appsink.set_callbacks(
        gst_app::AppSinkCallbacks::builder()
            .new_sample(move |sink| {
                let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                let buffer = sample.buffer().ok_or(gst::FlowError::Error)?;
                let caps = sample.caps().ok_or(gst::FlowError::Error)?;
                let format = parse_pcm_format(caps).ok_or(gst::FlowError::Error)?;

                let map = buffer.map_readable().map_err(|_| gst::FlowError::Error)?;
                let data = map.as_slice().to_vec();
                let generation = chunk_gen.load(Ordering::Acquire);
                // After reading the generation: teardown closes the sink
                // before it moves it, so old audio never carries the new one.
                if sink_closing.load(Ordering::Acquire) {
                    return Err(gst::FlowError::Flushing);
                }

                send_chunk(
                    &writer_tx,
                    AudioChunk {
                        data,
                        format,
                        generation,
                    },
                    &sink_closing,
                    WRITER_SEND_POLL,
                )
                .map(|_| gst::FlowSuccess::Ok)
            })
            .build(),
    );

    Ok((pipe, u_vol, n_vol))
}

// ── Cast output tail ───────────────────────────────────────────────────

pub enum OutputTarget {
    Local,
    Cast(Arc<CastTap>),
}

/// The playback an output switch stopped.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoppedPlayback {
    pub track_id: Option<u64>,
    /// `None` when the track had ended.
    pub position_secs: Option<f32>,
}

struct CastTail {
    head: gst::Element,
    norm_vol: gst::Element,
    /// Set by `mark_cast_boundaries` when a track ends; the next buffer into
    /// the appsink is tagged as the first of the next track.
    boundary: Arc<AtomicBool>,
    pump: CastPump,
}

/// The thread that pulls the cast appsink and feeds the tap. Waiting on the
/// device happens there, never in a streaming thread, where it would hold the
/// lock that pausing and flushing need.
/// Dropping it stops the thread, so a pipeline build that fails after the
/// tail was made leaves no pump behind.
struct CastPump {
    stop: Arc<AtomicBool>,
    #[cfg_attr(not(test), allow(dead_code))]
    thread: Option<JoinHandle<()>>,
}

impl CastPump {
    /// Waits for the pump to end the stream by itself.
    #[cfg_attr(not(test), allow(dead_code))]
    fn join(mut self) {
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}

impl Drop for CastPump {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

/// What a cast pipeline's teardown needs.
struct CastLink {
    tap: Arc<CastTap>,
    pump: CastPump,
}

impl CastLink {
    fn retire(&self) {
        self.pump.stop.store(true, Ordering::Release);
        self.tap.abandon_stream();
    }
}

/// `audioconvert ! volume(norm) ! audioconvert ! capsfilter ! appsink` of raw
/// PCM into `tap`, which encodes it outside this pipeline. The track's samples
/// arrive unchanged: no resampler, no dither, and the only gain is
/// normalization.
fn build_cast_tail(
    pipe: &gst::Pipeline,
    format: Option<StreamFormat>,
    norm_gain: f64,
    tap: Arc<CastTap>,
) -> Result<CastTail, String> {
    let transparent_convert = || -> Result<gst::Element, String> {
        let convert = gst::ElementFactory::make("audioconvert")
            .build()
            .map_err(|e| format!("Failed to create audioconvert: {e}"))?;
        convert.set_property_from_str("dithering", "none");
        convert.set_property_from_str("noise-shaping", "none");
        Ok(convert)
    };
    let head = transparent_convert()?;
    let norm_vol = gst::ElementFactory::make("volume")
        .property("volume", norm_gain)
        .build()
        .map_err(|e| format!("Failed to create norm volume: {e}"))?;
    let out_convert = transparent_convert()?;
    let mut caps = gst::Caps::builder("audio/x-raw");
    if let Some(format) = format {
        let sample_format = if format.bit_depth <= 16 {
            "S16LE"
        } else {
            "S24LE"
        };
        caps = caps
            .field("format", sample_format)
            .field("rate", format.sample_rate as i32);
    }
    let capsfilter = gst::ElementFactory::make("capsfilter")
        .property("caps", caps.build())
        .build()
        .map_err(|e| format!("Failed to create cast capsfilter: {e}"))?;
    // What flacenc takes, so an unknown format still arrives encodable.
    let encodable = crate::cast::encoder::encodable_caps()
        .ok_or_else(|| "flacenc is not installed".to_string())?;
    // Pulled, never pushed into a callback: a full appsink waits in its own
    // render, which pausing and flushing interrupt. Only samples are pulled,
    // so a prerolled buffer that a resume's flushing seek discards never
    // reaches the tap.
    let appsink = gst_app::AppSink::builder()
        .caps(&encodable)
        .sync(false)
        .max_buffers(4)
        .drop(false)
        .build();
    let boundary = Arc::new(AtomicBool::new(false));
    let tagging = Arc::clone(&boundary);
    appsink
        .static_pad("sink")
        .ok_or_else(|| "cast appsink has no sink pad".to_string())?
        .add_probe(gst::PadProbeType::BUFFER, move |_pad, info| {
            let first_of_track = tagging.swap(false, Ordering::AcqRel);
            if let Some(buffer) = info.buffer_mut() {
                // Only this probe's tag means a boundary to the pump.
                if first_of_track {
                    buffer.make_mut().set_flags(gst::BufferFlags::MARKER);
                } else if buffer.flags().contains(gst::BufferFlags::MARKER) {
                    buffer.make_mut().unset_flags(gst::BufferFlags::MARKER);
                }
            }
            gst::PadProbeReturn::Ok
        });

    let chain = [
        &head,
        &norm_vol,
        &out_convert,
        &capsfilter,
        appsink.upcast_ref(),
    ];
    pipe.add_many(chain)
        .map_err(|e| format!("Failed to add cast elements: {e}"))?;
    gst::Element::link_many(chain).map_err(|e| format!("Failed to link cast chain: {e}"))?;

    let generation = tap.stream_generation();
    let stop = Arc::new(AtomicBool::new(false));
    let pumping = Arc::clone(&stop);
    let thread = std::thread::Builder::new()
        .name("cast-pump".into())
        .spawn(move || run_cast_pump(&appsink, &tap, generation, &pumping))
        .map_err(|e| format!("Failed to start the cast pump: {e}"))?;

    Ok(CastTail {
        head,
        norm_vol,
        boundary,
        pump: CastPump {
            stop,
            thread: Some(thread),
        },
    })
}

const CAST_PULL_TIMEOUT: gst::ClockTime = gst::ClockTime::from_mseconds(100);

/// Feeds stream `generation` from the cast appsink until it ends (then ends
/// the stream) or `stop` is set by the pipeline's teardown.
fn run_cast_pump(appsink: &gst_app::AppSink, tap: &CastTap, generation: u64, stop: &AtomicBool) {
    while !stop.load(Ordering::Acquire) {
        match appsink.try_pull_sample(CAST_PULL_TIMEOUT) {
            Some(sample) => {
                let (Some(buffer), Some(caps)) = (sample.buffer(), sample.caps()) else {
                    continue;
                };
                if buffer.flags().contains(gst::BufferFlags::MARKER) {
                    tap.mark_boundary(generation);
                }
                if let Ok(map) = buffer.map_readable() {
                    tap.push_pcm(generation, map.as_slice(), &caps.to_owned());
                }
            }
            // Not started (or stopped): the pull returns at once, and an
            // appsink that is not running also reports EOS.
            None if appsink.current_state() < gst::State::Paused => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            None if appsink.is_eos() => {
                tap.stream_ended(generation);
                return;
            }
            None => {}
        }
    }
}

/// Flags each gapless boundary for the cast tail: the end of stream reaching
/// concat's active pad. That runs before concat lets the next branch run (it
/// wakes it before notifying `active-pad`), so the next buffer to reach the
/// appsink is the next track's first, and the pump marks the boundary there.
fn mark_cast_boundaries(concat: &gst::Element, boundary: Arc<AtomicBool>) {
    concat.connect_pad_added(move |concat, pad| {
        if pad.direction() != gst::PadDirection::Sink {
            return;
        }
        let boundary = Arc::clone(&boundary);
        let concat = concat.downgrade();
        pad.add_probe(gst::PadProbeType::EVENT_DOWNSTREAM, move |pad, info| {
            let is_eos = matches!(
                &info.data,
                Some(gst::PadProbeData::Event(e)) if e.type_() == gst::EventType::Eos
            );
            let active = concat
                .upgrade()
                .and_then(|c| c.property::<Option<gst::Pad>>("active-pad"));
            if is_eos && active.as_ref() == Some(pad) {
                boundary.store(true, Ordering::Release);
            }
            gst::PadProbeReturn::Ok
        });
    });
}

// ── Device enumeration ─────────────────────────────────────────────────

/// Enumerate ALSA hardware devices. Does NOT use the audio pipeline,
/// so it is safe to call from any thread.
pub fn list_alsa_devices() -> Result<Vec<AudioDevice>, String> {
    list_alsa_devices_inner()
}

fn list_alsa_devices_inner() -> Result<Vec<AudioDevice>, String> {
    gst::init().map_err(|e| format!("GStreamer init failed: {e}"))?;
    let monitor = gst::DeviceMonitor::new();
    let caps = gst::Caps::new_empty_simple("audio/x-raw");
    monitor.add_filter(Some("Audio/Sink"), Some(&caps));
    monitor
        .start()
        .map_err(|e| format!("Failed to start device monitor: {e}"))?;

    // GStreamer 1.28+ starts providers async, so devices() may initially be empty.
    // On older versions start() blocks and devices are available immediately.
    let devices = {
        let mut devs = monitor.devices();
        let mut waited = 0u32;
        while devs.is_empty() && waited < 2000 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            devs = monitor.devices();
            waited += 100;
        }
        devs
    };

    monitor.stop();

    log::debug!(
        "[list_alsa_devices] DeviceMonitor found {} devices",
        devices.len()
    );

    let mut result = Vec::new();
    for dev in &devices {
        let Some(props) = dev.properties() else {
            continue;
        };

        let api = props.get::<String>("device.api").unwrap_or_default();
        if api != "alsa" {
            continue;
        }

        let path = props.get::<String>("api.alsa.path").ok().or_else(|| {
            let card = props.get::<String>("alsa.card").ok()?;
            let dev_num = props.get::<String>("alsa.device").ok()?;
            Some(format!("hw:{card},{dev_num}"))
        });

        if let Some(path) = path {
            let name = dev.display_name().to_string();
            log::debug!("[list_alsa_devices] found: '{}' -> {}", name, path);
            result.push(AudioDevice { id: path, name });
        }
    }

    log::debug!("[list_alsa_devices] returning {} devices", result.len());
    Ok(result)
}

/// Gapless (2b architecture) needs the `concat` element. The chain is legacy
/// `uridecodebin` then a per-branch `queue` then `concat`, which handle Tidal
/// `data:application/dash+xml` on any GStreamer with the legacy dash demuxer
/// (no GStreamer 1.24 or uridecodebin3 requirement). `concat` ships in
/// coreelements, so this is effectively always true.
pub fn gapless_supported() -> bool {
    gst::ElementFactory::find("concat").is_some()
}

#[cfg(test)]
mod proxy_source_tests {
    use super::*;
    use crate::proxy::{BlockReason, Capability, HostCaps, Route};

    #[test]
    fn the_probe_reports_the_registry_not_the_stand_in() {
        let probed = probe_host_caps();
        let (major, minor, micro, _nano) = gst::version();

        // The stand-in claims exactly the version floor, so asserting a
        // plausible version would pass against it. Assert the real one.
        assert_eq!(
            probed.gst_version,
            (major, minor, micro),
            "probe must report the linked GStreamer, not an assumption"
        );
        assert_eq!(
            probed.has_dashdemux,
            gst::ElementFactory::find("dashdemux").is_some()
        );
        assert_eq!(
            probed.has_curlhttpsrc,
            gst::ElementFactory::find("curlhttpsrc").is_some()
        );
    }

    fn http_proxy() -> crate::ProxySettings {
        crate::ProxySettings {
            enabled: true,
            proxy_type: crate::ProxyType::Http,
            host: "proxy.example".into(),
            port: 3128,
            username: None,
            password: None,
        }
    }

    #[test]
    fn a_usable_proxy_routes_both_tiers_identically() {
        let p = AudioProxy::new(http_proxy(), HostCaps::assume_all_present());
        let lossy = p.route_for(Capability::Lossy).expect("lossy is routable here");
        let dash = p.route_for(Capability::Dash).expect("dash is routable here");
        // They share one scheme arm, so when both succeed they are the same
        // value. This test exists to catch the day that stops being true.
        assert_eq!(lossy, dash);
        assert!(matches!(lossy, Route::Via { .. }));
    }

    #[test]
    fn a_tier_that_cannot_be_proxied_is_an_error_not_a_direct_route() {
        // The defect this type exists to prevent: collapsing "blocked" into
        // "no proxy" lets a refused tier stream on the user's own address.
        let mut caps = HostCaps::assume_all_present();
        caps.has_dashdemux = false;
        let p = AudioProxy::new(http_proxy(), caps);

        assert!(matches!(p.route_for(Capability::Dash), Err(BlockReason { .. })));
        assert!(
            p.route_for(Capability::Lossy).is_ok(),
            "lossy proxies fine here and must keep playing"
        );
    }

    #[test]
    fn settings_that_form_no_plan_are_an_error_not_a_direct_route() {
        let mut bad = http_proxy();
        bad.port = 0;
        let p = AudioProxy::new(bad, HostCaps::assume_all_present());
        for c in [Capability::Lossy, Capability::Dash] {
            assert!(matches!(p.route_for(c), Err(BlockReason { .. })));
        }
    }

    #[test]
    fn a_disabled_proxy_routes_directly_and_is_never_an_error() {
        let mut off = http_proxy();
        off.enabled = false;
        let p = AudioProxy::new(off, HostCaps::assume_all_present());
        for c in [Capability::Lossy, Capability::Dash] {
            assert_eq!(p.route_for(c).expect("direct is not a refusal"), Route::NoProxy);
        }
    }

    use crate::proxy::Creds;

    fn make(name: &str) -> Option<gst::Element> {
        let _ = gst::init();
        gst::ElementFactory::make(name).build().ok()
    }

    fn via(creds: Option<Creds>) -> Route {
        Route::Via {
            uri: "http://proxy.example:3128".into(),
            creds,
        }
    }

    #[test]
    fn both_credential_properties_are_set_together() {
        let src = make("souphttpsrc").expect("souphttpsrc is a base dependency");
        apply_route_to_source(
            &src,
            &via(Some(Creds {
                user: "bob".into(),
                pass: String::new(),
            })),
        );
        // This element normalizes the URI through GstUri on write, so the
        // readback gains a trailing slash. Measured, not assumed.
        assert_eq!(
            src.property::<Option<String>>("proxy").as_deref(),
            Some("http://proxy.example:3128/")
        );
        // It authenticates only when it has both properties, so an empty
        // password must still produce a pair rather than half of one.
        assert_eq!(
            src.property::<Option<String>>("proxy-id").as_deref(),
            Some("bob")
        );
        assert_eq!(
            src.property::<Option<String>>("proxy-pw").as_deref(),
            Some("")
        );
    }

    #[test]
    fn the_curl_source_receives_the_uri_byte_exact() {
        let Some(src) = make("curlhttpsrc") else {
            panic!("curlhttpsrc missing: it is a declared dependency of this app");
        };
        // Unlike souphttpsrc this one does not rewrite the value, so it is the
        // element that proves the port survives. Port 80 reaching libcurl
        // without its port is the original defect: libcurl then dials 1080.
        apply_route_to_source(
            &src,
            &Route::Via {
                uri: "http://127.0.0.1:80".into(),
                creds: None,
            },
        );
        assert_eq!(
            src.property::<Option<String>>("proxy").as_deref(),
            Some("http://127.0.0.1:80")
        );
    }

    #[test]
    fn a_noproxy_route_leaves_the_source_alone() {
        let src = make("souphttpsrc").expect("souphttpsrc is a base dependency");
        apply_route_to_source(&src, &Route::NoProxy);
        // This element's `proxy` defaults to an empty string, not NULL.
        assert!(src
            .property::<Option<String>>("proxy")
            .unwrap_or_default()
            .is_empty());
    }

    #[test]
    fn the_curl_source_gets_a_bounded_timeout_and_retry_count() {
        let Some(src) = make("curlhttpsrc") else {
            panic!("curlhttpsrc missing: it is a declared dependency of this app");
        };
        // Left at 0 and -1 a dead-but-reachable proxy produces no bus error at
        // all: playback stalls and nothing can be reported. Both are `gint` on
        // 1.24 and 1.26 alike — a `u32` panics on the streaming thread.
        apply_route_to_source(&src, &via(None));
        assert_eq!(src.property::<i32>("timeout"), 15);
        assert_eq!(src.property::<i32>("retries"), 3);
    }

    #[test]
    fn a_source_without_proxy_properties_is_left_untouched() {
        let src = make("dataurisrc").expect("dataurisrc is a base dependency");
        // The manifest for high-resolution audio arrives as a `data:` URI, and
        // the hook does see this element. `set_property` panics on a property
        // an element lacks, so the factory filter is load-bearing.
        apply_route_to_source(&src, &via(None));
    }

    #[test]
    fn the_autoplugged_https_source_is_one_we_can_configure() {
        let _ = gst::init();
        // If this is ever false on a supported host, the build sites refuse and
        // the user is told -- rather than streaming direct through a source
        // whose `proxy` property was never set because we did not recognise it.
        assert!(
            http_source_is_configurable(),
            "the winning https source is outside HTTP_SOURCE_FACTORIES"
        );
    }

    #[test]
    fn the_curl_source_is_promoted_only_while_credentials_are_in_use() {
        // Every player start resets the rank.
        let _turn = handoff::rig::one_rig_at_a_time();
        let _ = gst::init();
        let Some(curl) = gst::ElementFactory::find("curlhttpsrc") else {
            panic!("curlhttpsrc missing: it is a declared dependency of this app");
        };
        let original = curl.rank();

        promote_curl_source(
            &via(Some(Creds {
                user: "bob".into(),
                pass: "hunter2".into(),
            })),
            Some(original),
        );
        assert!(gst::ElementFactory::find("curlhttpsrc").unwrap().rank() > original);

        // Without credentials the soup source is correct: it handles more
        // authentication schemes and ignores an ambient `no_proxy`.
        promote_curl_source(&via(None), Some(original));
        assert_eq!(
            gst::ElementFactory::find("curlhttpsrc").unwrap().rank(),
            original,
            "rank must return to its pristine value, not merely go down"
        );

        promote_curl_source(&Route::NoProxy, Some(original));
        assert_eq!(
            gst::ElementFactory::find("curlhttpsrc").unwrap().rank(),
            original
        );
    }

    #[test]
    fn a_blocked_tier_yields_no_route_to_hand_a_pipeline() {
        // The contract the build sites rely on: when a tier is refused there is
        // no `Route` value at all, so there is nothing to accidentally apply.
        let mut caps = HostCaps::assume_all_present();
        caps.has_dashdemux = false;
        let p = AudioProxy::new(http_proxy(), caps);

        let err = p
            .route_for(capability_of(true))
            .expect_err("dash must be refused without the legacy demuxer");
        assert!(!err.cause.is_empty(), "a refusal must carry a reason to show");

        p.route_for(capability_of(false))
            .expect("lossy must still play");
    }

    #[test]
    fn the_dash_flag_is_not_inverted_on_the_way_to_a_capability() {
        // Both build sites derive the flag from this one prefix and hand the
        // result to `capability_of`. Inverting it there is silent: the refusals
        // still fire, just for the wrong tier, so hi-res would stream direct on
        // a host where only lossy is routable.
        let dash_uri = "data:application/dash+xml;base64,PE1QRD4=";
        let lossy_uri = "https://audio.example/track.flac";

        assert!(dash_uri.starts_with("data:application/dash"));
        assert!(!lossy_uri.starts_with("data:application/dash"));

        assert_eq!(
            capability_of(dash_uri.starts_with("data:application/dash")),
            Capability::Dash
        );
        assert_eq!(
            capability_of(lossy_uri.starts_with("data:application/dash")),
            Capability::Lossy
        );
    }

    #[test]
    fn the_pipeline_hook_configures_a_source_added_after_it_was_installed() {
        let _ = gst::init();
        // The hook is the whole containment mechanism for both build sites, and
        // it runs on the streaming thread where a failure is invisible. Adding
        // the source *after* the connect is the case that matters: every real
        // source appears long after the pipeline is built.
        let pipe = gst::Pipeline::new();
        watch_pipeline_sources(
            &pipe,
            via(Some(Creds {
                user: "bob".into(),
                pass: "hunter2".into(),
            })),
        );

        let src = make("souphttpsrc").expect("souphttpsrc is a base dependency");
        let bin = gst::Bin::new();
        bin.add(&src).expect("bin accepts the source");
        // Nested, so this also proves the signal reaches through a sub-bin --
        // which is how an adaptive demuxer's segment source actually arrives.
        pipe.add(&bin).expect("pipeline accepts the bin");

        assert_eq!(
            src.property::<Option<String>>("proxy").as_deref(),
            Some("http://proxy.example:3128/"),
            "a source added after the hook was installed must still be routed"
        );
        assert_eq!(
            src.property::<Option<String>>("proxy-id").as_deref(),
            Some("bob")
        );
    }

    /// A one-second silent WAV the decoder can preroll, removed on drop.
    struct SilentWav(std::path::PathBuf);

    impl SilentWav {
        fn new(tag: &str) -> Self {
            let rate: u32 = 8000;
            let data = vec![0u8; rate as usize * 2];
            let mut wav = Vec::with_capacity(44 + data.len());
            wav.extend_from_slice(b"RIFF");
            wav.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
            wav.extend_from_slice(b"WAVEfmt ");
            wav.extend_from_slice(&16u32.to_le_bytes());
            wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
            wav.extend_from_slice(&1u16.to_le_bytes()); // mono
            wav.extend_from_slice(&rate.to_le_bytes());
            wav.extend_from_slice(&(rate * 2).to_le_bytes());
            wav.extend_from_slice(&2u16.to_le_bytes());
            wav.extend_from_slice(&16u16.to_le_bytes());
            wav.extend_from_slice(b"data");
            wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
            wav.extend_from_slice(&data);
            let path = std::env::temp_dir()
                .join(format!("sone-{tag}-{}.wav", std::process::id()));
            std::fs::write(&path, wav).expect("temp dir is writable");
            SilentWav(path)
        }

        fn uri(&self) -> String {
            format!("file://{}", self.0.display())
        }
    }

    impl Drop for SilentWav {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    struct ExecutorHarness {
        pipeline: gst::Pipeline,
        concat: gst::Element,
        next_bin: Arc<Mutex<Option<NextBinState>>>,
        next_wanted: Arc<AtomicU64>,
        jobs: Option<mpsc::Sender<AttachJob>>,
        executor: Option<JoinHandle<()>>,
        reports: mpsc::Receiver<AudioCommand>,
    }

    impl ExecutorHarness {
        fn new(generation: u64) -> Self {
            let _ = gst::init();
            let Some(concat) = make("concat") else {
                panic!("concat ships in coreelements, and gapless is gated on it");
            };
            let pipeline = gst::Pipeline::new();
            pipeline.add(&concat).expect("pipeline accepts concat");
            let next_bin: Arc<Mutex<Option<NextBinState>>> = Arc::new(Mutex::new(None));
            let next_wanted = Arc::new(AtomicU64::new(0));
            let (worker, reports) = mpsc::channel();
            let shared = ExecutorShared {
                next_bin: Arc::clone(&next_bin),
                next_wanted: Arc::clone(&next_wanted),
                errored_branches: Arc::new(Mutex::new(HashSet::new())),
                audio_proxy: Arc::new(Mutex::new(AudioProxy::new(
                    crate::ProxySettings::default(),
                    HostCaps::assume_all_present(),
                ))),
                route_generation: Arc::new(AtomicU64::new(generation)),
                worker,
            };
            let (tx, rx) = mpsc::channel::<AttachJob>();
            let executor = std::thread::spawn(move || run_attach_executor(rx, shared));
            ExecutorHarness {
                pipeline,
                concat,
                next_bin,
                next_wanted,
                jobs: Some(tx),
                executor: Some(executor),
                reports,
            }
        }

        fn attach(&self, build_generation: u64, id: u64, uri: &str) {
            self.jobs
                .as_ref()
                .expect("jobs open")
                .send(AttachJob::Attach {
                    pipeline: self.pipeline.clone(),
                    concat: self.concat.clone(),
                    build_generation,
                    id,
                    uri: uri.to_string(),
                    is_dash: false,
                    track_id: id,
                    qid: id.to_string(),
                    norm_gain: 1.0,
                    replay_gain: f64::NAN,
                    peak_amplitude: f64::NAN,
                })
                .expect("the executor is running");
        }

        fn finish(&mut self) -> Option<NextBinState> {
            drop(self.jobs.take());
            self.executor
                .take()
                .expect("not finished twice")
                .join()
                .expect("the executor thread finishes with the sender");
            self.next_bin.lock().unwrap_or_else(|p| p.into_inner()).take()
        }

        fn detach_reports(&self) -> usize {
            self.reports
                .try_iter()
                .filter(|c| matches!(c, AudioCommand::BranchDetached { .. }))
                .count()
        }
    }

    #[test]
    fn a_stale_pipeline_is_refused_before_the_next_branch_is_prerolled() {
        // `SetProxySettings` bumps the generation and only then queues the
        // rebuild on the self-sender, so a `SetNextTrack` landing in that gap is
        // served by the pipeline that is about to be replaced — whose hook still
        // applies the route the user just left. The refusal therefore has to
        // come before `attach_next_bin`, which prerolls up to fifteen seconds of
        // the next track.
        let wav = SilentWav::new("stale-route");
        let mut h = ExecutorHarness::new(7);

        // The first job carries the current generation and must attach. Without
        // it a refusal proves nothing: a branch that could not be built here at
        // all would leave the same empty pipeline behind.
        h.next_wanted.store(1, Ordering::Release);
        h.attach(7, 1, &wav.uri());
        h.attach(6, 1, &wav.uri());
        let armed = h
            .finish()
            .expect("the current-generation job must arm the slot");
        assert_eq!(armed.id, 1);
        assert_eq!(
            h.pipeline.children().len(),
            3,
            "the stale job must add nothing: concat plus one branch (a \
             uridecodebin and its queue) is everything that may be here"
        );

        detach_bin(&h.pipeline, &h.concat, &armed.bin, &armed.branch_queue);
    }

    #[test]
    fn a_branch_that_cannot_preroll_is_taken_back_out() {
        // Stored, a dead branch is what concat switches to at the boundary:
        // silence under the next track's title.
        let mut h = ExecutorHarness::new(0);
        h.next_wanted.store(4, Ordering::Release);
        h.attach(0, 4, "file:///nonexistent/sone-gapless-guard.flac");
        assert!(h.finish().is_none(), "a failed preroll must not be armed");
        assert_eq!(
            h.pipeline.children().len(),
            1,
            "only concat may remain once the failed branch is detached"
        );
        assert_eq!(h.detach_reports(), 1, "the worker is told to re-apply its state");
    }

    #[test]
    fn a_branch_no_longer_wanted_when_its_preroll_ends_is_not_armed() {
        // The worker moved on (cleared or replaced the next track, or tore the
        // pipeline down) while this branch prerolled; the slot was empty then,
        // so only the executor can take it back out.
        let wav = SilentWav::new("unwanted");

        // Cancelled before it starts: nothing is built.
        let mut h = ExecutorHarness::new(0);
        h.next_wanted.store(9, Ordering::Release);
        h.attach(0, 8, &wav.uri());
        assert!(h.finish().is_none());
        assert_eq!(h.pipeline.children().len(), 1);

        // Cancelled while it prerolls: built, then detached at the store.
        let mut h = ExecutorHarness::new(0);
        h.next_wanted.store(3, Ordering::Release);
        {
            // Hold the slot's mutex so the store waits, then move on.
            let guard = h.next_bin.lock().unwrap();
            h.attach(0, 3, &wav.uri());
            std::thread::sleep(std::time::Duration::from_millis(500));
            h.next_wanted.store(0, Ordering::Release);
            drop(guard);
        }
        assert!(h.finish().is_none(), "an unwanted branch must not be armed");
        assert_eq!(h.pipeline.children().len(), 1, "and must be detached");
        assert_eq!(h.detach_reports(), 1);
    }

    #[test]
    fn an_error_is_traced_to_the_branch_it_came_from() {
        let _ = gst::init();
        let pipeline = gst::Pipeline::new();
        let branch = gst::Bin::with_name(&branch_element_name(12, "udb"));
        let inner = make("identity").expect("identity is in coreelements");
        branch.add(&inner).unwrap();
        let queue = gst::ElementFactory::make("queue")
            .name(branch_element_name(12, "queue"))
            .build()
            .unwrap();
        let shared = make("identity").unwrap();
        let removed = make("identity").unwrap();
        pipeline
            .add_many([branch.upcast_ref::<gst::Element>(), &queue, &shared])
            .unwrap();

        let origin = |el: &gst::Element| error_origin(&pipeline, Some(el.upcast_ref()));
        assert_eq!(origin(&inner), ErrorOrigin::Branch(12));
        assert_eq!(origin(&queue), ErrorOrigin::Branch(12));
        assert_eq!(origin(&shared), ErrorOrigin::Shared);
        assert_eq!(origin(&removed), ErrorOrigin::Detached);
        assert_eq!(
            error_origin(&pipeline, Some(pipeline.upcast_ref())),
            ErrorOrigin::Shared
        );
        assert_eq!(error_origin(&pipeline, None), ErrorOrigin::Shared);
    }

    #[test]
    fn a_settings_change_that_alters_the_route_requires_a_rebuild() {
        let caps = HostCaps::assume_all_present();
        let off = AudioProxy::new(
            crate::ProxySettings {
                enabled: false,
                ..http_proxy()
            },
            caps,
        );
        let on = AudioProxy::new(http_proxy(), caps);
        assert!(
            audio_route_differs(&off, &on),
            "off -> proxied must force a rebuild"
        );
    }

    #[test]
    fn off_to_blocked_is_detected_as_a_change() {
        // The comparison a bare `Route` cannot make: both sides would spell
        // themselves `NoProxy`, so a route-equality test reports "no change"
        // and the direct stream continues.
        let caps = HostCaps::assume_all_present();
        let off = AudioProxy::new(
            crate::ProxySettings {
                enabled: false,
                ..http_proxy()
            },
            caps,
        );
        let blocked = AudioProxy::new(
            crate::ProxySettings {
                port: 0,
                ..http_proxy()
            },
            caps,
        );
        assert!(
            audio_route_differs(&off, &blocked),
            "off -> blocked must force a teardown, not be mistaken for no change"
        );
    }

    #[test]
    fn one_blocked_configuration_to_a_different_one_is_still_a_change() {
        // On any host below GStreamer 1.26.10 -- every non-Flatpak target in the
        // spec's table -- `route(Lossy)` is permanently Err for every credentialed
        // proxy. A comparison that treats two refusals as equal would let a user
        // switch from proxy A to proxy B mid-track and keep streaming through A.
        let mut caps = HostCaps::assume_all_present();
        caps.gst_version = (1, 24, 2);
        let with_creds = |host: &str| crate::ProxySettings {
            username: Some("bob".into()),
            password: Some("hunter2".into()),
            host: host.into(),
            ..http_proxy()
        };
        let a = AudioProxy::new(with_creds("proxy-a.example"), caps);
        let b = AudioProxy::new(with_creds("proxy-b.example"), caps);
        assert!(
            a.route_for(Capability::Lossy).is_err(),
            "precondition: lossy is gated below 1.26.10 when credentials are present"
        );
        // `BlockReason` carries no host, so the two Lossy refusals are byte
        // identical -- it is the `Dash` arm that catches this, which is exactly
        // why both capabilities have to be compared. A single-capability check
        // on `Lossy` would report "no change" and keep streaming through A.
        assert!(
            audio_route_differs(&a, &b),
            "a different blocked configuration is still a change"
        );
    }

    #[test]
    fn an_ambient_bypass_list_at_launch_blocks_audio_until_restart() {
        // `curlhttpsrc` reads `no_proxy` when the element is constructed and
        // forwards it as CURLOPT_NOPROXY, which overrides the `proxy` property
        // we set -- measured going direct. The variable can only be removed
        // before GTK threads exist, so within this session the honest answer
        // is to refuse and say why.
        let caps = HostCaps::assume_all_present();
        let p = AudioProxy::new(http_proxy(), caps).with_launch_bypass(true);

        for c in [Capability::Lossy, Capability::Dash] {
            let err = p.route_for(c).expect_err("a bypass list must block audio");
            assert!(
                err.cause.contains("restart"),
                "the reason must tell the user what to do, got: {}",
                err.cause
            );
        }
    }

    #[test]
    fn a_bypass_list_is_irrelevant_when_the_proxy_is_off() {
        // Direct means the system's own configuration applies -- including its
        // bypass list. Refusing here would break playback for a user who is not
        // proxying at all.
        let mut off = http_proxy();
        off.enabled = false;
        let p = AudioProxy::new(off, HostCaps::assume_all_present()).with_launch_bypass(true);
        for c in [Capability::Lossy, Capability::Dash] {
            assert_eq!(p.route_for(c).expect("direct is unaffected"), Route::NoProxy);
        }
    }

    /// Serves `body` to every connection until the test process exits. Sends
    /// `Accept-Ranges: none` so the source never splits the download, and
    /// handles repeat connections because the plugged HTTP source may differ
    /// (a parallel test promotes curlhttpsrc process-wide).
    fn serve_once_per_connection(body: Vec<u8>) -> u16 {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().expect("local addr").port();
        let body = Arc::new(body);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let body = Arc::clone(&body);
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(&stream);
                    let mut line = String::new();
                    while reader.read_line(&mut line).map(|n| n > 2).unwrap_or(false) {
                        line.clear();
                    }
                    let mut stream = &stream;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: audio/flac\r\nContent-Length: {}\r\n\
                         Accept-Ranges: none\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&body);
                });
            }
        });
        port
    }

    #[test]
    fn a_progressive_stream_buffers_past_the_old_two_megabyte_cap() {
        let _ = gst::init();

        // White noise barely compresses, so 40 s at 192 kHz is ~46 MB: well
        // past both the old 2 MB cap and 25 s of uncompressed 24/192.
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("noise.flac");
        let encode = gst::parse::launch(&format!(
            "audiotestsrc wave=white-noise num-buffers=7500 ! audioconvert ! \
             audio/x-raw,rate=192000,channels=2 ! flacenc ! filesink location={}",
            path.display()
        ))
        .expect("encode pipeline");
        encode.set_state(gst::State::Playing).expect("encode plays");
        let bus = encode.bus().expect("bus");
        let msg = bus
            .timed_pop_filtered(
                gst::ClockTime::from_seconds(60),
                &[gst::MessageType::Eos, gst::MessageType::Error],
            )
            .expect("encode finishes");
        assert!(
            matches!(msg.view(), gst::MessageView::Eos(_)),
            "encode failed: {msg:?}"
        );
        encode.set_state(gst::State::Null).ok();

        let port = serve_once_per_connection(std::fs::read(&path).expect("read flac"));
        let pipeline = gst::Pipeline::new();
        let udb = make_stream_decodebin(&format!("http://127.0.0.1:{port}/noise.flac"), None)
            .expect("stream decodebin");
        let sink = gst::ElementFactory::make("fakesink")
            .property("sync", true)
            .build()
            .expect("fakesink");
        pipeline.add_many([&udb, &sink]).expect("add");
        let sink_pad = sink.static_pad("sink").expect("sink pad");
        udb.connect_pad_added(move |_, pad| {
            if !sink_pad.is_linked() {
                let _ = pad.link(&sink_pad);
            }
        });
        pipeline.set_state(gst::State::Paused).expect("pause");

        const WANT: u32 = 25 * 1_152_000;
        let mut level = 0u32;
        let mut queue = None;
        for _ in 0..150 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            queue = udb
                .downcast_ref::<gst::Bin>()
                .expect("uridecodebin is a bin")
                .iterate_recurse()
                .into_iter()
                .flatten()
                .find(|e| e.factory().is_some_and(|f| f.name() == "queue2"));
            if let Some(q) = &queue {
                level = q.property::<u32>("current-level-bytes");
                if level >= WANT {
                    break;
                }
            }
        }
        let max_bytes = queue
            .as_ref()
            .map(|q| q.property::<u32>("max-size-bytes"))
            .unwrap_or(0);
        pipeline.set_state(gst::State::Null).ok();

        assert!(level >= WANT, "queue2 held only {level} bytes");
        assert_eq!(max_bytes, STREAM_BUFFER_SIZE_BYTES as u32);
    }

    fn test_chunk(generation: u64) -> AudioChunk {
        AudioChunk {
            data: vec![0; 8],
            format: PcmFormat {
                sample_rate: 44_100,
                channels: 2,
                gst_format: "S16LE".into(),
                bytes_per_sample: 2,
            },
            generation,
        }
    }

    /// Runs `f` on its own thread so a regression that blocks fails the test
    /// instead of hanging the suite.
    fn within<T: Send + 'static>(
        limit: std::time::Duration,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> T {
        let (done_tx, done_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = done_tx.send(f());
        });
        done_rx
            .recv_timeout(limit)
            .expect("still blocked past the limit")
    }

    #[test]
    fn a_chunk_send_gives_up_once_the_sink_is_closing() {
        let (tx, _rx) = crossbeam_channel::bounded::<WriterCommand>(1);
        tx.send(WriterCommand::Flush).unwrap();
        let closing = Arc::new(AtomicBool::new(false));
        let close = Arc::clone(&closing);
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            close.store(true, Ordering::Release);
        });
        let result = within(std::time::Duration::from_secs(2), move || {
            send_chunk(&tx, test_chunk(1), &closing, WRITER_SEND_POLL)
        });
        assert_eq!(result, Err(gst::FlowError::Flushing));
    }

    const TEST_SHUTDOWN: std::time::Duration = std::time::Duration::from_millis(200);
    const TEST_LIMIT: std::time::Duration = std::time::Duration::from_millis(2200);

    #[test]
    fn a_writer_that_takes_shutdown_is_joined() {
        let (tx, rx) = crossbeam_channel::bounded::<WriterCommand>(4);
        let handle = std::thread::spawn(move || {
            while let Ok(cmd) = rx.recv() {
                if let WriterCommand::Shutdown = cmd {
                    break;
                }
            }
        });
        let left = within(TEST_LIMIT, move || {
            let paused = AtomicBool::new(false);
            let stop = Arc::new(AtomicBool::new(false));
            shutdown_writer(Some(tx), Some(handle), Some(stop), &paused, TEST_SHUTDOWN)
        });
        assert!(left.is_none(), "a writer that took Shutdown must be joined");
    }

    #[test]
    fn a_writer_behind_a_full_queue_exits_on_its_stop_flag() {
        let (tx, rx) = crossbeam_channel::bounded::<WriterCommand>(1);
        tx.send(WriterCommand::Flush).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            let _rx = rx;
            while !seen.load(Ordering::Acquire) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        });
        let left = within(TEST_LIMIT, move || {
            let paused = AtomicBool::new(false);
            shutdown_writer(Some(tx), Some(handle), Some(stop), &paused, TEST_SHUTDOWN)
        });
        assert!(
            left.is_none(),
            "the stop flag must end a writer the queue can't reach"
        );
    }

    #[test]
    fn a_paused_writer_still_exits() {
        let (tx, rx) = crossbeam_channel::bounded::<WriterCommand>(4);
        let paused = Arc::new(AtomicBool::new(true));
        let spinning = Arc::clone(&paused);
        let handle = std::thread::spawn(move || {
            while spinning.load(Ordering::Acquire) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            while let Ok(cmd) = rx.recv() {
                if let WriterCommand::Shutdown = cmd {
                    break;
                }
            }
        });
        let left = within(TEST_LIMIT, move || {
            shutdown_writer(Some(tx), Some(handle), None, &paused, TEST_SHUTDOWN)
        });
        assert!(
            left.is_none(),
            "shutdown must unpause the writer so it reads Shutdown"
        );
    }

    #[test]
    fn a_writer_that_takes_shutdown_but_never_exits_is_handed_back_in_time() {
        let (tx, rx) = crossbeam_channel::bounded::<WriterCommand>(4);
        let release = Arc::new(std::sync::Barrier::new(2));
        let held = Arc::clone(&release);
        let handle = std::thread::spawn(move || {
            while let Ok(cmd) = rx.recv() {
                if let WriterCommand::Shutdown = cmd {
                    held.wait();
                    break;
                }
            }
        });
        let left = within(TEST_LIMIT, move || {
            let paused = AtomicBool::new(false);
            shutdown_writer(Some(tx), Some(handle), None, &paused, TEST_SHUTDOWN)
        });
        let left = left.expect("a writer that never exits must be handed back, not joined");
        release.wait();
        left.join().unwrap();
    }

    #[test]
    fn a_wedged_writer_is_handed_back_in_time() {
        let (tx, rx) = crossbeam_channel::bounded::<WriterCommand>(4);
        let release = Arc::new(std::sync::Barrier::new(2));
        let held = Arc::clone(&release);
        let handle = std::thread::spawn(move || {
            let _rx = rx;
            held.wait();
        });
        let left = within(TEST_LIMIT, move || {
            let paused = AtomicBool::new(false);
            let stop = Arc::new(AtomicBool::new(false));
            shutdown_writer(Some(tx), Some(handle), Some(stop), &paused, TEST_SHUTDOWN)
        });
        let left = left.expect("a wedged writer must be handed back, not joined");
        release.wait();
        left.join().unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn resume_retry_returns_once_the_device_comes_back() {
        let stop = AtomicBool::new(false);
        let mut tries = 0;
        let outcome = retry_resume(
            || {
                tries += 1;
                if tries <= 3 {
                    Err(libc::EAGAIN)
                } else {
                    Ok(())
                }
            },
            &stop,
        );
        assert_eq!(outcome, ResumeOutcome::Resumed);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn resume_retry_ends_when_the_writer_is_stopped() {
        let stop = Arc::new(AtomicBool::new(false));
        let setter = Arc::clone(&stop);
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            setter.store(true, Ordering::Release);
        });
        let outcome = within(std::time::Duration::from_secs(1), move || {
            retry_resume(|| Err(libc::EAGAIN), &stop)
        });
        assert_eq!(outcome, ResumeOutcome::Stopped);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn resume_retry_fails_on_other_errors() {
        let stop = AtomicBool::new(false);
        assert_eq!(
            retry_resume(|| Err(libc::EIO), &stop),
            ResumeOutcome::Failed
        );
    }

    #[test]
    fn lingering_writers_that_finish_are_reaped_early() {
        let mut lingering = vec![std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(50));
        })];
        let started = std::time::Instant::now();
        reap_lingering_writers(&mut lingering, std::time::Duration::from_secs(1));
        assert!(lingering.is_empty(), "a finished writer must be reaped");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(1),
            "reaping must not wait out the deadline once every writer is done"
        );
    }

    #[test]
    fn lingering_writer_still_running_at_the_deadline_is_kept() {
        let release = Arc::new(std::sync::Barrier::new(2));
        let held = Arc::clone(&release);
        let mut lingering = vec![std::thread::spawn(move || {
            held.wait();
        })];
        let started = std::time::Instant::now();
        reap_lingering_writers(&mut lingering, std::time::Duration::from_millis(200));
        assert_eq!(
            lingering.len(),
            1,
            "a writer still running must be kept, not joined"
        );
        assert!(started.elapsed() >= std::time::Duration::from_millis(200));
        release.wait();
        lingering.pop().unwrap().join().unwrap();
    }

    /// A seek bumps the generation while the pipeline keeps running. Giving up
    /// there returns Flushing, which pauses the stream for good if the seek
    /// then fails — so a slow writer is waited for until teardown.
    #[test]
    fn a_chunk_send_keeps_waiting_through_a_seek() {
        let (tx, rx) = crossbeam_channel::bounded::<WriterCommand>(1);
        tx.send(WriterCommand::Flush).unwrap();
        let reader = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            let _ = rx.recv();
            let _ = rx.recv();
        });
        let closing = Arc::new(AtomicBool::new(false));
        let result = within(std::time::Duration::from_secs(2), move || {
            send_chunk(&tx, test_chunk(1), &closing, WRITER_SEND_POLL)
        });
        assert_eq!(result, Ok(()));
        reader.join().unwrap();
    }

    #[test]
    fn a_chunk_send_to_a_gone_writer_is_an_error() {
        let (tx, rx) = crossbeam_channel::bounded::<WriterCommand>(1);
        drop(rx);
        let closing = AtomicBool::new(false);
        assert_eq!(
            send_chunk(&tx, test_chunk(1), &closing, WRITER_SEND_POLL),
            Err(gst::FlowError::Error)
        );
    }

    #[test]
    fn worker_errors_meant_for_the_user_become_codes() {
        let shown = |e: &str| {
            let err = worker_error(e.to_string());
            (matches!(err, SoneError::User { .. }), err.to_string())
        };
        assert_eq!(
            shown("rate_unsupported:96"),
            (
                true,
                "DAC doesn't support 96kHz — turn off bit-perfect mode for compatibility".into()
            )
        );
        assert_eq!(rate_unsupported(96_000), "rate_unsupported:96");
        assert!(matches!(
            worker_error(rate_unsupported(44_100)),
            SoneError::User { code: "audio.rateUnsupported", detail: Some(d) } if d == "44.1"
        ));
        assert_eq!(
            shown("format_unsupported"),
            (
                true,
                "Audio device does not support any compatible sample format".into()
            )
        );
        assert_eq!(
            shown("bit_depth_unsupported"),
            (
                true,
                "This track is 24-bit, but your DAC only supports 16-bit — turn off bit-perfect mode to play it".into()
            )
        );
        // The frontend retries on this exact message.
        assert!(matches!(
            worker_error("device_busy".into()),
            SoneError::Audio(m) if m == "device_busy"
        ));
    }

    mod bit_perfect_depth {
        use super::*;

        const RATE: u32 = 48_000;
        const FRAMES: usize = 4_800;

        /// Stereo PCM whose samples use every bit of their depth.
        fn pcm(bits: u16) -> Vec<u8> {
            let bytes = bits as usize / 8;
            (0..FRAMES as u32 * 2)
                .flat_map(|i| i.wrapping_mul(2_654_435_761).to_le_bytes()[4 - bytes..].to_vec())
                .collect()
        }

        fn wav(bits: u16) -> tempfile::NamedTempFile {
            let data = pcm(bits);
            let frame = 2 * bits / 8;
            let mut wav = Vec::with_capacity(44 + data.len());
            wav.extend_from_slice(b"RIFF");
            wav.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
            wav.extend_from_slice(b"WAVEfmt ");
            wav.extend_from_slice(&16u32.to_le_bytes());
            wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
            wav.extend_from_slice(&2u16.to_le_bytes()); // stereo
            wav.extend_from_slice(&RATE.to_le_bytes());
            wav.extend_from_slice(&(RATE * frame as u32).to_le_bytes());
            wav.extend_from_slice(&frame.to_le_bytes());
            wav.extend_from_slice(&bits.to_le_bytes());
            wav.extend_from_slice(b"data");
            wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
            wav.extend_from_slice(&data);
            let file = tempfile::NamedTempFile::new().expect("temp dir is writable");
            std::fs::write(file.path(), wav).expect("write wav");
            file
        }

        struct Played {
            error: Option<String>,
            /// Formats announced to the ALSA writer, by hint or by audio.
            formats: Vec<String>,
            audio: Vec<u8>,
        }

        /// Runs a real file through the exclusive pipeline, up to where the
        /// ALSA writer would take over. `dash` picks how the pipeline is wired.
        fn play(bits: u16, dac: &[&str], dash: bool, bit_perfect: bool) -> Played {
            let _ = gst::init();
            let file = wav(bits);
            let (tx, rx) = crossbeam_channel::unbounded();
            let opened = PcmFormat {
                sample_rate: RATE,
                channels: 2,
                gst_format: dac[0].to_string(),
                bytes_per_sample: 2,
            };
            let (pipe, ..) = build_appsink_pipeline(
                &format!("file://{}", file.path().display()),
                dash,
                Route::NoProxy,
                true,
                bit_perfect,
                None,
                tx,
                Arc::new(AtomicU64::new(1)),
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicU64::new(0)),
                Arc::new(AtomicU64::new(0)),
                &opened,
                dac,
                &[RATE],
                Arc::new(Mutex::new(None)),
                Arc::new(Mutex::new(None)),
                None,
            )
            .expect("pipeline builds");
            pipe.set_state(gst::State::Playing).expect("starts");
            let msg = pipe
                .bus()
                .expect("bus")
                .timed_pop_filtered(
                    gst::ClockTime::from_seconds(20),
                    &[gst::MessageType::Eos, gst::MessageType::Error],
                )
                .expect("the stream ends or fails");
            let error = match msg.view() {
                gst::MessageView::Error(e) => Some(e.error().to_string()),
                _ => None,
            };
            pipe.set_state(gst::State::Null).ok();

            let mut played = Played {
                error,
                formats: Vec::new(),
                audio: Vec::new(),
            };
            for cmd in rx.try_iter() {
                let format = match cmd {
                    WriterCommand::Data(chunk) => {
                        played.audio.extend_from_slice(&chunk.data);
                        chunk.format.gst_format
                    }
                    WriterCommand::FormatHint(fmt, _) => fmt.gst_format,
                    _ => continue,
                };
                if played.formats.last() != Some(&format) {
                    played.formats.push(format);
                }
            }
            played
        }

        #[test]
        fn a_24_bit_track_is_refused_by_a_16_bit_dac() {
            for dash in [false, true] {
                let played = play(24, &["S16LE"], dash, true);
                assert_eq!(
                    played.error.as_deref(),
                    Some("bit_depth_unsupported"),
                    "dash={dash}"
                );
                assert!(played.formats.is_empty(), "dash={dash}: {:?}", played.formats);
                assert!(played.audio.is_empty(), "dash={dash}");
            }
        }

        #[test]
        fn real_32_bit_audio_is_refused_on_a_24_bit_dac_through_either_wiring() {
            for dash in [false, true] {
                let played = play(32, &["S24_32LE", "S16LE"], dash, true);
                assert_eq!(
                    played.error.as_deref(),
                    Some("bit_depth_32_unsupported"),
                    "dash={dash}"
                );
                assert!(played.audio.is_empty(), "dash={dash}");
            }
        }

        #[test]
        fn real_32_bit_audio_is_refused_as_32_bit_by_a_16_bit_dac() {
            for dash in [false, true] {
                let played = play(32, &["S16LE"], dash, true);
                assert_eq!(
                    played.error.as_deref(),
                    Some("bit_depth_32_unsupported"),
                    "dash={dash}"
                );
                assert!(played.formats.is_empty(), "dash={dash}: {:?}", played.formats);
                assert!(played.audio.is_empty(), "dash={dash}");
            }
        }

        #[test]
        fn a_24_bit_track_keeps_every_bit_on_a_32_bit_dac() {
            let widened: Vec<u8> = pcm(24)
                .chunks(3)
                .flat_map(|s| [0, s[0], s[1], s[2]])
                .collect();
            for dash in [false, true] {
                let played = play(24, &["S32LE"], dash, true);
                assert_eq!(played.error, None, "dash={dash}");
                assert_eq!(played.formats, ["S32LE"], "dash={dash}");
                assert!(played.audio == widened, "dash={dash}: samples changed");
            }
        }

        #[test]
        fn a_16_bit_track_plays_untouched_on_a_16_bit_dac() {
            for dash in [false, true] {
                let played = play(16, &["S16LE"], dash, true);
                assert_eq!(played.error, None, "dash={dash}");
                assert_eq!(played.formats, ["S16LE"], "dash={dash}");
                assert!(played.audio == pcm(16), "dash={dash}: samples changed");
            }
        }

        #[test]
        fn only_a_deeper_source_on_a_16_bit_only_dac_is_cut() {
            let cut = |source: &str, dac: &[&str]| {
                cuts_bit_depth(source, &dac.iter().map(|f| f.to_string()).collect::<Vec<_>>())
            };
            for source in ["S24LE", "S24_32LE", "S32LE"] {
                assert!(cut(source, &["S16LE"]), "{source}");
                for wider in ["S24LE", "S24_32LE", "S32LE", "F32LE"] {
                    assert!(!cut(source, &[wider, "S16LE"]), "{source} on {wider}");
                }
            }
            assert!(!cut("S16LE", &["S16LE"]));
            assert!(!cut("F32LE", &["S16LE"]), "AAC has no bit depth to lose");
        }

        #[test]
        fn the_refusal_reaches_the_frontend_as_a_code_and_other_errors_as_text() {
            assert_eq!(
                pipeline_error_message(BIT_DEPTH_UNSUPPORTED),
                serde_json::json!({
                    "kind": "User",
                    "message": { "code": "audio.bitDepthUnsupported", "detail": null }
                })
            );
            assert_eq!(
                pipeline_error_message("Internal data stream error."),
                serde_json::json!("Internal data stream error.")
            );
        }

        #[test]
        fn plain_exclusive_still_converts_for_a_16_bit_dac() {
            for dash in [false, true] {
                let played = play(24, &["S16LE"], dash, false);
                assert_eq!(played.error, None, "dash={dash}");
                assert_eq!(played.formats, ["S16LE"], "dash={dash}");
            }
        }
    }

    mod stream_errors {
        use super::*;

        #[test]
        fn an_end_of_stream_is_claimed_once_until_a_seek() {
            let eos = AtomicBool::new(false);
            let generation = AtomicU64::new(4);
            assert!(claim_end_of_track(&eos, &generation, 4));
            // Re-posted by a resume at the end: not a second ending.
            assert!(!claim_end_of_track(&eos, &generation, 4));
            // A seek bumps the generation and clears the flag.
            generation.store(5, Ordering::Release);
            eos.store(false, Ordering::SeqCst);
            assert!(claim_end_of_track(&eos, &generation, 5));
        }

        #[test]
        fn an_end_of_stream_a_seek_overtook_is_not_the_ending() {
            let eos = AtomicBool::new(false);
            let generation = AtomicU64::new(5);
            assert!(!claim_end_of_track(&eos, &generation, 4));
            assert!(!eos.load(Ordering::SeqCst));
            assert!(claim_end_of_track(&eos, &generation, 5));
        }

        #[test]
        fn an_end_of_stream_short_of_the_duration_ended_early() {
            let dur = Some(gst::ClockTime::from_seconds(600));
            assert!(ended_early(21.0, dur));
            assert!(!ended_early(599.0, dur));
            assert!(!ended_early(600.4, dur));
            assert!(!ended_early(21.0, None));
            // A 30-second preview that plays out is not early.
            assert!(!ended_early(29.9, Some(gst::ClockTime::from_seconds(30))));
        }

        fn element(factory: &str) -> Option<gst::Element> {
            gst::init().ok()?;
            gst::ElementFactory::make(factory).build().ok()
        }

        #[test]
        fn an_error_from_the_http_source_or_inside_the_demuxer_is_a_stream_error() {
            for factory in HTTP_SOURCE_FACTORIES {
                if let Some(src) = element(factory) {
                    assert!(is_stream_error(Some(src.upcast_ref()), "", ""));
                }
            }
            if let Some(demux) = element("dashdemux") {
                let bin = demux.downcast::<gst::Bin>().expect("dashdemux is a bin");
                let inner = element("queue").unwrap();
                bin.add(&inner).unwrap();
                assert!(is_stream_error(Some(inner.upcast_ref()), "", ""));
                assert!(is_stream_error(Some(bin.upcast_ref()), "", ""));
            }
        }

        #[test]
        fn other_errors_are_not_stream_errors() {
            let sink = element("fakesink").expect("core elements are present");
            assert!(!is_stream_error(Some(sink.upcast_ref()), "", ""));
            assert!(!is_stream_error(None, "", ""));
            if let Some(src) = element("souphttpsrc") {
                assert!(!is_stream_error(
                    Some(src.upcast_ref()),
                    "Internal data stream error.",
                    "streaming stopped, reason not-negotiated (-4)"
                ));
            }
        }
    }

    mod cast_output {
        use super::*;
        use crate::cast::encoder::test_support::decode_flac;
        use crate::cast::rules::StreamFormat;
        use crate::cast::stream_server::StreamServer;
        use crate::cast::tap::{CastTap, TapEvent};
        use crossbeam_channel::Receiver;

        async fn tap() -> (Arc<CastTap>, Receiver<TapEvent>, u16) {
            let server = StreamServer::start().await.unwrap();
            let port = server.port();
            let (tx, rx) = crossbeam_channel::unbounded();
            (CastTap::new(server, "Test".into(), tx), rx, port)
        }

        fn make(factory: &str) -> gst::Element {
            gst::ElementFactory::make(factory).build().unwrap()
        }

        fn capsfilter(format: &str, rate: u32) -> gst::Element {
            let caps = gst::Caps::builder("audio/x-raw")
                .field("format", format)
                .field("rate", rate as i32)
                .field("channels", 2i32)
                .build();
            gst::ElementFactory::make("capsfilter")
                .property("caps", caps)
                .build()
                .unwrap()
        }

        fn noise(buffers: i32, frames_per_buffer: i32) -> gst::Element {
            let src = gst::ElementFactory::make("audiotestsrc")
                .property("num-buffers", buffers)
                .property("samplesperbuffer", frames_per_buffer)
                .build()
                .unwrap();
            src.set_property_from_str("wave", "white-noise");
            src
        }

        type Collected = Arc<Mutex<(Option<String>, Vec<u8>)>>;

        fn collecting_sink() -> (gst::Element, Collected) {
            let collected: Collected = Arc::default();
            let into = Arc::clone(&collected);
            let sink = gst_app::AppSink::builder()
                .sync(false)
                .callbacks(
                    gst_app::AppSinkCallbacks::builder()
                        .new_sample(move |sink| {
                            let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                            let mut out = into.lock().unwrap();
                            if let Some(s) = sample.caps().and_then(|c| c.structure(0)) {
                                out.0 = s.get::<String>("format").ok();
                            }
                            let map = sample.buffer().unwrap().map_readable().unwrap();
                            out.1.extend_from_slice(map.as_slice());
                            Ok(gst::FlowSuccess::Ok)
                        })
                        .build(),
                )
                .build();
            (sink.upcast(), collected)
        }

        /// Plays a pipeline ending in a cast tail until its pump has drained
        /// the appsink and ended the stream.
        fn cast_to_eos(pipe: &gst::Pipeline, pump: CastPump) {
            pipe.set_state(gst::State::Playing).unwrap();
            let msg = pipe
                .bus()
                .unwrap()
                .timed_pop_filtered(
                    gst::ClockTime::from_seconds(30),
                    &[gst::MessageType::Eos, gst::MessageType::Error],
                )
                .expect("pipeline finished in time");
            if let gst::MessageView::Error(e) = msg.view() {
                panic!("pipeline error: {} ({:?})", e.error(), e.debug());
            }
            pump.join();
            pipe.set_state(gst::State::Null).unwrap();
        }

        fn as_s32(format: &str, bytes: &[u8]) -> Vec<i32> {
            match format {
                "S16LE" => bytes
                    .chunks_exact(2)
                    .map(|b| (i16::from_le_bytes([b[0], b[1]]) as i32) << 16)
                    .collect(),
                "S24_32LE" => bytes
                    .chunks_exact(4)
                    .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]) << 8)
                    .collect(),
                "S24LE" => bytes
                    .chunks_exact(3)
                    .map(|b| i32::from_le_bytes([0, b[0], b[1], b[2]]))
                    .collect(),
                "S32LE" => bytes
                    .chunks_exact(4)
                    .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                    .collect(),
                other => panic!("unexpected format {other}"),
            }
        }

        fn new_stream_path(rx: &Receiver<TapEvent>) -> String {
            match rx.try_recv().unwrap() {
                TapEvent::NewStream { path, .. } => path,
                other => panic!("expected NewStream, got {other:?}"),
            }
        }

        async fn fetch(port: u16, path: String) -> Vec<u8> {
            let client = crate::proxy_http::build_client(
                &crate::proxy::ProxyPlan::Direct,
                &crate::proxy::HostCaps::assume_all_present(),
            )
            .unwrap();
            let resp = client
                .get(format!("http://127.0.0.1:{port}{path}"))
                .send()
                .await
                .unwrap();
            assert!(resp.status().is_success(), "GET {path}: {}", resp.status());
            resp.bytes().await.unwrap().to_vec()
        }

        #[test]
        fn a_play_opens_its_own_stream_and_a_rebuild_carries_it_on() {
            let cd = StreamStart {
                format: Some(StreamFormat {
                    sample_rate: 44_100,
                    bit_depth: 16,
                }),
                start_secs: 0.0,
                track_id: 1,
            };
            let hires = StreamStart {
                format: Some(StreamFormat {
                    sample_rate: 96_000,
                    bit_depth: 24,
                }),
                start_secs: 75.0,
                track_id: 2,
            };
            // Overlapping plays: each keeps what it was sent with.
            assert_eq!(
                cast_stream_start(Some(hires), Some(cd), false, Some(75.0)),
                Some(hires)
            );
            assert_eq!(
                cast_stream_start(Some(cd), Some(hires), false, None),
                Some(cd)
            );
            assert_eq!(cast_stream_start(None, Some(cd), false, None), None);
            // A rebuild has none of its own: the stream it replaces, from where the track is.
            assert_eq!(
                cast_stream_start(None, Some(hires), true, Some(91.5)),
                Some(StreamStart {
                    start_secs: 91.5,
                    ..hires
                })
            );
            assert_eq!(cast_stream_start(None, None, true, Some(3.0)), None);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn cast_tail_is_bit_exact() {
            let _ = gst::init();
            for (rate, bit_depth) in [(44_100, 16), (48_000, 24), (96_000, 24)] {
                let (tap, rx, port) = tap().await;
                let format = StreamFormat {
                    sample_rate: rate,
                    bit_depth,
                };
                assert_eq!(
                    tap.begin_stream(Some(StreamStart {
                        format: Some(format),
                        start_secs: 0.0,
                        track_id: 1,
                    })),
                    Some(format)
                );
                let body = tokio::spawn(fetch(port, new_stream_path(&rx)));

                let encoding = Arc::clone(&tap);
                let reference = tokio::task::spawn_blocking(move || {
                    let source_format = if bit_depth == 16 { "S16LE" } else { "S24_32LE" };
                    let pipe = gst::Pipeline::new();
                    let src = noise(50, 1024);
                    let convert = make("audioconvert");
                    let caps = capsfilter(source_format, rate);
                    let enc = make("flacenc");
                    let parse = make("flacparse");
                    let dec = make("flacdec");
                    let tee = make("tee");
                    let ref_queue = make("queue");
                    let (ref_sink, reference) = collecting_sink();
                    let tail_queue = make("queue");
                    let chain = [
                        &src,
                        &convert,
                        &caps,
                        &enc,
                        &parse,
                        &dec,
                        &tee,
                        &ref_queue,
                        &ref_sink,
                        &tail_queue,
                    ];
                    pipe.add_many(chain).unwrap();
                    gst::Element::link_many([&src, &convert, &caps, &enc, &parse, &dec, &tee])
                        .unwrap();
                    gst::Element::link_many([&tee, &ref_queue, &ref_sink]).unwrap();
                    tee.link(&tail_queue).unwrap();
                    let tail =
                        build_cast_tail(&pipe, Some(format), 1.0, Arc::clone(&encoding)).unwrap();
                    tail_queue.link(&tail.head).unwrap();
                    cast_to_eos(&pipe, tail.pump);
                    let out = reference.lock().unwrap().clone();
                    out
                })
                .await
                .unwrap();

                let flac = body.await.unwrap();
                drop(tap);
                assert!(
                    flac.starts_with(b"fLaC"),
                    "the stream opens with a FLAC header"
                );
                let decoded = tokio::task::spawn_blocking(move || decode_flac(flac))
                    .await
                    .unwrap();

                let ref_samples = as_s32(reference.0.as_deref().unwrap(), &reference.1);
                let cast_samples = as_s32(decoded.0.as_deref().unwrap(), &decoded.1);
                assert_eq!(ref_samples.len(), 50 * 1024 * 2, "{rate}/{bit_depth}");
                assert!(
                    ref_samples == cast_samples,
                    "{rate}/{bit_depth}: cast samples differ from the source"
                );
            }
        }

        #[tokio::test]
        async fn cast_tail_counts_samples() {
            let _ = gst::init();
            let (tap, _rx, _) = tap().await;
            tap.begin_stream(None);
            let pipe = gst::Pipeline::new();
            let src = noise(50, 1024);
            let caps = capsfilter("S16LE", 44_100);
            pipe.add_many([&src, &caps]).unwrap();
            src.link(&caps).unwrap();
            let format = StreamFormat {
                sample_rate: 44_100,
                bit_depth: 16,
            };
            let tail = build_cast_tail(&pipe, Some(format), 1.0, Arc::clone(&tap)).unwrap();
            caps.link(&tail.head).unwrap();
            cast_to_eos(&pipe, tail.pump);
            assert_eq!(tap.samples_out(), 51_200);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn cast_gapless_boundary_sample() {
            let _ = gst::init();
            let (tap, rx, port) = tap().await;
            tap.begin_stream(None);
            let body = tokio::spawn(fetch(port, new_stream_path(&rx)));

            let encoding = Arc::clone(&tap);
            tokio::task::spawn_blocking(move || {
                let pipe = gst::Pipeline::new();
                let first = noise(10, 1000);
                let first_caps = capsfilter("S16LE", 44_100);
                let second = noise(12, 1000);
                let second_caps = capsfilter("S16LE", 44_100);
                let concat = make("concat");
                pipe.add_many([&first, &first_caps, &second, &second_caps, &concat])
                    .unwrap();
                first.link(&first_caps).unwrap();
                second.link(&second_caps).unwrap();
                let tail = build_cast_tail(&pipe, None, 1.0, Arc::clone(&encoding)).unwrap();
                concat.link(&tail.head).unwrap();
                mark_cast_boundaries(&concat, Arc::clone(&tail.boundary));
                let sink_0 = concat.request_pad_simple("sink_%u").unwrap();
                let sink_1 = concat.request_pad_simple("sink_%u").unwrap();
                first_caps.static_pad("src").unwrap().link(&sink_0).unwrap();
                second_caps
                    .static_pad("src")
                    .unwrap()
                    .link(&sink_1)
                    .unwrap();
                let advancing = Arc::clone(&encoding);
                concat.connect_notify(Some("active-pad"), move |concat, _| {
                    let active = concat.property::<Option<gst::Pad>>("active-pad");
                    if active.as_ref() == Some(&sink_1) {
                        advancing.defer_advance(serde_json::json!({ "trackId": 2 }));
                    }
                });

                cast_to_eos(&pipe, tail.pump);
            })
            .await
            .unwrap();

            match rx.try_recv().unwrap() {
                TapEvent::Boundary { sample, payload } => {
                    assert_eq!(sample, 10_000);
                    assert_eq!(payload, serde_json::json!({ "trackId": 2 }));
                }
                other => panic!("expected Boundary, got {other:?}"),
            }
            assert_eq!(tap.samples_out(), 22_000);

            // One FLAC stream across the boundary, every sample of both tracks.
            let flac = body.await.unwrap();
            drop(tap);
            let decoded = tokio::task::spawn_blocking(move || decode_flac(flac))
                .await
                .unwrap();
            assert_eq!(decoded.0.as_deref(), Some("S16LE"));
            assert_eq!(decoded.1.len(), 22_000 * 2 * 2);
        }

        /// A stereo 24-bit WAV whose every sample holds its frame index.
        fn indexed_wav(frames: u32, rate: u32) -> std::path::PathBuf {
            let path = std::env::temp_dir().join(format!(
                "sone-cast-resume-{}-{}.wav",
                std::process::id(),
                new_branch_id()
            ));
            let data_len = frames * 2 * 3;
            let mut wav = Vec::with_capacity(44 + data_len as usize);
            wav.extend_from_slice(b"RIFF");
            wav.extend_from_slice(&(36 + data_len).to_le_bytes());
            wav.extend_from_slice(b"WAVEfmt ");
            wav.extend_from_slice(&16u32.to_le_bytes());
            wav.extend_from_slice(&1u16.to_le_bytes());
            wav.extend_from_slice(&2u16.to_le_bytes());
            wav.extend_from_slice(&rate.to_le_bytes());
            wav.extend_from_slice(&(rate * 6).to_le_bytes());
            wav.extend_from_slice(&6u16.to_le_bytes());
            wav.extend_from_slice(&24u16.to_le_bytes());
            wav.extend_from_slice(b"data");
            wav.extend_from_slice(&data_len.to_le_bytes());
            for frame in 0..frames {
                let sample = &frame.to_le_bytes()[..3];
                wav.extend_from_slice(sample);
                wav.extend_from_slice(sample);
            }
            std::fs::write(&path, wav).unwrap();
            path
        }

        /// The resume path PlayUrl takes for a start position: the Normal
        /// topology prerolls paused, a flushing ACCURATE seek lands, then it
        /// plays. Nothing from before the seek may reach the device.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn cast_resume_at_position_streams() {
            let _ = gst::init();
            const RATE: u32 = 44_100;
            const FRAMES: u32 = 3 * RATE;
            let wav = indexed_wav(FRAMES, RATE);
            let uri = format!("file://{}", wav.display());
            let (tap, rx, port) = tap().await;
            let format = StreamFormat {
                sample_rate: RATE,
                bit_depth: 24,
            };
            assert_eq!(
                tap.begin_stream(Some(StreamStart {
                    format: Some(format),
                    start_secs: 1.0,
                    track_id: 1,
                })),
                Some(format)
            );
            let body = tokio::spawn(fetch(port, new_stream_path(&rx)));

            let encoding = Arc::clone(&tap);
            tokio::task::spawn_blocking(move || {
                let pipe = gst::Pipeline::new();
                let decodebin = make_stream_decodebin(&uri, None).unwrap();
                let queue = make("queue");
                let concat = make("concat");
                pipe.add_many([&decodebin, &queue, &concat]).unwrap();
                let tail =
                    build_cast_tail(&pipe, Some(format), 1.0, Arc::clone(&encoding)).unwrap();
                concat.link(&tail.head).unwrap();
                mark_cast_boundaries(&concat, Arc::clone(&tail.boundary));
                let sink_0 = concat.request_pad_simple("sink_%u").unwrap();
                queue.static_pad("src").unwrap().link(&sink_0).unwrap();
                let queue_weak = queue.downgrade();
                decodebin.connect_pad_added(move |_, pad| {
                    if let Some(queue) = queue_weak.upgrade() {
                        let _ = pad.link(&queue.static_pad("sink").unwrap());
                    }
                });

                pipe.set_state(gst::State::Paused).unwrap();
                let (prerolled, ..) = pipe.state(gst::ClockTime::from_seconds(10));
                prerolled.unwrap();
                pipe.seek_simple(
                    gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
                    gst::ClockTime::from_seconds(1),
                )
                .unwrap();
                let _ = pipe.state(gst::ClockTime::from_seconds(10));
                cast_to_eos(&pipe, tail.pump);
            })
            .await
            .unwrap();
            std::fs::remove_file(&wav).ok();

            let flac = body.await.unwrap();
            assert_eq!(tap.samples_out(), u64::from(FRAMES - RATE));
            drop(tap);
            assert!(
                flac.starts_with(b"fLaC"),
                "the stream opens with a FLAC header"
            );
            let (sample_format, bytes) = tokio::task::spawn_blocking(move || decode_flac(flac))
                .await
                .unwrap();
            let frames: Vec<i32> = as_s32(sample_format.as_deref().unwrap(), &bytes)
                .chunks_exact(2)
                .map(|frame| {
                    assert_eq!(frame[0], frame[1]);
                    frame[0] >> 8
                })
                .collect();
            assert_eq!(
                frames.first(),
                Some(&(RATE as i32)),
                "starts at the seek target"
            );
            assert_eq!(frames.last(), Some(&(FRAMES as i32 - 1)));
            assert!(
                frames.windows(2).all(|w| w[1] == w[0] + 1),
                "no audio from before the seek, nothing skipped"
            );
        }

        /// An endless source into a cast tail whose device is `MAX_LEAD_SECS`
        /// behind: the pump waits at the gate and the appsink fills up.
        fn gated_cast_pipeline(tap: &Arc<CastTap>) -> (gst::Pipeline, CastTail) {
            tap.begin_stream(None);
            tap.add_samples(44_100 * 11, 44_100);
            let pipe = gst::Pipeline::new();
            let src = make("audiotestsrc");
            let caps = capsfilter("S16LE", 44_100);
            pipe.add_many([&src, &caps]).unwrap();
            src.link(&caps).unwrap();
            let tail = build_cast_tail(&pipe, None, 1.0, Arc::clone(tap)).unwrap();
            caps.link(&tail.head).unwrap();
            pipe.set_state(gst::State::Playing).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(300));
            assert_eq!(tap.samples_out(), 44_100 * 11, "the gate is holding");
            (pipe, tail)
        }

        /// Lets the device catch up, plays, and reports whether audio flowed
        /// again; then tears the pipeline down as the worker does.
        fn flows_after_release(tap: &CastTap, pipe: &gst::Pipeline, tail: CastTail) -> bool {
            let gated = tap.samples_out();
            tap.set_device_secs(10.0);
            pipe.set_state(gst::State::Playing).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            while tap.samples_out() <= gated && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let flowed = tap.samples_out() > gated;
            tail.pump.stop.store(true, Ordering::Release);
            tap.abandon_stream();
            pipe.set_state(gst::State::Null).unwrap();
            tail.pump.join();
            flowed
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn cast_pause_with_gate_full_does_not_hang() {
            let _ = gst::init();
            let (tap, _rx, _) = tap().await;
            let flowed = tokio::task::spawn_blocking(move || {
                let (pipe, tail) = gated_cast_pipeline(&tap);
                let pausing = pipe.clone();
                let (result, current, _) = within(std::time::Duration::from_secs(2), move || {
                    pausing.set_state(gst::State::Paused).unwrap();
                    pausing.state(gst::ClockTime::from_seconds(2))
                });
                assert!(result.is_ok(), "pause failed: {result:?}");
                assert_eq!(current, gst::State::Paused);
                flows_after_release(&tap, &pipe, tail)
            })
            .await
            .unwrap();
            assert!(flowed, "audio flows again once the device catches up");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn cast_flush_seek_with_gate_full_does_not_hang() {
            let _ = gst::init();
            let (tap, _rx, _) = tap().await;
            let flowed = tokio::task::spawn_blocking(move || {
                let (pipe, tail) = gated_cast_pipeline(&tap);
                let seeking = pipe.clone();
                within(std::time::Duration::from_secs(2), move || {
                    seeking.seek_simple(
                        gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
                        gst::ClockTime::from_seconds(1),
                    )
                })
                .expect("flushing seek");
                flows_after_release(&tap, &pipe, tail)
            })
            .await
            .unwrap();
            assert!(flowed, "audio flows again once the device catches up");
        }

        /// PlayUrl can still fail after the tail is built (linking, starting
        /// the pipeline). Dropping what it built must end the pump.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn cast_pump_stops_when_build_fails() {
            let _ = gst::init();
            let (tap, _rx, _) = tap().await;
            tap.begin_stream(None);
            let pump_thread = tokio::task::spawn_blocking(move || {
                let mut thread = None;
                let mut build = || -> Result<(), String> {
                    let pipe = gst::Pipeline::new();
                    let mut tail = build_cast_tail(&pipe, None, 1.0, Arc::clone(&tap))?;
                    thread = tail.pump.thread.take();
                    Err("a later step failed".into())
                };
                assert!(build().is_err());
                thread.expect("the pump was started")
            })
            .await
            .unwrap();
            within(std::time::Duration::from_secs(2), move || {
                pump_thread.join()
            })
            .expect("pump thread");
        }

        #[test]
        fn switching_to_cast_frees_exclusive_writer() {
            let (tx, rx) = crossbeam_channel::bounded::<WriterCommand>(4);
            let handle = std::thread::spawn(move || {
                while let Ok(cmd) = rx.recv() {
                    if let WriterCommand::Shutdown = cmd {
                        break;
                    }
                }
            });
            let stop = Arc::new(AtomicBool::new(false));
            let mut writer_tx = Some(tx);
            let mut writer_thread = Some(handle);
            let mut writer_stop = Some(Arc::clone(&stop));
            let paused = AtomicBool::new(true);
            let mut lingering = Vec::new();
            let mut released = false;

            leave_exclusive_output(
                &mut writer_tx,
                &mut writer_thread,
                &mut writer_stop,
                &paused,
                &mut lingering,
                || released = true,
            );

            assert!(writer_tx.is_none() && writer_thread.is_none() && writer_stop.is_none());
            assert!(
                lingering.is_empty(),
                "the writer took Shutdown and was joined"
            );
            assert!(stop.load(Ordering::Acquire), "the writer was told to stop");
            assert!(!paused.load(Ordering::Acquire));
            assert!(released, "the card reservation was handed back");
        }
    }

    #[cfg(target_os = "linux")]
    mod exclusive_eq {
        use super::*;
        use crate::eq::engine::EqTarget;
        use crate::eq::filter::{Band, Shape};

        const FORMATS: [(&str, u32); 5] = [
            ("S16LE", 2),
            ("S24LE", 3),
            ("S24_32LE", 4),
            ("S32LE", 4),
            ("F32LE", 4),
        ];

        fn list(formats: &[&str]) -> Vec<String> {
            formats.iter().map(|f| f.to_string()).collect()
        }

        /// Every set of formats, in the order `probe_supported_gst_formats` gives them.
        fn dacs() -> Vec<Vec<String>> {
            let all = ["S32LE", "S24_32LE", "S24LE", "F32LE", "S16LE"];
            (1..32)
                .map(|set| {
                    let has = |i: &usize| set >> i & 1 == 1;
                    (0..5).filter(has).map(|i| all[i].to_string()).collect()
                })
                .collect()
        }

        fn pcm((name, bytes): (&str, u32), channels: u32) -> PcmFormat {
            PcmFormat {
                sample_rate: 48_000,
                channels,
                gst_format: name.into(),
                bytes_per_sample: bytes,
            }
        }

        fn slot(freq: f64, gain: f64) -> Arc<EqSlot> {
            let slot = EqSlot::new();
            slot.set(EqTarget {
                bands: vec![Band {
                    shape: Shape::Peak,
                    freq,
                    gain,
                    q: 1.0,
                }],
                hold: false,
            });
            slot
        }

        /// Stereo noise at a quarter of full scale, the same in every format.
        fn noise(name: &str, samples: usize) -> Vec<u8> {
            let mut seed = 1u32;
            (0..samples)
                .flat_map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let v = seed as i32 >> 2;
                    match name {
                        "S16LE" => ((v >> 16) as i16).to_le_bytes().to_vec(),
                        "S24LE" => (v >> 8).to_le_bytes()[..3].to_vec(),
                        "S24_32LE" => (v >> 8).to_le_bytes().to_vec(),
                        "S32LE" => v.to_le_bytes().to_vec(),
                        _ => (v as f32 / 2_147_483_648.0).to_le_bytes().to_vec(),
                    }
                })
                .collect()
        }

        fn ints(name: &str, data: &[u8]) -> Vec<i32> {
            let size = if name == "S24LE" { 3 } else { 4 };
            data.chunks_exact(size)
                .map(|b| match name {
                    "S24LE" => i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8,
                    _ => i32::from_le_bytes(b.try_into().unwrap()),
                })
                .collect()
        }

        #[test]
        fn eq_format_choice() {
            let choice = |dac: &[&str]| eq_writer_format(&list(dac));
            let all = ["S16LE", "S24LE", "S32LE"];
            assert_eq!(choice(&all).as_deref(), Some("S32LE"));
            assert_eq!(choice(&["S24LE", "S24_32LE"]).as_deref(), Some("S24_32LE"));
            assert_eq!(choice(&["S24LE", "S16LE"]).as_deref(), Some("S24LE"));
            assert_eq!(choice(&["S16LE"]), None);
            assert_eq!(choice(&["F32LE", "S16LE"]), None);
        }

        #[test]
        fn bit_perfect_and_inactive_keep_todays_format() {
            for dac in dacs() {
                for (source, _) in FORMATS {
                    let today = pick_capsfilter_format(source, &dac);
                    let wide = Some("S32LE");
                    for (bit_perfect, eq) in [(true, wide), (true, None), (false, None)] {
                        assert_eq!(exclusive_formats(&dac, bit_perfect, eq), dac);
                        let format = exclusive_format(source, &dac, bit_perfect, eq);
                        assert_eq!(format, today, "{source} on {dac:?}");
                    }
                }
            }
        }

        #[test]
        fn an_active_equalizer_gets_the_widest_format() {
            for dac in dacs() {
                let wide = eq_writer_format(&dac);
                for (source, _) in FORMATS {
                    let format = exclusive_format(source, &dac, false, wide.as_deref());
                    let today = pick_capsfilter_format(source, &dac);
                    assert_eq!(format, wide.clone().unwrap_or(today), "{source} on {dac:?}");
                }
                // DASH picks from the list itself.
                let formats = exclusive_formats(&dac, false, wide.as_deref());
                assert_eq!(formats, wide.map_or(dac, |wide| vec![wide]));
            }
        }

        #[test]
        fn the_wide_format_must_work_at_every_rate() {
            let rates = [44_100, 48_000, 96_000, 192_000];
            // What a 16-bit track plays in when these formats need at least 96 kHz.
            let plays = |dac: &[&str], from_96: &[&str]| {
                let takes = |f: &str, rate| rate >= 96_000 || !from_96.contains(&f);
                let wide = eq_writer_format(&formats_at_every_rate(dac, &rates, takes));
                exclusive_format("S16LE", &list(dac), false, wide.as_deref())
            };
            let all = ["S32LE", "S24_32LE", "S24LE", "S16LE"];
            assert_eq!(plays(&all, &[]), "S32LE");
            assert_eq!(plays(&all, &["S32LE"]), "S24_32LE");
            assert_eq!(plays(&all, &["S32LE", "S24_32LE"]), "S24LE");
            assert_eq!(plays(&all, &["S32LE", "S24_32LE", "S24LE"]), "S16LE");
            assert_eq!(plays(&["S32LE", "S16LE"], &["S32LE"]), "S16LE");
            assert_eq!(plays(&["S16LE"], &[]), "S16LE");
        }

        #[test]
        fn writer_step_matches_today_when_idle() {
            for format in FORMATS {
                let fmt = pcm(format, 2);
                for vol in [0.0, 0.3, 1.0] {
                    let mut idle = EqProcessor::new(EqSlot::new(), true);
                    let data = noise(format.0, 9_600);
                    let mut today = data.clone();
                    apply_volume(&mut today, &fmt, vol);
                    for eq in [None, Some(&mut idle)] {
                        let mut step = data.clone();
                        scale_chunk(eq, &mut step, &fmt, vol);
                        assert!(step == today, "{format:?} at {vol}");
                    }
                }
            }
        }

        #[test]
        fn writer_step_equalizes_in_the_layout_of_today() {
            let steps = |name: &str, size, vol| {
                let mut data = noise(name, 9_600);
                let mut eq = EqProcessor::new(slot(1000.0, -6.0), true);
                scale_chunk(Some(&mut eq), &mut data, &pcm((name, size), 2), vol);
                ints(name, &data)
            };
            for vol in [1.0, 0.3] {
                let wide = steps("S32LE", 4, vol);
                let mut plain = noise("S32LE", 9_600);
                apply_volume(&mut plain, &pcm(("S32LE", 4), 2), vol);
                assert_ne!(wide, ints("S32LE", &plain));
                for (name, size) in [("S24LE", 3), ("S24_32LE", 4)] {
                    // Off by one from rounding, and by the low byte the input doesn't have.
                    for (a, b) in steps(name, size, vol).iter().zip(&wide) {
                        assert!((a - (b >> 8)).abs() <= 2, "{name}: {a} and {}", b >> 8);
                    }
                }
            }
        }

        #[test]
        fn only_the_first_two_channels_are_equalized() {
            let fmt = pcm(("S32LE", 4), 4);
            let mut data = noise("S32LE", 9_600);
            let mut today = data.clone();
            apply_volume(&mut today, &fmt, 0.3);
            let mut eq = EqProcessor::new(slot(1000.0, -6.0), true);
            scale_chunk(Some(&mut eq), &mut data, &fmt, 0.3);
            let mut equalized = false;
            for (a, b) in data.chunks_exact(16).zip(today.chunks_exact(16)) {
                assert_eq!(a[8..], b[8..]);
                equalized |= a[..8] != b[..8];
            }
            assert!(equalized);
        }

        #[test]
        fn writer_step_resets_on_a_new_generation() {
            let fmt = pcm(("S32LE", 4), 2);
            let mut eq = Some((EqProcessor::new(slot(40.0, 10.0), true), u64::MAX));
            let mut play = |generation, data| {
                let mut chunk = AudioChunk {
                    data,
                    format: fmt.clone(),
                    generation,
                };
                scale_next(&mut eq, &mut chunk, &fmt, 1.0);
                chunk.data.iter().any(|b| *b != 0)
            };
            let silence = || vec![0; 3840];
            assert!(play(7, noise("S32LE", 9_600)));
            assert!(play(7, silence()), "the filter still rings");
            assert!(!play(8, silence()), "a new generation starts from silence");
        }

        #[test]
        fn the_worker_is_told_when_a_writer_ends() {
            let (tx, rx) = mpsc::channel();
            let report = SilenceReport {
                worker: tx,
                generation: u64::MAX.into(),
            };
            let told = || match rx.try_recv() {
                Ok(AudioCommand::WriterSilent { generation }) => Some(generation),
                _ => None,
            };
            report.generation.set(4);
            assert_eq!(told(), None);
            report.send();
            assert_eq!(told(), Some(4));
            report.generation.set(5);
            drop(report);
            assert_eq!(told(), Some(5));
        }
    }
}
