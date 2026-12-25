//! Notices when SONE's sound moves to another output.

use std::io::{self, BufRead, BufReader, ErrorKind, Read};
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::hub::{Equalizer, NO_DEVICE};
use super::output::{read_output, Reading, Snapshot};

/// From an event to reading, as events come in groups.
const SETTLE: Duration = Duration::from_millis(30);
const BETWEEN_READS: Duration = Duration::from_millis(100);
const RETRY: Duration = Duration::from_secs(2);
const LONGEST_RETRY: Duration = Duration::from_secs(30);
const STOP_LIMIT: Duration = Duration::from_millis(500);

pub trait Pactl: Send + 'static {
    /// `None` if the sound server doesn't answer.
    fn snapshot(&self) -> Option<Snapshot>;
    /// The lines of `pactl subscribe`. They end when there is no sound server; `None` is no
    /// `pactl`.
    fn subscribe(&self) -> Option<Box<dyn BufRead + Send>>;
    /// Ends every process and starts no more. Returns when they are gone, or after half a second.
    fn stop(&self);
}

/// `Event 'change' on sink #51`
pub fn relevant(event_line: &str) -> bool {
    let object = event_line
        .split_once(" on ")
        .and_then(|(_, object)| object.split_once(" #"));
    matches!(object, Some(("sink" | "sink-input" | "server" | "card", _)))
}

/// Tells the hub about every output SONE's sound moves to. Ends with the hub, or at once if there
/// is no `pactl`.
pub fn watch(p: impl Pactl, hub: Weak<Equalizer>) -> JoinHandle<()> {
    let (wake, wakes) = mpsc::channel();
    if let Some(hub) = hub.upgrade() {
        let wake = wake.clone();
        hub.wake_with(Box::new(move || {
            wake.send(Wake::Read).ok();
        }));
    }
    let watcher = Watcher {
        pactl: p,
        hub,
        wake,
        wakes,
        last: None,
        answered: false,
        read_at: None,
        retry: RETRY,
    };
    thread::Builder::new()
        .name("eq-watch".into())
        .spawn(|| watcher.run())
        .expect("failed to spawn eq-watch thread")
}

enum Wake {
    Read,
    /// The event stream ended.
    Ended,
}

struct Watcher<P> {
    pactl: P,
    hub: Weak<Equalizer>,
    wake: Sender<Wake>,
    wakes: Receiver<Wake>,
    last: Option<Reading>,
    /// A sound server did, since launch.
    answered: bool,
    read_at: Option<Instant>,
    retry: Duration,
}

impl<P: Pactl> Watcher<P> {
    fn run(mut self) {
        loop {
            let in_song = self.hub.upgrade().is_some_and(|hub| hub.expects_stream());
            let Some(events) = self.pactl.subscribe() else {
                log::info!("[eq] no pactl, so outputs can't be told apart");
                if let Some(hub) = self.hub.upgrade() {
                    hub.output_seen(None, false);
                }
                return;
            };
            self.forward(events);
            self.read();
            self.follow();
            if let Some(hub) = self.hub.upgrade().filter(|_| !self.answered) {
                hub.no_server_found(in_song);
                if !in_song && hub.expects_stream() {
                    continue;
                }
            }
            if !self.pause() {
                return;
            }
        }
    }

    fn forward(&self, events: Box<dyn BufRead + Send>) {
        let wake = self.wake.clone();
        thread::spawn(move || {
            // Changes before the subscription took effect have no event, and the first event of
            // any kind shows that it has. Reading causes some itself.
            let mut first = true;
            for line in events.lines().map_while(Result::ok) {
                if first || relevant(&line) {
                    wake.send(Wake::Read).ok();
                }
                first = false;
            }
            wake.send(Wake::Ended).ok();
        });
    }

    /// Reads after each group of events, until they end or the hub is gone.
    fn follow(&mut self) {
        while self.hub_lives() {
            let Ok(Wake::Read) = self.wakes.recv() else {
                return;
            };
            let mut at = Instant::now() + SETTLE;
            if let Some(last) = self.read_at {
                at = at.max(last + BETWEEN_READS);
            }
            loop {
                match self.wakes.recv_timeout(until(at)) {
                    Ok(Wake::Read) => {}
                    Ok(Wake::Ended) => return,
                    Err(_) => break,
                }
            }
            self.read();
        }
    }

    fn read(&mut self) {
        let snapshot = self.pactl.snapshot();
        let has_answered = snapshot.is_some();
        self.read_at = Some(Instant::now());
        let Some(hub) = self.hub.upgrade() else {
            return;
        };
        let reading = snapshot.and_then(|s| {
            self.retry = RETRY;
            self.answered = true;
            let moved_to = match &self.last {
                Some(last) => last.moved_to.clone(),
                None => hub.edit(|store| store.moved_to()),
            };
            let last = self.last.as_ref();
            read_output(
                &s,
                hub.sys(),
                last,
                moved_to.as_deref(),
                hub.expects_stream(),
            )
        });
        if let Some(r) = reading.as_ref().filter(|r| r.output.key != NO_DEVICE) {
            self.last = Some(r.clone());
        }
        hub.output_seen(reading, true);
        if has_answered {
            hub.server_answered();
        }
    }

    /// Waits for the sound server to come back, or for someone who wants to know now. False if
    /// the hub is gone.
    fn pause(&mut self) -> bool {
        let end = Instant::now() + self.retry;
        self.retry = longer(self.retry);
        while self.hub_lives() {
            match self.wakes.recv_timeout(until(end)) {
                Ok(Wake::Ended) => {}
                Ok(Wake::Read) => {
                    self.retry = RETRY;
                    break;
                }
                Err(_) => break,
            }
        }
        self.hub_lives()
    }

    /// To be checked before each wait: the hub wakes the watcher once when it goes.
    fn hub_lives(&self) -> bool {
        self.hub.strong_count() > 0
    }
}

fn until(at: Instant) -> Duration {
    at.saturating_duration_since(Instant::now())
}

fn longer(wait: Duration) -> Duration {
    (wait * 2).min(LONGEST_RETRY)
}

/// The real `pactl`, and its processes.
#[derive(Clone)]
pub struct SystemPactl {
    program: &'static str,
    running: Arc<Running>,
}

#[derive(Default)]
struct Running {
    processes: Mutex<Processes>,
    ended: Condvar,
}

#[derive(Default)]
struct Processes {
    stopped: bool,
    /// Not reaped yet, so none of these numbers can belong to another process.
    pids: Vec<u32>,
}

impl Running {
    fn lock(&self) -> MutexGuard<'_, Processes> {
        self.processes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

impl Default for SystemPactl {
    fn default() -> Self {
        Self {
            program: "pactl",
            running: Arc::default(),
        }
    }
}

impl SystemPactl {
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(self.program);
        command
            .args(args)
            .env("LC_ALL", "C")
            // Without a server, `pactl` would start this program as one.
            .env("PULSE_BINARY", "/dev/null")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        command
    }

    fn start(&self, mut command: Command) -> io::Result<Process> {
        let mut processes = self.running.lock();
        if processes.stopped {
            return Err(ErrorKind::Other.into());
        }
        let mut child = command.spawn()?;
        processes.pids.push(child.id());
        Ok(Process {
            out: child.stdout.take(),
            child,
            reaped: false,
            running: Arc::clone(&self.running),
        })
    }

    fn output(&self, args: &[&str]) -> Option<String> {
        let mut process = self.start(self.command(args)).ok()?;
        let mut out = Vec::new();
        process.read_to_end(&mut out).ok()?;
        process
            .reap()
            .then(|| String::from_utf8_lossy(&out).into_owned())
    }

    #[cfg(test)]
    fn pids(&self) -> Vec<u32> {
        self.running.lock().pids.clone()
    }
}

impl Pactl for SystemPactl {
    fn snapshot(&self) -> Option<Snapshot> {
        Some(Snapshot {
            info: self.output(&["info"])?,
            sinks: self.output(&["list", "sinks"])?,
            cards: self.output(&["list", "cards"])?,
            inputs: self.output(&["list", "sink-inputs"])?,
        })
    }

    /// The process also ends with the thread that calls this.
    fn subscribe(&self) -> Option<Box<dyn BufRead + Send>> {
        let mut command = self.command(&["subscribe"]);
        let parent = std::process::id();
        // SAFETY: only async-signal-safe calls, and nothing is allocated.
        unsafe {
            command.pre_exec(move || {
                let signal = libc::SIGKILL as libc::c_ulong;
                libc::prctl(libc::PR_SET_PDEATHSIG, signal);
                // SONE died before that, so no signal will come.
                if libc::getppid() as u32 != parent {
                    libc::_exit(1);
                }
                Ok(())
            });
        }
        match self.start(command) {
            Ok(process) => Some(Box::new(BufReader::new(process))),
            // A folder in PATH that can't be searched gives PermissionDenied.
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::PermissionDenied) => None,
            Err(_) => Some(Box::new(io::empty())),
        }
    }

    fn stop(&self) {
        let mut processes = self.running.lock();
        processes.stopped = true;
        for pid in &processes.pids {
            unsafe { libc::kill(*pid as libc::pid_t, libc::SIGKILL) };
        }
        let _ = self
            .running
            .ended
            .wait_timeout_while(processes, STOP_LIMIT, |p| !p.pids.is_empty());
    }
}

/// A running `pactl`. Dropping it ends it.
struct Process {
    child: Child,
    out: Option<ChildStdout>,
    reaped: bool,
    running: Arc<Running>,
}

impl Process {
    /// Waits for the end. True if it went well.
    fn reap(&mut self) -> bool {
        self.reaped = true;
        // Doesn't reap yet, so that `stop` can end the process meanwhile.
        unsafe {
            let mut info = std::mem::zeroed();
            let options = libc::WEXITED | libc::WNOWAIT;
            while libc::waitid(libc::P_PID, self.child.id(), &mut info, options) == -1
                && io::Error::last_os_error().kind() == ErrorKind::Interrupted
            {}
        }
        let mut processes = self.running.lock();
        let status = self.child.wait();
        processes.pids.retain(|pid| *pid != self.child.id());
        self.running.ended.notify_all();
        status.is_ok_and(|s| s.success())
    }
}

impl Read for Process {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.out.as_mut().map_or(Ok(0), |out| out.read(buf))
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if !self.reaped {
            self.child.kill().ok();
            self.reap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eq::hub::{EqState, Playing};
    use crate::eq::store::EqStore;
    use std::collections::VecDeque;
    use std::io::Read;
    use std::path::Path;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;
    use tempfile::TempDir;

    const VOLUME: &str = "Event 'change' on sink-input #7";
    const REMOVED: &str = "Event 'remove' on sink-input #7";
    const CREATED: &str = "Event 'new' on sink-input #8";
    const DEFAULT: &str = "Event 'change' on server #4294967295";

    /// A sound server with the sinks `one` (the default) and `two`, and what was asked of it.
    #[derive(Default)]
    struct Machine {
        default: &'static str,
        /// Index and sink of SONE's streams. Sink 0 is none.
        streams: Vec<(u32, u32)>,
        volume: u32,
        missing: bool,
        silent: bool,
        reads: Vec<Instant>,
        last_volume: u32,
        subscriptions: Vec<Instant>,
        stops: u32,
        feeds: VecDeque<mpsc::Receiver<String>>,
    }

    #[derive(Clone)]
    struct Fake(Arc<Mutex<Machine>>);

    /// Ends when the sending side is gone.
    struct Feed(mpsc::Receiver<String>);

    impl Read for Feed {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            let Ok(line) = self.0.recv() else {
                return Ok(0);
            };
            out[..line.len()].copy_from_slice(line.as_bytes());
            Ok(line.len())
        }
    }

    impl Pactl for Fake {
        fn snapshot(&self) -> Option<Snapshot> {
            let mut m = self.0.lock().unwrap();
            m.reads.push(Instant::now());
            m.last_volume = m.volume;
            if m.silent {
                return None;
            }
            let stream = |(index, sink): &(u32, u32)| {
                format!(
                    "Sink Input #{index}\n\tSink: {sink}\n\tCorked: no\n\tProperties:\n\t\t\
                     application.process.id = \"{}\"\n\n",
                    std::process::id()
                )
            };
            Some(Snapshot {
                info: format!("Server Name: pulseaudio\nDefault Sink: {}\n", m.default),
                sinks: "Sink #1\n\tName: one\n\tDescription: One\n\n\
                        Sink #2\n\tName: two\n\tDescription: Two\n\n\
                        Sink #3\n\tName: auto_null\n\tDescription: Dummy Output\n"
                    .into(),
                cards: String::new(),
                inputs: m.streams.iter().map(stream).collect(),
            })
        }

        fn subscribe(&self) -> Option<Box<dyn BufRead + Send>> {
            let mut m = self.0.lock().unwrap();
            m.subscriptions.push(Instant::now());
            if m.missing {
                return None;
            }
            Some(match m.feeds.pop_front() {
                Some(feed) => Box::new(std::io::BufReader::new(Feed(feed))),
                None => Box::new(std::io::empty()),
            })
        }

        fn stop(&self) {
            self.0.lock().unwrap().stops += 1;
        }
    }

    struct Rig {
        _dir: TempDir,
        hub: Arc<Equalizer>,
        fake: Fake,
        /// Every output the hub was on, and since when.
        outputs: Arc<Mutex<Vec<(String, Instant)>>>,
    }

    impl Rig {
        fn new(streams: &[(u32, u32)]) -> Self {
            Self::with(streams, |_| {})
        }

        fn with(streams: &[(u32, u32)], saved: impl FnOnce(&mut EqStore)) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let mut store = EqStore::open(dir.path().join("equalizer.json"));
            saved(&mut store);
            let outputs = Arc::new(Mutex::new(Vec::new()));
            let on_change = {
                let outputs = Arc::clone(&outputs);
                move |s: EqState| {
                    let mut outputs = outputs.lock().unwrap();
                    let last = outputs.last().map(|(key, _): &(String, _)| key.as_str());
                    if last.unwrap_or_default() != s.current.key {
                        outputs.push((s.current.key, Instant::now()));
                    }
                }
            };
            let (sys, proc) = (dir.path().join("sys"), dir.path().join("proc"));
            Self {
                hub: Equalizer::new(store, sys, proc, Box::new(on_change)),
                _dir: dir,
                fake: Fake(Arc::new(Mutex::new(Machine {
                    default: "one",
                    streams: streams.into(),
                    ..Machine::default()
                }))),
                outputs,
            }
        }

        fn server(&self) -> std::sync::MutexGuard<'_, Machine> {
            self.fake.0.lock().unwrap()
        }

        fn feed(&self) -> mpsc::Sender<String> {
            let (tx, rx) = mpsc::channel();
            self.server().feeds.push_back(rx);
            tx
        }

        /// Watching, with the first readings behind it.
        fn watch(&self) -> (mpsc::Sender<String>, JoinHandle<()>) {
            let events = self.feed();
            let thread = watch(self.fake.clone(), Arc::downgrade(&self.hub));
            say(&events, "Event 'new' on client #9");
            self.settle();
            assert!(!self.server().reads.is_empty(), "never read");
            (events, thread)
        }

        fn settle(&self) {
            thread::sleep(Duration::from_millis(300));
        }

        fn output(&self) -> String {
            self.hub.state().current.key
        }

        fn history(&self) -> Vec<String> {
            let outputs = self.outputs.lock().unwrap();
            outputs.iter().map(|(key, _)| key.clone()).collect()
        }
    }

    fn say(events: &mpsc::Sender<String>, line: &str) {
        events.send(format!("{line}\n")).unwrap();
    }

    #[track_caller]
    fn eventually(what: &str, limit: Duration, done: impl Fn() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < limit, "{what} took too long");
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn relevant_events() {
        for yes in [
            "Event 'change' on sink #51",
            "Event 'new' on sink-input #120",
            "Event 'change' on server #4294967295",
            "Event 'remove' on card #42",
        ] {
            assert!(relevant(yes), "{yes}");
        }
        for no in [
            "Event 'new' on client #7",
            "Event 'change' on source #52",
            "Event 'new' on source-output #9",
            "Event 'remove' on module #3",
            "Event 'change' on sink",
            "sink #1",
            "",
        ] {
            assert!(!relevant(no), "{no}");
        }
    }

    #[test]
    fn bursts_are_combined() {
        let rig = Rig::new(&[(7, 1)]);
        let (events, _thread) = rig.watch();
        rig.server().reads.clear();
        let start = Instant::now();
        for volume in 1..=200 {
            rig.server().volume = volume;
            say(&events, VOLUME);
            thread::sleep(until(start + volume * Duration::from_micros(500)));
        }
        rig.settle();
        let m = rig.server();
        assert!((1..=3).contains(&m.reads.len()), "{} reads", m.reads.len());
        assert_eq!(m.last_volume, 200);
    }

    /// Every reading causes client events, so reacting to them would never end.
    #[test]
    fn other_events_read_nothing() {
        let rig = Rig::new(&[(7, 1)]);
        let (events, _thread) = rig.watch();
        let before = rig.server().reads.len();
        say(&events, "Event 'new' on client #10");
        say(&events, "Event 'change' on source #1");
        rig.settle();
        assert_eq!(rig.server().reads.len(), before);
    }

    #[test]
    fn a_change_arrives_quickly() {
        let rig = Rig::new(&[(7, 1)]);
        rig.hub.set_playing(Playing::Normal);
        let (events, _thread) = rig.watch();
        assert_eq!(rig.output(), "sink:one");

        rig.server().streams = vec![(7, 2)];
        let moved = Instant::now();
        say(&events, VOLUME);
        eventually("the change", Duration::from_secs(5), || {
            rig.output() == "sink:two"
        });
        let seen = rig.outputs.lock().unwrap().last().unwrap().1;
        assert!(seen - moved < Duration::from_millis(250));
    }

    #[test]
    fn a_skip_is_not_an_output_change() {
        let rig = Rig::new(&[(7, 2)]);
        rig.hub.set_playing(Playing::Normal);
        let (events, _thread) = rig.watch();
        rig.server().streams.clear();
        say(&events, REMOVED);
        rig.settle();
        for playing in [Playing::Nothing, Playing::Normal] {
            rig.hub.set_playing(playing);
            rig.settle();
        }
        for streams in [vec![(7, 2), (8, 0)], vec![(7, 2), (8, 2)], vec![(8, 2)]] {
            rig.server().streams = streams;
            say(&events, CREATED);
            rig.settle();
        }
        assert!(rig.server().reads.len() >= 6);
        assert_eq!(rig.history(), ["sink:two"]);
    }

    #[test]
    fn a_restarted_server_is_followed() {
        let rig = Rig::new(&[]);
        let (events, _thread) = rig.watch();
        let _again = rig.feed();
        rig.server().reads.clear();
        rig.server().default = "two";
        let ended = Instant::now();
        drop(events);
        eventually("subscribing", Duration::from_secs(5), || {
            rig.server().subscriptions.len() == 2
        });
        let wait = rig.server().subscriptions[1] - ended;
        assert!(wait >= Duration::from_secs(2), "{wait:?}");
        assert!(wait < Duration::from_millis(2500), "{wait:?}");
        rig.settle();
        assert_eq!(rig.server().reads.len(), 1);
        assert_eq!(rig.output(), "sink:two");
    }

    #[test]
    fn no_pactl() {
        let rig = Rig::new(&[]);
        rig.server().missing = true;
        let thread = watch(rig.fake.clone(), Arc::downgrade(&rig.hub));
        thread.join().unwrap();
        let state = rig.hub.state();
        assert_eq!(state.current.key, "default");
        assert!(!state.can_tell_outputs);
        assert_eq!(rig.server().subscriptions.len(), 1);
        assert_eq!(rig.server().reads.len(), 0);
    }

    #[test]
    fn without_a_server_all_outputs_share_one_setting() {
        let rig = Rig::with(&[(7, 2)], |store| {
            store.set_taste("default", [1.0, 0.0, 0.0, 0.0, 0.0]);
        });
        rig.server().silent = true;
        let _thread = watch(rig.fake.clone(), Arc::downgrade(&rig.hub));
        rig.settle();
        assert_eq!(rig.output(), "default");
        assert!(!rig.hub.state().can_tell_outputs);

        rig.hub.set_playing(Playing::Normal);
        rig.settle();
        assert_eq!(rig.output(), "default");
        assert!(rig.hub.normal_slot().is_active());
        // From now on, no song starts without it.
        for playing in [Playing::Nothing, Playing::Normal] {
            rig.hub.set_playing(playing);
            assert_eq!(rig.output(), "default");
            assert!(rig.hub.normal_slot().is_active());
        }

        let _events = rig.feed();
        rig.server().silent = false;
        rig.hub.set_playing(Playing::Nothing);
        rig.settle();
        assert_eq!(rig.output(), "sink:two");
        assert!(rig.hub.state().can_tell_outputs);
        assert!(!rig.hub.normal_slot().is_active());
    }

    #[test]
    fn a_running_server_never_gives_the_shared_setting() {
        let shared = |store: &mut EqStore| store.set_taste("default", [1.0; 5]);
        // It doesn't answer at once, and then has no stream yet.
        let rig = Rig::with(&[], shared);
        rig.server().silent = true;
        rig.hub.set_playing(Playing::Normal);
        let (events, _thread) = rig.watch();
        rig.server().silent = false;
        say(&events, CREATED);
        rig.settle();
        assert_eq!(rig.output(), "");
        rig.server().streams = vec![(7, 2)];
        say(&events, CREATED);
        rig.settle();
        assert_eq!(rig.history(), ["sink:two"]);

        // Once it has answered, its end is only a restart.
        let rig = Rig::with(&[], shared);
        rig.hub.set_playing(Playing::Normal);
        let (events, _thread) = rig.watch();
        rig.server().silent = true;
        drop(events);
        rig.settle();
        assert_eq!(rig.output(), "");
    }

    #[test]
    fn a_song_that_starts_during_the_search_does_not_wait() {
        let rig = Rig::new(&[]);
        rig.server().silent = true;
        let (events, _thread) = rig.watch();
        rig.hub.set_playing(Playing::Normal);
        rig.settle();
        drop(events);
        eventually("the shared setting", Duration::from_secs(1), || {
            rig.output() == "default"
        });
    }

    #[test]
    fn a_server_without_a_device_ends_the_shared_setting() {
        let rig = Rig::new(&[]);
        rig.server().silent = true;
        rig.server().default = "auto_null";
        let _thread = watch(rig.fake.clone(), Arc::downgrade(&rig.hub));
        rig.settle();
        assert_eq!(rig.output(), "default");
        let _events = rig.feed();
        rig.server().silent = false;
        eventually("the server", Duration::from_secs(4), || rig.output() == "");

        // A song that plays without the server goes on as before.
        let rig = Rig::new(&[]);
        rig.server().silent = true;
        rig.server().default = "auto_null";
        rig.hub.set_playing(Playing::Normal);
        let _thread = watch(rig.fake.clone(), Arc::downgrade(&rig.hub));
        rig.settle();
        let _events = rig.feed();
        rig.server().silent = false;
        eventually("asking again", Duration::from_secs(4), || {
            rig.server().subscriptions.len() == 2
        });
        rig.settle();
        assert_eq!(rig.output(), "default");
        rig.hub.set_playing(Playing::Nothing);
        rig.settle();
        assert_eq!(rig.output(), "");
    }

    /// Playing can start the server.
    #[test]
    fn the_first_song_looks_for_a_server_again() {
        let rig = Rig::with(&[], |store| store.set_taste("default", [1.0; 5]));
        rig.server().silent = true;
        let _thread = watch(rig.fake.clone(), Arc::downgrade(&rig.hub));
        rig.settle();
        assert_eq!(rig.output(), "default");
        let _events = rig.feed();
        rig.server().silent = false;
        rig.server().streams = vec![(7, 2)];
        rig.outputs.lock().unwrap().clear();
        rig.hub.set_playing(Playing::Normal);
        rig.settle();
        assert_eq!(rig.history(), ["sink:two"]);
    }

    #[test]
    fn a_missing_server_is_asked_less_and_less() {
        let mut waits = vec![RETRY];
        for _ in 0..5 {
            waits.push(longer(*waits.last().unwrap()));
        }
        assert_eq!(waits, [2, 4, 8, 16, 30, 30].map(Duration::from_secs));

        let rig = Rig::new(&[]);
        rig.server().silent = true;
        let _thread = watch(rig.fake.clone(), Arc::downgrade(&rig.hub));
        thread::sleep(Duration::from_secs(5));
        assert_eq!(rig.server().subscriptions.len(), 2);
    }

    #[test]
    fn an_answer_makes_the_next_wait_short_again() {
        let rig = Rig::new(&[]);
        rig.server().silent = true;
        let _thread = watch(rig.fake.clone(), Arc::downgrade(&rig.hub));
        rig.settle();
        let events = rig.feed();
        rig.server().silent = false;
        eventually("the server", Duration::from_secs(3), || {
            rig.output() == "sink:one"
        });
        drop(events);
        eventually("subscribing", Duration::from_secs(3), || {
            rig.server().subscriptions.len() == 3
        });
    }

    #[test]
    fn playing_ends_the_wait_for_a_server() {
        let rig = Rig::new(&[]);
        rig.server().silent = true;
        let _thread = watch(rig.fake.clone(), Arc::downgrade(&rig.hub));
        rig.settle();
        let _events = rig.feed();
        rig.server().silent = false;
        rig.server().streams = vec![(7, 2)];
        rig.hub.set_playing(Playing::Normal);
        eventually("subscribing", Duration::from_millis(500), || {
            rig.output() == "sink:two"
        });
    }

    #[test]
    fn asking_ends_the_wait_for_a_server() {
        let rig = Rig::new(&[]);
        rig.server().silent = true;
        rig.hub.ensure_watching_with(rig.fake.clone());
        rig.settle();
        let _events = rig.feed();
        rig.server().silent = false;
        assert_eq!(rig.server().subscriptions.len(), 1);
        rig.hub.ensure_watching_with(rig.fake.clone());
        eventually("subscribing", Duration::from_millis(500), || {
            rig.output() == "sink:one"
        });
        assert_eq!(rig.server().subscriptions.len(), 2);
    }

    #[test]
    fn asking_makes_the_next_wait_short_again() {
        let rig = Rig::new(&[]);
        rig.server().silent = true;
        rig.hub.ensure_watching_with(rig.fake.clone());
        rig.settle();
        rig.hub.ensure_watching_with(rig.fake.clone());
        eventually("subscribing", Duration::from_secs(3), || {
            rig.server().subscriptions.len() == 3
        });
    }

    #[test]
    fn watching_starts_once_and_later_calls_read_again() {
        let rig = Rig::new(&[]);
        let events = rig.feed();
        rig.hub.ensure_watching_with(rig.fake.clone());
        say(&events, "Event 'new' on client #9");
        rig.settle();
        assert_eq!(rig.output(), "sink:one");
        let before = rig.server().reads.len();

        // Without an event, as when PipeWire moves a paused stream.
        rig.server().default = "two";
        rig.settle();
        assert_eq!(rig.server().reads.len(), before);
        rig.hub.ensure_watching_with(rig.fake.clone());
        rig.settle();
        assert_eq!(rig.output(), "sink:two");
        assert_eq!(rig.server().reads.len(), before + 1);
        assert_eq!(rig.server().subscriptions.len(), 1);

        assert_eq!(rig.server().stops, 0);
        rig.hub.stop_watching();
        assert_eq!(rig.server().stops, 1);
    }

    #[test]
    fn the_state_alone_starts_nothing() {
        let rig = Rig::new(&[]);
        let _events = rig.feed();
        let state = |watch| rig.hub.state_with(watch, rig.fake.clone());
        // Someone who never opens the equalizer, but plays music.
        for playing in [Playing::Normal, Playing::Nothing] {
            assert_eq!(state(false).current.key, "");
            rig.hub.set_playing(playing);
        }
        rig.settle();
        assert_eq!(rig.server().subscriptions.len(), 0);
        assert_eq!(rig.server().reads.len(), 0);

        state(true);
        state(true);
        rig.settle();
        assert_eq!(rig.server().subscriptions.len(), 1);
        assert_eq!(state(false).current.key, "sink:one");

        // It goes on, but isn't asked to look again.
        let before = rig.server().reads.len();
        rig.server().default = "two";
        state(false);
        rig.settle();
        assert_eq!(rig.server().reads.len(), before);
        assert_eq!(rig.server().stops, 0);
        state(true);
        rig.settle();
        assert_eq!(state(false).current.key, "sink:two");
        assert_eq!(rig.server().subscriptions.len(), 1);
    }

    #[test]
    fn after_stopping_nothing_starts() {
        let rig = Rig::new(&[]);
        let _events = rig.feed();
        rig.hub.stop_watching();
        rig.hub.ensure_watching_with(rig.fake.clone());
        rig.settle();
        assert_eq!(rig.server().subscriptions.len(), 0);
        assert_eq!(rig.server().reads.len(), 0);
    }

    #[test]
    fn a_change_before_the_first_event_is_not_missed() {
        let rig = Rig::new(&[]);
        let events = rig.feed();
        let _thread = watch(rig.fake.clone(), Arc::downgrade(&rig.hub));
        rig.settle();
        assert_eq!(rig.output(), "sink:one");
        rig.server().default = "two";
        say(&events, "Event 'new' on client #9");
        rig.settle();
        assert_eq!(rig.output(), "sink:two");
    }

    #[test]
    fn starting_and_stopping_read_without_an_event() {
        let rig = Rig::new(&[(7, 2)]);
        rig.hub.set_playing(Playing::Normal);
        let (events, _thread) = rig.watch();
        rig.server().streams = vec![(7, 1)];
        say(&events, VOLUME);
        rig.settle();

        // The stream is gone before the hub knows that the music stopped.
        rig.server().streams.clear();
        rig.server().default = "two";
        say(&events, DEFAULT);
        rig.settle();
        assert_eq!(rig.output(), "sink:one");
        rig.hub.set_playing(Playing::Nothing);
        rig.settle();
        assert_eq!(rig.output(), "sink:two");

        rig.server().streams = vec![(8, 1)];
        rig.hub.set_playing(Playing::Normal);
        rig.settle();
        assert_eq!(rig.output(), "sink:one");

        let before = rig.server().reads.len();
        rig.hub.set_playing(Playing::Normal);
        rig.settle();
        assert_eq!(rig.server().reads.len(), before);
    }

    #[test]
    fn where_the_user_moved_sone_is_remembered() {
        let rig = Rig::with(&[], |store| {
            store.set_taste("sink:two", [1.0, 0.0, 0.0, 0.0, 0.0]);
            store.set_moved_to(Some("two".into()));
        });
        let (events, _thread) = rig.watch();
        assert_eq!(rig.history(), ["sink:two"]);
        assert_eq!(rig.hub.edit(|s| s.moved_to()).as_deref(), Some("two"));
        say(&events, DEFAULT);
        rig.settle();
        assert_eq!(rig.history(), ["sink:two"]);
    }

    #[test]
    fn a_moment_without_a_device_forgets_nothing() {
        let rig = Rig::new(&[(7, 2)]);
        rig.hub.set_playing(Playing::Normal);
        let (events, _thread) = rig.watch();
        rig.server().default = "auto_null";
        rig.server().streams = vec![(7, 3)];
        say(&events, DEFAULT);
        rig.settle();

        rig.server().default = "one";
        rig.server().streams.clear();
        rig.hub.set_playing(Playing::Nothing);
        rig.settle();
        assert_eq!(rig.history(), ["sink:two"]);
    }

    #[test]
    fn it_ends_with_the_hub() {
        let rig = Rig::new(&[]);
        let (_events, thread) = rig.watch();
        let fake = rig.fake.clone();
        drop(rig);
        eventually("the end", Duration::from_secs(1), || thread.is_finished());
        assert_eq!(fake.0.lock().unwrap().subscriptions.len(), 1);

        let rig = Rig::new(&[]);
        let waiting = watch(rig.fake.clone(), Arc::downgrade(&rig.hub));
        rig.settle();
        drop(rig);
        eventually("the end", Duration::from_secs(1), || waiting.is_finished());
    }

    /// `yes subscribe` prints a line again and again until it is ended.
    fn endless() -> SystemPactl {
        SystemPactl {
            program: "yes",
            ..SystemPactl::default()
        }
    }

    fn exists(pid: u32) -> bool {
        Path::new(&format!("/proc/{pid}")).exists()
    }

    /// Ended, but perhaps not reaped.
    fn ended(pid: u32) -> bool {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"));
        stat.map_or(true, |s| s.contains(") Z "))
    }

    fn only_child(pactl: &SystemPactl) -> u32 {
        let pids = pactl.pids();
        assert_eq!(pids.len(), 1);
        pids[0]
    }

    #[test]
    fn a_missing_program_is_told_from_a_missing_server() {
        let pactl = |program| SystemPactl {
            program,
            ..SystemPactl::default()
        };
        assert!(pactl("sone-no-such-program").subscribe().is_none());
        let mut nothing = String::new();
        let mut events = pactl("false").subscribe().unwrap();
        events.read_to_string(&mut nothing).unwrap();
        assert_eq!(nothing, "");
        assert!(pactl("false").snapshot().is_none());
        assert_eq!(pactl("echo").snapshot().unwrap().sinks, "list sinks\n");
    }

    #[test]
    fn no_process_is_left_behind() {
        let pactl = endless();
        let mut events = pactl.subscribe().unwrap();
        let mut line = String::new();
        events.read_line(&mut line).unwrap();
        assert_eq!(line, "subscribe\n");
        let pid = only_child(&pactl);
        assert!(exists(pid));
        let dropping = thread::spawn(move || drop(events));
        eventually("the end", Duration::from_secs(2), || dropping.is_finished());
        assert!(!exists(pid));
        assert!(pactl.pids().is_empty());
    }

    #[test]
    fn the_process_ends_with_the_thread_that_started_it() {
        let pactl = endless();
        let events = thread::spawn({
            let pactl = pactl.clone();
            move || pactl.subscribe().unwrap()
        })
        .join()
        .unwrap();
        let pid = only_child(&pactl);
        eventually("the end", Duration::from_secs(2), || ended(pid));
        drop(events);
        assert!(!exists(pid));
    }

    #[test]
    fn stopping_ends_what_runs_and_starts_nothing_new() {
        let pactl = endless();
        let events = pactl.subscribe().unwrap();
        let pid = only_child(&pactl);
        let reader = thread::spawn(move || {
            let mut events = events;
            std::io::copy(&mut events, &mut std::io::sink()).unwrap();
        });
        let start = Instant::now();
        pactl.stop();
        assert!(start.elapsed() < Duration::from_millis(400));
        assert!(!exists(pid));
        eventually("the end", Duration::from_secs(2), || reader.is_finished());

        // One line, as `yes` never stops writing.
        let mut line = String::new();
        pactl.subscribe().unwrap().read_line(&mut line).unwrap();
        assert_eq!(line, "");
        assert!(pactl.pids().is_empty());
    }
}
