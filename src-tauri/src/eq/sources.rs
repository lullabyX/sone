//! Headphone presets from AutoEq and OPRA: downloads the lists and keeps a copy.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use flate2::write::GzDecoder;
use futures_util::future::join_all;
use reqwest::header::{ACCEPT_ENCODING, CONTENT_ENCODING, USER_AGENT};
use reqwest::StatusCode;
use tokio::sync::watch;
use tokio::task::spawn_blocking;

use super::filter::Band;
use super::lists::{
    is_below_results, parse_index, parse_opra, parse_recommended, server, AutoEqRow, Lists, OpraRow,
};
use super::parse::parse_preset;
use super::EqError;
use crate::proxy_http::ProxiedHttp;
use crate::settings_store::write_atomic;

const AUTOEQ: &str = "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/";
/// The version this was tested with.
const AUTOEQ_PINNED: &str = "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/7ae0f56d53074872b028649617a22bbb4232feb7/results/";
const OPRA: &str = "https://opra.roonlabs.net/database_v1.jsonl";
const OPRA_BACKUP: &str =
    "https://raw.githubusercontent.com/opra-project/OPRA/main/dist/database_v1.jsonl";

const MB: usize = 1024 * 1024;
const PRESET_MAX_BYTES: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);
const OPRA_TIMEOUT: Duration = Duration::from_secs(120);
/// Without any data, also while connecting.
const SILENCE: Duration = Duration::from_secs(10);

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// No file takes this long to write.
const LEFTOVER_AGE: Duration = Duration::from_secs(60 * 60);
/// Between two attempts to get a list while there is something to search.
const PAUSE: Duration = Duration::from_secs(5 * 60);

pub(super) fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Where the preset with this path is below `base`.
fn address(base: &str, path: &str) -> Option<String> {
    let name = path.rsplit('/').next()?;
    let parts: Vec<_> = path.split('/').map(encode).collect();
    is_below_results(path).then(|| {
        let folder = parts.join("/");
        format!(
            "{base}{folder}/{}",
            encode(&format!("{name} ParametricEQ.txt"))
        )
    })
}

/// Also the place of the list in `Config::lists` and `State::copies`.
#[derive(Clone, Copy)]
enum Kind {
    Index,
    Recommended,
    Opra,
}

const KINDS: [Kind; 3] = [Kind::Index, Kind::Recommended, Kind::Opra];

struct List {
    url: String,
    backup: String,
    /// The backup is then only for those who have no copy yet.
    backup_is_older: bool,
    file: &'static str,
    min_rows: usize,
    max_bytes: usize,
    timeout: Duration,
}

struct Config {
    lists: [List; 3],
    presets: String,
    pinned_presets: String,
    /// The longest wait for the next piece of an answer.
    silence: Duration,
}

impl Config {
    fn real() -> Self {
        let autoeq = |name, file, min_rows| List {
            url: format!("{AUTOEQ}{name}"),
            backup: format!("{AUTOEQ_PINNED}{name}"),
            backup_is_older: true,
            file,
            min_rows,
            max_bytes: 4 * MB,
            timeout: TIMEOUT,
        };
        Self {
            lists: [
                autoeq("INDEX.md", "autoeq_index.md", 6000),
                autoeq("README.md", "autoeq_recommended.md", 4000),
                List {
                    url: OPRA.into(),
                    backup: OPRA_BACKUP.into(),
                    backup_is_older: false,
                    file: "opra.jsonl",
                    min_rows: 1000,
                    max_bytes: 40 * MB,
                    timeout: OPRA_TIMEOUT,
                },
            ],
            presets: AUTOEQ.into(),
            pinned_presets: AUTOEQ_PINNED.into(),
            silence: SILENCE,
        }
    }
}

enum Rows {
    Index(Vec<AutoEqRow>),
    Recommended(Vec<String>),
    Opra(Vec<OpraRow>),
}

/// Why a download wasn't used. For the log.
#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error("blocked by the proxy settings")]
    Blocked,
    #[error("no complete answer: {0}")]
    NoAnswer(String),
    #[error("the server said {0}")]
    Status(StatusCode),
    #[error("unusable: {0}")]
    Unusable(String),
}

impl Failure {
    fn is_missing(&self) -> bool {
        matches!(self, Self::Status(StatusCode::NOT_FOUND | StatusCode::GONE))
    }
}

fn unusable(why: impl ToString) -> Failure {
    Failure::Unusable(why.to_string())
}

/// Leaves out the address: it can contain the name of the headphones.
fn no_answer(error: reqwest::Error) -> Failure {
    let error = error.without_url();
    let mut text = error.to_string();
    let mut source = std::error::Error::source(&error);
    while let Some(cause) = source {
        text.push_str(&format!(": {cause}"));
        source = cause.source();
    }
    Failure::NoAnswer(text)
}

/// Refuses to grow beyond `max`.
struct Limited {
    bytes: Vec<u8>,
    max: usize,
}

impl Write for Limited {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.max - self.bytes.len() {
            return Err(io::Error::other("too large"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

enum Body {
    Plain(Limited),
    Gzip(GzDecoder<Limited>),
}

impl Body {
    fn new(encoding: Option<&[u8]>, max: usize) -> Result<Self, Failure> {
        let limited = Limited {
            bytes: Vec::new(),
            max,
        };
        match encoding.map(<[u8]>::to_ascii_lowercase).as_deref() {
            None | Some(b"" | b"identity") => Ok(Self::Plain(limited)),
            Some(b"gzip" | b"x-gzip") => Ok(Self::Gzip(GzDecoder::new(limited))),
            Some(_) => Err(unusable("unknown compression")),
        }
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self {
            Self::Plain(limited) => limited.write_all(bytes),
            Self::Gzip(decoder) => decoder.write_all(bytes),
        }
    }

    fn finish(self) -> io::Result<Vec<u8>> {
        match self {
            Self::Plain(limited) => Ok(limited.bytes),
            Self::Gzip(decoder) => decoder.finish().map(|limited| limited.bytes),
        }
    }
}

type Answer = Result<Arc<Lists>, EqError>;

#[derive(Default)]
struct State {
    lists: Arc<Lists>,
    /// What a refresh took out of the index. Someone may still be looking at the old one.
    former: Vec<AutoEqRow>,
    copies: [Held; 3],
    cache_read: bool,
    /// There is something to search, and the first download isn't still adding to it.
    ready: bool,
    /// Loading or refreshing; `None` inside until there is an answer.
    job: Option<watch::Receiver<Option<Answer>>>,
}

/// What is known about one of the lists.
#[derive(Default)]
struct Held {
    /// When it was downloaded. `None` if there is none.
    from: Option<SystemTime>,
    /// When the last attempt to download it ended.
    tried: Option<Instant>,
}

impl State {
    fn put(&mut self, kind: Kind, rows: Rows, from: SystemTime) {
        self.copies[kind as usize].from = Some(from);
        let lists = Arc::make_mut(&mut self.lists);
        match rows {
            Rows::Index(rows) => {
                let old = std::mem::replace(&mut lists.index, rows);
                let paths: HashSet<_> = lists.index.iter().map(|r| &r.path).collect();
                let gone = old.into_iter().filter(|r| !paths.contains(&r.path));
                self.former.extend(gone);
            }
            Rows::Recommended(rows) => lists.recommended = rows,
            Rows::Opra(rows) => lists.opra = rows,
        }
        // The recommendations have no headphones of their own.
        let is_missing = |kind: Kind| self.copies[kind as usize].from.is_none();
        lists.incomplete = is_missing(Kind::Index) || is_missing(Kind::Opra);
    }

    fn is_searchable(&self) -> bool {
        !self.lists.index.is_empty() || !self.lists.opra.is_empty()
    }

    fn pause(&self) -> Duration {
        if self.ready {
            PAUSE
        } else {
            Duration::ZERO
        }
    }

    /// The lists that are missing or old and weren't tried a moment ago.
    fn due(&self) -> Vec<Kind> {
        let is_due = |kind: &Kind| {
            let copy = &self.copies[*kind as usize];
            copy.from.is_none_or(is_old) && copy.tried.is_none_or(|at| at.elapsed() >= self.pause())
        };
        KINDS.into_iter().filter(is_due).collect()
    }
}

fn is_old(from: SystemTime) -> bool {
    // The clock may have been wrong, so a time far in the future counts too.
    from.elapsed().unwrap_or_else(|e| e.duration()) > MAX_AGE
}

/// By its age: in a sandbox the number in the name says nothing about other processes.
fn is_abandoned(file: &fs::DirEntry) -> bool {
    let changed = file.metadata().and_then(|about| about.modified());
    changed.is_ok_and(|at| at.elapsed().unwrap_or_else(|e| e.duration()) > LEFTOVER_AGE)
}

struct Inner {
    http: ProxiedHttp,
    config: Config,
    dir: PathBuf,
    /// Never held while waiting for anything.
    state: Mutex<State>,
    /// One for each list, held while it is downloaded.
    downloading: [tokio::sync::Mutex<()>; 3],
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn get(&self, url: &str, max: usize, timeout: Duration) -> Result<String, Failure> {
        let silence = self.config.silence;
        let silent = |_| Failure::NoAnswer(format!("nothing for {silence:?}"));

        // Not reported to `observe_at`: these servers being down says nothing about the proxy.
        let client = self.http.client().map_err(|_| Failure::Blocked)?;
        let request = client
            .get(url)
            .header(USER_AGENT, "SONE")
            .header(ACCEPT_ENCODING, "gzip")
            .timeout(timeout)
            .send();
        let mut response = tokio::time::timeout(silence, request)
            .await
            .map_err(silent)?
            .map_err(no_answer)?;
        if response.status() != StatusCode::OK {
            return Err(Failure::Status(response.status()));
        }

        let encoding = response.headers().get(CONTENT_ENCODING);
        let mut body = Body::new(encoding.map(|e| e.as_bytes()), max)?;
        let mut received = 0;
        while let Some(chunk) = tokio::time::timeout(silence, response.chunk())
            .await
            .map_err(silent)?
            .map_err(no_answer)?
        {
            // Compressed data can also go on without ever giving any output.
            received += chunk.len();
            if received > max {
                return Err(unusable("too large"));
            }
            body.write(&chunk).map_err(unusable)?;
        }
        let bytes = body.finish().map_err(unusable)?;
        String::from_utf8(bytes).map_err(|_| unusable("not UTF-8"))
    }

    fn read(&self, kind: Kind, text: &str) -> Result<Rows, Failure> {
        let (rows, count) = match kind {
            Kind::Index => {
                let rows = parse_index(text);
                let count = rows.len();
                (Rows::Index(rows), count)
            }
            Kind::Recommended => {
                let rows = parse_recommended(text);
                let count = rows.len();
                (Rows::Recommended(rows), count)
            }
            Kind::Opra => {
                let rows = parse_opra(text);
                let count = rows.len();
                (Rows::Opra(rows), count)
            }
        };
        if count < self.config.lists[kind as usize].min_rows {
            return Err(unusable(format!("only {count} entries")));
        }
        Ok(rows)
    }

    fn read_cache(&self) {
        for kind in KINDS {
            let copy = self.read_copy(kind);
            let mut state = self.state();
            if let Some((rows, from)) = copy {
                state.put(kind, rows, from);
            }
        }
        self.state().cache_read = true;
    }

    fn read_copy(&self, kind: Kind) -> Option<(Rows, SystemTime)> {
        let list = &self.config.lists[kind as usize];
        let path = self.dir.join(list.file);
        let about = fs::metadata(&path).ok()?;
        if !about.is_file() {
            return None;
        }
        let mut text = String::new();
        let read = fs::File::open(&path).and_then(|file| {
            file.take(list.max_bytes as u64 + 1)
                .read_to_string(&mut text)
        });
        let rows = match read {
            Ok(length) if length > list.max_bytes => Err(unusable("too large")),
            Ok(_) => self.read(kind, &text),
            Err(e) => Err(unusable(e)),
        };
        match rows {
            Ok(rows) => Some((rows, about.modified().ok()?)),
            Err(e) => {
                log::warn!("[eq] the copy of {} is ignored: {e}", list.file);
                None
            }
        }
    }

    fn save(&self, kind: Kind, text: &str, from: SystemTime) {
        let path = self.dir.join(self.config.lists[kind as usize].file);
        let saved = fs::create_dir_all(&self.dir)
            .map_err(Into::into)
            .inspect(|()| self.remove_leftovers())
            .and_then(|()| write_atomic(&path, text.as_bytes()))
            .and_then(|()| {
                let file = fs::File::options().write(true).open(&path)?;
                Ok(file.set_modified(from)?)
            });
        if let Err(e) = saved {
            log::warn!("[eq] couldn't keep a copy of a preset list: {e}");
        }
    }

    /// Files that `write_atomic` had begun when SONE or the computer crashed.
    fn remove_leftovers(&self) {
        let Ok(files) = fs::read_dir(&self.dir) else {
            return;
        };
        for file in files.flatten() {
            let is_file = file.file_type().is_ok_and(|kind| kind.is_file());
            if is_file && self.is_leftover_name(&file.file_name()) && is_abandoned(&file) {
                if let Err(e) = fs::remove_file(file.path()) {
                    log::warn!("[eq] couldn't remove an unfinished preset list: {e}");
                }
            }
        }
    }

    fn is_leftover_name(&self, name: &OsStr) -> bool {
        let Some((list, process)) = name.to_str().and_then(|n| n.split_once(".tmp-")) else {
            return false;
        };
        // One with our own number may be in use right now. If not, it is written over.
        self.config.lists.iter().any(|l| l.file == list)
            && process
                .parse()
                .is_ok_and(|n: u32| n.to_string() == process && n != std::process::id())
    }

    async fn download(
        self: &Arc<Self>,
        kind: Kind,
        is_backup: bool,
    ) -> Result<(Rows, SystemTime), Failure> {
        let list = &self.config.lists[kind as usize];
        let url = if is_backup { &list.backup } else { &list.url };
        let text = self.get(url, list.max_bytes, list.timeout).await?;
        let from = if is_backup {
            // So that the normal address is asked again tomorrow.
            SystemTime::now() - (MAX_AGE - DAY)
        } else {
            SystemTime::now()
        };
        let inner = self.clone();
        spawn_blocking(move || {
            let rows = inner.read(kind, &text)?;
            inner.save(kind, &text, from);
            Ok((rows, from))
        })
        .await
        .map_err(unusable)?
    }

    /// Downloads a list, unless that was tried less than `pause` ago or while this waited.
    async fn refresh(self: &Arc<Self>, kind: Kind, pause: Duration) {
        let asked = Instant::now();
        let _downloading = self.downloading[kind as usize].lock().await;
        let has_copy = {
            let copy = &self.state().copies[kind as usize];
            if copy.tried.is_some_and(|at| at + pause > asked) {
                return;
            }
            copy.from.is_some()
        };

        let list = &self.config.lists[kind as usize];
        let mut result = self.download(kind, false).await;
        if let Err(e) = &result {
            log::warn!("[eq] {}: {e}", list.file);
            let may_help = match e {
                Failure::Blocked => false,
                Failure::NoAnswer(_) => !is_same_server(&list.url, &list.backup),
                Failure::Status(_) | Failure::Unusable(_) => true,
            };
            if may_help && !(has_copy && list.backup_is_older) {
                result = self.download(kind, true).await;
                if let Err(e) = &result {
                    log::warn!("[eq] {} from the backup: {e}", list.file);
                }
            }
        }

        let mut state = self.state();
        state.copies[kind as usize].tried = Some(Instant::now());
        if let Ok((rows, from)) = result {
            state.put(kind, rows, from);
        }
    }

    /// Runs on its own, so that it goes on when whoever asked for the lists leaves.
    fn start_job(self: &Arc<Self>, state: &mut State) -> watch::Receiver<Option<Answer>> {
        let (answer, receiver) = watch::channel(None);
        state.job = Some(receiver.clone());
        let end = JobEnd(self.clone());
        tokio::spawn(async move {
            let result = end.0.load(&answer).await;
            // First, so that whoever tries again after an error gets a new job.
            drop(end);
            answer.send_replace(Some(result));
        });
        receiver
    }

    async fn load(self: &Arc<Self>, answer: &watch::Sender<Option<Answer>>) -> Answer {
        if !self.state().cache_read {
            let inner = self.clone();
            if let Err(e) = spawn_blocking(move || inner.read_cache()).await {
                log::warn!("[eq] couldn't read the copies of the preset lists: {e}");
            }
        }
        let (due, pause) = {
            let mut state = self.state();
            state.ready = state.is_searchable();
            if state.ready {
                answer.send_replace(Some(Ok(state.lists.clone())));
            }
            (state.due(), state.pause())
        };
        join_all(due.into_iter().map(|kind| self.refresh(kind, pause))).await;

        let mut state = self.state();
        state.ready = state.is_searchable();
        if state.ready {
            Ok(state.lists.clone())
        } else {
            Err(EqError::ListsUnavailable)
        }
    }

    async fn preset(&self, base: &str, path: &str) -> Result<Vec<Band>, Failure> {
        let url = address(base, path).ok_or_else(|| unusable("path"))?;
        let text = self.get(&url, PRESET_MAX_BYTES, TIMEOUT).await?;
        parse_preset(&text).map_err(|_| unusable("not a preset"))
    }

    /// Refreshes the list and returns the preset's path if it has a new one.
    async fn moved_to(self: &Arc<Self>, path: &str) -> Option<String> {
        let old = {
            let state = self.state();
            if !state.ready {
                return None;
            }
            let mut known = state.lists.index.iter().chain(state.former.iter().rev());
            known.find(|r| r.path == path)?.clone()
        };
        // On its own, so that it goes on if the caller leaves.
        let inner = self.clone();
        let refresh = async move { inner.refresh(Kind::Index, PAUSE).await };
        tokio::spawn(refresh).await.ok()?;
        let lists = self.state().lists.clone();
        if lists.index.iter().any(|row| row.path == path) {
            return None;
        }
        let mut same = lists.index.iter().filter(|row| {
            (&row.name, &row.measured_by, &row.rig) == (&old.name, &old.measured_by, &old.rig)
        });
        match (same.next(), same.next()) {
            (Some(row), None) => Some(row.path.clone()),
            _ => None,
        }
    }
}

fn is_same_server(a: &str, b: &str) -> bool {
    let server = |url: &str| {
        url.split_once("://")
            .map(|(_, rest)| server(rest).to_owned())
    };
    server(a) == server(b)
}

/// Clears the job however it ends.
struct JobEnd(Arc<Inner>);

impl Drop for JobEnd {
    fn drop(&mut self) {
        self.0.state().job = None;
    }
}

pub struct Sources(Arc<Inner>);

impl Sources {
    /// Keeps its copies in `equalizer` inside `cache`. Does nothing before the first call.
    pub fn new(http: ProxiedHttp, cache: PathBuf) -> Self {
        Self::with(Config::real(), http, cache)
    }

    fn with(config: Config, http: ProxiedHttp, cache: PathBuf) -> Self {
        Self(Arc::new(Inner {
            http,
            config,
            dir: cache.join("equalizer"),
            state: Mutex::default(),
            downloading: Default::default(),
        }))
    }

    /// Answers at once if there is anything to search, and gets what is missing or older than
    /// a week behind it.
    pub async fn lists(&self) -> Result<Arc<Lists>, EqError> {
        let mut job = {
            let mut state = self.0.state();
            if state.ready {
                if state.job.is_none() && !state.due().is_empty() {
                    self.0.start_job(&mut state);
                }
                return Ok(state.lists.clone());
            }
            match &state.job {
                Some(job) => job.clone(),
                None => self.0.start_job(&mut state),
            }
        };
        let answer = job.wait_for(Option::is_some).await;
        answer
            .ok()
            .and_then(|answer| answer.clone())
            .unwrap_or(Err(EqError::ListsUnavailable))
    }

    /// For someone who asks for what is missing: tries that now, however short ago it failed, and
    /// answers after that.
    pub async fn retry(&self) -> Result<Arc<Lists>, EqError> {
        let asked = Instant::now();
        self.lists().await?;
        let missing: Vec<_> = {
            let copies = &self.0.state().copies;
            let is_due = |kind: &Kind| {
                let copy = &copies[*kind as usize];
                copy.from.is_none() && copy.tried.is_none_or(|at| at < asked)
            };
            KINDS.into_iter().filter(is_due).collect()
        };
        let inner = self.0.clone();
        // On its own, so that it goes on if the caller leaves.
        let refresh = async move {
            let refresh = |kind| inner.refresh(kind, Duration::ZERO);
            join_all(missing.into_iter().map(refresh)).await;
        };
        if let Err(e) = tokio::spawn(refresh).await {
            log::error!("[eq] couldn't try again: {e}");
        }
        Ok(self.0.state().lists.clone())
    }

    /// `path` is that of an `AutoEqRow`.
    pub async fn autoeq_preset(&self, path: &str) -> Result<Vec<Band>, EqError> {
        let inner = &self.0;
        let config = &inner.config;
        let mut result = inner.preset(&config.presets, path).await;
        if result.as_ref().is_err_and(Failure::is_missing) {
            if let Some(path) = inner.moved_to(path).await {
                result = inner.preset(&config.presets, &path).await;
            }
        }
        if let Err(e) = &result {
            if e.is_missing() || matches!(e, Failure::Unusable(_)) {
                log::warn!("[eq] AutoEq preset: {e}; trying the tested version");
                result = inner.preset(&config.pinned_presets, path).await;
            }
        }
        result.map_err(|e| {
            log::warn!("[eq] AutoEq preset: {e}");
            EqError::PresetUnavailable
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::lists::{decode, fixtures::*};
    use super::*;
    use crate::proxy::{HostCaps, ProxyPlan};
    use flate2::{write::GzEncoder, Compression};
    use proptest::prelude::*;
    use std::collections::HashMap;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::Semaphore;

    const HD_650: &str = "crinacle/GRAS 43AG-7 over-ear/Sennheiser HD 650 (2020)";
    const HD_650_FILE: &str = "crinacle/GRAS%2043AG-7%20over-ear/Sennheiser%20HD%20650%20%282020%29/Sennheiser%20HD%20650%20%282020%29%20ParametricEQ.txt";
    const PRESET: &str = "Preamp: -6.1 dB\nFilter 1: ON LSC Fc 105 Hz Gain 6.4 dB Q 0.70\nFilter 2: ON PK Fc 8800 Hz Gain 5.1 dB Q 1.42\n";

    const INDEX: &str = "/master/results/INDEX.md";
    const RECOMMENDED: &str = "/master/results/README.md";
    const OPRA: &str = "/opra.jsonl";
    const PINNED_INDEX: &str = "/pinned/results/INDEX.md";
    const PINNED_RECOMMENDED: &str = "/pinned/results/README.md";
    const OPRA_BACKUP: &str = "/github/opra.jsonl";

    /// What follows the body.
    #[derive(Clone)]
    enum After {
        End,
        Silence,
        Endless(Vec<u8>),
        /// These pieces, each after a pause.
        Slow(Vec<Vec<u8>>, Duration),
    }

    #[derive(Clone)]
    pub(crate) struct Reply {
        status: u16,
        headers: String,
        body: Vec<u8>,
        after: After,
        /// Waits for a permit before answering.
        gate: Option<Arc<Semaphore>>,
    }

    impl Reply {
        pub(crate) fn behind(self, gate: &Arc<Semaphore>) -> Self {
            Self {
                gate: Some(Arc::clone(gate)),
                ..self
            }
        }
    }

    fn reply(body: impl Into<Vec<u8>>) -> Reply {
        Reply {
            status: 200,
            headers: String::new(),
            body: body.into(),
            after: After::End,
            gate: None,
        }
    }

    pub(crate) fn gzipped(body: impl AsRef<[u8]>) -> Reply {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(body.as_ref()).unwrap();
        Reply {
            headers: "Content-Encoding: gzip\r\n".into(),
            ..reply(encoder.finish().unwrap())
        }
    }

    pub(crate) fn status(status: u16) -> Reply {
        Reply {
            status,
            ..reply("404: Not Found")
        }
    }

    /// Answers 404 to everything that has no reply.
    #[derive(Clone)]
    pub(crate) struct Site {
        address: String,
        replies: Arc<Mutex<HashMap<String, Reply>>>,
        requests: Arc<Mutex<Vec<String>>>,
    }

    impl Site {
        pub(crate) async fn new() -> Self {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let site = Self {
                address: format!("http://{}", listener.local_addr().unwrap()),
                replies: Arc::default(),
                requests: Arc::default(),
            };
            let serving = site.clone();
            tokio::spawn(async move {
                while let Ok((socket, _)) = listener.accept().await {
                    let site = serving.clone();
                    tokio::spawn(async move { site.answer(socket).await });
                }
            });
            site
        }

        /// The normal addresses work, the backups don't.
        pub(crate) async fn working() -> Self {
            let site = Self::new().await;
            site.set(INDEX, gzipped(INDEX_MD));
            site.set(RECOMMENDED, gzipped(RECOMMENDED_MD));
            site.set(OPRA, gzipped(OPRA_JSONL));
            site
        }

        async fn answer(&self, mut socket: tokio::net::TcpStream) -> Option<()> {
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.ok()?);
            }
            let request = String::from_utf8(request).unwrap();
            let path = request.split(' ').nth(1)?.to_owned();
            self.requests.lock().unwrap().push(request);
            let reply = self.replies.lock().unwrap().get(&path).cloned();
            let reply = reply.unwrap_or_else(|| status(404));
            if let Some(gate) = &reply.gate {
                gate.acquire().await.ok()?.forget();
            }
            let length = match reply.after {
                After::End => format!("Content-Length: {}\r\n", reply.body.len()),
                _ => String::new(),
            };
            let head = format!(
                "HTTP/1.1 {} X\r\n{}{length}Connection: close\r\n\r\n",
                reply.status, reply.headers
            );
            socket.write_all(head.as_bytes()).await.ok()?;
            socket.write_all(&reply.body).await.ok()?;
            match reply.after {
                After::End => socket.shutdown().await.ok(),
                After::Silence => std::future::pending().await,
                After::Endless(more) => loop {
                    socket.write_all(&more).await.ok()?;
                },
                After::Slow(pieces, pause) => {
                    for piece in pieces {
                        tokio::time::sleep(pause).await;
                        socket.write_all(&piece).await.ok()?;
                    }
                    socket.shutdown().await.ok()
                }
            }
        }

        pub(crate) fn set(&self, path: &str, reply: Reply) {
            self.replies.lock().unwrap().insert(path.into(), reply);
        }

        /// The paths asked for since the last call, sorted.
        pub(crate) fn asked(&self) -> Vec<String> {
            let requests = std::mem::take(&mut *self.requests.lock().unwrap());
            let mut paths: Vec<_> = requests
                .iter()
                .map(|r| r.split(' ').nth(1).unwrap().to_owned())
                .collect();
            paths.sort();
            paths
        }

        fn config(&self) -> Config {
            let list = |url: &str, backup: &str, file, min_rows| List {
                url: format!("{}{url}", self.address),
                backup: format!("{}{backup}", self.address),
                backup_is_older: file != "opra.jsonl",
                file,
                min_rows,
                max_bytes: MB,
                timeout: Duration::from_secs(10),
            };
            Config {
                lists: [
                    list(INDEX, PINNED_INDEX, "autoeq_index.md", 30),
                    list(RECOMMENDED, PINNED_RECOMMENDED, "autoeq_recommended.md", 20),
                    list(OPRA, OPRA_BACKUP, "opra.jsonl", 8),
                ],
                presets: format!("{}/master/results/", self.address),
                pinned_presets: format!("{}/pinned/results/", self.address),
                silence: Duration::from_secs(10),
            }
        }

        pub(crate) fn sources(&self, cache: &tempfile::TempDir) -> Sources {
            Sources::with(self.config(), direct(), cache.path().into())
        }
    }

    impl Sources {
        /// As when it has got too old.
        pub(crate) async fn refresh_index(&self) {
            self.0.refresh(Kind::Index, Duration::ZERO).await;
        }
    }

    fn sorted<const N: usize>(mut paths: [&str; N]) -> [&str; N] {
        paths.sort();
        paths
    }

    fn direct() -> ProxiedHttp {
        ProxiedHttp::unproxied()
    }

    fn cache() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn cached(cache: &tempfile::TempDir, file: &str) -> PathBuf {
        cache.path().join("equalizer").join(file)
    }

    fn fill(cache: &tempfile::TempDir, age: Duration) {
        fs::create_dir_all(cache.path().join("equalizer")).unwrap();
        for (file, text) in [
            ("autoeq_index.md", INDEX_MD),
            ("autoeq_recommended.md", RECOMMENDED_MD),
            ("opra.jsonl", OPRA_JSONL),
        ] {
            fs::write(cached(cache, file), text).unwrap();
            set_age(cache, file, age);
        }
    }

    fn set_age(cache: &tempfile::TempDir, file: &str, age: Duration) {
        let file = fs::File::options()
            .write(true)
            .open(cached(cache, file))
            .unwrap();
        file.set_modified(SystemTime::now() - age).unwrap();
    }

    fn age(cache: &tempfile::TempDir, file: &str) -> Duration {
        let modified = fs::metadata(cached(cache, file))
            .unwrap()
            .modified()
            .unwrap();
        modified.elapsed().unwrap_or_default()
    }

    async fn until(what: impl Fn() -> bool) {
        for _ in 0..1000 {
            if what() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("didn't happen within 10 s");
    }

    /// Until the refresh behind the lists has ended.
    async fn settled(sources: &Sources) {
        until(|| sources.0.state().job.is_none()).await;
    }

    #[test]
    fn addresses() {
        let config = Config::real();
        assert_eq!(config.silence.as_secs(), 10);
        let [index, recommended, opra] = &config.lists;
        for (list, url, rows, bytes, seconds) in [
            (
                index,
                "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/INDEX.md",
                6000,
                4,
                30,
            ),
            (
                recommended,
                "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/README.md",
                4000,
                4,
                30,
            ),
            (
                opra,
                "https://opra.roonlabs.net/database_v1.jsonl",
                1000,
                40,
                120,
            ),
        ] {
            assert_eq!(list.url, url);
            assert_eq!((list.min_rows, list.max_bytes), (rows, bytes * MB));
            assert_eq!(list.timeout.as_secs(), seconds);
        }
        let pinned = "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/7ae0f56d53074872b028649617a22bbb4232feb7/results/";
        for (list, backup, is_older) in [
            (index, format!("{pinned}INDEX.md"), true),
            (recommended, format!("{pinned}README.md"), true),
            (
                opra,
                "https://raw.githubusercontent.com/opra-project/OPRA/main/dist/database_v1.jsonl"
                    .into(),
                false,
            ),
        ] {
            assert_eq!((&list.backup, list.backup_is_older), (&backup, is_older));
        }
        assert_eq!(config.pinned_presets, pinned);
        assert_eq!(
            address(&config.presets, "a b/c/D (2)").unwrap(),
            "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/a%20b/c/D%20%282%29/D%20%282%29%20ParametricEQ.txt"
        );
    }

    #[tokio::test]
    async fn preset_address_is_encoded() {
        let (site, cache) = (Site::new().await, cache());
        let sources = site.sources(&cache);
        for path in [
            HD_650,
            "Kazi/in-ear/Beats Studio Buds +",
            "Rtings/Bruel & Kjaer 5128/B&O #1? 100% \"é\" <a>;=:@,'!$*[]{}|^`~",
            "a/%2e%20b/%zz",
        ] {
            assert!(sources.autoeq_preset(path).await.is_err());
            let name = path.rsplit('/').next().unwrap();
            let expected = format!("/master/results/{path}/{name} ParametricEQ.txt");
            let asked = site.asked();
            assert!(
                asked.iter().any(|a| decode(a).as_ref() == Some(&expected)),
                "{asked:?}"
            );
            assert!(asked.iter().all(|a| !a.contains(['#', '?', ' '])));
        }

        site.set(&format!("/master/results/{HD_650_FILE}"), reply(PRESET));
        assert_eq!(sources.autoeq_preset(HD_650).await.unwrap().len(), 2);
        assert_eq!(site.asked().len(), 1);

        for path in [
            "../x",
            "a/../../x",
            "a/%2e%2e/x",
            "/x",
            "https://example.com/x",
            "",
        ] {
            assert_eq!(
                sources.autoeq_preset(path).await,
                Err(EqError::PresetUnavailable),
                "{path}"
            );
        }
        assert_eq!(site.asked(), [""; 0]);
    }

    #[tokio::test]
    async fn gzip_and_plain_both_work() {
        let (site, cache) = (Site::working().await, cache());
        site.set(INDEX, reply(INDEX_MD));
        let lists = site.sources(&cache).lists().await.unwrap();
        assert_eq!(lists.index, parse_index(INDEX_MD));
        assert_eq!(lists.recommended, parse_recommended(RECOMMENDED_MD));
        assert_eq!(lists.opra, parse_opra(OPRA_JSONL));
        assert!(!lists.incomplete);
        for (file, text) in [("autoeq_index.md", INDEX_MD), ("opra.jsonl", OPRA_JSONL)] {
            assert_eq!(fs::read_to_string(cached(&cache, file)).unwrap(), text);
        }
        assert_eq!(
            fs::read_dir(cache.path().join("equalizer"))
                .unwrap()
                .count(),
            3
        );

        for request in site.requests.lock().unwrap().iter() {
            let request = request.to_lowercase();
            assert!(
                request.contains("\r\naccept-encoding: gzip\r\n"),
                "{request}"
            );
            assert!(request.contains("\r\nuser-agent: sone\r\n"), "{request}");
            let names: HashSet<_> = request
                .lines()
                .skip(1)
                .filter_map(|l| l.split_once(':').map(|(name, _)| name))
                .collect();
            let expected = ["accept", "accept-encoding", "host", "user-agent"];
            assert_eq!(names, HashSet::from(expected));
        }
    }

    async fn get(site: &Site, path: &str, max: usize) -> Result<String, Failure> {
        let mut config = site.config();
        config.silence = Duration::from_secs(2);
        let sources = Sources::with(config, direct(), "/nonexistent".into());
        let url = format!("{}{path}", site.address);
        sources.0.get(&url, max, Duration::from_secs(20)).await
    }

    #[tokio::test]
    async fn a_gzip_bomb_stops_at_the_limit() {
        let site = Site::new().await;
        site.set("/bomb", gzipped(vec![b'x'; 50 * MB]));
        assert!(site.replies.lock().unwrap()["/bomb"].body.len() < 100_000);
        assert!(matches!(
            get(&site, "/bomb", MB).await,
            Err(Failure::Unusable(_))
        ));

        site.set("/fits", gzipped(vec![b'x'; MB]));
        assert_eq!(get(&site, "/fits", MB).await.unwrap().len(), MB);
        site.set("/over", gzipped(vec![b'x'; MB + 1]));
        assert!(get(&site, "/over", MB).await.is_err());
        site.set("/plain", reply(vec![b'x'; MB + 1]));
        assert!(get(&site, "/plain", MB).await.is_err());
    }

    #[tokio::test]
    async fn endless_and_silent_servers_are_left() {
        let site = Site::new().await;
        let endless = |headers: &str, body: &[u8], more: &[u8]| Reply {
            headers: headers.into(),
            after: After::Endless(more.repeat(1000)),
            ..reply(body)
        };
        let gzip = "Content-Encoding: gzip\r\n";
        site.set("/plain", endless("", b"", b"x"));
        // Neither gives any output: blocks with nothing in them, and a file name in the header.
        let blocks = endless(gzip, b"\x1f\x8b\x08\0\0\0\0\0\0\xff", b"\0\0\0\xff\xff");
        site.set("/blocks", blocks);
        let name = endless(gzip, b"\x1f\x8b\x08\x08\0\0\0\0\0\xff", b"x");
        site.set("/name", name);
        for path in ["/plain", "/blocks", "/name"] {
            let got = tokio::time::timeout(Duration::from_secs(10), get(&site, path, MB)).await;
            assert!(matches!(got, Ok(Err(Failure::Unusable(_)))), "{path}");
        }

        let gate = Some(Arc::new(Semaphore::new(0)));
        site.set("/silent", Reply { gate, ..reply("x") });
        let after = After::Silence;
        site.set(
            "/stops",
            Reply {
                after,
                ..reply("x")
            },
        );
        for path in ["/silent", "/stops"] {
            let got = tokio::time::timeout(Duration::from_secs(10), get(&site, path, MB)).await;
            assert!(matches!(got, Ok(Err(Failure::NoAnswer(_)))), "{path}");
        }
    }

    #[tokio::test]
    async fn damaged_downloads_are_failures() {
        let site = Site::new().await;
        let mut cut = gzipped(INDEX_MD);
        cut.body.truncate(cut.body.len() / 2);
        site.set("/cut", cut);
        let mut wrong = gzipped(INDEX_MD);
        let at = wrong.body.len() - 6;
        wrong.body[at] ^= 1;
        site.set("/checksum", wrong);
        let mut more = gzipped(INDEX_MD);
        more.body.extend(b"more");
        site.set("/more", more);
        site.set(
            "/text",
            Reply {
                headers: "Content-Encoding: gzip\r\n".into(),
                ..reply("text")
            },
        );
        site.set(
            "/br",
            Reply {
                headers: "Content-Encoding: br\r\n".into(),
                ..reply("text")
            },
        );
        site.set("/utf8", reply(b"a\xffb".to_vec()));
        for path in ["/cut", "/checksum", "/more", "/text", "/br", "/utf8"] {
            let got = get(&site, path, MB).await;
            assert!(matches!(got, Err(Failure::Unusable(_))), "{path}: {got:?}");
        }
        assert!(matches!(
            get(&site, "/none", MB).await,
            Err(Failure::Status(StatusCode::NOT_FOUND))
        ));
    }

    #[tokio::test]
    async fn an_html_page_is_a_failure() {
        let (site, cache) = (Site::new().await, cache());
        fill(&cache, 8 * DAY);
        let page = "<!DOCTYPE html><html><body>Sign in to this network</body></html>\n";
        for path in [
            INDEX,
            RECOMMENDED,
            OPRA,
            PINNED_INDEX,
            PINNED_RECOMMENDED,
            OPRA_BACKUP,
        ] {
            site.set(path, reply(page.repeat(500)));
        }
        let sources = site.sources(&cache);
        let before = sources.lists().await.unwrap();
        settled(&sources).await;
        assert!(site.asked().contains(&INDEX.to_owned()));
        for (file, text) in [
            ("autoeq_index.md", INDEX_MD),
            ("autoeq_recommended.md", RECOMMENDED_MD),
            ("opra.jsonl", OPRA_JSONL),
        ] {
            assert_eq!(fs::read_to_string(cached(&cache, file)).unwrap(), text);
            assert!(age(&cache, file) > 7 * DAY);
        }
        let after = sources.lists().await.unwrap();
        assert_eq!(before, after);
        assert!(!after.incomplete);
    }

    #[tokio::test]
    async fn a_much_shorter_list_is_a_failure() {
        let (site, cache) = (Site::new().await, cache());
        let first = |text: &str, n| text.lines().take(n).collect::<Vec<_>>().join("\n");
        site.set(INDEX, reply(first(INDEX_MD, 20)));
        site.set(RECOMMENDED, reply(first(RECOMMENDED_MD, 20)));
        site.set(OPRA, reply(first(OPRA_JSONL, 8)));
        site.set(PINNED_INDEX, reply(INDEX_MD));
        site.set(PINNED_RECOMMENDED, reply(RECOMMENDED_MD));
        site.set(OPRA_BACKUP, reply(OPRA_JSONL));
        let lists = site.sources(&cache).lists().await.unwrap();
        assert!(!lists.incomplete);
        assert_eq!(lists.index.len(), 39);
        assert_eq!(lists.opra.len(), 11);
        assert_eq!(
            site.asked(),
            sorted([
                INDEX,
                RECOMMENDED,
                OPRA,
                PINNED_INDEX,
                PINNED_RECOMMENDED,
                OPRA_BACKUP,
            ])
        );
    }

    #[tokio::test]
    async fn after_a_backup_the_normal_address_is_asked_the_next_day() {
        let (site, cache) = (Site::working().await, cache());
        site.set(INDEX, status(500));
        site.set(PINNED_INDEX, reply(INDEX_MD));
        site.sources(&cache).lists().await.unwrap();
        let index = age(&cache, "autoeq_index.md");
        assert!(index > 6 * DAY - DAY / 24 && index < 6 * DAY + DAY / 24);
        assert!(age(&cache, "opra.jsonl") < DAY);

        site.asked();
        let sources = site.sources(&cache);
        sources.lists().await.unwrap();
        settled(&sources).await;
        assert_eq!(site.asked(), [""; 0]);

        set_age(&cache, "autoeq_index.md", index + DAY + DAY / 24);
        site.set(INDEX, gzipped(INDEX_MD));
        let sources = site.sources(&cache);
        sources.lists().await.unwrap();
        settled(&sources).await;
        assert_eq!(site.asked(), [INDEX]);
        assert!(age(&cache, "autoeq_index.md") < DAY);
    }

    // AutoEq's pinned lists are older than any copy from the normal address.
    #[tokio::test]
    async fn an_older_backup_never_replaces_a_copy() {
        let (site, cache) = (Site::new().await, cache());
        fill(&cache, 8 * DAY);
        site.set(PINNED_INDEX, reply(INDEX_MD));
        site.set(OPRA_BACKUP, reply(OPRA_JSONL));
        let sources = site.sources(&cache);
        sources.lists().await.unwrap();
        settled(&sources).await;
        assert_eq!(
            site.asked(),
            sorted([OPRA_BACKUP, INDEX, RECOMMENDED, OPRA])
        );
        assert!(age(&cache, "autoeq_index.md") > 7 * DAY);
        assert!(age(&cache, "opra.jsonl") < 7 * DAY);
    }

    #[tokio::test]
    async fn one_source_down() {
        let (site, dir) = (Site::working().await, cache());
        site.set(OPRA, status(500));
        let sources = site.sources(&dir);
        let lists = sources.lists().await.unwrap();
        assert!(lists.incomplete);
        assert_eq!((lists.index.len(), lists.opra.len()), (39, 0));
        assert!(!cached(&dir, "opra.jsonl").exists());
        site.asked();
        sources.lists().await.unwrap();
        settled(&sources).await;
        assert_eq!(site.asked(), [""; 0], "asked again at once");

        // The next start searches what is there and gets the rest behind it.
        site.set(OPRA, gzipped(OPRA_JSONL));
        let sources = site.sources(&dir);
        assert!(sources.lists().await.unwrap().incomplete);
        settled(&sources).await;
        assert_eq!(site.asked(), [OPRA]);
        let lists = sources.lists().await.unwrap();
        assert_eq!((lists.incomplete, lists.opra.len()), (false, 11));

        let (site, dir) = (Site::new().await, cache());
        site.set(OPRA, reply(OPRA_JSONL));
        let lists = site.sources(&dir).lists().await.unwrap();
        assert_eq!((lists.incomplete, lists.opra.len()), (true, 11));
    }

    #[tokio::test]
    async fn trying_again_asks_at_once_for_what_is_missing() {
        let (site, dir) = (Site::working().await, cache());
        for path in [INDEX, PINNED_INDEX] {
            site.set(path, status(500));
        }
        let sources = site.sources(&dir);
        assert!(sources.lists().await.unwrap().incomplete);
        site.asked();

        // Still down: says so after asking, each time.
        for _ in 0..2 {
            assert!(sources.retry().await.unwrap().incomplete);
            assert_eq!(site.asked(), [INDEX, PINNED_INDEX]);
        }

        // Two at a time ask once, and get what came.
        site.set(INDEX, gzipped(INDEX_MD));
        let (a, b) = tokio::join!(sources.retry(), sources.retry());
        for lists in [a.unwrap(), b.unwrap()] {
            assert_eq!((lists.incomplete, lists.index.len()), (false, 39));
        }
        assert_eq!(site.asked(), [INDEX]);
        assert!(!sources.retry().await.unwrap().incomplete);
        assert_eq!(site.asked(), [""; 0], "nothing was missing");
    }

    #[tokio::test]
    async fn trying_again_also_works_from_the_start() {
        // Each list is asked for once, not again by what comes after.
        let (site, dir) = (Site::working().await, cache());
        site.set(OPRA, status(500));
        let sources = site.sources(&dir);
        assert!(sources.retry().await.unwrap().incomplete);
        assert_eq!(
            site.asked(),
            sorted([OPRA_BACKUP, INDEX, RECOMMENDED, OPRA])
        );

        // With a copy of the others, it waits for the one that is on its way.
        let gate = Arc::new(Semaphore::new(0));
        site.set(OPRA, gzipped(OPRA_JSONL).behind(&gate));
        let sources = site.sources(&dir);
        assert!(sources.lists().await.unwrap().incomplete);
        let release = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            gate.add_permits(1);
        };
        let (lists, ()) = tokio::join!(sources.retry(), release);
        assert_eq!(lists.unwrap().opra.len(), 11);
        assert_eq!(site.asked(), [OPRA]);

        let (site, dir) = (Site::new().await, cache());
        let sources = site.sources(&dir);
        assert_eq!(sources.retry().await, Err(EqError::ListsUnavailable));
        assert_eq!(site.asked().len(), 6);
    }

    #[tokio::test]
    async fn without_the_recommendations_no_headphones_are_missing() {
        let (site, dir) = (Site::working().await, cache());
        site.set(RECOMMENDED, status(500));
        let lists = site.sources(&dir).lists().await.unwrap();
        assert!(lists.recommended.is_empty());
        assert!(!lists.incomplete);
    }

    #[tokio::test]
    async fn everything_down() {
        let (site, dir) = (Site::new().await, cache());
        let sources = site.sources(&dir);
        assert_eq!(sources.lists().await, Err(EqError::ListsUnavailable));
        assert!(!dir.path().join("equalizer").exists());
        site.asked();
        // "Try again"
        for (path, text) in [
            (INDEX, INDEX_MD),
            (RECOMMENDED, RECOMMENDED_MD),
            (OPRA, OPRA_JSONL),
        ] {
            site.set(path, reply(text));
        }
        assert!(!sources.lists().await.unwrap().incomplete);

        let (site, dir) = (Site::new().await, cache());
        fill(&dir, 30 * DAY);
        let sources = site.sources(&dir);
        assert!(!sources.lists().await.unwrap().incomplete);
        settled(&sources).await;
        assert_eq!(sources.lists().await.unwrap().index.len(), 39);

        // Without the lists themselves, the recommendations are of no use.
        let (site, dir) = (Site::new().await, cache());
        site.set(RECOMMENDED, reply(RECOMMENDED_MD));
        assert!(site.sources(&dir).lists().await.is_err());
    }

    #[tokio::test]
    async fn stale_lists_answer_at_once_and_refresh_behind() {
        let (site, cache) = (Site::working().await, cache());
        fill(&cache, 8 * DAY);
        set_age(&cache, "opra.jsonl", 6 * DAY);
        let gate = Arc::new(Semaphore::new(0));
        let newer = format!("{INDEX_MD}\n- [New](./a/in-ear/New) by X");
        site.set(
            INDEX,
            Reply {
                gate: Some(gate.clone()),
                ..gzipped(&newer)
            },
        );

        let sources = site.sources(&cache);
        assert_eq!(sources.lists().await.unwrap().index.len(), 39);
        until(|| site.requests.lock().unwrap().len() == 2).await;
        for _ in 0..5 {
            assert_eq!(sources.lists().await.unwrap().index.len(), 39);
        }
        gate.add_permits(1);
        settled(&sources).await;
        assert_eq!(sources.lists().await.unwrap().index.len(), 40);
        assert_eq!(site.asked(), [INDEX, RECOMMENDED]);
        assert_eq!(
            fs::read_to_string(cached(&cache, "autoeq_index.md")).unwrap(),
            newer
        );
        assert!(age(&cache, "autoeq_index.md") < DAY);
    }

    // The clock was wrong when the copy was made.
    #[tokio::test]
    async fn a_copy_from_the_future_is_stale() {
        let (site, cache) = (Site::working().await, cache());
        fill(&cache, DAY);
        let file = fs::File::options()
            .write(true)
            .open(cached(&cache, "opra.jsonl"))
            .unwrap();
        file.set_modified(SystemTime::now() + 400 * DAY).unwrap();
        let sources = site.sources(&cache);
        sources.lists().await.unwrap();
        settled(&sources).await;
        assert_eq!(site.asked(), [OPRA]);
    }

    #[tokio::test]
    async fn nothing_happens_before_the_first_use() {
        let (site, cache) = (Site::working().await, cache());
        let sources = site.sources(&cache);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(site.asked(), [""; 0]);
        assert_eq!(fs::read_dir(cache.path()).unwrap().count(), 0);
        // A preset alone doesn't fetch the lists either.
        assert!(sources.autoeq_preset(HD_650).await.is_err());
        assert_eq!(site.asked().len(), 2);
        assert_eq!(fs::read_dir(cache.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn a_damaged_copy_counts_as_none() {
        for damage in [
            Vec::new(),
            INDEX_MD.as_bytes()[..2000].to_vec(),
            [INDEX_MD.as_bytes(), b"\xff"].concat(),
            [INDEX_MD.as_bytes(), &vec![b' '; MB]].concat(),
        ] {
            let (site, cache) = (Site::working().await, cache());
            fill(&cache, DAY);
            fs::write(cached(&cache, "autoeq_index.md"), damage).unwrap();
            let sources = site.sources(&cache);
            // OPRA's copy is fine, so there is something to search meanwhile.
            assert!(sources.lists().await.unwrap().incomplete);
            settled(&sources).await;
            assert_eq!(site.asked(), [INDEX]);
            assert!(!sources.lists().await.unwrap().incomplete);
            let text = fs::read_to_string(cached(&cache, "autoeq_index.md")).unwrap();
            assert_eq!(text, INDEX_MD);
        }
    }

    #[tokio::test]
    async fn an_unusable_cache_folder_is_no_problem() {
        let (site, cache) = (Site::working().await, cache());
        fs::write(cache.path().join("equalizer"), "a file").unwrap();
        let sources = site.sources(&cache);
        assert!(!sources.lists().await.unwrap().incomplete);
        settled(&sources).await;
        site.asked();
        sources.lists().await.unwrap();
        settled(&sources).await;
        assert_eq!(site.asked(), [""; 0]);
    }

    #[tokio::test]
    async fn leftovers_of_a_crash_are_removed() {
        let (site, cache) = (Site::working().await, cache());
        let folder = cache.path().join("equalizer");
        fs::create_dir_all(folder.join("opra.jsonl.tmp-7")).unwrap();
        let own = format!("opra.jsonl.tmp-{}", std::process::id());
        let old = 2 * LEFTOVER_AGE;
        let leftovers = [
            "autoeq_index.md.tmp-5000001",
            "autoeq_recommended.md.tmp-5000002",
            "opra.jsonl.tmp-5000003",
        ];
        let others = [
            &*own,
            "opra.jsonl.tmp-",
            "opra.jsonl.tmp-+5",
            "opra.jsonl.tmp-5x",
            "opra.jsonl.tmp-5.bak",
            "opra.jsonl.bak",
            "xopra.jsonl.tmp-5",
            "notes.md.tmp-5",
            "settings.json.tmp-5",
        ];
        for file in leftovers.iter().chain(&others) {
            fs::write(cached(&cache, file), "half").unwrap();
            set_age(&cache, file, old);
        }
        // Another SONE may be writing this one.
        fs::write(cached(&cache, "opra.jsonl.tmp-5000004"), "half").unwrap();
        fs::write(cache.path().join("opra.jsonl.tmp-5"), "x").unwrap();
        fs::write(folder.join("opra.jsonl.tmp-7/opra.jsonl.tmp-5"), "x").unwrap();
        fs::write(cached(&cache, "target"), "x").unwrap();
        set_age(&cache, "target", old);
        std::os::unix::fs::symlink(folder.join("target"), folder.join("opra.jsonl.tmp-8")).unwrap();

        let sources = site.sources(&cache);
        let save = |kind| sources.0.save(kind, "text", SystemTime::now());
        save(Kind::Index);
        for file in leftovers {
            assert!(!cached(&cache, file).exists(), "{file}");
        }
        for file in others {
            assert!(cached(&cache, file).exists(), "{file}");
        }
        for file in [
            "equalizer/opra.jsonl.tmp-5000004",
            "opra.jsonl.tmp-5",
            "equalizer/opra.jsonl.tmp-7/opra.jsonl.tmp-5",
            "equalizer/opra.jsonl.tmp-8",
            "equalizer/target",
        ] {
            assert!(cache.path().join(file).exists(), "{file}");
        }
        // Its own is written over.
        save(Kind::Opra);
        assert!(!cached(&cache, &own).exists());
        assert_eq!(fs::read(cached(&cache, "opra.jsonl")).unwrap(), b"text");
    }

    #[tokio::test]
    async fn callers_share_one_download() {
        let (site, cache) = (Site::working().await, cache());
        let gate = Arc::new(Semaphore::new(0));
        site.set(
            OPRA,
            Reply {
                gate: Some(gate.clone()),
                ..gzipped(OPRA_JSONL)
            },
        );
        let sources = Arc::new(site.sources(&cache));
        let callers: Vec<_> = (0..20)
            .map(|_| {
                let sources = sources.clone();
                tokio::spawn(async move { sources.lists().await })
            })
            .collect();
        until(|| site.requests.lock().unwrap().len() == 3).await;
        gate.add_permits(20);
        for caller in callers {
            assert!(!caller.await.unwrap().unwrap().incomplete);
        }
        assert_eq!(site.asked(), sorted([INDEX, RECOMMENDED, OPRA]));

        // Two presets that moved.
        sources.0.state().copies[Kind::Index as usize].tried = None;
        let refresh = || sources.0.refresh(Kind::Index, PAUSE);
        tokio::join!(refresh(), refresh());
        assert_eq!(site.asked(), [INDEX]);
    }

    #[tokio::test]
    async fn a_caller_can_leave() {
        let (site, cache) = (Site::working().await, cache());
        let gate = Arc::new(Semaphore::new(0));
        site.set(
            INDEX,
            Reply {
                gate: Some(gate.clone()),
                ..gzipped(INDEX_MD)
            },
        );
        let sources = site.sources(&cache);
        for _ in 0..3 {
            let left = tokio::time::timeout(Duration::from_millis(100), sources.lists()).await;
            assert!(left.is_err());
        }
        gate.add_permits(1);
        assert!(!sources.lists().await.unwrap().incomplete);
        assert_eq!(site.asked(), sorted([INDEX, RECOMMENDED, OPRA]));

        // Leaving while a moved preset has the list refreshed.
        sources.0.state().copies[Kind::Index as usize].tried = None;
        site.set(
            INDEX,
            Reply {
                gate: Some(gate.clone()),
                ..gzipped(INDEX_MD)
            },
        );
        let left =
            tokio::time::timeout(Duration::from_millis(200), sources.autoeq_preset(HD_650)).await;
        assert!(left.is_err());
        gate.add_permits(9);
        site.set(&format!("/pinned/results/{HD_650_FILE}"), reply(PRESET));
        assert!(sources.autoeq_preset(HD_650).await.is_ok());
        assert_eq!(sources.lists().await.unwrap().index.len(), 39);
    }

    #[tokio::test]
    async fn a_moved_preset() {
        let normal = format!("/master/results/{HD_650_FILE}");
        let pinned = format!("/pinned/results/{HD_650_FILE}");
        let old = "crinacle/GRAS%2043AG-7%20over-ear/Sennheiser%20HD%20650%20(2020)";
        let new = "crinacle/new/Sennheiser%20HD%20650%20(2020)";
        let moved = INDEX_MD.replace(old, new);
        assert_ne!(moved, INDEX_MD);
        let moved_to = "/master/results/crinacle/new/Sennheiser%20HD%20650%20%282020%29/Sennheiser%20HD%20650%20%282020%29%20ParametricEQ.txt";

        // Nowhere but in the version we tested.
        let (site, dir) = (Site::working().await, cache());
        fill(&dir, DAY);
        site.set(INDEX, gzipped(&moved));
        site.set(&pinned, gzipped(PRESET));
        let sources = site.sources(&dir);
        sources.lists().await.unwrap();
        assert_eq!(sources.autoeq_preset(HD_650).await.unwrap().len(), 2);
        assert_eq!(site.asked(), sorted([INDEX, &normal, moved_to, &pinned]));
        assert_eq!(sources.lists().await.unwrap().index, parse_index(&moved));

        // Once: the list has just been refreshed.
        assert!(sources.autoeq_preset(HD_650).await.is_ok());
        assert_eq!(site.asked(), sorted([&normal, moved_to, &pinned]));

        // Found through the new list.
        let (site, dir) = (Site::working().await, cache());
        fill(&dir, DAY);
        site.set(INDEX, gzipped(&moved));
        site.set(moved_to, gzipped(PRESET));
        let sources = site.sources(&dir);
        sources.lists().await.unwrap();
        assert_eq!(sources.autoeq_preset(HD_650).await.unwrap().len(), 2);
        assert_eq!(site.asked(), sorted([INDEX, &normal, moved_to]));

        // Picked from the list before a refresh, or before two of them.
        for refreshes in [1, 2] {
            let (site, dir) = (Site::working().await, cache());
            fill(&dir, 8 * DAY);
            let sources = site.sources(&dir);
            site.set(INDEX, gzipped(&moved));
            let picked_from = sources.lists().await.unwrap();
            assert!(picked_from.index.iter().any(|r| r.path == HD_650));
            settled(&sources).await;
            if refreshes == 2 {
                let newer = format!("{moved}\n- [New](./a/in-ear/New) by X");
                site.set(INDEX, gzipped(newer));
                sources.0.refresh(Kind::Index, Duration::ZERO).await;
            }
            let index = &sources.lists().await.unwrap().index;
            assert!(index.iter().all(|r| r.path != HD_650));
            site.set(moved_to, gzipped(PRESET));
            site.asked();
            assert_eq!(sources.autoeq_preset(HD_650).await.unwrap().len(), 2);
            assert_eq!(site.asked(), sorted([&normal, moved_to]));
        }

        // The same headphones measured with something else are not the same preset.
        let (site, dir) = (Site::working().await, cache());
        fill(&dir, 8 * DAY);
        let other = moved.replace(
            "(2020)) by crinacle on GRAS 43AG-7",
            "(2020)) by crinacle on 711",
        );
        assert_ne!(other, moved);
        site.set(INDEX, gzipped(other));
        site.set(moved_to, gzipped(PRESET));
        let sources = site.sources(&dir);
        sources.lists().await.unwrap();
        settled(&sources).await;
        site.asked();
        assert!(sources.autoeq_preset(HD_650).await.is_err());
        assert_eq!(site.asked(), sorted([&normal, &pinned]));

        // Nowhere at all.
        let (site, dir) = (Site::working().await, cache());
        let sources = site.sources(&dir);
        assert_eq!(
            sources.autoeq_preset(HD_650).await,
            Err(EqError::PresetUnavailable)
        );
        assert_eq!(site.asked(), sorted([&normal, &pinned]));
    }

    #[tokio::test]
    async fn an_unreadable_preset_comes_from_the_tested_version() {
        let (site, cache) = (Site::new().await, cache());
        let normal = format!("/master/results/{HD_650_FILE}");
        let pinned = format!("/pinned/results/{HD_650_FILE}");
        site.set(&pinned, reply(PRESET));
        let sources = site.sources(&cache);
        for bad in [
            "<html>".to_owned(),
            format!("{PRESET}Filter 3: ON LP Fc 100 Hz"),
            format!("{PRESET}Filter 3: ON PK Fc 100 Hz Gain 31 dB Q 1"),
            "Filter 1: ON PK Fc 100 Hz Gain 1 dB Q 1\n".repeat(33),
            format!("{PRESET}{}", " ".repeat(64 * 1024)),
        ] {
            site.set(&normal, reply(bad));
            assert_eq!(sources.autoeq_preset(HD_650).await.unwrap().len(), 2);
            assert_eq!(site.asked(), sorted([&normal, &pinned]));
        }
        // Another address on a server in trouble wouldn't help.
        site.set(&normal, status(503));
        assert!(sources.autoeq_preset(HD_650).await.is_err());
        assert_eq!(site.asked(), [&*normal]);
    }

    #[tokio::test]
    async fn a_blocked_proxy_sends_nothing() {
        let (site, dir) = (Site::working().await, cache());
        site.set(OPRA_BACKUP, reply(OPRA_JSONL));
        let http = ProxiedHttp::blocked("test");
        let sources = Sources::with(site.config(), http.clone(), dir.path().into());
        assert_eq!(sources.lists().await, Err(EqError::ListsUnavailable));
        assert_eq!(
            sources.autoeq_preset(HD_650).await,
            Err(EqError::PresetUnavailable)
        );
        assert_eq!(site.asked(), [""; 0]);

        // The client is taken for each request, so new settings work at once.
        http.replace(&ProxyPlan::Direct, &HostCaps::assume_all_present())
            .unwrap();
        assert!(!sources.lists().await.unwrap().incomplete);

        let dir = cache();
        fill(&dir, 30 * DAY);
        site.asked();
        let sources = Sources::with(
            site.config(),
            ProxiedHttp::blocked("test"),
            dir.path().into(),
        );
        assert!(!sources.lists().await.unwrap().incomplete);
        settled(&sources).await;
        assert_eq!(site.asked(), [""; 0]);
    }

    // The counter behind the advice to turn off the proxy.
    #[tokio::test]
    async fn a_proxy_without_an_answer_is_not_called_unreachable() {
        let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        for proxy in [closed, silent.local_addr().unwrap()] {
            let (site, cache) = (Site::working().await, cache());
            let plan = ProxyPlan::Http {
                host: proxy.ip().to_string(),
                port: proxy.port(),
                creds: None,
            };
            let http = ProxiedHttp::from_plan(&plan, &HostCaps::assume_all_present());
            let mut config = site.config();
            config.silence = Duration::from_millis(300);
            let sources = Sources::with(config, http.clone(), cache.path().into());
            assert_eq!(sources.lists().await, Err(EqError::ListsUnavailable));
            assert!(!http.unreachable(), "{proxy}");
            for _ in 0..2 {
                assert!(sources.autoeq_preset(HD_650).await.is_err());
            }
            assert!(!http.unreachable(), "{proxy}");
            assert_eq!(site.asked(), [""; 0]);
        }
    }

    #[tokio::test]
    async fn a_silent_server_leads_to_the_backup() {
        let after = After::Silence;
        let gate = Some(Arc::new(Semaphore::new(0)));
        for silent in [
            Reply { gate, ..reply("") },
            Reply {
                after,
                ..reply("{")
            },
        ] {
            let (site, backup, cache) = (Site::working().await, Site::new().await, cache());
            site.set(OPRA, silent);
            backup.set(OPRA_BACKUP, gzipped(OPRA_JSONL));
            let mut config = site.config();
            config.silence = Duration::from_secs(2);
            config.lists[Kind::Opra as usize].timeout = Duration::from_secs(60);
            config.lists[Kind::Opra as usize].backup = format!("{}{OPRA_BACKUP}", backup.address);
            let started = Instant::now();
            let lists = Sources::with(config, direct(), cache.path().into())
                .lists()
                .await
                .unwrap();
            assert!(started.elapsed() < Duration::from_secs(30));
            assert_eq!((lists.incomplete, lists.opra.len()), (false, 11));
            assert_eq!(backup.asked(), [OPRA_BACKUP]);
        }
    }

    #[tokio::test]
    async fn a_slow_server_gets_the_full_time() {
        let (site, cache) = (Site::working().await, cache());
        let pieces = OPRA_JSONL.as_bytes().chunks(OPRA_JSONL.len() / 7 + 1);
        let pieces = pieces.map(<[u8]>::to_vec).collect();
        let after = After::Slow(pieces, Duration::from_millis(500));
        site.set(OPRA, Reply { after, ..reply("") });
        let mut config = site.config();
        config.silence = Duration::from_secs(2);
        let started = Instant::now();
        let lists = Sources::with(config, direct(), cache.path().into())
            .lists()
            .await
            .unwrap();
        assert!(started.elapsed() > Duration::from_secs(2));
        assert_eq!((lists.incomplete, lists.opra.len()), (false, 11));
        assert_eq!(site.asked(), sorted([INDEX, RECOMMENDED, OPRA]));

        // But no more than that.
        let mut config = site.config();
        config.lists[Kind::Opra as usize].timeout = Duration::from_millis(600);
        let dir = tempfile::tempdir().unwrap();
        let sources = Sources::with(config, direct(), dir.path().into());
        assert!(sources.lists().await.unwrap().incomplete);
    }

    #[test]
    fn errors_say_nothing_about_the_address() {
        for (error, json) in [
            (EqError::ListsUnavailable, r#"{"kind":"listsUnavailable"}"#),
            (
                EqError::PresetUnavailable,
                r#"{"kind":"presetUnavailable"}"#,
            ),
        ] {
            assert_eq!(serde_json::to_string(&error).unwrap(), json);
        }
    }

    proptest! {
        #[test]
        fn lists_never_panic(text in any::<String>(), odd in "(- \\[[a%/.(]{0,5}\\]\\(\\./[a%25e/.\\\\é]{0,12}\\)( by [a on]{0,9})?\n){0,3}") {
            for text in [text, odd] {
                parse_opra(&text);
                for row in parse_index(&text) {
                    let url = address(AUTOEQ, &row.path).unwrap();
                    prop_assert!(url.starts_with(AUTOEQ));
                }
                parse_recommended(&text);
            }
        }

        #[test]
        fn addresses_keep_the_path(path in "[ -~é]{1,12}(/[ -~é]{1,12}){0,2}") {
            if let Some(url) = address(AUTOEQ, &path) {
                let name = path.rsplit('/').next().unwrap();
                let expected = format!("{AUTOEQ}{path}/{name} ParametricEQ.txt");
                prop_assert_eq!(decode(&url), Some(expected));
                prop_assert!(!url.contains(['?', '#']));
            }
        }
    }

    /// Asks the real servers: each list once and 20 presets. Give a folder in `SONE_EQ_LISTS`;
    /// lists already in it are not downloaded again.
    #[tokio::test]
    #[ignore = "uses the network"]
    async fn real_servers() {
        let dir = PathBuf::from(std::env::var("SONE_EQ_LISTS").expect("SONE_EQ_LISTS"));
        let http = ProxiedHttp::from_plan(&ProxyPlan::Direct, &HostCaps::assume_all_present());
        let sources = Sources::new(http, dir.clone());
        let started = Instant::now();
        let lists = sources.lists().await.unwrap();
        settled(&sources).await;
        println!("lists after {:?}", started.elapsed());
        let counts = [lists.index.len(), lists.recommended.len(), lists.opra.len()];
        println!("rows {counts:?}, incomplete: {}", lists.incomplete);
        assert!(!lists.incomplete);
        for i in 0..20 {
            let row = &lists.index[(i * 2 + 1) * lists.index.len() / 40];
            let bands = sources.autoeq_preset(&row.path).await;
            println!("{}: {bands:?}", row.path);
            assert!(bands.is_ok());
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
}
