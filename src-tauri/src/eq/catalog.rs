//! Turns the preset lists into headphones to search and choose from.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::Serialize;
use unicode_normalization::UnicodeNormalization;

use super::filter::Band;
use super::lists::{AutoEqRow, Lists, OpraRow};
use super::sources::encode;
use super::store::{Credit, Preset, PresetKind};

/// `reduced` ones are made for simpler equalizers.
#[derive(Clone, PartialEq, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    /// As in `Preset`.
    pub id: String,
    pub label: String,
    pub credit: Credit,
    pub reduced: bool,
}

/// `versions` is never empty and has the best first, the reduced ones last.
#[derive(Clone, PartialEq, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: String,
    pub name: String,
    pub versions: Vec<Version>,
}

/// `makers` are those of its versions, the best version's first.
#[derive(Clone, PartialEq, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelHit {
    pub id: String,
    pub name: String,
    pub makers: Vec<String>,
}

/// The strings are ids of versions.
#[derive(Clone, PartialEq, Debug, Serialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Choice {
    Use(String),
    Ask {
        options: Vec<Version>,
        not_sure: String,
    },
}

const AUTOEQ_PAGES: &str = "https://github.com/jaakkopasanen/AutoEq/tree/master/results/";
const OPRA_PAGE: &str = "https://github.com/opra-project/OPRA";
const ORATORY: &str = "oratory1990";
const HARMAN: &str = "harman target";
/// Names are shorter.
const MAX_QUERY_CHARS: usize = 200;

/// Another name for a model, and the one AutoEq uses. Checked by hand: both are the same product.
#[rustfmt::skip]
const ALIASES: [(&str, &str); 60] = [
    ("Bose QC45", "Bose QuietComfort 45"),
    ("Samsung SM-R510 Galaxy Buds 2 Pro", "Samsung Galaxy Buds2 Pro"),
    ("B&O H95", "Bang & Olufsen Beoplay H95"),
    ("Bang & Olufsen H95", "Bang & Olufsen Beoplay H95"),
    ("TRUTHEAR Zero", "Truthear x Crinacle Zero"),
    ("TRUTHEAR Zero Red", "Truthear x Crinacle Zero RED"),
    ("Bose 700 Headphone", "Bose Noise Cancelling Headphones 700"),
    ("Bose Headphone 700", "Bose Noise Cancelling Headphones 700"),
    ("Bose QC20", "Bose QuietComfort 20"),
    ("Bose QC25", "Bose QuietComfort 25"),
    ("Samsung SM-R170 Galaxy Buds", "Samsung Galaxy Buds"),
    ("Samsung SM-R175 Galaxy Buds+", "Samsung Galaxy Buds Plus"),
    ("Samsung SM-R177 Galaxy Buds 2", "Samsung Galaxy Buds2"),
    ("Samsung SM-R190 Galaxy Buds Pro", "Samsung Galaxy Buds Pro"),
    ("Samsung SM-R630 Galaxy Buds3 Pro", "Samsung Galaxy Buds3 Pro"),
    ("Samsung EO-IG955", "Samsung AKG EO-IG955"),
    ("Samsung EO-IG955 (AKG)", "Samsung AKG EO-IG955"),
    ("Apple AirPods Pro (1st gen)", "Apple AirPods Pro"),
    ("HIFIMAN Arya Stealth", "HIFIMAN Arya Stealth Magnet Version"),
    ("SteelSeries Nova Pro Wireless", "SteelSeries Arctis Nova Pro Wireless"),
    ("Sennheiser Momentum 2 True Wireless", "Sennheiser Momentum True Wireless 2"),
    ("Sennheiser Momentum 3 True Wireless", "Sennheiser Momentum True Wireless 3"),
    ("Sennheiser CX 400BT True Wireless", "Sennheiser CX 400BT"),
    ("Sennheiser PXC550-II", "Sennheiser PXC 550-II Wireless"),
    ("Sennheiser G4ME ONE", "Sennheiser GAME ONE"),
    ("Sennheiser HE90 \"Orpheus\"", "Sennheiser HE 90 Orpheus"),
    ("Sennheiser HE1", "Sennheiser HE 1 Orpheus 2"),
    ("Beyerdynamic T1 2nd", "Beyerdynamic T1 (2nd Gen)"),
    ("Beyerdynamic T1 2nd Generation", "Beyerdynamic T1 (2nd Gen)"),
    ("Beyerdynamic T1 3rd", "Beyerdynamic T1 (3rd Gen)"),
    ("Beyerdynamic T1 3rd Generation", "Beyerdynamic T1 (3rd Gen)"),
    ("Beyerdynamic T5 3rd", "Beyerdynamic T5 (3rd Gen)"),
    ("Beyerdynamic T5 3rd Generation", "Beyerdynamic T5 (3rd Gen)"),
    ("Beyerdynamic DT880 Edition 600 Ohm", "Beyerdynamic DT 880 Edition (600 Ohm)"),
    ("B&O H9", "Bang & Olufsen Beoplay H9"),
    ("Bang & Olufsen H9", "Bang & Olufsen Beoplay H9"),
    ("B&O H9i", "Bang & Olufsen Beoplay H9i"),
    ("Bang & Olufsen H9i", "Bang & Olufsen Beoplay H9i"),
    ("Moondrop Blessing 2 Dusk", "Moondrop x Crinacle Blessing2 Dusk"),
    ("TFZ Galaxy T2", "TFZ T2 Galaxy"),
    ("Sivga Phoenix", "Sivga Audio Phoenix"),
    ("Sivga SV021 Robin", "Sivga Audio Robin"),
    ("Mark Levinson 5909", "Mark Levinson No 5909"),
    ("HEDD Heddphone Two", "HEDD Heddphone 2"),
    ("AKG N400NC", "AKG N400"),
    ("STAX Lambda Pro", "Stax SR-Lambda Pro"),
    ("Astro A40 TR", "ASTRO Gaming A40 TR"),
    ("Drop + THX Panda", "Massdrop Panda"),
    ("Final Audio D8000 Pro", "Final Audio D8000 Pro Edition"),
    ("Beats EP", "Beats EP On-Ear"),
    ("1MORE H1701 Triple Driver Over-Ear", "1MORE Triple Driver Over Ear"),
    ("Massdrop Plus Universal IEMs", "Massdrop Plus Universal IEM"),
    ("MrSpeakers Ether C Flow", "Dan Clark Audio Ether C Flow"),
    ("MrSpeakers Ether Flow", "Dan Clark Audio Ether Flow"),
    ("MrSpeakers Ether Flow 1.1", "Dan Clark Audio Ether Flow 1.1"),
    ("MrSpeakers Ether CX", "Dan Clark Audio Ether CX"),
    ("MrSpeakers Aeon Open", "Dan Clark Audio Aeon Open"),
    ("MrSpeakers Aeon Closed", "Dan Clark Audio Aeon Flow Closed"),
    ("MrSpeakers Aeon Flow Closed", "Dan Clark Audio Aeon Flow Closed"),
    ("MrSpeakers Ether C Flow 1.1", "Dan Clark Audio Ether C Flow 1.1"),
];

/// Beyerdynamic's DT numbers that the lists also have without the "Pro". It's the same headphones,
/// unlike with the DT 770 and DT 990.
const ALWAYS_PRO: [&str; 2] = ["1990", "1770"];

/// How details name ear pads and tips by other makers. On headphones with one of the second names
/// they are its own. Checked by hand.
const OTHER_PADS: [(&str, &[&str]); 14] = [
    ("3rd party", &[]),
    ("Aliexpress", &[]),
    ("Alpha Pads", &["MrSpeakers", "Dan Clark"]),
    ("Alpha earpads", &["MrSpeakers", "Dan Clark"]),
    ("Brainwavz", &["Brainwavz"]),
    ("Dekoni", &["Dekoni"]),
    ("Geekria", &["Geekria"]),
    ("Grado", &["Grado"]),
    ("Massdrop", &["Massdrop", "Drop"]),
    // Headphones by Audio-Technica.
    ("MSR7", &["Audio-Technica"]),
    ("Vesper", &["Vesper"]),
    // Wicked Cushions.
    ("WC pads", &[]),
    ("Yaxi", &["Yaxi"]),
    ("ZMF", &["ZMF"]),
];

/// Keys of words that mean the same in a search. They never join models.
const SAME_WORDS: [(&str, &str); 10] = [
    ("+", "plus"),
    ("&", "and"),
    ("2", "ii"),
    ("3", "iii"),
    ("2", "2nd"),
    ("3", "3rd"),
    ("gen", "generation"),
    ("shuoer", "letshuoer"),
    ("bowers&wilkins", "b&w"),
    ("noisecancellingheadphones700", "nc700"),
];

/// Words a search does without if nothing has them.
const FILLERS: [&str; 6] = [
    "headphones",
    "earphones",
    "earbuds",
    "generation",
    "drop",
    "massdrop",
];

/// Made from one download of the lists. Nothing in it depends on the order of their lines.
#[derive(Default)]
pub struct Catalog {
    /// Sorted by id.
    models: Vec<Entry>,
    /// The place in `models` for each id, and for the keys of `ALIASES`.
    places: HashMap<String, usize>,
    presets: HashMap<String, Preset>,
    /// The place in `models` for each preset.
    owners: HashMap<String, usize>,
    /// As in `Lists`.
    incomplete: bool,
}

struct Entry {
    model: Model,
    choice: Choice,
    names: Vec<SearchName>,
    /// See `ALWAYS_PRO`.
    pro_name: Option<SearchName>,
}

/// What the lists have for one model.
#[derive(Default)]
struct Rows<'a> {
    autoeq: Vec<&'a AutoEqRow>,
    opra: Vec<&'a OpraRow>,
}

impl Catalog {
    pub fn build(l: &Lists) -> Self {
        let aliases: HashMap<_, _> = ALIASES
            .iter()
            .map(|(other, name)| (name_key(other), name_key(name)))
            .collect();
        let id = |name: &str| {
            let id = model_id(name)?;
            Some(aliases.get(&id).cloned().unwrap_or(id))
        };
        let mut rows: BTreeMap<String, Rows> = BTreeMap::new();
        for row in &l.index {
            if let Some(id) = id(&row.name) {
                rows.entry(id).or_default().autoeq.push(row);
            }
        }
        for row in &l.opra {
            if let Some(id) = id(&opra_name(row)) {
                rows.entry(id).or_default().opra.push(row);
            }
        }

        let recommended: HashSet<_> = l.recommended.iter().map(String::as_str).collect();
        let mut catalog = Self {
            incomplete: l.incomplete,
            ..Self::default()
        };
        for (id, rows) in rows {
            catalog.add(id, rows, &recommended);
        }
        for (other, id) in aliases {
            if let Some(place) = catalog.places.get(&id) {
                catalog.places.insert(other, *place);
            }
        }
        catalog
    }

    fn add(&mut self, id: String, rows: Rows, recommended: &HashSet<&str>) {
        let autoeq: BTreeSet<_> = rows.autoeq.iter().map(|r| r.name.clone()).collect();
        let opra: BTreeSet<_> = rows.opra.iter().map(|r| opra_name(r)).collect();
        // AutoEq writes names more evenly.
        let Some(name) = autoeq.first().or(opra.first()).cloned() else {
            return;
        };

        let mut ranked: Vec<_> = rows
            .autoeq
            .iter()
            .map(|row| Candidate {
                rank: match recommended.contains(row.path.as_str()) {
                    true => Rank::Recommended,
                    false => Rank::AutoEq,
                },
                version: autoeq_version(row, &rows.autoeq),
                bands: Vec::new(),
            })
            .collect();
        let shown = without_duplicates(&rows.opra);
        let others = self.has_other_versions(rows.autoeq.len() + shown.len());
        for row in &rows.opra {
            let version = opra_version(row);
            let bands = row.bands.clone();
            if shown.contains(&row.id) {
                ranked.push(Candidate {
                    rank: opra_rank(row),
                    version,
                    bands,
                });
            } else {
                // Someone may have saved its id.
                self.add_preset(&name, &version, bands, others);
            }
        }
        ranked.sort_by_cached_key(Candidate::order);

        let with_rank = |wanted: Rank| {
            let versions = ranked.iter().filter(move |c| c.rank == wanted);
            versions.map(|c| &c.version).filter(|v| !v.reduced)
        };
        let asks = with_rank(Rank::ExactHarman).count() == 0 && with_rank(Rank::Harman).count() > 1;
        let choice = if asks {
            let options: Vec<_> = with_rank(Rank::Harman)
                .chain(with_rank(Rank::HarmanOtherPads))
                .cloned()
                .collect();
            let not_sure = with_rank(Rank::Recommended).next().unwrap_or(&options[0]);
            Choice::Ask {
                not_sure: not_sure.id.clone(),
                options,
            }
        } else {
            Choice::Use(ranked[0].version.id.clone())
        };

        let mut versions = Vec::new();
        for Candidate { version, bands, .. } in ranked {
            self.add_preset(&name, &version, bands, others);
            versions.push(version);
        }
        let names = autoeq.iter().chain(&opra);
        let names = names.map(|n| SearchName::new(&with_plain_letters(n)));
        let names = names.collect::<BTreeSet<_>>().into_iter().collect();
        let pro_name = with_pro(&name).map(|n| SearchName::new(&n));
        self.places.insert(id.clone(), self.models.len());
        self.models.push(Entry {
            model: Model { id, name, versions },
            choice,
            names,
            pro_name,
        });
    }

    /// For headphones with this many. A list that is missing could have more.
    pub fn has_other_versions(&self, versions: usize) -> Option<bool> {
        match versions > 1 {
            true => Some(true),
            false => (!self.incomplete).then_some(false),
        }
    }

    fn add_preset(
        &mut self,
        name: &str,
        version: &Version,
        bands: Vec<Band>,
        has_other_versions: Option<bool>,
    ) {
        let preset = Preset {
            id: version.id.clone(),
            kind: PresetKind::Headphones,
            name: name.to_owned(),
            unnamed: None,
            version: Some(version.label.clone()),
            credit: Some(version.credit.clone()),
            has_other_versions,
            based_on: None,
            bands,
            original: Vec::new(),
            taste: None,
            trial: false,
        };
        // Its model is added next.
        self.owners.insert(preset.id.clone(), self.models.len());
        self.presets.insert(preset.id.clone(), preset);
    }

    /// The words can be parts of words and in any order. "qc" also finds "QuietComfort", after
    /// everything with those letters.
    pub fn search(&self, q: &str, limit: usize) -> Vec<ModelHit> {
        let q: String = q.chars().take(MAX_QUERY_CHARS).collect();
        let words = with_plain_letters(&q);
        let words = words.split_whitespace().map(name_key);
        let mut words: Vec<_> = words.filter(|w| !w.is_empty()).collect();
        let mut found = self.find(&words);
        if found.is_empty() {
            // Also while such a word is being typed.
            words.retain(|word| !FILLERS.iter().any(|f| f.starts_with(word.as_str())));
            found = self.find(&words);
        }
        let hits = found.into_iter().take(limit);
        hits.map(|entry| {
            let mut makers: Vec<String> = Vec::new();
            for version in &entry.model.versions {
                if !makers.contains(&version.credit.maker) {
                    makers.push(version.credit.maker.clone());
                }
            }
            ModelHit {
                id: entry.model.id.clone(),
                name: entry.model.name.clone(),
                makers,
            }
        })
        .collect()
    }

    /// Best first. Nothing without words.
    fn find(&self, words: &[String]) -> Vec<&Entry> {
        if words.is_empty() {
            return Vec::new();
        }
        let long = |word: &String| match word.strip_prefix("qc") {
            Some(rest) => format!("quietcomfort{rest}"),
            None => word.clone(),
        };
        let long: Vec<_> = words.iter().map(long).collect();
        let [typed, long] =
            [words, &long].map(|words| words.iter().map(|w| spellings(w)).collect());
        let mut found: Vec<_> = self
            .models
            .iter()
            .filter_map(|entry| {
                let best = |words: &Vec<_>| {
                    // "dt 990 pro" is not about the DT 1990.
                    let pro = entry.pro_name.as_ref().and_then(|n| n.fit(words));
                    let pro = pro.filter(|fit| fit.part != Part::Inside).map(|fit| Fit {
                        is_other_spelling: true,
                        ..fit
                    });
                    let names = entry.names.iter().filter_map(|n| n.fit(words));
                    names.chain(pro).min()
                };
                let fit = match best(&typed) {
                    Some(fit) => (false, fit),
                    None => (true, best(&long)?),
                };
                // The more people measured it, the better known it is.
                let measured = entry.model.versions.len();
                Some((fit, Reverse(measured), entry.model.name.len(), entry))
            })
            .collect();
        // Keeps the order of the ids where all of that is equal.
        found.sort_by_key(|(fit, measured, length, _)| (*fit, *measured, *length));
        found.into_iter().map(|(.., entry)| entry).collect()
    }

    fn entry(&self, id: &str) -> Option<&Entry> {
        self.places.get(id).map(|place| &self.models[*place])
    }

    pub fn model(&self, id: &str) -> Option<&Model> {
        self.entry(id).map(|entry| &entry.model)
    }

    /// The headphones of a saved preset. Its id can be gone, as AutoEq's have the name in them.
    pub fn model_of(&self, version: &str, name: &str) -> Option<&Model> {
        let by_name = || self.places.get(&model_id(name)?);
        let place = self.owners.get(version).or_else(by_name)?;
        Some(&self.models[*place].model)
    }

    pub fn is_incomplete(&self) -> bool {
        self.incomplete
    }

    /// What to use when someone picks this model.
    pub fn choose(&self, id: &str) -> Option<Choice> {
        self.entry(id).map(|entry| entry.choice.clone())
    }

    /// The preset for the id of a version. Those by AutoEq have no bands yet.
    pub fn preset(&self, version: &str) -> Option<Preset> {
        self.presets.get(version).cloned()
    }

    pub fn has_preset(&self, version: &str) -> bool {
        self.presets.contains_key(version)
    }

    pub fn presets(&self) -> impl Iterator<Item = &Preset> {
        self.presets.values()
    }
}

/// Best first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    ExactHarman,
    /// "Harman Target • …"
    Harman,
    Recommended,
    OtherTarget,
    AutoEq,
    /// "Harman Target • …" with ear pads or tips by another maker.
    HarmanOtherPads,
}

struct Candidate {
    rank: Rank,
    version: Version,
    bands: Vec<Band>,
}

impl Candidate {
    /// If AutoEq recommends two, the one measured by oratory1990 comes first.
    fn order(&self) -> (bool, Rank, bool, String, String) {
        let v = &self.version;
        let by_others = v
            .credit
            .measured_by
            .as_deref()
            .is_some_and(|by| by != ORATORY);
        (
            v.reduced,
            self.rank,
            by_others,
            name_key(&v.label),
            v.id.clone(),
        )
    }
}

fn opra_rank(row: &OpraRow) -> Rank {
    let details = row.details.to_lowercase();
    match details.strip_prefix(HARMAN) {
        Some("") => Rank::ExactHarman,
        Some(rest) if rest.trim_start().starts_with('•') => match has_other_pads(row) {
            true => Rank::HarmanOtherPads,
            false => Rank::Harman,
        },
        _ => Rank::OtherTarget,
    }
}

/// The ids to show. The others have the bands or the label of one of these.
fn without_duplicates<'a>(rows: &[&'a OpraRow]) -> HashSet<&'a String> {
    let mut rows = rows.to_vec();
    rows.sort_by_cached_key(|row| {
        let is_exact = opra_rank(row) == Rank::ExactHarman;
        let has_link = row.link.is_some();
        let label = name_key(&row.details);
        (
            is_reduced(&row.details),
            !is_exact,
            !has_link,
            label,
            row.id.clone(),
        )
    });
    let mut kept: Vec<&OpraRow> = Vec::new();
    for row in rows {
        let label = name_key(&row.details);
        let is_same = |k: &&OpraRow| k.bands == row.bands || name_key(&k.details) == label;
        if !kept.iter().any(is_same) {
            kept.push(row);
        }
    }
    kept.into_iter().map(|row| &row.id).collect()
}

/// Not by the maker of the headphones.
fn has_other_pads(row: &OpraRow) -> bool {
    const PARTS: [&str; 8] = [
        "pad", "pads", "earpad", "earpads", "tip", "tips", "eartip", "eartips",
    ];
    let details = SearchName::new(&row.details);
    let name = SearchName::new(&opra_name(row));
    PARTS.iter().any(|part| details.has_words(part))
        && OTHER_PADS.iter().any(|(maker, own)| {
            details.has_words(maker) && !own.iter().any(|own| name.has_words(own))
        })
}

fn opra_version(row: &OpraRow) -> Version {
    Version {
        id: format!("opra:{}", row.id),
        label: match row.details.as_str() {
            "" => ORATORY.into(),
            details => details.into(),
        },
        credit: Credit {
            maker: ORATORY.into(),
            measured_by: None,
            link: row.link.clone().or_else(|| Some(OPRA_PAGE.into())),
            via_opra: true,
        },
        reduced: is_reduced(&row.details),
    }
}

fn autoeq_version(row: &AutoEqRow, of_model: &[&AutoEqRow]) -> Version {
    let is_same = |r: &&&AutoEqRow| (&r.measured_by, &r.rig) == (&row.measured_by, &row.rig);
    let label = match &row.rig {
        _ if of_model.iter().filter(is_same).count() > 1 => row.path.clone(),
        Some(rig) => format!("{} • {rig}", row.measured_by),
        None => row.measured_by.clone(),
    };
    let folder: Vec<_> = row.path.split('/').map(encode).collect();
    Version {
        id: format!("autoeq:{}", row.path),
        label,
        credit: Credit {
            maker: "AutoEq".into(),
            measured_by: Some(row.measured_by.clone()),
            link: Some(format!("{AUTOEQ_PAGES}{}", folder.join("/"))),
            via_opra: false,
        },
        reduced: false,
    }
}

/// Made for an equalizer with fixed or few bands.
fn is_reduced(details: &str) -> bool {
    const FOR: [&str; 8] = [
        "graphic", "octave", "samsung", "spotify", "android", "wavelet", "poweramp", "moode",
    ];
    let details = details.to_lowercase();
    let has_count = details.match_indices("band").any(|(at, _)| {
        let before = details[..at].strip_suffix([' ', '-']);
        before.is_some_and(|b| b.ends_with(|c: char| c.is_ascii_digit()))
    });
    let words = SearchName::new(&details);
    has_count
        || FOR.iter().any(|word| details.contains(word))
        || words.has_words("in-app")
        || words.has_words("bad seal")
}

fn opra_name(row: &OpraRow) -> String {
    match row.vendor.as_str() {
        "" => row.model.clone(),
        vendor => format!("{vendor} {}", row.model),
    }
}

/// The name's key, or the name itself if it has none, like "---". `None` if there is nothing to
/// see in it.
fn model_id(name: &str) -> Option<String> {
    let key = name_key(name);
    if !key.is_empty() {
        return Some(key);
    }
    let is_visible = |c: char| !c.is_whitespace() && !is_invisible(c);
    name.contains(is_visible).then(|| name.to_owned())
}

/// For the search only. Taking accents off doesn't change these letters.
fn with_plain_letters(name: &str) -> String {
    name.replace(['ø', 'Ø'], "o").replace(['ł', 'Ł'], "l")
}

fn with_pro(name: &str) -> Option<String> {
    let key = name_key(name);
    ALWAYS_PRO.iter().find_map(|number| {
        let rest = key.strip_prefix("beyerdynamicdt")?.strip_prefix(number)?;
        let has_it = rest.starts_with("pro");
        (!has_it).then(|| name.replacen(number, &format!("{number} Pro"), 1))
    })
}

/// The word itself, then its other spellings.
fn spellings(word: &str) -> Vec<&str> {
    let others = SAME_WORDS.iter().filter_map(|(a, b)| match word {
        _ if word == *a => Some(*b),
        _ if word == *b => Some(*a),
        _ => None,
    });
    std::iter::once(word).chain(others).collect()
}

/// Equal for names that differ only in case, accents, spaces, hyphens, underscores and invisible
/// characters.
pub fn name_key(s: &str) -> String {
    SearchName::new(s).key
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct SearchName {
    key: String,
    /// Where words and numbers begin in `key`.
    starts: Vec<usize>,
}

impl SearchName {
    fn new(name: &str) -> Self {
        let mut key = String::with_capacity(name.len());
        let mut starts = Vec::new();
        let mut last = None;
        // In other scripts such a mark can make another letter.
        let mut can_have_accent = true;
        for c in name.chars().flat_map(char::to_lowercase).nfd() {
            if c.is_whitespace() || matches!(c, '-' | '_' | '\u{2010}'..='\u{2015}') {
                last = None;
                continue;
            }
            let is_accent = matches!(c, '\u{300}'..='\u{36f}');
            if is_invisible(c) || is_accent && can_have_accent {
                continue;
            }
            can_have_accent = c.is_ascii_alphabetic();
            let kind = Some((c.is_alphabetic(), c.is_numeric()));
            if kind != last {
                starts.push(key.len());
            }
            last = kind;
            key.push(c);
        }
        Self { key, starts }
    }

    fn is_boundary(&self, at: usize) -> bool {
        at == self.key.len() || self.starts.binary_search(&at).is_ok()
    }

    /// Only whole ones. Spaces and hyphens make no difference here either.
    fn has_words(&self, words: &str) -> bool {
        self.place(&name_key(words))
            .is_some_and(|place| place.part == Part::Whole)
    }

    /// The best place of a word.
    fn place(&self, word: &str) -> Option<Place> {
        if !self.key.contains(word) {
            return None;
        }
        let starts = self.starts.iter();
        let starts = starts.filter(|start| self.key[**start..].starts_with(word));
        let places = starts.map(|start| self.place_of(start + word.len()));
        places.min().or(Some(Place {
            part: Part::Inside,
            isnt_last: true,
        }))
    }

    /// For something that begins with a word and goes to `end`.
    fn place_of(&self, end: usize) -> Place {
        Place {
            part: match self.is_boundary(end) {
                true => Part::Whole,
                false => Part::Beginning,
            },
            isnt_last: end != self.key.len(),
        }
    }

    /// `None` if a word is missing. Each word comes with its spellings; those not typed count only
    /// as whole words.
    fn fit(&self, words: &[Vec<&str>]) -> Option<Fit> {
        let mut fit = Fit {
            part: Part::Whole,
            isnt_last: true,
            is_apart: true,
            has_more: true,
            is_other_spelling: false,
        };
        for spellings in words {
            let typed = self.place(spellings[0]);
            let others = spellings[1..].iter().filter_map(|other| self.place(other));
            let others = others.filter(|place| place.part == Part::Whole);
            let place = typed.into_iter().chain(others).min()?;
            fit.part = fit.part.max(place.part);
            fit.isnt_last &= place.isnt_last;
            fit.is_other_spelling |= typed.is_none();
        }

        // All of them in a row, wherever the spaces are.
        let mut rows: Vec<_> = self.starts.iter().map(|start| (*start, *start)).collect();
        for spellings in words {
            let next = |(start, at): (usize, usize)| {
                let rest = &self.key[at..];
                let found = spellings
                    .iter()
                    .filter(move |word| rest.starts_with(**word));
                found.map(move |word| (start, at + word.len()))
            };
            rows = rows.into_iter().flat_map(next).collect();
        }
        let rows = rows.into_iter();
        if let Some((row, start)) = rows.map(|(start, end)| (self.place_of(end), start)).min() {
            fit.part = fit.part.min(row.part);
            fit.isnt_last &= row.isnt_last;
            fit.is_apart = false;
            fit.has_more = row.isnt_last || start > 0;
        }
        Some(fit)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Whole,
    Beginning,
    Inside,
}

/// Where a word is in a name. The lower, the better, as in `Fit`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    part: Part,
    isnt_last: bool,
}

/// How a name fits the words of a search. What comes first here counts most.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Fit {
    part: Part,
    /// No word ends the name: "HD 800 S" for "800".
    isnt_last: bool,
    is_apart: bool,
    has_more: bool,
    is_other_spelling: bool,
}

pub(super) fn is_invisible(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{180e}' | '\u{feff}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{e0000}'..='\u{e0fff}')
}

#[cfg(test)]
mod tests {
    use super::super::filter::Shape;
    use super::super::lists::{fixtures::*, parse_index, parse_opra, parse_recommended};
    use super::*;
    use proptest::prelude::*;

    fn fixtures() -> Lists {
        Lists {
            index: parse_index(INDEX_MD),
            recommended: parse_recommended(RECOMMENDED_MD),
            opra: parse_opra(OPRA_JSONL),
            incomplete: false,
        }
    }

    /// `path` as `measurer/kind`; the name is added.
    fn autoeq(name: &str, path: &str) -> AutoEqRow {
        AutoEqRow {
            name: name.into(),
            path: format!("{path}/{name}"),
            measured_by: path.split('/').next().unwrap().into(),
            rig: None,
        }
    }

    fn opra(model: &str, details: &str, gain: f64) -> OpraRow {
        OpraRow {
            id: format!("acme:{model}::{details}"),
            vendor: "Acme".into(),
            model: model.into(),
            details: details.into(),
            link: None,
            bands: vec![Band {
                shape: Shape::Peak,
                freq: 100.0,
                gain,
                q: 1.0,
            }],
        }
    }

    fn linked(row: OpraRow) -> OpraRow {
        OpraRow {
            id: format!("{}_linked", row.id),
            link: Some("https://example.com/a.pdf".into()),
            ..row
        }
    }

    fn catalog(index: Vec<AutoEqRow>, recommended: &[&str], opra: Vec<OpraRow>) -> Catalog {
        Catalog::build(&Lists {
            index,
            recommended: recommended.iter().map(|p| p.to_string()).collect(),
            opra,
            incomplete: false,
        })
    }

    fn id_of(catalog: &Catalog, name: &str) -> String {
        let hits = catalog.search(name, 1);
        assert_eq!(hits.len(), 1, "{name}");
        hits[0].id.clone()
    }

    fn versions(catalog: &Catalog, name: &str) -> Vec<Version> {
        let id = id_of(catalog, name);
        catalog.model(&id).unwrap().versions.clone()
    }

    fn labels(versions: &[Version]) -> Vec<&str> {
        versions.iter().map(|v| v.label.as_str()).collect()
    }

    fn choice(catalog: &Catalog, name: &str) -> Choice {
        catalog.choose(&id_of(catalog, name)).unwrap()
    }

    /// The label of the version used without asking.
    fn used(catalog: &Catalog, name: &str) -> String {
        match choice(catalog, name) {
            Choice::Use(id) => {
                let all = versions(catalog, name);
                all.into_iter().find(|v| v.id == id).unwrap().label
            }
            ask => panic!("{ask:?}"),
        }
    }

    fn names(catalog: &Catalog, query: &str) -> Vec<String> {
        let hits = catalog.search(query, 30);
        hits.into_iter().map(|hit| hit.name).collect()
    }

    #[test]
    fn keys_ignore_only_what_the_spec_names() {
        for name in [
            "hd650",
            "HD-650",
            "HD_650",
            "HD\u{200b}650",
            "\u{feff}HD\u{a0}6\u{ad}50 ",
            "HD\u{2011}650",
        ] {
            assert_eq!(name_key(name), name_key("HD 650"), "{name}");
        }
        assert_eq!(name_key("Écoute"), name_key("ecoute"));
        assert_eq!(name_key("E\u{301}COUTE"), name_key("écoute"));
        for (a, b) in [
            ("Studio Buds", "Studio Buds +"),
            ("HD 650", "HD 650 (2020)"),
            ("HD 650 2020", "HD 650 (2020)"),
            ("CX 2.00", "CX 200"),
            ("A/B", "AB"),
            ("Solitaire P*", "Solitaire P"),
            ("E1000", "E1000C"),
            ("Ørsted", "Orsted"),
            ("Łuna", "Luna"),
            ("水月", "水"),
            ("水月", "月"),
            // Marks that make another letter, not an accent.
            ("ガ", "カ"),
            ("й", "и"),
            ("कि", "क"),
            ("🎧", "🎵"),
        ] {
            assert_ne!(name_key(a), name_key(b), "{a} {b}");
        }
        for nothing in ["", " ", "-_ ", "\u{200b}"] {
            assert_eq!(name_key(nothing), "");
        }
    }

    #[test]
    fn sources_are_joined_by_name() {
        let all = Catalog::build(&fixtures());
        assert_eq!(names(&all, "sennheiser hd650")[0], "Sennheiser HD 650");
        let hd650 = versions(&all, "sennheiser hd 650");
        assert_eq!(hd650.iter().filter(|v| v.credit.via_opra).count(), 3);
        assert_eq!(hd650.iter().filter(|v| !v.credit.via_opra).count(), 2);
        // The name without "Unknown", and from OPRA alone.
        assert_eq!(names(&all, "zircon"), ["Rock Zircon"]);
        assert_eq!(all.search("unknown", 9), []);
        assert_eq!(all.search("test 1", 9), []);
    }

    #[test]
    fn aliases() {
        let all = catalog(
            [
                "Bose QuietComfort 45",
                "Samsung Galaxy Buds2 Pro",
                "Bang & Olufsen Beoplay H95",
                "Truthear x Crinacle Zero",
                "Truthear x Crinacle Zero RED",
            ]
            .map(|name| autoeq(name, "crinacle/x"))
            .into(),
            &[],
            [
                ("Bose", "QC45"),
                ("Samsung", "SM-R510 Galaxy Buds 2 Pro"),
                ("B&O", "H95"),
                ("Bang & Olufsen", "H95"),
                ("TRUTHEAR", "Zero"),
                ("TRUTHEAR", "Zero Red"),
            ]
            .map(|(vendor, model)| OpraRow {
                id: format!("{vendor} {model}"),
                vendor: vendor.into(),
                ..opra(model, "Harman Target", 1.0)
            })
            .into(),
        );
        for (query, name) in [
            ("bose qc45", "Bose QuietComfort 45"),
            ("quietcomfort 45", "Bose QuietComfort 45"),
            ("SM-R510", "Samsung Galaxy Buds2 Pro"),
            ("galaxy buds 2 pro", "Samsung Galaxy Buds2 Pro"),
            ("b&o h95", "Bang & Olufsen Beoplay H95"),
            ("beoplay h95", "Bang & Olufsen Beoplay H95"),
            ("truthear zero red", "Truthear x Crinacle Zero RED"),
        ] {
            assert_eq!(names(&all, query), [name], "{query}");
            assert_eq!(versions(&all, query).len(), 2, "{query}");
        }
        assert_eq!(names(&all, "truthear zero")[0], "Truthear x Crinacle Zero");
        assert_eq!(names(&all, "zero").len(), 2);

        let joined = |a: &str, b: &str| {
            let rows = vec![autoeq(a, "x/y"), autoeq(b, "x/y")];
            catalog(rows, &[], vec![]).models.len() == 1
        };
        for (a, b) in [
            ("Bose 700 Headphone", "Bose Noise Cancelling Headphones 700"),
            ("Samsung SM-R190 Galaxy Buds Pro", "Samsung Galaxy Buds Pro"),
            ("Samsung SM-R175 Galaxy Buds+", "Samsung Galaxy Buds Plus"),
            (
                "HIFIMAN Arya Stealth",
                "HIFIMAN Arya Stealth Magnet Version",
            ),
            ("Beyerdynamic T1 2nd", "Beyerdynamic T1 2nd Generation"),
        ] {
            assert!(joined(a, b), "{a} {b}");
        }
        for (a, b) in [
            ("Beyerdynamic DT770", "Beyerdynamic DT 770 Pro"),
            (
                "Beyerdynamic DT770 (80 Ohm)",
                "Beyerdynamic DT 770 Pro (80 Ohm)",
            ),
            ("Beyerdynamic DT990", "Beyerdynamic DT 990 Pro"),
            ("Samsung Galaxy Buds Pro", "Samsung Galaxy Buds2 Pro"),
            ("HIFIMAN Arya Stealth", "HIFIMAN Arya"),
            (
                "Bose QuietComfort Ultra",
                "Bose QuietComfort Ultra Headphones",
            ),
        ] {
            assert!(!joined(a, b), "{a} {b}");
        }

        // An id from before a pair was joined still leads to the model.
        let old = name_key("Bose QC45");
        assert_eq!(all.model(&old).unwrap().name, "Bose QuietComfort 45");
        assert!(all.choose(&old).is_some());

        // Each name in the table is written as in the lists and used once.
        let mut seen = std::collections::HashSet::new();
        for (other, name) in ALIASES {
            assert_ne!(name_key(other), name_key(name));
            assert!(seen.insert(other));
            assert!(ALIASES.iter().all(|(o, _)| *o != name));
        }
    }

    #[test]
    fn dt_1990_and_dt_1770_are_also_found_as_pro() {
        let rows = [
            "DT1990",
            "DT 1990 (balanced earpads)",
            "DT 1990 Pro MKII",
            "DT1770",
            "DT 1770 (velour earpads)",
            "DT 1770 Pro (velour earpads)",
            "DT990",
            "DT 990 Pro",
            "DT770",
            "DT 770 Pro",
        ]
        .map(|name| autoeq(&format!("Beyerdynamic {name}"), "someone/over-ear"));
        let all = catalog(rows.into(), &[], Vec::new());
        let found = |query: &str| -> Vec<String> {
            let names = names(&all, query).into_iter();
            names.map(|n| n.replace("Beyerdynamic ", "")).collect()
        };
        let dt_1990 = ["DT1990", "DT 1990 Pro MKII", "DT 1990 (balanced earpads)"];
        assert_eq!(found("dt 1990 pro"), dt_1990);
        assert_eq!(found("DT1990Pro"), dt_1990);
        assert_eq!(found("beyerdynamic dt-1990 pr").len(), 3);
        assert_eq!(
            found("dt 1770 pro"),
            [
                "DT1770",
                "DT 1770 Pro (velour earpads)",
                "DT 1770 (velour earpads)"
            ]
        );

        // A name typed in full still comes first.
        let exact = "DT 1770 Pro (velour earpads)";
        assert_eq!(found(exact)[0], exact);

        // The other two are not the same as their "Pro".
        assert_eq!(found("dt 990 pro"), ["DT 990 Pro", "DT 1990 Pro MKII"]);
        assert_eq!(
            found("dt 770 pro"),
            ["DT 770 Pro", "DT 1770 Pro (velour earpads)"]
        );
        assert_eq!(found("dt 990")[..2], ["DT990", "DT 990 Pro"]);
        assert_eq!(found("dt 770")[..2], ["DT770", "DT 770 Pro"]);
    }

    #[test]
    fn search() {
        let all = Catalog::build(&fixtures());
        for query in [
            "hd650",
            "HD 650",
            "hd-650",
            "650 senn",
            "senn 650",
            "sennheiser hd 650",
            "  Sennheiser   HD650 ",
        ] {
            assert_eq!(names(&all, query)[0], "Sennheiser HD 650", "{query}");
        }
        assert_eq!(names(&all, "hd 650 (2020)"), ["Sennheiser HD 650 (2020)"]);
        assert_eq!(names(&all, "studio buds +"), ["Beats Studio Buds +"]);
        assert_eq!(
            names(&all, "studio buds"),
            ["Beats Studio Buds", "Beats Studio Buds +"]
        );
        assert_eq!(
            names(&all, "ecoute"),
            ["écoute Audio TH1 (ANC off, Harman curve)"]
        );
        assert_eq!(names(&all, "undara").len(), 7);
        let makers = |query: &str| all.search(query, 1)[0].makers.clone();
        assert_eq!(makers("hd 650 (2020)"), ["AutoEq"]);
        let mut both = makers("sennheiser hd 650");
        assert_eq!(both[0], versions(&all, "sennheiser hd 650")[0].credit.maker);
        both.sort();
        assert_eq!(both, ["AutoEq", "oratory1990"]);
        for nothing in ["", "  ", "-", "\u{200b}", "no such headphones", "hd 650 x"] {
            assert_eq!(all.search(nothing, 30), [], "{nothing:?}");
        }
        assert_eq!(all.search("s", 3).len(), 3);
        assert_eq!(all.search("s", 0), []);
        assert_eq!(all.search(&"s ".repeat(1_000_000), 3).len(), 3);
        assert_eq!(all.search(&"s".repeat(1_000_000), 3), []);
    }

    #[test]
    fn qc_also_means_quietcomfort() {
        let index = [
            "Bose QuietComfort 35",
            "Bose QuietComfort 35 II",
            "Bose QuietComfort Ultra Headphones",
            "Bose QuietComfort 45",
            "Bose QuietComfort 20 (passive)",
            "Bose QuietComfort 20",
            "Bose SoundTrue",
            "QCY T13",
            "Acme XQC35",
        ];
        let mut rows: Vec<_> = index.map(|n| autoeq(n, "x/y")).into();
        rows.extend(["a/y", "b/y", "c/y"].map(|path| autoeq("Bose QuietComfort 45", path)));
        let all = catalog(rows, &[], vec![]);
        for query in ["bose qc 35", "Bose QC-35", "bose qc35", "35 qc bose"] {
            assert_eq!(names(&all, query)[0], "Bose QuietComfort 35", "{query}");
        }
        assert_eq!(names(&all, "bose qc 35 ii"), ["Bose QuietComfort 35 II"]);
        assert_eq!(
            names(&all, "qc ultra"),
            ["Bose QuietComfort Ultra Headphones"]
        );
        assert_eq!(names(&all, "bose qc45"), ["Bose QuietComfort 45"]);
        // What has the letters themselves stays in front.
        let found = [
            "Acme XQC35",
            "Bose QuietComfort 35",
            "Bose QuietComfort 35 II",
        ];
        for query in ["qc35", "qc 35", "QC-35"] {
            assert_eq!(names(&all, query), found, "{query}");
        }
        assert_eq!(names(&all, "qc")[..2], ["QCY T13", "Acme XQC35"]);
        assert_eq!(names(&all, "qc").len(), 8);
        assert_eq!(names(&all, "qcy"), ["QCY T13"]);
        assert_eq!(names(&all, "xqc"), ["Acme XQC35"]);
        // Only in the search.
        assert_ne!(name_key("Bose QC35"), name_key("Bose QuietComfort 35"));
    }

    #[test]
    fn whole_words_come_before_parts() {
        let rows = ["A Maria", "B Aria", "C Aria 2", "Aria", "Dariax"];
        let all = catalog(rows.map(|n| autoeq(n, "x/y")).into(), &[], vec![]);
        assert_eq!(
            names(&all, "aria"),
            ["Aria", "B Aria", "C Aria 2", "Dariax", "A Maria"]
        );
        let rows = ["Acme 165", "Acme HD65"].map(|n| autoeq(n, "x/y"));
        assert_eq!(
            names(&catalog(rows.into(), &[], vec![]), "65"),
            ["Acme HD65", "Acme 165"]
        );
        // What more people measured is better known.
        let rows = vec![
            autoeq("A X1 b", "x/y"),
            autoeq("A X1 long", "x/y"),
            autoeq("A X1 long", "z/y"),
        ];
        assert_eq!(
            names(&catalog(rows, &[], vec![]), "x1"),
            ["A X1 long", "A X1 b"]
        );
    }

    #[test]
    fn whole_words_come_before_beginnings() {
        // The longer names were measured by more people.
        let first = |query: &str, short: &str, longer: &[&str]| {
            let mut rows = vec![autoeq(short, "a/y")];
            for name in longer {
                rows.extend(["a/y", "b/y", "c/y"].map(|path| autoeq(name, path)));
            }
            assert_eq!(names(&catalog(rows, &[], vec![]), query)[0], short);
        };
        first(
            "bang olufsen h9",
            "Bang & Olufsen Beoplay H9",
            &["Bang & Olufsen Beoplay H95", "Bang & Olufsen Beoplay H9i"],
        );
        first(
            "sennheiser 800",
            "Sennheiser HD 800",
            &["Sennheiser HD 800 S", "Sennheiser HD 8000"],
        );
        first(
            "bose 35",
            "Bose QuietComfort 35",
            &["Bose QuietComfort 35 II", "Bose 350"],
        );
        first(
            "samsung buds",
            "Samsung Galaxy Buds",
            &["Samsung Galaxy Buds2", "Samsung Galaxy Buds Pro"],
        );
        first(
            "sennheiser 25",
            "Sennheiser HD 25",
            &["Sennheiser HD 25-1 II", "Sennheiser HD 250"],
        );
        first("aria", "Aria", &["B Aria"]);
        first("cloud 2", "HyperX Cloud 2", &["HyperX Cloud Stinger 2"]);
        first("hd6 50", "Sennheiser HD 650", &["Sennheiser HD 6XX 50"]);
        // Not at the end, but still whole.
        first("bose 35", "Bose 35 Long Name II", &["Bose 350"]);
        for query in ["hd650", "HD 650", "hd6 50", "sennheiserhd650"] {
            let longer = ["Sennheiser HD 650 (2020)", "Sennheiser HD 6500"];
            first(query, "Sennheiser HD 650", &longer);
        }
    }

    #[test]
    fn other_ways_to_write_a_word() {
        let index = [
            "RØDE NTH-100",
            "Beats Studio Buds",
            "Beats Studio Buds +",
            "Samsung Galaxy Buds Plus",
            "HyperX Cloud II",
            "HyperX Cloud III",
            "HyperX Cloud Stinger 2",
            "Bowers & Wilkins Px7 S2",
            "Shuoer S12",
            "Bang & Olufsen H9",
            "Beyerdynamic T1 (2nd Gen)",
            "Apple AirPods (3rd generation)",
            "Apple AirPods Pro",
            "Apple AirPods Pro 2",
            "Sennheiser HD 6XX",
            "Massdrop Panda",
            "Bose Noise Cancelling Headphones 700",
            "Sennheiser HD 650",
        ];
        let all = catalog(index.map(|n| autoeq(n, "x/y")).into(), &[], vec![]);
        for (query, name) in [
            ("rode nth-100", "RØDE NTH-100"),
            ("røde", "RØDE NTH-100"),
            ("studio buds plus", "Beats Studio Buds +"),
            ("galaxy buds +", "Samsung Galaxy Buds Plus"),
            ("hyperx cloud 2", "HyperX Cloud II"),
            ("hyperx cloud 3", "HyperX Cloud III"),
            ("cloud stinger ii", "HyperX Cloud Stinger 2"),
            ("b&w px7 s2", "Bowers & Wilkins Px7 S2"),
            ("bowers and wilkins px7", "Bowers & Wilkins Px7 S2"),
            ("letshuoer s12", "Shuoer S12"),
            ("bang and olufsen h9", "Bang & Olufsen H9"),
            ("t1 2nd generation", "Beyerdynamic T1 (2nd Gen)"),
            ("airpods 3", "Apple AirPods (3rd generation)"),
            ("airpods pro 2nd generation", "Apple AirPods Pro 2"),
            ("drop hd 6xx", "Sennheiser HD 6XX"),
            ("massdrop hd6xx", "Sennheiser HD 6XX"),
            ("drop panda", "Massdrop Panda"),
            ("nc700", "Bose Noise Cancelling Headphones 700"),
            ("bose nc 700", "Bose Noise Cancelling Headphones 700"),
            ("sennheiser hd650 headphones", "Sennheiser HD 650"),
            ("hd650 headph", "Sennheiser HD 650"),
        ] {
            let found = names(&all, query);
            assert_eq!(found.first().map(String::as_str), Some(name), "{query}");
        }
        // What has the typed words comes first, and other words must still be there.
        assert_eq!(names(&all, "beats studio buds").len(), 2);
        assert_eq!(names(&all, "bose headphones").len(), 1);
        for nothing in ["headphones xyz", "drop", "earbuds", "cloud 4 headphones"] {
            let expected = usize::from(nothing == "drop");
            assert_eq!(names(&all, nothing).len(), expected, "{nothing}");
        }
        let rows = ["Acme A+", "Acme Surplus", "Acme Hawaii"].map(|n| autoeq(n, "x/y"));
        let others = catalog(rows.into(), &[], vec![]);
        assert_eq!(names(&others, "acme +"), ["Acme A+"]);
        assert_eq!(names(&others, "acme 2"), [""; 0]);
        // Only in the search.
        for (a, b) in [
            ("RODE NTH-100", "RØDE NTH-100"),
            ("Studio Buds Plus", "Studio Buds +"),
            ("Cloud 2", "Cloud II"),
        ] {
            assert_ne!(name_key(a), name_key(b));
        }
        let rows = ["Cloud 2", "Cloud II"].map(|n| autoeq(n, "x/y"));
        let all = catalog(rows.into(), &[], vec![]);
        assert_eq!(names(&all, "cloud 2"), ["Cloud 2", "Cloud II"]);
        assert_eq!(names(&all, "cloud ii"), ["Cloud II", "Cloud 2"]);
    }

    #[test]
    fn exact_harman_wins() {
        let all = Catalog::build(&fixtures());
        let exact = "opra:sennheiser:hd650::oratory1990_harman_target";
        assert_eq!(choice(&all, "hd 650"), Choice::Use(exact.into()));
        let hd650 = versions(&all, "hd 650");
        assert_eq!(hd650[0].id, exact);
        assert_eq!(
            labels(&hd650),
            [
                "Harman Target",
                "oratory1990",
                "crinacle • GRAS 43AG-7",
                "Harman Target • 10 band graphic EQ",
                "Harman Target • 6 Band EQ",
            ]
        );
        // Even if there are ear pads to ask about.
        let all = catalog(
            vec![autoeq("Acme One", "x/y")],
            &["x/y/Acme One"],
            vec![
                opra("One", "Harman Target • a", 1.0),
                opra("One", "Harman Target • b", 2.0),
                opra("One", "Harman Target", 3.0),
            ],
        );
        assert_eq!(used(&all, "one"), "Harman Target");
    }

    #[test]
    fn sundara_asks() {
        let Choice::Ask { options, not_sure } =
            choice(&Catalog::build(&fixtures()), "hifiman sundara")
        else {
            panic!()
        };
        assert_eq!(
            labels(&options),
            [
                "Harman Target • 2020 revised earpads",
                "Harman Target • pre 2020 earpad revision",
                "Harman Target • Dekoni Sheepskin Earpads",
            ]
        );
        assert_eq!(
            not_sure,
            "autoeq:crinacle/GRAS 43AG-7 over-ear/HIFIMAN Sundara"
        );

        // Without a recommended one, "Not sure" is the first option.
        for recommended in [vec![], vec!["gone/y/Acme One"]] {
            let rows = vec![
                opra("One", "Harman Target • old", 1.0),
                opra("One", "Harman Target • new", 2.0),
            ];
            let index = vec![autoeq("Acme One", "x/y")];
            let Choice::Ask { options, not_sure } =
                choice(&catalog(index, &recommended, rows), "one")
            else {
                panic!()
            };
            assert_eq!(options[0].label, "Harman Target • new");
            assert_eq!(not_sure, options[0].id);
        }
    }

    #[test]
    fn pads_by_other_makers_do_not_count() {
        let rows = |details: &[&str]| -> Vec<OpraRow> {
            let row =
                |(i, d): (usize, &&str)| opra("One", &format!("Harman Target • {d}"), i as f64);
            details.iter().enumerate().map(row).collect()
        };
        let index = || vec![autoeq("Acme One", "a/y"), autoeq("Acme One", "b/y")];
        let short = |all: &[Version]| -> Vec<String> {
            let labels = labels(all).into_iter();
            labels.map(|l| l.replace("Harman Target • ", "")).collect()
        };
        let asked = |catalog: &Catalog| match choice(catalog, "one") {
            Choice::Ask { options, not_sure } => {
                let all = versions(catalog, "one");
                let not_sure = all.into_iter().filter(|v| v.id == not_sure);
                (
                    short(&options),
                    short(&not_sure.collect::<Vec<_>>()).remove(0),
                )
            }
            other => panic!("{other:?}"),
        };

        // Two with its own pads: all are offered.
        let details = ["Dekoni pads", "velours earpads", "leather earpads"];
        let options = ["leather earpads", "velours earpads", "Dekoni pads"];
        let all = catalog(vec![], &[], rows(&details));
        assert_eq!(
            asked(&all),
            (options.map(String::from).into(), options[0].into())
        );
        assert_eq!(short(&versions(&all, "one")), options);
        let all = catalog(index(), &["b/y/Acme One"], rows(&details));
        assert_eq!(asked(&all), (options.map(String::from).into(), "b".into()));

        // One: it is used.
        let all = catalog(
            index(),
            &["b/y/Acme One"],
            rows(&["Brainwavz pads", "stock pads"]),
        );
        assert_eq!(used(&all, "one"), "Harman Target • stock pads");
        assert_eq!(
            short(&versions(&all, "one")),
            ["stock pads", "b", "a", "Brainwavz pads"]
        );

        let all = catalog(index(), &[], rows(&["Brainwavz pads", "stock pads"]));
        assert_eq!(used(&all, "one"), "Harman Target • stock pads");

        // None: they are used only if there is nothing else, and never asked about.
        let details = ["Yaxi pads", "Dekoni pads"];
        let all = catalog(index(), &["b/y/Acme One"], rows(&details));
        assert_eq!(used(&all, "one"), "b");
        let all = catalog(index(), &[], rows(&details));
        assert_eq!(used(&all, "one"), "a");
        assert_eq!(
            short(&versions(&all, "one")),
            ["a", "b", "Dekoni pads", "Yaxi pads"]
        );
        let mut with_target = rows(&details);
        with_target.push(opra("One", "USound Target", 9.0));
        let all = catalog(index(), &[], with_target);
        assert_eq!(used(&all, "one"), "USound Target");
        let all = catalog(vec![], &[], rows(&details));
        assert_eq!(used(&all, "one"), "Harman Target • Dekoni pads");
    }

    #[test]
    fn pads_by_other_makers() {
        for (vendor, model, details, expected) in [
            ("HIFIMAN", "Sundara", "Dekoni Sheepskin Earpads", true),
            ("Beyerdynamic", "DT770", "Alpha Pads", true),
            ("Beyerdynamic", "DT770 (80 Ohm)", "Alpha earpads", true),
            ("Koss", "KPH30i", "Grado GS1000 earpads", true),
            ("Audeze", "SINE", "Msr7 Earpads", true),
            ("Audeze", "SINE", "MSR-7 Earpads", true),
            ("Apple", "AirPods Max", "3rd party pleather earpads", true),
            ("SteelSeries", "Nova Pro Wireless", "Wc Pads, Anc On", true),
            (
                "Sennheiser",
                "HD800",
                "Sdr Mod, Dekoni Fenestrated Sheepskin Earpads",
                true,
            ),
            ("Verum", "One", "ZMF Ori earpads", true),
            // Their own.
            ("ZMF", "Eikon", "ZMF Universe pads", false),
            ("Modhouse x ZMF", "One", "ZMF pads", false),
            ("MrSpeakers", "Alpha Dog", "Alpha Pads", false),
            ("Dan Clark Audio", "Aeon", "Alpha Pads", false),
            ("Grado", "SR80", "Grado G pads", false),
            ("Massdrop", "Panda", "Massdrop pads", false),
            ("Drop", "Panda", "Massdrop pads", false),
            ("AKG", "K601", "K701 earpads", false),
            ("STAX", "SR-L300", "L700 Earpads", false),
            // Not about pads, or only a part of a word.
            ("Samsung", "One", "Dekoni", false),
            ("Acme", "One", "Alphabet pads", false),
            ("Acme", "One", "Gradoed pads", false),
            ("Acme", "One", "upgrado pads", false),
            ("Acme", "One", "foam eartips", false),
            ("Acme", "One", "pre 2020 earpad revision", false),
        ] {
            let row = OpraRow {
                vendor: vendor.into(),
                ..opra(model, &format!("Harman Target • {details}"), 1.0)
            };
            assert_eq!(
                has_other_pads(&row),
                expected,
                "{vendor} {model}: {details}"
            );
        }
    }

    #[test]
    fn ksc75x_does_not_ask() {
        let all = Catalog::build(&fixtures());
        assert_eq!(
            choice(&all, "koss ksc75x"),
            Choice::Use("opra:koss:ksc75x::oratory1990_harman_target_yaxi_earpads".into())
        );
    }

    #[test]
    fn targets_never_ask() {
        let targets = || {
            vec![
                opra("One", "USound Target", 1.0),
                opra("One", "oratory1990 Target", 2.0),
                opra("One", "Harman Target • graphic EQ", 3.0),
            ]
        };
        let index = || vec![autoeq("Acme One", "a/y"), autoeq("Acme One", "b/y")];
        let all = catalog(index(), &["b/y/Acme One"], targets());
        assert_eq!(used(&all, "one"), "b");
        assert_eq!(
            labels(&versions(&all, "one")),
            [
                "b",
                "oratory1990 Target",
                "USound Target",
                "a",
                "Harman Target • graphic EQ"
            ]
        );
        let all = catalog(index(), &["gone/y/Acme One"], targets());
        assert_eq!(used(&all, "one"), "oratory1990 Target");
        assert_eq!(
            used(&catalog(vec![], &[], targets()), "one"),
            "oratory1990 Target"
        );
        // Something simple is better than nothing.
        let all = catalog(vec![], &[], targets().split_off(2));
        assert_eq!(used(&all, "one"), "Harman Target • graphic EQ");
        assert_eq!(used(&catalog(index(), &[], vec![]), "one"), "a");
    }

    #[test]
    fn reduced() {
        for (details, expected) in [
            ("Harman Target • 10-band graphic EQ", true),
            ("Harman Target • Yaxi Earpads, Graphic EQ", true),
            ("Harman Target • octave band EQ", true),
            ("Harman Target • octave-band EQ", true),
            ("Harman Target • 5 Band EQ v2", true),
            ("Harman Target • 7-band EQ for E1DA Powerdac", true),
            ("Harman Target • Samsung EQ", true),
            ("USound Target • Spotify EQ", true),
            ("Harman Target • Old Android EQ", true),
            ("Harman Target • Wavelet", true),
            ("Harman Target • Poweramp", true),
            ("Harman Target • for moOde EQ", true),
            ("Harman Target • ANC on; In-App EQ", true),
            ("Harman Target • in app EQ", true),
            ("Harman Target • when you get a bad seal", true),
            ("Harman Target • Bad Seal", true),
            ("Harman Target • when you get a good seal", false),
            ("Harman Target • with perfect seal", false),
            ("Harman Target • blu-tac mod", false),
            ("Harman Target • wide headband", false),
            ("Harman Target • pre 2020 earpad revision", false),
            ("Harman Target", false),
            ("", false),
        ] {
            let all = catalog(
                vec![autoeq("Acme One", "x/y")],
                &[],
                vec![opra("One", details, 1.0)],
            );
            let versions = versions(&all, "one");
            let row = versions.iter().find(|v| v.credit.via_opra).unwrap();
            assert_eq!(row.reduced, expected, "{details}");
            assert_eq!(versions[1].reduced, expected, "{details}");
            assert!(!row.label.is_empty());
        }
    }

    #[test]
    fn opra_duplicates() {
        // The same preset, once with another label.
        let all = catalog(
            vec![],
            &[],
            vec![
                opra("One", "Harman Target • Yaxi Pads", 1.0),
                linked(opra("ONE", "Harman Target • Yaxi Earpads", 1.0)),
            ],
        );
        assert_eq!(
            labels(&versions(&all, "one")),
            ["Harman Target • Yaxi Earpads"]
        );
        assert_eq!(used(&all, "one"), "Harman Target • Yaxi Earpads");

        // The same label with other values.
        let all = catalog(
            vec![],
            &[],
            vec![
                opra("One", "Harman Target", 1.0),
                linked(opra("One", "Harman Target", 2.0)),
            ],
        );
        let kept = versions(&all, "one");
        assert_eq!(kept.len(), 1);
        assert!(kept[0].id.ends_with("_linked"));
        // A saved id of the one left out still works.
        let hidden = all.preset("opra:acme:One::Harman Target").unwrap();
        assert_eq!(hidden.bands[0].gain, 1.0);

        // The exact label stays, also if the other one has the link.
        let all = catalog(
            vec![],
            &[],
            vec![
                linked(opra("One", "Harman Target • worn earpads", 1.0)),
                opra("One", "Harman Target", 1.0),
                opra("One", "Harman Target • new earpads", 2.0),
            ],
        );
        assert_eq!(
            labels(&versions(&all, "one")),
            ["Harman Target", "Harman Target • new earpads"]
        );
    }

    #[test]
    fn credits() {
        let all = Catalog::build(&fixtures());
        let of = |id: &str| all.preset(id).unwrap().credit.unwrap();
        assert_eq!(
            of("opra:sennheiser:hd650::oratory1990_harman_target"),
            Credit {
                maker: "oratory1990".into(),
                measured_by: None,
                link: Some(
                    "https://www.dropbox.com/s/qs4hs92tvfbwr04/Sennheiser%20HD650.pdf?dl=0".into()
                ),
                via_opra: true,
            }
        );
        assert_eq!(
            of("opra:sennheiser:hd_650::oratory1990_harman_target")
                .link
                .as_deref(),
            Some("https://github.com/opra-project/OPRA")
        );
        assert_eq!(
            of("autoeq:oratory1990/in-ear/Beats Studio Buds"),
            Credit {
                maker: "AutoEq".into(),
                measured_by: Some("oratory1990".into()),
                link: Some("https://github.com/jaakkopasanen/AutoEq/tree/master/results/oratory1990/in-ear/Beats%20Studio%20Buds".into()),
                via_opra: false,
            }
        );
    }

    #[test]
    fn presets() {
        let all = Catalog::build(&fixtures());
        let id = "opra:sennheiser:hd650::oratory1990_harman_target";
        let preset = all.preset(id).unwrap();
        assert_eq!(preset.id, id);
        assert_eq!(preset.kind, PresetKind::Headphones);
        assert_eq!(preset.name, "Sennheiser HD 650");
        assert_eq!(preset.version.as_deref(), Some("Harman Target"));
        assert_eq!(preset.bands.len(), 10);
        assert_eq!(preset.original, []);
        assert_eq!(
            (preset.based_on, preset.taste, preset.trial),
            (None, None, false)
        );

        let id = "autoeq:crinacle/GRAS 43AG-7 over-ear/Sennheiser HD 650";
        let preset = all.preset(id).unwrap();
        assert_eq!((&*preset.id, &*preset.name), (id, "Sennheiser HD 650"));
        assert_eq!(preset.version.as_deref(), Some("crinacle • GRAS 43AG-7"));
        assert_eq!(preset.bands, []);

        for id in ["", "autoeq:", "opra:x", "own:1", "Sennheiser HD 650"] {
            assert_eq!(all.preset(id), None);
        }
        assert!(all.model("x").is_none());
        assert!(all.choose("x").is_none());
    }

    #[test]
    fn versions_can_be_told_apart() {
        let index = vec![
            autoeq("Acme One", "x/in-ear"),
            autoeq("Acme One", "x/over-ear"),
            autoeq("ACME ONE", "y/in-ear"),
        ];
        let all = catalog(index, &[], vec![]);
        assert_eq!(names(&all, "one"), ["ACME ONE"]);
        assert_eq!(
            labels(&versions(&all, "one")),
            ["x/in-ear/Acme One", "x/over-ear/Acme One", "y"]
        );
    }

    #[test]
    fn incomplete_lists() {
        let empty = Catalog::build(&Lists::default());
        assert_eq!(empty.search("a", 9), []);

        let lists = fixtures();
        let index = Catalog::build(&Lists {
            index: lists.index.clone(),
            ..Lists::default()
        });
        assert_eq!(used(&index, "hd 650"), "oratory1990");
        let opra = Catalog::build(&Lists {
            opra: lists.opra.clone(),
            ..Lists::default()
        });
        assert_eq!(used(&opra, "hd 650"), "Harman Target");
        assert!(matches!(choice(&opra, "sundara"), Choice::Ask { .. }));
        let recommended = Catalog::build(&Lists {
            recommended: lists.recommended,
            ..Lists::default()
        });
        assert_eq!(recommended.search("hd", 9), []);
    }

    #[test]
    fn presets_know_whether_there_are_other_versions() {
        let has = |catalog: &Catalog, id: &str| catalog.preset(id).unwrap().has_other_versions;
        let one = vec![autoeq("Acme One", "x/in-ear")];
        let reduced = vec![
            opra("Two", "Harman Target", 1.0),
            opra("Two", "Harman Target • 10 band graphic EQ", 2.0),
        ];
        let complete = catalog(one.clone(), &[], reduced.clone());
        assert_eq!(has(&complete, "autoeq:x/in-ear/Acme One"), Some(false));
        let two = versions(&complete, "two");
        assert_eq!((two.len(), two[1].reduced), (2, true));
        for version in two {
            assert_eq!(has(&complete, &version.id), Some(true));
        }

        // The same bands twice are one version, and whoever saved the other has no choice either.
        let same = opra("Three", "Harman Target", 1.0);
        let twice = catalog(vec![], &[], vec![same.clone(), linked(same.clone())]);
        assert_eq!(versions(&twice, "three").len(), 1);
        for id in [&same.id, &linked(same.clone()).id] {
            assert_eq!(has(&twice, &format!("opra:{id}")), Some(false));
        }

        // The missing list can have more.
        let partial = Catalog::build(&Lists {
            index: one,
            opra: reduced,
            incomplete: true,
            ..Lists::default()
        });
        assert_eq!(has(&partial, "autoeq:x/in-ear/Acme One"), None);
        let two = versions(&partial, "two");
        assert_eq!(has(&partial, &two[0].id), Some(true));
    }

    #[test]
    fn saved_presets_lead_to_their_headphones() {
        // Real names: OPRA's, then AutoEq's.
        for (vendor, model, name) in [
            ("Sennheiser", "HD800", "Sennheiser HD 800"),
            ("V-MODA", "M200", "V-MODA M-200"),
            ("HIFIMAN", "HE-6", "HIFIMAN HE6"),
            ("STAX", "SR-007", "Stax SR-007"),
            ("TRUTHEAR", "Zero Red", "Truthear x Crinacle Zero RED"),
        ] {
            let row = || OpraRow {
                vendor: vendor.into(),
                ..opra(model, "Harman Target", 1.0)
            };
            let version = format!("opra:{}", row().id);
            let partial = catalog(vec![], &[], vec![row()]);
            let saved = partial.preset(&version).unwrap();
            assert_eq!(saved.name, format!("{vendor} {model}"));

            let others = || vec![autoeq("Acme One", "x"), autoeq(name, "x")];
            let all = catalog(others(), &[], vec![row()]);
            let found = all.model_of(&version, &saved.name).unwrap();
            assert_eq!((found.name.as_str(), found.versions.len()), (name, 2));
            // The id counts, not the name.
            assert_eq!(all.model_of(&version, "Acme One"), Some(found));

            // OPRA's list is missing now, or has another id for it.
            let all = catalog(others(), &[], vec![]);
            let found = all.model_of(&version, &saved.name).unwrap();
            assert_eq!((found.name.as_str(), found.versions.len()), (name, 1));
        }

        // AutoEq's ids have the name in them.
        let all = catalog(vec![autoeq("Acme HD 800", "x/over-ear")], &[], vec![]);
        let before = "autoeq:x/over-ear/Acme HD800";
        assert!(all.model_of(before, "Acme HD800").is_some());
        assert_eq!(all.model_of(before, "Acme HD 80"), None);
        assert_eq!(all.model_of(before, ""), None);

        // One that isn't shown, as it is the same as another.
        let same = opra("Three", "Harman Target", 1.0);
        let twice = catalog(vec![], &[], vec![same.clone(), linked(same.clone())]);
        for id in [&same.id, &linked(same.clone()).id] {
            let found = twice.model_of(&format!("opra:{id}"), "").unwrap();
            assert_eq!(found.name, "Acme Three");
        }
    }

    #[test]
    fn names_without_a_key_stay_apart() {
        let index = ["---", "- _", "\u{200b}", "", "☆", "☆☆"];
        let all = catalog(index.map(|n| autoeq(n, "x/y")).into(), &[], vec![]);
        for id in ["autoeq:x/y/---", "autoeq:x/y/- _", "autoeq:x/y/☆"] {
            assert!(all.preset(id).is_some(), "{id}");
        }
        let model = |id: &str| all.model(id).map(|m| m.versions.len());
        assert_eq!(
            (model("---"), model("- _"), model("")),
            (Some(1), Some(1), None)
        );
        assert_eq!((model("☆"), model("☆☆")), (Some(1), Some(1)));
    }

    fn everything(catalog: &Catalog) -> Vec<(Model, Option<Choice>)> {
        let models = catalog.models.iter().map(|entry| entry.model.clone());
        models.map(|m| (m.clone(), catalog.choose(&m.id))).collect()
    }

    #[test]
    fn what_the_interface_gets() {
        let version = Version {
            id: "opra:a".into(),
            label: "Harman Target".into(),
            credit: Credit {
                maker: "oratory1990".into(),
                measured_by: None,
                link: None,
                via_opra: true,
            },
            reduced: false,
        };
        let json = |choice: &Choice| serde_json::to_value(choice).unwrap();
        assert_eq!(
            json(&Choice::Use("a".into())),
            serde_json::json!({"use": "a"})
        );
        let ask = Choice::Ask {
            options: vec![version],
            not_sure: "b".into(),
        };
        assert_eq!(
            json(&ask),
            serde_json::json!({"ask": {
                "options": [{
                    "id": "opra:a",
                    "label": "Harman Target",
                    "credit": {"maker": "oratory1990", "measuredBy": null, "link": null, "viaOpra": true},
                    "reduced": false,
                }],
                "notSure": "b",
            }})
        );
    }

    proptest! {
        #[test]
        fn the_order_of_the_lists_means_nothing(
            index in Just(fixtures().index).prop_shuffle(),
            recommended in Just(fixtures().recommended).prop_shuffle(),
            opra in Just(fixtures().opra).prop_shuffle(),
        ) {
            let shuffled = Catalog::build(&Lists { index, recommended, opra, incomplete: false });
            let normal = Catalog::build(&fixtures());
            prop_assert_eq!(everything(&shuffled), everything(&normal));
            prop_assert_eq!(normal.models.len(), 26);
            for query in ["s", "hd", "sundara", "zero"] {
                prop_assert_eq!(shuffled.search(query, 9), normal.search(query, 9));
            }
        }

        #[test]
        fn odd_names_never_panic(
            names in prop::collection::vec("\\PC{0,8}|[-_ \u{200b}+()0-9aé\u{301}]{0,6}", 0..12),
            query in "\\PC{0,8}|[-_ \u{200b}+()0-9aé\u{301}]{0,6}",
        ) {
            let index: Vec<_> = names.iter().map(|n| autoeq(n, "x/y")).collect();
            let opra = names.iter().rev().map(|n| opra(n, n, 1.0)).collect();
            let all = catalog(index, &[], opra);
            all.search(&query, 5);
            for (model, choice) in everything(&all) {
                prop_assert!(!model.versions.is_empty());
                prop_assert!(choice.is_some());
                let ids: Vec<_> = model.versions.iter().map(|v| &v.id).collect();
                prop_assert!(ids.iter().all(|id| all.preset(id).is_some()));
            }
            for name in &names {
                let key = name_key(name);
                if !key.is_empty() {
                    let found = all.search(name, usize::MAX);
                    let is_it = |hit: &ModelHit| name_key(&hit.name) == key;
                    prop_assert!(found.iter().any(is_it), "{name:?}");
                }
            }
        }
    }

    #[test]
    fn search_is_fast() {
        let index = (0..6000).map(|i| autoeq(&format!("Sennheiser Model {i} (ANC on)"), "x/y"));
        let all = catalog(index.collect(), &[], vec![]);
        for query in [
            "s",
            "model 12",
            "on 5999 senn",
            "nothing like it",
            "qc 2 headphones",
        ] {
            // The fastest of a few, because the machine can be busy.
            let took = (0..5).map(|_| {
                let started = std::time::Instant::now();
                all.search(query, 30);
                started.elapsed()
            });
            let took = took.min().unwrap();
            println!("{query}: {took:?}");
            let limit = if cfg!(debug_assertions) { 100 } else { 20 };
            assert!(took.as_millis() < limit, "{query}: {took:?}");
        }
    }
}
