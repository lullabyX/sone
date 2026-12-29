use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};
use serde_json::{json, Value};

use super::client::{CastConnection, CastError, CastEvent};
use super::discovery::CastDeviceInfo;
use super::protocol::{
    sone_receiver_app_id, DEFAULT_MEDIA_RECEIVER, NS_MEDIA, NS_RECEIVER, RECEIVER_ID,
};
use super::rules::{
    album_metadata, track_metadata, ReceiverKind, StreamFormat, StreamTimeline, TrackMeta,
};
use super::stream_host::{self, HostWalk, StreamHosts};
use super::stream_server::{local_addr_for, StreamServer};
use super::tap::{CastTap, TapEvent};

pub const REACH_TIMEOUT: Duration = Duration::from_secs(12);
/// No other stream host is tried once a stream's first LOAD is this old.
const WALK_LIMIT: Duration = Duration::from_secs(30);
const GRACE: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(25);
const STATUS_POLL: Duration = Duration::from_secs(1);
/// Device volume reports this soon after SONE set the volume are echoes.
const VOLUME_SETTLE: Duration = Duration::from_secs(1);
/// A device that drops the stream again this soon after a restart has failed.
const RECOVERY_WINDOW: Duration = Duration::from_secs(30);
/// A device position this far from where playing explains it is a seek made on the device.
const DEVICE_SEEK_JUMP: f64 = 3.0;
/// Only boundaries use the rate, and a stream of unknown format has none.
const FALLBACK_RATE: u32 = 44_100;

pub trait Emitter: Send + Sync {
    fn emit(&self, event: &str, payload: Value);
}

impl Emitter for tauri::AppHandle {
    fn emit(&self, event: &str, payload: Value) {
        if let Err(e) = tauri::Emitter::emit(self, event, payload) {
            log::warn!("[cast] emitting {event} failed: {e}");
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct SessionTiming {
    request: Duration,
    launch: Duration,
    reach: Duration,
    poll: Duration,
    volume_settle: Duration,
    recovery: Duration,
    /// How long a LOAD answered without a media session may wait for one.
    adopt: Duration,
    walk: Duration,
    /// Once a host went silent, how long after the first LOAD other hosts may be tried.
    quiet: Duration,
    /// The least time a host tried after a refusal has to answer.
    grace: Duration,
}

impl Default for SessionTiming {
    fn default() -> Self {
        SessionTiming {
            request: REQUEST_TIMEOUT,
            launch: LAUNCH_TIMEOUT,
            reach: REACH_TIMEOUT,
            poll: STATUS_POLL,
            volume_settle: VOLUME_SETTLE,
            recovery: RECOVERY_WINDOW,
            adopt: REQUEST_TIMEOUT,
            walk: WALK_LIMIT,
            quiet: REACH_TIMEOUT,
            grace: GRACE,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure {
    Unreachable,
    TakenOver,
    Closed,
    DeviceError,
    Lost,
}

impl Failure {
    fn kind(self) -> &'static str {
        match self {
            Failure::Unreachable => "unreachable",
            Failure::TakenOver => "taken_over",
            Failure::Closed => "closed",
            Failure::DeviceError => "device_error",
            Failure::Lost => "lost",
        }
    }

    /// Our receiver app still runs on the device and should be stopped.
    fn leaves_app_running(self) -> bool {
        matches!(self, Failure::Unreachable | Failure::DeviceError)
    }

    /// The stream failed, not the session: the music goes on on this computer.
    fn goes_on_here(self) -> bool {
        matches!(self, Failure::Unreachable | Failure::DeviceError)
    }
}

enum Control {
    Pause,
    Play,
    Wake,
}

/// Times SONE asks again for a volume the device left out of its status.
const VOLUME_ASKS: u8 = 3;

/// The device's volume as SONE knows it, and the newest level not yet sent.
#[derive(Default)]
struct DeviceVolume {
    level: Option<f64>,
    /// The step the device's own volume buttons take.
    step: Option<f64>,
    /// The device's volume can't be changed.
    fixed: bool,
    set_at: Option<Instant>,
    unsent: Option<f64>,
}

impl DeviceVolume {
    fn from_status(volume: &Value) -> DeviceVolume {
        DeviceVolume {
            level: volume["level"].as_f64(),
            step: volume["stepInterval"]
                .as_f64()
                .filter(|step| *step > 0.0 && *step <= 0.5)
                .map(|step| (step * 1e6).round() / 1e6),
            fixed: volume["controlType"] == "fixed",
            ..DeviceVolume::default()
        }
    }

    fn event(&self) -> Value {
        json!({ "level": self.level, "step": self.step, "fixed": self.fixed })
    }
}

struct RunningApp {
    session_id: String,
    transport_id: String,
}

/// The stream loaded on the device and what it has reported about it.
#[derive(Default)]
struct Media {
    session_id: Option<u64>,
    generation: u64,
    loaded: bool,
    rate: u32,
    timeline: Option<StreamTimeline>,
    /// Boundaries the device has not reached yet, with their `track-advanced` payloads.
    pending: VecDeque<(u64, Value)>,
    passed: usize,
    end_sample: Option<u64>,
    track_id: Option<u64>,
    /// The URL the device was told to load, and its host.
    content_id: Option<String>,
    host: Option<String>,
    /// The last position the device reported, in stream seconds.
    device_secs: f64,
    /// The device has reported playing or paused: its position is its own.
    started: bool,
    /// A position the device reported in answer to a request, and when that
    /// request went out: the device read it no earlier than then.
    anchor: Option<(f64, Instant)>,
    status_at: Option<Instant>,
    player_state: String,
    idle: bool,
    finished: bool,
    /// The device stopped playing this stream before its end, or seeked
    /// away from it: it has been asked to restart.
    dropped: bool,
}

impl Media {
    fn new_stream(
        generation: u64,
        format: Option<StreamFormat>,
        start_secs: f64,
        track_id: Option<u64>,
    ) -> Media {
        let rate = format.map_or(FALLBACK_RATE, |f| f.sample_rate);
        Media {
            generation,
            loaded: true,
            rate,
            timeline: Some(StreamTimeline::new(rate, start_secs)),
            track_id,
            ..Media::default()
        }
    }

    /// Stream seconds the device is at now, never past a boundary it has not
    /// reported reaching or the end of the stream.
    fn device_now(&self) -> f64 {
        let mut secs = self.device_secs;
        if self.player_state == "PLAYING" {
            if let Some(at) = self.status_at {
                secs += at.elapsed().as_secs_f64();
            }
        }
        if let Some(limit) = self.pending.front().map(|(s, _)| *s).or(self.end_sample) {
            secs = secs.min(limit.saturating_sub(1) as f64 / f64::from(self.rate));
        }
        secs
    }

    fn position(&self) -> f64 {
        self.timeline
            .as_ref()
            .map_or(0.0, |timeline| timeline.locate(self.device_now()).1)
    }

    fn reached(&mut self) -> Vec<Value> {
        let index = self
            .timeline
            .as_ref()
            .map_or(0, |timeline| timeline.locate(self.device_secs).0);
        let mut out = Vec::new();
        while self.passed < index {
            let Some((_, payload)) = self.pending.pop_front() else {
                break;
            };
            self.passed += 1;
            out.push(payload);
        }
        out
    }

    fn reach_all(&mut self) -> Vec<Value> {
        self.passed += self.pending.len();
        self.pending.drain(..).map(|(_, payload)| payload).collect()
    }

    /// The device reports `secs` after a jump that playing can't explain.
    /// Measured from an answered request, so a status delayed on the way, or
    /// handled late, is never taken for a seek.
    fn jumped_to(&self, secs: f64) -> bool {
        let Some((anchor_secs, asked_at)) = self.anchor.filter(|_| self.started) else {
            return false;
        };
        secs < anchor_secs - DEVICE_SEEK_JUMP
            || secs > anchor_secs + asked_at.elapsed().as_secs_f64() + DEVICE_SEEK_JUMP
    }

    /// Where in the current track to restart. Back in an earlier track of the
    /// stream, the current one starts over: only it can be restarted.
    fn restart_point(&self) -> f64 {
        match self.timeline.as_ref() {
            Some(timeline) => match timeline.locate(self.device_now()) {
                (index, _) if index < self.passed => 0.0,
                (_, at) => at,
            },
            None => 0.0,
        }
    }

    /// The stream is loaded again, through `host`: what the device said of
    /// the last LOAD no longer holds.
    fn reload(&mut self, url: String, host: String) {
        self.session_id = None;
        self.content_id = Some(url);
        self.host = Some(host);
        self.player_state.clear();
        self.idle = false;
        self.started = false;
        self.anchor = None;
        self.status_at = None;
        self.device_secs = 0.0;
    }

    fn halt(&mut self) {
        self.device_secs = self.device_now();
        self.status_at = None;
        self.player_state.clear();
        self.idle = true;
    }
}

pub struct CastSession {
    conn: CastConnection,
    device: CastDeviceInfo,
    receiver: ReceiverKind,
    app: RunningApp,
    server: Arc<StreamServer>,
    tap: Arc<CastTap>,
    emitter: Arc<dyn Emitter>,
    meta: Arc<Mutex<HashMap<u64, TrackMeta>>>,
    hosts: Arc<StreamHosts>,
    timing: SessionTiming,
    media: Mutex<Media>,
    controls: Sender<Control>,
    volume: Mutex<DeviceVolume>,
    volume_wake: Condvar,
    stopped: AtomicBool,
    /// The default receiver titles the next stream with its album.
    album_titles: AtomicBool,
}

impl CastSession {
    pub fn start(
        conn: CastConnection,
        device: CastDeviceInfo,
        server: Arc<StreamServer>,
        emitter: Arc<dyn Emitter>,
        meta: Arc<Mutex<HashMap<u64, TrackMeta>>>,
        hosts: Arc<StreamHosts>,
    ) -> Result<Arc<CastSession>, CastError> {
        Self::start_with(
            conn,
            device,
            server,
            emitter,
            meta,
            hosts,
            sone_receiver_app_id(),
            SessionTiming::default(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn start_with(
        conn: CastConnection,
        device: CastDeviceInfo,
        server: Arc<StreamServer>,
        emitter: Arc<dyn Emitter>,
        meta: Arc<Mutex<HashMap<u64, TrackMeta>>>,
        hosts: Arc<StreamHosts>,
        app_id: Option<&str>,
        timing: SessionTiming,
    ) -> Result<Arc<CastSession>, CastError> {
        // The connection itself opened the receiver's virtual connection.
        let (receiver, app) = launch(&conn, app_id, timing.launch)?;
        conn.connect_virtual(&app.transport_id)?;
        let status = conn.request(
            NS_RECEIVER,
            RECEIVER_ID,
            json!({"type": "GET_STATUS"}),
            timing.request,
        )?;
        let volume = DeviceVolume::from_status(&status["status"]["volume"]);
        let cast_events = conn.events();
        // Statuses queued before the GET_STATUS reply describe the launch.
        while cast_events.try_recv().is_ok() {}
        if conn.is_closed() {
            return Err(CastError::Closed);
        }

        let (tap_tx, tap_events) = crossbeam_channel::unbounded();
        let tap = CastTap::new(Arc::clone(&server), device.name.clone(), tap_tx);
        let (controls, control_rx) = crossbeam_channel::unbounded();
        let session = Arc::new(CastSession {
            conn,
            device,
            receiver,
            app,
            server,
            tap,
            emitter,
            meta,
            hosts,
            timing,
            media: Mutex::default(),
            controls,
            volume: Mutex::new(volume),
            volume_wake: Condvar::new(),
            stopped: AtomicBool::new(false),
            album_titles: AtomicBool::new(false),
        });
        let volume_known = {
            let volume = session.volume.lock().unwrap();
            if volume.level.is_some() {
                session.emitter.emit("cast-volume", volume.event());
            }
            volume.level.is_some()
        };
        let monitor = Monitor {
            session: Arc::clone(&session),
            tap_events,
            cast_events,
            controls: control_rx,
            reach_deadline: None,
            next_poll: Instant::now() + timing.poll,
            stale_display: false,
            recovered_at: None,
            adopt_deadline: None,
            held: None,
            wants_playing: false,
            volume_asks: if volume_known { 0 } else { VOLUME_ASKS },
            walk: None,
            walk_due: false,
        };
        let sender = Arc::clone(&session);
        let spawned = std::thread::Builder::new()
            .name("cast-volume".into())
            .spawn(move || sender.send_volumes())
            .and_then(|_| {
                std::thread::Builder::new()
                    .name("cast-session".into())
                    .spawn(move || monitor.run())
            });
        if let Err(e) = spawned {
            session.shut_down();
            return Err(CastError::Io(e.to_string()));
        }
        Ok(session)
    }

    pub fn tap(&self) -> Arc<CastTap> {
        Arc::clone(&self.tap)
    }

    pub fn receiver(&self) -> ReceiverKind {
        self.receiver
    }

    pub fn device(&self) -> &CastDeviceInfo {
        &self.device
    }

    /// Whether the next stream will hold several tracks of one album.
    pub fn set_album_titles(&self, on: bool) {
        self.album_titles.store(on, Ordering::SeqCst);
    }

    pub fn pause(&self) {
        let _ = self.controls.send(Control::Pause);
    }

    pub fn play(&self) {
        let _ = self.controls.send(Control::Play);
    }

    /// Only the newest level waits to be sent: a slider drag is not replayed
    /// on the device step by step.
    pub fn set_volume(&self, level: f32) {
        if level.is_nan() {
            return;
        }
        // Widened as is, 0.4 would go out as 0.4000000059604645.
        let level = (f64::from(level.clamp(0.0, 1.0)) * 1e6).round() / 1e6;
        let mut volume = self.volume.lock().unwrap();
        volume.level = Some(level);
        volume.set_at = Some(Instant::now());
        volume.unsent = Some(level);
        drop(volume);
        self.volume_wake.notify_all();
    }

    fn send_volumes(&self) {
        loop {
            let level = {
                let mut volume = self.volume.lock().unwrap();
                loop {
                    if self.stopped.load(Ordering::SeqCst) {
                        return;
                    }
                    if let Some(level) = volume.unsent.take() {
                        break level;
                    }
                    volume = self.volume_wake.wait(volume).unwrap();
                }
            };
            let set = json!({"type": "SET_VOLUME", "volume": {"level": level}});
            if let Err(e) = self
                .conn
                .request(NS_RECEIVER, RECEIVER_ID, set, self.timing.request)
            {
                log::warn!("[cast] SET_VOLUME failed: {e}");
            }
            self.volume.lock().unwrap().set_at = Some(Instant::now());
        }
    }

    pub fn stop(&self) {
        if self.shut_down() {
            self.stop_app();
            self.conn.close();
        }
    }

    /// For when SONE quits: waits at most `timeout` for the device to take STOP.
    pub fn stop_on_exit(&self, timeout: Duration) {
        if self.shut_down() {
            let stop = self.stop_message();
            if let Err(e) = self.conn.request(NS_RECEIVER, RECEIVER_ID, stop, timeout) {
                log::debug!("[cast] STOP on {} at exit: {e}", self.device.name);
            }
            self.conn.close();
        }
    }

    pub fn position_secs(&self) -> f64 {
        self.media.lock().unwrap().position()
    }

    /// The track the device plays and where it is in it.
    pub fn listener(&self) -> (Option<u64>, f64) {
        let media = self.media.lock().unwrap();
        (media.track_id, media.position())
    }

    pub fn finished(&self) -> bool {
        self.media.lock().unwrap().finished
    }

    /// The device can still read the loaded stream, so it can resume it.
    pub fn stream_open(&self) -> bool {
        if self.stopped.load(Ordering::SeqCst) {
            return false;
        }
        let media = self.media.lock().unwrap();
        media.loaded
            && !media.idle
            && !media.dropped
            && !self.tap.stream_cut()
            && (media.end_sample.is_some()
                || !self.tap.stream_fetched()
                || self.tap.stream_connected())
    }

    /// The track the device will advance to next, from the moment the encoder
    /// crossed into it until the device reached it.
    pub fn pending_boundary_track(&self) -> Option<u64> {
        self.tap.upcoming_track()
    }

    /// The tap still carries the stream the device has loaded.
    fn is_current(&self, media: &Media) -> bool {
        !self.tap.stream_abandoned() && self.tap.stream_generation() == media.generation
    }

    fn shut_down(&self) -> bool {
        if self.stopped.swap(true, Ordering::SeqCst) {
            return false;
        }
        self.tap.close();
        self.media.lock().unwrap().halt();
        let _ = self.controls.send(Control::Wake);
        drop(self.volume.lock().unwrap());
        self.volume_wake.notify_all();
        true
    }

    fn stop_message(&self) -> Value {
        json!({"type": "STOP", "sessionId": self.app.session_id})
    }

    fn stop_app(&self) {
        let stop = self.stop_message();
        if let Err(e) = self
            .conn
            .request(NS_RECEIVER, RECEIVER_ID, stop, self.timing.request)
        {
            log::debug!("[cast] STOP on {}: {e}", self.device.name);
        }
    }

    fn fail(&self, failure: Failure) {
        if !self.shut_down() {
            return;
        }
        log::warn!(
            "[cast] session on {} ended: {}",
            self.device.name,
            failure.kind()
        );
        let mut payload = json!({ "kind": failure.kind() });
        if failure == Failure::Unreachable {
            payload["port"] = self.server.port().into();
        }
        if failure.goes_on_here() {
            let (track_id, position) = self.listener();
            payload["trackId"] = track_id.into();
            payload["positionSecs"] = position.into();
        }
        self.emitter.emit("cast-error", payload);
        if failure.leaves_app_running() {
            self.stop_app();
        }
        self.conn.close();
    }

    /// The device never reached SONE through the host it was given.
    fn forget_host(&self) {
        if let Some(host) = self.media.lock().unwrap().host.clone() {
            self.hosts.forget(&self.device.id, &host);
        }
    }

    fn emit_restart(&self, position_secs: f64) {
        let track_id = self.media.lock().unwrap().track_id;
        self.emitter
            .emit("cast-restart", restart_payload(position_secs, track_id));
    }

    fn current_metadata(&self) -> Option<Value> {
        let track_id = self.media.lock().unwrap().track_id?;
        let meta = self.meta.lock().unwrap().get(&track_id).cloned()?;
        Some(track_metadata(&meta))
    }
}

/// The device paused (`Some(true)`) or resumed (`Some(false)`) without SONE asking.
fn remote_pause(before: &str, now: &str, wants_playing: bool) -> Option<bool> {
    let playing = |state: &str| matches!(state, "PLAYING" | "BUFFERING");
    if wants_playing && playing(before) && now == "PAUSED" {
        Some(true)
    } else if !wants_playing && before == "PAUSED" && playing(now) {
        Some(false)
    } else {
        None
    }
}

/// `cast-restart`: start `track_id` again at `position_secs`. A restart for a
/// track that is no longer current is stale.
pub fn restart_payload(position_secs: f64, track_id: Option<u64>) -> Value {
    json!({ "positionSecs": position_secs, "trackId": track_id })
}

fn launch(
    conn: &CastConnection,
    app_id: Option<&str>,
    timeout: Duration,
) -> Result<(ReceiverKind, RunningApp), CastError> {
    if let Some(app_id) = app_id {
        match launch_app(conn, app_id, timeout) {
            Ok(app) => return Ok((ReceiverKind::Sone, app)),
            Err(CastError::Closed) => return Err(CastError::Closed),
            Err(e) => log::warn!("[cast] SONE receiver did not launch ({e}); using the default"),
        }
    }
    launch_app(conn, DEFAULT_MEDIA_RECEIVER, timeout).map(|app| (ReceiverKind::Default, app))
}

fn launch_app(
    conn: &CastConnection,
    app_id: &str,
    timeout: Duration,
) -> Result<RunningApp, CastError> {
    let reply = conn.request(
        NS_RECEIVER,
        RECEIVER_ID,
        json!({"type": "LAUNCH", "appId": app_id}),
        timeout,
    )?;
    reply["status"]["applications"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|app| app["appId"] == app_id)
        .find_map(|app| {
            Some(RunningApp {
                session_id: app["sessionId"].as_str()?.to_owned(),
                transport_id: app["transportId"].as_str()?.to_owned(),
            })
        })
        .ok_or_else(|| CastError::Protocol(format!("{app_id} is not running after LAUNCH")))
}

/// Backdrop, the ambient screen, is what a receiver shows with no app open.
const BACKDROP_APP: &str = "E8C28D3C";

fn is_idle_screen(app: &Value) -> bool {
    app["isIdleScreen"].as_bool().unwrap_or(false) || app["appId"] == BACKDROP_APP
}

/// The stream being loaded and the hosts left to load it through, until the
/// device asks for it.
struct Walk {
    hosts: HostWalk,
    literal: String,
    local: std::net::IpAddr,
    path: String,
    media: Value,
    until: Instant,
    /// Past this, a host that went silent ends the walk.
    quiet_until: Instant,
    /// The last host refused the stream rather than going silent.
    refused: bool,
}

impl Walk {
    /// Until when the next host may be tried, and has to answer.
    fn end(&self, grace: Duration) -> Instant {
        let quiet = if self.refused {
            self.quiet_until.max(Instant::now() + grace)
        } else {
            self.quiet_until
        };
        self.until.min(quiet)
    }
}

struct Monitor {
    session: Arc<CastSession>,
    tap_events: Receiver<TapEvent>,
    cast_events: Receiver<CastEvent>,
    controls: Receiver<Control>,
    reach_deadline: Option<Instant>,
    next_poll: Instant,
    /// The device shows an earlier track's metadata: it was paused at the advance.
    stale_display: bool,
    /// When a dropped stream was last restarted.
    recovered_at: Option<Instant>,
    /// LOAD was answered without a media session: until when to wait for one.
    adopt_deadline: Option<Instant>,
    /// PAUSE or PLAY asked for before the media session was known.
    held: Option<Value>,
    /// What SONE last asked the device to do: play, or stay paused.
    wants_playing: bool,
    /// Receiver statuses left to ask for while the device's volume is unknown.
    volume_asks: u8,
    walk: Option<Walk>,
    /// The load through the current host ended without a fetch.
    walk_due: bool,
}

impl Monitor {
    fn run(mut self) {
        let tap_events = self.tap_events.clone();
        let cast_events = self.cast_events.clone();
        let controls = self.controls.clone();
        while !self.stopped() {
            let timeout = self.next_wake().saturating_duration_since(Instant::now());
            crossbeam_channel::select! {
                recv(tap_events) -> event => {
                    if let Ok(event) = event {
                        self.on_tap_events(Some(event));
                    }
                }
                recv(cast_events) -> event => {
                    self.drain_tap();
                    if !self.stopped() {
                        self.on_cast(event.unwrap_or(CastEvent::Closed));
                    }
                }
                recv(controls) -> control => {
                    self.drain_tap();
                    if let (Ok(control), false) = (control, self.stopped()) {
                        self.on_control(control);
                    }
                }
                default(timeout) => {}
            }
            if !self.stopped() {
                self.on_tick();
            }
        }
    }

    fn stopped(&self) -> bool {
        self.session.stopped.load(Ordering::SeqCst)
    }

    fn next_wake(&self) -> Instant {
        [self.reach_deadline, self.adopt_deadline]
            .into_iter()
            .flatten()
            .fold(self.next_poll, Instant::min)
    }

    fn drain_tap(&mut self) {
        self.on_tap_events(None);
    }

    /// Handles `first` and every tap event already queued. Events before the
    /// newest stream belong to streams it replaced. Returns whether a new
    /// stream was among them.
    fn on_tap_events(&mut self, first: Option<TapEvent>) -> bool {
        let batch: Vec<TapEvent> = first
            .into_iter()
            .chain(self.tap_events.try_iter())
            .collect();
        let newest = batch
            .iter()
            .rposition(|event| matches!(event, TapEvent::NewStream { .. }));
        for event in batch.into_iter().skip(newest.unwrap_or(0)) {
            if self.stopped() {
                break;
            }
            self.on_tap(event);
        }
        newest.is_some()
    }

    fn on_tap(&mut self, event: TapEvent) {
        match event {
            TapEvent::NewStream {
                path,
                format,
                start_secs,
                track_id,
            } => self.load(&path, format, start_secs, track_id),
            TapEvent::Boundary { sample, payload } => {
                let mut guard = self.session.media.lock().unwrap();
                let media = &mut *guard;
                if let Some(timeline) = media.timeline.as_mut() {
                    timeline.push_boundary(sample);
                    media.pending.push_back((sample, payload));
                }
            }
            TapEvent::Ended { total_samples } => {
                self.session.media.lock().unwrap().end_sample = Some(total_samples);
            }
            TapEvent::Abandoned { generation } => {
                let playing = {
                    let media = self.session.media.lock().unwrap();
                    media.generation == generation
                        && media.session_id.is_some()
                        && !media.idle
                        && media.player_state != "PAUSED"
                };
                if playing {
                    self.wants_playing = false;
                    self.media_request(json!({"type": "PAUSE"}));
                }
            }
            TapEvent::Restart => {
                let position = {
                    let media = self.session.media.lock().unwrap();
                    self.session.is_current(&media).then(|| media.position())
                };
                if let Some(position) = position {
                    self.session.emit_restart(position);
                }
            }
        }
    }

    fn load(
        &mut self,
        path: &str,
        format: Option<StreamFormat>,
        start_secs: f64,
        track_id: Option<u64>,
    ) {
        let session = Arc::clone(&self.session);
        let generation = session.tap.stream_generation();
        *session.media.lock().unwrap() =
            Media::new_stream(generation, format, start_secs, track_id);
        self.stale_display = false;
        self.adopt_deadline = None;
        self.held = None;
        self.wants_playing = true;
        self.walk = None;
        self.walk_due = false;
        let local = match local_addr_for(session.device.host) {
            Ok(local) => local,
            Err(e) => {
                log::warn!(
                    "[cast] no local address towards {}: {e}",
                    session.device.host
                );
                return session.fail(Failure::Unreachable);
            }
        };
        let mut media = json!({
            "contentType": "audio/flac",
            "streamType": "BUFFERED",
        });
        let meta = track_id.and_then(|id| session.meta.lock().unwrap().get(&id).cloned());
        if let Some(meta) = meta {
            media["metadata"] = if session.album_titles.load(Ordering::SeqCst) {
                album_metadata(&meta)
            } else {
                track_metadata(&meta)
            };
        }
        self.walk = Some(Walk {
            hosts: session.hosts.walk(&session.device.id, local),
            literal: stream_host::literal(local),
            local,
            path: path.to_owned(),
            media,
            until: Instant::now() + session.timing.walk,
            quiet_until: Instant::now() + session.timing.quiet,
            refused: false,
        });
        self.next_host();
    }

    /// Loads the stream through the next host, or gives up when none is left.
    fn next_host(&mut self) {
        let grace = self.session.timing.grace;
        let Some(walk) = self.walk.as_mut() else {
            return self.session.fail(Failure::Unreachable);
        };
        let end = walk.end(grace);
        let in_time = || Instant::now() < end;
        let host = if in_time() {
            walk.hosts.next_until(end)
        } else {
            None
        };
        match host.filter(|_| in_time()) {
            Some(host) => self.load_through(host),
            None => {
                self.walk = None;
                self.session.fail(Failure::Unreachable);
            }
        }
    }

    fn load_through(&mut self, host: String) {
        let session = Arc::clone(&self.session);
        let Some(walk) = self.walk.as_ref() else {
            return;
        };
        let literal = host == walk.literal;
        if !literal {
            log::info!("[cast] LOAD on {} through {host}", session.device.name);
        }
        let url = format!("http://{host}:{}{}", session.server.port(), walk.path);
        let mut media = walk.media.clone();
        media["contentId"] = url.clone().into();
        let local = walk.local;
        let left = walk
            .end(session.timing.grace)
            .saturating_duration_since(Instant::now());
        session.media.lock().unwrap().reload(url, host.clone());
        self.adopt_deadline = None;
        let load = json!({"type": "LOAD", "autoplay": true, "currentTime": 0, "media": media});
        self.reach_deadline = Some(Instant::now() + session.timing.reach.min(left));
        let asked_at = Instant::now();
        let (request_id, answer) = session.conn.request_in_order(
            NS_MEDIA,
            &session.app.transport_id,
            load,
            session.timing.request.min(left),
        );
        match answer {
            Ok(reply) => {
                if !literal {
                    session.hosts.remember(&session.device.id, local, &host);
                }
                // Statuses sent before the answer are about the LOAD it replaced.
                while let Ok(event) = self.cast_events.try_recv() {
                    if matches!(event, CastEvent::Answered(id) if id == request_id) {
                        break;
                    }
                    self.on_cast(event);
                    if self.stopped() {
                        return;
                    }
                }
                let id = reply["status"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|entry| entry["mediaSessionId"].as_u64())
                    .max();
                session.media.lock().unwrap().session_id = id;
                if id.is_none() {
                    // Some receivers name the session only in a later status.
                    self.adopt_deadline = Some(Instant::now() + session.timing.adopt);
                }
                self.next_poll = Instant::now() + session.timing.poll;
                self.on_media_status(&reply, Some(asked_at));
            }
            Err(CastError::Closed) => {}
            Err(_) if self.superseded() => {}
            Err(e) if session.tap.stream_requested() => {
                log::warn!("[cast] LOAD on {} failed: {e}", session.device.name);
                session.fail(Failure::DeviceError);
            }
            Err(e) => self.move_on(&e.to_string(), matches!(e, CastError::Timeout)),
        }
    }

    /// The device is still to ask for the stream it is loading.
    fn walking(&self) -> bool {
        self.walk.is_some() && !self.session.tap.stream_requested() && !self.superseded()
    }

    /// However it said so, the device would not fetch the stream through this
    /// host: the next one is tried.
    fn move_on(&mut self, why: &str, silent: bool) {
        let host = {
            let mut media = self.session.media.lock().unwrap();
            // Anything more it says of this LOAD is ignored.
            media.session_id = None;
            media.host.clone().unwrap_or_default()
        };
        log::info!(
            "[cast] {} did not fetch the stream through {host} ({why})",
            self.session.device.name
        );
        self.session.forget_host();
        if let Some(walk) = self.walk.as_mut() {
            walk.refused = !silent;
        }
        self.reach_deadline = None;
        self.adopt_deadline = None;
        self.walk_due = true;
    }

    fn superseded(&self) -> bool {
        let media = self.session.media.lock().unwrap();
        !self.session.is_current(&media)
    }

    fn on_tick(&mut self) {
        self.drain_tap();
        if self.stopped() {
            return;
        }
        let now = Instant::now();
        if let Some(deadline) = self.reach_deadline {
            if self.session.tap.stream_requested() {
                self.reach_deadline = None;
                self.walk = None;
            } else if self.superseded() {
                self.reach_deadline = None;
            } else if now >= deadline {
                self.move_on("not asked for in time", true);
            }
        }
        if self.adopt_deadline.is_some_and(|deadline| now >= deadline) {
            if self.walking() {
                self.move_on("no media session named", true);
            } else {
                log::warn!(
                    "[cast] {} never named a media session for the stream",
                    self.session.device.name
                );
                return self.session.fail(Failure::DeviceError);
            }
        }
        while self.walk_due && !self.stopped() {
            self.walk_due = false;
            self.next_host();
        }
        if self.stopped() {
            return;
        }
        if self.cut_while_playing() {
            if self.session.tap.stream_range_refused() {
                // It asked for another part: it seeked, and its status says where.
                self.media_request(json!({"type": "GET_STATUS"}));
                if self.stopped() {
                    return;
                }
            }
            if let Some(position) = self.take_cut() {
                return self.recover(position);
            }
        }
        if now >= self.next_poll {
            self.next_poll = now + self.session.timing.poll;
            if self.volume_asks > 0 {
                self.ask_for_volume();
                if self.stopped() {
                    return;
                }
            }
            let polling = {
                let media = self.session.media.lock().unwrap();
                media.session_id.is_some() && !media.idle
            };
            if polling {
                self.media_request(json!({"type": "GET_STATUS"}));
            } else if self.adopt_deadline.is_some() {
                self.status_of_all_media();
            }
        }
    }

    /// The device stopped reading the current stream while playing it.
    fn cut_while_playing(&self) -> bool {
        let media = self.session.media.lock().unwrap();
        let playing = matches!(media.player_state.as_str(), "PLAYING" | "BUFFERING");
        playing
            && !media.dropped
            && self.session.is_current(&media)
            && self.session.tap.stream_cut()
    }

    /// Marks a cut stream as dropped: the position to restart at, unless a
    /// seek already restarted it.
    fn take_cut(&self) -> Option<f64> {
        let mut media = self.session.media.lock().unwrap();
        if media.dropped || !self.session.is_current(&media) {
            return None;
        }
        media.dropped = true;
        Some(media.position())
    }

    /// The device dropped the stream before SONE ended it: restart it once
    /// where the listener was. Dropped again soon after, the device has failed.
    fn recover(&mut self, position: f64) {
        let window = self.session.timing.recovery;
        if self.recovered_at.is_some_and(|at| at.elapsed() < window) {
            log::warn!(
                "[cast] {} dropped the restarted stream",
                self.session.device.name
            );
            return self.session.fail(Failure::DeviceError);
        }
        log::warn!(
            "[cast] {} dropped the stream; restarting at {position:.1}s",
            self.session.device.name
        );
        self.recovered_at = Some(Instant::now());
        self.session.emit_restart(position);
    }

    fn on_control(&mut self, control: Control) {
        match control {
            Control::Pause => {
                self.wants_playing = false;
                self.media_request(json!({"type": "PAUSE"}));
            }
            Control::Play => {
                self.wants_playing = true;
                let mut play = json!({"type": "PLAY"});
                if self.stale_display {
                    self.stale_display = false;
                    if let Some(metadata) = self.session.current_metadata() {
                        play["customData"] = json!({ "metadata": metadata });
                    }
                }
                self.media_request(play);
            }
            Control::Wake => {}
        }
    }

    /// Sends a media command for the loaded stream and handles its status reply.
    fn media_request(&mut self, mut payload: Value) {
        let Some(id) = self.session.media.lock().unwrap().session_id else {
            if self.adopt_deadline.is_some() && payload["type"] != "GET_STATUS" {
                self.held = Some(payload);
            }
            return;
        };
        payload["mediaSessionId"] = id.into();
        let session = Arc::clone(&self.session);
        let asked_at = Instant::now();
        match session.conn.request(
            NS_MEDIA,
            &session.app.transport_id,
            payload,
            session.timing.request,
        ) {
            Ok(reply) => self.on_reply(&reply, asked_at),
            Err(CastError::Closed) => {}
            Err(e @ CastError::Refused(_)) => {
                log::warn!("[cast] media request refused: {e}");
                self.recheck_receiver();
            }
            Err(e) => log::warn!("[cast] media request failed: {e}"),
        }
    }

    /// Every media session on the app, for one the LOAD reply did not name.
    fn status_of_all_media(&mut self) {
        let session = Arc::clone(&self.session);
        let asked_at = Instant::now();
        match session.conn.request(
            NS_MEDIA,
            &session.app.transport_id,
            json!({"type": "GET_STATUS"}),
            session.timing.request,
        ) {
            Ok(reply) => self.on_reply(&reply, asked_at),
            Err(CastError::Closed) => {}
            Err(e) => log::warn!("[cast] media status request failed: {e}"),
        }
    }

    /// The device left its volume out: ask again, then treat it as fixed.
    fn ask_for_volume(&mut self) {
        if self.session.volume.lock().unwrap().level.is_some() {
            self.volume_asks = 0;
            return;
        }
        self.volume_asks -= 1;
        self.recheck_receiver();
        let volume = self.session.volume.lock().unwrap();
        if self.volume_asks == 0 && volume.level.is_none() {
            log::info!("[cast] {} reports no volume", self.session.device.name);
            let fixed = DeviceVolume {
                fixed: true,
                ..DeviceVolume::default()
            };
            drop(volume);
            self.session.emitter.emit("cast-volume", fixed.event());
        }
    }

    /// The media went away unexplained: whether SONE's app is still running.
    fn recheck_receiver(&mut self) {
        let session = Arc::clone(&self.session);
        match session.conn.request(
            NS_RECEIVER,
            RECEIVER_ID,
            json!({"type": "GET_STATUS"}),
            session.timing.request,
        ) {
            Ok(reply) => self.on_receiver_status(&reply["status"]),
            Err(CastError::Closed) => {}
            Err(e) => log::warn!("[cast] receiver status request failed: {e}"),
        }
    }

    fn on_cast(&mut self, event: CastEvent) {
        match event {
            CastEvent::Closed => self.session.fail(Failure::Lost),
            CastEvent::MediaStatus(payload) => self.on_media_status(&payload, None),
            CastEvent::ReceiverStatus(payload) => self.on_receiver_status(&payload["status"]),
            CastEvent::ConnectionClosed(source) if source == self.session.app.transport_id => {
                // Another app may have replaced ours: the receiver says which.
                self.recheck_receiver();
                self.session.fail(Failure::Closed);
            }
            CastEvent::ConnectionClosed(source) => {
                log::debug!("[cast] {source} closed its connection");
            }
            CastEvent::Answered(_) => {}
        }
    }

    fn on_receiver_status(&mut self, status: &Value) {
        let apps: &[Value] = status["applications"].as_array().map_or(&[], Vec::as_slice);
        let ours = apps
            .iter()
            .any(|app| app["transportId"] == self.session.app.transport_id.as_str());
        if !ours {
            let other_app = apps.iter().any(|app| !is_idle_screen(app));
            return self.session.fail(if other_app {
                Failure::TakenOver
            } else {
                Failure::Closed
            });
        }
        let report = DeviceVolume::from_status(&status["volume"]);
        let Some(level) = report.level else {
            return;
        };
        let mut volume = self.session.volume.lock().unwrap();
        let settling = volume
            .set_at
            .is_some_and(|at| at.elapsed() < self.session.timing.volume_settle);
        let level_changed = !settling
            && volume
                .level
                .is_none_or(|known| (known - level).abs() > 1e-3);
        let control_changed = volume.step != report.step || volume.fixed != report.fixed;
        if level_changed {
            volume.level = Some(level);
        }
        volume.step = report.step;
        volume.fixed = report.fixed;
        if level_changed || control_changed {
            let event = volume.event();
            drop(volume);
            self.session.emitter.emit("cast-volume", event);
        }
    }

    /// A media status answering a request sent at `asked_at`. Statuses the
    /// device sent before it are already queued: they are handled first.
    fn on_reply(&mut self, payload: &Value, asked_at: Instant) {
        while let Ok(event) = self.cast_events.try_recv() {
            if self.stopped() {
                return;
            }
            self.on_cast(event);
        }
        if !self.stopped() {
            self.on_media_status(payload, Some(asked_at));
        }
    }

    fn on_media_status(&mut self, payload: &Value, asked_at: Option<Instant>) {
        let Some(entries) = payload["status"].as_array() else {
            return;
        };
        if entries.is_empty() {
            let vanished = {
                let media = self.session.media.lock().unwrap();
                media.session_id.is_some() && !media.idle
            };
            if vanished {
                self.recheck_receiver();
            }
            return;
        }
        for entry in entries {
            if self.stopped() {
                return;
            }
            self.on_media_entry(entry, asked_at);
        }
        if self.adopt_deadline.is_none() {
            if let Some(held) = self.held.take() {
                self.media_request(held);
            }
        }
    }

    fn on_media_entry(&mut self, entry: &Value, asked_at: Option<Instant>) {
        let Some(id) = entry["mediaSessionId"].as_u64() else {
            return;
        };
        let session = Arc::clone(&self.session);
        let mut media = session.media.lock().unwrap();
        match media.session_id {
            Some(ours) if id == ours => {}
            Some(ours) if id > ours => {
                drop(media);
                return session.fail(Failure::TakenOver);
            }
            None if self.adopt_deadline.is_some()
                && media.content_id.is_some()
                && entry["media"]["contentId"].as_str() == media.content_id.as_deref() =>
            {
                media.session_id = Some(id);
                self.adopt_deadline = None;
            }
            _ => return,
        }
        let current = session.is_current(&media);
        if current
            && entry["playerState"] == "IDLE"
            && self.walk.is_some()
            && !session.tap.stream_requested()
        {
            let ended = entry["idleReason"].as_str().filter(|reason| {
                !reason.is_empty() && !matches!(*reason, "CANCELLED" | "INTERRUPTED")
            });
            if let Some(reason) = ended {
                drop(media);
                return self.move_on(&format!("idle, {reason}"), false);
            }
        }
        let mut seeked = false;
        if entry["playerState"] == "IDLE" {
            // Where it stopped, from its last report while playing.
            media.device_secs = media.device_now();
            media.status_at = None;
        } else if let Some(secs) = entry["currentTime"].as_f64() {
            seeked = media.jumped_to(secs);
            if !media.started && matches!(entry["playerState"].as_str(), Some("PLAYING" | "PAUSED"))
            {
                media.started = true;
                media.anchor = None;
            }
            if let Some(asked_at) = asked_at {
                media.anchor = Some((secs, asked_at));
            }
            media.device_secs = secs;
            media.status_at = Some(Instant::now());
            if current {
                session.tap.set_device_secs(secs);
            }
        }
        let before = std::mem::take(&mut media.player_state);
        media.player_state = entry["playerState"]
            .as_str()
            .map_or(before.clone(), str::to_owned);
        let remote = if current && !media.idle {
            remote_pause(&before, &media.player_state, self.wants_playing)
        } else {
            None
        };
        let mut advances = if current { media.reached() } else { Vec::new() };
        // The stream can't serve another part: it restarts where the device went.
        let device_seek = current && !media.dropped && seeked;
        if device_seek {
            media.dropped = true;
        }
        let idle_reason =
            (media.player_state == "IDLE").then(|| entry["idleReason"].as_str().unwrap_or(""));
        let mut finished = false;
        let mut dropped_at = None;
        match idle_reason {
            Some("CANCELLED") => {
                drop(media);
                // Stopped from elsewhere, or the player closed: the receiver
                // says whether another app took over.
                self.recheck_receiver();
                return session.fail(Failure::Closed);
            }
            Some("INTERRUPTED") => {
                drop(media);
                return session.fail(Failure::TakenOver);
            }
            // A part it asked for was refused: like a dropped stream, restart
            // once in a while, then give up.
            Some("ERROR") if current && !media.dropped && session.tap.stream_range_refused() => {
                media.dropped = true;
                dropped_at = Some(media.position());
            }
            Some("ERROR") if current && !media.dropped => {
                drop(media);
                log::warn!(
                    "[cast] {} reported an error playing the stream",
                    session.device.name
                );
                return session.fail(Failure::DeviceError);
            }
            Some("FINISHED")
                if current && media.end_sample.is_some() && !session.tap.stream_cut() =>
            {
                advances.extend(media.reach_all());
                media.finished = true;
                finished = true;
            }
            Some("FINISHED") if current && !media.dropped => {
                media.dropped = true;
                dropped_at = Some(media.position());
            }
            _ => {}
        }
        // Idle with no reason is a LOAD still loading.
        if idle_reason.is_some_and(|reason| !reason.is_empty()) {
            media.idle = true;
        }
        if let Some(track_id) = advances.last().and_then(|p| p["trackId"].as_u64()) {
            media.track_id = Some(track_id);
        }
        if !advances.is_empty() {
            session
                .tap
                .advances_reached(media.generation, advances.len());
        }
        let paused = media.player_state == "PAUSED";
        let seek_to = device_seek.then(|| (media.restart_point(), media.track_id));
        drop(media);

        for payload in &advances {
            session.emitter.emit("track-advanced", payload.clone());
        }
        if let Some(paused) = remote {
            self.wants_playing = !paused;
            session
                .emitter
                .emit("cast-paused", json!({ "paused": paused }));
        }
        if let Some((position, track_id)) = seek_to {
            log::info!(
                "[cast] {} seeked to {position:.1}s; restarting there",
                session.device.name
            );
            session
                .emitter
                .emit("cast-restart", restart_payload(position, track_id));
        } else if finished {
            session.emitter.emit("track-finished", Value::Null);
        } else if let Some(position) = dropped_at {
            self.recover(position);
        } else if !advances.is_empty() {
            self.show_current_track(paused);
        }
    }

    /// Puts the playing track's metadata on the SONE receiver's screen. A PLAY
    /// would resume a paused device, so that waits for the next `play()`.
    fn show_current_track(&mut self, paused: bool) {
        if self.session.receiver != ReceiverKind::Sone {
            return;
        }
        if paused {
            self.stale_display = true;
            return;
        }
        self.stale_display = false;
        if let Some(metadata) = self.session.current_metadata() {
            self.media_request(json!({"type": "PLAY", "customData": {"metadata": metadata}}));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cast::client::Timing;
    use crate::cast::protocol::{CastMessage, NS_CONNECTION};
    use crate::cast::stream_host::fake::FakeResolver;
    use crate::cast::tap::StreamStart;
    use crate::cast::test_util::{fake_device, payload_of, reply, FakeDevice};
    use std::net::{IpAddr, Ipv4Addr};
    use std::os::unix::net::UnixStream;

    const WAIT: Duration = Duration::from_secs(5);
    const SONE_APP: &str = "50NE0001";
    const TRANSPORT: &str = "transport-1";

    struct DeviceState {
        refuse: Vec<String>,
        volume: f64,
        /// SET_VOLUME requests left unanswered, while `hold_volume` is set.
        hold_volume: bool,
        held: Vec<Value>,
        app: Option<String>,
        media: Option<Value>,
        media_sessions: u64,
        refuse_load: bool,
        /// Stream hosts whose LOAD is refused, as WebView receivers refuse an IP literal.
        refused_hosts: Vec<String>,
        /// LOAD is answered with an empty status; the session id comes later.
        load_without_id: bool,
        /// PAUSE and PLAY are refused, as once the app has gone.
        refuse_media: bool,
        /// LOAD is left unanswered; the test answers it.
        hold_load: bool,
        /// The receiver STOP is left unanswered.
        hold_stop: bool,
        control_type: &'static str,
        step: Option<f64>,
        /// GET_STATUS replies left that carry no volume.
        no_volume_replies: u32,
        /// Media GET_STATUS requests left unanswered: their request ids.
        hold_status: bool,
        held_status: Vec<Value>,
        /// PAUSE and PLAY replies come after a status the device sent earlier.
        stale_before_reply: Option<Value>,
        /// How a LOAD through each of these stream hosts fails, without a fetch.
        failing_hosts: Vec<(String, HostFailure)>,
        /// LOAD is answered twice, as AirScreen does: idle while loading, then playing.
        answer_loading_first: bool,
    }

    #[derive(Clone, Copy, Debug)]
    enum HostFailure {
        /// Answered with this error reply.
        Refused(&'static str),
        /// LOAD_FAILED, then an ERROR status for a media session it reuses.
        RefusedThenError,
        /// As AirScreen does: an idle status answering the LOAD, then
        /// LOAD_FAILED for the same request, then an ERROR status.
        AnsweredThenRefused,
        /// Answered as loading, then idle for this reason.
        Idle(&'static str),
        /// Never answered.
        Silent,
        /// Answered without a media session, and none comes later.
        NoSession,
    }

    impl DeviceState {
        fn receiver_status(&self, request_id: &Value) -> Value {
            let applications: Vec<Value> = self
                .app
                .iter()
                .map(|app_id| {
                    json!({
                        "appId": app_id,
                        "sessionId": "session-1",
                        // "OTHER" stands for another sender's app.
                        "transportId": if app_id == "OTHER" { "t-other" } else { TRANSPORT },
                    })
                })
                .collect();
            let mut volume = json!({"level": self.volume, "muted": false});
            if !self.control_type.is_empty() {
                volume["controlType"] = self.control_type.into();
            }
            if let Some(step) = self.step {
                volume["stepInterval"] = step.into();
            }
            json!({
                "type": "RECEIVER_STATUS",
                "requestId": request_id,
                "status": {
                    "volume": volume,
                    "applications": applications,
                },
            })
        }

        fn failing(&self, load: &Value) -> Option<HostFailure> {
            let host = host_of(load);
            self.failing_hosts
                .iter()
                .find(|(failing, _)| *failing == host)
                .map(|(_, failure)| *failure)
        }

        fn fail_load(
            &mut self,
            msg: &CastMessage,
            load: &Value,
            failure: HostFailure,
        ) -> Vec<CastMessage> {
            let id = &load["requestId"];
            // These receivers reuse the media session id of a failed LOAD.
            let media_session = self.media_sessions + 1;
            let status = |request_id: Value, entry: Value| {
                reply(
                    msg,
                    json!({"type": "MEDIA_STATUS", "requestId": request_id, "status": [entry]}),
                )
            };
            let refused = reply(msg, json!({"type": "LOAD_FAILED", "requestId": id}));
            let loading = |state: &str| {
                json!({
                    "mediaSessionId": media_session,
                    "playerState": state,
                    "currentTime": 0.0,
                    "media": {"contentId": load["media"]["contentId"]},
                })
            };
            match failure {
                HostFailure::Refused(kind) => {
                    vec![reply(msg, json!({"type": kind, "requestId": id}))]
                }
                HostFailure::RefusedThenError => {
                    vec![refused, status(json!(0), idle(media_session, "ERROR"))]
                }
                HostFailure::AnsweredThenRefused => vec![
                    status(id.clone(), loading("IDLE")),
                    refused,
                    status(json!(0), idle(media_session, "ERROR")),
                ],
                HostFailure::Idle(reason) => vec![
                    status(id.clone(), loading("BUFFERING")),
                    status(json!(0), idle(media_session, reason)),
                ],
                HostFailure::Silent => vec![],
                HostFailure::NoSession => vec![reply(
                    msg,
                    json!({"type": "MEDIA_STATUS", "requestId": id, "status": []}),
                )],
            }
        }

        fn media_status(&self, request_id: &Value) -> Value {
            json!({
                "type": "MEDIA_STATUS",
                "requestId": request_id,
                "status": self.media.iter().collect::<Vec<_>>(),
            })
        }
    }

    fn script(
        device: Arc<Mutex<DeviceState>>,
    ) -> impl FnMut(&CastMessage) -> Vec<CastMessage> + Send + 'static {
        move |msg| {
            let p = payload_of(msg);
            let id = &p["requestId"];
            let mut d = device.lock().unwrap();
            let answer = match (msg.namespace.as_str(), p["type"].as_str().unwrap_or("")) {
                (NS_RECEIVER, "LAUNCH") => {
                    let app_id = p["appId"].as_str().unwrap().to_owned();
                    if d.refuse.contains(&app_id) {
                        json!({"type": "LAUNCH_ERROR", "requestId": id})
                    } else {
                        d.app = Some(app_id);
                        d.receiver_status(id)
                    }
                }
                (NS_RECEIVER, "GET_STATUS") if d.no_volume_replies > 0 => {
                    d.no_volume_replies -= 1;
                    let mut status = d.receiver_status(id);
                    status["status"].as_object_mut().unwrap().remove("volume");
                    status
                }
                (NS_RECEIVER, "GET_STATUS") => d.receiver_status(id),
                (NS_RECEIVER, "SET_VOLUME") => {
                    d.volume = p["volume"]["level"].as_f64().unwrap();
                    if d.hold_volume {
                        d.held.push(id.clone());
                        return vec![];
                    }
                    d.receiver_status(id)
                }
                (NS_RECEIVER, "STOP") if d.hold_stop => return vec![],
                (NS_RECEIVER, "STOP") => {
                    d.app = None;
                    d.receiver_status(id)
                }
                (NS_MEDIA, "LOAD") if d.hold_load => return vec![],
                (NS_MEDIA, "LOAD") if d.failing(&p).is_some() => {
                    let failure = d.failing(&p).unwrap();
                    return d.fail_load(msg, &p, failure);
                }
                (NS_MEDIA, "LOAD") if d.refuse_load || d.refused_hosts.contains(&host_of(&p)) => {
                    json!({"type": "LOAD_FAILED", "requestId": id})
                }
                (NS_MEDIA, "LOAD") if d.answer_loading_first => {
                    d.media_sessions += 1;
                    let entry = |state: &str| {
                        json!({
                            "mediaSessionId": d.media_sessions,
                            "playerState": state,
                            "currentTime": 0.0,
                            "media": {"contentId": p["media"]["contentId"]},
                        })
                    };
                    let loading = entry("IDLE");
                    d.media = Some(entry("PLAYING"));
                    let playing = d.media_status(id);
                    return vec![
                        reply(
                            msg,
                            json!({"type": "MEDIA_STATUS", "requestId": id, "status": [loading]}),
                        ),
                        reply(msg, playing),
                    ];
                }
                (NS_MEDIA, "LOAD") => {
                    d.media_sessions += 1;
                    if d.load_without_id {
                        // Says nothing of the session until the test does.
                        d.media = None;
                        json!({"type": "MEDIA_STATUS", "requestId": id, "status": []})
                    } else {
                        d.media = Some(json!({
                            "mediaSessionId": d.media_sessions,
                            "playerState": "BUFFERING",
                            "currentTime": 0.0,
                            "media": {"contentId": p["media"]["contentId"]},
                        }));
                        d.media_status(id)
                    }
                }
                (NS_MEDIA, "GET_STATUS") if d.hold_status => {
                    d.held_status.push(id.clone());
                    return vec![];
                }
                (NS_MEDIA, "PAUSE" | "PLAY") if d.stale_before_reply.is_some() => {
                    let stale = d.stale_before_reply.clone().unwrap();
                    let earlier =
                        json!({"type": "MEDIA_STATUS", "requestId": 0, "status": [stale]});
                    return vec![reply(msg, earlier), reply(msg, d.media_status(id))];
                }
                (NS_MEDIA, "PAUSE" | "PLAY") if d.refuse_media => {
                    json!({"type": "INVALID_REQUEST", "requestId": id})
                }
                (NS_MEDIA, _) => d.media_status(id),
                _ => return vec![],
            };
            vec![reply(msg, answer)]
        }
    }

    #[derive(Default)]
    struct Recorder {
        events: Mutex<Vec<(String, Value)>>,
        changed: Condvar,
    }

    impl Emitter for Recorder {
        fn emit(&self, event: &str, payload: Value) {
            self.events
                .lock()
                .unwrap()
                .push((event.to_owned(), payload));
            self.changed.notify_all();
        }
    }

    impl Recorder {
        fn wait_for_n(&self, event: &str, n: usize) -> Vec<Value> {
            let deadline = Instant::now() + WAIT;
            loop {
                let found = self.named(event);
                if found.len() >= n {
                    return found;
                }
                assert!(
                    Instant::now() < deadline,
                    "fewer than {n} {event} in {:?}",
                    self.all()
                );
                let events = self.events.lock().unwrap();
                let _ = self.changed.wait_timeout(events, Duration::from_millis(20));
            }
        }

        fn all(&self) -> Vec<(String, Value)> {
            self.events.lock().unwrap().clone()
        }

        fn named(&self, event: &str) -> Vec<Value> {
            self.all()
                .into_iter()
                .filter(|(name, _)| name == event)
                .map(|(_, payload)| payload)
                .collect()
        }

        fn wait_for(&self, event: &str) -> Value {
            let deadline = Instant::now() + WAIT;
            let mut events = self.events.lock().unwrap();
            loop {
                if let Some((_, payload)) = events.iter().find(|(name, _)| name == event) {
                    return payload.clone();
                }
                let left = deadline.saturating_duration_since(Instant::now());
                assert!(!left.is_zero(), "no {event} in {:?}", *events);
                events = self.changed.wait_timeout(events, left).unwrap().0;
            }
        }
    }

    struct Setup {
        app_id: Option<&'static str>,
        refuse: Vec<&'static str>,
        volume: f64,
        no_volume_replies: u32,
        timing: SessionTiming,
        hosts: Arc<StreamHosts>,
    }

    impl Default for Setup {
        fn default() -> Self {
            Setup {
                app_id: Some(SONE_APP),
                refuse: Vec::new(),
                volume: 0.5,
                no_volume_replies: 0,
                timing: SessionTiming {
                    request: WAIT,
                    launch: WAIT,
                    reach: Duration::from_secs(60),
                    poll: Duration::from_millis(50),
                    volume_settle: Duration::ZERO,
                    recovery: Duration::from_secs(60),
                    adopt: WAIT,
                    walk: Duration::from_secs(60),
                    quiet: Duration::from_secs(60),
                    grace: WAIT,
                },
                hosts: Arc::new(StreamHosts::new(Arc::new(FakeResolver::default()))),
            }
        }
    }

    struct Harness {
        session: Arc<CastSession>,
        fake: FakeDevice,
        device: Arc<Mutex<DeviceState>>,
        recorder: Arc<Recorder>,
        meta: Arc<Mutex<HashMap<u64, TrackMeta>>>,
        hosts: Arc<StreamHosts>,
        port: u16,
        /// Every message the session sent that the test has read.
        log: Mutex<Vec<Value>>,
        runtime: tokio::runtime::Runtime,
    }

    impl Drop for Harness {
        fn drop(&mut self) {
            self.session.stop();
        }
    }

    fn start(setup: Setup) -> Harness {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let server = runtime.block_on(StreamServer::start()).unwrap();
        let port = server.port();
        let device = Arc::new(Mutex::new(DeviceState {
            refuse: setup.refuse.iter().map(|s| s.to_string()).collect(),
            volume: setup.volume,
            hold_volume: false,
            held: Vec::new(),
            app: None,
            media: None,
            media_sessions: 0,
            refuse_load: false,
            refused_hosts: Vec::new(),
            load_without_id: false,
            refuse_media: false,
            hold_load: false,
            hold_stop: false,
            control_type: "",
            step: None,
            no_volume_replies: setup.no_volume_replies,
            hold_status: false,
            held_status: Vec::new(),
            stale_before_reply: None,
            failing_hosts: Vec::new(),
            answer_loading_first: false,
        }));
        let (client, end) = UnixStream::pair().unwrap();
        let fake = fake_device(end, script(Arc::clone(&device)));
        let conn = CastConnection::start_with(
            Box::new(client),
            Timing {
                ping_interval: Duration::from_secs(60),
                lost_after: Duration::from_secs(60),
                read_timeout: Duration::from_millis(20),
            },
        );
        let recorder = Arc::new(Recorder::default());
        let meta = Arc::new(Mutex::new(HashMap::new()));
        let info = CastDeviceInfo {
            id: "device-1".into(),
            name: "Living Room".into(),
            model: None,
            host: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 8009,
        };
        let session = CastSession::start_with(
            conn,
            info,
            server,
            Arc::clone(&recorder) as Arc<dyn Emitter>,
            Arc::clone(&meta),
            Arc::clone(&setup.hosts),
            setup.app_id,
            setup.timing,
        )
        .unwrap();
        Harness {
            session,
            fake,
            device,
            recorder,
            meta,
            hosts: setup.hosts,
            port,
            log: Mutex::default(),
            runtime,
        }
    }

    impl Harness {
        /// The next message the session sent of `kind`, skipping others.
        fn wait_message(&self, kind: &str) -> CastMessage {
            let deadline = Instant::now() + WAIT;
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                let msg = self
                    .fake
                    .received
                    .recv_timeout(left)
                    .unwrap_or_else(|_| panic!("no {kind} sent"));
                let payload = payload_of(&msg);
                let found = payload["type"] == kind;
                self.log.lock().unwrap().push(payload);
                if found {
                    return msg;
                }
            }
        }

        fn sent(&self, kind: &str) -> Vec<Value> {
            let mut log = self.log.lock().unwrap();
            log.extend(self.fake.received.try_iter().map(|m| payload_of(&m)));
            log.iter().filter(|p| p["type"] == kind).cloned().collect()
        }

        /// Updates what the device reports and broadcasts it.
        fn media(&self, entry: Value) {
            self.device.lock().unwrap().media = Some(entry.clone());
            self.fake.send(
                NS_MEDIA,
                json!({"type": "MEDIA_STATUS", "requestId": 0, "status": [entry]}),
            );
        }

        fn media_session(&self) -> u64 {
            self.device.lock().unwrap().media_sessions
        }

        /// The media session of the stream just opened, once the session has it.
        fn loaded_media_session(&self) -> u64 {
            let id = self.media_session();
            self.wait_until("LOAD answered", |s| {
                s.media.lock().unwrap().session_id == Some(id)
            });
            id
        }

        fn remember(&self, track_id: u64, title: &str, album: &str) -> TrackMeta {
            let meta = TrackMeta {
                track_id,
                title: title.into(),
                artist: "Singer".into(),
                album: album.into(),
                album_id: Some(3),
                art_url: Some(format!("http://art/{track_id}.jpg")),
            };
            self.meta.lock().unwrap().insert(track_id, meta.clone());
            meta
        }

        /// Opens a stream for `track_id` and returns the LOAD it caused.
        fn open_stream(&self, track_id: u64) -> Value {
            let format = StreamFormat {
                sample_rate: 44_100,
                bit_depth: 16,
            };
            let tap = self.session.tap();
            tap.begin_stream(Some(StreamStart {
                format: Some(format),
                start_secs: 0.0,
                track_id,
            }));
            let load = self.wait_message("LOAD");
            assert_eq!(load.destination, TRANSPORT);
            payload_of(&load)
        }

        /// The device asks SONE for the stream of `load`, as a device that
        /// plays it does first.
        fn asked_for(&self, load: &Value) {
            let url = format!("http://127.0.0.1:{}{}", self.port, path_of(load));
            let status = self
                .runtime
                .block_on(async { http().head(url).send().await.unwrap().status() });
            assert_eq!(status, 200);
            self.wait_until("asked for", |s| s.tap.stream_requested());
        }

        /// Until a status poll was answered: the device's position is known first-hand.
        fn settle(&self) {
            self.wait_message("GET_STATUS");
            self.wait_message("GET_STATUS");
        }

        fn wait_until(&self, what: &str, done: impl Fn(&CastSession) -> bool) {
            let deadline = Instant::now() + WAIT;
            while !done(&self.session) {
                assert!(Instant::now() < deadline, "timed out waiting: {what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    fn playing_at(media_session: u64, secs: f64) -> Value {
        json!({"mediaSessionId": media_session, "playerState": "PLAYING", "currentTime": secs})
    }

    fn idle(media_session: u64, reason: &str) -> Value {
        json!({"mediaSessionId": media_session, "playerState": "IDLE", "idleReason": reason})
    }

    fn launches(h: &Harness) -> Vec<String> {
        h.sent("LAUNCH")
            .into_iter()
            .map(|p| p["appId"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn launch_falls_back_to_default_receiver() {
        let h = start(Setup {
            refuse: vec![SONE_APP],
            ..Setup::default()
        });
        assert_eq!(h.session.receiver(), ReceiverKind::Default);
        assert_eq!(launches(&h), vec![SONE_APP, DEFAULT_MEDIA_RECEIVER]);
    }

    #[test]
    fn launches_sone_receiver_when_it_starts() {
        let h = start(Setup::default());
        assert_eq!(h.session.receiver(), ReceiverKind::Sone);
        assert_eq!(launches(&h), vec![SONE_APP]);
        assert_eq!(h.session.device().name, "Living Room");
    }

    fn volume_event(level: f64) -> Value {
        json!({"level": level, "step": null, "fixed": false})
    }

    #[test]
    fn volume_step_and_fixed_control_are_reported() {
        let h = start(Setup::default());
        {
            let mut d = h.device.lock().unwrap();
            d.control_type = "fixed";
            d.step = Some(0.05);
        }
        let status = h.device.lock().unwrap().receiver_status(&json!(0));
        h.fake.send(NS_RECEIVER, status);
        assert_eq!(
            h.recorder.wait_for_n("cast-volume", 2)[1],
            json!({"level": 0.5, "step": 0.05, "fixed": true})
        );
    }

    #[test]
    fn asks_again_when_the_first_status_has_no_volume() {
        let h = start(Setup {
            no_volume_replies: 1,
            volume: 0.3,
            ..Setup::default()
        });
        assert!(h.recorder.named("cast-volume").is_empty());
        assert_eq!(h.recorder.wait_for("cast-volume"), volume_event(0.3));
    }

    #[test]
    fn a_device_that_never_reports_a_volume_is_fixed() {
        let h = start(Setup {
            no_volume_replies: 100,
            ..Setup::default()
        });
        assert_eq!(
            h.recorder.wait_for("cast-volume"),
            json!({"level": null, "step": null, "fixed": true})
        );
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(h.recorder.named("cast-volume").len(), 1);
        assert!(
            h.sent("GET_STATUS")
                .iter()
                .filter(|p| p.get("mediaSessionId").is_none())
                .count()
                <= 5
        );
    }

    #[test]
    fn adopts_device_volume_on_connect() {
        let h = start(Setup {
            volume: 0.23,
            ..Setup::default()
        });
        assert_eq!(
            h.recorder.all().first(),
            Some(&("cast-volume".to_owned(), volume_event(0.23)))
        );
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            h.sent("SET_VOLUME").is_empty(),
            "connecting never pushes a volume to the device"
        );
    }

    #[test]
    fn volume_follows_device_and_slider() {
        let h = start(Setup::default());
        h.session.set_volume(0.8);
        let set = payload_of(&h.wait_message("SET_VOLUME"));
        assert!((set["volume"]["level"].as_f64().unwrap() - 0.8).abs() < 1e-6);
        assert_eq!(set["volume"].as_object().unwrap().len(), 1);
        h.session.set_volume(7.0);
        let clamped = payload_of(&h.wait_message("SET_VOLUME"));
        assert_eq!(clamped["volume"]["level"], json!(1.0));

        let mut status = h.device.lock().unwrap().receiver_status(&json!(0));
        h.fake.send(NS_RECEIVER, status.clone());
        status["status"]["volume"]["level"] = json!(0.4);
        h.fake.send(NS_RECEIVER, status);
        assert_eq!(
            h.recorder.wait_for_n("cast-volume", 2),
            vec![volume_event(0.5), volume_event(0.4)],
            "the device's own level is not reported back, a change from elsewhere is"
        );
    }

    #[test]
    fn volume_echo_after_a_change_is_ignored() {
        let mut setup = Setup::default();
        setup.timing.volume_settle = Duration::from_secs(60);
        let h = start(setup);
        h.session.set_volume(0.8);
        h.wait_message("SET_VOLUME");
        let mut status = h.device.lock().unwrap().receiver_status(&json!(0));
        status["status"]["volume"]["level"] = json!(0.6);
        h.fake.send(NS_RECEIVER, status.clone());
        status["status"]["applications"] = json!([]);
        h.fake.send(NS_RECEIVER, status);
        h.recorder.wait_for("cast-error");
        assert_eq!(h.recorder.named("cast-volume"), vec![volume_event(0.5)]);
    }

    fn http() -> reqwest::Client {
        crate::proxy_http::build_client(
            &crate::proxy::ProxyPlan::Direct,
            &crate::proxy::HostCaps::assume_all_present(),
        )
        .unwrap()
    }

    #[test]
    fn load_uses_track_metadata_for_sone_receiver() {
        let h = start(Setup::default());
        let meta = h.remember(7, "Song", "Record");
        let load = h.open_stream(7);
        assert_eq!(load["autoplay"], json!(true));
        assert_eq!(load["currentTime"], json!(0));
        let media = &load["media"];
        let url = media["contentId"].as_str().unwrap();
        assert!(
            url.starts_with(&format!("http://127.0.0.1:{}/cast/", h.port))
                && url.ends_with(".flac"),
            "{url}"
        );
        assert_eq!(media["contentType"], "audio/flac");
        assert_eq!(media["streamType"], "BUFFERED");
        assert_eq!(media["metadata"], track_metadata(&meta));
        let status = h
            .runtime
            .block_on(async { http().get(url).send().await.unwrap().status() });
        assert_eq!(status, 200, "the LOAD points at the tap's stream");
    }

    #[test]
    fn load_uses_album_metadata_for_default_when_tracks_follow() {
        let h = start(Setup {
            app_id: None,
            ..Setup::default()
        });
        assert_eq!(launches(&h), vec![DEFAULT_MEDIA_RECEIVER]);
        let meta = h.remember(7, "Song", "Record");
        h.session.set_album_titles(true);
        let load = h.open_stream(7);
        assert_eq!(load["media"]["metadata"], album_metadata(&meta));
    }

    #[test]
    fn load_uses_track_metadata_for_default_with_one_track() {
        let h = start(Setup {
            app_id: None,
            ..Setup::default()
        });
        let meta = h.remember(7, "Song", "Record");
        let load = h.open_stream(7);
        assert_eq!(load["media"]["metadata"], track_metadata(&meta));
        h.session.set_album_titles(true);
        h.session.set_album_titles(false);
        let load = h.open_stream(7);
        assert_eq!(load["media"]["metadata"], track_metadata(&meta));
    }

    /// Opens track 1's stream with track 5 starting at 10 s.
    fn stream_with_boundary(h: &Harness) -> (u64, Value) {
        h.remember(1, "First", "Record");
        h.remember(5, "Next", "Record");
        h.open_stream(1);
        let tap = h.session.tap();
        let generation = tap.stream_generation();
        tap.add_samples(441_000, 44_100);
        tap.mark_boundary(generation);
        let payload = json!({"trackId": 5, "qid": "q5", "replayGain": -6.5, "peakAmplitude": 0.9});
        tap.defer_advance(payload.clone());
        h.wait_until("boundary pending", |s| {
            s.pending_boundary_track() == Some(5)
        });
        (h.media_session(), payload)
    }

    #[test]
    fn advance_emitted_when_device_reaches_boundary() {
        let h = start(Setup::default());
        let (media_session, payload) = stream_with_boundary(&h);
        h.media(playing_at(media_session, 9.0));
        h.wait_until("device at 9 s", |s| s.position_secs() >= 9.0);
        assert!(h.recorder.named("track-advanced").is_empty());

        h.media(playing_at(media_session, 10.2));
        assert_eq!(h.recorder.wait_for("track-advanced"), payload);
        let play = payload_of(&h.wait_message("PLAY"));
        assert_eq!(play["mediaSessionId"], json!(media_session));
        assert_eq!(play["customData"]["metadata"]["title"], "Next");

        h.media(playing_at(media_session, 11.0));
        h.wait_message("GET_STATUS");
        h.wait_message("GET_STATUS");
        assert_eq!(h.recorder.named("track-advanced").len(), 1);
        assert_eq!(h.sent("PLAY").len(), 1);
    }

    #[test]
    fn pending_boundary_track_reports_track_id() {
        let h = start(Setup::default());
        assert_eq!(h.session.pending_boundary_track(), None);
        let (media_session, _) = stream_with_boundary(&h);
        h.media(playing_at(media_session, 9.5));
        h.wait_until("device at 9.5 s", |s| s.position_secs() >= 9.5);
        assert_eq!(h.session.pending_boundary_track(), Some(5));
        h.media(playing_at(media_session, 10.5));
        h.recorder.wait_for("track-advanced");
        assert_eq!(h.session.pending_boundary_track(), None);
    }

    #[test]
    fn pending_boundary_track_answers_when_the_encoder_crosses() {
        let h = start(Setup::default());
        h.remember(1, "First", "Record");
        h.open_stream(1);
        let tap = h.session.tap();
        tap.defer_advance(json!({"trackId": 5, "qid": "q5"}));
        assert_eq!(h.session.pending_boundary_track(), Some(5));
        tap.defer_advance(json!({"trackId": 6, "qid": "q6"}));
        assert_eq!(h.session.pending_boundary_track(), Some(5));

        tap.abandon_stream();
        assert_eq!(h.session.pending_boundary_track(), None);
        tap.defer_advance(json!({"trackId": 7, "qid": "q7"}));
        assert_eq!(h.session.pending_boundary_track(), None);

        h.open_stream(1);
        assert_eq!(h.session.pending_boundary_track(), None);
    }

    #[test]
    fn advance_while_paused_shows_metadata_on_play() {
        let h = start(Setup::default());
        let (media_session, _) = stream_with_boundary(&h);
        h.media(
            json!({"mediaSessionId": media_session, "playerState": "PAUSED", "currentTime": 10.2}),
        );
        h.recorder.wait_for("track-advanced");
        h.wait_message("GET_STATUS");
        assert!(
            h.sent("PLAY").is_empty(),
            "a PLAY would resume the paused device"
        );
        h.session.play();
        let play = payload_of(&h.wait_message("PLAY"));
        assert_eq!(play["customData"]["metadata"]["title"], "Next");
    }

    #[test]
    fn position_maps_device_time_to_track() {
        let h = start(Setup::default());
        let tap = h.session.tap();
        let format = StreamFormat {
            sample_rate: 44_100,
            bit_depth: 16,
        };
        tap.begin_stream(Some(StreamStart {
            format: Some(format),
            start_secs: 30.0,
            track_id: 1,
        }));
        h.wait_message("LOAD");
        let media_session = h.media_session();
        let paused_at = |secs: f64| json!({"mediaSessionId": media_session, "playerState": "PAUSED", "currentTime": secs});
        h.media(paused_at(5.0));
        h.wait_until("first track at 35 s", |s| {
            (s.position_secs() - 35.0).abs() < 1e-9
        });
        tap.add_samples(441_000, 44_100);
        tap.mark_boundary(tap.stream_generation());
        tap.defer_advance(json!({"trackId": 2}));
        h.media(paused_at(12.5));
        h.wait_until("next track at 2.5 s", |s| {
            (s.position_secs() - 2.5).abs() < 1e-9
        });
    }

    #[test]
    fn device_time_drives_the_lead_gate_in_stream_seconds() {
        let _ = gstreamer::init();
        let h = start(Setup::default());
        let tap = h.session.tap();
        let format = StreamFormat {
            sample_rate: 44_100,
            bit_depth: 16,
        };
        tap.begin_stream(Some(StreamStart {
            format: Some(format),
            start_secs: 30.0,
            track_id: 1,
        }));
        h.wait_message("LOAD");
        let media_session = h.media_session();
        tap.began_ago(Duration::from_secs(20));
        tap.add_samples(44_100 * 25, 44_100);
        let caps = gstreamer::Caps::builder("audio/x-raw")
            .field("format", "S16LE")
            .field("layout", "interleaved")
            .field("rate", 44_100i32)
            .field("channels", 2i32)
            .field("channel-mask", gstreamer::Bitmask::new(0x3))
            .build();
        let (done_tx, done) = crossbeam_channel::bounded(1);
        let pusher = Arc::clone(&tap);
        let generation = tap.stream_generation();
        std::thread::spawn(move || {
            pusher.push_pcm(generation, &[0; 64], &caps);
            let _ = done_tx.send(());
        });
        h.media(playing_at(media_session, 5.0));
        h.wait_message("GET_STATUS");
        assert!(
            done.recv_timeout(Duration::from_millis(300)).is_err(),
            "5 s into the stream, 25 s encoded is too far ahead"
        );
        h.media(playing_at(media_session, 16.0));
        done.recv_timeout(WAIT).unwrap();
    }

    #[test]
    fn finished_after_ended_and_idle() {
        let h = start(Setup::default());
        h.asked_for(&h.open_stream(1));
        let media_session = h.media_session();
        let tap = h.session.tap();
        tap.add_samples(44_100 * 3, 44_100);
        tap.stream_ended(tap.stream_generation());
        h.media(playing_at(media_session, 2.0));
        h.wait_until("device at 2 s", |s| s.position_secs() >= 2.0);
        assert!(!h.session.finished());
        assert!(h.session.stream_open());

        h.media(idle(media_session, "FINISHED"));
        assert_eq!(h.recorder.wait_for("track-finished"), Value::Null);
        assert!(h.session.finished());
        assert!(!h.session.stream_open());
    }

    #[test]
    fn boundary_after_ended_still_advances_before_finish() {
        let h = start(Setup::default());
        h.asked_for(&h.open_stream(1));
        let media_session = h.media_session();
        let tap = h.session.tap();
        let generation = tap.stream_generation();
        tap.add_samples(441_000, 44_100);
        tap.mark_boundary(generation);
        tap.add_samples(44_100, 44_100);
        tap.stream_ended(generation);
        tap.defer_advance(json!({"trackId": 5}));
        h.wait_until("boundary pending", |s| {
            s.pending_boundary_track() == Some(5)
        });
        h.wait_until("ended", |s| s.media.lock().unwrap().end_sample.is_some());

        h.media(idle(media_session, "FINISHED"));
        h.recorder.wait_for("track-finished");
        let order: Vec<String> = h
            .recorder
            .all()
            .into_iter()
            .map(|(name, _)| name)
            .filter(|name| name.starts_with("track-"))
            .collect();
        assert_eq!(order, vec!["track-advanced", "track-finished"]);
    }

    #[test]
    fn abandoned_stream_end_is_not_a_finish() {
        let h = start(Setup::default());
        h.open_stream(1);
        let media_session = h.media_session();
        let tap = h.session.tap();
        tap.add_samples(44_100 * 3, 44_100);
        tap.stream_ended(tap.stream_generation());
        tap.abandon_stream();
        h.media(idle(media_session, "FINISHED"));
        h.wait_until("device idle", |s| !s.stream_open());
        assert!(h.recorder.named("track-finished").is_empty());
        assert!(!h.session.finished());
    }

    #[test]
    fn superseded_media_session_is_ignored() {
        let h = start(Setup::default());
        h.open_stream(1);
        let first = h.media_session();
        h.open_stream(2);
        let second = h.media_session();
        assert!(second > first);
        h.media(idle(first, "CANCELLED"));
        h.media(idle(first, "FINISHED"));
        h.media(json!({"mediaSessionId": second, "playerState": "PAUSED", "currentTime": 3.0}));
        h.wait_until("second stream at 3 s", |s| {
            (s.position_secs() - 3.0).abs() < 1e-9
        });
        assert!(h.recorder.named("cast-error").is_empty());
        assert!(h.recorder.named("track-finished").is_empty());
    }

    #[test]
    fn unreachable_when_stream_not_fetched() {
        let mut setup = Setup::default();
        setup.timing.reach = Duration::from_millis(200);
        let h = start(setup);
        let load = h.open_stream(1);
        assert_eq!(
            h.recorder.wait_for("cast-error"),
            json!({"kind": "unreachable", "port": h.port, "trackId": 1, "positionSecs": 0.0}),
            "the music goes on here from the start"
        );
        assert_eq!(
            payload_of(&h.wait_message("STOP"))["sessionId"],
            "session-1"
        );
        assert!(!h.session.stream_open());
        let url = load["media"]["contentId"].as_str().unwrap().to_owned();
        let body = h.runtime.block_on(async {
            tokio::time::timeout(WAIT, async {
                http().get(url).send().await.unwrap().bytes().await.unwrap()
            })
            .await
            .expect("the stream is closed, not left waiting on the encoder")
        });
        assert!(body.is_empty());
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(h.recorder.named("cast-error").len(), 1);
    }

    #[test]
    fn stopped_from_elsewhere_with_our_app_open_ends_quietly() {
        let h = start(Setup::default());
        h.open_stream(1);
        h.media(idle(h.media_session(), "CANCELLED"));
        assert_eq!(
            h.recorder.wait_for("cast-error"),
            json!({"kind": "closed"}),
            "nothing else is playing"
        );
        std::thread::sleep(Duration::from_millis(200));
        assert!(h.sent("STOP").is_empty(), "the receiver is left as it is");
    }

    #[test]
    fn cancelled_with_our_app_gone_is_closed() {
        let h = start(Setup::default());
        h.open_stream(1);
        let media_session = h.loaded_media_session();
        h.device.lock().unwrap().app = None;
        h.media(idle(media_session, "CANCELLED"));
        assert_eq!(h.recorder.wait_for("cast-error"), json!({"kind": "closed"}));
    }

    #[test]
    fn taken_over_by_newer_media_session() {
        let h = start(Setup::default());
        h.open_stream(1);
        h.media(playing_at(h.media_session() + 1, 0.0));
        assert_eq!(
            h.recorder.wait_for("cast-error"),
            json!({"kind": "taken_over"})
        );
    }

    #[test]
    fn idle_while_loading_then_playing_is_playing() {
        let h = start(Setup::default());
        h.device.lock().unwrap().answer_loading_first = true;
        h.asked_for(&h.open_stream(1));
        h.wait_until("playing", |s| {
            s.media.lock().unwrap().player_state == "PLAYING"
        });
        h.settle();
        assert!(h.session.stream_open(), "a pause can be resumed");
        assert!(h.recorder.named("cast-error").is_empty());
    }

    #[test]
    fn device_error_on_idle_error() {
        let h = start(Setup::default());
        h.asked_for(&h.open_stream(1));
        let media_session = h.loaded_media_session();
        h.media(paused_at(media_session, 30.0));
        h.wait_until("device at 30 s", |s| s.position_secs() >= 30.0);
        h.media(idle(media_session, "ERROR"));
        assert_eq!(
            h.recorder.wait_for("cast-error"),
            json!({"kind": "device_error", "trackId": 1, "positionSecs": 30.0}),
            "where the music goes on here"
        );
    }

    #[test]
    fn transport_gone_is_closed_or_taken_over() {
        for (applications, kind) in [
            (json!([]), "closed"),
            (
                json!([{"appId": "E8C28D3C", "transportId": "t-2", "isIdleScreen": true}]),
                "closed",
            ),
            (
                json!([{"appId": "E8C28D3C", "transportId": "t-2"}]),
                "closed",
            ),
            (
                json!([{"appId": "OTHER", "transportId": "t-3"}]),
                "taken_over",
            ),
        ] {
            let h = start(Setup::default());
            let mut status = h.device.lock().unwrap().receiver_status(&json!(0));
            status["status"]["applications"] = applications;
            h.fake.send(NS_RECEIVER, status);
            assert_eq!(h.recorder.wait_for("cast-error"), json!({ "kind": kind }));
        }
    }

    #[test]
    fn lost_on_closed_connection() {
        let h = start(Setup::default());
        h.fake.hang_up();
        assert_eq!(h.recorder.wait_for("cast-error"), json!({"kind": "lost"}));
    }

    #[test]
    fn stop_is_not_reported_as_lost() {
        let h = start(Setup::default());
        h.open_stream(1);
        h.session.stop();
        assert_eq!(
            payload_of(&h.wait_message("STOP"))["sessionId"],
            "session-1"
        );
        std::thread::sleep(Duration::from_millis(300));
        assert!(h.recorder.named("cast-error").is_empty());
        assert!(!h.session.stream_open());
    }

    #[test]
    fn stop_on_exit_returns_once_the_device_answers() {
        let h = start(Setup::default());
        h.open_stream(1);
        let started = Instant::now();
        h.session.stop_on_exit(WAIT);
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(h.device.lock().unwrap().app.is_none(), "STOP was handled");
        assert!(h.session.conn.is_closed());
        assert!(h.recorder.named("cast-error").is_empty());
        assert!(!h.session.stream_open());
    }

    #[test]
    fn stop_on_exit_gives_up_on_a_silent_device() {
        let h = start(Setup::default());
        h.open_stream(1);
        h.device.lock().unwrap().hold_stop = true;
        let started = Instant::now();
        h.session.stop_on_exit(Duration::from_millis(300));
        let took = started.elapsed();
        assert!(
            took >= Duration::from_millis(300) && took < Duration::from_secs(2),
            "{took:?}"
        );
        assert_eq!(
            payload_of(&h.wait_message("STOP"))["sessionId"],
            "session-1"
        );
        assert!(h.session.conn.is_closed());
    }

    #[test]
    fn pause_and_play_target_the_loaded_media() {
        let h = start(Setup::default());
        h.open_stream(1);
        let media_session = h.media_session();
        h.session.pause();
        let pause = payload_of(&h.wait_message("PAUSE"));
        assert_eq!(pause["mediaSessionId"], json!(media_session));
        h.session.play();
        let play = payload_of(&h.wait_message("PLAY"));
        assert_eq!(play["mediaSessionId"], json!(media_session));
        assert!(play.get("customData").is_none());
    }

    #[test]
    fn volume_drag_sends_only_the_latest_level() {
        let h = start(Setup::default());
        h.open_stream(1);
        let media_session = h.media_session();
        h.device.lock().unwrap().hold_volume = true;
        let levels: Vec<f32> = (1..=50).map(|i| i as f32 / 50.0).collect();
        for &level in &levels {
            h.session.set_volume(level);
        }
        let first = payload_of(&h.wait_message("SET_VOLUME"));

        h.media(playing_at(media_session, 7.0));
        h.wait_until("status handled while SET_VOLUME is unanswered", |s| {
            s.position_secs() >= 7.0
        });

        let release = |h: &Harness| {
            let mut d = h.device.lock().unwrap();
            d.hold_volume = false;
            let held = std::mem::take(&mut d.held);
            let replies: Vec<Value> = held.iter().map(|id| d.receiver_status(id)).collect();
            drop(d);
            for reply in replies {
                h.fake.send(NS_RECEIVER, reply);
            }
        };
        release(&h);
        let mut last = first;
        while (last["volume"]["level"].as_f64().unwrap() - 1.0).abs() > 1e-6 {
            last = payload_of(&h.wait_message("SET_VOLUME"));
        }
        std::thread::sleep(Duration::from_millis(200));
        let sent = h.sent("SET_VOLUME");
        assert!(sent.len() <= 2, "{} SET_VOLUME for one drag", sent.len());
        assert_eq!(sent.last().unwrap()["volume"]["level"], json!(1.0));
    }

    #[test]
    fn dropped_stream_restarts_once_then_fails() {
        let h = start(Setup::default());
        h.asked_for(&h.open_stream(1));
        let media_session = h.media_session();
        h.media(playing_at(media_session, 42.0));
        h.wait_until("device at 42 s", |s| s.position_secs() >= 42.0);

        h.media(idle(media_session, "FINISHED"));
        let restart = h.recorder.wait_for("cast-restart");
        let at = restart["positionSecs"].as_f64().unwrap();
        assert!((42.0..43.0).contains(&at), "restarted at {at}");
        assert_eq!(restart["trackId"], 1, "the track the device was playing");
        assert!(h.recorder.named("track-finished").is_empty());
        assert!(!h.session.finished());

        h.asked_for(&h.open_stream(1));
        h.media(idle(h.loaded_media_session(), "FINISHED"));
        assert_eq!(h.recorder.wait_for("cast-error")["kind"], "device_error");
        assert_eq!(h.recorder.named("cast-restart").len(), 1);
    }

    #[test]
    fn dropped_stream_restarts_again_after_the_window() {
        let mut setup = Setup::default();
        setup.timing.recovery = Duration::ZERO;
        let h = start(setup);
        for n in 1..=2 {
            h.asked_for(&h.open_stream(1));
            let media_session = h.loaded_media_session();
            h.media(idle(media_session, "FINISHED"));
            h.media(idle(media_session, "FINISHED"));
            h.recorder.wait_for_n("cast-restart", n);
        }
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(h.recorder.named("cast-restart").len(), 2, "once per stream");
        assert!(h.recorder.named("cast-error").is_empty());
    }

    #[test]
    fn device_cutting_the_stream_while_playing_restarts_it() {
        let _ = gstreamer::init();
        let h = start(Setup::default());
        let load = h.open_stream(1);
        let media_session = h.media_session();
        h.media(playing_at(media_session, 3.0));
        h.wait_until("device at 3 s", |s| s.position_secs() >= 3.0);

        let url = load["media"]["contentId"].as_str().unwrap().to_owned();
        h.runtime.block_on(async {
            let mut resp = http().get(url).send().await.unwrap();
            let tap = h.session.tap();
            let generation = tap.stream_generation();
            let pusher = Arc::clone(&tap);
            tokio::task::spawn_blocking(move || {
                for _ in 0..10 {
                    pusher.push_pcm(generation, &[0; 4 * 4_410], &s16_caps());
                }
            })
            .await
            .unwrap();
            assert!(resp.chunk().await.unwrap().is_some());
        });
        assert!(h.recorder.named("cast-restart").is_empty());
        let tap = h.session.tap();
        let generation = tap.stream_generation();
        let deadline = Instant::now() + WAIT;
        while !tap.stream_cut() {
            assert!(Instant::now() < deadline, "the stream was never cut");
            tap.push_pcm(generation, &[0; 4 * 4_410], &s16_caps());
            std::thread::sleep(Duration::from_millis(5));
        }

        let restart = h.recorder.wait_for("cast-restart");
        assert!(restart["positionSecs"].as_f64().unwrap() >= 3.0);
        assert!(!h.session.stream_open());
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(h.recorder.named("cast-restart").len(), 1);
    }

    #[test]
    fn restart_request_uses_the_listener_position() {
        let h = start(Setup::default());
        let tap = h.session.tap();
        tap.begin_stream(Some(StreamStart {
            format: None,
            start_secs: 30.0,
            track_id: 1,
        }));
        h.wait_message("LOAD");
        let media_session = h.media_session();
        h.media(
            json!({"mediaSessionId": media_session, "playerState": "PAUSED", "currentTime": 5.0}),
        );
        h.wait_until("device at 35 s", |s| s.position_secs() >= 35.0);

        tap.request_restart();
        assert_eq!(
            h.recorder.wait_for("cast-restart"),
            json!({"positionSecs": 35.0, "trackId": 1})
        );
        tap.abandon_stream();
        tap.request_restart();
        h.wait_message("GET_STATUS");
        h.wait_message("GET_STATUS");
        assert_eq!(h.recorder.named("cast-restart").len(), 1);
    }

    #[test]
    fn abandoned_stream_pauses_the_device() {
        let h = start(Setup::default());
        h.open_stream(1);
        let media_session = h.media_session();
        h.media(playing_at(media_session, 5.0));
        h.wait_until("device at 5 s", |s| s.position_secs() >= 5.0);

        h.session.tap().abandon_stream();
        let pause = payload_of(&h.wait_message("PAUSE"));
        assert_eq!(pause["mediaSessionId"], json!(media_session));
        h.session.tap().abandon_stream();
        h.wait_message("GET_STATUS");
        h.wait_message("GET_STATUS");
        assert_eq!(h.sent("PAUSE").len(), 1, "once per stream");
    }

    #[test]
    fn a_stream_replacing_an_abandoned_one_keeps_playing() {
        let h = start(Setup::default());
        h.open_stream(1);
        let tap = h.session.tap();
        let first_generation = tap.stream_generation();
        h.open_stream(2);
        let second = h.loaded_media_session();
        h.media(playing_at(second, 5.0));
        h.wait_until("second stream at 5 s", |s| s.position_secs() >= 5.0);

        tap.send_event(TapEvent::Abandoned {
            generation: first_generation,
        });
        h.wait_message("GET_STATUS");
        h.wait_message("GET_STATUS");
        assert!(
            h.sent("PAUSE").is_empty(),
            "a late drop of the old stream leaves the new one playing"
        );
    }

    #[test]
    fn a_finished_stream_is_not_paused_when_abandoned() {
        let h = start(Setup::default());
        h.asked_for(&h.open_stream(1));
        let media_session = h.media_session();
        let tap = h.session.tap();
        tap.add_samples(44_100 * 3, 44_100);
        tap.stream_ended(tap.stream_generation());
        h.wait_until("ended", |s| s.media.lock().unwrap().end_sample.is_some());
        h.media(idle(media_session, "FINISHED"));
        h.recorder.wait_for("track-finished");

        tap.abandon_stream();
        std::thread::sleep(Duration::from_millis(200));
        assert!(h.sent("PAUSE").is_empty());
    }

    #[test]
    fn refused_load_never_fetched_is_unreachable() {
        let h = start(Setup::default());
        h.device.lock().unwrap().refuse_load = true;
        h.open_stream(1);
        assert_eq!(
            h.recorder.wait_for("cast-error")["kind"],
            "unreachable",
            "a firewall that rejects the stream port makes the device refuse"
        );
    }

    #[test]
    fn refused_load_after_the_fetch_is_a_device_error() {
        let h = start(Setup::default());
        h.device.lock().unwrap().hold_load = true;
        let load = h.open_stream(1);
        let url = load["media"]["contentId"].as_str().unwrap().to_owned();
        let status = h
            .runtime
            .block_on(async { http().get(url).send().await.unwrap().status() });
        assert_eq!(status, 200);
        h.wait_until("fetched", |s| s.tap.stream_fetched());
        h.fake.send(
            NS_MEDIA,
            json!({"type": "LOAD_FAILED", "requestId": load["requestId"]}),
        );
        assert_eq!(
            h.recorder.wait_for("cast-error")["kind"],
            "device_error",
            "the device read the stream and could not play it"
        );
    }

    fn content_id(load: &Value) -> Value {
        load["media"]["contentId"].clone()
    }

    #[test]
    fn media_session_from_a_later_status_is_adopted() {
        let h = start(Setup::default());
        h.device.lock().unwrap().load_without_id = true;
        let load = h.open_stream(1);
        h.session.pause();
        h.media(json!({
            "mediaSessionId": 9,
            "playerState": "PLAYING",
            "currentTime": 4.0,
            "media": {"contentId": "http://elsewhere/other.mp4"},
        }));
        h.wait_message("GET_STATUS");
        assert!(
            h.recorder.named("cast-error").is_empty(),
            "another stream's status"
        );

        h.media(json!({
            "mediaSessionId": 1,
            "playerState": "PLAYING",
            "currentTime": 3.0,
            "media": {"contentId": content_id(&load)},
        }));
        let pause = payload_of(&h.wait_message("PAUSE"));
        assert_eq!(pause["mediaSessionId"], json!(1), "held until the id came");
        h.wait_until("device at 3 s", |s| s.position_secs() >= 3.0);
        let poll = payload_of(&h.wait_message("GET_STATUS"));
        assert_eq!(poll["mediaSessionId"], json!(1));
        assert!(h.recorder.named("cast-error").is_empty());
    }

    #[test]
    fn no_media_session_for_a_requested_stream_is_a_device_error() {
        let mut setup = Setup::default();
        setup.timing.adopt = Duration::from_millis(300);
        let h = start(setup);
        h.device.lock().unwrap().load_without_id = true;
        h.asked_for(&h.open_stream(1));
        assert_eq!(h.recorder.wait_for("cast-error")["kind"], "device_error");
    }

    #[test]
    fn app_closing_its_connection_ends_the_session_quietly() {
        let h = start(Setup::default());
        h.open_stream(1);
        h.fake
            .send_from(TRANSPORT, NS_CONNECTION, json!({"type": "CLOSE"}));
        assert_eq!(h.recorder.wait_for("cast-error"), json!({"kind": "closed"}));
        assert!(!h.session.stream_open());
    }

    #[test]
    fn app_closed_by_another_app_is_taken_over() {
        let h = start(Setup::default());
        h.open_stream(1);
        h.device.lock().unwrap().app = Some("OTHER".into());
        h.fake
            .send_from(TRANSPORT, NS_CONNECTION, json!({"type": "CLOSE"}));
        assert_eq!(
            h.recorder.wait_for("cast-error"),
            json!({"kind": "taken_over"})
        );
    }

    #[test]
    fn refused_pause_rechecks_the_receiver() {
        let h = start(Setup::default());
        h.open_stream(1);
        h.loaded_media_session();
        {
            let mut d = h.device.lock().unwrap();
            d.app = None;
            d.refuse_media = true;
        }
        h.session.pause();
        assert_eq!(h.recorder.wait_for("cast-error"), json!({"kind": "closed"}));
    }

    #[test]
    fn media_gone_from_status_rechecks_the_receiver() {
        let h = start(Setup::default());
        h.open_stream(1);
        h.loaded_media_session();
        h.device.lock().unwrap().app = None;
        h.fake.send(
            NS_MEDIA,
            json!({"type": "MEDIA_STATUS", "requestId": 0, "status": []}),
        );
        assert_eq!(h.recorder.wait_for("cast-error"), json!({"kind": "closed"}));
    }

    fn paused_at(media_session: u64, secs: f64) -> Value {
        json!({"mediaSessionId": media_session, "playerState": "PAUSED", "currentTime": secs})
    }

    #[test]
    fn pause_and_play_from_the_device_are_reported() {
        let h = start(Setup::default());
        h.open_stream(1);
        let media_session = h.loaded_media_session();
        h.media(playing_at(media_session, 5.0));
        h.media(paused_at(media_session, 6.0));
        assert_eq!(
            h.recorder.wait_for_n("cast-paused", 1),
            vec![json!({"paused": true})]
        );
        h.media(playing_at(media_session, 6.0));
        assert_eq!(
            h.recorder.wait_for_n("cast-paused", 2)[1],
            json!({"paused": false})
        );
        assert!(h.sent("PAUSE").is_empty() && h.sent("PLAY").is_empty());
    }

    #[test]
    fn pause_and_play_from_sone_are_not_reported() {
        let h = start(Setup::default());
        h.open_stream(1);
        let media_session = h.loaded_media_session();
        h.media(playing_at(media_session, 5.0));
        h.wait_until("device at 5 s", |s| s.position_secs() >= 5.0);
        let state = |s: &CastSession| s.media.lock().unwrap().player_state.clone();
        // The device answers each request with the state it took.
        h.device.lock().unwrap().media = Some(paused_at(media_session, 5.2));
        h.session.pause();
        h.wait_message("PAUSE");
        h.wait_until("paused", |s| state(s) == "PAUSED");
        h.device.lock().unwrap().media = Some(playing_at(media_session, 5.2));
        h.session.play();
        h.wait_message("PLAY");
        h.wait_until("playing", |s| state(s) == "PLAYING");
        h.wait_message("GET_STATUS");
        h.wait_message("GET_STATUS");
        assert!(h.recorder.named("cast-paused").is_empty());
    }

    #[test]
    fn seek_on_the_device_restarts_the_stream_there() {
        let h = start(Setup::default());
        h.asked_for(&h.open_stream(1));
        let media_session = h.loaded_media_session();
        h.media(playing_at(media_session, 5.0));
        h.settle();
        h.media(playing_at(media_session, 6.0));
        h.wait_until("device at 6 s", |s| s.position_secs() >= 6.0);
        h.settle();
        assert!(h.recorder.named("cast-restart").is_empty(), "not a seek");

        h.media(playing_at(media_session, 40.0));
        let restart = h.recorder.wait_for("cast-restart");
        assert_eq!(restart["trackId"], 1);
        let at = restart["positionSecs"].as_f64().unwrap();
        assert!((40.0..41.0).contains(&at), "restarted at {at}");
        assert!(
            !h.session.stream_open(),
            "Play restarts rather than resumes"
        );

        h.media(idle(media_session, "ERROR"));
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            h.recorder.named("cast-error").is_empty(),
            "the old stream failing is expected"
        );
        assert_eq!(h.recorder.named("cast-restart").len(), 1);
    }

    #[test]
    fn seek_back_while_paused_restarts_there() {
        let h = start(Setup::default());
        h.open_stream(1);
        let media_session = h.loaded_media_session();
        h.media(paused_at(media_session, 50.0));
        h.wait_until("device at 50 s", |s| s.position_secs() >= 50.0);
        h.settle();
        h.media(paused_at(media_session, 12.0));
        let at = h.recorder.wait_for("cast-restart")["positionSecs"]
            .as_f64()
            .unwrap();
        assert!((at - 12.0).abs() < 1e-9, "restarted at {at}");
    }

    fn ask_for_part(h: &Harness, load: &Value) -> reqwest::StatusCode {
        let url = load["media"]["contentId"].as_str().unwrap().to_owned();
        h.runtime.block_on(async {
            http()
                .get(url)
                .header("Range", "bytes=900000-")
                .send()
                .await
                .unwrap()
                .status()
        })
    }

    #[test]
    fn a_refused_range_then_an_error_restarts_once_then_fails() {
        let h = start(Setup::default());
        for n in 1..=2 {
            let load = h.open_stream(1);
            let media_session = h.loaded_media_session();
            h.media(playing_at(media_session, 5.0));
            h.wait_until("device at 5 s", |s| s.position_secs() >= 5.0);
            assert_eq!(ask_for_part(&h, &load), 416);
            h.media(playing_at(media_session, 5.5));
            h.settle();
            assert_eq!(
                h.recorder.named("cast-restart").len(),
                n - 1,
                "a refused part alone is no seek"
            );
            h.media(idle(media_session, "ERROR"));
            if n == 1 {
                let at = h.recorder.wait_for("cast-restart")["positionSecs"]
                    .as_f64()
                    .unwrap();
                assert!((5.5..6.5).contains(&at), "restarted at {at}");
                assert!(h.recorder.named("cast-error").is_empty());
            }
        }
        assert_eq!(h.recorder.wait_for("cast-error")["kind"], "device_error");
        assert_eq!(h.recorder.named("cast-restart").len(), 1, "within 30 s");
    }

    #[test]
    fn a_cut_after_a_refused_range_restarts_where_the_device_went() {
        let _ = gstreamer::init();
        let mut setup = Setup::default();
        setup.timing.poll = Duration::from_secs(60);
        let h = start(setup);
        let load = h.open_stream(1);
        let media_session = h.media_session();
        h.media(playing_at(media_session, 5.0));
        h.wait_until("device at 5 s", |s| s.position_secs() >= 5.0);
        let url = load["media"]["contentId"].as_str().unwrap().to_owned();
        h.runtime.block_on(async {
            let mut resp = http().get(url).send().await.unwrap();
            let tap = h.session.tap();
            let generation = tap.stream_generation();
            let pusher = Arc::clone(&tap);
            tokio::task::spawn_blocking(move || {
                for _ in 0..10 {
                    pusher.push_pcm(generation, &[0; 4 * 4_410], &s16_caps());
                }
            })
            .await
            .unwrap();
            assert!(resp.chunk().await.unwrap().is_some());
        });
        // The device seeks: it asks for another part, drops the stream, and
        // reports its new position only when asked.
        assert_eq!(ask_for_part(&h, &load), 416);
        h.device.lock().unwrap().media = Some(playing_at(media_session, 40.0));
        let tap = h.session.tap();
        let generation = tap.stream_generation();
        let deadline = Instant::now() + WAIT;
        while !tap.stream_cut() {
            assert!(Instant::now() < deadline, "the stream was never cut");
            tap.push_pcm(generation, &[0; 4 * 4_410], &s16_caps());
            std::thread::sleep(Duration::from_millis(5));
        }
        let status = h.device.lock().unwrap().receiver_status(&json!(0));
        h.fake.send(NS_RECEIVER, status);

        let at = h.recorder.wait_for("cast-restart")["positionSecs"]
            .as_f64()
            .unwrap();
        assert!((40.0..41.0).contains(&at), "restarted at {at}");
    }

    #[test]
    fn a_delayed_status_burst_is_not_a_seek() {
        let h = start(Setup::default());
        h.open_stream(1);
        let media_session = h.loaded_media_session();
        h.media(playing_at(media_session, 5.0));
        h.settle();
        // The network stalls: a poll goes unanswered, then an old status and
        // the late answer arrive together.
        h.device.lock().unwrap().hold_status = true;
        h.wait_until("a poll is waiting", |_| {
            !h.device.lock().unwrap().held_status.is_empty()
        });
        std::thread::sleep(Duration::from_millis(3_600));
        let held = {
            let mut d = h.device.lock().unwrap();
            d.hold_status = false;
            d.media = Some(playing_at(media_session, 9.0));
            d.held_status[0].clone()
        };
        h.fake.send(
            NS_MEDIA,
            json!({"type": "MEDIA_STATUS", "requestId": 0, "status": [playing_at(media_session, 5.4)]}),
        );
        h.fake.send(
            NS_MEDIA,
            json!({"type": "MEDIA_STATUS", "requestId": held, "status": [playing_at(media_session, 9.0)]}),
        );
        h.wait_until("device at 9 s", |s| s.position_secs() >= 9.0);
        h.settle();
        assert!(h.recorder.named("cast-restart").is_empty());
    }

    #[test]
    fn buffering_then_playing_later_is_not_a_seek() {
        let h = start(Setup::default());
        h.open_stream(1);
        let media_session = h.loaded_media_session();
        h.media(playing_at(media_session, 9.0));
        h.settle();
        h.media(json!({"mediaSessionId": media_session, "playerState": "BUFFERING", "currentTime": 10.0}));
        h.settle();
        std::thread::sleep(Duration::from_millis(2_000));
        h.media(playing_at(media_session, 10.5));
        h.settle();
        assert!(h.recorder.named("cast-restart").is_empty());
    }

    #[test]
    fn seek_back_across_a_boundary_restarts_the_current_track_at_its_start() {
        let h = start(Setup::default());
        let (media_session, _) = stream_with_boundary(&h);
        h.media(playing_at(media_session, 9.0));
        h.settle();
        h.media(playing_at(media_session, 12.0));
        h.recorder.wait_for("track-advanced");
        h.settle();
        h.media(playing_at(media_session, 4.0));
        assert_eq!(
            h.recorder.wait_for("cast-restart"),
            json!({"positionSecs": 0.0, "trackId": 5}),
            "the frontend can only restart the current track"
        );
    }

    #[test]
    fn a_status_older_than_the_pause_reply_is_not_a_remote_play() {
        let h = start(Setup::default());
        h.open_stream(1);
        let media_session = h.loaded_media_session();
        h.media(playing_at(media_session, 5.0));
        h.settle();
        {
            let mut d = h.device.lock().unwrap();
            d.stale_before_reply = Some(playing_at(media_session, 5.1));
            d.media = Some(paused_at(media_session, 5.2));
        }
        h.session.pause();
        h.wait_message("PAUSE");
        h.settle();
        assert!(h.recorder.named("cast-paused").is_empty());
    }

    #[test]
    fn a_head_request_counts_as_reaching_sone() {
        let h = start(Setup::default());
        h.device.lock().unwrap().hold_load = true;
        let load = h.open_stream(1);
        let url = load["media"]["contentId"].as_str().unwrap().to_owned();
        let status = h
            .runtime
            .block_on(async { http().head(url).send().await.unwrap().status() });
        assert_eq!(status, 200);
        h.fake.send(
            NS_MEDIA,
            json!({"type": "LOAD_FAILED", "requestId": load["requestId"]}),
        );
        assert_eq!(h.recorder.wait_for("cast-error")["kind"], "device_error");
    }

    #[test]
    fn connects_to_the_receiver_once() {
        let h = start(Setup::default());
        h.open_stream(1);
        assert_eq!(h.sent("CONNECT").len(), 2, "the receiver, then the app");
    }

    #[test]
    fn volume_goes_out_as_the_slider_value() {
        let h = start(Setup::default());
        h.session.set_volume(0.4);
        let set = payload_of(&h.wait_message("SET_VOLUME"));
        assert_eq!(set["volume"]["level"], json!(0.4));
    }

    /// The host of a LOAD's stream URL.
    fn host_of(load: &Value) -> String {
        let url = load["media"]["contentId"].as_str().unwrap_or("");
        let rest = url.strip_prefix("http://").unwrap_or(url);
        rest.split([':', '/']).next().unwrap_or("").to_owned()
    }

    fn path_of(load: &Value) -> String {
        let url = load["media"]["contentId"].as_str().unwrap();
        url[url.find("/cast/").unwrap()..].to_owned()
    }

    const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
    const LITERAL: &str = "127.0.0.1";

    /// This computer has a network name, and both public names work. Its
    /// mDNS name would resolve too, but is never offered.
    fn named() -> FakeResolver {
        FakeResolver {
            reverse: Some("studio.lan".into()),
            ..FakeResolver::default()
        }
        .resolving("studio.lan", Ipv4Addr::LOCALHOST)
        .resolving("studio.local", Ipv4Addr::LOCALHOST)
        .resolving("127-0-0-1.sslip.io", Ipv4Addr::LOCALHOST)
        .resolving("127-0-0-1.nip.io", Ipv4Addr::LOCALHOST)
    }

    fn resolving_with(resolver: FakeResolver) -> Setup {
        Setup {
            hosts: Arc::new(StreamHosts::new(Arc::new(resolver))),
            ..Setup::default()
        }
    }

    fn refusing(setup: Setup, hosts: &[&str]) -> Harness {
        let h = start(setup);
        h.device.lock().unwrap().refused_hosts = hosts.iter().map(|h| h.to_string()).collect();
        h
    }

    impl Harness {
        fn fail_at(&self, host: &str, failure: HostFailure) {
            self.device
                .lock()
                .unwrap()
                .failing_hosts
                .push((host.to_owned(), failure));
        }
    }

    fn load_hosts(h: &Harness) -> Vec<String> {
        h.sent("LOAD").iter().map(host_of).collect()
    }

    #[test]
    fn an_accepted_ip_literal_never_tries_a_name() {
        let resolver = Arc::new(named());
        let h = start(Setup {
            hosts: Arc::new(StreamHosts::new(Arc::clone(&resolver) as _)),
            ..Setup::default()
        });
        assert_eq!(host_of(&h.open_stream(1)), LITERAL);
        h.loaded_media_session();
        h.settle();
        assert_eq!(load_hosts(&h), [LITERAL]);
        assert!(
            resolver.asked.lock().unwrap().is_empty(),
            "nothing looked up"
        );
        assert_eq!(h.hosts.remembered("device-1", LOCAL), None);
    }

    #[test]
    fn a_refused_ip_literal_loads_through_the_next_name_and_remembers_it() {
        let h = refusing(resolving_with(named()), &[LITERAL]);
        let first = h.open_stream(1);
        let second = payload_of(&h.wait_message("LOAD"));
        assert_eq!(host_of(&first), LITERAL);
        assert_eq!(host_of(&second), "studio.lan");
        assert_eq!(path_of(&second), path_of(&first), "the same stream");
        h.loaded_media_session();
        h.settle();
        assert_eq!(load_hosts(&h), [LITERAL, "studio.lan"]);
        assert!(h.recorder.named("cast-error").is_empty());
        assert_eq!(
            h.hosts.remembered("device-1", LOCAL).as_deref(),
            Some("studio.lan")
        );
    }

    #[test]
    fn names_that_do_not_lead_here_are_not_offered() {
        let resolver = FakeResolver {
            reverse: Some("studio.lan".into()),
            ..FakeResolver::default()
        }
        .resolving("studio.lan", Ipv4Addr::new(172, 17, 0, 1))
        .resolving("127-0-0-1.nip.io", Ipv4Addr::LOCALHOST);
        let h = refusing(resolving_with(resolver), &[LITERAL]);
        h.open_stream(1);
        h.wait_message("LOAD");
        h.loaded_media_session();
        h.settle();
        assert_eq!(load_hosts(&h), [LITERAL, "127-0-0-1.nip.io"]);
        assert!(h.recorder.named("cast-error").is_empty());
    }

    /// The next host is tried after `failure` at the IP literal.
    fn moves_on_after(failure: HostFailure, mut setup: Setup) {
        setup.hosts = Arc::new(StreamHosts::new(Arc::new(named())));
        let h = start(setup);
        h.fail_at(LITERAL, failure);
        let first = h.open_stream(1);
        let second = payload_of(&h.wait_message("LOAD"));
        assert_eq!(host_of(&second), "studio.lan", "{failure:?}");
        assert_eq!(path_of(&second), path_of(&first), "{failure:?}");
        h.loaded_media_session();
        h.settle();
        assert_eq!(load_hosts(&h), [LITERAL, "studio.lan"], "{failure:?}");
        assert!(
            h.recorder.named("cast-error").is_empty(),
            "{failure:?}: {:?}",
            h.recorder.all()
        );
        assert_eq!(
            h.hosts.remembered("device-1", LOCAL).as_deref(),
            Some("studio.lan"),
            "{failure:?}"
        );
    }

    #[test]
    fn an_answered_load_that_fails_unfetched_moves_to_the_next_host() {
        moves_on_after(HostFailure::AnsweredThenRefused, Setup::default());
    }

    #[test]
    fn a_load_refused_after_a_request_tries_no_other_host() {
        let h = start(resolving_with(named()));
        h.device.lock().unwrap().hold_load = true;
        let load = h.open_stream(1);
        let url = load["media"]["contentId"].as_str().unwrap().to_owned();
        let status = h
            .runtime
            .block_on(async { http().head(url).send().await.unwrap().status() });
        assert_eq!(status, 200);
        h.fake.send(
            NS_MEDIA,
            json!({"type": "LOAD_FAILED", "requestId": load["requestId"]}),
        );
        assert_eq!(h.recorder.wait_for("cast-error")["kind"], "device_error");
        h.wait_message("STOP");
        assert_eq!(load_hosts(&h), [LITERAL]);
    }

    #[test]
    fn every_host_refused_is_unreachable() {
        let h = start(resolving_with(named()));
        h.device.lock().unwrap().refuse_load = true;
        h.open_stream(1);
        assert_eq!(
            h.recorder.wait_for("cast-error"),
            json!({"kind": "unreachable", "port": h.port, "trackId": 1, "positionSecs": 0.0}),
        );
        h.wait_message("STOP");
        assert_eq!(
            load_hosts(&h),
            [
                LITERAL,
                "studio.lan",
                "127-0-0-1.sslip.io",
                "127-0-0-1.nip.io"
            ]
        );
        assert_eq!(h.recorder.named("cast-error").len(), 1);
        assert_eq!(h.hosts.remembered("device-1", LOCAL), None);
    }

    #[test]
    fn the_remembered_host_goes_first_on_later_loads_and_sessions() {
        let h = refusing(resolving_with(named()), &[LITERAL]);
        h.open_stream(1);
        h.wait_message("LOAD");
        h.loaded_media_session();
        assert_eq!(host_of(&h.open_stream(2)), "studio.lan");
        h.loaded_media_session();
        h.settle();
        assert_eq!(load_hosts(&h), [LITERAL, "studio.lan", "studio.lan"]);

        let hosts = Arc::clone(&h.hosts);
        drop(h);
        let h = refusing(
            Setup {
                hosts,
                ..Setup::default()
            },
            &[LITERAL],
        );
        assert_eq!(host_of(&h.open_stream(3)), "studio.lan");
        h.loaded_media_session();
        h.settle();
        assert_eq!(load_hosts(&h), ["studio.lan"]);
    }

    #[test]
    fn a_remembered_host_that_is_refused_is_forgotten() {
        let setup = resolving_with(named());
        setup.hosts.remember("device-1", LOCAL, "studio.lan");
        let h = refusing(setup, &["studio.lan"]);
        assert_eq!(host_of(&h.open_stream(1)), "studio.lan");
        assert_eq!(host_of(&payload_of(&h.wait_message("LOAD"))), LITERAL);
        h.loaded_media_session();
        h.settle();
        assert_eq!(load_hosts(&h), ["studio.lan", LITERAL]);
        assert_eq!(h.hosts.remembered("device-1", LOCAL), None);
        assert!(h.recorder.named("cast-error").is_empty());
    }

    #[test]
    fn unanswered_loads_try_every_host_then_are_unreachable() {
        let mut setup = resolving_with(named());
        setup.timing.request = Duration::from_millis(200);
        setup.hosts.remember("device-1", LOCAL, "studio.lan");
        let h = start(setup);
        h.device.lock().unwrap().hold_load = true;
        h.open_stream(1);
        assert_eq!(h.recorder.wait_for("cast-error")["kind"], "unreachable");
        h.wait_message("STOP");
        assert_eq!(
            load_hosts(&h),
            [
                "studio.lan",
                LITERAL,
                "127-0-0-1.sslip.io",
                "127-0-0-1.nip.io"
            ]
        );
        assert_eq!(h.hosts.remembered("device-1", LOCAL), None);
    }

    #[test]
    fn a_remembered_host_never_fetched_through_is_forgotten() {
        let mut setup = resolving_with(named());
        setup.timing.reach = Duration::from_millis(200);
        setup.hosts.remember("device-1", LOCAL, "studio.lan");
        let h = start(setup);
        assert_eq!(host_of(&h.open_stream(1)), "studio.lan");
        assert_eq!(h.recorder.wait_for("cast-error")["kind"], "unreachable");
        assert_eq!(
            load_hosts(&h),
            [
                "studio.lan",
                LITERAL,
                "127-0-0-1.sslip.io",
                "127-0-0-1.nip.io"
            ]
        );
        assert_eq!(h.hosts.remembered("device-1", LOCAL), None);
    }

    #[test]
    fn any_error_reply_moves_to_the_next_host() {
        moves_on_after(HostFailure::Refused("INVALID_REQUEST"), Setup::default());
        moves_on_after(HostFailure::Refused("LOAD_CANCELLED"), Setup::default());
    }

    #[test]
    fn an_error_status_after_a_refusal_is_not_taken_for_the_next_host() {
        moves_on_after(HostFailure::RefusedThenError, Setup::default());
    }

    #[test]
    fn idle_unfetched_moves_to_the_next_host() {
        moves_on_after(HostFailure::Idle("ERROR"), Setup::default());
        moves_on_after(HostFailure::Idle("FINISHED"), Setup::default());
    }

    #[test]
    fn an_unanswered_load_moves_to_the_next_host() {
        let mut setup = Setup::default();
        setup.timing.request = Duration::from_millis(300);
        moves_on_after(HostFailure::Silent, setup);
    }

    #[test]
    fn no_media_session_unfetched_moves_to_the_next_host() {
        let mut setup = Setup::default();
        setup.timing.adopt = Duration::from_millis(300);
        moves_on_after(HostFailure::NoSession, setup);
    }

    #[test]
    fn a_stream_never_asked_for_in_time_moves_to_the_next_host() {
        let mut setup = resolving_with(named());
        setup.timing.reach = Duration::from_secs(1);
        let h = start(setup);
        h.open_stream(1);
        let second = payload_of(&h.wait_message("LOAD"));
        assert_eq!(host_of(&second), "studio.lan");
        h.asked_for(&second);
        h.loaded_media_session();
        std::thread::sleep(Duration::from_millis(1200));
        assert_eq!(load_hosts(&h), [LITERAL, "studio.lan"]);
        assert!(h.recorder.named("cast-error").is_empty());
        assert_eq!(
            h.hosts.remembered("device-1", LOCAL).as_deref(),
            Some("studio.lan")
        );
    }

    #[test]
    fn a_load_stopped_from_elsewhere_does_not_move_on() {
        let h = start(resolving_with(named()));
        h.fail_at(LITERAL, HostFailure::Idle("CANCELLED"));
        h.open_stream(1);
        assert_eq!(h.recorder.wait_for("cast-error"), json!({"kind": "closed"}));
        assert_eq!(load_hosts(&h), [LITERAL]);
    }

    #[test]
    fn an_error_after_the_stream_was_asked_for_tries_no_other_host() {
        let h = start(resolving_with(named()));
        let load = h.open_stream(1);
        h.asked_for(&load);
        h.media(idle(h.loaded_media_session(), "ERROR"));
        assert_eq!(h.recorder.wait_for("cast-error")["kind"], "device_error");
        h.wait_message("STOP");
        assert_eq!(load_hosts(&h), [LITERAL]);
    }

    #[test]
    fn every_host_failing_any_way_is_unreachable() {
        let h = start(resolving_with(named()));
        h.fail_at(LITERAL, HostFailure::AnsweredThenRefused);
        h.fail_at("studio.lan", HostFailure::Idle("ERROR"));
        h.fail_at("127-0-0-1.sslip.io", HostFailure::RefusedThenError);
        h.fail_at("127-0-0-1.nip.io", HostFailure::Refused("LOAD_FAILED"));
        h.open_stream(1);
        assert_eq!(
            h.recorder.wait_for("cast-error"),
            json!({"kind": "unreachable", "port": h.port, "trackId": 1, "positionSecs": 0.0}),
        );
        h.wait_message("STOP");
        assert_eq!(
            load_hosts(&h),
            [
                LITERAL,
                "studio.lan",
                "127-0-0-1.sslip.io",
                "127-0-0-1.nip.io"
            ]
        );
        assert_eq!(h.recorder.named("cast-error").len(), 1);
        assert_eq!(h.hosts.remembered("device-1", LOCAL), None);
    }

    #[test]
    fn no_host_is_tried_past_the_walk_limit() {
        let mut setup = resolving_with(named());
        setup.timing.request = Duration::from_millis(300);
        setup.timing.walk = Duration::from_millis(500);
        let h = start(setup);
        h.device.lock().unwrap().hold_load = true;
        let opened = Instant::now();
        h.open_stream(1);
        assert_eq!(h.recorder.wait_for("cast-error")["kind"], "unreachable");
        let took = opened.elapsed();
        h.wait_message("STOP");
        assert_eq!(load_hosts(&h), [LITERAL, "studio.lan"]);
        assert!(took < Duration::from_millis(900), "took {took:?}");
    }

    #[test]
    fn a_device_that_never_fetches_is_unreachable_without_names() {
        let resolver = Arc::new(named());
        let mut setup = Setup {
            hosts: Arc::new(StreamHosts::new(Arc::clone(&resolver) as _)),
            ..Setup::default()
        };
        setup.timing.reach = Duration::from_millis(500);
        setup.timing.quiet = Duration::from_millis(500);
        let h = start(setup);
        let opened = Instant::now();
        h.open_stream(1);
        assert_eq!(h.recorder.wait_for("cast-error")["kind"], "unreachable");
        let took = opened.elapsed();
        h.wait_message("STOP");
        assert_eq!(load_hosts(&h), [LITERAL]);
        assert!(
            resolver.asked.lock().unwrap().is_empty(),
            "nothing looked up"
        );
        assert!(took < Duration::from_millis(900), "took {took:?}");
    }

    #[test]
    fn unanswered_loads_stop_at_the_quiet_budget() {
        let mut setup = resolving_with(named());
        setup.timing.request = Duration::from_millis(400);
        setup.timing.quiet = Duration::from_secs(1);
        let h = start(setup);
        h.device.lock().unwrap().hold_load = true;
        let opened = Instant::now();
        h.open_stream(1);
        assert_eq!(h.recorder.wait_for("cast-error")["kind"], "unreachable");
        let took = opened.elapsed();
        h.wait_message("STOP");
        let hosts = load_hosts(&h);
        assert_eq!(hosts[..2], [LITERAL, "studio.lan"]);
        assert!(!hosts.contains(&"127-0-0-1.nip.io".to_owned()), "{hosts:?}");
        assert!(took < Duration::from_millis(1400), "took {took:?}");
    }

    #[test]
    fn no_name_is_looked_up_once_the_quiet_budget_is_spent() {
        let resolver = Arc::new(
            FakeResolver {
                reverse: Some("studio.lan".into()),
                delay: Duration::from_millis(150),
                ..FakeResolver::default()
            }
            .resolving("127-0-0-1.sslip.io", Ipv4Addr::LOCALHOST),
        );
        let mut setup = Setup {
            hosts: Arc::new(StreamHosts::new(Arc::clone(&resolver) as _)),
            ..Setup::default()
        };
        setup.timing.request = Duration::from_millis(300);
        setup.timing.quiet = Duration::from_millis(500);
        let h = start(setup);
        h.device.lock().unwrap().hold_load = true;
        h.open_stream(1);
        assert_eq!(h.recorder.wait_for("cast-error")["kind"], "unreachable");
        assert_eq!(load_hosts(&h), [LITERAL]);
        assert_eq!(
            *resolver.asked.lock().unwrap(),
            ["reverse 127.0.0.1", "studio.lan"]
        );
    }

    #[test]
    fn silence_at_a_name_after_a_refusal_ends_at_the_quiet_budget() {
        for silence in [None, Some(HostFailure::Silent)] {
            let mut setup = resolving_with(named());
            setup.timing.quiet = Duration::from_millis(800);
            setup.timing.grace = Duration::from_millis(300);
            let h = start(setup);
            h.fail_at(LITERAL, HostFailure::Refused("LOAD_FAILED"));
            if let Some(failure) = silence {
                h.fail_at("studio.lan", failure);
            }
            let opened = Instant::now();
            h.open_stream(1);
            assert_eq!(
                h.recorder.wait_for("cast-error"),
                json!({"kind": "unreachable", "port": h.port, "trackId": 1, "positionSecs": 0.0}),
                "{silence:?}"
            );
            let took = opened.elapsed();
            h.wait_message("STOP");
            assert_eq!(load_hosts(&h), [LITERAL, "studio.lan"], "{silence:?}");
            assert!(
                took >= Duration::from_millis(700) && took < Duration::from_millis(1200),
                "{silence:?}: took {took:?}"
            );
            assert_eq!(h.hosts.remembered("device-1", LOCAL), None);
        }
    }

    #[test]
    fn slow_refusals_walk_every_host_past_the_quiet_budget() {
        let mut setup = resolving_with(named());
        setup.timing.quiet = Duration::from_millis(250);
        let h = start(setup);
        h.device.lock().unwrap().hold_load = true;
        let refuse = |load: &Value| {
            std::thread::sleep(Duration::from_millis(150));
            h.fake.send(
                NS_MEDIA,
                json!({"type": "LOAD_FAILED", "requestId": load["requestId"]}),
            );
        };
        let mut load = h.open_stream(1);
        for _ in 0..3 {
            refuse(&load);
            load = payload_of(&h.wait_message("LOAD"));
        }
        refuse(&load);
        assert_eq!(
            h.recorder.wait_for("cast-error"),
            json!({"kind": "unreachable", "port": h.port, "trackId": 1, "positionSecs": 0.0}),
        );
        assert_eq!(
            load_hosts(&h),
            [
                LITERAL,
                "studio.lan",
                "127-0-0-1.sslip.io",
                "127-0-0-1.nip.io"
            ]
        );
    }

    fn s16_caps() -> gstreamer::Caps {
        gstreamer::Caps::builder("audio/x-raw")
            .field("format", "S16LE")
            .field("layout", "interleaved")
            .field("rate", 44_100i32)
            .field("channels", 2i32)
            .field("channel-mask", gstreamer::Bitmask::new(0x3))
            .build()
    }
}
