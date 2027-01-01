//! What is playing, on which output, and what that output should sound like.

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

use serde::Serialize;

use super::engine::{EqSlot, EqTarget};
use super::filter::{design, level, Band, Taste};
use super::output::{device_part, exclusive_output, guess_pcm, saved_key, Reading, DEFAULT_OUTPUT};
use super::store::{EqStore, FileProblem, Preset, Profile, UndoSteps};
use super::watch::{watch, Pactl, SystemPactl};
use super::OutputId;
use crate::signal_path::EqPath;

/// What the sound server plays into when there is no device.
pub(super) const NO_DEVICE: &str = "sink:auto_null";
/// The key of an output we can't identify. It has no sound of its own and nothing is saved for it.
const UNKNOWN: &str = "";

/// How the pipeline playing now was built, whatever the settings say.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Playing {
    Nothing,
    Normal,
    Exclusive,
    BitPerfect,
}

impl Playing {
    fn has_stream(self) -> bool {
        self == Self::Normal
    }
}

/// The audio settings.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Modes {
    pub exclusive: bool,
    pub bit_perfect: bool,
    pub device: Option<String>,
}

#[derive(Clone, Copy, Default, PartialEq, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    #[default]
    Ready,
    BitPerfect,
    /// Bit-perfect is off, but the song still plays that way.
    AfterTrack,
}

/// What the shortcut did.
#[derive(Clone, Copy, PartialEq, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Toggled {
    On,
    Off,
    /// Nothing, as there is no equalizer in this mode.
    BitPerfect,
}

#[derive(Clone, Default, PartialEq, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputView {
    /// Empty while the output isn't known; it can't be changed then.
    pub key: String,
    /// Empty for `DEFAULT_OUTPUT`, which the interface has a translated name for. Without a key,
    /// it is empty or the id of the exclusive device.
    pub name: String,
    pub on: bool,
    pub taste: Taste,
    pub taste_moved: bool,
    pub preset: Option<String>,
    pub also_used_on: Vec<OutputId>,
}

#[derive(Clone, Default, PartialEq, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EqState {
    pub rev: u64,
    pub status: Status,
    pub current: OutputView,
    /// An exclusive output waiting for the next track.
    pub next: Option<OutputView>,
    pub presets: Vec<Preset>,
    /// The sound playing now is changed by the equalizer.
    pub changing: bool,
    /// Estimated loudness the equalizer takes away, never below 0.
    pub quieter_db: f64,
    pub can_hold: bool,
    /// How long until a change is heard.
    pub delay_ms: u32,
    /// False when all normal-mode outputs share one profile.
    pub can_tell_outputs: bool,
    /// The current exclusive output has several ports, and exclusive mode can't see which is used.
    pub shared_ports: bool,
    /// The last changes aren't in the file yet, as it couldn't be written.
    pub save_failed: bool,
    /// Only worth a word once someone looks at the equalizer or changes something.
    pub file_problem: Option<FileProblem>,
    pub changed_despite_problem: bool,
    pub undo: UndoSteps,
}

impl EqState {
    /// What the signal path shows. `None` while the sound isn't changed.
    pub fn path(&self) -> Option<EqPath> {
        if !self.changing {
            return None;
        }
        let used = self.current.preset.as_ref();
        let preset = self.presets.iter().find(|p| Some(&p.id) == used);
        Some(EqPath {
            name: preset.map(|p| p.name.clone()).filter(|n| !n.is_empty()),
            unnamed: preset.and_then(|p| p.unnamed),
            quieter_db: self.quieter_db.round(),
        })
    }
}

/// An audio path's slot, the output it plays on and what it was told last.
struct Fed {
    slot: Weak<EqSlot>,
    output: String,
    target: EqTarget,
}

struct Facts {
    store: EqStore,
    playing: Playing,
    modes: Modes,
    /// `None` until the first reading.
    has_pactl: Option<bool>,
    /// Set once no sound server was found: whether that was during a song.
    no_server: Option<bool>,
    normal: Option<OutputId>,
    /// The exclusive output the settings ask for.
    chosen: OutputId,
    /// The device opened last, and its output.
    opened: Option<(String, OutputId)>,
    normal_fed: Fed,
    exclusive_fed: Vec<Fed>,
    hold: Option<String>,
    /// Learned since launch. Saved only for people who use the equalizer. The names are those of
    /// the sound server.
    names: BTreeMap<String, String>,
    pcms: BTreeMap<String, OutputId>,
    /// The jack of each card that played last in normal mode; `None` if the card itself did.
    jacks: BTreeMap<String, Option<String>>,
    /// A card opened while its jack waited for a preset: the copy follows when that is there.
    late_copy: Option<(String, String)>,
    moved_to: Option<Option<String>>,
    behind: BTreeMap<String, OutputId>,
    /// While the device behind EasyEffects is known: the key of its sink and what was last seen
    /// there.
    left_there: Option<(String, Profile)>,
    state: EqState,
}

/// The one place that knows the saved sounds and what is playing. Its lock is only held for work
/// in memory, so the audio worker can call it.
pub struct Equalizer {
    normal: Arc<EqSlot>,
    sys: PathBuf,
    proc: PathBuf,
    on_change: Box<dyn Fn(EqState) + Send + Sync>,
    write: Box<dyn Fn() + Send + Sync>,
    /// Ends the watcher's processes. Set once it runs, or once it no longer may.
    stop: OnceLock<Box<dyn Fn() + Send + Sync>>,
    /// Makes the watcher read the output again.
    wake: OnceLock<Box<dyn Fn() + Send + Sync>>,
    facts: Mutex<Facts>,
}

impl Drop for Equalizer {
    fn drop(&mut self) {
        self.wake_watcher();
    }
}

impl Equalizer {
    /// `sys` is `/sys`, `proc` is `/proc`. `on_change` gets every new state, sometimes out of
    /// order: the one with the highest `rev` counts.
    pub fn new(
        store: EqStore,
        sys: PathBuf,
        proc: PathBuf,
        on_change: Box<dyn Fn(EqState) + Send + Sync>,
    ) -> Arc<Self> {
        let normal = EqSlot::new();
        let write = Box::new(store.flusher());
        let mut facts = Facts {
            store,
            playing: Playing::Nothing,
            modes: Modes::default(),
            has_pactl: None,
            no_server: None,
            normal: None,
            chosen: unknown(""),
            opened: None,
            normal_fed: Fed {
                slot: Arc::downgrade(&normal),
                output: UNKNOWN.into(),
                target: EqTarget::default(),
            },
            exclusive_fed: Vec::new(),
            hold: None,
            names: BTreeMap::new(),
            pcms: BTreeMap::new(),
            jacks: BTreeMap::new(),
            late_copy: None,
            moved_to: None,
            behind: BTreeMap::new(),
            left_there: None,
            state: EqState::default(),
        };
        facts.refresh();
        let hub = Arc::new(Self {
            normal,
            sys,
            proc,
            on_change,
            write,
            stop: OnceLock::new(),
            wake: OnceLock::new(),
            facts: Mutex::new(facts),
        });
        let told = Arc::downgrade(&hub);
        hub.lock().store.on_save_turned(move || {
            if let Some(hub) = told.upgrade() {
                hub.change(|_| ());
            }
        });
        hub
    }

    pub fn normal_slot(&self) -> Arc<EqSlot> {
        Arc::clone(&self.normal)
    }

    /// The device was opened. Its slot has the right sound when this returns.
    pub fn bind_exclusive(&self, slot: &Arc<EqSlot>, device_id: &str, card: u32, pcm: u32) {
        let found = identified(exclusive_output(&self.sys, &self.proc, card, pcm));
        self.change(|f| f.opened(slot, device_id, found));
    }

    pub fn set_playing(&self, p: Playing) {
        let before = self.change(|f| std::mem::replace(&mut f.playing, p));
        // The output is now read from the stream, or no longer, and the sound server may have
        // nothing to report.
        if before.has_stream() != p.has_stream() {
            self.wake_watcher();
        }
    }

    /// SONE should have a stream on the sound server.
    pub fn expects_stream(&self) -> bool {
        self.lock().playing.has_stream()
    }

    /// Some output has something set.
    pub fn is_used(&self) -> bool {
        self.lock().store.is_used()
    }

    /// Follows changes of output from now on. Later calls only read the output again: PipeWire
    /// doesn't report that a paused stream was moved.
    pub fn ensure_watching(self: &Arc<Self>) {
        self.ensure_watching_with(SystemPactl::default());
    }

    pub(super) fn ensure_watching_with(self: &Arc<Self>, pactl: impl Pactl + Clone + Sync) {
        let mut started = false;
        self.stop.get_or_init(|| {
            started = true;
            watch(pactl.clone(), Arc::downgrade(self));
            Box::new(move || pactl.stop())
        });
        if !started {
            self.wake_watcher();
        }
    }

    /// With `watch`, also `ensure_watching`. Without it, nothing starts.
    pub fn state_for(self: &Arc<Self>, watch: bool) -> EqState {
        self.state_with(watch, SystemPactl::default())
    }

    pub(super) fn state_with(
        self: &Arc<Self>,
        watch: bool,
        pactl: impl Pactl + Clone + Sync,
    ) -> EqState {
        if watch {
            self.ensure_watching_with(pactl);
        }
        self.state()
    }

    /// Ends the watcher's processes for good. SONE's own end does that too, but a restart that
    /// keeps the process would inherit them.
    pub fn stop_watching(&self) {
        self.stop.get_or_init(|| Box::new(|| {}))();
    }

    pub(super) fn wake_with(&self, wake: Box<dyn Fn() + Send + Sync>) {
        self.wake.set(wake).ok();
    }

    fn wake_watcher(&self) {
        if let Some(wake) = self.wake.get() {
            wake();
        }
    }

    pub(super) fn sys(&self) -> &Path {
        &self.sys
    }

    pub fn set_modes(&self, m: Modes) {
        let found = m.exclusive_device().and_then(|d| self.look_up(d));
        self.change(|f| {
            f.modes = m;
            f.choose(found);
        });
    }

    /// `None` is not a change of output.
    pub fn output_seen(&self, r: Option<Reading>, has_pactl: bool) {
        // The exclusive device may have been plugged in since we last looked.
        let device = self.lock().modes.exclusive_device().map(str::to_string);
        let found = device.as_deref().and_then(|d| self.look_up(d));
        self.change(|f| {
            f.has_pactl = Some(has_pactl);
            if let Some(r) = r.filter(|r| r.output.key != NO_DEVICE) {
                f.normal_output_is(r);
            }
            if f.modes.exclusive_device() == device.as_deref() {
                f.choose(found);
            }
        });
    }

    /// No sound server has answered since launch. `in_song`: SONE already had a stream when the
    /// search began. Opening the stream can start a server, so only that is final.
    pub(super) fn no_server_found(&self, in_song: bool) {
        self.change(|f| f.no_server = Some(in_song || f.no_server == Some(true)));
    }

    /// A sound server has answered. A song that plays without it goes on as before.
    pub(super) fn server_answered(&self) {
        self.change(|f| {
            let plays_without = f.no_server == Some(true) && f.playing.has_stream();
            f.no_server = f.no_server.filter(|_| plays_without);
        });
    }

    /// Plays the current output's original. Ends by itself when the output changes or there is
    /// nothing to compare any more.
    pub fn hold(&self, output: &str, on: bool) {
        self.change(|f| {
            if !on {
                f.hold = None;
            } else if f.state.can_hold && f.state.current.key == output {
                f.hold = Some(output.into());
            }
        });
    }

    /// Switches the current output on or off. `None` if it isn't known.
    pub fn toggle(&self) -> Option<Toggled> {
        self.change(|f| {
            let Place {
                status, current, ..
            } = f.place();
            if status == Status::BitPerfect {
                return Some(Toggled::BitPerfect);
            }
            if current.key == UNKNOWN {
                return None;
            }
            let on = !f.store.profile(&current.key).on;
            f.store.set_on(&current.key, on);
            Some(if on { Toggled::On } else { Toggled::Off })
        })
    }

    /// Changes the store, then updates every audio path and the interface. `f` must not call the
    /// equalizer, nor wait for anything.
    pub fn edit<R>(&self, f: impl FnOnce(&mut EqStore) -> R) -> R {
        self.change(|facts| f(&mut facts.store))
    }

    pub fn state(&self) -> EqState {
        self.lock().state.clone()
    }

    /// Writes what isn't saved yet and waits for it.
    pub fn flush(&self) {
        (self.write)();
    }

    fn lock(&self) -> MutexGuard<'_, Facts> {
        self.facts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change<R>(&self, f: impl FnOnce(&mut Facts) -> R) -> R {
        let mut facts = self.lock();
        // After a panic, what did change still has to reach the audio paths.
        let result = catch_unwind(AssertUnwindSafe(|| f(&mut facts)));
        let news = facts.refresh();
        drop(facts);
        if let Some(state) = news {
            (self.on_change)(state);
        }
        result.unwrap_or_else(|panic| resume_unwind(panic))
    }

    /// The output a device id will probably open. Reads files.
    fn look_up(&self, device: &str) -> Option<OutputId> {
        let (card, pcm) = guess_pcm(&self.proc, device)?;
        identified(exclusive_output(&self.sys, &self.proc, card, pcm))
    }
}

impl Modes {
    fn is_exclusive(&self) -> bool {
        self.exclusive || self.bit_perfect
    }

    fn exclusive_device(&self) -> Option<&str> {
        self.device.as_deref().filter(|_| self.is_exclusive())
    }
}

fn unknown(name: &str) -> OutputId {
    OutputId {
        key: UNKNOWN.into(),
        name: name.into(),
    }
}

/// `default` belongs to people without `pactl`. Here it means the card can't be identified.
fn identified(o: OutputId) -> Option<OutputId> {
    (o.key != DEFAULT_OUTPUT).then_some(o)
}

fn same_card(a: &OutputId, b: &OutputId) -> bool {
    let card = |o: &OutputId| o.key.rsplit_once('/').map(|(card, _)| card.to_string());
    card(a) == card(b)
}

fn is_active(bands: &[Band]) -> bool {
    bands.iter().any(|b| b.gain != 0.0)
}

fn quieter_db(bands: &[Band]) -> f64 {
    const RATE: f64 = 48_000.0;
    0.0 - level(&design(bands, RATE), RATE).loudness_db
}

/// What people see as the output playing now, and the one after it.
struct Place {
    status: Status,
    current: OutputId,
    exclusive: bool,
    next: Option<OutputId>,
}

impl Facts {
    fn normal_output_is(&mut self, mut r: Reading) {
        let sink_key = format!("sink:{}", r.sink);
        if r.output.key == sink_key {
            let device = self.behind.get(&r.sink).cloned();
            if let Some(last) = device.or_else(|| self.store.device_behind(&r.sink)) {
                r.output = last;
            }
        }
        let saved = self.store.outputs().map(|(key, _)| key);
        let key = match saved_key(&r.output.key, saved) {
            Some(old) => old.to_string(),
            None => r.output.key,
        };
        let name = r.output.name;
        self.names.insert(key.clone(), name.clone());
        let card = device_part(&key);
        let jack = (card != key).then(|| key.clone());
        self.jacks.insert(card.into(), jack);
        if r.behind {
            // Until the first song, only the sink was known.
            if self.normal.as_ref().is_some_and(|o| o.key == sink_key) {
                self.store.pass_on(&sink_key, &key);
            }
            let (key, name) = (key.clone(), name.clone());
            self.behind.insert(r.sink, OutputId { key, name });
            let left = self.store.profile(&sink_key);
            self.left_there = Some((sink_key, left));
        } else if self.normal.as_ref().is_some_and(|o| o.key != key) {
            self.left_there = None;
        }
        self.normal = Some(OutputId { key, name });
        self.moved_to = Some(r.moved_to);
    }

    /// A list opened before the song still chooses for EasyEffects' sink.
    fn pass_on_late_choice(&mut self) {
        let (Some((sink, seen)), Some(device)) = (&mut self.left_there, &self.normal) else {
            return;
        };
        let now = self.store.profile(sink);
        let has_new_preset = now.preset.is_some() && now.preset != seen.preset;
        let has_new_taste = now.taste.is_some() && now.taste != seen.taste;
        if has_new_preset || has_new_taste {
            self.store.pass_on(sink, &device.key);
        }
        *seen = self.store.profile(sink);
    }

    fn opened(&mut self, slot: &Arc<EqSlot>, device: &str, found: Option<OutputId>) {
        let last = self.last_output(device);
        let output = match found {
            Some(o) => {
                // Last time's may have a better name.
                let o = last.filter(|l| l.key == o.key).unwrap_or(o);
                self.pcms.insert(device.into(), o.clone());
                if self.modes.device.as_deref() == Some(device) {
                    self.chosen = o.clone();
                }
                self.late_copy = self.start_from_jack(&o.key);
                o
            }
            None => unknown(device),
        };
        self.exclusive_fed.retain(|f| f.slot.strong_count() > 0);
        let is_this = |f: &&mut Fed| std::ptr::eq(f.slot.as_ptr(), Arc::as_ptr(slot));
        match self.exclusive_fed.iter_mut().find(is_this) {
            Some(fed) => fed.output = output.key.clone(),
            None => self.exclusive_fed.push(Fed {
                slot: Arc::downgrade(slot),
                output: output.key.clone(),
                target: EqTarget::default(),
            }),
        }
        self.opened = Some((device.into(), output));
    }

    /// `found` is a guess, and device ids contain card numbers, which change between boots. So
    /// what the device was last time counts unless another card has its place now.
    fn choose(&mut self, found: Option<OutputId>) {
        let device = self.modes.device.clone().unwrap_or_default();
        let output = match (found, self.last_output(&device)) {
            (Some(found), Some(last)) if same_card(&found, &last) => Some(last),
            (Some(found), _) => Some(found),
            (None, last) => last,
        };
        self.chosen = match output {
            Some(o) if self.modes.is_exclusive() => o,
            _ => unknown(&device),
        };
    }

    /// A card with several jacks is one output in exclusive mode, where nobody can tell which
    /// jack plays. Until something is set for it there, it starts with the sound of its jack that
    /// played last in normal mode. Only when the card is opened or shown with nothing playing:
    /// a song never changes its sound because a jack was seen. Returns card and jack if the
    /// jack's sound isn't settled yet, so that the copy has to follow.
    fn start_from_jack(&mut self, card: &str) -> Option<(String, String)> {
        let jack = match self.jacks.get(card) {
            Some(seen) => seen.clone(),
            None => self.store.jack_of(card),
        }?;
        self.store.start_from(&jack, card);
        let is_late = !self.store.was_set(card) && self.store.is_settling(&jack);
        is_late.then(|| (card.into(), jack))
    }

    /// The preset the jack waited for when its card was opened has come, or won't.
    fn copy_late(&mut self) {
        let Some((card, jack)) = &self.late_copy else {
            return;
        };
        self.store.start_from(jack, card);
        if self.store.was_set(card) || !self.store.is_settling(jack) {
            self.late_copy = None;
        }
    }

    fn last_output(&self, device: &str) -> Option<OutputId> {
        let last = self.pcms.get(device).cloned();
        last.or_else(|| self.store.pcm_of(device))
    }

    /// An exclusive output comes with ALSA's name; prefer the one people know.
    fn name_of(&self, o: &OutputId) -> String {
        if let Some(name) = self.names.get(&o.key) {
            return name.clone();
        }
        let saved = self.store.profile(&o.key).name;
        if !saved.is_empty() && saved != o.name {
            return saved;
        }
        self.only_port(&o.key).unwrap_or(&o.name).into()
    }

    /// With names of several ports, none of them is right for all. That can change at any time,
    /// so this name is only for showing.
    fn only_port(&self, key: &str) -> Option<&str> {
        let ports: BTreeSet<&str> = self
            .known_outputs()
            .filter(|(k, name)| *k != key && device_part(k) == key && !name.is_empty())
            .map(|(_, name)| name)
            .collect();
        ports.first().copied().filter(|_| ports.len() == 1)
    }

    fn known_outputs(&self) -> impl Iterator<Item = (&str, &str)> {
        let seen = self.names.iter().map(|(k, n)| (k.as_str(), n.as_str()));
        seen.chain(self.store.outputs())
    }

    fn normal_output(&self) -> OutputId {
        let no_server = match self.no_server {
            Some(in_song) => in_song || !self.playing.has_stream(),
            None => false,
        };
        match &self.normal {
            Some(o) if self.has_pactl != Some(false) => o.clone(),
            None if self.has_pactl != Some(false) && !no_server => unknown(""),
            _ => OutputId {
                key: DEFAULT_OUTPUT.into(),
                name: String::new(),
            },
        }
    }

    fn place(&self) -> Place {
        let status = match self.playing {
            _ if self.modes.bit_perfect => Status::BitPerfect,
            // Leaving exclusive mode moves the song at once.
            Playing::BitPerfect if self.modes.exclusive => Status::AfterTrack,
            _ => Status::Ready,
        };
        let (current, exclusive, next) = match (self.playing, &self.opened) {
            _ if !self.modes.is_exclusive() => (self.normal_output(), false, None),
            (Playing::Normal, _) => (self.normal_output(), false, Some(&self.chosen)),
            (Playing::Exclusive, Some((device, output))) => {
                let stays = self.modes.device.as_ref() == Some(device);
                (output.clone(), true, Some(&self.chosen).filter(|_| !stays))
            }
            _ => (self.chosen.clone(), true, None),
        };
        // The same output in another mode keeps its sound, so nothing is waiting.
        let next = next
            .filter(|o| o.key != current.key)
            .filter(|_| status == Status::Ready && self.modes.device.is_some())
            .cloned();
        Place {
            status,
            current,
            exclusive,
            next,
        }
    }

    /// Brings the audio paths and the state up to date. The new state, if it is one.
    fn refresh(&mut self) -> Option<EqState> {
        self.pass_on_late_choice();
        let place = self.place();
        if place.exclusive && place.status == Status::Ready && self.playing == Playing::Nothing {
            self.start_from_jack(&place.current.key);
        }
        self.copy_late();
        // After the copy, which is named here.
        self.save_learned();
        if !self.is_changing(&place) || self.hold.as_ref() != Some(&place.current.key) {
            self.hold = None;
        }
        self.normal_fed.output = self.normal_output().key;
        for fed in std::iter::once(&mut self.normal_fed).chain(&mut self.exclusive_fed) {
            let bands = if self.modes.bit_perfect || fed.output == UNKNOWN {
                Vec::new()
            } else {
                self.store.bands_for(&fed.output)
            };
            let hold = !bands.is_empty() && self.hold.as_ref() == Some(&fed.output);
            let target = EqTarget { bands, hold };
            if target != fed.target {
                if let Some(slot) = fed.slot.upgrade() {
                    slot.set(target.clone());
                }
                fed.target = target;
            }
        }

        let mut state = self.view(place);
        state.rev = self.state.rev;
        if state == self.state {
            return None;
        }
        state.rev += 1;
        self.state = state.clone();
        Some(state)
    }

    /// Someone who never changed anything gets no file. Nothing here ends an undo.
    fn save_learned(&mut self) {
        let saved: Vec<String> = self.store.outputs().map(|(key, _)| key.into()).collect();
        if saved.is_empty() {
            return;
        }
        for key in saved {
            if let Some(name) = self.names.get(&key) {
                self.store.name_output(&key, name);
            } else if self.store.profile(&key).name.is_empty() {
                let mut exclusive = self.pcms.values().chain([&self.chosen]);
                if let Some(o) = exclusive.find(|o| o.key == key) {
                    self.store.name_output(&key, &o.name);
                }
            }
        }
        for (device, output) in &self.pcms {
            let mut output = output.clone();
            if let Some(name) = self.names.get(&output.key) {
                output.name = name.clone();
            }
            self.store.remember_pcm(device, output);
        }
        if let Some(sink) = &self.moved_to {
            self.store.set_moved_to(sink.clone());
        }
        for (sink, device) in &self.behind {
            self.store.remember_device_behind(sink, device.clone());
        }
        for (card, jack) in &self.jacks {
            self.store.remember_jack(card, jack.as_deref());
        }
    }

    fn bands_at(&self, place: &Place) -> Vec<Band> {
        if place.status == Status::Ready && place.current.key != UNKNOWN {
            self.store.bands_for(&place.current.key)
        } else {
            Vec::new()
        }
    }

    /// The equalizer changes what plays now.
    fn is_changing(&self, place: &Place) -> bool {
        matches!(self.playing, Playing::Normal | Playing::Exclusive)
            && is_active(&self.bands_at(place))
    }

    fn view(&self, place: Place) -> EqState {
        let bands = self.bands_at(&place);
        let changing = self.is_changing(&place);
        let key = &place.current.key;
        let is_port_of_current = |k: &str| k != key && device_part(k) == key;
        EqState {
            rev: 0,
            status: place.status,
            presets: self.store.presets(),
            changing,
            quieter_db: quieter_db(&bands),
            can_hold: changing,
            delay_ms: if place.exclusive { 500 } else { 200 },
            can_tell_outputs: place.exclusive || self.normal_output().key != DEFAULT_OUTPUT,
            shared_ports: place.exclusive
                && self.known_outputs().any(|(k, _)| is_port_of_current(k)),
            save_failed: self.store.save_failed(),
            file_problem: self.store.file_problem().cloned(),
            changed_despite_problem: self.store.changed_despite_problem(),
            undo: self.store.undo_steps(),
            next: place.next.as_ref().map(|o| self.view_output(o)),
            current: self.view_output(&place.current),
        }
    }

    fn view_output(&self, o: &OutputId) -> OutputView {
        if o.key == UNKNOWN {
            return OutputView {
                name: o.name.clone(),
                ..OutputView::default()
            };
        }
        let profile = self.store.profile(&o.key);
        let users = profile
            .preset
            .as_deref()
            .map(|id| self.store.outputs_using(id));
        let name = self.name_of(o);
        let mut also_used_on = users.unwrap_or_default();
        also_used_on.retain_mut(|other| {
            other.name = self.name_of(other);
            // A card borrows the name of its only jack: that would name this output itself.
            let is_same_device = device_part(&other.key) == device_part(&o.key);
            other.key != o.key
                && (other.key == DEFAULT_OUTPUT || !other.name.is_empty())
                && !(is_same_device && other.name == name)
        });
        OutputView {
            key: o.key.clone(),
            name,
            on: profile.on,
            taste: self.store.effective_taste(&o.key),
            taste_moved: profile.taste.is_some(),
            preset: profile.preset,
            also_used_on,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eq::filter::{taste_bands, Shape};
    use crate::eq::output::{read_output, Snapshot};
    use crate::eq::store::PresetKind;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::Path;
    use std::sync::{mpsc, OnceLock};
    use std::time::Duration;
    use tempfile::TempDir;

    const DAC: &str = "usb:1234:0001:DAC/0";
    const DAC2: &str = "usb:1234:0001:DAC2/0";
    const LAPTOP: &str = "pci:0000:00:1f.3/0";
    const SPEAKER: &str = "pci:0000:00:1f.3/0/[Out] Speaker";
    const HEADPHONES: &str = "pci:0000:00:1f.3/0/[Out] Headphones";
    const TV: &str = "pci:0000:01:00.1/3";
    const X: Taste = [3.0, 0.0, -1.5, 0.0, 2.0];
    const Y: Taste = [0.0, 4.0, 0.0, 0.5, 0.0];
    const FLAT: Taste = [0.0; 5];

    fn write(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn usb(root: &Path, card: u32, serial: &str) {
        let dir = root.join(format!("sys/class/sound/card{card}/device"));
        write(dir.join("idVendor"), "1234\n");
        write(dir.join("idProduct"), "0001\n");
        write(dir.join("serial"), &format!("{serial}\n"));
    }

    fn pci(root: &Path, card: u32, address: &str) {
        let device = root.join("sys/devices").join(address);
        fs::create_dir_all(&device).unwrap();
        let dir = root.join(format!("sys/class/sound/card{card}"));
        fs::create_dir_all(&dir).unwrap();
        symlink(device, dir.join("device")).unwrap();
    }

    /// A hub on a made-up machine: a laptop (card 0) with two DACs (4 and 5) and a TV (1).
    struct Rig {
        dir: TempDir,
        hub: Arc<Equalizer>,
        sent: Arc<Mutex<Vec<EqState>>>,
    }

    impl Rig {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            usb(dir.path(), 4, "DAC");
            usb(dir.path(), 5, "DAC2");
            pci(dir.path(), 0, "0000:00:1f.3");
            pci(dir.path(), 1, "0000:01:00.1");
            write(
                dir.path().join("proc/asound/cards"),
                " 0 [PCH            ]: HDA-Intel - HDA Intel PCH\n                      irq 1\n \
                 1 [HDMI           ]: HDA-Intel - HDA HDMI\n                      irq 2\n \
                 4 [Audio          ]: USB-Audio - First DAC\n                      usb 1\n \
                 5 [Audio_1        ]: USB-Audio - Second DAC\n                      usb 2\n",
            );
            Self::on(dir)
        }

        fn on(dir: TempDir) -> Self {
            let sent = Arc::new(Mutex::new(Vec::new()));
            let hub = Equalizer::new(
                EqStore::open(dir.path().join("equalizer.json")),
                dir.path().join("sys"),
                dir.path().join("proc"),
                Box::new({
                    let sent = Arc::clone(&sent);
                    move |s| sent.lock().unwrap().push(s)
                }),
            );
            Self { dir, hub, sent }
        }

        fn restart(self) -> Self {
            self.hub.flush();
            let Self { dir, hub, .. } = self;
            drop(hub);
            Self::on(dir)
        }

        fn file(&self) -> PathBuf {
            self.dir.path().join("equalizer.json")
        }

        fn sees(&self, key: &str, name: &str) {
            self.hub.output_seen(Some(reading(key, name)), true);
        }

        fn dots(&self, output: &str, t: Taste) {
            self.hub.edit(|s| s.set_taste(output, t));
        }

        fn opens(&self, device: &str, card: u32, pcm: u32) -> Arc<EqSlot> {
            let slot = EqSlot::new();
            self.hub.bind_exclusive(&slot, device, card, pcm);
            self.hub.set_playing(Playing::Exclusive);
            slot
        }

        /// The speaker plays, with X on it and Y on the first DAC.
        fn playing_normal() -> Self {
            let rig = Self::new();
            rig.sees(SPEAKER, "Laptop, Speaker");
            rig.dots(SPEAKER, X);
            rig.dots(DAC, Y);
            rig.hub.set_playing(Playing::Normal);
            rig
        }
    }

    fn reading(key: &str, name: &str) -> Reading {
        Reading {
            output: OutputId {
                key: key.into(),
                name: name.into(),
            },
            sink: "a_sink".into(),
            playing: true,
            moved_to: None,
            behind: false,
        }
    }

    const EASYEFFECTS: &str = "sink:easyeffects_sink";

    impl Rig {
        /// SONE feeds EasyEffects. What is behind it is only known while a song plays.
        fn sees_easyeffects(&self, device: Option<(&str, &str)>) {
            let (key, name) = device.unwrap_or((EASYEFFECTS, "Easy Effects Sink"));
            self.hub.output_seen(
                Some(Reading {
                    sink: "easyeffects_sink".into(),
                    behind: device.is_some(),
                    ..reading(key, name)
                }),
                true,
            );
        }
    }

    fn normal() -> Modes {
        Modes::default()
    }

    fn exclusive(device: &str) -> Modes {
        Modes {
            exclusive: true,
            bit_perfect: false,
            device: Some(device.into()),
        }
    }

    fn bit_perfect(device: &str) -> Modes {
        Modes {
            bit_perfect: true,
            ..exclusive(device)
        }
    }

    fn preset(id: &str, gain: f64) -> Preset {
        let bands = vec![Band {
            shape: Shape::Peak,
            freq: 1000.0,
            gain,
            q: 1.0,
        }];
        Preset {
            id: id.into(),
            kind: PresetKind::Headphones,
            name: id.into(),
            unnamed: None,
            version: None,
            credit: None,
            has_other_versions: None,
            based_on: None,
            original: bands.clone(),
            bands,
            taste: None,
            trial: false,
        }
    }

    fn bands(slot: &Arc<EqSlot>) -> Vec<Band> {
        slot.newest().1.bands
    }

    #[track_caller]
    fn plays(slot: &Arc<EqSlot>, t: Taste) {
        assert_eq!(bands(slot), taste_bands(&t));
    }

    #[test]
    fn exclusive_off_uses_the_normal_output_at_once() {
        let rig = Rig::playing_normal();
        rig.hub.set_modes(exclusive("hw:4,0"));
        rig.opens("hw:4,0", 4, 0);
        assert_eq!(rig.hub.state().current.key, DAC);

        rig.hub.set_modes(normal());
        let s = rig.hub.state();
        assert_eq!((s.current.key.as_str(), s.next), (SPEAKER, None));
        assert_eq!((s.status, s.delay_ms), (Status::Ready, 200));
        plays(&rig.hub.normal_slot(), X);
    }

    #[test]
    fn exclusive_on_waits_for_the_next_track() {
        let rig = Rig::playing_normal();
        let before = rig.hub.normal_slot().newest().0;
        rig.hub.set_modes(exclusive("hw:4,0"));

        let s = rig.hub.state();
        assert_eq!(s.current.key, SPEAKER);
        assert!(s.changing);
        let next = s.next.unwrap();
        assert_eq!((next.key.as_str(), next.taste), (DAC, Y));
        assert_eq!(next.name, "First DAC");
        assert_eq!(rig.hub.normal_slot().newest().0, before);

        let slot = rig.opens("hw:4,0", 4, 0);
        let s = rig.hub.state();
        assert_eq!((s.current.key.as_str(), s.next), (DAC, None));
        assert_eq!(s.delay_ms, 500);
        plays(&slot, Y);
    }

    #[test]
    fn exclusive_with_the_same_output_has_nothing_to_wait_for() {
        let rig = Rig::new();
        rig.sees(DAC, "My DAC");
        rig.hub.set_playing(Playing::Normal);
        rig.hub.set_modes(exclusive("hw:4,0"));
        assert_eq!(rig.hub.state().next, None);
    }

    #[test]
    fn exclusive_device_change_waits() {
        let rig = Rig::playing_normal();
        rig.dots(DAC2, X);
        rig.hub.set_modes(exclusive("hw:4,0"));
        let old = rig.opens("hw:4,0", 4, 0);
        let before = old.newest().0;

        rig.hub.set_modes(exclusive("hw:5,0"));
        let s = rig.hub.state();
        assert_eq!(s.current.key, DAC);
        assert_eq!(s.next.unwrap().key, DAC2);
        assert_eq!(old.newest().0, before);

        let new = rig.opens("hw:5,0", 5, 0);
        assert_eq!(rig.hub.state().current.key, DAC2);
        plays(&new, X);
        plays(&old, Y);
    }

    #[test]
    fn the_slot_is_set_before_binding_returns() {
        let rig = Rig::playing_normal();
        let slot = EqSlot::new();
        rig.hub.bind_exclusive(&slot, "hw:4,0", 4, 0);
        assert!(slot.is_active());
    }

    #[test]
    fn bit_perfect_on_silences_every_slot_at_once() {
        let rig = Rig::playing_normal();
        rig.hub.set_modes(exclusive("hw:4,0"));
        let slot = rig.opens("hw:4,0", 4, 0);
        assert!(slot.is_active() && rig.hub.normal_slot().is_active());

        rig.hub.set_modes(bit_perfect("hw:4,0"));
        assert!(!slot.is_active() && !rig.hub.normal_slot().is_active());
        let s = rig.hub.state();
        assert_eq!(s.status, Status::BitPerfect);
        assert_eq!((s.changing, s.can_hold, s.quieter_db), (false, false, 0.0));

        rig.dots(DAC, X);
        assert!(!slot.is_active());
    }

    #[test]
    fn bit_perfect_off_during_a_bit_perfect_song() {
        let rig = Rig::playing_normal();
        rig.hub.set_modes(bit_perfect("hw:4,0"));
        rig.hub.set_playing(Playing::BitPerfect);
        rig.hub.set_modes(exclusive("hw:4,0"));
        let s = rig.hub.state();
        assert_eq!((s.status, s.changing), (Status::AfterTrack, false));
        assert_eq!((s.current.key.as_str(), s.next), (DAC, None));

        let slot = rig.opens("hw:4,0", 4, 0);
        assert_eq!(rig.hub.state().status, Status::Ready);
        plays(&slot, Y);
    }

    #[test]
    fn leaving_exclusive_during_a_bit_perfect_song() {
        let rig = Rig::playing_normal();
        rig.hub.set_modes(bit_perfect("hw:4,0"));
        rig.hub.set_playing(Playing::BitPerfect);
        rig.hub.set_modes(normal());
        let s = rig.hub.state();
        assert_eq!((s.status, s.changing), (Status::Ready, false));
        assert_eq!(s.current.key, SPEAKER);
        // The song's new pipeline asks before it plays.
        assert!(rig.hub.normal_slot().is_active());
    }

    #[test]
    fn bit_perfect_off_before_one_started() {
        let rig = Rig::playing_normal();
        rig.hub.set_modes(exclusive("hw:4,0"));
        let slot = rig.opens("hw:4,0", 4, 0);
        rig.hub.set_modes(bit_perfect("hw:4,0"));
        rig.hub.set_modes(exclusive("hw:4,0"));
        let s = rig.hub.state();
        assert_eq!((s.status, s.changing), (Status::Ready, true));
        plays(&slot, Y);
        plays(&rig.hub.normal_slot(), X);
    }

    #[test]
    fn nothing_playing_follows_the_settings() {
        let rig = Rig::playing_normal();
        rig.hub.set_playing(Playing::Nothing);
        let s = rig.hub.state();
        assert_eq!(s.current.key, SPEAKER);
        assert_eq!((s.changing, s.can_hold), (false, false));

        rig.hub.set_modes(exclusive("hw:4,0"));
        let s = rig.hub.state();
        assert_eq!((s.current.key.as_str(), s.next), (DAC, None));
        rig.hub.set_modes(exclusive("hw:5,0"));
        assert_eq!(rig.hub.state().current.key, DAC2);
        rig.hub.set_modes(bit_perfect("hw:5,0"));
        assert_eq!(rig.hub.state().status, Status::BitPerfect);
        rig.hub.set_modes(normal());
        assert_eq!(rig.hub.state().current.key, SPEAKER);
    }

    #[test]
    fn output_change_switches_profile() {
        let rig = Rig::playing_normal();
        rig.dots(HEADPHONES, Y);
        rig.sees(HEADPHONES, "Laptop, Headphones");
        let s = rig.hub.state();
        assert_eq!((s.current.key.as_str(), s.current.taste), (HEADPHONES, Y));
        assert_eq!(s.current.name, "Laptop, Headphones");
        plays(&rig.hub.normal_slot(), Y);

        rig.sees(TV, "TV");
        let s = rig.hub.state();
        assert_eq!((s.current.on, s.current.preset), (true, None));
        assert!(!s.changing && !rig.hub.normal_slot().is_active());
    }

    #[test]
    fn what_is_not_a_change_keeps_the_output() {
        let rig = Rig::playing_normal();
        let before = rig.hub.state();
        rig.hub.output_seen(None, true);
        rig.sees("sink:auto_null", "Dummy Output");
        assert_eq!(rig.hub.state(), before);
    }

    #[test]
    fn output_change_ends_hold() {
        let rig = Rig::playing_normal();
        let slot = rig.hub.normal_slot();
        rig.hub.hold(SPEAKER, true);
        assert!(slot.newest().1.hold);
        plays(&slot, X);

        rig.sees(HEADPHONES, "Laptop, Headphones");
        assert!(!slot.newest().1.hold);
        rig.sees(SPEAKER, "Laptop, Speaker");
        assert!(!slot.newest().1.hold);
        plays(&slot, X);
    }

    #[test]
    fn hold_is_for_the_output_playing_now() {
        let rig = Rig::playing_normal();
        let slot = rig.hub.normal_slot();
        rig.hub.hold(DAC, true);
        assert!(!slot.newest().1.hold);
        rig.hub.hold(SPEAKER, true);
        rig.hub.hold(DAC, true);
        assert!(slot.newest().1.hold);
        rig.hub.hold(SPEAKER, false);
        assert!(!slot.newest().1.hold);

        rig.hub.edit(|s| s.set_on(SPEAKER, false));
        assert!(!rig.hub.state().can_hold);
        rig.hub.hold(SPEAKER, true);
        rig.hub.edit(|s| s.set_on(SPEAKER, true));
        assert!(!slot.newest().1.hold);
    }

    #[test]
    fn hold_ends_when_there_is_nothing_to_compare() {
        let rig = Rig::playing_normal();
        let slot = rig.hub.normal_slot();
        let stop = || rig.hub.set_playing(Playing::Nothing);
        let play = || rig.hub.set_playing(Playing::Normal);
        let switch = |on| rig.hub.edit(|s| s.set_on(SPEAKER, on));
        type Act<'a> = &'a dyn Fn();
        let there_and_back: [(Act, Act); 3] = [
            (&stop, &play),
            (&|| switch(false), &|| switch(true)),
            (&|| rig.dots(SPEAKER, [0.0; 5]), &|| rig.dots(SPEAKER, X)),
        ];
        for (i, (there, back)) in there_and_back.into_iter().enumerate() {
            rig.hub.hold(SPEAKER, true);
            assert!(slot.newest().1.hold, "{i}");
            there();
            assert!(!slot.newest().1.hold, "{i}");
            back();
            assert!(rig.hub.state().can_hold, "{i}");
            assert!(!slot.newest().1.hold, "{i}");
        }

        // Moving a dot isn't an end.
        rig.hub.hold(SPEAKER, true);
        rig.dots(SPEAKER, Y);
        assert!(slot.newest().1.hold);
    }

    #[test]
    fn a_change_for_another_output_leaves_this_one_alone() {
        let rig = Rig::playing_normal();
        let before = rig.hub.normal_slot().newest().0;
        rig.dots(DAC, X);
        rig.dots(TV, X);
        assert_eq!(rig.hub.normal_slot().newest().0, before);
        rig.dots(SPEAKER, Y);
        assert_eq!(rig.hub.normal_slot().newest().0, before + 1);
    }

    #[test]
    fn a_reading_while_exclusive_does_not_change_the_current_output() {
        let rig = Rig::playing_normal();
        rig.dots(HEADPHONES, Y);
        rig.hub.set_modes(exclusive("hw:4,0"));
        rig.opens("hw:4,0", 4, 0);
        let before = rig.hub.state();
        rig.sees(HEADPHONES, "Laptop, Headphones");
        assert_eq!(rig.hub.state(), before);

        rig.hub.set_modes(normal());
        assert_eq!(rig.hub.state().current.key, HEADPHONES);
        plays(&rig.hub.normal_slot(), Y);
    }

    #[test]
    fn without_pactl() {
        let rig = Rig::new();
        rig.hub.output_seen(None, false);
        let s = rig.hub.state();
        assert_eq!(s.current.key, "default");
        // The interface has a translated name for it.
        assert_eq!(s.current.name, "");
        assert!(!s.can_tell_outputs);

        rig.dots("default", X);
        plays(&rig.hub.normal_slot(), X);

        // Exclusive outputs don't need it.
        rig.hub.set_modes(exclusive("hw:4,0"));
        assert!(rig.hub.state().can_tell_outputs);
    }

    #[test]
    fn before_the_first_reading_nothing_can_be_changed() {
        let rig = Rig::new();
        let s = rig.hub.state();
        assert_eq!((s.current.key.as_str(), s.current.on), ("", false));
        assert!(s.can_tell_outputs);
        rig.dots("", X);
        rig.hub.set_playing(Playing::Normal);
        assert!(!rig.hub.normal_slot().is_active() && !rig.hub.state().changing);
    }

    #[test]
    fn the_wrong_pcm_guess_is_corrected_on_bind() {
        let rig = Rig::new();
        rig.dots(TV, X);
        // Without labels in /proc, the guess for this device is PCM 0.
        rig.hub.set_modes(exclusive("hdmi:1"));
        assert_eq!(rig.hub.state().current.key, "pci:0000:01:00.1/0");
        let slot = rig.opens("hdmi:1", 1, 3);
        assert_eq!(rig.hub.state().current.key, TV);
        plays(&slot, X);
        rig.hub.set_playing(Playing::Nothing);
        assert_eq!(rig.hub.state().current.key, TV);

        let rig = rig.restart();
        rig.hub.set_modes(exclusive("hdmi:1"));
        assert_eq!(rig.hub.state().current.key, TV);
    }

    #[test]
    fn another_card_with_the_same_number_is_not_the_remembered_one() {
        let rig = Rig::new();
        rig.dots(DAC, X);
        rig.hub.set_modes(exclusive("hw:4,0"));
        rig.opens("hw:4,0", 4, 0);

        let rig = rig.restart();
        usb(rig.dir.path(), 4, "DAC2");
        rig.hub.set_modes(exclusive("hw:4,0"));
        assert_eq!(rig.hub.state().current.key, DAC2);
    }

    #[test]
    fn an_exclusive_device_plugged_in_later_is_found() {
        let rig = Rig::new();
        rig.hub.set_modes(exclusive("hw:7,0"));
        let s = rig.hub.state();
        assert_eq!(
            (s.current.key.as_str(), s.current.name.as_str()),
            ("", "hw:7,0")
        );
        usb(rig.dir.path(), 7, "NEW");
        rig.hub.output_seen(None, true);
        assert_eq!(rig.hub.state().current.key, "usb:1234:0001:NEW/0");
    }

    #[test]
    fn a_card_that_cannot_be_identified_gets_nothing() {
        let rig = Rig::playing_normal();
        rig.hub.edit(|s| {
            s.set_taste("default", X);
            s.name_output("default", "A name");
        });
        rig.hub.set_modes(exclusive("hw:9,0"));
        let slot = rig.opens("hw:9,0", 9, 0);
        assert!(!slot.is_active());
        let s = rig.hub.state();
        assert_eq!((s.current.key.as_str(), s.current.on), ("", false));
        assert_eq!((s.changing, s.next), (false, None));
        assert_eq!(rig.hub.edit(|s| s.pcm_of("hw:9,0")), None);

        // Unplugged right after it was opened: nothing else is coming.
        rig.hub.set_modes(exclusive("hw:4,0"));
        rig.opens("hw:4,0", 9, 0);
        let s = rig.hub.state();
        assert_eq!((s.current.key.as_str(), s.next), ("", None));
    }

    #[test]
    fn a_renamed_port_finds_its_old_profile() {
        let rig = Rig::new();
        rig.dots("pci:0000:00:1f.3/0/analog-output-headphones", X);
        rig.sees(HEADPHONES, "Laptop, Headphones");
        plays(&rig.hub.normal_slot(), X);
        rig.dots(&rig.hub.state().current.key, Y);
        assert_eq!(rig.hub.edit(|s| s.outputs().count()), 1);
    }

    #[test]
    fn a_sound_chosen_before_the_first_song_goes_to_the_device() {
        let rig = Rig::new();
        rig.sees_easyeffects(None);
        rig.dots(EASYEFFECTS, X);
        rig.hub
            .edit(|s| s.add_and_use(EASYEFFECTS, preset("p", 3.0)))
            .unwrap();
        let chosen = bands(&rig.hub.normal_slot());
        rig.hub.set_playing(Playing::Normal);
        rig.sees_easyeffects(None);
        rig.sees_easyeffects(Some((SPEAKER, "Laptop, Speaker")));
        let s = rig.hub.state().current;
        assert_eq!((&*s.key, &*s.name), (SPEAKER, "Laptop, Speaker"));
        assert_eq!((s.preset.as_deref(), s.taste), (Some("p"), X));
        assert_eq!(s.also_used_on, []);
        assert_eq!(bands(&rig.hub.normal_slot()), chosen);

        // It was meant for that device only.
        rig.sees_easyeffects(Some((HEADPHONES, "Laptop, Headphones")));
        assert_eq!(rig.hub.state().current.preset, None);
    }

    #[test]
    fn a_preset_still_loading_when_the_song_starts_goes_to_the_device() {
        let rig = Rig::new();
        rig.sees_easyeffects(None);
        let ticket = rig.hub.edit(|s| s.begin_pick(EASYEFFECTS));
        rig.hub.set_playing(Playing::Normal);
        rig.sees_easyeffects(Some((SPEAKER, "Laptop, Speaker")));
        let picked = rig
            .hub
            .edit(|s| s.finish_pick(ticket, Ok(preset("p", 3.0))));
        assert!(picked.unwrap());
        assert_eq!(rig.hub.state().current.preset.as_deref(), Some("p"));
    }

    #[test]
    fn a_device_with_its_own_sound_keeps_it() {
        let rig = Rig::new();
        rig.dots(SPEAKER, Y);
        rig.sees_easyeffects(None);
        rig.dots(EASYEFFECTS, X);
        rig.hub.set_playing(Playing::Normal);
        rig.sees_easyeffects(Some((SPEAKER, "Laptop, Speaker")));
        assert_eq!(rig.hub.state().current.taste, Y);
        assert_eq!(rig.hub.edit(|s| s.profile(EASYEFFECTS).taste), Some(X));
    }

    #[test]
    fn a_preset_picked_from_a_list_opened_before_the_song_goes_to_the_device() {
        let rig = Rig::new();
        rig.sees_easyeffects(None);
        rig.hub.set_playing(Playing::Normal);
        rig.sees_easyeffects(Some((SPEAKER, "Laptop, Speaker")));
        let ticket = rig.hub.edit(|s| s.begin_pick(EASYEFFECTS));
        let picked = Ok(preset("p", 3.0));
        rig.hub.edit(|s| s.finish_pick(ticket, picked)).unwrap();
        assert_eq!(rig.hub.state().current.preset.as_deref(), Some("p"));
        assert_eq!(bands(&rig.hub.normal_slot()), preset("p", 3.0).bands);

        // The next one finds a device with its own sound.
        rig.hub
            .edit(|s| s.add_and_use(EASYEFFECTS, preset("q", 6.0)))
            .unwrap();
        rig.sees_easyeffects(Some((SPEAKER, "Laptop, Speaker")));
        assert_eq!(rig.hub.state().current.preset.as_deref(), Some("p"));
    }

    /// Only what was just chosen is for the device.
    #[test]
    fn what_stayed_with_easyeffects_does_not_come_back() {
        let rig = Rig::new();
        rig.dots(SPEAKER, Y);
        rig.sees_easyeffects(None);
        rig.dots(EASYEFFECTS, X);
        rig.hub.set_playing(Playing::Normal);
        rig.sees_easyeffects(Some((SPEAKER, "Laptop, Speaker")));
        rig.dots(SPEAKER, [0.0; 5]);
        rig.sees_easyeffects(Some((SPEAKER, "Laptop, Speaker")));
        assert_eq!(rig.hub.state().current.taste, [0.0; 5]);
        rig.sees_easyeffects(Some((HEADPHONES, "Laptop, Headphones")));
        rig.sees_easyeffects(Some((HEADPHONES, "Laptop, Headphones")));
        assert_eq!(rig.hub.state().current.taste, [0.0; 5]);

        // Nor is it for a device SONE plays into itself.
        rig.sees(TV, "TV");
        rig.dots(EASYEFFECTS, Y);
        assert_eq!(rig.hub.state().current.taste, [0.0; 5]);
    }

    /// SONE feeds a combined sink with these of the two DACs.
    fn sees_combined(rig: &Rig, dacs: &[u32]) {
        let sink = |i: u32| {
            format!(
                "Sink #{i}\n\tName: dac{i}\n\tProperties:\n\t\tdevice.api = \"alsa\"\n\
                 \t\talsa.card = \"{i}\"\n\t\talsa.device = \"0\"\n\n"
            )
        };
        let stream = |i: &u32| {
            format!(
                "Sink Input #5{i}\n\tSink: {i}\n\tProperties:\n\
                 \t\tnode.link-group = \"combine-1-2\"\n\n"
            )
        };
        let combined = "Sink #3\n\tName: combined\n\tDescription: Combined\n\
                        \tProperties:\n\t\tnode.link-group = \"combine-1-2\"\n";
        let s = Snapshot {
            info: "Server Name: PulseAudio\nDefault Sink: combined\n".into(),
            sinks: format!("{}{}{combined}", sink(4), sink(5)),
            cards: String::new(),
            inputs: dacs.iter().map(stream).collect(),
        };
        let r = read_output(&s, rig.hub.sys(), None, None, false);
        rig.hub.output_seen(Some(r.unwrap()), true);
    }

    #[test]
    fn a_combined_sink_keeps_its_sound_when_one_device_was_away() {
        const COMBINED: &str = "sink:combined";
        for dac in [Some(Y), None] {
            let rig = Rig::new();
            if let Some(taste) = dac {
                rig.dots(DAC, taste);
            }
            sees_combined(&rig, &[4, 5]);
            rig.dots(COMBINED, X);
            sees_combined(&rig, &[4]);
            let s = rig.hub.state().current;
            assert_eq!((&*s.key, s.taste), (DAC, dac.unwrap_or_default()));

            let rig = rig.restart();
            sees_combined(&rig, &[4, 5]);
            let s = rig.hub.state().current;
            assert_eq!((&*s.key, s.taste), (COMBINED, X));
        }
    }

    #[test]
    fn the_device_behind_easyeffects_is_remembered() {
        let rig = Rig::new();
        rig.hub.set_playing(Playing::Normal);
        rig.sees_easyeffects(Some((SPEAKER, "Laptop, Speaker")));
        rig.dots(SPEAKER, X);
        rig.dots(HEADPHONES, Y);

        let rig = rig.restart();
        rig.sees_easyeffects(None);
        let s = rig.hub.state().current;
        assert_eq!((&*s.key, &*s.name), (SPEAKER, "Laptop, Speaker"));
        plays(&rig.hub.normal_slot(), X);

        // It plays somewhere else now.
        rig.hub.set_playing(Playing::Normal);
        rig.sees_easyeffects(None);
        rig.sees_easyeffects(Some((HEADPHONES, "Laptop, Headphones")));
        assert_eq!(rig.hub.state().current.key, HEADPHONES);
        plays(&rig.hub.normal_slot(), Y);
        assert_eq!(rig.hub.edit(|s| s.profile(SPEAKER).taste), Some(X));

        let rig = rig.restart();
        rig.sees_easyeffects(None);
        assert_eq!(rig.hub.state().current.key, HEADPHONES);
    }

    #[test]
    fn exclusive_uses_the_name_people_know() {
        let rig = Rig::new();
        rig.sees(DAC, "My DAC");
        rig.hub.set_modes(exclusive("hw:4,0"));
        assert_eq!(rig.hub.state().current.name, "My DAC");
        rig.dots(DAC, X);

        let rig = rig.restart();
        rig.hub.set_modes(exclusive("hw:4,0"));
        rig.opens("hw:4,0", 4, 0);
        assert_eq!(rig.hub.state().current.name, "My DAC");
        assert_eq!(rig.hub.edit(|s| s.profile(DAC).name), "My DAC");
    }

    #[test]
    fn an_exclusive_card_with_ports() {
        let one = Rig::new();
        one.sees(HEADPHONES, "Laptop, Headphones");
        one.dots(HEADPHONES, X);
        one.hub.set_modes(exclusive("hw:0,0"));
        let s = one.hub.state();
        assert_eq!((s.current.key.as_str(), s.shared_ports), (LAPTOP, true));
        assert_eq!(s.current.name, "Laptop, Headphones");
        // Nothing was ever set for the card, so it starts with the headphones' sound.
        plays(&one.opens("hw:0,0", 0, 0), X);

        let both = Rig::new();
        both.sees(HEADPHONES, "Laptop, Headphones");
        both.sees(SPEAKER, "Laptop, Speaker");
        assert!(!both.hub.state().shared_ports);
        both.hub.set_modes(exclusive("hw:0,0"));
        assert_eq!(both.hub.state().current.name, "HDA Intel PCH");
        both.hub.set_modes(exclusive("hw:4,0"));
        assert!(!both.hub.state().shared_ports);
    }

    fn sound(rig: &Rig, output: &str) -> (bool, Option<String>, Option<Taste>) {
        let p = rig.hub.edit(|s| s.profile(output));
        (p.on, p.preset, p.taste)
    }

    #[test]
    fn a_card_starts_exclusive_mode_with_the_sound_of_the_jack_that_played() {
        let rig = Rig::new();
        rig.sees(HEADPHONES, "Laptop, Headphones");
        rig.hub
            .edit(|s| s.add_and_use(HEADPHONES, preset("hd650", 3.0)).unwrap());
        rig.dots(HEADPHONES, X);
        rig.dots(SPEAKER, Y);
        rig.hub.set_playing(Playing::Normal);

        // The song still plays on the jack, so nothing is copied yet.
        rig.hub.set_modes(exclusive("hw:0,0"));
        assert_eq!(rig.hub.state().current.key, HEADPHONES);
        assert_eq!(sound(&rig, LAPTOP), (true, None, None));
        rig.dots(HEADPHONES, Y);

        // The next song opens the card: it has the jack's sound before the first sample.
        let slot = EqSlot::new();
        rig.hub.bind_exclusive(&slot, "hw:0,0", 0, 0);
        assert_eq!(bands(&slot), rig.hub.edit(|s| s.bands_for(HEADPHONES)));
        assert!(slot.is_active());
        rig.hub.set_playing(Playing::Exclusive);
        assert_eq!(sound(&rig, LAPTOP), sound(&rig, HEADPHONES));
        assert_eq!(rig.hub.state().current.preset.as_deref(), Some("hd650"));
        assert_eq!(rig.hub.edit(|s| s.profile(LAPTOP).name), "HDA Intel PCH");

        // From here on each keeps its own.
        rig.dots(LAPTOP, X);
        assert_eq!(rig.hub.edit(|s| s.profile(HEADPHONES).taste), Some(Y));
        rig.dots(HEADPHONES, FLAT);
        rig.hub.set_modes(normal());
        rig.hub.set_modes(exclusive("hw:0,0"));
        assert_eq!(rig.hub.edit(|s| s.profile(LAPTOP).taste), Some(X));
    }

    #[test]
    fn a_card_shows_the_jacks_sound_as_soon_as_exclusive_mode_is_on_with_nothing_playing() {
        let rig = Rig::new();
        rig.sees(HEADPHONES, "Laptop, Headphones");
        rig.dots(HEADPHONES, X);
        rig.hub.edit(|s| s.set_on(HEADPHONES, false));
        rig.hub.set_modes(exclusive("hw:0,0"));
        let s = rig.hub.state();
        assert_eq!((s.current.key.as_str(), s.current.on), (LAPTOP, false));
        assert_eq!(s.current.taste, X);

        // Also after a restart, before any jack has been seen again.
        let rig = Rig::new();
        rig.sees(SPEAKER, "Laptop, Speaker");
        rig.sees(HEADPHONES, "Laptop, Headphones");
        rig.dots(HEADPHONES, X);
        rig.dots(SPEAKER, Y);
        let rig = rig.restart();
        rig.sees(TV, "TV");
        rig.hub.set_modes(exclusive("hw:0,0"));
        assert_eq!(rig.hub.state().current.taste, X);
    }

    #[test]
    fn a_song_never_changes_its_sound_because_a_jack_was_seen() {
        let rig = Rig::new();
        rig.dots(SPEAKER, X);
        rig.sees(HEADPHONES, "Laptop, Headphones");
        rig.hub.set_modes(exclusive("hw:0,0"));
        let slot = rig.opens("hw:0,0", 0, 0);
        assert!(!slot.is_active());
        rig.sees(TV, "TV");
        rig.sees(SPEAKER, "Laptop, Speaker");
        rig.hub.edit(|s| s.set_default_names(Default::default()));
        assert!(!slot.is_active());
        assert_eq!(sound(&rig, LAPTOP), (true, None, None));

        // With nothing playing, the card takes the sound of the jack seen last.
        rig.hub.set_playing(Playing::Nothing);
        assert_eq!(rig.hub.state().current.taste, X);
    }

    #[test]
    fn bit_perfect_copies_nothing() {
        let rig = Rig::new();
        rig.sees(HEADPHONES, "Laptop, Headphones");
        rig.dots(HEADPHONES, X);
        rig.hub.set_modes(bit_perfect("hw:0,0"));
        rig.hub.set_modes(normal());
        assert_eq!(sound(&rig, LAPTOP), (true, None, None));

        // What the jack has by the time the card is used counts.
        rig.dots(HEADPHONES, Y);
        rig.hub.set_modes(exclusive("hw:0,0"));
        plays(&rig.opens("hw:0,0", 0, 0), Y);
    }

    #[test]
    fn a_jack_that_waits_for_its_preset_is_not_copied_yet() {
        let rig = Rig::new();
        rig.sees(HEADPHONES, "Laptop, Headphones");
        rig.dots(HEADPHONES, X);
        let ticket = rig.hub.edit(|s| s.begin_pick(HEADPHONES));
        rig.hub.set_modes(exclusive("hw:0,0"));
        assert_eq!(sound(&rig, LAPTOP), (true, None, None));
        rig.hub
            .edit(|s| s.finish_pick(ticket, Ok(preset("hd650", 3.0))).unwrap());
        assert_eq!(rig.hub.state().current.preset.as_deref(), Some("hd650"));
    }

    #[test]
    fn a_card_opened_while_its_jack_waits_gets_the_preset_when_it_comes() {
        let rig = Rig::new();
        rig.sees(HEADPHONES, "Laptop, Headphones");
        rig.dots(HEADPHONES, X);
        rig.dots(SPEAKER, Y);
        let ticket = rig.hub.edit(|s| s.begin_pick(HEADPHONES));
        rig.hub.set_modes(exclusive("hw:0,0"));
        rig.hub.set_playing(Playing::Normal);
        let slot = rig.opens("hw:0,0", 0, 0);
        assert!(!slot.is_active());

        // Another jack seen meanwhile changes nothing.
        rig.sees(SPEAKER, "Laptop, Speaker");
        rig.hub
            .edit(|s| s.finish_pick(ticket, Ok(preset("hd650", 3.0))).unwrap());
        assert_eq!(bands(&slot), rig.hub.edit(|s| s.bands_for(HEADPHONES)));
        assert_eq!(rig.hub.state().current.preset.as_deref(), Some("hd650"));

        // Once, not for every later change of the jack.
        rig.hub.edit(|s| s.use_preset(LAPTOP, None).unwrap());
        rig.dots(HEADPHONES, Y);
        assert_eq!(rig.hub.state().current.preset, None);
    }

    #[test]
    fn a_card_that_played_itself_has_no_jack_to_start_from() {
        let rig = Rig::new();
        rig.sees(HEADPHONES, "Laptop, Headphones");
        rig.dots(HEADPHONES, X);
        rig.sees(LAPTOP, "Laptop, Pro");
        rig.hub.set_modes(exclusive("hw:0,0"));
        assert_eq!(sound(&rig, LAPTOP), (true, None, None));

        let rig = rig.restart();
        rig.hub.set_modes(exclusive("hw:0,0"));
        assert_eq!(sound(&rig, LAPTOP), (true, None, None));
    }

    #[test]
    fn a_fresh_copy_is_listed_where_its_preset_is_also_used() {
        let rig = Rig::new();
        rig.sees(SPEAKER, "Laptop, Speaker");
        rig.sees(HEADPHONES, "Laptop, Headphones");
        rig.hub
            .edit(|s| s.add_and_use(HEADPHONES, preset("hd650", 3.0)).unwrap());
        rig.hub.set_modes(exclusive("hw:0,0"));
        rig.hub.set_modes(normal());
        let used: Vec<_> = rig.hub.state().current.also_used_on;
        assert_eq!(used.len(), 1);
        assert_eq!(
            (used[0].key.as_str(), used[0].name.as_str()),
            (LAPTOP, "HDA Intel PCH")
        );
    }

    #[test]
    fn a_card_and_its_jack_are_not_listed_under_one_name() {
        let rig = Rig::new();
        rig.sees(HEADPHONES, "Laptop, Headphones");
        rig.hub
            .edit(|s| s.add_and_use(HEADPHONES, preset("hd650", 3.0)).unwrap());
        rig.dots(DAC, X);
        rig.hub.edit(|s| s.use_preset(DAC, Some("hd650")).unwrap());
        rig.sees(DAC, "My DAC");
        rig.sees(HEADPHONES, "Laptop, Headphones");
        rig.hub.set_modes(exclusive("hw:0,0"));
        let card = rig.hub.state().current;
        assert_eq!(
            (card.key.as_str(), card.name.as_str()),
            (LAPTOP, "Laptop, Headphones")
        );
        let names = |o: &OutputView| -> Vec<String> {
            o.also_used_on.iter().map(|o| o.name.clone()).collect()
        };
        assert_eq!(names(&card), ["My DAC"]);
        rig.hub.set_modes(normal());
        assert_eq!(names(&rig.hub.state().current), ["My DAC"]);
    }

    #[test]
    fn a_card_that_was_ever_set_keeps_what_it_has() {
        let rig = Rig::new();
        rig.sees(HEADPHONES, "Laptop, Headphones");
        rig.dots(HEADPHONES, X);
        rig.dots(LAPTOP, Y);
        rig.hub.set_modes(exclusive("hw:0,0"));
        plays(&rig.opens("hw:0,0", 0, 0), Y);

        // Flat on purpose is also a sound of its own.
        rig.dots(LAPTOP, FLAT);
        rig.hub.set_modes(normal());
        rig.hub.set_modes(exclusive("hw:0,0"));
        assert!(!rig.opens("hw:0,0", 0, 0).is_active());
        assert_eq!(rig.hub.state().current.taste, FLAT);
    }

    #[test]
    fn a_card_takes_no_sound_from_a_jack_nobody_can_be_sure_of() {
        // The jack that played has none: the other jack's isn't meant for it.
        let rig = Rig::new();
        rig.dots(SPEAKER, X);
        rig.sees(HEADPHONES, "Laptop, Headphones");
        rig.hub.set_modes(exclusive("hw:0,0"));
        assert!(!rig.opens("hw:0,0", 0, 0).is_active());
        assert_eq!(sound(&rig, LAPTOP), (true, None, None));

        // No jack of the card was ever seen playing: its only one with a sound is a guess.
        let rig = Rig::new();
        rig.dots(SPEAKER, X);
        rig.sees(TV, "TV");
        rig.hub.set_modes(exclusive("hw:0,0"));
        assert_eq!(sound(&rig, LAPTOP), (true, None, None));
        assert!(!rig.opens("hw:0,0", 0, 0).is_active());

        // Another device's jack is never used.
        let rig = Rig::new();
        rig.sees(HEADPHONES, "Laptop, Headphones");
        rig.dots(HEADPHONES, X);
        rig.hub.set_modes(exclusive("hw:4,0"));
        assert!(!rig.opens("hw:4,0", 4, 0).is_active());
        assert_eq!(sound(&rig, DAC), (true, None, None));
    }

    #[test]
    fn a_jack_without_a_sound_leaves_no_file() {
        let rig = Rig::new();
        rig.sees(HEADPHONES, "Laptop, Headphones");
        rig.hub.set_modes(exclusive("hw:0,0"));
        rig.opens("hw:0,0", 0, 0);
        rig.hub.set_playing(Playing::Nothing);
        rig.hub.flush();
        assert!(!rig.file().exists());
    }

    #[test]
    fn starting_with_the_jacks_sound_ends_no_undo() {
        let rig = Rig::new();
        rig.sees(HEADPHONES, "Laptop, Headphones");
        rig.dots(HEADPHONES, X);
        let undo = rig.hub.edit(|s| s.reset_taste(HEADPHONES));
        rig.hub.edit(|s| s.set_on(HEADPHONES, false));
        rig.hub.set_modes(exclusive("hw:0,0"));
        rig.opens("hw:0,0", 0, 0);
        assert!(!rig.hub.state().current.on);
        assert!(rig.hub.edit(|s| s.undo(undo)));
        assert_eq!(rig.hub.edit(|s| s.profile(HEADPHONES).taste), Some(X));
    }

    /// Which port plays isn't known, so its name is only right as long as there is one.
    #[test]
    fn the_name_of_a_port_is_only_borrowed() {
        const CARD: &str = "HDA Intel PCH";
        let rig = Rig::new();
        rig.sees(HEADPHONES, "Laptop, Headphones");
        rig.hub.set_modes(exclusive("hw:0,0"));
        rig.opens("hw:0,0", 0, 0);
        rig.dots(LAPTOP, X);
        assert_eq!(rig.hub.state().current.name, "Laptop, Headphones");
        assert_eq!(rig.hub.edit(|s| s.profile(LAPTOP).name), CARD);
        assert_eq!(rig.hub.edit(|s| s.pcm_of("hw:0,0")).unwrap().name, CARD);

        rig.sees(SPEAKER, "Laptop, Speaker");
        assert_eq!(rig.hub.state().current.name, CARD);
        assert_eq!(rig.hub.edit(|s| s.profile(LAPTOP).name), CARD);
    }

    /// Nobody chose a sound for this DAC, so only its device id leads to the name.
    #[test]
    fn a_device_without_a_profile_keeps_its_name() {
        let rig = Rig::new();
        rig.sees(DAC, "My DAC");
        rig.dots(TV, X);
        rig.hub.set_modes(exclusive("hw:4,0"));
        rig.opens("hw:4,0", 4, 0);

        let rig = rig.restart();
        rig.hub.set_modes(exclusive("hw:4,0"));
        rig.opens("hw:4,0", 4, 0);
        assert_eq!(rig.hub.state().current.name, "My DAC");
    }

    #[test]
    fn also_used_on_leaves_out_only_this_output() {
        let rig = Rig::new();
        rig.sees(DAC2, "Same name");
        rig.sees(TV, "TV");
        rig.sees(DAC, "Same name");
        rig.hub.edit(|s| {
            for output in [DAC, DAC2, TV, "default", "usb:never:seen/0"] {
                s.add_and_use(output, preset("p", 3.0)).unwrap();
            }
        });
        let others = rig.hub.state().current.also_used_on;
        let others: Vec<_> = others.iter().map(|o| (&*o.key, &*o.name)).collect();
        // Without `pactl` there is no name, which the interface knows by the key.
        assert_eq!(others, [("default", ""), (TV, "TV"), (DAC2, "Same name")]);
    }

    #[test]
    fn a_preset_change_reaches_every_output_using_it() {
        let rig = Rig::playing_normal();
        rig.dots(SPEAKER, [0.0; 5]);
        rig.dots(DAC, [0.0; 5]);
        rig.hub.set_modes(exclusive("hw:4,0"));
        let slot = rig.opens("hw:4,0", 4, 0);
        rig.hub.edit(|s| {
            s.add_and_use(SPEAKER, preset("p", 3.0)).unwrap();
            s.add_and_use(DAC, preset("p", 3.0)).unwrap();
        });
        let louder = preset("p", 6.0).bands;
        rig.hub.edit(|s| s.edit_bands(DAC, louder.clone())).unwrap();
        assert_eq!(bands(&slot), louder);
        assert_eq!(bands(&rig.hub.normal_slot()), louder);

        let undo = rig.hub.edit(|s| s.remove("p")).unwrap();
        assert!(!slot.is_active() && !rig.hub.normal_slot().is_active());
        assert!(rig.hub.edit(|s| s.undo(undo)));
        assert_eq!(bands(&slot), louder);
        assert_eq!(bands(&rig.hub.normal_slot()), louder);
    }

    #[test]
    fn a_trial_stays_while_it_is_used() {
        let rig = Rig::playing_normal();
        let tried = Preset {
            trial: true,
            ..preset("t", 3.0)
        };
        rig.hub.edit(|s| s.add_and_use(SPEAKER, tried)).unwrap();
        rig.hub.edit(|s| s.end_trial());
        assert_eq!(rig.hub.state().presets.len(), 1);
        assert_eq!(bands(&rig.hub.normal_slot())[..1], preset("t", 3.0).bands);
    }

    #[test]
    fn the_hub_never_ends_an_undo() {
        let rig = Rig::playing_normal();
        let undo = rig.hub.edit(|s| s.reset_taste(SPEAKER));
        rig.sees(HEADPHONES, "Laptop, Headphones");
        rig.sees(SPEAKER, "Another name");
        rig.hub.set_modes(exclusive("hw:4,0"));
        rig.opens("hw:4,0", 4, 0);
        rig.hub.hold(DAC, true);
        rig.hub.set_playing(Playing::Nothing);
        assert!(rig.hub.edit(|s| s.undo(undo)));
        plays(&rig.hub.normal_slot(), X);
        assert_eq!(rig.hub.edit(|s| s.profile(SPEAKER).name), "Another name");
    }

    #[test]
    fn the_shortcut_never_ends_an_undo() {
        let rig = Rig::playing_normal();
        let own = rig.hub.edit(|s| s.save_own(SPEAKER, "Mine"));
        rig.dots(SPEAKER, X);
        let removed = rig.hub.edit(|s| s.remove(&own)).unwrap();
        let reset = rig.hub.edit(|s| s.reset_taste(SPEAKER));
        for presses in 1..=2 {
            rig.hub.toggle();
            let undo = rig.hub.state().undo;
            assert_eq!(
                serde_json::to_value(undo).unwrap()["works"],
                serde_json::json!([removed, reset]),
                "{presses}"
            );
        }
        rig.hub.toggle();
        let on = rig.hub.state().current.on;
        assert!(rig.hub.edit(|s| s.undo(reset)));
        assert!(rig.hub.edit(|s| s.undo(removed)));
        let state = rig.hub.state();
        assert_eq!(state.current.on, on, "undoing switches nothing");
        assert_eq!(state.current.preset, Some(own));
    }

    #[test]
    fn a_panic_in_an_edit_is_survived() {
        let rig = Rig::playing_normal();
        let hub = Arc::clone(&rig.hub);
        let panicked = std::thread::spawn(move || {
            hub.edit(|s| {
                s.set_taste(SPEAKER, Y);
                panic!("expected by the test");
            })
        });
        assert!(panicked.join().is_err());
        assert_eq!(rig.hub.state().current.taste, Y);
        plays(&rig.hub.normal_slot(), Y);
        rig.dots(SPEAKER, X);
        plays(&rig.hub.normal_slot(), X);
    }

    #[test]
    fn people_who_never_use_it_get_no_file() {
        let rig = Rig::new();
        rig.hub.output_seen(
            Some(Reading {
                moved_to: Some("a_sink".into()),
                ..reading(SPEAKER, "Laptop, Speaker")
            }),
            true,
        );
        rig.hub.set_modes(exclusive("hw:4,0"));
        rig.opens("hw:4,0", 4, 0);
        rig.hub.set_playing(Playing::Nothing);
        rig.hub.flush();
        assert!(!rig.file().exists());

        // What was learned is saved along with the first change.
        rig.dots(DAC, X);
        rig.hub.flush();
        let store = EqStore::open(rig.file());
        assert_eq!(store.moved_to().as_deref(), Some("a_sink"));
        assert_eq!(store.pcm_of("hw:4,0").unwrap().key, DAC);
        let saved: Vec<_> = store.outputs().collect();
        assert_eq!(saved, [(DAC, "First DAC")]);
    }

    #[test]
    fn an_unreadable_file_still_gives_a_working_equalizer() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("equalizer.json")).unwrap();
        let rig = Rig::on(dir);
        rig.sees(SPEAKER, "Laptop, Speaker");
        rig.dots(SPEAKER, X);
        plays(&rig.hub.normal_slot(), X);
        rig.hub.flush();
    }

    #[test]
    fn the_interface_hears_what_was_wrong_with_the_file() {
        for (text, kind) in [(r#"{"version":2}"#, "newer"), ("garbage", "setAside")] {
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join("equalizer.json"), text).unwrap();
            let rig = Rig::on(dir);
            rig.sees(SPEAKER, "Laptop, Speaker");
            rig.hub.set_playing(Playing::Normal);
            rig.hub.hold(SPEAKER, true);
            let json = |rig: &Rig| serde_json::to_value(rig.hub.state()).unwrap();
            let state = json(&rig);
            assert_eq!(state["fileProblem"]["kind"], kind);
            assert_eq!(state["fileProblem"]["name"].is_string(), kind == "setAside");
            assert_eq!(state["changedDespiteProblem"], false, "nobody did anything");
            rig.hub.toggle();
            assert_eq!(json(&rig)["changedDespiteProblem"], true);
            rig.hub.flush();
            assert_eq!(json(&rig)["saveFailed"], false);
        }
        let state = serde_json::to_value(Rig::new().hub.state()).unwrap();
        assert!(state["fileProblem"].is_null());
    }

    #[test]
    fn the_interface_hears_when_a_step_is_over() {
        let rig = Rig::playing_normal();
        let undo = || serde_json::to_value(rig.hub.state().undo).unwrap();
        let reset = rig.hub.edit(|s| s.reset_taste(SPEAKER));
        let reset = serde_json::to_value(reset).unwrap();
        assert_eq!(
            undo(),
            serde_json::json!({ "newest": reset, "works": [reset] })
        );
        let sent = rig.sent.lock().unwrap().len();
        rig.dots(SPEAKER, Y);
        assert_eq!(undo(), serde_json::json!({ "newest": reset, "works": [] }));
        assert_eq!(rig.sent.lock().unwrap().len(), sent + 1);
    }

    #[test]
    fn state_revisions_only_grow() {
        let rig = Rig::playing_normal();
        rig.sees(HEADPHONES, "Laptop, Headphones");
        rig.hub.set_modes(exclusive("hw:4,0"));
        rig.opens("hw:4,0", 4, 0);
        rig.dots(DAC, X);
        let sent = rig.sent.lock().unwrap().clone();
        assert!(sent.windows(2).all(|w| w[0].rev < w[1].rev));
        assert_eq!(sent.last(), Some(&rig.hub.state()));

        // The same again is nothing new.
        rig.dots(DAC, X);
        rig.hub.set_playing(Playing::Exclusive);
        rig.hub.set_modes(exclusive("hw:4,0"));
        rig.sees(HEADPHONES, "Laptop, Headphones");
        assert_eq!(rig.sent.lock().unwrap().len(), sent.len());
        assert_eq!(rig.hub.state().rev, sent.last().unwrap().rev);
    }

    #[test]
    fn on_change_runs_outside_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let hub: Arc<OnceLock<Weak<Equalizer>>> = Arc::default();
        let (tx, rx) = mpsc::channel();
        let made = Equalizer::new(
            EqStore::open(dir.path().join("equalizer.json")),
            dir.path().into(),
            dir.path().into(),
            Box::new({
                let hub = Arc::clone(&hub);
                move |s| {
                    let hub = hub.get().and_then(Weak::upgrade).unwrap();
                    tx.send((s, hub.state())).unwrap();
                }
            }),
        );
        hub.set(Arc::downgrade(&made)).unwrap();
        std::thread::spawn(move || made.output_seen(None, false));
        let (sent, read) = rx.recv_timeout(Duration::from_secs(10)).expect("deadlock");
        assert_eq!(sent, read);
    }

    /// Its file is in a folder that isn't there.
    fn unsaved() -> (TempDir, PathBuf, EqStore) {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("later");
        let store = EqStore::open(folder.join("equalizer.json"));
        (dir, folder, store)
    }

    #[test]
    fn says_when_saving_fails_and_when_it_works_again() {
        let (dir, folder, store) = unsaved();
        let (tx, rx) = mpsc::channel();
        let hub = Equalizer::new(
            store,
            dir.path().into(),
            dir.path().into(),
            Box::new(move |s| tx.send(s.save_failed).unwrap()),
        );
        let wait = Duration::from_secs(10);
        let change = |on| hub.change(|f| f.store.set_on(DAC, on));
        // The sound didn't change, so only the save can bring news.
        change(false);
        assert_eq!(rx.recv_timeout(wait), Ok(true));
        assert!(hub.state().save_failed);

        // It fails again, which is nothing new.
        change(true);
        let waiting = || hub.lock().store.is_save_due();
        let deadline = std::time::Instant::now() + wait;
        while waiting() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }

        fs::create_dir(&folder).unwrap();
        change(false);
        assert_eq!(rx.recv_timeout(wait), Ok(false));
        assert!(!hub.state().save_failed);
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Empty));
    }

    #[test]
    fn can_end_while_it_says_that_saving_failed() {
        let (dir, folder, store) = unsaved();
        let file = folder.join("equalizer.json");
        let (told, is_told) = mpsc::channel();
        let (go_on, may_go_on) = mpsc::channel::<()>();
        let may_go_on = Mutex::new(may_go_on);
        let hub = Equalizer::new(
            store,
            dir.path().into(),
            dir.path().into(),
            Box::new(move |_| {
                told.send(()).unwrap();
                may_go_on.lock().unwrap().recv().unwrap();
            }),
        );
        hub.change(|f| f.store.set_on(DAC, false));
        is_told.recv_timeout(Duration::from_secs(10)).unwrap();
        // Now only the thread that saves holds it, so the store ends there.
        drop(hub);
        fs::create_dir(&folder).unwrap();
        go_on.send(()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !file.exists() {
            assert!(std::time::Instant::now() < deadline, "nothing was saved");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn exit_flushes() {
        let rig = Rig::playing_normal();
        rig.dots(SPEAKER, Y);
        // A slow disk must not hold up the audio worker: this hangs if `flush` needs the lock.
        let locked = rig.hub.lock();
        rig.hub.flush();
        drop(locked);
        let store = EqStore::open(rig.file());
        assert_eq!(store.effective_taste(SPEAKER), Y);
    }

    #[test]
    fn the_level_line_is_the_loudness_lost() {
        let rig = Rig::playing_normal();
        rig.dots(SPEAKER, [10.0; 5]);
        assert!(rig.hub.state().quieter_db > 0.0);
        rig.hub.edit(|s| s.set_on(SPEAKER, false));
        let s = rig.hub.state();
        assert!(s.quieter_db == 0.0 && s.quieter_db.is_sign_positive());
        assert!(!s.changing);
    }

    /// What the signal path shows after each change that was sent.
    fn paths(rig: &Rig) -> Vec<Option<EqPath>> {
        let mut sent = rig.sent.lock().unwrap().clone();
        sent.sort_by_key(|s| s.rev);
        sent.iter().map(EqState::path).collect()
    }

    #[test]
    fn the_signal_path_names_what_changes_the_sound() {
        let rig = Rig::new();
        rig.sees(SPEAKER, "Laptop, Speaker");
        rig.hub.set_playing(Playing::Normal);
        assert_eq!(rig.hub.state().path(), None);

        rig.dots(SPEAKER, X);
        let path = rig.hub.state().path().unwrap();
        assert_eq!((path.name, path.unnamed), (None, None));

        rig.hub
            .edit(|s| s.add_and_use(SPEAKER, preset("Sennheiser HD 650", 6.0)))
            .unwrap();
        let state = rig.hub.state();
        let path = state.path().unwrap();
        assert_eq!(path.name.as_deref(), Some("Sennheiser HD 650"));
        assert_eq!(path.quieter_db, state.quieter_db.round());

        // The interface has the words for a preset nobody named.
        rig.hub.edit(|s| s.save_own(SPEAKER, ""));
        let path = rig.hub.state().path().unwrap();
        assert_eq!(
            serde_json::to_value(&path).unwrap(),
            serde_json::json!({
                "name": null, "unnamed": "myPreset", "quieterDb": path.quieter_db
            })
        );
    }

    #[test]
    fn the_signal_path_has_the_equalizer_only_while_it_changes_the_sound() {
        let rig = Rig::playing_normal();
        let shown = || rig.hub.state().path().is_some();
        assert!(shown());
        rig.hub.edit(|s| s.set_on(SPEAKER, false));
        assert!(!shown());
        rig.hub.edit(|s| s.set_on(SPEAKER, true));
        assert!(shown());
        // A video stops the song first.
        rig.hub.set_playing(Playing::Nothing);
        assert!(!shown());

        rig.hub.set_modes(exclusive("hw:4,0"));
        assert!(!shown());
        rig.opens("hw:4,0", 4, 0);
        assert!(shown());
        rig.hub.set_modes(bit_perfect("hw:4,0"));
        assert!(!shown());
        rig.hub.set_playing(Playing::BitPerfect);
        rig.hub.set_modes(exclusive("hw:4,0"));
        assert!(!shown());
        rig.opens("hw:4,0", 4, 0);
        assert!(shown());
        assert_eq!(paths(&rig).last(), Some(&rig.hub.state().path()));
    }

    #[test]
    fn the_interface_gets_camel_case() {
        let rig = Rig::playing_normal();
        rig.hub.set_modes(bit_perfect("hw:4,0"));
        let json = serde_json::to_value(rig.hub.state()).unwrap();
        assert_eq!(json["status"], "bitPerfect");
        assert_eq!(json["current"]["tasteMoved"], true);
        assert_eq!(json["canTellOutputs"], true);
        rig.hub.set_playing(Playing::BitPerfect);
        rig.hub.set_modes(exclusive("hw:4,0"));
        let json = serde_json::to_value(rig.hub.state()).unwrap();
        assert_eq!(json["status"], "afterTrack");
    }
}
