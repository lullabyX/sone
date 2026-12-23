//! Reads the lists of headphone presets from AutoEq and OPRA.

use std::collections::{HashMap, HashSet};
use std::fmt;

use serde::de::{Error, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

use super::filter::{Band, Shape};
use super::parse::MAX_BANDS;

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

/// `recommended` holds paths as in `index`, but the two can come from different days, so some
/// may be missing there. `incomplete` means that one of the lists is missing.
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
pub(super) fn decode(text: &str) -> Option<String> {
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
pub(super) fn is_below_results(path: &str) -> bool {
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
    #[serde(deserialize_with = "few_bands")]
    bands: Vec<OpraBand>,
}

/// Stops at the first band that is too many.
fn few_bands<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<OpraBand>, D::Error> {
    struct Bands;

    impl<'de> Visitor<'de> for Bands {
        type Value = Vec<OpraBand>;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "at most {MAX_BANDS} bands")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut bands = Vec::new();
            while let Some(band) = seq.next_element()? {
                if bands.len() == MAX_BANDS {
                    return Err(A::Error::custom("too many bands"));
                }
                bands.push(band);
            }
            Ok(bands)
        }
    }

    d.deserialize_seq(Bands)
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
pub(super) fn server(address: &str) -> &str {
    address.split(['/', '?', '#']).next().unwrap_or_default()
}

#[cfg(test)]
pub(super) mod fixtures {
    pub const INDEX_MD: &str = include_str!("fixtures/presets/autoeq_index.md");
    pub const RECOMMENDED_MD: &str = include_str!("fixtures/presets/autoeq_recommended.md");
    pub const OPRA_JSONL: &str = include_str!("fixtures/presets/opra.jsonl");
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;

    const HD_650: &str = "crinacle/GRAS 43AG-7 over-ear/Sennheiser HD 650 (2020)";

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
        // Refused while reading, so a long list is never held.
        let entry = |n| {
            let bands = vec![GOOD_BAND; n].join(",");
            serde_json::from_str::<OpraEntry>(&eq("a", "", &bands)).is_ok()
        };
        assert_eq!((entry(32), entry(33)), (true, false));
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
}
