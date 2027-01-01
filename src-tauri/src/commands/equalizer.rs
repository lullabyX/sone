//! What the interface can ask of the equalizer. A result only says whether it worked; what
//! changed comes as `eq-changed`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Serialize;
use tauri::State;
use tokio::task::spawn_blocking;

use crate::eq::catalog::{Catalog, Choice, Model, ModelHit};
use crate::eq::filter::{Band, Taste};
use crate::eq::hub::{EqState, Equalizer, Toggled};
use crate::eq::lists::Lists;
use crate::eq::parse::parse_preset;
use crate::eq::sources::Sources;
use crate::eq::store::{DefaultNames, EqStore, Preset, PresetKind, Unnamed};
use crate::eq::{EqError, UndoToken};
use crate::AppState;

const MAX_HITS: usize = 30;

/// `incomplete` means that headphones may be missing.
#[derive(Clone, Copy, PartialEq, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Loaded {
    pub incomplete: bool,
}

#[derive(Clone, PartialEq, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    pub model: Model,
    pub choice: Choice,
    /// There may be more versions, as in `Loaded`.
    pub incomplete: bool,
}

/// The headphones of the preset lists. Only `load` and picking a version use the network.
pub struct Headphones {
    sources: Sources,
    /// Held while a catalog is built.
    building: tokio::sync::Mutex<()>,
    /// Only held for a moment.
    built: Arc<Mutex<Option<Built>>>,
}

struct Built {
    /// Held on to because the sources change lists in place that nobody else has, and the same
    /// place means the same lists here.
    lists: Arc<Lists>,
    catalog: Arc<Catalog>,
    /// Presets that a refresh took out of the lists. Someone may still be looking at them.
    former: HashMap<String, Preset>,
}

impl Built {
    fn new(lists: Arc<Lists>, before: Option<(Arc<Catalog>, HashMap<String, Preset>)>) -> Self {
        let catalog = Arc::new(Catalog::build(&lists));
        let (old, mut former) = before.unwrap_or_default();
        let gone = old.presets().filter(|p| !catalog.has_preset(&p.id));
        former.extend(gone.map(|p| (p.id.clone(), p.clone())));
        Self {
            lists,
            catalog,
            former,
        }
    }
}

fn lock(built: &Mutex<Option<Built>>) -> MutexGuard<'_, Option<Built>> {
    built.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Headphones {
    pub fn new(sources: Sources) -> Self {
        Self {
            sources,
            building: Default::default(),
            built: Default::default(),
        }
    }

    /// `retry` asks again for what couldn't be had, and waits for that.
    async fn load(&self, retry: bool) -> Result<Loaded, EqError> {
        match retry {
            true => self.sources.retry().await?,
            false => self.sources.lists().await?,
        };
        let _building = self.building.lock().await;
        // Again, as there may be newer ones after waiting here. Now this answers at once.
        let lists = self.sources.lists().await?;
        let loaded = Loaded {
            incomplete: lists.incomplete,
        };
        let is_built = |b: &Built| Arc::ptr_eq(&b.lists, &lists);
        if !lock(&self.built).as_ref().is_some_and(is_built) {
            let built = Arc::clone(&self.built);
            let build = move || {
                let before = lock(&built)
                    .as_ref()
                    .map(|b| (Arc::clone(&b.catalog), b.former.clone()));
                let new = Built::new(lists, before);
                // The old one goes after the lock.
                let _old = lock(&built).replace(new);
            };
            spawn_blocking(build).await.map_err(|e| {
                log::error!("[eq] couldn't build the catalog: {e}");
                EqError::ListsUnavailable
            })?;
        }
        Ok(loaded)
    }

    /// `None` before the lists are loaded.
    fn catalog(&self) -> Option<Arc<Catalog>> {
        lock(&self.built).as_ref().map(|b| Arc::clone(&b.catalog))
    }

    fn search(&self, query: &str) -> Vec<ModelHit> {
        let catalog = self.catalog();
        catalog.map_or_else(Vec::new, |c| c.search(query, MAX_HITS))
    }

    fn model(&self, id: &str) -> Result<Found, EqError> {
        self.find(|catalog| catalog.model(id))
    }

    /// For a saved preset with this name.
    fn model_of(&self, version: &str, name: &str) -> Result<Found, EqError> {
        self.find(|catalog| catalog.model_of(version, name))
    }

    fn find(&self, model: impl FnOnce(&Catalog) -> Option<&Model>) -> Result<Found, EqError> {
        let catalog = self.catalog().ok_or(EqError::UnknownModel)?;
        let model = model(&catalog).ok_or(EqError::UnknownModel)?;
        Ok(Found {
            choice: catalog.choose(&model.id).ok_or(EqError::UnknownModel)?,
            model: model.clone(),
            incomplete: catalog.is_incomplete(),
        })
    }

    /// The version with its bands, from the network if it is one of AutoEq's.
    async fn preset(&self, version: &str) -> Result<Preset, EqError> {
        let known = lock(&self.built).as_ref().and_then(|b| {
            let former = || b.former.get(version).cloned();
            b.catalog.preset(version).or_else(former)
        });
        let mut preset = known.ok_or(EqError::UnknownPreset)?;
        if let Some(path) = version.strip_prefix("autoeq:") {
            preset.bands = self.sources.autoeq_preset(path).await?;
        }
        preset.original = preset.bands.clone();
        Ok(preset)
    }
}

/// The output isn't known before the first reading, nor if its device can't be identified.
fn known(output: &str) -> Result<(), EqError> {
    match output {
        "" => Err(EqError::NoOutput),
        _ => Ok(()),
    }
}

/// `f` changes something for this output, and nothing if it fails.
fn change<R>(
    eq: &Equalizer,
    output: &str,
    f: impl FnOnce(&mut EqStore) -> Result<R, EqError>,
) -> Result<R, EqError> {
    known(output)?;
    eq.edit(f)
}

fn hold(eq: &Equalizer, output: &str, on: bool) -> Result<(), EqError> {
    known(output)?;
    eq.hold(output, on);
    Ok(())
}

fn use_preset(eq: &Equalizer, output: &str, id: Option<&str>) -> Result<UndoToken, EqError> {
    change(eq, output, |s| s.use_preset(output, id))
}

fn resume_preset(eq: &Equalizer, output: &str, id: Option<&str>) -> Result<(), EqError> {
    change(eq, output, |s| s.resume_preset(output, id))
}

/// Changes the correction of `preset`, or makes a preset from nothing without one. Gives the
/// preset's id, or `None` if the output uses another one by now; nothing changes then.
fn edit_bands(
    eq: &Equalizer,
    output: &str,
    preset: Option<&str>,
    bands: Vec<Band>,
) -> Result<Option<String>, EqError> {
    change(eq, output, |s| {
        if s.profile(output).preset.as_deref() != preset {
            return Ok(None);
        }
        s.edit_bands(output, bands)?;
        Ok(s.profile(output).preset)
    })
}

/// Copies `preset`, or only the dots without one, and never another preset. Gives the new id.
fn save_own(
    eq: &Equalizer,
    output: &str,
    preset: Option<&str>,
    name: &str,
) -> Result<String, EqError> {
    change(eq, output, |s| {
        if s.profile(output).preset.as_deref() != preset {
            return Err(EqError::PresetSwitched);
        }
        Ok(s.save_own(output, name))
    })
}

fn paste(eq: &Equalizer, output: &str, name: &str, text: &str) -> Result<(), EqError> {
    known(output)?;
    let bands = parse_preset(text)?;
    change(eq, output, |s| {
        s.set_on(output, true);
        s.add_and_use(
            output,
            Preset {
                id: String::new(),
                kind: PresetKind::Own,
                name: name.into(),
                unnamed: Some(Unnamed::CustomCorrection),
                version: None,
                credit: None,
                has_other_versions: None,
                based_on: None,
                original: bands.clone(),
                bands,
                taste: None,
                trial: false,
            },
        )
    })
}

fn look_up(eq: &Equalizer, headphones: &Headphones, id: &str) -> Result<Found, EqError> {
    let found = headphones.model(id)?;
    note_versions(eq, headphones, &found);
    Ok(found)
}

fn look_up_saved(eq: &Equalizer, headphones: &Headphones, id: &str) -> Result<Found, EqError> {
    let name = eq.edit(|s| s.preset(id).map(|p| p.name.clone()));
    let found = headphones.model_of(id, &name.unwrap_or_default())?;
    note_versions(eq, headphones, &found);
    Ok(found)
}

/// Tells the saved presets for these headphones whether there are others.
fn note_versions(eq: &Equalizer, headphones: &Headphones, found: &Found) {
    let versions = &found.model.versions;
    let has_others = headphones
        .catalog()
        .and_then(|c| c.has_other_versions(versions.len()));
    eq.edit(|s| s.note_other_versions(has_others, |id| versions.iter().any(|v| v.id == id)));
}

/// False if something else was chosen for the output during the download.
async fn pick(
    eq: &Equalizer,
    headphones: &Headphones,
    output: &str,
    version: &str,
    trial: bool,
) -> Result<bool, EqError> {
    let waiting = change(eq, output, |s| {
        let ticket = s.begin_pick(output);
        let Some(saved) = s.preset(version).cloned() else {
            return Ok(Some(ticket));
        };
        s.finish_pick(ticket, Ok(Preset { trial, ..saved }))?;
        Ok(None)
    })?;
    let Some(ticket) = waiting else {
        return Ok(true);
    };
    let preset = headphones.preset(version).await;
    eq.edit(|s| s.finish_pick(ticket, preset.map(|p| Preset { trial, ..p })))
}

/// `watch` is for when someone looks at the equalizer: it follows the output from then on, and
/// looks again where the sound goes. What that finds comes as `eq-changed`.
#[tauri::command]
pub fn eq_get_state(state: State<'_, AppState>, watch: bool) -> EqState {
    state.equalizer.state_for(watch)
}

#[tauri::command]
pub fn eq_set_on(state: State<'_, AppState>, output: String, on: bool) -> Result<(), EqError> {
    change(&state.equalizer, &output, |s| {
        s.set_on(&output, on);
        Ok(())
    })
}

#[tauri::command]
pub fn eq_set_taste(
    state: State<'_, AppState>,
    output: String,
    taste: Taste,
) -> Result<(), EqError> {
    change(&state.equalizer, &output, |s| {
        s.set_taste(&output, taste);
        Ok(())
    })
}

#[tauri::command]
pub fn eq_reset_taste(state: State<'_, AppState>, output: String) -> Result<UndoToken, EqError> {
    change(&state.equalizer, &output, |s| Ok(s.reset_taste(&output)))
}

#[tauri::command]
pub fn eq_hold(state: State<'_, AppState>, output: String, on: bool) -> Result<(), EqError> {
    hold(&state.equalizer, &output, on)
}

#[tauri::command]
pub fn eq_use_preset(
    state: State<'_, AppState>,
    output: String,
    id: Option<String>,
) -> Result<UndoToken, EqError> {
    use_preset(&state.equalizer, &output, id.as_deref())
}

/// For choosing the preset in use: only the dots stay.
#[tauri::command]
pub fn eq_resume_preset(
    state: State<'_, AppState>,
    output: String,
    id: Option<String>,
) -> Result<(), EqError> {
    resume_preset(&state.equalizer, &output, id.as_deref())
}

/// The only command that downloads the lists.
#[tauri::command]
pub async fn eq_load_lists(state: State<'_, AppState>, retry: bool) -> Result<Loaded, EqError> {
    state.headphones.load(retry).await
}

#[tauri::command(async)]
pub fn eq_search(state: State<'_, AppState>, query: String) -> Vec<ModelHit> {
    state.headphones.search(&query)
}

#[tauri::command(async)]
pub fn eq_model(state: State<'_, AppState>, model_id: String) -> Result<Found, EqError> {
    look_up(&state.equalizer, &state.headphones, &model_id)
}

/// The headphones of a saved preset.
#[tauri::command(async)]
pub fn eq_model_of(state: State<'_, AppState>, preset_id: String) -> Result<Found, EqError> {
    look_up_saved(&state.equalizer, &state.headphones, &preset_id)
}

#[tauri::command]
pub async fn eq_pick(
    state: State<'_, AppState>,
    output: String,
    version_id: String,
    trial: bool,
) -> Result<bool, EqError> {
    let (eq, headphones) = (&state.equalizer, &state.headphones);
    pick(eq, headphones, &output, &version_id, trial).await
}

#[tauri::command]
pub fn eq_end_trial(state: State<'_, AppState>) {
    state.equalizer.edit(|s| s.end_trial());
}

#[tauri::command]
pub fn eq_paste(
    state: State<'_, AppState>,
    output: String,
    name: String,
    text: String,
) -> Result<(), EqError> {
    paste(&state.equalizer, &output, &name, &text)
}

#[tauri::command]
pub fn eq_save_own(
    state: State<'_, AppState>,
    output: String,
    preset: Option<String>,
    name: String,
) -> Result<String, EqError> {
    save_own(&state.equalizer, &output, preset.as_deref(), &name)
}

#[tauri::command]
pub fn eq_update_own(state: State<'_, AppState>, output: String) -> Result<(), EqError> {
    change(&state.equalizer, &output, |s| s.update_own(&output))
}

#[tauri::command]
pub fn eq_edit_bands(
    state: State<'_, AppState>,
    output: String,
    preset: Option<String>,
    bands: Vec<Band>,
) -> Result<Option<String>, EqError> {
    edit_bands(&state.equalizer, &output, preset.as_deref(), bands)
}

#[tauri::command]
pub fn eq_undo_edits(state: State<'_, AppState>, id: String) -> Result<UndoToken, EqError> {
    state.equalizer.edit(|s| s.undo_edits(&id))
}

#[tauri::command]
pub fn eq_rename(state: State<'_, AppState>, id: String, name: String) -> Result<(), EqError> {
    state.equalizer.edit(|s| s.rename(&id, &name))
}

/// Another preset must not get one of these names, which only the interface knows.
#[tauri::command]
pub fn eq_set_default_names(state: State<'_, AppState>, names: DefaultNames) {
    state.equalizer.edit(|s| s.set_default_names(names));
}

#[tauri::command]
pub fn eq_remove(state: State<'_, AppState>, id: String) -> Result<UndoToken, EqError> {
    state.equalizer.edit(|s| s.remove(&id))
}

#[tauri::command]
pub fn eq_undo(state: State<'_, AppState>, token: UndoToken) -> bool {
    state.equalizer.edit(|s| s.undo(token))
}

/// For the output playing now.
#[tauri::command]
pub fn eq_toggle(state: State<'_, AppState>) -> Result<Toggled, EqError> {
    state.equalizer.ensure_watching();
    state.equalizer.toggle().ok_or(EqError::NoOutput)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eq::filter::{Shape, Taste};
    use crate::eq::hub::{EqState, Modes};
    use crate::eq::lists::fixtures::INDEX_MD;
    use crate::eq::sources::tests::{gzipped, Reply, Site};
    use crate::eq::store::{PresetKind, Unnamed};
    use serde_json::{json, Value};
    use std::future::Future;
    use std::time::Duration;
    use tempfile::TempDir;
    use tokio::sync::Semaphore;

    /// The output without `pactl`.
    const HERE: &str = "default";
    const THERE: &str = "usb:1234:0001:DAC/0";
    const X: Taste = [3.0, 0.0, -1.5, 0.0, 2.0];
    const PRESET: &str = "Preamp: -6 dB\nFilter 1: ON PK Fc 105 Hz Gain 6.4 dB Q 0.70\n";

    const HD_650: &str = "autoeq:crinacle/GRAS 43AG-7 over-ear/Sennheiser HD 650 (2020)";
    const HD_650_FILE: &str = "/master/results/crinacle/GRAS%2043AG-7%20over-ear/Sennheiser%20HD%20650%20%282020%29/Sennheiser%20HD%20650%20%282020%29%20ParametricEQ.txt";
    const SUNDARA: &str = "autoeq:Super Review/over-ear/HIFIMAN Sundara";
    const SUNDARA_FILE: &str = "/master/results/Super%20Review/over-ear/HIFIMAN%20Sundara/HIFIMAN%20Sundara%20ParametricEQ.txt";
    const OPRA: &str = "opra:sennheiser:hd650::oratory1990_harman_target";

    struct Rig {
        dir: TempDir,
        site: Site,
        eq: Arc<Equalizer>,
        headphones: Headphones,
        sent: Arc<Mutex<Vec<EqState>>>,
    }

    impl Rig {
        /// The lists can be loaded, but no AutoEq preset.
        async fn new() -> Arc<Self> {
            Self::on(tempfile::tempdir().unwrap(), Site::working().await)
        }

        fn on(dir: TempDir, site: Site) -> Arc<Self> {
            let sent = Arc::new(Mutex::new(Vec::new()));
            let eq = Equalizer::new(
                EqStore::open(dir.path().join("equalizer.json")),
                dir.path().join("sys"),
                dir.path().join("proc"),
                Box::new({
                    let sent = Arc::clone(&sent);
                    move |s| sent.lock().unwrap().push(s)
                }),
            );
            eq.output_seen(None, false);
            Arc::new(Self {
                headphones: Headphones::new(site.sources(&dir)),
                dir,
                site,
                eq,
                sent,
            })
        }

        /// With the lists loaded and two AutoEq presets there.
        async fn ready() -> Arc<Self> {
            let rig = Self::new().await;
            rig.site.set(HD_650_FILE, gzipped(PRESET));
            rig.site.set(SUNDARA_FILE, gzipped(PRESET));
            rig.headphones.load(false).await.unwrap();
            rig.site.asked();
            rig
        }

        async fn pick(&self, output: &str, version: &str) -> Result<bool, EqError> {
            pick(&self.eq, &self.headphones, output, version, false).await
        }

        /// A pick of HD 650 that waits for its download, and what lets it go on.
        async fn slow_pick(
            self: &Arc<Self>,
            answer: Reply,
            trial: bool,
        ) -> (impl Future<Output = Result<bool, EqError>>, Arc<Semaphore>) {
            let gate = Arc::new(Semaphore::new(0));
            self.site.set(HD_650_FILE, answer.behind(&gate));
            let rig = Arc::clone(self);
            let waiting =
                tokio::spawn(
                    async move { pick(&rig.eq, &rig.headphones, HERE, HD_650, trial).await },
                );
            while !self.site.asked().iter().any(|path| path == HD_650_FILE) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            (async { waiting.await.unwrap() }, gate)
        }

        fn preset(&self, output: &str) -> Option<String> {
            self.eq.edit(|s| s.profile(output).preset)
        }

        fn is_on(&self, output: &str) -> bool {
            self.eq.edit(|s| s.profile(output).on)
        }

        fn saved(&self, id: &str) -> Preset {
            self.eq.edit(|s| s.preset(id).cloned()).unwrap()
        }

        fn switch(&self, output: &str, on: bool) {
            self.eq.edit(|s| s.set_on(output, on));
        }
    }

    fn band(freq: f64, gain: f64) -> Band {
        Band {
            shape: Shape::Peak,
            freq,
            gain,
            q: 1.0,
        }
    }

    fn missing() -> Reply {
        crate::eq::sources::tests::status(404)
    }

    fn json(value: impl Serialize) -> Value {
        serde_json::to_value(value).unwrap()
    }

    #[tokio::test]
    async fn a_slow_download_never_replaces_a_newer_pick() {
        type Newer = fn(&Equalizer) -> Option<String>;
        let own = |eq: &Equalizer| eq.edit(|s| s.profile(HERE).preset);
        let newer: [(&str, Newer); 9] = [
            ("use a preset", |eq| {
                use_preset(eq, HERE, Some(OPRA)).unwrap();
                Some(OPRA.into())
            }),
            ("use the current one again", |eq| {
                use_preset(eq, HERE, Some(SUNDARA)).unwrap();
                Some(SUNDARA.into())
            }),
            ("go on with the current one", |eq| {
                resume_preset(eq, HERE, Some(SUNDARA)).unwrap();
                Some(SUNDARA.into())
            }),
            ("go on with one that isn't in use any more", |eq| {
                resume_preset(eq, HERE, Some(OPRA)).unwrap();
                Some(OPRA.into())
            }),
            ("no preset", |eq| {
                use_preset(eq, HERE, None).unwrap();
                None
            }),
            ("paste", |eq| {
                paste(eq, HERE, "Mine", PRESET).unwrap();
                Some("own:1".into())
            }),
            ("save", |eq| {
                eq.edit(|s| s.save_own(HERE, "Mine"));
                Some("own:1".into())
            }),
            ("edit", |eq| {
                eq.edit(|s| s.edit_bands(HERE, vec![band(100.0, 1.0)]))
                    .unwrap();
                Some(SUNDARA.into())
            }),
            ("remove", |eq| {
                eq.edit(|s| s.remove(SUNDARA)).unwrap();
                None
            }),
        ];
        for (what, newer) in newer {
            // Neither a late answer nor a late failure.
            for answer in [gzipped(PRESET), missing()] {
                let rig = Rig::ready().await;
                rig.pick(THERE, OPRA).await.unwrap();
                rig.pick(HERE, SUNDARA).await.unwrap();
                let (first, gate) = rig.slow_pick(answer, false).await;
                let expected = newer(&rig.eq);
                gate.add_permits(1);
                assert_eq!(first.await, Ok(false), "{what}");
                assert_eq!(own(&rig.eq), expected, "{what}");
                assert!(!rig.eq.state().presets.iter().any(|p| p.id == HD_650));
            }
        }

        // Also for someone who has none or their own, with its dots moved.
        let rig = Rig::ready().await;
        let (first, gate) = rig.slow_pick(gzipped(PRESET), false).await;
        resume_preset(&rig.eq, HERE, None).unwrap();
        gate.add_permits(1);
        assert_eq!(first.await, Ok(false));
        assert_eq!(rig.preset(HERE), None);
        let own = rig.eq.edit(|s| s.save_own(HERE, "Mine"));
        rig.eq.edit(|s| s.set_taste(HERE, X));
        let (first, gate) = rig.slow_pick(gzipped(PRESET), false).await;
        resume_preset(&rig.eq, HERE, Some(&own)).unwrap();
        gate.add_permits(1);
        assert_eq!(first.await, Ok(false));
        assert_eq!(rig.preset(HERE), Some(own));
        assert_eq!(rig.eq.edit(|s| s.effective_taste(HERE)), X);

        // What changes the current preset is newer, too.
        type Act = fn(&mut EqStore);
        let prepare: Act = |s| {
            s.edit_bands(HERE, vec![band(100.0, 1.0)]).unwrap();
            s.set_taste(HERE, X);
        };
        let undo_edits: Act = |s| {
            s.undo_edits(SUNDARA).unwrap();
        };
        let update: Act = |s| s.update_own(HERE).unwrap();
        let rename: Act = |s| s.rename("own:1", "New").unwrap();
        let dots: Act = |s| {
            let undo = s.reset_taste(HERE);
            assert!(s.undo(undo));
        };
        for (what, is_own, act, arrives) in [
            ("undo edits", false, undo_edits, false),
            ("update", true, update, false),
            ("rename", true, rename, true),
            ("dots", true, dots, true),
        ] {
            let rig = Rig::ready().await;
            rig.pick(HERE, SUNDARA).await.unwrap();
            if is_own {
                rig.eq.edit(|s| s.save_own(HERE, "Mine"));
            }
            rig.eq.edit(prepare);
            let (first, gate) = rig.slow_pick(gzipped(PRESET), false).await;
            rig.eq.edit(act);
            gate.add_permits(1);
            assert_eq!(first.await, Ok(arrives), "{what}");
        }
        let rig = Rig::ready().await;
        rig.pick(HERE, SUNDARA).await.unwrap();
        rig.eq.edit(prepare);
        let edits_back = rig.eq.edit(|s| s.undo_edits(SUNDARA)).unwrap();
        let (first, gate) = rig.slow_pick(gzipped(PRESET), false).await;
        assert!(rig.eq.edit(|s| s.undo(edits_back)));
        gate.add_permits(1);
        assert_eq!(first.await, Ok(false), "undo the undoing");

        // Undoing a removal leaves what was picked since.
        let rig = Rig::ready().await;
        rig.pick(HERE, SUNDARA).await.unwrap();
        let removed = rig.eq.edit(|s| s.remove(SUNDARA)).unwrap();
        let (first, gate) = rig.slow_pick(gzipped(PRESET), false).await;
        assert!(rig.eq.edit(|s| s.undo(removed)));
        assert_eq!(rig.saved(SUNDARA).id, SUNDARA);
        gate.add_permits(1);
        assert_eq!(first.await, Ok(true));
        assert_eq!(rig.preset(HERE).as_deref(), Some(HD_650));

        // The older of two downloads ends first.
        let rig = Rig::ready().await;
        let (first, first_gate) = rig.slow_pick(gzipped(PRESET), false).await;
        let gate = Arc::new(Semaphore::new(0));
        rig.site.set(SUNDARA_FILE, gzipped(PRESET).behind(&gate));
        let release = async {
            while rig.site.asked().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            first_gate.add_permits(1);
            assert_eq!(first.await, Ok(false));
            assert_eq!(rig.preset(HERE), None);
            gate.add_permits(1);
        };
        let (second, ()) = tokio::join!(rig.pick(HERE, SUNDARA), release);
        assert_eq!(second, Ok(true));
        assert_eq!(rig.preset(HERE).as_deref(), Some(SUNDARA));

        // Another pick, whether it is saved, has to be downloaded or fails.
        for (second, result) in [
            (OPRA, Ok(true)),
            (SUNDARA, Ok(true)),
            ("autoeq:unknown", Err(EqError::UnknownPreset)),
        ] {
            let rig = Rig::ready().await;
            let (first, gate) = rig.slow_pick(gzipped(PRESET), false).await;
            assert_eq!(rig.pick(HERE, second).await, result);
            gate.add_permits(1);
            assert_eq!(first.await, Ok(false));
            let expected = result.is_ok().then(|| second.to_owned());
            assert_eq!(rig.preset(HERE), expected);
        }
    }

    #[tokio::test]
    async fn what_happens_elsewhere_does_not_stop_a_pick() {
        let rig = Rig::ready().await;
        rig.pick(THERE, SUNDARA).await.unwrap();
        rig.pick(HERE, SUNDARA).await.unwrap();
        let (first, gate) = rig.slow_pick(gzipped(PRESET), false).await;
        rig.pick(THERE, OPRA).await.unwrap();
        use_preset(&rig.eq, THERE, None).unwrap();
        rig.eq.edit(|s| s.remove(OPRA)).unwrap();
        paste(&rig.eq, THERE, "", PRESET).unwrap();
        rig.eq
            .edit(|s| s.edit_bands(THERE, vec![band(100.0, 1.0)]))
            .unwrap();
        rig.eq.edit(|s| s.undo_edits("own:1")).unwrap();
        use_preset(&rig.eq, THERE, None).unwrap();
        // Here, but not another choice.
        rig.eq.edit(|s| {
            s.set_taste(HERE, X);
            let undo = s.reset_taste(HERE);
            assert!(s.undo(undo));
        });
        gate.add_permits(1);
        assert_eq!(first.await, Ok(true));
        assert_eq!(rig.preset(HERE).as_deref(), Some(HD_650));
        assert_eq!(rig.preset(THERE), None);
        assert_eq!(rig.eq.edit(|s| s.effective_taste(HERE)), X);
    }

    #[tokio::test]
    async fn a_failed_download_keeps_the_current_preset() {
        let rig = Rig::ready().await;
        rig.pick(HERE, OPRA).await.unwrap();
        rig.switch(HERE, false);
        rig.site.set(HD_650_FILE, missing());
        let before = rig.eq.state();
        assert_eq!(
            rig.pick(HERE, HD_650).await,
            Err(EqError::PresetUnavailable)
        );
        assert_eq!(rig.eq.state(), before);

        // The same again once it works.
        rig.site.set(HD_650_FILE, gzipped(PRESET));
        assert_eq!(rig.pick(HERE, HD_650).await, Ok(true));
        assert_eq!(rig.preset(HERE).as_deref(), Some(HD_650));
        let saved = rig.saved(HD_650);
        assert_eq!(
            (saved.name.as_str(), saved.bands.len()),
            ("Sennheiser HD 650 (2020)", 1)
        );
        assert_eq!(saved.original, saved.bands);
    }

    #[tokio::test]
    async fn picking_while_off_switches_on() {
        let rig = Rig::ready().await;
        rig.switch(HERE, false);
        rig.pick(HERE, HD_650).await.unwrap();
        assert!(rig.is_on(HERE));

        rig.switch(HERE, false);
        rig.pick(HERE, HD_650).await.unwrap();
        assert!(rig.is_on(HERE));

        rig.switch(HERE, false);
        let undo = use_preset(&rig.eq, HERE, Some(HD_650)).unwrap();
        assert!(rig.is_on(HERE));
        assert!(rig.eq.edit(|s| s.undo(undo)));

        rig.switch(HERE, false);
        paste(&rig.eq, HERE, "", PRESET).unwrap();
        assert!(rig.is_on(HERE));
    }

    #[tokio::test]
    async fn undo_leaves_the_switch_alone() {
        let rig = Rig::ready().await;
        rig.pick(HERE, HD_650).await.unwrap();
        rig.eq.edit(|s| s.set_taste(HERE, X));
        let own = rig.eq.edit(|s| s.save_own(THERE, "Mine"));
        rig.pick(THERE, OPRA).await.unwrap();
        let now = || rig.eq.edit(|s| (s.profile(HERE), s.bands_for(HERE)));
        let before = now();
        for (off_before, off_after) in [(true, false), (false, true), (false, false)] {
            for id in [Some(OPRA), Some(own.as_str()), Some(HD_650), None] {
                rig.switch(HERE, !off_before);
                let undo = use_preset(&rig.eq, HERE, id).unwrap();
                assert_eq!(rig.is_on(HERE), !off_before || id.is_some());
                if off_after {
                    rig.switch(HERE, false);
                }
                let on = rig.is_on(HERE);
                assert!(rig.eq.edit(|s| s.undo(undo)));
                assert_eq!(rig.is_on(HERE), on, "{id:?}");
                rig.switch(HERE, true);
                assert_eq!(now(), before, "{id:?}");
            }

            rig.switch(HERE, !off_before);
            let undo = rig.eq.edit(|s| s.remove(HD_650)).unwrap();
            assert_eq!(rig.preset(HERE), None);
            rig.switch(HERE, !off_after);
            assert!(rig.eq.edit(|s| s.undo(undo)));
            assert_eq!(rig.is_on(HERE), !off_after);
            rig.switch(HERE, true);
            assert_eq!(now(), before);
        }

        // Picking and pasting have no undo, and end the one before them.
        for paste_it in [false, true] {
            rig.pick(HERE, HD_650).await.unwrap();
            let undo = use_preset(&rig.eq, HERE, Some(OPRA)).unwrap();
            rig.switch(HERE, false);
            if paste_it {
                paste(&rig.eq, HERE, "", PRESET).unwrap();
            } else {
                rig.pick(HERE, SUNDARA).await.unwrap();
            }
            let after = now();
            assert!(after.0.on && !after.1.is_empty());
            assert!(!rig.eq.edit(|s| s.undo(undo)));
            assert_eq!(now(), after);
        }
    }

    #[tokio::test]
    async fn no_preset_does_not() {
        let rig = Rig::ready().await;
        rig.pick(HERE, HD_650).await.unwrap();
        rig.switch(HERE, false);
        use_preset(&rig.eq, HERE, None).unwrap();
        assert!(!rig.is_on(HERE));
        // Nor does one that isn't there.
        let gone = use_preset(&rig.eq, HERE, Some("gone"));
        assert_eq!(gone, Err(EqError::UnknownPreset));
        assert!(!rig.is_on(HERE));
    }

    #[tokio::test]
    async fn switching_off_during_a_download_counts() {
        for (switches, on) in [(vec![false], false), (vec![false, true], true)] {
            let rig = Rig::ready().await;
            let (picked, gate) = rig.slow_pick(gzipped(PRESET), false).await;
            for on in switches {
                rig.switch(HERE, on);
            }
            gate.add_permits(1);
            assert_eq!(picked.await, Ok(true));
            assert_eq!(rig.preset(HERE).as_deref(), Some(HD_650));
            assert_eq!(rig.is_on(HERE), on);
        }
    }

    #[tokio::test]
    async fn a_saved_preset_needs_no_network() {
        let rig = Rig::ready().await;
        rig.pick(HERE, HD_650).await.unwrap();
        let edited = vec![band(200.0, 1.0)];
        rig.eq.edit(|s| s.edit_bands(HERE, edited.clone())).unwrap();
        let own = rig.eq.edit(|s| s.save_own(HERE, "Mine"));
        rig.eq.flush();

        // After a restart, without the lists.
        let dir = tempfile::tempdir().unwrap();
        let file = "equalizer.json";
        std::fs::copy(rig.dir.path().join(file), dir.path().join(file)).unwrap();
        let rig = Rig::on(dir, Site::new().await);
        for id in [HD_650, &own] {
            assert_eq!(rig.pick(THERE, id).await, Ok(true));
            assert_eq!(rig.preset(THERE).as_deref(), Some(id));
            assert_eq!(rig.saved(id).bands, edited);
        }
        assert_eq!(rig.site.asked(), [""; 0]);
    }

    /// The interface still shows the old lists while new ones arrive.
    #[tokio::test]
    async fn a_version_picked_before_a_refresh_still_works() {
        const NEW_FILE: &str = "/master/results/crinacle/new/Sennheiser%20HD%20650%20%282020%29/Sennheiser%20HD%20650%20%282020%29%20ParametricEQ.txt";
        let rig = Rig::ready().await;
        let hits = rig.headphones.search("hd 650 2020");
        let model = rig.headphones.model(&hits[0].id).unwrap().model;
        assert!(model.versions.iter().any(|v| v.id == HD_650));

        let refreshed = &rig;
        let refresh = |index: String| async move {
            let rig = refreshed;
            rig.site.set("/master/results/INDEX.md", gzipped(index));
            rig.headphones.sources.refresh_index().await;
            rig.headphones.load(false).await.unwrap();
        };
        let moved = INDEX_MD.replace(
            "crinacle/GRAS%2043AG-7%20over-ear/Sennheiser%20HD%20650%20(2020)",
            "crinacle/new/Sennheiser%20HD%20650%20(2020)",
        );
        assert_ne!(moved, INDEX_MD);
        refresh(moved.clone()).await;
        rig.site.set(HD_650_FILE, missing());
        rig.site.set(NEW_FILE, gzipped(PRESET));
        assert_eq!(rig.headphones.catalog().unwrap().preset(HD_650), None);

        rig.site.asked();
        assert_eq!(rig.pick(HERE, HD_650).await, Ok(true));
        assert_eq!(rig.site.asked(), [HD_650_FILE, NEW_FILE]);
        let saved = rig.saved(HD_650);
        assert_eq!(saved.name, "Sennheiser HD 650 (2020)");
        assert_eq!(saved.credit.unwrap().measured_by.unwrap(), "crinacle");
        assert_eq!(
            saved.bands,
            [Band {
                q: 0.7,
                ..band(105.0, 6.4)
            }]
        );

        // It was two refreshes ago.
        rig.eq.edit(|s| s.remove(HD_650)).unwrap();
        refresh(format!("{moved}\n- [New](./a/in-ear/New) by X")).await;
        assert_eq!(rig.headphones.search("new").len(), 1);
        assert_eq!(rig.pick(HERE, HD_650).await, Ok(true));
    }

    #[tokio::test]
    async fn one_catalog_for_each_version_of_the_lists() {
        let rig = Rig::new().await;
        let (a, b) = tokio::join!(rig.headphones.load(false), rig.headphones.load(false));
        assert_eq!(
            (a, b),
            (
                Ok(Loaded { incomplete: false }),
                Ok(Loaded { incomplete: false })
            )
        );
        let first = rig.headphones.catalog().unwrap();
        rig.headphones.load(false).await.unwrap();
        assert!(Arc::ptr_eq(&first, &rig.headphones.catalog().unwrap()));

        // The sources change lists that nobody else holds in place.
        rig.headphones.sources.refresh_index().await;
        rig.headphones.load(false).await.unwrap();
        assert!(!Arc::ptr_eq(&first, &rig.headphones.catalog().unwrap()));
    }

    #[tokio::test]
    async fn only_loading_the_lists_uses_the_network() {
        let rig = Rig::on(tempfile::tempdir().unwrap(), Site::new().await);
        let quiet = |rig: &Rig| {
            assert!(rig.headphones.search("hd 650").is_empty());
            let model = rig.headphones.model("sennheiserhd650").map(json);
            assert_eq!(model, Err(EqError::UnknownModel));
        };
        quiet(&rig);
        assert_eq!(rig.pick(HERE, HD_650).await, Err(EqError::UnknownPreset));
        assert_eq!(rig.site.asked(), [""; 0]);
        assert_eq!(
            rig.headphones.load(false).await,
            Err(EqError::ListsUnavailable)
        );
        assert!(!rig.site.asked().is_empty());
        quiet(&rig);
        assert_eq!(rig.site.asked(), [""; 0]);

        let rig = Rig::new().await;
        rig.site.set("/opra.jsonl", missing());
        assert_eq!(
            rig.headphones.load(false).await,
            Ok(Loaded { incomplete: true })
        );
        assert!(!rig.headphones.search("hd 650").is_empty());
        assert!(rig.headphones.search("s").len() <= 30);
    }

    #[tokio::test]
    async fn looking_up_headphones_updates_what_is_saved() {
        let id = |rig: &Rig, name: &str| rig.headphones.search(name)[0].id.clone();
        let noted = |rig: &Rig| rig.saved(OPRA).has_other_versions;
        let rig = Rig::ready().await;
        rig.pick(HERE, OPRA).await.unwrap();
        assert_eq!(noted(&rig), Some(true));
        assert_eq!(rig.eq.state().presets[0].has_other_versions, Some(true));

        // An older one that doesn't know, or is wrong by now.
        rig.eq
            .edit(|s| s.note_other_versions(Some(false), |id| id == OPRA));
        let before = rig.eq.state();
        look_up(&rig.eq, &rig.headphones, &id(&rig, "sundara")).unwrap();
        assert_eq!(rig.eq.state(), before);
        let hd_650 = id(&rig, "hd 650");
        look_up(&rig.eq, &rig.headphones, &hd_650).unwrap();
        assert_eq!(noted(&rig), Some(true));
        let sent = rig.sent.lock().unwrap().len();
        look_up(&rig.eq, &rig.headphones, &hd_650).unwrap();
        assert_eq!(rig.sent.lock().unwrap().len(), sent, "nothing new");
        assert_eq!(
            look_up(&rig.eq, &rig.headphones, "nothing").map(json),
            Err(EqError::UnknownModel)
        );
        assert_eq!(rig.site.asked(), [""; 0]);
    }

    #[tokio::test]
    async fn versions_of_a_saved_preset() {
        let rig = Rig::new().await;
        rig.site.set("/master/results/INDEX.md", missing());
        rig.headphones.load(false).await.unwrap();
        rig.pick(HERE, OPRA).await.unwrap();
        // By the name OPRA has for it, and with an id AutoEq has changed since.
        let renamed = Preset {
            id: "autoeq:oratory1990/over-ear/Sennheiser HD650".into(),
            name: "Sennheiser HD650".into(),
            ..rig.saved(OPRA)
        };
        let ids = [OPRA, &renamed.id.clone()];
        rig.eq.edit(|s| s.add_and_use(THERE, renamed)).unwrap();
        let look = |id| look_up_saved(&rig.eq, &rig.headphones, id);

        let partial = look(OPRA).unwrap();
        assert!(partial.incomplete);
        rig.site.set("/master/results/INDEX.md", gzipped(INDEX_MD));
        rig.headphones.load(true).await.unwrap();
        rig.site.asked();
        rig.eq
            .edit(|s| s.note_other_versions(Some(false), |id| id == OPRA));
        for id in ids {
            let found = look(id).unwrap();
            assert!(!found.incomplete);
            assert_eq!(found.model.name, "Sennheiser HD 650");
            assert!(found.model.versions.len() > partial.model.versions.len());
        }
        assert_eq!(rig.saved(OPRA).has_other_versions, Some(true));
        for unknown in ["", "opra:gone", "own:1"] {
            assert_eq!(look(unknown).map(json), Err(EqError::UnknownModel));
        }
        assert_eq!(rig.site.asked(), [""; 0]);
    }

    #[tokio::test]
    async fn trying_again_finds_what_was_missing() {
        let rig = Rig::new().await;
        rig.site.set("/master/results/INDEX.md", missing());
        let incomplete = |incomplete| Ok(Loaded { incomplete });
        assert_eq!(rig.headphones.load(false).await, incomplete(true));
        let count = rig.headphones.search("sennheiser").len();
        rig.site.set("/master/results/INDEX.md", gzipped(INDEX_MD));
        assert_eq!(rig.headphones.load(false).await, incomplete(true));
        assert_eq!(rig.headphones.load(true).await, incomplete(false));
        assert!(rig.headphones.search("sennheiser").len() > count);
    }

    #[tokio::test]
    async fn an_edit_never_reaches_another_preset() {
        let rig = Rig::ready().await;
        let mine = vec![band(100.0, 1.0)];
        assert_eq!(edit_bands(&rig.eq, HERE, None, vec![]), Ok(None));
        let own = edit_bands(&rig.eq, HERE, None, mine.clone()).unwrap();
        assert_eq!(own.as_deref(), Some("own:1"));
        let louder = vec![band(100.0, 2.0)];
        let edited = edit_bands(&rig.eq, HERE, own.as_deref(), louder.clone());
        assert_eq!(edited, Ok(own.clone()));

        rig.pick(HERE, OPRA).await.unwrap();
        let before = rig.eq.state();
        assert_eq!(edit_bands(&rig.eq, HERE, None, mine.clone()), Ok(None));
        let late = edit_bands(&rig.eq, HERE, own.as_deref(), mine.clone());
        assert_eq!(late, Ok(None));
        assert_eq!(rig.eq.state(), before);
        let unknown = edit_bands(&rig.eq, "", None, mine);
        assert_eq!(unknown, Err(EqError::NoOutput));
    }

    #[tokio::test]
    async fn saving_never_copies_another_preset() {
        let rig = Rig::ready().await;
        rig.pick(HERE, OPRA).await.unwrap();
        let before = rig.eq.state();
        for other in [None, Some("own:1")] {
            let late = save_own(&rig.eq, HERE, other, "Mine");
            assert_eq!(late, Err(EqError::PresetSwitched));
        }
        assert_eq!(rig.eq.state(), before);
        let unknown = save_own(&rig.eq, "", None, "Mine");
        assert_eq!(unknown, Err(EqError::NoOutput));

        let copy = save_own(&rig.eq, HERE, Some(OPRA), "Mine").unwrap();
        let state = rig.eq.state();
        assert_eq!(state.current.preset.as_deref(), Some(copy.as_str()));
        rig.eq.edit(|s| s.use_preset(HERE, None)).unwrap();
        assert!(save_own(&rig.eq, HERE, None, "Dots only").is_ok());
    }

    #[tokio::test]
    async fn bad_bands_are_refused() {
        let rig = Rig::ready().await;
        rig.pick(HERE, OPRA).await.unwrap();
        let before = rig.eq.state();
        for (bands, error) in [
            (vec![band(f64::NAN, 1.0)], EqError::BandOutOfRange),
            (vec![band(100.0, f64::INFINITY)], EqError::BandOutOfRange),
            (
                vec![band(100.0, 1.0), band(4.9, 1.0)],
                EqError::BandOutOfRange,
            ),
            (
                vec![band(100.0, 1.0); 33],
                EqError::TooManyBands { max: 32 },
            ),
        ] {
            let edited = change(&rig.eq, HERE, |s| s.edit_bands(HERE, bands));
            assert_eq!(edited, Err(error));
        }
        let many = "Filter: ON PK Fc 100 Hz Gain 1 dB Q 1\n".repeat(33);
        let long = "# comment\n".repeat(10_000);
        let line = |line, text: &str| EqError::UnreadableLine {
            line,
            text: text.into(),
        };
        for (text, error) in [
            (many.as_str(), EqError::TooManyBands { max: 32 }),
            (&long, EqError::TextTooLong),
            (" \n", EqError::NothingToRead),
            ("Preamp: -3 dB\nGraphicEQ: 20 1", line(2, "GraphicEQ: 20 1")),
            (
                "Filter 1: ON PK Fc 1 Hz Gain 1 dB Q 1",
                line(1, "Filter 1: ON PK Fc 1 Hz Gain 1 dB Q 1"),
            ),
        ] {
            assert_eq!(paste(&rig.eq, HERE, "Mine", text), Err(error));
        }
        assert_eq!(rig.eq.state(), before);
    }

    #[tokio::test]
    async fn a_pasted_preset_is_an_own_one() {
        let rig = Rig::new().await;
        rig.eq.edit(|s| s.set_taste(HERE, X));
        paste(&rig.eq, HERE, " Evening ", PRESET).unwrap();
        paste(&rig.eq, HERE, " ", PRESET).unwrap();
        let first = rig.saved("own:1");
        assert_eq!((first.name.as_str(), first.unnamed), ("Evening", None));
        let second = rig.saved("own:2");
        assert_eq!(second.name, "");
        assert_eq!(second.unnamed, Some(Unnamed::CustomCorrection));
        for own in [first, second] {
            assert_eq!((own.kind, own.taste), (PresetKind::Own, Some(X)));
            assert_eq!((own.bands.len(), own.credit), (1, None));
            assert_eq!(own.original, own.bands);
        }
        assert_eq!(rig.preset(HERE).as_deref(), Some("own:2"));
    }

    #[tokio::test]
    async fn without_an_output_nothing_changes() {
        let rig = Rig::ready().await;
        rig.pick(HERE, OPRA).await.unwrap();
        let before = rig.eq.state();
        let refused = Err(EqError::NoOutput);
        assert_eq!(rig.pick("", HD_650).await, refused.clone().map(|()| true));
        assert_eq!(rig.pick("", OPRA).await, refused.clone().map(|()| true));
        assert_eq!(rig.site.asked(), [""; 0]);
        assert_eq!(paste(&rig.eq, "", "Mine", PRESET), refused);
        assert_eq!(use_preset(&rig.eq, "", Some(OPRA)).map(drop), refused);
        let changed = change(&rig.eq, "", |s| {
            s.set_taste("", X);
            Ok(())
        });
        assert_eq!(changed, refused);
        assert_eq!(hold(&rig.eq, "", true), refused);
        assert_eq!(rig.eq.state(), before);
        assert_eq!(rig.eq.edit(|s| s.profile("")), Default::default());

        // Before the first reading.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let store = EqStore::open(path.join("equalizer.json"));
        let eq = Equalizer::new(store, path.into(), path.into(), Box::new(|_| {}));
        let before = eq.state();
        assert_eq!(eq.toggle(), None);
        assert_eq!(eq.state(), before);
        assert!(!eq.is_used());
    }

    #[tokio::test]
    async fn toggle_switches_the_output_playing_now() {
        let rig = Rig::new().await;
        rig.switch(THERE, false);
        assert_eq!(rig.eq.toggle(), Some(Toggled::Off));
        assert!(!rig.is_on(HERE));
        assert_eq!(rig.eq.toggle(), Some(Toggled::On));
        assert!(rig.is_on(HERE) && !rig.is_on(THERE));

        // Not one is lost.
        let toggles = (0..4).map(|_| {
            let eq = Arc::clone(&rig.eq);
            std::thread::spawn(move || (0..25).for_each(|_| assert!(eq.toggle().is_some())))
        });
        let rev = rig.eq.state().rev;
        for thread in toggles.collect::<Vec<_>>() {
            thread.join().unwrap();
        }
        assert!(rig.is_on(HERE));
        assert_eq!(rig.eq.state().rev, rev + 100);
    }

    #[tokio::test]
    async fn toggle_in_bit_perfect_changes_nothing() {
        let rig = Rig::ready().await;
        rig.pick(HERE, OPRA).await.unwrap();
        let modes = Modes {
            bit_perfect: true,
            ..Modes::default()
        };
        rig.eq.set_modes(modes);
        let before = rig.eq.state();
        assert_eq!(rig.eq.toggle(), Some(Toggled::BitPerfect));
        assert_eq!(rig.eq.state(), before);
        assert!(rig.is_on(HERE));
        assert_eq!(json(Toggled::BitPerfect), "bitPerfect");
        assert_eq!(
            (json(Toggled::On), json(Toggled::Off)),
            (json("on"), json("off"))
        );
    }

    #[tokio::test]
    async fn trying_versions_leaves_only_the_last() {
        let rig = Rig::ready().await;
        let try_out = |id| pick(&rig.eq, &rig.headphones, HERE, id, true);
        rig.switch(HERE, false);
        for id in [HD_650, OPRA, SUNDARA] {
            assert_eq!(try_out(id).await, Ok(true));
            assert!(rig.saved(id).trial);
        }
        assert!(rig.is_on(HERE));

        // A crash or the end of SONE: in the file it is an ordinary choice, the others are gone.
        rig.eq.flush();
        let store = EqStore::open(rig.dir.path().join("equalizer.json"));
        let left = store.presets();
        assert_eq!(left.len(), 1);
        assert_eq!((left[0].id.as_str(), left[0].trial), (SUNDARA, false));
        assert_eq!(store.profile(HERE).preset.as_deref(), Some(SUNDARA));

        // Leaving the view.
        rig.eq.edit(|s| s.end_trial());
        assert_eq!(rig.eq.state().presets, left);
    }

    #[tokio::test]
    async fn a_trial_that_arrives_after_leaving_is_a_choice() {
        let rig = Rig::ready().await;
        let (picked, gate) = rig.slow_pick(gzipped(PRESET), true).await;
        rig.eq.edit(|s| s.end_trial());
        gate.add_permits(1);
        assert_eq!(picked.await, Ok(true));
        assert!(!rig.saved(HD_650).trial);
    }

    /// Leaving "Other versions" while the last one clicked is on its way.
    #[tokio::test]
    async fn a_late_version_replaces_the_one_tried_before() {
        type Act = fn(&mut EqStore);
        let nothing: Act = |_| {};
        let there: Act = |s| {
            s.use_preset(THERE, Some(SUNDARA)).unwrap();
        };
        let there_for_a_moment: Act = |s| {
            s.use_preset(THERE, Some(SUNDARA)).unwrap();
            s.use_preset(THERE, None).unwrap();
        };
        let edited_there: Act = |s| {
            s.edit_bands(THERE, vec![band(100.0, 1.0)]).unwrap();
            s.use_preset(THERE, None).unwrap();
        };
        for (what, was_trial, before, meanwhile, arrives, left) in [
            ("tried", true, nothing, nothing, true, vec![HD_650]),
            (
                "left twice",
                true,
                nothing,
                |s| s.end_trial(),
                true,
                vec![HD_650],
            ),
            ("failed", true, nothing, nothing, false, vec![SUNDARA]),
            (
                "ordinary",
                false,
                nothing,
                nothing,
                true,
                vec![SUNDARA, HD_650],
            ),
            (
                "used there",
                true,
                there,
                nothing,
                true,
                vec![SUNDARA, HD_650],
            ),
            (
                "chosen there",
                true,
                nothing,
                there,
                true,
                vec![SUNDARA, HD_650],
            ),
            (
                "chosen there and left",
                true,
                nothing,
                there_for_a_moment,
                true,
                vec![SUNDARA, HD_650],
            ),
            (
                "chosen there before",
                true,
                there_for_a_moment,
                nothing,
                true,
                vec![SUNDARA, HD_650],
            ),
            (
                "edited there",
                true,
                there,
                edited_there,
                true,
                vec![SUNDARA, HD_650],
            ),
        ]
            as [(&str, bool, Act, Act, bool, Vec<&str>); 9]
        {
            let rig = Rig::ready().await;
            pick(&rig.eq, &rig.headphones, HERE, SUNDARA, was_trial)
                .await
                .unwrap();
            rig.eq.edit(before);
            let answer = if arrives { gzipped(PRESET) } else { missing() };
            let (picked, gate) = rig.slow_pick(answer, true).await;
            rig.eq.edit(|s| s.end_trial());
            rig.eq.edit(meanwhile);
            gate.add_permits(1);
            assert_eq!(picked.await.is_ok(), arrives, "{what}");
            let presets = rig.eq.state().presets;
            let ids: Vec<_> = presets.iter().map(|p| p.id.as_str()).collect();
            assert_eq!(ids, left, "{what}");
            assert!(presets.iter().all(|p| !p.trial), "{what}");
            let used = if arrives { HD_650 } else { SUNDARA };
            assert_eq!(rig.preset(HERE).as_deref(), Some(used), "{what}");
        }

        // An undo can't bring back what was only tried there as well.
        let rig = Rig::ready().await;
        for output in [HERE, THERE] {
            pick(&rig.eq, &rig.headphones, output, SUNDARA, true)
                .await
                .unwrap();
        }
        let (picked, gate) = rig.slow_pick(gzipped(PRESET), true).await;
        rig.eq.edit(|s| s.end_trial());
        let undo = use_preset(&rig.eq, THERE, None).unwrap();
        gate.add_permits(1);
        assert_eq!(picked.await, Ok(true));
        assert!(!rig.eq.edit(|s| s.undo(undo)));
        assert_eq!(rig.preset(THERE), None);

        // Another one is picked before that one arrives.
        let rig = Rig::ready().await;
        pick(&rig.eq, &rig.headphones, HERE, SUNDARA, true)
            .await
            .unwrap();
        let (picked, gate) = rig.slow_pick(gzipped(PRESET), true).await;
        rig.eq.edit(|s| s.end_trial());
        rig.pick(HERE, OPRA).await.unwrap();
        gate.add_permits(1);
        assert_eq!(picked.await, Ok(false));
        let presets = rig.eq.state().presets;
        assert_eq!(presets.len(), 1);
        assert_eq!(presets[0].id, OPRA);
    }

    /// Commands can overtake each other, but not unnoticed.
    #[tokio::test]
    async fn the_highest_revision_shows_what_was_last() {
        let rig = Rig::new().await;
        let threads = [1.0, -1.0].map(|sign| {
            let eq = Arc::clone(&rig.eq);
            std::thread::spawn(move || {
                for step in 1..=20 {
                    let taste = [sign * f64::from(step) / 2.0; 5];
                    eq.edit(|s| s.set_taste(HERE, taste));
                }
            })
        });
        for thread in threads {
            thread.join().unwrap();
        }
        let sent = rig.sent.lock().unwrap().clone();
        let newest = sent.iter().max_by_key(|s| s.rev).unwrap();
        assert_eq!(*newest, rig.eq.state());
        let saved = rig.eq.edit(|s| s.effective_taste(HERE));
        assert_eq!(newest.current.taste, saved);
        assert_eq!(saved[0].abs(), 10.0);
    }

    #[tokio::test]
    async fn answers_as_json() {
        let rig = Rig::ready().await;
        assert_eq!(
            json(Loaded { incomplete: true }),
            json!({"incomplete": true})
        );
        let hits = rig.headphones.search("hd 650");
        assert_eq!(
            json(&hits[0]),
            json!({
                "id": "sennheiserhd650",
                "name": "Sennheiser HD 650",
                "makers": ["oratory1990", "AutoEq"],
            })
        );
        let found = json(rig.headphones.model("sennheiserhd650").unwrap());
        assert_eq!(found["model"]["id"], "sennheiserhd650");
        assert_eq!(found["model"]["versions"][0]["id"], OPRA);
        assert_eq!(found["model"]["versions"][0]["credit"]["viaOpra"], true);
        assert_eq!(found["choice"], json!({"use": OPRA}));
        assert_eq!(found["incomplete"], false);
        let hits = rig.headphones.search("sundara");
        let found = json(rig.headphones.model(&hits[0].id).unwrap());
        assert!(found["choice"]["ask"]["options"][0]["label"].is_string());
        assert!(found["choice"]["ask"]["notSure"].is_string());

        let undo = use_preset(&rig.eq, HERE, None).unwrap();
        assert!(json(undo).is_u64());
        assert_eq!(json(EqError::NoOutput), json!({"kind": "noOutput"}));
        assert_eq!(json(EqError::UnknownModel), json!({"kind": "unknownModel"}));
        assert_eq!(json(EqError::TextTooLong), json!({"kind": "textTooLong"}));
        assert_eq!(
            json(EqError::NothingToRead),
            json!({"kind": "nothingToRead"})
        );
        assert_eq!(
            json(EqError::UnreadableLine {
                line: 3,
                text: "x".into()
            }),
            json!({"kind": "unreadableLine", "line": 3, "text": "x"})
        );
        assert_eq!(
            json(EqError::TooManyBands { max: 32 }),
            json!({"kind": "tooManyBands", "max": 32})
        );
    }
}
