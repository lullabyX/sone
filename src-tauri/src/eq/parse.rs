use super::filter::{Band, Shape};
use super::EqError;

const MAX_BYTES: usize = 64 * 1024;
pub(super) const MAX_BANDS: usize = 32;
const MAX_ERROR_CHARS: usize = 80;
const DEFAULT_SLOPE: f64 = 0.9;
const NON_BREAKING_SPACES: [char; 2] = ['\u{a0}', '\u{202f}'];

#[derive(Clone, PartialEq, Debug)]
pub enum ParseError {
    Empty,
    TooLong,
    TooMany,
    /// `number` starts at 1 and counts every line of the text.
    Line {
        number: usize,
        text: String,
    },
}

impl From<ParseError> for EqError {
    fn from(e: ParseError) -> Self {
        match e {
            ParseError::Empty => Self::NothingToRead,
            ParseError::TooLong => Self::TextTooLong,
            ParseError::TooMany => Self::TooManyBands { max: MAX_BANDS },
            ParseError::Line { number, text } => Self::UnreadableLine { line: number, text },
        }
    }
}

pub fn parse_preset(text: &str) -> Result<Vec<Band>, ParseError> {
    if text.len() > MAX_BYTES {
        return Err(ParseError::TooLong);
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut bands = Vec::new();
    let mut after_equaliser = false;
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        let lower = line.to_ascii_lowercase();
        // Room EQ Wizard puts the name of the measurement here.
        let is_name = after_equaliser && !is_command(&lower);
        after_equaliser = label(&lower) == Some("equaliser");
        if is_name {
            continue;
        }
        let mut from = 0;
        for until in command_starts(&lower).chain([line.len()]) {
            let command = from..until;
            from = until;
            match read_line(lower[command.clone()].trim()) {
                Some(Some(_)) if bands.len() == MAX_BANDS => return Err(ParseError::TooMany),
                Some(band) => bands.extend(band),
                None => {
                    return Err(ParseError::Line {
                        number: i + 1,
                        text: line[command].trim().chars().take(MAX_ERROR_CHARS).collect(),
                    })
                }
            }
        }
    }
    if bands.is_empty() {
        return Err(ParseError::Empty);
    }
    Ok(bands)
}

/// Where another command starts in a lower-case line. Some apps copy a preset without its
/// line breaks.
fn command_starts(line: &str) -> impl Iterator<Item = usize> + '_ {
    let is_flattened = line.starts_with("filter") || line.starts_with("preamp");
    line.match_indices("filter")
        .map(|(at, _)| at)
        .filter(move |&at| {
            let number = line[at + "filter".len()..].trim_start();
            is_flattened
                && line[..at].ends_with(char::is_whitespace)
                && number
                    .trim_start_matches(|c: char| c.is_ascii_digit())
                    .trim_start()
                    .starts_with(':')
        })
}

fn label(line: &str) -> Option<&str> {
    line.split_once(':').map(|(label, _)| label.trim_end())
}

fn is_command(line: &str) -> bool {
    line.starts_with("filter")
        || label(line).is_some_and(|l| !l.is_empty() && l.chars().all(char::is_alphabetic))
}

/// Takes a lower-case line. `None` if it can't be read, `Some(None)` if there is nothing to
/// use in it.
fn read_line(line: &str) -> Option<Option<Band>> {
    if line.is_empty()
        || line.starts_with('#')
        || line.starts_with("room eq v")
        || line == "filter settings file"
    {
        return Some(None);
    }
    let (label, rest) = line.split_once(':')?;
    let label = label.trim_end();
    if matches!(label, "preamp" | "dated" | "notes" | "equaliser") {
        return Some(None);
    }
    let number = label.strip_prefix("filter")?.trim_start();
    if !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    match word(rest) {
        ("off", _) => Some(None),
        ("on", rest) => match word(rest) {
            ("none", _) => Some(None),
            (kind, rest) => read_filter(kind, rest).map(Some),
        },
        _ => None,
    }
}

fn read_filter(kind: &str, rest: &str) -> Option<Band> {
    let (shape, is_corner) = match kind {
        "pk" | "peq" | "modal" => (Shape::Peak, false),
        "lsc" => (Shape::LowShelf, false),
        "hsc" => (Shape::HighShelf, false),
        "ls" => (Shape::LowShelf, true),
        "hs" => (Shape::HighShelf, true),
        _ => return None,
    };
    let (freq, rest) = field(rest, "fc", &["h", "z"])?;
    let (gain, rest) = field(rest, "gain", &["db"])?;
    let (freq, gain) = (frequency(freq)?, decimal(gain)?);
    let (q, factor) = if !rest.trim().is_empty() {
        let (q, rest) = field(rest, "q", &[])?;
        if !(rest.trim().is_empty() || kind == "modal" && is_t60_target(rest)) {
            return None;
        }
        let q = decimal(q)?;
        let factor = if is_corner {
            corner_to_centre(q, gain)
        } else {
            1.0
        };
        (q, factor)
    } else if shape != Shape::Peak {
        // Equalizer APO doesn't shift the corner here.
        (q_from_slope(DEFAULT_SLOPE, gain), 1.0)
    } else {
        return None;
    };
    let band = Band {
        shape,
        freq: match shape {
            Shape::HighShelf => freq / factor,
            _ => freq * factor,
        },
        gain,
        q,
    };
    band.in_range().then_some(band)
}

fn word(text: &str) -> (&str, &str) {
    let text = text.trim_start();
    text.split_at(text.find(char::is_whitespace).unwrap_or(text.len()))
}

/// Reads `name number unit` and returns the number and what follows. There may be spaces
/// before each part of the unit.
fn field<'a>(text: &'a str, name: &str, unit: &[&str]) -> Option<(&'a str, &'a str)> {
    let (first, rest) = word(text);
    if first != name {
        return None;
    }
    let rest = rest.trim_start();
    let end = rest
        .find(|c: char| {
            !c.is_ascii_digit() && !"+-.,e".contains(c) && !NON_BREAKING_SPACES.contains(&c)
        })
        .unwrap_or(rest.len());
    let (number, mut rest) = rest.split_at(end);
    for part in unit {
        rest = rest.trim_start().strip_prefix(part)?;
    }
    Some((number.trim_end(), rest))
}

fn is_t60_target(text: &str) -> bool {
    let (first, rest) = word(text);
    first == "t60"
        && field(rest, "target", &["ms"])
            .is_some_and(|(time, rest)| !time.is_empty() && rest.trim().is_empty())
}

fn decimal(number: &str) -> Option<f64> {
    number.replace(',', ".").parse().ok()
}

/// Room EQ Wizard separates thousands by locale: "8.000", "8,000" or a non-breaking space.
fn frequency(number: &str) -> Option<f64> {
    let is_digit = |c: char| c.is_ascii_digit();
    let groups: Vec<&str> = number.split(NON_BREAKING_SPACES).collect();
    if groups
        .windows(2)
        .any(|pair| !pair[0].ends_with(is_digit) || !pair[1].starts_with(is_digit))
    {
        return None;
    }
    let number = groups.concat();
    if let Some((whole, last)) = number.split_once(['.', ',']) {
        let whole = whole.strip_prefix('+').unwrap_or(whole);
        if !whole.is_empty() && whole.chars().chain(last.chars()).all(is_digit) && last.len() == 3 {
            return decimal(&format!("{whole}{last}"));
        }
    }
    decimal(&number)
}

/// `A + 1/A` in the Audio EQ Cookbook, which relates a shelf's slope to its Q.
fn slope_scale(gain: f64) -> f64 {
    let a = 10f64.powf(gain / 40.0);
    a + 1.0 / a
}

fn q_from_slope(slope: f64, gain: f64) -> f64 {
    (slope_scale(gain) * (1.0 / slope - 1.0) + 2.0)
        .sqrt()
        .recip()
}

/// How far Equalizer APO moves a shelf's centre from the corner that `LS` and `HS` give with a Q.
fn corner_to_centre(q: f64, gain: f64) -> f64 {
    let inverse_slope = 1.0 + (1.0 / (q * q) - 2.0) / slope_scale(gain);
    10f64.powf(gain.abs() / 80.0 * inverse_slope)
}

#[cfg(test)]
mod tests {
    use super::super::filter::{design, response_db};
    use super::*;
    use proptest::prelude::*;

    fn band(shape: Shape, freq: f64, gain: f64, q: f64) -> Band {
        Band {
            shape,
            freq,
            gain,
            q,
        }
    }

    #[track_caller]
    fn one(text: &str) -> Band {
        match parse_preset(text).as_deref() {
            Ok([band]) => *band,
            other => panic!("{text:?} gave {other:?}"),
        }
    }

    #[track_caller]
    fn refused(line: &str) {
        let text = format!("Preamp: -6 dB\n\n{line}\nFilter 9: ON PK Fc 100 Hz Gain 3 dB Q 1");
        let expected = ParseError::Line {
            number: 3,
            text: line.into(),
        };
        assert_eq!(parse_preset(&text), Err(expected));
    }

    #[track_caller]
    fn follows(text: &str, expected: [(f64, f64); 12]) {
        let chain = design(&[one(text)], 48_000.0);
        for (freq, db) in expected {
            let actual = response_db(&chain, freq, 48_000.0);
            assert!(
                (actual - db).abs() <= 0.1,
                "{text}: {actual} dB at {freq} Hz, not {db}"
            );
        }
    }

    #[test]
    fn autoeq_file() {
        let text = "Preamp: -6.1 dB\nFilter 1: ON LSC Fc 105 Hz Gain -0.5 dB Q 0.70\nFilter 2: ON PK Fc 2001 Hz Gain -3.4 dB Q 1.61";
        assert_eq!(
            parse_preset(text),
            Ok(vec![
                band(Shape::LowShelf, 105.0, -0.5, 0.7),
                band(Shape::Peak, 2001.0, -3.4, 1.61),
            ])
        );
    }

    #[test]
    fn text_without_its_line_breaks() {
        let lines = [
            "Preamp: -6.1 dB",
            "Filter 1: ON LSC Fc 105 Hz Gain -0.5 dB Q 0.70",
            "Filter 2: OFF PK Fc 300 Hz Gain 2 dB Q 1",
            "Filter: ON HSC Fc 10000 Hz Gain 2 dB",
            "FILTER 4 : ON PK Fc 2001 Hz Gain -3.4 dB Q 1.61",
        ];
        let expected = parse_preset(&lines.join("\n"));
        assert_eq!(expected.as_ref().map(Vec::len), Ok(3));
        for between in [" ", "  ", "\t", "\u{a0}"] {
            assert_eq!(parse_preset(&lines.join(between)), expected, "{between:?}");
            assert_eq!(
                parse_preset(&lines[1..].join(between)),
                expected,
                "{between:?}"
            );
        }
        let mixed = format!(
            "# mine\n{} {}\n{}",
            lines[0],
            lines[1],
            lines[3..].join(" ")
        );
        assert_eq!(parse_preset(&mixed), expected);
    }

    #[test]
    fn names_the_command_that_cant_be_read() {
        let text = "Preamp: -6 dB\nFilter 1: ON PK Fc 100 Hz Gain 3 dB Q 1 Filter 2: ON XX Fc 1 Hz  Filter 3: OFF";
        let expected = ParseError::Line {
            number: 2,
            text: "Filter 2: ON XX Fc 1 Hz".into(),
        };
        assert_eq!(parse_preset(text), Err(expected));
    }

    #[test]
    fn other_lines_are_read_whole() {
        // Notes may mention a filter.
        let text = "Notes: see filter 2: narrow\nFilter 1: ON PK Fc 100 Hz Gain 3 dB Q 1";
        assert_eq!(parse_preset(text).map(|b| b.len()), Ok(1));
        refused("Filter 1: ON PK Fc 100 Hz Gain 3 dB Q 1 and filter two");
        refused("Filter 1: ON PK Fc 100 Hz Gain 3 dB Q 1 xfilter 2: OFF");
    }

    #[test]
    fn variants() {
        for (text, expected) in [
            (
                "Filter: ON PEQ Fc 100 Hz Gain 1,5 dB Q 0,7",
                band(Shape::Peak, 100.0, 1.5, 0.7),
            ),
            (
                "Filter  3:  ON  Modal  Fc 60 Hz Gain -3 dB Q 5",
                band(Shape::Peak, 60.0, -3.0, 5.0),
            ),
            (
                "filter 1: on pk fc 100 hz gain +3 db q 1,414",
                band(Shape::Peak, 100.0, 3.0, 1.414),
            ),
            (
                "Filter 1: ON HSC Fc 10000 Hz Gain 2 dB Q 0.7",
                band(Shape::HighShelf, 10_000.0, 2.0, 0.7),
            ),
            (
                "Filter  4: ON  PK       Fc   48.05 Hz  Gain  -0.70 dB  Q 23.967",
                band(Shape::Peak, 48.05, -0.7, 23.967),
            ),
            (
                "Filter 1: ON PK Fc 62,5Hz Gain 3dB Q 1",
                band(Shape::Peak, 62.5, 3.0, 1.0),
            ),
        ] {
            assert_eq!(one(text), expected, "{text}");
        }
    }

    // Expected values computed from Equalizer APO's formulas, independently of this code.
    #[test]
    fn corner_shelves_are_converted() {
        follows(
            "Filter 1: ON LS Fc 100 Hz Gain 6 dB Q 0.7",
            [
                (20.0, 5.9914),
                (40.0, 5.9057),
                (60.0, 5.5895),
                (80.0, 4.9172),
                (100.0, 3.9626),
                (120.0, 2.9643),
                (150.0, 1.7744),
                (200.0, 0.7385),
                (300.0, 0.175),
                (500.0, 0.0279),
                (1000.0, 0.0031),
                (5000.0, 0.0001),
            ],
        );
        follows(
            "Filter 1: ON HS Fc 8000 Hz Gain -4 dB Q 0.7",
            [
                (500.0, -0.0004),
                (1000.0, -0.0026),
                (2000.0, -0.0250),
                (3000.0, -0.1109),
                (4000.0, -0.3256),
                (5000.0, -0.7223),
                (6000.0, -1.2882),
                (7000.0, -1.9281),
                (8000.0, -2.5233),
                (10_000.0, -3.3465),
                (14_000.0, -3.8993),
                (20_000.0, -3.9971),
            ],
        );
    }

    // Equalizer APO shifts the corner only if the filter has a Q.
    #[test]
    fn corner_shelf_without_q_stays_where_it_is() {
        follows(
            "Filter 1: ON LS Fc 100 Hz Gain 6 dB",
            [
                (20.0, 5.9612),
                (40.0, 5.7374),
                (60.0, 5.1178),
                (80.0, 4.104),
                (100.0, 3.0),
                (120.0, 2.0835),
                (150.0, 1.1874),
                (200.0, 0.5142),
                (300.0, 0.1536),
                (500.0, 0.0387),
                (1000.0, 0.0078),
                (5000.0, 0.0003),
            ],
        );
        for (corner, centre) in [("LS", "LSC"), ("HS", "HSC")] {
            let line = |kind| format!("Filter 1: ON {kind} Fc 300 Hz Gain -5 dB");
            assert_eq!(one(&line(corner)), one(&line(centre)));
        }
    }

    #[test]
    fn shelf_without_q_uses_slope_0_9() {
        for (text, shape, freq, q) in [
            (
                "Filter: ON LSC Fc 100 Hz Gain 6 dB",
                Shape::LowShelf,
                100.0,
                0.668_808_91,
            ),
            (
                "Filter: ON HSC Fc 8000 Hz Gain -4 dB",
                Shape::HighShelf,
                8000.0,
                0.669_929_08,
            ),
            (
                "Filter: ON LS Fc 100 Hz Gain 6 dB",
                Shape::LowShelf,
                100.0,
                0.668_808_91,
            ),
        ] {
            let b = one(text);
            assert_eq!(b.shape, shape);
            assert!((b.freq - freq).abs() < 1e-6, "{b:?}");
            assert!((b.q - q).abs() < 1e-6, "{b:?}");
        }
    }

    #[test]
    fn skipped() {
        let text = "\
Filter Settings file

Room EQ V5.31
Dated: 23-Dec-2026 18:00:00
Notes: Fc 100 Hz, seat 1
Equaliser: Generic
# comment
   # Filter 7: ON PK Fc 100 Hz Gain 3 dB Q 1
Filter 1: OFF PK Fc 100 Hz Gain 3 dB Q 1
Filter 2: OFF LP what 12dB
Filter 3: off
Filter 4: ON None
Filter 5: ON PK Fc 1000 Hz Gain 3 dB Q 1
";
        assert_eq!(one(text), band(Shape::Peak, 1000.0, 3.0, 1.0));
    }

    #[test]
    fn windows_text_reads_normally() {
        let text = "\u{feff}Preamp: -3 dB\r\n\r\nFilter\t1:\tON\tPK\tFc\t100\tHz\tGain\t3\tdB\tQ\t1\r\nFilter 2: ON\u{a0}PK Fc\u{a0}200\u{a0}Hz Gain -3\u{a0}dB Q 2\u{a0}\r\n";
        assert_eq!(
            parse_preset(text),
            Ok(vec![
                band(Shape::Peak, 100.0, 3.0, 1.0),
                band(Shape::Peak, 200.0, -3.0, 2.0),
            ])
        );
        assert_eq!(
            one("\u{feff}Filter 1: ON PK Fc 100 Hz Gain 3 dB Q 1").freq,
            100.0
        );
    }

    #[test]
    fn refused_with_the_line() {
        for line in [
            "GraphicEQ: 20 0; 100 1.5; 20000 0",
            "Channel: L",
            "Bass boost",
            "Filter 1: ON PK Fc 100 Hz Gain 3 dB BW Oct 1",
            "Filter 1: ON LS 12dB Fc 100 Hz Gain 3 dB",
            "Filter 1: ON LSC 10.8 dB Fc 100 Hz Gain 3 dB",
            "Filter 1: ON LP Fc 100 Hz",
            "Filter 1: ON PK Fc 100 Hz",
            "Filter 1: ON PK Fc 100 Hz Gain 3 dB",
            "Filter 1: ON PK Fc 100 Hz Gain 3 dB Q",
            "Filter 1: ON PK Fc 100 Hz Gain 3 dB Q 1 Q 2",
            "Filter 1: ON PK Fc 100 Hz Gain 3 dB Q 1 # loud",
            "Filter 1: ON PK Fc 10 kHz Gain 3 dB Q 1",
            "Filter 1: PK Fc 100 Hz Gain 3 dB Q 1",
            "Filter 1: ON",
            "Filter 1:",
            "Filter one: ON PK Fc 100 Hz Gain 3 dB Q 1",
            "Filter 1 ON PK Fc 100 Hz Gain 3 dB Q 1",
        ] {
            refused(line);
        }
    }

    #[test]
    fn refused_numbers() {
        for line in [
            "Filter 1: ON PK Fc 100 Hz Gain NaN dB Q 1",
            "Filter 1: ON PK Fc 100 Hz Gain inf dB Q 1",
            "Filter 1: ON PK Fc 100 Hz Gain - dB Q 1",
            "Filter 1: ON PK Fc 100 Hz Gain 30.1 dB Q 1",
            "Filter 1: ON PK Fc 100 Hz Gain 3 dB Q 0",
            "Filter 1: ON PK Fc 100 Hz Gain 3 dB Q -1",
            "Filter 1: ON PK Fc 100 Hz Gain 3 dB Q 50.1",
            "Filter 1: ON PK Fc 1e999 Hz Gain 3 dB Q 1",
            "Filter 1: ON PK Fc 4 Hz Gain 3 dB Q 1",
            "Filter 1: ON PK Fc 1,234.5 Hz Gain 3 dB Q 1",
            "Filter 1: ON LS Fc 100 Hz Gain 0 dB Q 0",
            "Filter 1: ON LS Fc 100 Hz Gain 3 dB Q -0.7",
        ] {
            refused(line);
        }
    }

    // Room EQ Wizard writes 8000 as "8.000", "8,000" or "8 000" (non-breaking), by locale.
    #[test]
    fn thousands_separators_in_frequencies() {
        let line = |freq| format!("Filter 1: ON PK Fc {freq} Hz Gain 3 dB Q 1");
        for (text, freq) in [
            ("8.000", 8000.0),
            ("1.000", 1000.0),
            ("10,000", 10_000.0),
            ("2,001", 2001.0),
            ("1\u{a0}000", 1000.0),
            ("12\u{202f}500", 12_500.0),
            ("1\u{a0}000,5", 1000.5),
            ("62,5", 62.5),
            ("33.70", 33.7),
            ("62,5000", 62.5),
            ("1.234e3", 1234.0),
        ] {
            assert_eq!(one(&line(text)).freq, freq, "{text}");
        }
        for text in [
            "1.234,5",
            "1,234.567",
            "1.234.567",
            "1 000",
            "1\u{a0}000.000",
            "1,\u{a0}000",
            ".500",
        ] {
            refused(&line(text));
        }

        let other = one("Filter 1: ON PK Fc 100 Hz Gain -2,125 dB Q 15.304");
        assert_eq!((other.gain, other.q), (-2.125, 15.304));
        refused("Filter 1: ON PK Fc 100 Hz Gain 1\u{a0}0 dB Q 1");
    }

    #[test]
    fn room_eq_wizard_export() {
        let text = "\
Filter Settings file

Room EQ V5,01
Dated: 16.05.2013 21:56:38

Notes:This file demonstrates all filter types

Equaliser: Generic
No measurement
Filter  1: ON  PK       Fc    50,0 Hz  Gain -10,0 dB  Q  2,50
Filter  2: ON  Modal    Fc     100H z  Gain   3,0 dB  Q  5,41  T60 target   100 ms
Filter  3: ON  HS       Fc   1.000 Hz  Gain  -3,0 dB
Filter  4: ON  None   
Filter  5: OFF None   

";
        let expected = vec![
            band(Shape::Peak, 50.0, -10.0, 2.5),
            band(Shape::Peak, 100.0, 3.0, 5.41),
            band(Shape::HighShelf, 1000.0, -3.0, q_from_slope(0.9, -3.0)),
        ];
        assert_eq!(parse_preset(text), Ok(expected.clone()));
        assert_eq!(parse_preset(&text.replace('\n', "\r\n")), Ok(expected));
    }

    #[test]
    fn measurement_name_after_the_equaliser_is_skipped() {
        let filter = "Filter 1: ON PK Fc 100 Hz Gain 3 dB Q 1";
        for name in [
            "Jun 24 21:41:10",
            "l-Average 1",
            "No measurement",
            "L Baseline non-EXCL 14",
            "",
        ] {
            one(&format!("Equaliser: Generic\n{name}\n{filter}"));
            if !name.is_empty() {
                refused(name);
                let later = format!("Equaliser: Generic\n\n{name}\n{filter}");
                assert!(parse_preset(&later).is_err(), "{name}");
                let twice = format!("Equaliser: Generic\n{name}\n{name}\n{filter}");
                assert!(parse_preset(&twice).is_err(), "{name}");
            }
        }

        one(&format!("Equaliser: Generic\n{filter}"));
        for command in [
            "Channel: L",
            "GraphicEQ: 20 0; 20000 0",
            "Filter 1: ON LP Fc 100 Hz",
            "Filter 1 ON PK Fc 100 Hz Gain 3 dB Q 1",
        ] {
            assert_eq!(
                parse_preset(&format!("Equaliser: Generic\n{command}\n{filter}")),
                Err(ParseError::Line {
                    number: 2,
                    text: command.into()
                })
            );
        }
    }

    #[test]
    fn only_modal_filters_may_end_with_a_t60_target() {
        one("Filter 1: ON Modal Fc 100 Hz Gain 3 dB Q 5.41 T60 target 100 ms");
        for line in [
            "Filter 1: ON PK Fc 100 Hz Gain 3 dB Q 5.41 T60 target 100 ms",
            "Filter 1: ON Modal Fc 100 Hz Gain 3 dB T60 target 100 ms",
            "Filter 1: ON Modal Fc 100 Hz Gain 3 dB Q 5.41 T60 target ms",
            "Filter 1: ON Modal Fc 100 Hz Gain 3 dB Q 5.41 T60 target 100 ms Q 2",
            "Filter 1: ON Modal Fc 100 Hz Gain 3 dB Q 5.41 loud",
        ] {
            refused(line);
        }
    }

    #[test]
    fn range_is_checked_after_the_corner_is_converted() {
        assert!(one("Filter: ON LS Fc 4.5 Hz Gain 6 dB Q 0.7").freq > 5.0);
        assert!(one("Filter: ON LSC Fc 23000 Hz Gain 6 dB").freq == 23_000.0);
        refused("Filter: ON LS Fc 23000 Hz Gain 6 dB Q 0.7");
        refused("Filter: ON HS Fc 5.5 Hz Gain 6 dB Q 0.7");
    }

    #[test]
    fn long_lines_are_cut_between_characters() {
        let Err(ParseError::Line { number, text }) = parse_preset(&"é".repeat(200)) else {
            panic!("not refused");
        };
        assert_eq!((number, text), (1, "é".repeat(80)));
    }

    #[test]
    fn limits() {
        let filter = "Filter 1: ON PK Fc 100 Hz Gain 3 dB Q 1\n";
        assert_eq!(parse_preset(&filter.repeat(32)).unwrap().len(), 32);
        assert_eq!(parse_preset(&filter.repeat(33)), Err(ParseError::TooMany));
        let off = "Filter 2: OFF PK Fc 100 Hz Gain 3 dB Q 1\n";
        assert!(parse_preset(&(filter.repeat(32) + off)).is_ok());

        let padded = |bytes: usize| format!("{filter}{}", " ".repeat(bytes - filter.len()));
        assert!(parse_preset(&padded(64 * 1024)).is_ok());
        assert_eq!(
            parse_preset(&padded(64 * 1024 + 1)),
            Err(ParseError::TooLong)
        );
        assert_eq!(parse_preset(&padded(65 * 1024)), Err(ParseError::TooLong));

        for empty in ["", "Preamp: -6.1 dB", "\u{feff}\r\n"] {
            assert_eq!(parse_preset(empty), Err(ParseError::Empty));
        }
    }

    proptest! {
        #[test]
        fn never_panics(text in any::<String>()) {
            let _ = parse_preset(&text);
        }

        // Close enough to real filters to reach the numbers and the conversion.
        #[test]
        fn every_band_is_in_range(
            text in "(\u{feff})?(Filter ?[0-9]{0,2}: ON (PK|LS|HS|LSC|HSC) Fc [-0-9.,eé\u{a0}]{1,6} ?H ?z Gain [-0-9.,e]{1,5} dB( Q [-0-9.,e]{1,5})?\r?\n){1,2}",
        ) {
            if let Ok(bands) = parse_preset(&text) {
                prop_assert!(!bands.is_empty());
                prop_assert!(bands.iter().all(Band::in_range), "{bands:?}");
            }
        }
    }
}
