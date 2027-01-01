use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{ErrorKind, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{Deserialize, Deserializer, Serialize};

use super::catalog::is_invisible;
use super::filter::{taste_bands, Band, Taste};
use super::parse::MAX_BANDS;
use super::{EqError, OutputId, UndoToken};
use crate::settings_store::{set_aside, write_atomic};
use crate::SoneError;

const VERSION: u64 = 1;
const SAVE_DELAY: Duration = Duration::from_millis(300);
const FLAT: Taste = [0.0; 5];
const MAX_NAME_CHARS: usize = 100;

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Credit {
    pub maker: String,
    pub measured_by: Option<String>,
    pub link: Option<String>,
    #[serde(default)]
    pub via_opra: bool,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PresetKind {
    Headphones,
    Own,
}

/// Which translated name the interface shows for a preset nobody named.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Unnamed {
    MyPreset,
    CustomCorrection,
}

/// These names in the language of the interface.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefaultNames {
    pub my_preset: String,
    pub custom_correction: String,
}

impl Default for DefaultNames {
    fn default() -> Self {
        Self {
            my_preset: "My preset".into(),
            custom_correction: "Custom correction".into(),
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preset {
    /// `autoeq:<path>`, `opra:<id>` or `own:<n>`.
    pub id: String,
    pub kind: PresetKind,
    pub name: String,
    /// Set exactly when an own preset has an empty `name`.
    #[serde(default)]
    pub unnamed: Option<Unnamed>,
    pub version: Option<String>,
    pub credit: Option<Credit>,
    /// Whether the lists have other versions for the same headphones. `None` if nobody knows.
    #[serde(default, deserialize_with = "bool_or_none")]
    pub has_other_versions: Option<bool>,
    /// The name of the headphone preset an own one was built on.
    pub based_on: Option<String>,
    #[serde(default, deserialize_with = "usable_bands")]
    pub bands: Vec<Band>,
    /// What "Undo all edits" returns to; empty when it was started from nothing.
    #[serde(default, deserialize_with = "usable_bands")]
    pub original: Vec<Band>,
    /// Always set for own presets, never for headphones.
    pub taste: Option<Taste>,
    /// Only being tried in "Other versions".
    #[serde(default)]
    pub trial: bool,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    #[serde(default)]
    pub name: String,
    pub on: bool,
    pub preset: Option<String>,
    /// `None` follows the own preset's dots, or flat.
    pub taste: Option<Taste>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            name: String::new(),
            on: true,
            preset: None,
            taste: None,
        }
    }
}

fn bool_or_none<'de, D: Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    Ok(serde_json::Value::deserialize(d)?.as_bool())
}

fn usable_bands<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Band>, D::Error> {
    Ok(Vec::<serde_json::Value>::deserialize(d)?
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .filter(Band::in_range)
        .take(MAX_BANDS)
        .collect())
}

fn check_bands(bands: &[Band]) -> Result<(), EqError> {
    if bands.len() > MAX_BANDS {
        return Err(EqError::TooManyBands { max: MAX_BANDS });
    }
    if !bands.iter().all(Band::in_range) {
        return Err(EqError::BandOutOfRange);
    }
    Ok(())
}

fn has_sound(p: &Profile) -> bool {
    !p.on || p.preset.is_some() || p.taste.is_some_and(|t| t != FLAT)
}

fn snap(t: Taste) -> Taste {
    t.map(|gain| {
        if gain.is_finite() {
            // Adding zero turns -0.0 into 0.0.
            (gain.clamp(-10.0, 10.0) * 2.0).round() / 2.0 + 0.0
        } else {
            0.0
        }
    })
}

/// Without what nobody can see. Empty if that leaves nothing.
fn clean_name(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| match c {
            '\n' | '\t' | '\u{2028}' | '\u{2029}' => ' ',
            c => c,
        })
        // Some scripts and emoji need joiners and variation selectors.
        .filter(|c| {
            !is_invisible(*c)
                || matches!(c, '\u{200c}' | '\u{200d}' | '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}')
        })
        .collect();
    let name: String = name.trim().chars().take(MAX_NAME_CHARS).collect();
    match name.contains(|c: char| !c.is_whitespace() && !is_invisible(c)) {
        true => name.trim_end().into(),
        false => String::new(),
    }
}

/// Names that look the same have the same key.
fn name_key(name: &str) -> String {
    name.to_lowercase()
}

/// "Evening" → "Evening 2", and "Evening 2" → "Evening 3" if there is an "Evening" too.
fn numbered(name: &str, taken: &HashSet<String>) -> String {
    let counted = name.rsplit_once(' ').and_then(|(base, number)| {
        let number: usize = number.parse().ok()?;
        let is_count = (2..100).contains(&number) && taken.contains(&name_key(base));
        is_count.then_some((base, number + 1))
    });
    let (base, first) = counted.unwrap_or((name, 2));
    // One of these is free, as there are more than names.
    let mut numbers = first..=first + taken.len();
    let with = |number: usize| {
        let number = format!(" {number}");
        let kept: String = base.chars().take(MAX_NAME_CHARS - number.len()).collect();
        let kept = match kept.len() < base.len() {
            true => kept.trim_end_matches(|c: char| c.is_whitespace() || c == '\u{200d}'),
            false => &kept,
        };
        format!("{kept}{number}")
    };
    numbers
        .find_map(|n| Some(with(n)).filter(|name| !taken.contains(&name_key(name))))
        .unwrap_or_else(|| name.into())
}

impl Preset {
    fn set_own_name(&mut self, name: &str) {
        self.name = clean_name(name);
        self.unnamed = match self.name.as_str() {
            "" => self.unnamed.or(Some(Unnamed::MyPreset)),
            _ => None,
        };
    }
}

/// What the file holds.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Data {
    version: u64,
    outputs: BTreeMap<String, Profile>,
    presets: Vec<Preset>,
    /// The number of the newest own preset; removed ones are never reused.
    last_own: u64,
    moved_to: Option<String>,
    pcms: BTreeMap<String, OutputId>,
    /// The device behind EasyEffects' sink the last time it was known.
    behind: BTreeMap<String, OutputId>,
    /// The jack of each card with several that played last in normal mode.
    jacks: BTreeMap<String, String>,
}

impl Default for Data {
    fn default() -> Self {
        Self {
            version: VERSION,
            outputs: BTreeMap::new(),
            presets: Vec::new(),
            last_own: 0,
            moved_to: None,
            pcms: BTreeMap::new(),
            behind: BTreeMap::new(),
            jacks: BTreeMap::new(),
        }
    }
}

impl Data {
    fn preset(&self, id: &str) -> Option<&Preset> {
        self.presets.iter().find(|p| p.id == id)
    }

    fn preset_of(&self, profile: &Profile) -> Option<&Preset> {
        self.preset(profile.preset.as_deref()?)
    }

    /// The dots an output has as long as nobody moves them there.
    fn followed(&self, profile: &Profile) -> Taste {
        self.preset_of(profile)
            .and_then(|p| p.taste)
            .unwrap_or(FLAT)
    }

    fn effective(&self, profile: &Profile) -> Taste {
        profile.taste.unwrap_or_else(|| self.followed(profile))
    }

    /// Dots that equal the followed ones count as not moved.
    fn normal(&self, mut profile: Profile) -> Profile {
        profile.taste = profile.taste.filter(|t| *t != self.followed(&profile));
        profile
    }

    /// Drop tried presets nobody uses; the others become ordinary.
    fn settle_trials(&mut self) {
        let used: HashSet<&str> = self
            .outputs
            .values()
            .filter_map(|p| p.preset.as_deref())
            .collect();
        self.presets
            .retain(|p| !p.trial || used.contains(p.id.as_str()));
        for p in &mut self.presets {
            p.trial = false;
        }
    }

    fn count_own_id(&mut self, id: &str) {
        if let Some(n) = id.strip_prefix("own:").and_then(|n| n.parse().ok()) {
            self.last_own = self.last_own.max(n);
        }
    }

    fn new_own_id(&mut self) -> String {
        loop {
            self.last_own = self.last_own.wrapping_add(1);
            let id = format!("own:{}", self.last_own);
            if self.preset(&id).is_none() {
                return id;
            }
        }
    }

    /// Make values from a file safe to use; bands were checked while reading.
    fn check(mut self) -> Self {
        let mut seen = HashSet::new();
        self.presets.retain(|p| seen.insert(p.id.clone()));
        for i in 0..self.presets.len() {
            let p = &mut self.presets[i];
            p.taste = match p.kind {
                PresetKind::Own => {
                    p.set_own_name(&p.name.clone());
                    Some(snap(p.taste.unwrap_or(FLAT)))
                }
                PresetKind::Headphones => None,
            };
            let id = p.id.clone();
            self.count_own_id(&id);
        }
        let mut outputs = std::mem::take(&mut self.outputs);
        for p in outputs.values_mut() {
            p.preset = p.preset.take().filter(|id| seen.contains(id));
            p.taste = p.taste.map(snap);
            *p = self.normal(p.clone());
        }
        self.outputs = outputs;
        self.settle_trials();
        self
    }
}

enum Unusable {
    Newer,
    Corrupt(serde_json::error::Category),
}

fn parse(bytes: &[u8]) -> Result<Data, Unusable> {
    let corrupt = |e: serde_json::Error| Unusable::Corrupt(e.classify());
    let json: serde_json::Value = serde_json::from_slice(bytes).map_err(corrupt)?;
    match json.get("version").and_then(|v| v.as_u64()) {
        Some(VERSION) => serde_json::from_value(json)
            .map(Data::check)
            .map_err(corrupt),
        Some(v) if v > VERSION => Err(Unusable::Newer),
        _ => Err(Unusable::Corrupt(serde_json::error::Category::Data)),
    }
}

/// What was wrong with the file when SONE started.
#[derive(Clone, PartialEq, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FileProblem {
    /// From a newer version of SONE. Nothing is saved.
    Newer,
    /// Nothing is saved.
    Unreadable,
    /// It was damaged and is now called `name`.
    SetAside { name: String },
}

impl FileProblem {
    fn stops_saving(&self) -> bool {
        !matches!(self, Self::SetAside { .. })
    }
}

/// A file as this process last read or wrote it.
struct Seen {
    stamp: Stamp,
    bytes: Vec<u8>,
}

/// Changes whenever the file is written or replaced: device, inode, size and time.
type Stamp = (u64, u64, u64, i64, i64);

fn stamp_of(m: &fs::Metadata) -> Stamp {
    (m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec())
}

impl Seen {
    fn read(path: &Path) -> std::io::Result<Self> {
        let mut file = fs::File::open(path)?;
        let stamp = stamp_of(&file.metadata()?);
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(Self { stamp, bytes })
    }
}

/// What the file held.
#[derive(Default)]
struct Loaded {
    data: Data,
    seen: Option<Seen>,
    problem: Option<FileProblem>,
}

impl From<FileProblem> for Loaded {
    fn from(problem: FileProblem) -> Self {
        Self {
            problem: Some(problem),
            ..Self::default()
        }
    }
}

fn load(path: &Path) -> Loaded {
    let seen = match Seen::read(path) {
        Ok(seen) => seen,
        Err(e) if e.kind() == ErrorKind::NotFound => return Loaded::default(),
        Err(e) => {
            log::error!("Cannot read the equalizer file ({e}); changes won't be saved");
            return FileProblem::Unreadable.into();
        }
    };
    match parse(&seen.bytes) {
        Ok(data) => Loaded {
            data,
            seen: Some(seen),
            problem: None,
        },
        Err(Unusable::Newer) => {
            log::warn!("The equalizer file is from a newer version; changes won't be saved");
            FileProblem::Newer.into()
        }
        // serde's own message can quote names from the file.
        Err(Unusable::Corrupt(why)) => match set_aside(path) {
            Ok(backup) => {
                log::error!("The equalizer file is corrupt ({why:?}); kept as {backup:?}");
                let name = backup.file_name().unwrap_or_default();
                let name = name.to_string_lossy().into_owned();
                FileProblem::SetAside { name }.into()
            }
            Err(e) => {
                log::error!("The equalizer file is corrupt ({why:?}), {e}; changes won't be saved");
                FileProblem::Unreadable.into()
            }
        },
    }
}

/// Undoing it always works, whatever was done since.
struct Removal {
    token: UndoToken,
    index: usize,
    preset: Preset,
    /// How its users were, as long as nothing was chosen or changed there since.
    outputs: BTreeMap<String, Profile>,
}

/// Any other step. A later change of the same thing ends it.
struct Step {
    token: UndoToken,
    before: Before,
}

/// How things were.
enum Before {
    Preset(Preset),
    Output {
        key: String,
        profile: Profile,
        /// What undoing this removal would have brought back there.
        removed: Option<(UndoToken, Profile)>,
    },
}

/// What can be undone.
#[derive(Clone, Default, PartialEq, Debug, Serialize)]
pub struct UndoSteps {
    /// The newest one there was. The interface can hear of a step before it gets this.
    pub newest: UndoToken,
    pub works: Vec<UndoToken>,
}

/// For a preset that was picked and isn't here yet.
#[derive(Debug)]
pub struct Ticket {
    number: u64,
}

#[derive(Clone, Default)]
struct Pick {
    number: u64,
    /// Switched off since.
    stays_off: bool,
    /// The trial has ended, so this is a choice.
    trial_ended: bool,
    /// What the output used when the trial ended, if that was only being tried. This pick
    /// replaces it.
    tried: Option<String>,
}

/// Every output's setting and the list of presets. Memory is the truth; the
/// file follows shortly after.
pub struct EqStore {
    data: Data,
    /// Other steps never replace it.
    removal: Option<Removal>,
    step: Option<Step>,
    newest_step: UndoToken,
    tokens: u64,
    /// What each output waits for. Any other choice of a preset ends that.
    picks: BTreeMap<String, Pick>,
    default_names: DefaultNames,
    file_problem: Option<FileProblem>,
    changed_despite_problem: bool,
    /// `None` when the file must be left alone.
    saver: Option<Saver>,
}

impl EqStore {
    pub fn open(path: PathBuf) -> Self {
        Self::open_with(path, SAVE_DELAY)
    }

    fn open_with(path: PathBuf, delay: Duration) -> Self {
        let Loaded {
            data,
            seen,
            problem,
        } = load(&path);
        let may_write = !problem.as_ref().is_some_and(FileProblem::stops_saving);
        Self {
            data,
            removal: None,
            step: None,
            newest_step: UndoToken::default(),
            tokens: 0,
            picks: BTreeMap::new(),
            default_names: DefaultNames::default(),
            file_problem: problem,
            changed_despite_problem: false,
            saver: may_write.then(|| Saver::start(path, delay, seen)),
        }
    }

    /// Write what isn't saved yet and wait for it.
    pub fn flush(&self) {
        self.flusher()();
    }

    /// `flush` for whoever can't hold on to the store while the file is written.
    pub fn flusher(&self) -> impl Fn() + Send + Sync + 'static {
        let shared = self.saver.as_ref().map(|s| Arc::clone(&s.shared));
        move || {
            if let Some(shared) = &shared {
                shared.write();
            }
        }
    }

    /// The last write failed. It is tried again with the next change and at the end.
    pub fn save_failed(&self) -> bool {
        let saver = self.saver.as_ref();
        saver.is_some_and(|s| s.shared.failed.load(Ordering::SeqCst))
    }

    /// Runs on the thread that saves, whenever `save_failed` has changed there.
    pub fn on_save_turned(&self, f: impl Fn() + Send + Sync + 'static) {
        if let Some(saver) = &self.saver {
            let _ = saver.shared.on_turned.set(Box::new(f));
        }
    }

    pub fn file_problem(&self) -> Option<&FileProblem> {
        self.file_problem.as_ref()
    }

    /// Something was changed since. Always false without a `file_problem`.
    pub fn changed_despite_problem(&self) -> bool {
        self.changed_despite_problem
    }

    #[cfg(test)]
    pub fn is_save_due(&self) -> bool {
        let saver = self.saver.as_ref().unwrap();
        saver.shared.queue_guard().due.is_some()
    }

    /// Key and name of every saved output.
    pub fn outputs(&self) -> impl Iterator<Item = (&str, &str)> {
        let outputs = self.data.outputs.iter();
        outputs.map(|(key, p)| (key.as_str(), p.name.as_str()))
    }

    /// Some output is off, or has a preset or dots that aren't flat.
    pub fn is_used(&self) -> bool {
        self.data.outputs.values().any(has_sound)
    }

    pub fn profile(&self, output: &str) -> Profile {
        self.data.outputs.get(output).cloned().unwrap_or_default()
    }

    pub fn effective_taste(&self, output: &str) -> Taste {
        self.data.effective(&self.profile(output))
    }

    pub fn bands_for(&self, output: &str) -> Vec<Band> {
        let profile = self.profile(output);
        if !profile.on {
            return Vec::new();
        }
        let mut bands = self.correction(&profile);
        bands.extend(taste_bands(&self.data.effective(&profile)));
        bands
    }

    pub fn presets(&self) -> Vec<Preset> {
        self.data.presets.clone()
    }

    pub fn preset(&self, id: &str) -> Option<&Preset> {
        self.data.preset(id)
    }

    pub fn outputs_using(&self, preset: &str) -> Vec<OutputId> {
        let id = |(key, p): (&String, &Profile)| OutputId {
            key: key.clone(),
            name: p.name.clone(),
        };
        self.users(preset).map(id).collect()
    }

    pub fn name_output(&mut self, output: &str, name: &str) {
        let profile = self.profile(output);
        if profile.name != name {
            let name = name.into();
            self.data
                .outputs
                .insert(output.into(), Profile { name, ..profile });
            self.save();
        }
    }

    pub fn set_on(&mut self, output: &str, on: bool) {
        let profile = self.profile(output);
        self.set_profile(output, Profile { on, ..profile });
    }

    pub fn set_taste(&mut self, output: &str, t: Taste) {
        let taste = Some(snap(t));
        let profile = self.profile(output);
        self.set_profile(output, Profile { taste, ..profile });
    }

    pub fn reset_taste(&mut self, output: &str) -> UndoToken {
        let before = self.before(output);
        let taste = None;
        let profile = self.profile(output);
        self.set_profile(output, Profile { taste, ..profile });
        self.undoable(before)
    }

    pub fn use_preset(&mut self, output: &str, id: Option<&str>) -> Result<UndoToken, EqError> {
        let before = self.before(output);
        self.choose(output, id)?;
        Ok(self.undoable(before))
    }

    fn before(&self, output: &str) -> Before {
        let removed = self.removal.as_ref();
        Before::Output {
            key: output.into(),
            profile: self.profile(output),
            removed: removed.and_then(|r| Some((r.token, r.outputs.get(output)?.clone()))),
        }
    }

    /// Like `use_preset`, but the dots stay, and it is no step to undo.
    pub fn resume_preset(&mut self, output: &str, id: Option<&str>) -> Result<(), EqError> {
        let taste = self.effective_taste(output);
        self.choose(output, id)?;
        self.set_taste(output, taste);
        Ok(())
    }

    /// A preset also switches the output on, "No preset" doesn't.
    fn choose(&mut self, output: &str, id: Option<&str>) -> Result<(), EqError> {
        if id.is_some_and(|id| self.data.preset(id).is_none()) {
            return Err(EqError::UnknownPreset);
        }
        if let Some(id) = id {
            self.set_on(output, true);
            self.choose_tried(id);
        }
        self.switch(output, id);
        Ok(())
    }

    /// An own preset without an id gets the next one. One without dots takes
    /// the output's current ones.
    pub fn add_and_use(&mut self, output: &str, mut p: Preset) -> Result<(), EqError> {
        check_bands(&p.bands)?;
        check_bands(&p.original)?;
        let own = p.kind == PresetKind::Own;
        if own && p.id.is_empty() {
            p.id = self.data.new_own_id();
        }
        let id = p.id.clone();
        match self.data.preset(&id) {
            Some(_) if !p.trial => self.choose_tried(&id),
            Some(_) => {}
            None => {
                p.taste = own.then(|| p.taste.map_or_else(|| self.effective_taste(output), snap));
                if own {
                    p.set_own_name(&p.name.clone());
                    self.tell_apart(&mut p);
                }
                self.data.count_own_id(&id);
                self.data.presets.push(p);
                self.preset_changed(&id);
            }
        }
        self.switch(output, Some(&id));
        Ok(())
    }

    /// Makes it an ordinary one if it was only being tried.
    fn choose_tried(&mut self, id: &str) {
        if self.data.preset(id).is_some_and(|p| p.trial) {
            self.change_preset(id, |p| p.trial = false);
        }
    }

    /// From now on only the newest choice for the output counts, which is this one.
    pub fn begin_pick(&mut self, output: &str) -> Ticket {
        self.tokens += 1;
        let number = self.tokens;
        let pick = Pick {
            number,
            tried: self.picks.remove(output).and_then(|p| p.tried),
            ..Pick::default()
        };
        self.picks.insert(output.into(), pick);
        Ticket { number }
    }

    /// Uses the preset and switches the output on. False if something newer was chosen, whether
    /// or not the preset could be had.
    pub fn finish_pick(
        &mut self,
        ticket: Ticket,
        preset: Result<Preset, EqError>,
    ) -> Result<bool, EqError> {
        // The output can be another one than at the start, see `pass_on`.
        let mut picks = self.picks.iter();
        let Some((output, pick)) = picks.find(|(_, p)| p.number == ticket.number) else {
            return Ok(false);
        };
        let (output, pick) = (output.clone(), pick.clone());
        let output = output.as_str();
        self.picks.remove(output);
        let mut preset = preset?;
        check_bands(&preset.bands)?;
        check_bands(&preset.original)?;
        preset.trial &= !pick.trial_ended;
        if !pick.stays_off {
            self.set_on(output, true);
        }
        self.add_and_use(output, preset)?;
        if let Some(tried) = pick.tried {
            if self.users(&tried).next().is_none() {
                self.data.presets.retain(|p| p.id != tried);
                self.end_step_to_nothing();
                self.save();
            }
        }
        Ok(true)
    }

    /// Of the presets being tried, only those in use stay.
    pub fn end_trial(&mut self) {
        for (output, pick) in &mut self.picks {
            pick.trial_ended = true;
            let profile = self.data.outputs.get(output);
            let used = profile.and_then(|p| self.data.preset_of(p));
            if let Some(p) = used.filter(|p| p.trial) {
                pick.tried = Some(p.id.clone());
            }
        }
        if !self.data.presets.iter().any(|p| p.trial) {
            return;
        }
        self.data.settle_trials();
        self.end_step_to_nothing();
        self.save();
    }

    /// To be called after dropping presets.
    fn end_step_to_nothing(&mut self) {
        let data = &self.data;
        self.step.take_if(|step| {
            let needed = match &step.before {
                Before::Preset(p) => Some(&p.id),
                Before::Output { profile, .. } => profile.preset.as_ref(),
            };
            needed.is_some_and(|id| data.preset(id).is_none())
        });
    }

    pub fn save_own(&mut self, output: &str, name: &str) -> String {
        let profile = self.profile(output);
        let bands = self.correction(&profile);
        self.add_own(output, name, Unnamed::MyPreset, bands.clone(), bands)
    }

    pub fn update_own(&mut self, output: &str) -> Result<(), EqError> {
        let profile = self.profile(output);
        let id = match self.data.preset_of(&profile) {
            Some(p) if p.kind == PresetKind::Own => p.id.clone(),
            _ => return Err(EqError::NotOwn),
        };
        let Some(taste) = profile.taste else {
            return Ok(());
        };
        self.picks.remove(output);
        self.change_preset(&id, |p| p.taste = Some(taste));
        let users: Vec<_> = self
            .users(&id)
            .map(|(output, p)| (output.clone(), p.clone()))
            .collect();
        for (output, profile) in users {
            self.set_profile(&output, profile);
        }
        Ok(())
    }

    pub fn edit_bands(&mut self, output: &str, bands: Vec<Band>) -> Result<(), EqError> {
        check_bands(&bands)?;
        let profile = self.profile(output);
        if bands == self.correction(&profile) {
            return Ok(());
        }
        self.picks.remove(output);
        match profile.preset {
            Some(id) => {
                self.change_preset(&id, |p| {
                    p.bands = bands;
                    p.trial = false;
                });
                self.output_changed(output);
                self.save();
            }
            None => {
                self.add_own(output, "", Unnamed::CustomCorrection, bands, Vec::new());
            }
        }
        Ok(())
    }

    pub fn undo_edits(&mut self, id: &str) -> Result<UndoToken, EqError> {
        let (_, before) = self.find(id)?;
        if before.original.is_empty() {
            return Err(EqError::NoOriginal);
        }
        self.end_picks_of_users(id);
        self.change_preset(id, |p| p.bands = p.original.clone());
        Ok(self.undoable(Before::Preset(before)))
    }

    /// English ones stand in for those with nothing to see.
    pub fn set_default_names(&mut self, names: DefaultNames) {
        let english = DefaultNames::default();
        let usable = |name: &str, english| match clean_name(name) {
            name if name.is_empty() => english,
            name => name,
        };
        self.default_names = DefaultNames {
            my_preset: usable(&names.my_preset, english.my_preset),
            custom_correction: usable(&names.custom_correction, english.custom_correction),
        };
    }

    pub fn rename(&mut self, id: &str, name: &str) -> Result<(), EqError> {
        let (_, before) = self.find(id)?;
        if before.kind != PresetKind::Own {
            return Err(EqError::NotOwn);
        }
        let mut renamed = before.clone();
        renamed.set_own_name(name);
        // A file can hold the same name twice, so this comes first.
        if self.shown_name(&renamed) == self.shown_name(&before) {
            return Ok(());
        }
        self.tell_apart(&mut renamed);
        self.change_preset(id, |p| *p = renamed);
        Ok(())
    }

    fn shown_name<'a>(&'a self, preset: &'a Preset) -> &'a str {
        match preset.unnamed {
            Some(Unnamed::MyPreset) => &self.default_names.my_preset,
            Some(Unnamed::CustomCorrection) => &self.default_names.custom_correction,
            None => &preset.name,
        }
    }

    /// Two own presets with the same name would look the same everywhere.
    fn tell_apart(&self, preset: &mut Preset) {
        if preset.kind != PresetKind::Own {
            return;
        }
        let others = self.data.presets.iter();
        let taken: HashSet<String> = others
            .filter(|p| p.kind == PresetKind::Own && p.id != preset.id)
            .map(|p| name_key(self.shown_name(p)))
            .collect();
        let name = self.shown_name(preset);
        if taken.contains(&name_key(name)) {
            preset.name = numbered(name, &taken);
            preset.unnamed = None;
        }
    }

    pub fn remove(&mut self, id: &str) -> Result<UndoToken, EqError> {
        let (index, preset) = self.find(id)?;
        let users = self.users(id).map(|(key, p)| (key.clone(), p.clone()));
        let outputs: BTreeMap<_, _> = users.collect();
        for output in outputs.keys() {
            self.switch(output, None);
        }
        self.data.presets.remove(index);
        self.end_step_to_nothing();
        self.save();
        let token = self.new_step();
        self.removal = Some(Removal {
            token,
            index,
            preset,
            outputs,
        });
        Ok(token)
    }

    /// Whether an output is on stays as it is.
    pub fn undo(&mut self, t: UndoToken) -> bool {
        if let Some(removal) = self.removal.take_if(|r| r.token == t) {
            self.undo_removal(removal);
            return true;
        }
        let Some(step) = self.step.take_if(|step| step.token == t) else {
            return false;
        };
        match step.before {
            Before::Preset(mut before) => {
                before.trial = false;
                self.end_picks_of_users(&before.id);
                self.change_preset(&before.id.clone(), |p| *p = before);
            }
            Before::Output {
                key,
                profile,
                removed,
            } => {
                self.restore(&key, profile);
                let removal = self.removal.as_mut();
                if let Some((r, (token, before))) = removal.zip(removed) {
                    if r.token == token {
                        r.outputs.insert(key, before);
                    }
                }
            }
        }
        true
    }

    fn undo_removal(&mut self, removal: Removal) {
        let Removal { mut preset, .. } = removal;
        let removed = preset.id.clone();
        let is_edited = |p: &Preset| p.bands != p.original;
        preset.trial = false;
        match self.data.preset(&removed) {
            None => {
                self.tell_apart(&mut preset);
                let index = removal.index.min(self.data.presets.len());
                self.data.presets.insert(index, preset.clone());
            }
            // The same headphones were picked again. Nobody's edits may get lost.
            Some(now) if !is_edited(now) => {
                self.change_preset(&removed, |p| *p = preset.clone());
            }
            Some(now) if is_edited(&preset) && now.bands != preset.bands => {
                preset = Preset {
                    id: self.data.new_own_id(),
                    kind: PresetKind::Own,
                    version: None,
                    has_other_versions: None,
                    based_on: Some(preset.name.clone()),
                    taste: Some(FLAT),
                    ..preset
                };
                self.tell_apart(&mut preset);
                self.data.presets.push(preset.clone());
            }
            Some(_) => {}
        }
        for (output, before) in removal.outputs {
            // What it waits for was chosen since.
            if !self.picks.contains_key(&output) {
                let id = Some(preset.id.clone());
                self.restore(
                    &output,
                    Profile {
                        preset: id,
                        ..before
                    },
                );
            }
        }
        self.save();
    }

    fn restore(&mut self, output: &str, before: Profile) {
        let Profile { name, on, .. } = self.profile(output);
        self.set_profile(output, Profile { name, on, ..before });
    }

    pub fn undo_steps(&self) -> UndoSteps {
        let removal = self.removal.as_ref().map(|r| r.token);
        let step = self.step.as_ref().map(|s| s.token);
        UndoSteps {
            newest: self.newest_step,
            works: removal.into_iter().chain(step).collect(),
        }
    }

    /// What the lists say now about the headphone presets with these ids. It isn't a change
    /// anyone made, so it leaves undo and waiting picks alone.
    pub fn note_other_versions(&mut self, has: Option<bool>, is_one: impl Fn(&str) -> bool) {
        if has.is_none() {
            return;
        }
        let mut is_new = false;
        let removed = self.removal.as_mut().map(|r| &mut r.preset);
        let edited = self.step.as_mut().and_then(|s| match &mut s.before {
            Before::Preset(p) => Some(p),
            Before::Output { .. } => None,
        });
        for p in (self.data.presets.iter_mut()).chain(removed).chain(edited) {
            if p.kind == PresetKind::Headphones && p.has_other_versions != has && is_one(&p.id) {
                p.has_other_versions = has;
                is_new = true;
            }
        }
        if is_new {
            self.save();
        }
    }

    pub fn moved_to(&self) -> Option<String> {
        self.data.moved_to.clone()
    }

    pub fn set_moved_to(&mut self, sink: Option<String>) {
        if self.data.moved_to != sink {
            self.data.moved_to = sink;
            self.save();
        }
    }

    pub fn device_behind(&self, sink: &str) -> Option<OutputId> {
        self.data.behind.get(sink).cloned()
    }

    pub fn remember_device_behind(&mut self, sink: &str, o: OutputId) {
        if self.data.behind.get(sink) != Some(&o) {
            self.data.behind.insert(sink.into(), o);
            self.save();
        }
    }

    /// What was chosen for `from` was meant for `to`. Nothing happens if that has its own sound.
    pub fn pass_on(&mut self, from: &str, to: &str) {
        let Profile { name, .. } = self.profile(to);
        let nothing_set = Profile {
            name: name.clone(),
            ..Profile::default()
        };
        if self.profile(to) != nothing_set || self.picks.contains_key(to) {
            return;
        }
        if let Some(pick) = self.picks.remove(from) {
            self.picks.insert(to.into(), pick);
        }
        if let Some(profile) = self.data.outputs.remove(from) {
            self.output_changed(from);
            self.output_changed(to);
            let profile = Profile { name, ..profile };
            self.data.outputs.insert(to.into(), profile);
            self.save();
        }
    }

    pub fn jack_of(&self, card: &str) -> Option<String> {
        self.data.jacks.get(card).cloned()
    }

    /// `None` when the card itself played, as with a profile without ports.
    pub fn remember_jack(&mut self, card: &str, jack: Option<&str>) {
        if self.data.jacks.get(card).map(String::as_str) != jack {
            match jack {
                Some(jack) => self.data.jacks.insert(card.into(), jack.into()),
                None => self.data.jacks.remove(card),
            };
            self.save();
        }
    }

    /// The output waits for a preset or only tries one, so `start_from` would not copy it yet.
    pub fn is_settling(&self, output: &str) -> bool {
        let tries = |p: &Profile| self.data.preset_of(p).is_some_and(|p| p.trial);
        self.picks.contains_key(output) || self.data.outputs.get(output).is_some_and(tries)
    }

    /// Something was set for the output at some time, even if it was set back since.
    pub fn was_set(&self, output: &str) -> bool {
        self.data.outputs.contains_key(output)
    }

    /// `to` starts with a copy of what `from` has, and both keep their own from then on. Nothing
    /// happens once anything was ever set for `to`, even if that was set back since, or while
    /// `from` waits for a preset or only tries one. Ends no undo.
    pub fn start_from(&mut self, from: &str, to: &str) {
        if self.was_set(to) || self.picks.contains_key(to) || self.is_settling(from) {
            return;
        }
        let Some(source) = self.data.outputs.get(from).filter(|p| has_sound(p)) else {
            return;
        };
        let name = String::new();
        let profile = Profile {
            name,
            ..source.clone()
        };
        self.data.outputs.insert(to.into(), profile);
        self.save();
    }

    pub fn pcm_of(&self, device_id: &str) -> Option<OutputId> {
        self.data.pcms.get(device_id).cloned()
    }

    pub fn remember_pcm(&mut self, device_id: &str, o: OutputId) {
        if self.data.pcms.get(device_id) != Some(&o) {
            self.data.pcms.insert(device_id.into(), o);
            self.save();
        }
    }

    fn find(&self, id: &str) -> Result<(usize, Preset), EqError> {
        let index = self
            .data
            .presets
            .iter()
            .position(|p| p.id == id)
            .ok_or(EqError::UnknownPreset)?;
        Ok((index, self.data.presets[index].clone()))
    }

    fn users<'a>(&'a self, preset: &'a str) -> impl Iterator<Item = (&'a String, &'a Profile)> {
        self.data
            .outputs
            .iter()
            .filter(move |(_, p)| p.preset.as_deref() == Some(preset))
    }

    /// Someone goes on with this preset, which is newer than what these outputs wait for.
    fn end_picks_of_users(&mut self, preset: &str) {
        let outputs = &self.data.outputs;
        let uses = |output: &str| {
            let profile = outputs.get(output);
            profile.is_some_and(|p| p.preset.as_deref() == Some(preset))
        };
        self.picks.retain(|output, _| !uses(output));
    }

    /// Someone chose or changed it, so it stays.
    fn no_longer_tried(&mut self, preset: &str) {
        for pick in self.picks.values_mut() {
            pick.tried.take_if(|tried| tried == preset);
        }
    }

    fn correction(&self, profile: &Profile) -> Vec<Band> {
        self.data
            .preset_of(profile)
            .map_or_else(Vec::new, |p| p.bands.clone())
    }

    /// Dots are taste and stay put, except that an own preset brings its own
    /// and takes them along when nothing replaces it.
    fn switch(&mut self, output: &str, id: Option<&str>) {
        self.picks.remove(output);
        self.keep_from_removal(output);
        if let Some(id) = id {
            self.no_longer_tried(id);
        }
        let own = |p: Option<&Preset>| p.is_some_and(|p| p.kind == PresetKind::Own);
        let before = self.profile(output);
        let from_own = own(self.data.preset_of(&before));
        let to_own = own(id.and_then(|id| self.data.preset(id)));
        let taste = if to_own || (from_own && id.is_none()) {
            None
        } else {
            Some(self.data.effective(&before))
        };
        let preset = id.map(Into::into);
        self.set_profile(
            output,
            Profile {
                preset,
                taste,
                ..before
            },
        );
    }

    /// Make an own preset out of what the output plays now, with these bands.
    fn add_own(
        &mut self,
        output: &str,
        name: &str,
        unnamed: Unnamed,
        bands: Vec<Band>,
        original: Vec<Band>,
    ) -> String {
        let profile = self.profile(output);
        let source = self.data.preset_of(&profile);
        let mut preset = Preset {
            id: String::new(),
            kind: PresetKind::Own,
            name: String::new(),
            unnamed: Some(unnamed),
            version: None,
            credit: source.and_then(|p| p.credit.clone()),
            has_other_versions: None,
            based_on: source.and_then(|p| match p.kind {
                PresetKind::Headphones => Some(p.name.clone()),
                PresetKind::Own => p.based_on.clone(),
            }),
            bands,
            original,
            taste: Some(self.data.effective(&profile)),
            trial: false,
        };
        preset.set_own_name(name);
        self.tell_apart(&mut preset);
        let id = self.data.new_own_id();
        self.data.presets.push(Preset {
            id: id.clone(),
            ..preset
        });
        self.switch(output, Some(&id));
        id
    }

    fn set_profile(&mut self, output: &str, profile: Profile) {
        let profile = self.data.normal(profile);
        let before = self.profile(output);
        if profile.preset != before.preset {
            self.picks.remove(output);
        }
        if let Some(pick) = self
            .picks
            .get_mut(output)
            .filter(|_| profile.on != before.on)
        {
            pick.stays_off = !profile.on;
        }
        if profile != before {
            if (&profile.preset, profile.taste) != (&before.preset, before.taste) {
                self.output_changed(output);
            }
            self.data.outputs.insert(output.into(), profile);
            self.save();
        }
    }

    fn change_preset(&mut self, id: &str, change: impl FnOnce(&mut Preset)) {
        if let Some(p) = self.data.presets.iter_mut().find(|p| p.id == id) {
            change(p);
            self.preset_changed(id);
        }
    }

    /// Not for switching on or off.
    fn output_changed(&mut self, output: &str) {
        self.keep_from_removal(output);
        self.step.take_if(
            |step| matches!(&step.before, Before::Output { key, .. } if key.as_str() == output),
        );
    }

    /// Undoing the removal leaves this output alone from now on.
    fn keep_from_removal(&mut self, output: &str) {
        if let Some(removal) = &mut self.removal {
            removal.outputs.remove(output);
        }
    }

    fn preset_changed(&mut self, id: &str) {
        self.no_longer_tried(id);
        self.step
            .take_if(|step| matches!(&step.before, Before::Preset(p) if p.id == id));
        self.save();
    }

    fn undoable(&mut self, before: Before) -> UndoToken {
        let token = self.new_step();
        self.step = Some(Step { token, before });
        token
    }

    fn new_step(&mut self) -> UndoToken {
        self.tokens += 1;
        self.newest_step = UndoToken(self.tokens);
        self.newest_step
    }

    fn save(&mut self) {
        self.changed_despite_problem |= self.file_problem.is_some();
        if let Some(saver) = &self.saver {
            saver.shared.queue(self.data.clone());
        }
    }
}

#[derive(Default)]
struct Queue {
    /// Not in the file yet. Stays here when a write fails.
    unsaved: Option<Data>,
    due: Option<Instant>,
    closed: bool,
}

struct Shared {
    path: PathBuf,
    delay: Duration,
    queue: Mutex<Queue>,
    wake: Condvar,
    /// Held from taking the data to the end of the write, so an older state
    /// can't land last.
    writing: Mutex<Disk>,
    /// The last write didn't work.
    failed: AtomicBool,
    on_turned: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

/// How many files of others are kept.
const MAX_KEPT: usize = 5;

#[derive(Default)]
struct Disk {
    seen: Option<Seen>,
    /// What others had written there, set aside by this process, oldest first.
    kept: Vec<PathBuf>,
}

impl Disk {
    /// A second SONE, or a person, may have written the file since. Theirs is kept.
    fn replace(&mut self, path: &Path, bytes: Vec<u8>) -> Result<(), SoneError> {
        let theirs = match self.is_ours(path)? {
            true => None,
            false => Some(set_aside(path)?),
        };
        match write_atomic(path, &bytes) {
            Ok(written) => {
                let stamp = stamp_of(&written);
                self.seen = Some(Seen { stamp, bytes });
                if let Some(theirs) = theirs {
                    log::warn!("Something else changed the equalizer file; kept as {theirs:?}");
                    self.keep(theirs);
                }
                Ok(())
            }
            Err(e) => {
                // Better theirs than none, should SONE end now.
                if let Some(theirs) = theirs {
                    let _ = fs::rename(theirs, path);
                }
                Err(e)
            }
        }
    }

    fn is_ours(&self, path: &Path) -> Result<bool, SoneError> {
        let stamp = match fs::metadata(path) {
            Ok(m) => stamp_of(&m),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(true),
            Err(e) => return Err(e.into()),
        };
        let Some(seen) = &self.seen else {
            return Ok(false);
        };
        // A restored copy has another stamp.
        Ok(seen.stamp == stamp || seen.bytes == fs::read(path)?)
    }

    /// Two processes that take turns would fill the folder. What the other one wrote later has
    /// its earlier changes in it, but the first can be from someone else.
    fn keep(&mut self, theirs: PathBuf) {
        self.kept.push(theirs);
        if self.kept.len() > MAX_KEPT {
            let _ = fs::remove_file(self.kept.remove(1));
        }
    }
}

impl Shared {
    fn queue_guard(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn queue(&self, data: Data) {
        let mut q = self.queue_guard();
        q.unsaved = Some(data);
        q.due = Some(Instant::now() + self.delay);
        self.wake.notify_one();
    }

    /// True if this one worked and the last one didn't, or the other way round.
    fn write(&self) -> bool {
        let mut disk = self.writing.lock().unwrap_or_else(|p| p.into_inner());
        let data = {
            let mut q = self.queue_guard();
            q.due = None;
            q.unsaved.take()
        };
        let Some(data) = data else { return false };
        let saved = serde_json::to_vec_pretty(&data)
            .map_err(SoneError::from)
            .and_then(|json| disk.replace(&self.path, json));
        let failed = saved.is_err();
        if let Err(e) = saved {
            log::error!("Cannot save the equalizer file: {e}");
            self.queue_guard().unsaved.get_or_insert(data);
        }
        self.failed.swap(failed, Ordering::SeqCst) != failed
    }

    fn run(&self) {
        let mut q = self.queue_guard();
        while !q.closed {
            let left = q
                .due
                .map(|due| due.saturating_duration_since(Instant::now()));
            q = match left {
                None => self.wake.wait(q).unwrap_or_else(|p| p.into_inner()),
                Some(Duration::ZERO) => {
                    drop(q);
                    if self.write() {
                        if let Some(tell) = self.on_turned.get() {
                            tell();
                        }
                    }
                    self.queue_guard()
                }
                Some(left) => {
                    let woken = self.wake.wait_timeout(q, left);
                    woken.unwrap_or_else(|p| p.into_inner()).0
                }
            };
        }
    }
}

/// Writes in the background once changes stop for a moment.
struct Saver {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Saver {
    fn start(path: PathBuf, delay: Duration, seen: Option<Seen>) -> Self {
        let shared = Arc::new(Shared {
            path,
            delay,
            queue: Mutex::default(),
            wake: Condvar::new(),
            writing: Mutex::new(Disk {
                seen,
                ..Disk::default()
            }),
            failed: AtomicBool::new(false),
            on_turned: OnceLock::new(),
        });
        let thread = std::thread::Builder::new()
            .name("eq-saver".into())
            .spawn({
                let shared = Arc::clone(&shared);
                move || shared.run()
            })
            .map_err(|e| log::error!("Cannot start the equalizer saver: {e}"))
            .ok();
        Self { shared, thread }
    }
}

impl Drop for Saver {
    fn drop(&mut self) {
        self.shared.queue_guard().closed = true;
        self.shared.wake.notify_one();
        // `on_save_turned` may have been the last to hold the store: then this is that thread.
        let thread = self.thread.take();
        if let Some(thread) = thread.filter(|t| t.thread().id() != std::thread::current().id()) {
            let _ = thread.join();
        }
        self.shared.write();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eq::filter::Shape;
    use serde_json::json;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use tempfile::TempDir;

    const A: &str = "usb:1/0";
    const B: &str = "pci:2/0";
    const X: Taste = [3.0, 0.0, -1.5, 0.0, 2.0];
    const Y: Taste = [0.0, 4.0, 0.0, 0.5, 0.0];
    const FLAT: Taste = [0.0; 5];

    fn file(dir: &TempDir) -> PathBuf {
        dir.path().join("equalizer.json")
    }

    fn fresh() -> (TempDir, EqStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = EqStore::open(file(&dir));
        (dir, store)
    }

    fn reopen(dir: &TempDir, store: EqStore) -> EqStore {
        drop(store);
        EqStore::open(file(dir))
    }

    fn broken_files(dir: &Path) -> Vec<PathBuf> {
        fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.to_string_lossy().contains("equalizer.json.broken-"))
            .collect()
    }

    fn peak(freq: f64, gain: f64) -> Band {
        Band {
            shape: Shape::Peak,
            freq,
            gain,
            q: 1.0,
        }
    }

    #[test]
    fn used_means_some_output_has_something_set() {
        let (dir, mut store) = fresh();
        assert!(!store.is_used());
        store.name_output(A, "Headphones");
        store.remember_pcm(
            "hw:1",
            OutputId {
                key: A.into(),
                name: "Headphones".into(),
            },
        );
        store.set_taste(A, FLAT);
        assert!(!store.is_used());

        store.set_taste(B, X);
        assert!(store.is_used());
        store.flush();
        assert!(reopen(&dir, store).is_used());

        let (_dir, mut store) = fresh();
        store.set_on(A, false);
        assert!(store.is_used());
        store.set_on(A, true);
        assert!(!store.is_used());
        store.add_and_use(A, headphones("hd")).unwrap();
        assert!(store.is_used());
        store.use_preset(A, None).unwrap();
        assert!(!store.is_used());
    }

    #[test]
    fn an_output_never_set_starts_from_another() {
        let (dir, mut store) = fresh();
        store.name_output(A, "Headphones");
        store.add_and_use(A, hd650()).unwrap();
        store.set_taste(A, X);
        store.set_on(A, false);
        store.start_from(A, B);
        let copy = store.profile(B);
        assert_eq!((copy.on, copy.taste), (false, Some(X)));
        assert_eq!(copy.preset.as_deref(), Some("opra:hd650"));
        assert_eq!(copy.name, "");
        assert_eq!(store.outputs_using("opra:hd650").len(), 2);

        // Each keeps its own from here on, and a second start changes nothing.
        store.set_taste(A, Y);
        store.start_from(A, B);
        assert_eq!(store.profile(B).taste, Some(X));
        store.flush();
        assert_eq!(reopen(&dir, store).profile(B).taste, Some(X));
    }

    #[test]
    fn an_output_that_was_ever_set_does_not_start_from_another() {
        let (_dir, mut store) = fresh();
        store.set_taste(A, X);
        store.set_on(B, false);
        store.set_on(B, true);
        store.start_from(A, B);
        assert_eq!(store.profile(B), Profile::default());

        // Nor one that waits for a preset of its own.
        let (_dir, mut store) = fresh();
        store.set_taste(A, X);
        let ticket = store.begin_pick(B);
        store.start_from(A, B);
        assert_eq!(store.profile(B), Profile::default());
        assert!(store.finish_pick(ticket, Ok(hd650())).unwrap());
        assert_eq!(store.profile(B).taste, None);
    }

    #[test]
    fn nothing_starts_from_an_output_that_waits_for_a_preset() {
        let (_dir, mut store) = fresh();
        store.set_taste(A, X);
        let ticket = store.begin_pick(A);
        store.start_from(A, B);
        assert_eq!(store.profile(B), Profile::default());
        assert!(store.finish_pick(ticket, Ok(hd650())).unwrap());
        store.start_from(A, B);
        assert_eq!(store.profile(B).preset.as_deref(), Some("opra:hd650"));
    }

    #[test]
    fn the_jack_that_played_last_is_remembered() {
        let (dir, mut store) = fresh();
        assert_eq!(store.jack_of(B), None);
        store.remember_jack(B, Some("pci:2/0/[Out] Speaker"));
        store.remember_jack(B, Some("pci:2/0/[Out] Headphones"));
        store.flush();
        let mut store = reopen(&dir, store);
        assert_eq!(
            store.jack_of(B).as_deref(),
            Some("pci:2/0/[Out] Headphones")
        );

        // The card itself played since.
        store.remember_jack(B, None);
        store.flush();
        assert_eq!(reopen(&dir, store).jack_of(B), None);
    }

    #[test]
    fn nothing_starts_from_an_output_without_a_sound_or_with_a_tried_preset() {
        let (dir, mut store) = fresh();
        store.name_output(A, "Headphones");
        store.set_taste(A, FLAT);
        store.start_from(A, B);
        store.start_from("pci:9/0", B);
        assert!(store.outputs().all(|(key, _)| key != B));
        store.flush();
        assert!(!reopen(&dir, store).is_used());

        let (_dir, mut store) = fresh();
        let tried = Preset {
            trial: true,
            ..hd650()
        };
        store.add_and_use(A, tried).unwrap();
        store.start_from(A, B);
        assert_eq!(store.profile(B), Profile::default());
        store.add_and_use(A, hd650()).unwrap();
        store.start_from(A, B);
        assert_eq!(store.profile(B).preset.as_deref(), Some("opra:hd650"));
    }

    #[test]
    fn starting_from_another_output_ends_no_undo() {
        let (_dir, mut store) = fresh();
        store.set_taste(A, X);
        let undo = store.reset_taste(A);
        store.set_on(A, false);
        store.start_from(A, B);
        assert_eq!(store.undo_steps().works, [undo]);
        assert!(store.undo(undo));
    }

    fn hd650() -> Preset {
        let bands = vec![peak(100.0, 3.0), peak(3000.0, -2.0)];
        Preset {
            id: "opra:hd650".into(),
            kind: PresetKind::Headphones,
            name: "HD 650".into(),
            unnamed: None,
            version: Some("2020".into()),
            credit: Some(Credit {
                maker: "oratory1990".into(),
                measured_by: None,
                link: Some("https://example.org/hd650.pdf".into()),
                via_opra: true,
            }),
            has_other_versions: None,
            based_on: None,
            original: bands.clone(),
            bands,
            taste: None,
            trial: false,
        }
    }

    fn headphones(id: &str) -> Preset {
        Preset {
            id: id.into(),
            ..hd650()
        }
    }

    fn trial(id: &str) -> Preset {
        Preset {
            trial: true,
            ..headphones(id)
        }
    }

    fn preset(store: &EqStore, id: &str) -> Preset {
        find(store, id).expect("preset is in the list")
    }

    #[track_caller]
    fn unnamed(p: &Preset) -> Option<Unnamed> {
        assert_eq!(p.name, "");
        p.unnamed
    }

    fn find(store: &EqStore, id: &str) -> Option<Preset> {
        store.presets().into_iter().find(|p| p.id == id)
    }

    fn ids(store: &EqStore) -> Vec<String> {
        store.presets().into_iter().map(|p| p.id).collect()
    }

    fn with_dots(bands: &[Band], dots: &Taste) -> Vec<Band> {
        [bands, &taste_bands(dots)].concat()
    }

    #[test]
    fn a_new_output_changes_nothing() {
        let (_dir, store) = fresh();
        let p = store.profile(A);
        assert!(p.on);
        assert_eq!((p.preset, p.taste), (None, None));
        assert_eq!(store.effective_taste(A), FLAT);
        assert!(store.bands_for(A).is_empty());
    }

    #[test]
    fn bands_are_the_correction_then_the_dots() {
        let (_dir, mut store) = fresh();
        store.set_taste(A, X);
        store.add_and_use(A, hd650()).unwrap();
        assert_eq!(store.bands_for(A), with_dots(&hd650().bands, &X));
        assert!(store.bands_for(B).is_empty());

        store.set_on(A, false);
        assert!(store.bands_for(A).is_empty());
        assert_eq!(store.effective_taste(A), X);
        store.set_on(A, true);
        assert_eq!(store.bands_for(A), with_dots(&hd650().bands, &X));
    }

    #[test]
    fn dots_are_clamped_and_rounded() {
        let (_dir, mut store) = fresh();
        store.set_taste(A, [12.0, -99.0, 1.3, 1.2, -0.1]);
        assert_eq!(store.effective_taste(A), [10.0, -10.0, 1.5, 1.0, 0.0]);
        store.set_taste(A, [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1.0, 0.0]);
        assert_eq!(store.effective_taste(A), [0.0, 0.0, 0.0, 1.0, 0.0]);
    }

    #[test]
    fn picking_headphones_keeps_the_dots() {
        let (_dir, mut store) = fresh();
        store.set_taste(A, X);
        store.add_and_use(A, hd650()).unwrap();
        assert_eq!(store.effective_taste(A), X);
        store.add_and_use(A, headphones("opra:other")).unwrap();
        assert_eq!(store.effective_taste(A), X);
        store.use_preset(A, Some("opra:hd650")).unwrap();
        assert_eq!(store.effective_taste(A), X);
        store.use_preset(A, None).unwrap();
        assert_eq!(store.effective_taste(A), X);
    }

    #[test]
    fn the_same_headphones_come_back_with_edits() {
        let (_dir, mut store) = fresh();
        let edited = vec![peak(200.0, 1.0)];
        store.add_and_use(A, hd650()).unwrap();
        store.edit_bands(A, edited.clone()).unwrap();
        store.use_preset(A, None).unwrap();
        store.add_and_use(B, hd650()).unwrap();
        assert_eq!(store.bands_for(B), edited);
        assert_eq!(preset(&store, "opra:hd650").original, hd650().bands);
        assert_eq!(store.presets().len(), 1);
    }

    #[test]
    fn an_unknown_preset_changes_nothing() {
        let (_dir, mut store) = fresh();
        store.set_taste(A, X);
        let undo = store.reset_taste(A);
        assert_eq!(
            store.use_preset(A, Some("opra:gone")),
            Err(EqError::UnknownPreset)
        );
        assert_eq!(store.profile(A).preset, None);
        assert!(store.undo(undo));
    }

    #[test]
    fn own_presets_sound_the_same_everywhere() {
        let (_dir, mut store) = fresh();
        store.set_taste(A, X);
        let id = store.save_own(A, "Evening");
        store.set_taste(B, Y);
        let undo = store.use_preset(B, Some(&id)).unwrap();
        assert_eq!(store.effective_taste(B), X);
        assert_eq!(store.profile(B).taste, None);
        assert!(store.undo(undo));
        assert_eq!(store.effective_taste(B), Y);
        assert_eq!(store.profile(B).preset, None);
    }

    #[test]
    fn picking_the_own_preset_in_use_resets_its_dots() {
        let (_dir, mut store) = fresh();
        store.set_taste(A, X);
        let id = store.save_own(A, "Evening");
        store.set_taste(A, Y);
        let undo = store.use_preset(A, Some(&id)).unwrap();
        assert_eq!(store.effective_taste(A), X);
        assert!(store.undo(undo));
        assert_eq!(store.effective_taste(A), Y);
    }

    #[test]
    fn going_on_with_the_preset_in_use_keeps_its_dots() {
        let (_dir, mut store) = fresh();
        let own = store.save_own(A, "Mine");
        store.set_taste(A, X);
        for on in [true, false] {
            store.set_on(A, on);
            store.resume_preset(A, Some(&own)).unwrap();
            let profile = store.profile(A);
            assert_eq!((profile.on, profile.taste), (true, Some(X)));
        }

        // Another one is in use by now, but has the same dots.
        store.add_and_use(A, hd650()).unwrap();
        store.resume_preset(A, Some(&own)).unwrap();
        assert_eq!(store.profile(A).preset.as_ref(), Some(&own));
        assert_eq!(store.effective_taste(A), X);

        // Dots that weren't moved still follow the preset.
        store.set_taste(A, store.preset(&own).unwrap().taste.unwrap());
        store.resume_preset(A, Some(&own)).unwrap();
        assert_eq!(store.profile(A).taste, None);

        // No preset doesn't switch on.
        store.set_on(B, false);
        store.resume_preset(B, None).unwrap();
        assert!(!store.profile(B).on);

        assert_eq!(
            store.resume_preset(A, Some("gone")),
            Err(EqError::UnknownPreset)
        );
        assert_eq!(store.profile(A).preset, Some(own));
    }

    #[test]
    fn going_on_with_a_preset_keeps_an_undo_that_still_fits() {
        for on in [true, false] {
            let (_dir, mut store) = fresh();
            store.add_and_use(B, hd650()).unwrap();
            let own = store.save_own(A, "Mine");
            store.set_taste(A, X);
            store.set_on(A, on);

            let undo = store.remove("opra:hd650").unwrap();
            store.resume_preset(A, Some(&own)).unwrap();
            let after = store.profile(A);
            assert!(store.undo(undo));
            assert_eq!(store.profile(B).preset.as_deref(), Some("opra:hd650"));
            assert_eq!(store.profile(A), after);
        }

        // Nothing changes here, so the output's own step still fits.
        let (_dir, mut store) = fresh();
        store.set_taste(A, X);
        let undo = store.reset_taste(A);
        store.resume_preset(A, None).unwrap();
        assert!(store.undo(undo));

        // Nor when that only switches the output on.
        let (_dir, mut store) = fresh();
        let own = store.save_own(A, "Mine");
        store.set_taste(A, X);
        store.set_on(A, false);
        let undo = store.reset_taste(A);
        store.resume_preset(A, Some(&own)).unwrap();
        assert!(store.undo(undo));
        assert!(store.profile(A).on);
        assert_eq!(store.effective_taste(A), X);

        // Here it doesn't, as the output uses another preset.
        let undo = store.use_preset(A, None).unwrap();
        store.resume_preset(A, Some(&own)).unwrap();
        let after = store.profile(A);
        assert!(!store.undo(undo));
        assert_eq!(store.profile(A), after);
    }

    #[test]
    fn going_on_with_a_tried_preset_keeps_it() {
        let (_dir, mut store) = fresh();
        store.add_and_use(A, trial("opra:a")).unwrap();
        store.resume_preset(A, Some("opra:a")).unwrap();
        assert!(!preset(&store, "opra:a").trial);
    }

    #[test]
    fn leaving_an_own_preset_centres_the_dots() {
        for moved in [false, true] {
            let (_dir, mut store) = fresh();
            store.set_taste(A, X);
            store.save_own(A, "Evening");
            if moved {
                store.set_taste(A, Y);
            }
            let before = store.effective_taste(A);
            let undo = store.use_preset(A, None).unwrap();
            assert_eq!(store.effective_taste(A), FLAT);
            assert!(store.undo(undo));
            assert_eq!(store.effective_taste(A), before);
        }
    }

    #[test]
    fn picking_headphones_after_an_own_preset_keeps_its_dots() {
        let (_dir, mut store) = fresh();
        store.set_taste(A, X);
        let id = store.save_own(A, "Evening");
        store.add_and_use(A, hd650()).unwrap();
        assert_eq!(store.effective_taste(A), X);
        assert_eq!(store.profile(A).taste, Some(X));

        store.use_preset(A, Some(&id)).unwrap();
        store.set_taste(A, Y);
        store.use_preset(A, Some("opra:hd650")).unwrap();
        assert_eq!(store.effective_taste(A), Y);
    }

    #[test]
    fn updating_reaches_other_outputs_unless_moved_there() {
        const C: &str = "bt:3";
        let (_dir, mut store) = fresh();
        let id = store.save_own(A, "Evening");
        for output in [B, C] {
            store.use_preset(output, Some(&id)).unwrap();
        }
        store.set_taste(C, Y);
        store.set_taste(A, X);
        store.update_own(A).unwrap();
        assert_eq!(preset(&store, &id).taste, Some(X));
        assert_eq!(store.profile(A).taste, None);
        assert_eq!(store.effective_taste(B), X);
        assert_eq!(store.effective_taste(C), Y);
    }

    #[test]
    fn only_own_presets_can_be_updated() {
        let (_dir, mut store) = fresh();
        assert_eq!(store.update_own(A), Err(EqError::NotOwn));
        store.add_and_use(A, hd650()).unwrap();
        store.set_taste(A, X);
        assert_eq!(store.update_own(A), Err(EqError::NotOwn));
        assert_eq!(preset(&store, "opra:hd650").taste, None);
        assert_eq!(store.effective_taste(A), X);
    }

    #[test]
    fn dots_moved_back_count_as_not_moved() {
        let (_dir, mut store) = fresh();
        store.set_taste(A, X);
        let id = store.save_own(A, "Evening");
        store.use_preset(B, Some(&id)).unwrap();
        store.set_taste(B, Y);
        assert_eq!(store.profile(B).taste, Some(Y));
        store.set_taste(B, X);
        assert_eq!(store.profile(B).taste, None);

        // An update that lands on B's moved dots makes B follow again.
        store.set_taste(B, Y);
        store.set_taste(A, Y);
        store.update_own(A).unwrap();
        assert_eq!(store.profile(B).taste, None);

        store.use_preset(A, None).unwrap();
        store.set_taste(A, X);
        store.set_taste(A, FLAT);
        assert_eq!(store.profile(A).taste, None);
    }

    #[test]
    fn resetting_goes_back_to_what_the_output_follows() {
        let (_dir, mut store) = fresh();
        store.set_taste(A, X);
        let undo = store.reset_taste(A);
        assert_eq!(store.effective_taste(A), FLAT);
        assert!(store.undo(undo));
        assert_eq!(store.effective_taste(A), X);

        store.save_own(A, "Evening");
        store.set_taste(A, Y);
        store.reset_taste(A);
        assert_eq!(store.effective_taste(A), X);
    }

    #[test]
    fn saving_does_not_change_the_sound() {
        let (_dir, mut store) = fresh();
        store.set_taste(A, X);
        let before = store.bands_for(A);
        let plain = store.save_own(A, "Dots only");
        assert_eq!(store.bands_for(A), before);
        assert!(preset(&store, &plain).bands.is_empty());

        store.add_and_use(A, hd650()).unwrap();
        let before = store.bands_for(A);
        let first = store.save_own(A, "  Mine ");
        assert_eq!(store.bands_for(A), before);
        let own = preset(&store, &first);
        assert_eq!(own.kind, PresetKind::Own);
        assert_eq!(own.name, "Mine");
        assert_eq!(own.based_on.as_deref(), Some("HD 650"));
        assert_eq!(own.credit, hd650().credit);
        assert_eq!(own.original, own.bands);

        store.set_taste(A, Y);
        let before = store.bands_for(A);
        let second = store.save_own(A, "Copy");
        assert_eq!(store.bands_for(A), before);
        let copy = preset(&store, &second);
        assert_eq!(copy.based_on.as_deref(), Some("HD 650"));
        assert_eq!(copy.credit, hd650().credit);
        assert_eq!(preset(&store, &first).taste, Some(X));
    }

    #[test]
    fn trying_versions_does_not_fill_the_list() {
        let (dir, mut store) = fresh();
        store.add_and_use(B, headphones("opra:before")).unwrap();
        store.use_preset(B, None).unwrap();

        store.add_and_use(A, trial("opra:before")).unwrap();
        store.add_and_use(A, trial("opra:edited")).unwrap();
        store.edit_bands(A, vec![peak(50.0, 1.0)]).unwrap();
        for id in ["opra:1", "opra:2", "opra:3"] {
            store.add_and_use(A, trial(id)).unwrap();
        }
        assert!(preset(&store, "opra:3").trial);
        store.end_trial();
        assert_eq!(ids(&store), ["opra:before", "opra:edited", "opra:3"]);
        assert!(store.presets().iter().all(|p| !p.trial));

        store.add_and_use(A, trial("opra:4")).unwrap();
        store.add_and_use(A, trial("opra:5")).unwrap();
        let store = reopen(&dir, store);
        assert_eq!(
            ids(&store),
            ["opra:before", "opra:edited", "opra:3", "opra:5"]
        );
        assert!(!preset(&store, "opra:5").trial);
        assert_eq!(store.profile(A).preset.as_deref(), Some("opra:5"));
    }

    /// Someone compares for A. SONE plays on B for a while, as when Bluetooth drops.
    #[test]
    fn only_the_version_in_use_when_leaving_stays() {
        let (_dir, mut store) = fresh();
        store.add_and_use(A, trial("opra:a")).unwrap();
        store.set_taste(B, X);
        store.use_preset(B, None).unwrap();
        store.add_and_use(A, trial("opra:b")).unwrap();
        store.end_trial();
        assert_eq!(ids(&store), ["opra:b"]);
        assert_eq!(store.profile(A).preset.as_deref(), Some("opra:b"));
        assert_eq!(store.profile(B).preset, None);

        // The view is left before A is back.
        let (_dir, mut store) = fresh();
        store.add_and_use(A, trial("opra:a")).unwrap();
        store.add_and_use(A, trial("opra:b")).unwrap();
        store.add_and_use(B, headphones("opra:there")).unwrap();
        store.end_trial();
        assert_eq!(ids(&store), ["opra:b", "opra:there"]);
        assert!(store.presets().iter().all(|p| !p.trial));
        assert_eq!(store.profile(A).preset.as_deref(), Some("opra:b"));
        assert_eq!(store.profile(B).preset.as_deref(), Some("opra:there"));
    }

    #[test]
    fn choosing_a_tried_preset_for_good_keeps_it() {
        let (_dir, mut store) = fresh();
        store.add_and_use(A, trial("opra:1")).unwrap();
        store.add_and_use(A, headphones("opra:1")).unwrap();
        store.use_preset(A, None).unwrap();
        store.end_trial();
        assert_eq!(ids(&store), ["opra:1"]);
    }

    #[test]
    fn undo_never_returns_to_a_dropped_trial() {
        let (_dir, mut store) = fresh();
        store.add_and_use(A, trial("opra:1")).unwrap();
        let undo = store.use_preset(A, None).unwrap();
        store.end_trial();
        assert!(!store.undo(undo));
        assert_eq!(store.profile(A).preset, None);
    }

    #[test]
    fn edits_reach_every_output_and_can_be_undone() {
        let (_dir, mut store) = fresh();
        let edited = vec![peak(200.0, 1.0)];
        store.add_and_use(A, hd650()).unwrap();
        store.add_and_use(B, hd650()).unwrap();
        store.edit_bands(A, edited.clone()).unwrap();
        assert_eq!(store.bands_for(A), edited);
        assert_eq!(store.bands_for(B), edited);

        let undo = store.undo_edits("opra:hd650").unwrap();
        assert_eq!(store.bands_for(A), hd650().bands);
        assert_eq!(store.bands_for(B), hd650().bands);
        assert!(store.undo(undo));
        assert_eq!(store.bands_for(B), edited);

        assert_eq!(store.undo_edits("gone"), Err(EqError::UnknownPreset));
    }

    #[test]
    fn a_correction_from_nothing_becomes_an_own_preset() {
        let (_dir, mut store) = fresh();
        store.set_taste(A, X);
        store.edit_bands(A, vec![]).unwrap();
        assert!(store.presets().is_empty());

        store.edit_bands(A, vec![peak(200.0, 1.0)]).unwrap();
        let id = store.profile(A).preset.unwrap();
        let own = preset(&store, &id);
        assert_eq!(own.kind, PresetKind::Own);
        assert_eq!(unnamed(&own), Some(Unnamed::CustomCorrection));
        assert!(own.original.is_empty());
        assert_eq!(own.taste, Some(X));
        assert_eq!(store.bands_for(A), with_dots(&[peak(200.0, 1.0)], &X));
        assert_eq!(store.undo_edits(&id), Err(EqError::NoOriginal));

        store.edit_bands(A, vec![peak(300.0, 1.0)]).unwrap();
        assert_eq!(ids(&store), [id]);
    }

    #[test]
    fn unusable_bands_are_refused() {
        let (_dir, mut store) = fresh();
        store.add_and_use(A, hd650()).unwrap();
        let undo = store.use_preset(A, Some("opra:hd650")).unwrap();
        let too_many = EqError::TooManyBands { max: 32 };
        for (bands, error) in [
            (vec![peak(100.0, 1.0); 33], too_many),
            (vec![peak(100.0, 31.0)], EqError::BandOutOfRange),
            (vec![peak(f64::NAN, 1.0)], EqError::BandOutOfRange),
        ] {
            assert_eq!(store.edit_bands(A, bands.clone()), Err(error.clone()));
            let bad = Preset {
                bands: bands.clone(),
                ..headphones("opra:bad")
            };
            assert_eq!(store.add_and_use(A, bad), Err(error.clone()));
            let bad = Preset {
                original: bands,
                ..headphones("opra:bad")
            };
            assert_eq!(store.add_and_use(A, bad), Err(error));
        }
        assert_eq!(store.presets(), [hd650()]);
        assert_eq!(store.profile(A).preset.as_deref(), Some("opra:hd650"));
        assert!(store.undo(undo));
        store.edit_bands(A, vec![peak(100.0, 1.0); 32]).unwrap();
    }

    #[test]
    fn pasted_presets_get_an_id_and_the_current_dots() {
        let (_dir, mut store) = fresh();
        store.set_taste(A, X);
        let pasted = Preset {
            id: String::new(),
            kind: PresetKind::Own,
            name: " ".into(),
            ..hd650()
        };
        store.add_and_use(A, pasted.clone()).unwrap();
        store.add_and_use(A, pasted).unwrap();
        assert_eq!(ids(&store), ["own:1", "own:2"]);
        let own = preset(&store, "own:2");
        assert_eq!(own.name, "My preset 2");
        assert_eq!(own.taste, Some(X));
        assert_eq!(store.bands_for(A), with_dots(&hd650().bands, &X));
    }

    #[test]
    fn removing_sets_no_preset_and_undo_restores_both() {
        let (_dir, mut store) = fresh();
        store.set_taste(A, X);
        let own = store.save_own(A, "Evening");
        store.use_preset(B, Some(&own)).unwrap();
        store.set_taste(B, Y);
        store.add_and_use("c", hd650()).unwrap();
        store.set_taste("c", Y);
        let (presets, a, b) = (store.presets(), store.profile(A), store.profile(B));

        let undo = store.remove(&own).unwrap();
        assert_eq!(ids(&store), ["opra:hd650"]);
        for output in [A, B] {
            assert_eq!(store.profile(output).preset, None);
            assert!(store.bands_for(output).is_empty());
        }
        // Another output's change doesn't get in the way, and its new preset gets a new id.
        let newer = store.save_own("d", "Other");
        assert_ne!(newer, own);
        assert!(store.undo(undo));
        assert_eq!(store.presets()[..2], presets[..]);
        assert_eq!((store.profile(A), store.profile(B)), (a, b));

        store.remove("opra:hd650").unwrap();
        assert_eq!(store.profile("c").preset, None);
        assert_eq!(store.effective_taste("c"), Y);
        assert_eq!(store.remove("opra:hd650"), Err(EqError::UnknownPreset));
    }

    #[test]
    fn removed_ids_are_not_used_again() {
        let (dir, mut store) = fresh();
        let first = store.save_own(A, "One");
        store.remove(&first).unwrap();
        let mut store = reopen(&dir, store);
        assert_ne!(store.save_own(A, "Two"), first);
    }

    #[test]
    fn only_the_newest_undo_works() {
        let (_dir, mut store) = fresh();
        store.set_taste(A, X);
        store.set_taste(B, Y);
        let older = store.reset_taste(A);
        let newer = store.reset_taste(B);
        assert!(!store.undo(older));
        assert!(store.undo(newer));
        assert!(!store.undo(newer));
        assert_eq!(store.effective_taste(A), FLAT);
        assert_eq!(store.effective_taste(B), Y);
    }

    #[test]
    fn a_later_change_ends_the_undo() {
        type Change = fn(&mut EqStore);
        let on_the_output: [Change; 5] = [
            |s| s.set_taste(A, Y),
            |s| s.edit_bands(A, vec![peak(60.0, 1.0)]).unwrap(),
            |s| s.add_and_use(A, hd650()).unwrap(),
            |s| drop(s.save_own(A, "New")),
            |s| {
                s.remove("own:1").unwrap();
            },
        ];
        for change in on_the_output {
            let (_dir, mut store) = fresh();
            store.save_own(A, "Evening");
            store.set_taste(A, X);
            let undo = store.reset_taste(A);
            change(&mut store);
            let after = (store.presets(), store.profile(A));
            assert!(!store.undo(undo));
            assert_eq!((store.presets(), store.profile(A)), after);
        }

        let on_the_preset: [Change; 4] = [
            |s| s.edit_bands(B, vec![peak(60.0, 1.0)]).unwrap(),
            |s| s.rename("own:1", "Night").unwrap(),
            |s| {
                s.set_taste(B, Y);
                s.update_own(B).unwrap()
            },
            |s| {
                s.remove("own:1").unwrap();
            },
        ];
        for change in on_the_preset {
            let (_dir, mut store) = fresh();
            store.add_and_use(A, hd650()).unwrap();
            let own = store.save_own(A, "Evening");
            store.use_preset(B, Some(&own)).unwrap();
            store.edit_bands(A, vec![peak(50.0, 2.0)]).unwrap();
            let undo = store.undo_edits(&own).unwrap();
            change(&mut store);
            let after = store.presets();
            assert!(!store.undo(undo));
            assert_eq!(store.presets(), after);
        }

        // It would return to a preset that isn't there any more.
        let (_dir, mut store) = fresh();
        let own = store.save_own(A, "Evening");
        let undo = store.use_preset(A, None).unwrap();
        let removal = store.remove(&own).unwrap();
        assert!(!store.undo(undo));
        assert!(store.undo(removal));
        assert_eq!(store.profile(A).preset, None);
    }

    #[test]
    fn unrelated_changes_keep_the_undo() {
        let (_dir, mut store) = fresh();
        store.save_own("c", "Evening");
        store.set_taste(A, X);
        let undo = store.reset_taste(A);
        store.set_taste(B, Y);
        store.add_and_use(B, hd650()).unwrap();
        store.name_output(A, "iFi");
        store.set_on(A, false);
        let removal = store.remove("own:1").unwrap();
        assert_eq!(store.undo_steps().works, [removal, undo]);
        assert!(store.undo(undo));
        assert_eq!(store.effective_taste(A), X);
        assert_eq!(store.profile(A).name, "iFi");
        assert!(!store.profile(A).on, "undoing doesn't switch");
        assert!(store.undo(removal));
        assert_eq!(store.undo_steps().works, []);
        assert_eq!(store.undo_steps().newest, removal);
    }

    /// `A` and `B` used it. What is done at `A` afterwards, and whether `A` gets it back.
    #[test]
    fn a_removal_can_be_undone_whatever_was_done_since() {
        type Change = fn(&mut EqStore);
        let changes: [(&str, Change, bool); 16] = [
            ("nothing", |_| (), true),
            ("off", |s| s.set_on(A, false), true),
            (
                "off and on",
                |s| {
                    s.set_on(A, false);
                    s.set_on(A, true);
                },
                true,
            ),
            ("a moved dot", |s| s.set_taste(A, X), false),
            (
                "a dot moved there and back",
                |s| {
                    s.set_taste(A, X);
                    s.set_taste(A, FLAT);
                },
                false,
            ),
            (
                "reset, with nothing moved",
                |s| {
                    s.reset_taste(A);
                },
                true,
            ),
            (
                "another preset",
                |s| {
                    s.use_preset(A, Some("opra:hd650")).unwrap();
                },
                false,
            ),
            (
                "no preset",
                |s| {
                    s.use_preset(A, None).unwrap();
                },
                false,
            ),
            (
                "go on with no preset",
                |s| s.resume_preset(A, None).unwrap(),
                false,
            ),
            (
                "paste",
                |s| s.add_and_use(A, pasted("Pasted")).unwrap(),
                false,
            ),
            (
                "an adjustment",
                |s| s.edit_bands(A, vec![peak(60.0, 1.0)]).unwrap(),
                false,
            ),
            ("save", |s| drop(s.save_own(A, "Evening")), false),
            ("a pick that waits", |s| drop(s.begin_pick(A)), false),
            (
                "a pick that failed",
                |s| {
                    let ticket = s.begin_pick(A);
                    s.finish_pick(ticket, Err(EqError::PresetUnavailable))
                        .unwrap_err();
                },
                true,
            ),
            (
                "a trial that ended",
                |s| {
                    let ticket = s.begin_pick(A);
                    s.finish_pick(ticket, Ok(trial("opra:tried"))).unwrap();
                    s.end_trial();
                },
                false,
            ),
            (
                "undone again",
                |s| {
                    let undo = s.use_preset(A, Some("opra:hd650")).unwrap();
                    s.set_on(A, true);
                    assert!(s.undo(undo));
                },
                true,
            ),
        ];
        for (what, change, comes_back) in changes {
            let (_dir, mut store) = fresh();
            store.add_and_use("c", hd650()).unwrap();
            store.edit_bands("c", vec![peak(90.0, 2.0)]).unwrap();
            let own = store.save_own(A, "Evening");
            store.edit_bands(A, vec![peak(50.0, 2.0)]).unwrap();
            store.use_preset(B, Some(&own)).unwrap();
            store.set_taste(B, Y);
            let (removed, a, b) = (preset(&store, &own), store.profile(A), store.profile(B));

            let undo = store.remove(&own).unwrap();
            // Elsewhere, and as many as people like.
            let edits = store.undo_edits("opra:hd650").unwrap();
            store.set_taste("d", X);
            store.reset_taste("d");
            change(&mut store);
            let left = store.profile(A);
            assert!(!store.undo(edits), "{what}");
            assert!(store.undo_steps().works.contains(&undo), "{what}");
            assert!(store.undo(undo), "{what}");

            let back = preset(&store, &own);
            assert_eq!(
                (back.bands, back.original, back.taste),
                (removed.bands, removed.original, removed.taste),
                "{what}"
            );
            let name = if what == "save" {
                "Evening 2"
            } else {
                "Evening"
            };
            assert_eq!(back.name, name, "{what}");
            assert_eq!(store.profile(B), b, "{what}");
            let expected = if comes_back {
                Profile { on: left.on, ..a }
            } else {
                left
            };
            assert_eq!(store.profile(A), expected, "{what}");
            assert!(!store.undo(undo), "{what}");
        }
    }

    #[test]
    fn a_second_removal_replaces_the_first() {
        let (_dir, mut store) = fresh();
        let first = store.save_own(A, "One");
        let second = store.save_own(B, "Two");
        let older = store.remove(&first).unwrap();
        let newer = store.remove(&second).unwrap();
        assert_eq!(store.undo_steps().works, [newer]);
        assert!(!store.undo(older));
        assert!(store.undo(newer));
        assert_eq!(ids(&store).as_slice(), std::slice::from_ref(&second));
        assert_eq!(
            (store.profile(A).preset, store.profile(B).preset),
            (None, Some(second))
        );
    }

    /// The same headphones were picked again, which starts without the edits.
    #[test]
    fn a_removed_preset_that_is_there_again() {
        let (mine, newer) = (vec![peak(50.0, 2.0)], vec![peak(70.0, 3.0)]);
        for (edits_before, edits_after) in [(true, false), (false, true), (true, true)] {
            let (_dir, mut store) = fresh();
            for output in [A, B] {
                store.add_and_use(output, hd650()).unwrap();
            }
            store.set_taste(B, Y);
            if edits_before {
                store.edit_bands(A, mine.clone()).unwrap();
            }
            let undo = store.remove("opra:hd650").unwrap();
            store.add_and_use(A, trial("opra:hd650")).unwrap();
            if edits_after {
                store.edit_bands(A, newer.clone()).unwrap();
            }
            assert!(store.undo(undo));
            store.end_trial();

            let there = preset(&store, "opra:hd650");
            assert_eq!(there.bands, if edits_after { &newer[..] } else { &mine });
            assert_eq!(store.profile(A).preset.as_deref(), Some("opra:hd650"));
            assert_eq!(store.effective_taste(B), Y);
            if edits_before && edits_after {
                // Neither may get lost, and there is one entry for each version.
                let copy = preset(&store, "own:1");
                assert_eq!(
                    (copy.name.as_str(), &copy.based_on),
                    ("HD 650", &Some("HD 650".into()))
                );
                assert_eq!((copy.bands, copy.credit), (mine.clone(), hd650().credit));
                assert_eq!(store.bands_for(B), with_dots(&mine, &Y));
            } else {
                assert_eq!(ids(&store), ["opra:hd650"]);
                assert_eq!(store.profile(B).preset.as_deref(), Some("opra:hd650"));
            }
        }
    }

    /// A pick that is on its way takes out what was only being tried, but not what came back.
    #[test]
    fn a_waiting_pick_leaves_what_came_back() {
        let (_dir, mut store) = fresh();
        store.add_and_use(A, hd650()).unwrap();
        let undo = store.remove("opra:hd650").unwrap();
        store.add_and_use(A, trial("opra:hd650")).unwrap();
        let ticket = store.begin_pick(A);
        store.end_trial();
        assert!(store.undo(undo));
        assert_eq!(
            store.finish_pick(ticket, Ok(headphones("opra:new"))),
            Ok(true)
        );
        assert_eq!(ids(&store), ["opra:hd650", "opra:new"]);
    }

    /// Long sequences of whatever people can do. Undoing a removal always brings the preset
    /// back, and nothing but a removal takes one away that someone made.
    #[test]
    fn whatever_is_done_a_removed_preset_comes_back() {
        struct Removed {
            token: UndoToken,
            preset: Preset,
            /// What used it, as long as nothing else was chosen or changed there.
            outputs: BTreeMap<String, Profile>,
        }
        struct Other {
            token: UndoToken,
            /// What the removal before it would have brought back there.
            held: Option<(UndoToken, String, Profile)>,
        }
        let is_made = |p: &Preset| p.kind == PresetKind::Own || p.bands != p.original;
        let sound = |p: &Profile| (p.preset.clone(), p.taste);
        fn base(name: &str) -> &str {
            name.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ')
        }
        let outputs = ["a", "b", "c"];
        let models = ["opra:1", "opra:2"];
        let (mut undone, mut copies, mut others) = (0, 0, 0);
        for seed in 1..=150u64 {
            let mut random = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let mut pick = |n: usize| {
                random ^= random << 13;
                random ^= random >> 7;
                random ^= random << 17;
                (random >> 33) as usize % n
            };
            let (_dir, mut store) = fresh();
            let mut removed: Option<Removed> = None;
            let mut other: Option<Other> = None;
            let mut waiting: BTreeMap<&str, Ticket> = BTreeMap::new();
            for step in 0..400 {
                let o = outputs[pick(3)];
                let what = pick(20);
                let context = format!("seed {seed}, step {step}, {what} at {o}");
                let all = store.presets();
                let some = (!all.is_empty()).then(|| all[pick(all.len())].id.clone());
                let before = outputs.map(|o| store.profile(o));
                let held = removed
                    .as_ref()
                    .and_then(|r| Some((r.token, o.to_string(), r.outputs.get(o)?.clone())));
                let bands = vec![peak(100.0 + pick(5) as f64, 1.0); 1 + pick(2)];
                let taste = [pick(4) as f64, 0.0, 0.0, 0.0, 0.0];
                let mut token = None;
                let mut chosen = false;
                let mut taken = None;
                match what {
                    0 | 1 => store.set_on(o, pick(2) == 0),
                    2 | 3 => store.set_taste(o, taste),
                    4 => token = Some(store.reset_taste(o)),
                    5 | 6 => {
                        let id = some.as_deref().filter(|_| pick(4) > 0);
                        token = Some(store.use_preset(o, id).unwrap());
                        chosen = true;
                    }
                    7 => {
                        store.resume_preset(o, some.as_deref()).unwrap();
                        chosen = true;
                    }
                    8 => drop(waiting.insert(o, store.begin_pick(o))),
                    9 | 10 => {
                        let arrived = waiting.remove(o);
                        let ticket = arrived.unwrap_or_else(|| store.begin_pick(o));
                        let got = match pick(4) {
                            0 => Err(EqError::PresetUnavailable),
                            n => Ok(Preset {
                                trial: n == 1,
                                ..headphones(models[pick(5) / 4])
                            }),
                        };
                        chosen = store.finish_pick(ticket, got) == Ok(true);
                    }
                    11 => store.end_trial(),
                    12 | 13 => store.edit_bands(o, bands).unwrap(),
                    14 => {
                        let name = ["Evening", "", "HD 650"][pick(3)];
                        store.save_own(o, name);
                        chosen = true;
                    }
                    15 => drop(store.update_own(o)),
                    16 => token = some.and_then(|id| store.undo_edits(&id).ok()),
                    17 => {
                        if let Some(id) = some {
                            let _ = store.rename(&id, "Evening");
                        }
                    }
                    18 => {
                        if let Some(id) = some {
                            let preset = preset(&store, &id);
                            let users = outputs.iter().map(|o| (o.to_string(), store.profile(o)));
                            let users = users
                                .filter(|(_, p)| p.preset.as_ref() == Some(&id))
                                .collect();
                            let token = store.remove(&id).unwrap();
                            taken = Some(id);
                            removed = Some(Removed {
                                token,
                                preset,
                                outputs: users,
                            });
                        }
                    }
                    _ => {
                        if pick(2) == 0 {
                            if let Some(step) = other.take() {
                                let works = store.undo_steps().works.contains(&step.token);
                                assert_eq!(store.undo(step.token), works, "{context}");
                                if works {
                                    others += 1;
                                    if let (Some(r), Some((token, o, p))) =
                                        (&mut removed, step.held)
                                    {
                                        if r.token == token {
                                            r.outputs.insert(o, p);
                                        }
                                    }
                                }
                            }
                        } else if let Some(r) = removed.take() {
                            assert!(store.undo_steps().works.contains(&r.token), "{context}");
                            assert!(store.undo(r.token), "{context}");
                            undone += 1;
                            let there = find(&store, &r.preset.id).expect("it is back");
                            let back = if is_made(&r.preset) && there.bands != r.preset.bands {
                                copies += 1;
                                store.presets().pop().unwrap()
                            } else {
                                there
                            };
                            if is_made(&r.preset) {
                                assert_eq!(back.bands, r.preset.bands, "{context}");
                                assert!(back.name.starts_with(base(&r.preset.name)), "{context}");
                            }
                            for p in all.iter().filter(|p| is_made(p)) {
                                assert_eq!(preset(&store, &p.id).bands, p.bands, "{context}");
                            }
                            for (i, o) in outputs.iter().enumerate() {
                                let now = store.profile(o);
                                let expected = match r.outputs.get(*o) {
                                    Some(p) if !waiting_at(&store, o) => {
                                        (Some(back.id.clone()), p.taste)
                                    }
                                    _ => sound(&before[i]),
                                };
                                assert_eq!(sound(&now), expected, "{context}");
                            }
                        }
                        let on = outputs.map(|o| store.profile(o).on);
                        assert_eq!(on, before.clone().map(|p| p.on), "{context}");
                    }
                }
                if let Some(token) = token {
                    other = Some(Other {
                        token,
                        held: held.filter(|_| what != 16),
                    });
                }
                if let Some(r) = removed.as_mut().filter(|_| what < 18) {
                    for (i, output) in outputs.iter().enumerate() {
                        let is_chosen = chosen && *output == o;
                        if is_chosen || sound(&store.profile(output)) != sound(&before[i]) {
                            r.outputs.remove(*output);
                        }
                    }
                }

                let now = store.presets();
                for p in all
                    .iter()
                    .filter(|p| is_made(p) && taken.as_ref() != Some(&p.id))
                {
                    assert!(now.iter().any(|n| n.id == p.id), "{context}: {p:?} is lost");
                }
                for o in outputs {
                    let id = store.profile(o).preset;
                    assert!(id.is_none_or(|id| find(&store, &id).is_some()), "{context}");
                }
                let own = now.iter().filter(|p| p.kind == PresetKind::Own);
                let names: Vec<_> = own.map(|p| name_key(store.shown_name(p))).collect();
                let different: HashSet<_> = names.iter().collect();
                assert_eq!(different.len(), names.len(), "{context}: {names:?}");
            }
        }
        // It did try what it is about.
        assert!(
            undone > 200 && others > 200 && copies > 5,
            "{undone} {others} {copies}"
        );
    }

    fn waiting_at(store: &EqStore, output: &str) -> bool {
        store.picks.contains_key(output)
    }

    #[test]
    fn only_own_presets_can_be_renamed() {
        let (_dir, mut store) = fresh();
        store.add_and_use(A, hd650()).unwrap();
        assert_eq!(store.rename("opra:hd650", "Mine"), Err(EqError::NotOwn));
        assert_eq!(store.rename("gone", "Mine"), Err(EqError::UnknownPreset));
        assert_eq!(preset(&store, "opra:hd650").name, "HD 650");

        let own = store.save_own(A, " \t");
        assert_eq!(unnamed(&preset(&store, &own)), Some(Unnamed::MyPreset));
        store.rename(&own, " Evening ").unwrap();
        let renamed = preset(&store, &own);
        assert_eq!((renamed.name.as_str(), renamed.unnamed), ("Evening", None));
        store.rename(&own, "").unwrap();
        assert_eq!(unnamed(&preset(&store, &own)), Some(Unnamed::MyPreset));
    }

    #[test]
    fn names_have_something_to_see_and_nothing_hidden() {
        let (_dir, mut store) = fresh();
        let id = store.save_own(A, "Mine");
        let mut named = |name: &str| {
            store.rename(&id, name).unwrap();
            let p = preset(&store, &id);
            assert_eq!(p.unnamed.is_some(), p.name.is_empty());
            p.name
        };
        for nothing in [
            "\u{200b}",
            "\u{feff}",
            " \u{200b} \u{202e}",
            "\u{0}\r\n",
            "\u{200d}",
            "\u{200c}\u{200d} \u{200c}",
            "\u{fe0f}",
        ] {
            assert_eq!(named(nothing), "", "{nothing:?}");
        }
        for (name, clean) in [
            ("a\u{0}b\u{7f}\u{9b}", "ab"),
            ("a\nb\r\nc\td\u{2028}e", "a b c d e"),
            ("\u{202e}abc\u{202c}", "abc"),
            ("\u{200b} a\u{ad}\u{2066}b \u{feff}", "ab"),
        ] {
            assert_eq!(named(name), clean, "{name:?}");
        }
        for same in [
            "می\u{200c}خواهم",
            "क्\u{200d}ष",
            "👩\u{200d}🎤",
            "❤\u{fe0f}",
            "葛\u{e0100}",
            "Zoë + 日本  (2)",
        ] {
            assert_eq!(named(same), same);
        }
        // The first ones that count, not the first ones typed.
        let hidden = "\u{200b}".repeat(100);
        assert_eq!(named(&format!("{hidden}a")), "a");
        let joiners = "\u{200d}".repeat(100);
        assert_eq!(named(&format!("{joiners}a")), "");
    }

    #[test]
    fn a_name_is_what_someone_typed_or_which_one_to_show() {
        let (dir, mut store) = fresh();
        store.edit_bands(A, vec![peak(200.0, 1.0)]).unwrap();
        let id = store.profile(A).preset.unwrap();
        store.rename(&id, "  ").unwrap();
        let own = preset(&store, &id);
        assert_eq!(unnamed(&own), Some(Unnamed::CustomCorrection));
        let json = serde_json::to_value(&own).unwrap();
        assert_eq!(
            (&json["name"], &json["unnamed"]),
            (&"".into(), &"customCorrection".into())
        );

        // A preset's name goes into the file and into every message to the interface.
        store.rename(&id, &"ü".repeat(5000)).unwrap();
        assert_eq!(preset(&store, &id).name, "ü".repeat(100));

        store.rename(&id, "").unwrap();
        store.flush();
        assert_eq!(preset(&EqStore::open(file(&dir)), &id), preset(&store, &id));

        // Someone changed the file.
        let text = fs::read_to_string(file(&dir)).unwrap();
        for (from, to, expected) in [
            (r#""myPreset""#, "null", Some(Unnamed::MyPreset)),
            (r#""name": """#, r#""name": "Mine""#, None),
        ] {
            assert!(text.contains(from));
            fs::write(file(&dir), text.replace(from, to)).unwrap();
            assert_eq!(preset(&EqStore::open(file(&dir)), &id).unnamed, expected);
        }
    }

    fn names(store: &EqStore) -> Vec<String> {
        store.presets().into_iter().map(|p| p.name).collect()
    }

    fn pasted(name: &str) -> Preset {
        Preset {
            id: String::new(),
            kind: PresetKind::Own,
            name: name.into(),
            ..hd650()
        }
    }

    #[test]
    fn a_name_another_own_preset_has_gets_a_number() {
        let (_dir, mut store) = fresh();
        store.save_own(A, "Evening");
        store.save_own(A, " eVENING ");
        store.add_and_use(A, pasted("Evening")).unwrap();
        let renamed = store.save_own(A, "Night");
        store.rename(&renamed, "Evening").unwrap();
        assert_eq!(
            names(&store),
            ["Evening", "eVENING 2", "Evening 3", "Evening 4"]
        );

        // It goes on counting, but a number of its own isn't a count.
        store.save_own(A, "Evening 2");
        store.save_own(A, "HD 650");
        store.save_own(A, "HD 650");
        assert_eq!(names(&store)[4..], ["Evening 5", "HD 650", "HD 650 2"]);
        store.save_own(A, "Été");
        store.save_own(A, "ÉTÉ");
        assert_eq!(names(&store)[7..], ["Été", "ÉTÉ 2"]);
        store.save_own(A, "Sony 90");
        store.save_own(A, "Sony 90");
        assert_eq!(names(&store)[9..], ["Sony 90", "Sony 90 2"]);
    }

    #[test]
    fn a_free_number_is_used_again() {
        let (_dir, mut store) = fresh();
        store.save_own(A, "Evening");
        let second = store.save_own(A, "Evening");
        store.save_own(A, "Evening");
        store.remove(&second).unwrap();
        store.save_own(A, "Evening");
        assert_eq!(names(&store), ["Evening", "Evening 3", "Evening 2"]);
    }

    #[test]
    fn headphones_may_have_the_name_of_an_own_preset() {
        let (_dir, mut store) = fresh();
        store.add_and_use(A, hd650()).unwrap();
        store.save_own(A, "HD 650");
        store.add_and_use(A, headphones("autoeq:hd650")).unwrap();
        assert_eq!(names(&store), ["HD 650"; 3]);
    }

    #[test]
    fn presets_nobody_named_are_told_apart_in_any_language() {
        let (_dir, mut store) = fresh();
        store.set_default_names(DefaultNames {
            my_preset: "Mein Preset".into(),
            custom_correction: "Eigene Korrektur".into(),
        });
        let first = store.save_own(A, "");
        assert_eq!(unnamed(&preset(&store, &first)), Some(Unnamed::MyPreset));
        store.save_own(A, "");
        store.save_own(A, "mein preset");
        assert_eq!(names(&store), ["", "Mein Preset 2", "mein preset 3"]);

        // Nobody is asked for a name here.
        for output in ["c", "d"] {
            store.edit_bands(output, vec![peak(200.0, 1.0)]).unwrap();
        }
        assert_eq!(names(&store)[3..], ["", "Eigene Korrektur 2"]);
    }

    #[test]
    fn default_names_are_cleaned_too() {
        let (_dir, mut store) = fresh();
        store.save_own(A, "");
        store.edit_bands("c", vec![peak(200.0, 1.0)]).unwrap();
        store.set_default_names(DefaultNames {
            my_preset: format!("\u{202e}Mein\nPreset\u{200b}{}", "ü".repeat(5000)),
            custom_correction: " \u{200b}\n".into(),
        });
        store.save_own(A, "");
        store.edit_bands("d", vec![peak(200.0, 1.0)]).unwrap();
        assert_eq!(
            names(&store)[2..],
            [
                format!("Mein Preset{} 2", "ü".repeat(87)),
                "Custom correction 2".into()
            ]
        );
    }

    #[test]
    fn a_numbered_name_fits_too() {
        let (_dir, mut store) = fresh();
        let long = "ü".repeat(100);
        for _ in 0..10 {
            store.save_own(A, &long);
        }
        let all = names(&store);
        assert_eq!(all[1], format!("{} 2", "ü".repeat(98)));
        assert_eq!(all[9], format!("{} 10", "ü".repeat(97)));
        assert!(all.iter().all(|n| n.chars().count() == 100));

        // No space before the number's own, and no joiner without what it joins.
        for end in [" xx", "\u{200d}🎤x"] {
            let base = "a".repeat(97);
            store.save_own(A, &format!("{base}{end}"));
            let id = store.save_own(A, &format!("{base}{end}"));
            assert_eq!(preset(&store, &id).name, format!("{base} 2"));
            store.remove(&id).unwrap();
        }
    }

    #[test]
    fn renaming_to_its_own_name_changes_nothing() {
        let (_dir, mut store) = fresh();
        store.save_own(A, "Evening");
        let own = store.save_own(A, "Evening");
        let default = store.save_own(A, "");
        let before = store.presets();
        store.rename(&own, " Evening 2 ").unwrap();
        store.rename(&default, "My preset").unwrap();
        assert_eq!(store.presets(), before);

        store.rename(&own, "EVENING 2").unwrap();
        assert_eq!(names(&store), ["Evening", "EVENING 2", ""]);
    }

    #[test]
    fn undoing_a_removal_makes_no_second_one() {
        let (_dir, mut store) = fresh();
        for name in ["Evening", ""] {
            let own = store.save_own(A, name);
            let undo = store.remove(&own).unwrap();
            store.save_own(B, name);
            assert!(store.undo(undo));
            assert_eq!(store.profile(A).preset, Some(own));
        }
        assert_eq!(names(&store), ["Evening 2", "Evening", "My preset 2", ""]);
    }

    #[test]
    fn a_file_with_a_name_twice_stays_as_it_is() {
        let own = |id: &str, name: &str| {
            json!({ "id": id, "kind": "own", "name": name, "bands": [], "original": [],
                "taste": [0, 0, 0, 0, 0] })
        };
        let dir = tempfile::tempdir().unwrap();
        let pair = [own("own:1", "Evening"), own("own:2", "Evening")];
        let bytes = json!({ "version": 1, "presets": pair }).to_string();
        fs::write(file(&dir), &bytes).unwrap();
        let mut store = EqStore::open(file(&dir));
        store.flush();
        assert_eq!(names(&store), ["Evening", "Evening"]);
        store.rename("own:2", "Evening").unwrap();
        assert_eq!(names(&store), ["Evening", "Evening"]);
        store.flush();
        assert_eq!(fs::read_to_string(file(&dir)).unwrap(), bytes);

        store.save_own(A, "Evening");
        store.rename("own:2", "evening").unwrap();
        assert_eq!(names(&store), ["Evening", "evening 3", "Evening 2"]);
    }

    #[test]
    fn remembers_names_routes_and_devices() {
        let (dir, mut store) = fresh();
        let own = store.save_own(A, "Evening");
        store.use_preset(B, Some(&own)).unwrap();
        store.name_output(A, "iFi");
        store.name_output(B, "Laptop, Speakers");
        store.set_moved_to(Some("sink".into()));
        let pcm = OutputId {
            key: A.into(),
            name: "iFi".into(),
        };
        store.remember_pcm("front:4", pcm.clone());

        let mut store = reopen(&dir, store);
        let users = store.outputs_using(&own);
        let mut names: Vec<_> = users.into_iter().map(|o| o.name).collect();
        names.sort();
        assert_eq!(names, ["Laptop, Speakers", "iFi"]);
        assert_eq!(store.moved_to().as_deref(), Some("sink"));
        assert_eq!(store.pcm_of("front:4"), Some(pcm));
        assert_eq!(store.pcm_of("front:5"), None);
        store.set_moved_to(None);
        assert_eq!(reopen(&dir, store).moved_to(), None);
    }

    #[test]
    fn a_file_without_routes_and_one_with_more_are_read() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(file(&dir), r#"{"version":1,"fromLater":{"a":1}}"#).unwrap();
        let mut store = EqStore::open(file(&dir));
        assert!(store.file_problem().is_none());
        assert_eq!(store.device_behind("ee"), None);
        let device = OutputId {
            key: A.into(),
            name: "iFi".into(),
        };
        store.remember_device_behind("ee", device.clone());
        let store = reopen(&dir, store);
        assert_eq!(store.device_behind("ee"), Some(device));
        assert_eq!(store.device_behind("other"), None);
    }

    #[test]
    fn everything_survives_a_restart() {
        let (dir, mut store) = fresh();
        store.add_and_use(A, hd650()).unwrap();
        store.edit_bands(A, vec![peak(200.0, 1.0)]).unwrap();
        store.set_taste(A, X);
        store.save_own(A, "Evening");
        store.set_taste(A, Y);
        store.set_on(B, false);
        let before = (store.presets(), store.profile(A), store.profile(B));
        let store = reopen(&dir, store);
        assert_eq!(
            (store.presets(), store.profile(A), store.profile(B)),
            before
        );
    }

    #[test]
    fn an_unusable_note_about_other_versions_is_no_problem() {
        let (dir, mut store) = fresh();
        store.add_and_use(A, hd650()).unwrap();
        store.edit_bands(A, vec![peak(200.0, 1.0)]).unwrap();
        store.set_taste(A, X);
        store.flush();
        let before = (preset(&store, "opra:hd650"), store.profile(A));
        assert_eq!(before.0.has_other_versions, None);
        drop(store);
        let saved: serde_json::Value =
            serde_json::from_slice(&fs::read(file(&dir)).unwrap()).unwrap();
        for (value, expected) in [
            (Some(json!(true)), Some(true)),
            (Some(json!(false)), Some(false)),
            (None, None),
            (Some(json!(null)), None),
            (Some(json!("yes")), None),
            (Some(json!(1)), None),
            (Some(json!({"a": [1]})), None),
        ] {
            let mut json = saved.clone();
            let note = json["presets"][0].as_object_mut().unwrap();
            match value {
                Some(value) => note.insert("hasOtherVersions".into(), value),
                None => note.remove("hasOtherVersions"),
            };
            fs::write(file(&dir), json.to_string()).unwrap();
            let store = EqStore::open(file(&dir));
            let expected = Preset {
                has_other_versions: expected,
                ..before.0.clone()
            };
            assert_eq!(preset(&store, "opra:hd650"), expected);
            assert_eq!(store.profile(A), before.1);
            assert!(broken_files(dir.path()).is_empty());
        }
    }

    #[test]
    fn noting_other_versions_changes_nothing_else() {
        let (dir, mut store) = fresh();
        store.add_and_use(A, hd650()).unwrap();
        store.add_and_use(B, trial("opra:tried")).unwrap();
        store.add_and_use(B, headphones("opra:else")).unwrap();
        let note = |store: &mut EqStore, has| {
            store.note_other_versions(has, |id| id != "opra:else");
        };
        let noted = |store: &EqStore| {
            let presets = store.presets().into_iter();
            presets.map(|p| p.has_other_versions).collect::<Vec<_>>()
        };
        store.edit_bands(A, vec![peak(200.0, 1.0)]).unwrap();
        let undo = store.undo_edits("opra:hd650").unwrap();
        let ticket = store.begin_pick(B);
        note(&mut store, Some(true));
        assert_eq!(noted(&store), [Some(true), Some(true), None]);
        // Unknown is no news.
        note(&mut store, None);
        assert_eq!(noted(&store), [Some(true), Some(true), None]);
        assert!(preset(&store, "opra:tried").trial);
        assert_eq!(preset(&store, "opra:hd650").bands, hd650().bands);

        // What was done before can still be undone, and what is awaited still arrives.
        assert!(store.undo(undo));
        assert_eq!(
            preset(&store, "opra:hd650").bands,
            [peak(200.0, 1.0)],
            "the edits are back"
        );
        assert_eq!(preset(&store, "opra:hd650").has_other_versions, Some(true));
        assert_eq!(
            store.finish_pick(ticket, Ok(headphones("opra:new"))),
            Ok(true)
        );

        // Also for one that comes back.
        let removed = store.remove("opra:hd650").unwrap();
        note(&mut store, Some(false));
        assert!(store.undo(removed));
        assert_eq!(preset(&store, "opra:hd650").has_other_versions, Some(false));

        // It is saved without any other change.
        store.flush();
        note(&mut store, Some(true));
        let mut store = reopen(&dir, store);
        assert_eq!(preset(&store, "opra:hd650").has_other_versions, Some(true));

        // An own one has no versions.
        let own = store.save_own(A, "Mine");
        store.note_other_versions(Some(true), |_| true);
        assert_eq!(preset(&store, &own).has_other_versions, None);
    }

    #[test]
    fn flush_writes_the_last_change() {
        let (dir, mut store) = fresh();
        for i in 0..50 {
            store.set_taste(A, [f64::from(i % 20) / 2.0, 0.0, 0.0, 0.0, 0.5]);
        }
        store.flush();
        let again = EqStore::open(file(&dir));
        assert_eq!(again.effective_taste(A), [4.5, 0.0, 0.0, 0.0, 0.5]);
        let mode = fs::metadata(file(&dir)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let json: serde_json::Value =
            serde_json::from_slice(&fs::read(file(&dir)).unwrap()).unwrap();
        assert_eq!(json["version"], 1);
    }

    #[test]
    fn saves_by_itself() {
        let (dir, mut store) = fresh();
        store.set_taste(A, X);
        let deadline = Instant::now() + Duration::from_secs(60);
        while !file(&dir).exists() {
            assert!(Instant::now() < deadline, "nothing was saved");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(EqStore::open(file(&dir)).effective_taste(A), X);
    }

    #[test]
    fn an_older_state_never_lands_last() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = EqStore::open_with(file(&dir), Duration::ZERO);
        for i in 0..20 {
            let dots = [f64::from(i) / 2.0, 1.0, 0.0, 0.0, 0.0];
            store.set_taste(A, dots);
            // Flush while the thread is still writing what it took.
            let shared = &store.saver.as_ref().unwrap().shared;
            let deadline = Instant::now() + Duration::from_secs(60);
            while shared.queue_guard().unsaved.is_some() {
                assert!(Instant::now() < deadline, "the thread took nothing");
                std::thread::yield_now();
            }
            store.flush();
            assert_eq!(EqStore::open(file(&dir)).effective_taste(A), dots);
        }
    }

    #[test]
    fn dropping_the_store_saves_and_ends_the_thread() {
        let (dir, mut store) = fresh();
        store.set_taste(A, X);
        let shared = Arc::downgrade(&store.saver.as_ref().unwrap().shared);
        drop(store);
        assert!(shared.upgrade().is_none());
        assert_eq!(EqStore::open(file(&dir)).effective_taste(A), X);
    }

    #[test]
    fn a_failed_save_is_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("later").join("equalizer.json");
        let mut store = EqStore::open(path.clone());
        store.set_taste(A, X);
        store.flush();
        assert_eq!(store.effective_taste(A), X);
        assert!(!path.exists());

        fs::create_dir(path.parent().unwrap()).unwrap();
        store.set_on(B, false);
        store.flush();
        let again = EqStore::open(path);
        assert_eq!(again.effective_taste(A), X);
        assert!(!again.profile(B).on);
    }

    #[test]
    fn nothing_is_written_without_a_change() {
        let (dir, mut store) = fresh();
        store.set_on(A, true);
        store.set_taste(A, FLAT);
        store.set_moved_to(None);
        store.end_trial();
        drop(store);
        assert!(!file(&dir).exists());
    }

    #[test]
    fn a_corrupt_file_is_set_aside() {
        let contents: [&[u8]; 5] = [
            b"\xff\x00garbage",
            b"",
            b"[]",
            b"{}",
            br#"{"version":1,"presets":7}"#,
        ];
        for bytes in contents {
            let dir = tempfile::tempdir().unwrap();
            fs::write(file(&dir), bytes).unwrap();
            let mut store = EqStore::open(file(&dir));
            assert!(store.bands_for(A).is_empty());
            let kept = broken_files(dir.path());
            assert_eq!(kept.len(), 1);
            assert_eq!(fs::read(&kept[0]).unwrap(), bytes);
            let name = kept[0].file_name().unwrap().to_string_lossy();
            let name = name.into_owned();
            assert_eq!(store.file_problem(), Some(&FileProblem::SetAside { name }));

            store.set_taste(A, X);
            assert_eq!(reopen(&dir, store).effective_taste(A), X);
        }
    }

    fn assert_left_alone(dir: &TempDir, bytes: &[u8], problem: FileProblem, readable: impl Fn()) {
        let mut store = EqStore::open(file(dir));
        assert_eq!(store.file_problem(), Some(&problem));
        assert!(!store.changed_despite_problem());
        store.set_taste(A, X);
        store.flush();
        assert!(store.changed_despite_problem());
        assert!(!store.save_failed(), "it isn't going to try again");
        assert_eq!(store.effective_taste(A), X);
        drop(store);
        readable();
        assert_eq!(fs::read(file(dir)).unwrap(), bytes);
        assert!(broken_files(dir.path()).is_empty());
    }

    fn set_mode(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn an_unreadable_file_is_never_overwritten() {
        // Root can read everything.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let bytes = br#"{"version":1}"#;
        fs::write(file(&dir), bytes).unwrap();
        set_mode(&file(&dir), 0o000);
        assert_left_alone(&dir, bytes, FileProblem::Unreadable, || {
            set_mode(&file(&dir), 0o600)
        });
    }

    #[test]
    fn a_corrupt_file_that_cannot_be_moved_is_never_overwritten() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        fs::write(file(&dir), b"garbage").unwrap();
        set_mode(dir.path(), 0o500);
        let mut store = EqStore::open(file(&dir));
        assert_eq!(store.file_problem(), Some(&FileProblem::Unreadable));
        // Writing would work again from here on.
        set_mode(dir.path(), 0o700);
        store.set_taste(A, X);
        store.flush();
        assert_eq!(store.effective_taste(A), X);
        drop(store);
        assert_eq!(fs::read(file(&dir)).unwrap(), b"garbage");
    }

    #[test]
    fn a_newer_version_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = br#"{"version":2,"presets":{"shape":"unknown"}}"#;
        fs::write(file(&dir), bytes).unwrap();
        assert_left_alone(&dir, bytes, FileProblem::Newer, || ());
    }

    #[test]
    fn a_file_that_is_fine_is_no_problem() {
        let (dir, mut store) = fresh();
        assert_eq!(store.file_problem(), None);
        store.set_taste(A, X);
        let store = reopen(&dir, store);
        assert_eq!(store.file_problem(), None);
        assert!(!store.changed_despite_problem());
    }

    /// Everything that was set aside, oldest first.
    fn kept(dir: &TempDir) -> Vec<String> {
        let mut files = broken_files(dir.path());
        files.sort_by_key(|p| fs::metadata(p).unwrap().modified().unwrap());
        let read = |p: &PathBuf| fs::read_to_string(p).unwrap();
        files.iter().map(read).collect()
    }

    #[test]
    fn what_a_second_sone_saved_is_kept() {
        let (dir, mut first) = fresh();
        let mut second = EqStore::open(file(&dir));
        first.save_own(A, "Mine");
        first.flush();
        let of_first = fs::read_to_string(file(&dir)).unwrap();
        // It started when there was no file yet.
        second.save_own(A, "Other");
        second.flush();
        assert_eq!(kept(&dir), [of_first]);
        assert!(!second.save_failed());

        // One that has read a file which is replaced since.
        let mut third = EqStore::open(file(&dir));
        second.set_taste(B, X);
        second.flush();
        assert_eq!(kept(&dir).len(), 1, "its own file is no news");
        let of_second = fs::read_to_string(file(&dir)).unwrap();
        third.set_taste(B, Y);
        third.flush();
        assert_eq!(kept(&dir)[1..], [of_second]);
        assert_eq!(EqStore::open(file(&dir)).effective_taste(B), Y);
    }

    #[test]
    fn a_file_changed_by_hand_is_kept() {
        let (dir, mut store) = fresh();
        store.set_taste(A, X);
        store.flush();
        let text = fs::read_to_string(file(&dir)).unwrap();
        // In place, and with the same length.
        let edited = text.replace("3.0", "4.0");
        assert_ne!(edited, text);
        std::thread::sleep(Duration::from_millis(20));
        fs::write(file(&dir), &edited).unwrap();
        store.set_taste(A, Y);
        store.flush();
        assert_eq!(kept(&dir), [edited]);

        // Someone put the same file there again, or took it away.
        let copy = dir.path().join("copy");
        fs::copy(file(&dir), &copy).unwrap();
        fs::rename(&copy, file(&dir)).unwrap();
        store.set_taste(A, X);
        store.flush();
        fs::remove_file(file(&dir)).unwrap();
        store.set_taste(A, Y);
        drop(store);
        assert_eq!(kept(&dir).len(), 1);
        assert_eq!(EqStore::open(file(&dir)).effective_taste(A), Y);
    }

    #[test]
    fn two_that_take_turns_do_not_fill_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(file(&dir), r#"{"version":1}"#).unwrap();
        let mut stores = [0, 1].map(|_| EqStore::open(file(&dir)));
        let by_hand = r#"{"version":1,"lastOwn":7}"#;
        fs::write(file(&dir), by_hand).unwrap();
        for i in 0..100 {
            let taste = [f64::from(i % 20) / 2.0, 0.0, 0.0, 0.0, 1.0];
            for store in &mut stores {
                store.set_taste(A, taste);
                store.flush();
            }
            if i == 50 {
                stores[1].save_own(B, "Mine");
            }
        }
        let kept = kept(&dir);
        assert_eq!(kept.len(), 10);
        assert_eq!(kept[0], by_hand);
        assert!(kept[8].contains("Mine"), "the newest of each is there");
    }

    #[test]
    fn a_failed_save_leaves_the_file_of_another_one() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let (dir, mut store) = fresh();
        store.set_taste(A, X);
        store.flush();
        let theirs = r#"{"version":1,"lastOwn":7}"#;
        fs::write(file(&dir), theirs).unwrap();
        // The folder can't be written, and then the new file can't.
        set_mode(dir.path(), 0o500);
        store.set_taste(A, Y);
        store.flush();
        set_mode(dir.path(), 0o700);
        assert!(store.save_failed());
        let tmp = format!("equalizer.json.tmp-{}", std::process::id());
        fs::create_dir(dir.path().join(&tmp)).unwrap();
        store.flush();
        assert!(store.save_failed());
        assert_eq!(fs::read_to_string(file(&dir)).unwrap(), theirs);
        assert!(kept(&dir).is_empty());

        fs::remove_dir(dir.path().join(&tmp)).unwrap();
        store.flush();
        assert!(!store.save_failed());
        assert_eq!(kept(&dir), [theirs]);
    }

    #[test]
    fn hand_edited_values_are_checked() {
        let good = r#"{"shape":"peak","freq":100,"gain":3,"q":1}"#;
        let many = vec![good; 40].join(",");
        let json = format!(
            r#"{{"version":1,
            "outputs":{{
                "a":{{"name":"A","on":true,"preset":"own:7","taste":[99,0.26,0,0,0]}},
                "b":{{"name":"B","on":true,"preset":"opra:gone","taste":null}}}},
            "presets":[
                {{"id":"own:7","kind":"own","name":"Mine","bands":[{good},
                    {{"shape":"peak","freq":4,"gain":3,"q":1}},
                    {{"shape":"peak","freq":100,"gain":31,"q":1}},
                    {{"shape":"peak","freq":100,"gain":3,"q":0}},
                    {{"shape":"peak","freq":null,"gain":3,"q":1}},
                    {{"shape":"triangle","freq":100,"gain":3,"q":1}}],"original":[]}},
                {{"id":"own:7","kind":"own","name":"Twice","bands":[],"original":[]}},
                {{"id":"opra:many","kind":"headphones","name":"Many","bands":[{many}],"original":[{many}]}}]}}"#
        );
        let dir = tempfile::tempdir().unwrap();
        fs::write(file(&dir), json).unwrap();
        let mut store = EqStore::open(file(&dir));
        assert!(broken_files(dir.path()).is_empty());
        assert_eq!(ids(&store), ["own:7", "opra:many"]);
        let own = preset(&store, "own:7");
        assert_eq!(own.bands, [peak(100.0, 3.0)]);
        assert_eq!(own.taste, Some(FLAT));
        assert_eq!(store.effective_taste("a"), [10.0, 0.5, 0.0, 0.0, 0.0]);
        assert_eq!(store.profile("b").preset, None);
        let many = preset(&store, "opra:many");
        assert_eq!((many.bands.len(), many.original.len()), (32, 32));
        assert_eq!(store.save_own("b", "New"), "own:8");
    }

    #[test]
    fn errors_and_tokens_travel_as_json() {
        let json = |v| serde_json::to_value(v).unwrap();
        assert_eq!(
            json(EqError::UnknownPreset),
            serde_json::json!({ "kind": "unknownPreset" })
        );
        assert_eq!(
            json(EqError::TooManyBands { max: 32 }),
            serde_json::json!({ "kind": "tooManyBands", "max": 32 })
        );

        let (_dir, mut store) = fresh();
        store.set_taste(A, X);
        let sent = serde_json::to_string(&store.reset_taste(A)).unwrap();
        assert!(store.undo(serde_json::from_str(&sent).unwrap()));
        assert_eq!(store.effective_taste(A), X);
    }
}
