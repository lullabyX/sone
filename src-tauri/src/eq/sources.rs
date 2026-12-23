//! Headphone presets from AutoEq and OPRA: downloads the lists, keeps a copy and reads them.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use flate2::write::GzDecoder;
use futures_util::future::join_all;
use reqwest::header::{ACCEPT_ENCODING, CONTENT_ENCODING, USER_AGENT};
use reqwest::StatusCode;
use serde::Deserialize;
use tokio::sync::watch;
use tokio::task::spawn_blocking;

use super::filter::{Band, Shape};
use super::parse::{parse_preset, MAX_BANDS};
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
/// Between two attempts to get a list while there is something to search.
const PAUSE: Duration = Duration::from_secs(5 * 60);

const MAX_TEXT_CHARS: usize = 200;
const MAX_PATH_BYTES: usize = 512;
const MAX_LINK_BYTES: usize = 2048;
const MAX_LINE_BYTES: usize = 64 * 1024;

/// `path` is decoded and relative to AutoEq's `results/`.
#[derive(Clone, PartialEq, Debug)]
pub struct AutoEqRow {
    pub name: String,
    pub path: String,
    pub measured_by: String,
    pub rig: Option<String>,
}

/// A preset by oratory1990. `vendor` is empty if OPRA doesn't know it.
#[derive(Clone, PartialEq, Debug)]
pub struct OpraRow {
    pub id: String,
    pub vendor: String,
    pub model: String,
    pub details: String,
    pub link: Option<String>,
    pub bands: Vec<Band>,
}

/// `recommended` holds paths of `index`. `incomplete` means that one of the lists is missing.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Lists {
    pub index: Vec<AutoEqRow>,
    pub recommended: Vec<String>,
    pub opra: Vec<OpraRow>,
    pub incomplete: bool,
}

pub fn parse_index(md: &str) -> Vec<AutoEqRow> {
    let mut seen = HashSet::new();
    md.lines()
        .filter_map(|line| {
            let (name, path, rest) = read_link(line)?;
            let by = rest.trim().strip_prefix("by ")?;
            let (by, rig) = match by.split_once(" on ") {
                Some((by, rig)) => (by, Some(plain(rig)?)),
                None => (by, None),
            };
            Some(AutoEqRow {
                name,
                path,
                measured_by: plain(by)?,
                rig,
            })
        })
        .filter(|row| seen.insert(row.path.clone()))
        .collect()
}

pub fn parse_recommended(md: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    md.lines()
        .filter_map(|line| read_link(line).map(|(_, path, _)| path))
        .filter(|path| seen.insert(path.clone()))
        .collect()
}

/// Reads `- [name](./path) rest`. Names and paths contain brackets, so the link ends at the
/// last one.
fn read_link(line: &str) -> Option<(String, String, &str)> {
    let (name, rest) = line.strip_prefix("- [")?.split_once("](./")?;
    let (path, rest) = rest.rsplit_once(')')?;
    let path = decode(path)?;
    is_below_results(&path).then_some((plain(name)?, path, rest))
}

/// Text from outside, fit to be shown: on one line, not empty and not too long.
fn plain(text: &str) -> Option<String> {
    let visible: String = text
        .chars()
        // These reverse the text after them.
        .filter(|c| !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let text = visible.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty() && text.chars().count() <= MAX_TEXT_CHARS).then_some(text)
}

/// Replaces `%20` and the like. A `%` without two hex digits stays.
fn decode(text: &str) -> Option<String> {
    let hex = |b: Option<&u8>| char::from(*b?).to_digit(16);
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match (bytes[i], hex(bytes.get(i + 1)), hex(bytes.get(i + 2))) {
            (b'%', Some(high), Some(low)) => {
                decoded.push((high * 16 + low) as u8);
                i += 3;
            }
            (byte, ..) => {
                decoded.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8(decoded).ok()
}

/// Also refuses paths that would lead elsewhere if a server decoded them once more.
fn is_below_results(path: &str) -> bool {
    if path.len() > MAX_PATH_BYTES {
        return false;
    }
    let mut path = path.to_owned();
    loop {
        let fine = path.split('/').all(|part| {
            !matches!(part, "" | "." | "..")
                && !part.contains(|c: char| c == '\\' || c.is_control())
        });
        match decode(&path) {
            Some(decoded) if fine && decoded == path => return true,
            Some(decoded) if fine => path = decoded,
            _ => return false,
        }
    }
}

fn encode(text: &str) -> String {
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

#[derive(Deserialize)]
struct OpraEntry {
    #[serde(rename = "type")]
    kind: String,
    id: String,
    data: OpraData,
}

/// The fields of vendors, products and presets together.
#[derive(Default, Deserialize)]
#[serde(default)]
struct OpraData {
    name: String,
    vendor_id: String,
    product_id: String,
    author: String,
    details: String,
    link: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    parameters: OpraParameters,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct OpraParameters {
    bands: Vec<OpraBand>,
}

#[derive(Deserialize)]
struct OpraBand {
    #[serde(rename = "type")]
    kind: String,
    frequency: Option<f64>,
    gain_db: Option<f64>,
    q: Option<f64>,
}

impl OpraBand {
    fn read(&self) -> Option<Band> {
        let band = Band {
            shape: match self.kind.as_str() {
                "peak_dip" => Shape::Peak,
                "low_shelf" => Shape::LowShelf,
                "high_shelf" => Shape::HighShelf,
                _ => return None,
            },
            freq: self.frequency?,
            gain: self.gain_db?,
            q: self.q?,
        };
        band.in_range().then_some(band)
    }
}

pub fn parse_opra(jsonl: &str) -> Vec<OpraRow> {
    let mut vendors = HashMap::new();
    let mut products = HashMap::new();
    let mut presets = Vec::new();
    for line in jsonl.lines().filter(|line| line.len() <= MAX_LINE_BYTES) {
        let Ok(OpraEntry { kind, id, data }) = serde_json::from_str(line) else {
            continue;
        };
        match kind.as_str() {
            "vendor" => {
                vendors.entry(id).or_insert(data.name);
            }
            "product" => {
                products.entry(id).or_insert((data.vendor_id, data.name));
            }
            "eq" if data.author == "oratory1990" => presets.push((id, data)),
            _ => {}
        }
    }

    let mut seen = HashSet::new();
    presets
        .into_iter()
        .filter_map(|(id, data)| {
            let (vendor, model) = products.get(&data.product_id)?;
            read_opra_preset(id, data, vendors.get(vendor)?, model)
        })
        .filter(|row| seen.insert(row.id.clone()))
        .collect()
}

fn read_opra_preset(id: String, data: OpraData, vendor: &str, model: &str) -> Option<OpraRow> {
    let (vendor, model) = (plain(vendor)?, plain(model)?);
    let is_unknown = vendor == "Unknown";
    let bands = data.parameters.bands;
    if plain(&id)? != id
        || is_unknown && is_test_entry(&model)
        || data.kind != "parametric_eq"
        || bands.is_empty()
        || bands.len() > MAX_BANDS
    {
        return None;
    }
    Some(OpraRow {
        id,
        vendor: if is_unknown { String::new() } else { vendor },
        model,
        details: if data.details.is_empty() {
            String::new()
        } else {
            plain(&data.details)?
        },
        link: data.link.as_deref().and_then(web_link),
        bands: bands.iter().map(OpraBand::read).collect::<Option<_>>()?,
    })
}

/// "Test 1" and "Test 2".
fn is_test_entry(model: &str) -> bool {
    model
        .strip_prefix("Test")
        .is_some_and(|rest| rest.trim_start().bytes().all(|b| b.is_ascii_digit()))
}

fn web_link(link: &str) -> Option<String> {
    let host = server(link.strip_prefix("https://")?);
    let is_host = |b: u8| b.is_ascii_alphanumeric() || b == b'.' || b == b'-';
    let fine = !host.is_empty()
        && host.bytes().all(is_host)
        && link.len() <= MAX_LINK_BYTES
        && link.bytes().all(|b| b.is_ascii_graphic());
    fine.then(|| link.to_owned())
}

/// What comes before the path in an address without its `https://`.
fn server(address: &str) -> &str {
    address.split(['/', '?', '#']).next().unwrap_or_default()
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
            Rows::Index(rows) => lists.index = rows,
            Rows::Recommended(rows) => lists.recommended = rows,
            Rows::Opra(rows) => lists.opra = rows,
        }
        lists.incomplete = self.copies.iter().any(|copy| copy.from.is_none());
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
            .and_then(|()| write_atomic(&path, text.as_bytes()))
            .and_then(|()| {
                let file = fs::File::options().write(true).open(&path)?;
                Ok(file.set_modified(from)?)
            });
        if let Err(e) = saved {
            log::warn!("[eq] couldn't keep a copy of a preset list: {e}");
        }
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
            state.lists.index.iter().find(|r| r.path == path)?.clone()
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
mod tests {
    use super::*;
    use crate::proxy::{HostCaps, ProxyPlan};
    use flate2::{write::GzEncoder, Compression};
    use proptest::prelude::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::Semaphore;

    const INDEX_MD: &str = include_str!("fixtures/presets/autoeq_index.md");
    const RECOMMENDED_MD: &str = include_str!("fixtures/presets/autoeq_recommended.md");
    const OPRA_JSONL: &str = include_str!("fixtures/presets/opra.jsonl");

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
    struct Reply {
        status: u16,
        headers: String,
        body: Vec<u8>,
        after: After,
        /// Waits for a permit before answering.
        gate: Option<Arc<Semaphore>>,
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

    fn gzipped(body: impl AsRef<[u8]>) -> Reply {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(body.as_ref()).unwrap();
        Reply {
            headers: "Content-Encoding: gzip\r\n".into(),
            ..reply(encoder.finish().unwrap())
        }
    }

    fn status(status: u16) -> Reply {
        Reply {
            status,
            ..reply("404: Not Found")
        }
    }

    /// Answers 404 to everything that has no reply.
    #[derive(Clone)]
    struct Site {
        address: String,
        replies: Arc<Mutex<HashMap<String, Reply>>>,
        requests: Arc<Mutex<Vec<String>>>,
    }

    impl Site {
        async fn new() -> Self {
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
        async fn working() -> Self {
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

        fn set(&self, path: &str, reply: Reply) {
            self.replies.lock().unwrap().insert(path.into(), reply);
        }

        /// The paths asked for since the last call, sorted.
        fn asked(&self) -> Vec<String> {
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

        fn sources(&self, cache: &tempfile::TempDir) -> Sources {
            Sources::with(self.config(), direct(), cache.path().into())
        }
    }

    fn sorted<const N: usize>(mut paths: [&str; N]) -> [&str; N] {
        paths.sort();
        paths
    }

    fn direct() -> ProxiedHttp {
        ProxiedHttp::from_plan(&ProxyPlan::Direct, &HostCaps::assume_all_present())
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

    fn line(name: &str, path: &str) -> String {
        format!("- [{name}](./{path}) by X")
    }

    fn eq(id: &str, details: &str, bands: &str) -> String {
        format!(
            r#"{{"type":"eq","id":"{id}","data":{{"author":"oratory1990","details":"{details}","type":"parametric_eq","parameters":{{"gain_db":-3,"bands":[{bands}]}},"product_id":"acme::one"}}}}"#
        )
    }

    /// `eqs` with the vendor and the product they belong to.
    fn opra(eqs: &[String]) -> Vec<OpraRow> {
        let mut lines = vec![
            r#"{"type":"product","id":"acme::one","data":{"name":"One","vendor_id":"acme"}}"#
                .to_owned(),
        ];
        lines.extend_from_slice(eqs);
        lines.push(r#"{"type":"vendor","id":"acme","data":{"name":"Acme"}}"#.into());
        parse_opra(&lines.join("\n"))
    }

    const GOOD_BAND: &str = r#"{"type":"peak_dip","frequency":100,"gain_db":3,"q":1}"#;

    #[test]
    fn index_rows() {
        let line = "- [Sennheiser HD 650 (2020)](./crinacle/GRAS%2043AG-7%20over-ear/Sennheiser%20HD%20650%20(2020)) by crinacle on GRAS 43AG-7";
        let row = AutoEqRow {
            name: "Sennheiser HD 650 (2020)".into(),
            path: HD_650.into(),
            measured_by: "crinacle".into(),
            rig: Some("GRAS 43AG-7".into()),
        };
        assert_eq!(parse_index(line), std::slice::from_ref(&row));
        assert_eq!(
            parse_index(&format!("# Index\r\n\r\n{line}\r\n{line}\r\n")),
            [row]
        );

        let rows = parse_index(INDEX_MD);
        assert_eq!(rows.len(), 39);
        let find = |name| rows.iter().find(|r| r.name == name).unwrap();
        let buds = find("Beats Studio Buds +");
        assert_eq!(buds.path, "freeryder05/in-ear/Beats Studio Buds +");
        assert_eq!(
            (buds.measured_by.as_str(), &buds.rig),
            ("freeryder05", &None)
        );
        let ecoute = find("écoute Audio TH1 (ANC off, Harman curve)");
        assert!(ecoute
            .path
            .ends_with("/écoute Audio TH1 (ANC off, Harman curve)"));
        assert!(rows
            .iter()
            .any(|r| r.rig.as_deref() == Some("Bruel & Kjaer 5128")));
    }

    #[test]
    fn recommended_paths_are_in_the_index() {
        let paths = parse_recommended(RECOMMENDED_MD);
        assert_eq!(paths.len(), 24);
        let index = parse_index(INDEX_MD);
        for path in &paths {
            assert!(index.iter().any(|r| r.path == *path), "{path}");
        }
    }

    #[test]
    fn only_paths_below_results_are_used() {
        for path in [
            "../x/y",
            "a/../y",
            "a/x/..",
            "a/%2e%2e/y",
            "a/%2E./y",
            "a%2f..%2fy/z",
            "a/%252e%252e/y",
            "a/%25252e%25252e/y",
            "a/./y",
            "/etc/x",
            "/example.com/x",
            "%2fexample.com/x",
            "https://example.com/x",
            "a//y",
            "a/y/",
            "a/x\\..\\y",
            "a/%5c..%5cy",
            "a/x%0ay",
            "a/x%00",
            "a/%ff",
            "",
        ] {
            assert_eq!(parse_index(&line("X", path)), [], "{path}");
            assert!(parse_recommended(&line("X", path)).is_empty(), "{path}");
        }
        for line in [
            "- [X](https://example.com/a/x) by X",
            "- [X](//example.com/a/x) by X",
            "- [X](/a/x) by X",
            "- [X](../a/x) by X",
            "- [](./a/x) by X",
            "- [X](./a/x)",
            "- [X](./a/x by X",
        ] {
            assert_eq!(parse_index(line), [], "{line}");
        }
        assert_eq!(
            parse_index(&line("X", &format!("a/{}", "x".repeat(600)))),
            []
        );
        assert_eq!(
            parse_index(&line("100% X", "a/100%25%20X"))[0].path,
            "a/100% X"
        );
    }

    #[test]
    fn names_stay_plain_text() {
        let rows = parse_index(
            &[
                line("<b>X</b> &amp; \u{1b}[31mred\u{202e}", "a/x"),
                line(&"x".repeat(201), "a/long"),
                line(&"é".repeat(200), "a/fits"),
            ]
            .join("\n"),
        );
        assert_eq!(rows[0].name, "<b>X</b> &amp; [31mred");
        assert_eq!(rows[1].path, "a/fits");
        assert_eq!(rows.len(), 2);

        let details = r"Harman\u0000 \n<script>\u2066";
        assert_eq!(
            opra(&[eq("a", details, GOOD_BAND)])[0].details,
            "Harman <script>"
        );
    }

    #[test]
    fn only_oratory1990_from_opra() {
        let rows = parse_opra(OPRA_JSONL);
        let ids: Vec<_> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "sennheiser:hd_650::oratory1990_harman_target",
                "sennheiser:hd650::oratory1990_harman_target",
                "sennheiser:hd650::oratory1990_harman_target_6_band_eq",
                "sennheiser:hd650::oratory1990_harman_target_10_band_graphic_eq",
                "koss:ksc75x::oratory1990_harman_target_yaxi_earpads_graphic_eq",
                "koss:ksc75x::oratory1990_harman_target_yaxi_earpads",
                "hifiman:sundara::oratory1990_harman_target_pre_2020_earpad_revision",
                "hifiman:sundara::oratory1990_harman_target_2020_revised_earpads",
                "hifiman:sundara::oratory1990_harman_target_dekoni_sheepskin_earpads",
                "unknown:rock_zircon::oratory1990_harman_target",
                "unknown:rock_zircon::oratory1990_usound_target",
            ]
        );
        assert_eq!(
            (&*rows[0].vendor, &*rows[0].model),
            ("Sennheiser", "HD 650")
        );
        assert_eq!(rows[0].link, None);
        assert!(rows[1]
            .link
            .as_ref()
            .is_some_and(|l| l.starts_with("https://www.dropbox.com/") && l.contains(".pdf")));
        assert_eq!(rows[5].details, "Harman Target • Yaxi earpads");
        assert_eq!((&*rows[9].vendor, &*rows[9].model), ("", "Rock Zircon"));
        assert!(rows.iter().all(|r| !r.bands.is_empty()));
    }

    #[test]
    fn opra_presets_are_used_whole_or_not_at_all() {
        let shelves = r#"{"type":"low_shelf","frequency":105,"gain_db":-1.5,"q":0.7},{"type":"high_shelf","frequency":9000,"gain_db":2,"q":0.6}"#;
        let expected = [
            (Shape::Peak, 100.0, 3.0, 1.0),
            (Shape::LowShelf, 105.0, -1.5, 0.7),
            (Shape::HighShelf, 9000.0, 2.0, 0.6),
        ]
        .map(|(shape, freq, gain, q)| Band {
            shape,
            freq,
            gain,
            q,
        });
        let rows = opra(&[eq("a", "", &format!("{GOOD_BAND},{shelves}"))]);
        assert_eq!(rows[0].bands, expected);

        for bad in [
            r#"{"type":"low_pass","frequency":10000,"slope":12}"#,
            r#"{"type":"band_pass","frequency":100,"gain_db":3,"q":1}"#,
            r#"{"type":"peak_dip","frequency":4.9,"gain_db":3,"q":1}"#,
            r#"{"type":"peak_dip","frequency":24001,"gain_db":3,"q":1}"#,
            r#"{"type":"peak_dip","frequency":100,"gain_db":30.1,"q":1}"#,
            r#"{"type":"peak_dip","frequency":100,"gain_db":3,"q":0}"#,
            r#"{"type":"peak_dip","frequency":100,"gain_db":3}"#,
            r#"{"type":"peak_dip","frequency":100,"q":1}"#,
            r#"{"type":"peak_dip","gain_db":3,"q":1}"#,
            r#"{"type":"peak_dip","frequency":1e999,"gain_db":3,"q":1}"#,
            r#"{"type":"peak_dip","frequency":"100","gain_db":3,"q":1}"#,
        ] {
            assert_eq!(
                opra(&[eq("a", "", &format!("{GOOD_BAND},{bad}"))]),
                [],
                "{bad}"
            );
        }
        assert_eq!(opra(&[eq("a", "", "")]), []);
        let many = |n| opra(&[eq("a", "", &vec![GOOD_BAND; n].join(","))]).len();
        assert_eq!((many(32), many(33)), (1, 0));
    }

    #[test]
    fn odd_opra_lines_are_left_out() {
        let good = eq("good", "x", GOOD_BAND);
        let deep = format!(r#"{{"type":"eq","id":"d","data":{}"#, "[".repeat(50_000));
        let deep_unknown = format!(
            r#"{{"type":"vendor","id":"d","data":{{"x":{}{}}}}}"#,
            "[".repeat(20_000),
            "]".repeat(20_000)
        );
        let huge = eq("huge", "x", GOOD_BAND) + &" ".repeat(MAX_LINE_BYTES);
        let other_type = good
            .replace("parametric_eq", "graphic_eq")
            .replace("good", "g");
        let no_product = good.replace("acme::one", "acme::two").replace("good", "n");
        let rows = opra(&[
            deep,
            deep_unknown,
            huge,
            other_type,
            no_product,
            "not json".into(),
            "[]".into(),
            r#"{"type":"eq"}"#.into(),
            "{\"type\":\"eq\",\"id\":\"\u{0}\"}".into(),
            good.clone(),
            good.replace("\"details\":\"x\"", "\"details\":\"second\""),
        ]);
        assert_eq!(rows.len(), 1);
        assert_eq!((&*rows[0].id, &*rows[0].details), ("good", "x"));
    }

    #[test]
    fn only_https_links_are_kept() {
        let link = |link: &str| {
            let with = format!(r#""link":"{link}","details""#);
            opra(&[eq("a", "x", GOOD_BAND).replace("\"details\"", &with)])
                .remove(0)
                .link
        };
        let pdf = "https://www.dropbox.com/s/abc/HD%20650.pdf?dl=0";
        assert_eq!(link(pdf).as_deref(), Some(pdf));
        for bad in [
            "",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "http://example.com/a.pdf",
            "https://",
            "https:///a.pdf",
            "https://user@example.com/a.pdf",
            "https://example.com\\\\@example.org/a.pdf",
            "https://example.com/a b.pdf",
            "https://example.com/\\u202e.pdf",
            "example.com",
        ] {
            assert_eq!(link(bad), None, "{bad}");
        }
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
        assert_eq!(index.backup, "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/7ae0f56d53074872b028649617a22bbb4232feb7/results/INDEX.md");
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
        config.silence = Duration::from_millis(300);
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
        let newer = format!("{INDEX_MD}\n{}", line("New", "a/in-ear/New"));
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
        assert_eq!(site.asked(), sorted([&normal, &pinned]));

        // Found through the new list.
        let (site, dir) = (Site::working().await, cache());
        fill(&dir, DAY);
        site.set(INDEX, gzipped(&moved));
        site.set(moved_to, gzipped(PRESET));
        let sources = site.sources(&dir);
        sources.lists().await.unwrap();
        assert_eq!(sources.autoeq_preset(HD_650).await.unwrap().len(), 2);
        assert_eq!(site.asked(), sorted([INDEX, &normal, moved_to]));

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
            config.silence = Duration::from_millis(300);
            config.lists[Kind::Opra as usize].backup = format!("{}{OPRA_BACKUP}", backup.address);
            let started = Instant::now();
            let lists = Sources::with(config, direct(), cache.path().into())
                .lists()
                .await
                .unwrap();
            assert!(started.elapsed() < Duration::from_secs(5));
            assert_eq!((lists.incomplete, lists.opra.len()), (false, 11));
            assert_eq!(backup.asked(), [OPRA_BACKUP]);
        }
    }

    #[tokio::test]
    async fn a_slow_server_gets_the_full_time() {
        let (site, cache) = (Site::working().await, cache());
        let pieces = OPRA_JSONL.as_bytes().chunks(OPRA_JSONL.len() / 7 + 1);
        let pieces = pieces.map(<[u8]>::to_vec).collect();
        let after = After::Slow(pieces, Duration::from_millis(250));
        site.set(OPRA, Reply { after, ..reply("") });
        let mut config = site.config();
        config.silence = Duration::from_secs(1);
        let started = Instant::now();
        let lists = Sources::with(config, direct(), cache.path().into())
            .lists()
            .await
            .unwrap();
        assert!(started.elapsed() > Duration::from_millis(1500));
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
        let sources = Sources::new(direct(), dir.clone());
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
