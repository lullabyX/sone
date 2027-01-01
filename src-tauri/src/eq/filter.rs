use std::f64::consts::TAU;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Shape {
    Peak,
    LowShelf,
    HighShelf,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Band {
    pub shape: Shape,
    pub freq: f64,
    pub gain: f64,
    pub q: f64,
}

impl Band {
    pub fn in_range(&self) -> bool {
        (5.0..=24_000.0).contains(&self.freq)
            && (-30.0..=30.0).contains(&self.gain)
            && (0.1..=50.0).contains(&self.q)
    }
}

/// Gains in dB of the five dots, from Deep to Air.
pub type Taste = [f64; 5];

const DOTS: [(Shape, f64, f64); 5] = [
    (Shape::LowShelf, 70.0, 0.7),
    (Shape::Peak, 220.0, 0.9),
    (Shape::Peak, 900.0, 0.9),
    (Shape::Peak, 3400.0, 0.9),
    (Shape::HighShelf, 9000.0, 0.7),
];

pub fn taste_bands(t: &Taste) -> Vec<Band> {
    DOTS.iter()
        .zip(t)
        .filter(|(_, &gain)| gain != 0.0)
        .map(|(&(shape, freq, q), &gain)| Band {
            shape,
            freq,
            gain,
            q,
        })
        .collect()
}

/// Normalized so that a0 is 1.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Biquad {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Biquad {
    /// Audio EQ Cookbook (RBJ), the Q variants.
    fn new(band: &Band, rate: f64) -> Self {
        let a = 10f64.powf(band.gain / 40.0);
        let (sin, cos) = (TAU * band.freq / rate).sin_cos();
        let alpha = sin / (2.0 * band.q);
        let k = 2.0 * a.sqrt() * alpha;
        let (up, down) = (a + 1.0, a - 1.0);
        let (b0, b1, b2, a0, a1, a2) = match band.shape {
            Shape::Peak => (
                1.0 + alpha * a,
                -2.0 * cos,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos,
                1.0 - alpha / a,
            ),
            Shape::LowShelf => (
                a * (up - down * cos + k),
                2.0 * a * (down - up * cos),
                a * (up - down * cos - k),
                up + down * cos + k,
                -2.0 * (down + up * cos),
                up + down * cos - k,
            ),
            Shape::HighShelf => (
                a * (up + down * cos + k),
                -2.0 * a * (down + up * cos),
                a * (up + down * cos - k),
                up - down * cos + k,
                2.0 * (down - up * cos),
                up - down * cos - k,
            ),
        };
        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        }
    }

    /// Exact for a peak; for a narrow shelf, close to its resonance.
    fn centre(&self, rate: f64) -> f64 {
        (-self.a1 / (1.0 + self.a2)).acos() * rate / TAU
    }
}

pub fn design(bands: &[Band], rate: f64) -> Vec<Biquad> {
    bands
        .iter()
        .filter(|b| b.gain != 0.0 && b.freq < rate / 2.0)
        .map(|b| Biquad::new(b, rate))
        .collect()
}

pub fn response_db(chain: &[Biquad], freq: f64, rate: f64) -> f64 {
    let w = TAU * freq / rate;
    let (sin1, cos1) = w.sin_cos();
    let (sin2, cos2) = (2.0 * w).sin_cos();
    let power = |c0: f64, c1: f64, c2: f64| {
        (c0 + c1 * cos1 + c2 * cos2).powi(2) + (c1 * sin1 + c2 * sin2).powi(2)
    };
    chain
        .iter()
        .map(|s| 10.0 * (power(s.b0, s.b1, s.b2) / power(1.0, s.a1, s.a2)).log10())
        .sum()
}

/// Level changes that go with a curve. Neither is ever above 0.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Level {
    /// Lowers the equalized signal so that its boosts don't clip.
    pub headroom_db: f64,
    /// Lowers the original to the loudness of the equalized signal, headroom included.
    pub loudness_db: f64,
}

const GRID_POINTS: usize = 512;

/// Share of a typical track's loudness in each third-octave from 20 Hz to 20 kHz, per mille:
/// BS.1770 weighting times the average spectrum of 24 tracks.
const LOUDNESS_WEIGHTS: [f64; 31] = [
    0.0, 0.0, 0.4, 9.3, 42.7, 73.7, 68.8, 76.7, 56.8, 61.7, 62.4, 87.3, 104.4, 53.1, 39.1, 53.6,
    34.5, 30.5, 20.2, 21.7, 18.5, 17.2, 14.5, 13.9, 11.7, 9.2, 7.8, 8.2, 2.4, 0.1, 0.0,
];

pub fn level(chain: &[Biquad], rate: f64) -> Level {
    let (bottom, top) = (20.0, f64::min(20_000.0, 0.499 * rate));
    let (mut hi, mut lo) = (0f64, 0f64);
    let grid = (0..GRID_POINTS)
        .map(|i| bottom * f64::powf(top / bottom, i as f64 / (GRID_POINTS - 1) as f64));
    // Narrow peaks fall between the grid points. A NaN centre is in no range.
    let centres = chain
        .iter()
        .map(|s| s.centre(rate))
        .filter(|f| (bottom..=top).contains(f));
    for freq in grid.chain(centres) {
        let db = response_db(chain, freq, rate);
        hi = hi.max(db);
        lo = lo.min(db);
    }
    // Very loud masters overshoot the curve's highest point a little.
    let margin = (0.25 * (hi - lo)).min(1.5);
    let headroom_db = 0.0 - hi - margin;

    let (mut power, mut total) = (0.0, 0.0);
    for (k, weight) in (-17..).zip(LOUDNESS_WEIGHTS) {
        let freq = 1000.0 * 2f64.powf(k as f64 / 3.0);
        if freq < rate / 2.0 {
            power += weight * 10f64.powf(response_db(chain, freq, rate) / 10.0);
            total += weight;
        }
    }
    let loudness_db = (10.0 * (power / total).log10() + headroom_db).min(0.0);

    Level {
        headroom_db,
        loudness_db,
    }
}

#[cfg(test)]
mod tests {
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

    fn peak(freq: f64, gain: f64, q: f64) -> Band {
        band(Shape::Peak, freq, gain, q)
    }

    #[track_caller]
    fn near(actual: f64, expected: f64, tolerance: f64) {
        assert!(
            (actual - expected).abs() <= tolerance,
            "{actual} is not within {tolerance} of {expected}"
        );
    }

    #[test]
    fn rbj_reference_values() {
        let at = |b: Band, freq| response_db(&design(&[b], 48_000.0), freq, 48_000.0);

        let bell = peak(1000.0, 6.0, 1.0);
        near(at(bell, 1000.0), 6.0, 0.01);
        assert!(at(bell, 50.0) < 0.1);

        let low = band(Shape::LowShelf, 70.0, 10.0, 0.7);
        near(at(low, 70.0), 5.0, 0.01);
        near(at(low, 10.0), 10.0, 0.1);

        let high = band(Shape::HighShelf, 9000.0, -6.0, 0.7);
        near(at(high, 9000.0), -3.0, 0.01);
    }

    #[test]
    fn matches_the_shared_fixture() {
        #[derive(Deserialize)]
        struct Row {
            #[serde(flatten)]
            band: Band,
            rate: f64,
            at: f64,
            db: f64,
        }
        let rows: Vec<Row> = serde_json::from_str(include_str!("fixtures/response.json")).unwrap();
        assert_eq!(rows.len(), 108);
        for row in rows {
            let chain = design(&[row.band], row.rate);
            near(response_db(&chain, row.at, row.rate), row.db, 0.001);
        }
    }

    #[test]
    fn bands_at_or_above_half_the_rate_are_skipped() {
        let b = [peak(22_050.0, 6.0, 1.0)];
        assert!(design(&b, 44_100.0).is_empty());
        assert_eq!(design(&b, 48_000.0).len(), 1);
    }

    #[test]
    fn bands_without_gain_are_skipped() {
        assert!(design(&[peak(1000.0, 0.0, 1.0)], 48_000.0).is_empty());
    }

    #[test]
    fn flat_needs_no_level_change() {
        let l = level(&[], 44_100.0);
        assert_eq!((l.headroom_db, l.loudness_db), (0.0, 0.0));
    }

    #[test]
    fn headroom() {
        let of = |gain| level(&design(&[peak(1000.0, gain, 1.0)], 48_000.0), 48_000.0).headroom_db;
        near(of(6.0), -7.5, 0.05);
        near(of(-6.0), -1.5, 0.05);
    }

    #[test]
    fn narrow_boosts_are_not_missed() {
        for rate in [44_100.0, 192_000.0] {
            for q in [10.0, 20.0, 50.0] {
                for freq in [
                    99.3, 100.0, 100.7, 101.1, 993.0, 1000.0, 1007.0, 1011.0, 8930.0, 9000.0,
                    9070.0, 9110.0,
                ] {
                    let chain = design(&[peak(freq, 30.0, q)], rate);
                    near(level(&chain, rate).headroom_db, -31.5, 0.05);
                }
            }
        }
    }

    #[test]
    fn headroom_ignores_how_the_curve_is_split() {
        let rate = 48_000.0;
        let from_curve = |chain: &[Biquad]| {
            let curve: Vec<f64> = (0..512)
                .map(|i| 20.0 * 1000f64.powf(i as f64 / 511.0))
                .chain([1000.0])
                .map(|freq| response_db(chain, freq, rate))
                .collect();
            let hi = curve.iter().copied().fold(0.0, f64::max);
            let lo = curve.iter().copied().fold(0.0, f64::min);
            -(hi + (0.25 * (hi - lo)).min(1.5))
        };
        let one = design(&[peak(1000.0, 6.0, 1.0)], rate);
        let two = design(&[peak(1000.0, 3.0, 1.0); 2], rate);
        near(level(&one, rate).headroom_db, from_curve(&one), 1e-9);
        near(level(&two, rate).headroom_db, from_curve(&two), 1e-9);

        // An equal boost and cut cancel exactly: a longer chain, the same curve.
        let mut padded = one.clone();
        padded.extend(design(
            &[peak(300.0, 4.0, 2.0), peak(300.0, -4.0, 2.0)],
            rate,
        ));
        let (a, b) = (level(&one, rate), level(&padded, rate));
        near(a.headroom_db, b.headroom_db, 1e-9);
        near(a.loudness_db, b.loudness_db, 1e-9);
    }

    // Expected values computed with numpy, independently of this code.
    #[test]
    fn loudness_reference_values() {
        let of = |bands: &[Band]| level(&design(bands, 44_100.0), 44_100.0).loudness_db;
        near(of(&[peak(1000.0, 6.0, 1.0)]), -6.11085, 1e-4);
        near(of(&[peak(1000.0, -6.0, 1.0)]), -2.31933, 1e-4);
        near(
            of(&[band(Shape::LowShelf, 70.0, 10.0, 0.7)]),
            -9.14750,
            1e-4,
        );
        near(
            of(&[band(Shape::HighShelf, 9000.0, 6.0, 0.7)]),
            -7.37975,
            1e-4,
        );
        near(
            of(&taste_bands(&[1.0, 0.0, -4.0, 0.0, 2.0])),
            -3.98720,
            1e-4,
        );
    }

    #[test]
    fn taste_leaves_out_untouched_dots() {
        assert!(taste_bands(&[0.0; 5]).is_empty());
        assert_eq!(
            taste_bands(&[1.0, 2.0, 0.0, 3.5, -10.0]),
            [
                band(Shape::LowShelf, 70.0, 1.0, 0.7),
                peak(220.0, 2.0, 0.9),
                peak(3400.0, 3.5, 0.9),
                band(Shape::HighShelf, 9000.0, -10.0, 0.7),
            ]
        );
    }

    #[test]
    fn band_limits() {
        for ok in [
            peak(5.0, -30.0, 0.1),
            peak(24_000.0, 30.0, 50.0),
            peak(1000.0, 0.0, 1.0),
        ] {
            assert!(ok.in_range(), "{ok:?}");
        }
        for bad in [
            peak(4.9, 0.0, 1.0),
            peak(24_001.0, 0.0, 1.0),
            peak(1000.0, 30.1, 1.0),
            peak(1000.0, -30.1, 1.0),
            peak(1000.0, 0.0, 0.09),
            peak(1000.0, 0.0, 50.1),
            peak(f64::NAN, 0.0, 1.0),
            peak(1000.0, f64::NAN, 1.0),
            peak(1000.0, 0.0, f64::INFINITY),
        ] {
            assert!(!bad.in_range(), "{bad:?}");
        }
    }

    fn any_band() -> impl Strategy<Value = Band> {
        let shape = prop_oneof![
            Just(Shape::Peak),
            Just(Shape::LowShelf),
            Just(Shape::HighShelf)
        ];
        (shape, 5.0..=24_000.0, -30.0..=30.0, 0.1..=50.0)
            .prop_map(|(shape, freq, gain, q)| band(shape, freq, gain, q))
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(200))]
        #[test]
        fn never_louder(
            bands in proptest::collection::vec(any_band(), 0..=37),
            rate in proptest::sample::select(vec![44_100.0, 48_000.0, 96_000.0, 192_000.0]),
        ) {
            let l = level(&design(&bands, rate), rate);
            prop_assert!(l.headroom_db <= 0.0, "{l:?}");
            prop_assert!(l.loudness_db <= 0.0, "{l:?}");
        }
    }
}
