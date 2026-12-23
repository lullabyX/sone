use super::filter::{Band, Shape};

const MAX_BYTES: usize = 64 * 1024;
const MAX_BANDS: usize = 32;
const MAX_ERROR_CHARS: usize = 80;
const DEFAULT_SLOPE: f64 = 0.9;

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

pub fn parse_preset(text: &str) -> Result<Vec<Band>, ParseError> {
    if text.len() > MAX_BYTES {
        return Err(ParseError::TooLong);
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut bands = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        match read_line(line) {
            Some(Some(_)) if bands.len() == MAX_BANDS => return Err(ParseError::TooMany),
            Some(band) => bands.extend(band),
            None => {
                return Err(ParseError::Line {
                    number: i + 1,
                    text: line.chars().take(MAX_ERROR_CHARS).collect(),
                })
            }
        }
    }
    if bands.is_empty() {
        return Err(ParseError::Empty);
    }
    Ok(bands)
}

/// `None` if the line can't be read, `Some(None)` if there is nothing to use in it.
fn read_line(line: &str) -> Option<Option<Band>> {
    let lower = line.to_ascii_lowercase();
    if lower.is_empty()
        || lower.starts_with('#')
        || lower.starts_with("room eq v")
        || lower == "filter settings file"
    {
        return Some(None);
    }
    let (label, rest) = lower.split_once(':')?;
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
    let (freq, rest) = field(rest, "fc", "hz")?;
    // "10,000" could be 10 kHz or 10 Hz.
    if let Some((_, decimals)) = freq.split_once(',') {
        if decimals.bytes().take_while(u8::is_ascii_digit).count() == 3 {
            return None;
        }
    }
    let (gain, rest) = field(rest, "gain", "db")?;
    let (freq, gain) = (decimal(freq)?, decimal(gain)?);
    let q = if !rest.trim().is_empty() {
        let (q, rest) = field(rest, "q", "")?;
        if !rest.trim().is_empty() {
            return None;
        }
        decimal(q)?
    } else if shape != Shape::Peak {
        q_from_slope(DEFAULT_SLOPE, gain)
    } else {
        return None;
    };
    let factor = if is_corner {
        corner_to_centre(q, gain)
    } else {
        1.0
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

/// Reads `name number unit` and returns the number and what follows.
fn field<'a>(text: &'a str, name: &str, unit: &str) -> Option<(&'a str, &'a str)> {
    let (first, rest) = word(text);
    if first != name {
        return None;
    }
    let rest = rest.trim_start();
    let end = rest
        .find(|c: char| !c.is_ascii_digit() && !"+-.,e".contains(c))
        .unwrap_or(rest.len());
    let (number, rest) = rest.split_at(end);
    Some((number, rest.trim_start().strip_prefix(unit)?))
}

fn decimal(number: &str) -> Option<f64> {
    number.replace(',', ".").parse().ok()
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

/// How far Equalizer APO moves a shelf's centre from the corner that `LS` and `HS` give.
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
            "Filter 1: ON LS Fc 100 Hz Gain 6 dB",
            [
                (20.0, 5.9757),
                (40.0, 5.8506),
                (60.0, 5.5004),
                (80.0, 4.8434),
                (100.0, 3.9612),
                (120.0, 3.0497),
                (150.0, 1.9391),
                (200.0, 0.9068),
                (300.0, 0.2702),
                (500.0, 0.0634),
                (1000.0, 0.0119),
                (5000.0, 0.0004),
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
                121.152_765_86,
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
            "Filter 1: ON PK Fc 1e999 Hz Gain 3 dB Q 1",
            "Filter 1: ON PK Fc 4 Hz Gain 3 dB Q 1",
            "Filter 1: ON PK Fc 1,234.5 Hz Gain 3 dB Q 1",
            "Filter 1: ON LS Fc 100 Hz Gain 0 dB Q 0",
            "Filter 1: ON LS Fc 100 Hz Gain 3 dB Q -0.7",
        ] {
            refused(line);
        }
    }

    #[test]
    fn a_frequency_that_may_have_a_thousands_comma_is_refused() {
        refused("Filter 1: ON PK Fc 10,000 Hz Gain 3 dB Q 1");
        refused("Filter 1: ON PK Fc 2,001 Hz Gain 3 dB Q 1");
        for (text, freq) in [("62,5", 62.5), ("62,50", 62.5), ("62,5000", 62.5)] {
            let line = format!("Filter 1: ON PK Fc {text} Hz Gain 3 dB Q 1");
            assert_eq!(one(&line).freq, freq);
        }
    }

    #[test]
    fn range_is_checked_after_the_corner_is_converted() {
        assert!(one("Filter: ON LS Fc 4.5 Hz Gain 6 dB").freq > 5.0);
        assert!(one("Filter: ON LSC Fc 23000 Hz Gain 6 dB").freq == 23_000.0);
        refused("Filter: ON LS Fc 23000 Hz Gain 6 dB");
        refused("Filter: ON HS Fc 5.5 Hz Gain 6 dB");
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
            text in "(\u{feff})?(Filter ?[0-9]{0,2}: ON (PK|LS|HS|LSC|HSC) Fc [-0-9.,eé]{1,6} ?Hz Gain [-0-9.,e]{1,5} dB( Q [-0-9.,e]{1,5})?\r?\n){1,2}",
        ) {
            if let Ok(bands) = parse_preset(&text) {
                prop_assert!(!bands.is_empty());
                prop_assert!(bands.iter().all(Band::in_range), "{bands:?}");
            }
        }
    }
}
