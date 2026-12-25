//! How synced lyrics scroll: at each moment, how far down them the mark (a third of the way down the view) is.
//!
//! The strict way puts each line at the mark exactly as it starts, at a steady speed in between, so its speed changes at
//! every line. This is that, blurred over time with a Gaussian, and held within a band of a lightly blurred copy by a soft
//! clamp. A line can be a little early or late, but the scrolling no longer speeds up and slows down at each. It only moves
//! forward.
//!
//! The strict way is a sum of ramps, one for each change of speed, and a blurred ramp has a closed form: this is exact, and
//! cheap enough to work out at every frame.

/// How far a change of speed is spread, in ms.
pub const SMOOTHING: f64 = 2500.0;
/// How far a line may be from the mark as it starts, in pixels.
pub const BAND: f64 = 48.0;
/// Lines that start together get a moment each, so speeds stay finite.
const MIN_LINE: f64 = 50.0;
const TIGHT: f64 = 500.0;

#[derive(Clone, Debug)]
pub struct LyricsPath {
    origin: f64,
    /// When the speed changes, and by how much (pixels a ms).
    turns: Vec<(f64, f64)>,
    sigma: f64,
    band: f64,
}

impl LyricsPath {
    /// The lines' starts in ms and their tops in pixels, as many of each.
    pub fn new(starts: &[i64], tops: &[f64], sigma: f64, band: f64) -> Self {
        let mut knots: Vec<f64> = Vec::with_capacity(starts.len());
        for start in starts {
            let least = knots.last().map_or(f64::MIN, |last| last + MIN_LINE);
            knots.push((*start as f64).max(least));
        }
        let speed = |i: usize| match (tops.get(i), tops.get(i + 1), knots.get(i), knots.get(i + 1)) {
            (Some(a), Some(b), Some(from), Some(to)) => (b - a) / (to - from),
            _ => 0.0,
        };
        let turns = (0..knots.len()).map(|i| (knots[i], speed(i) - if i > 0 { speed(i - 1) } else { 0.0 })).collect();
        Self { origin: tops.first().copied().unwrap_or(0.0), turns, sigma, band }
    }

    /// What's at the mark, `at` ms into the song.
    pub fn at(&self, at: f64) -> f64 {
        let along = |sigma| self.turns.iter().map(|(knot, turn)| turn * blurred_ramp(at - knot, sigma)).sum::<f64>();
        let (tight, smooth) = (along(TIGHT), along(self.sigma));
        self.origin + tight + soft_clamp(smooth - tight, self.band)
    }
}

/// max(x, 0) blurred by a Gaussian of deviation `s`.
fn blurred_ramp(x: f64, s: f64) -> f64 {
    let z = x / s;
    if z > 8.0 {
        x
    } else if z < -8.0 {
        0.0
    } else {
        x * phi(z) + s / std::f64::consts::TAU.sqrt() * (-z * z / 2.0).exp()
    }
}

/// The standard normal distribution, by Abramowitz & Stegun 7.1.26.
fn phi(z: f64) -> f64 {
    let x = z.abs() / std::f64::consts::SQRT_2;
    let t = 1.0 / (1.0 + 0.327_591_1 * x);
    let series = [1.061_405_429, -1.453_152_027, 1.421_413_741, -0.284_496_736, 0.254_829_592];
    let erf = 1.0 - t * series.iter().fold(0.0, |sum, c| sum * t + c) * (-x * x).exp();
    if z >= 0.0 { (1.0 + erf) / 2.0 } else { (1.0 - erf) / 2.0 }
}

/// Keeps `d` within `b` either way: nearly as it was to half of that, then easing off. Never turns back.
fn soft_clamp(d: f64, b: f64) -> f64 {
    d / (1.0 + (d.abs() / b).powi(4)).powf(0.25)
}

#[cfg(test)]
mod tests {
    use super::*;

    // An intro, quick lines, a long instrumental, one that wraps, two that start together, then the end.
    const STARTS: [i64; 9] = [10_000, 11_500, 13_000, 14_500, 40_000, 42_000, 42_000, 43_000, 46_000];
    const TOPS: [f64; 9] = [0.0, 110.0, 220.0, 330.0, 440.0, 630.0, 740.0, 850.0, 960.0];

    fn path() -> LyricsPath {
        LyricsPath::new(&STARTS, &TOPS, SMOOTHING, 120.0)
    }

    #[test]
    fn from_the_first_line_to_the_last_each_near_the_mark() {
        let path = path();
        assert!(path.at(0.0).abs() < 0.01 && (path.at(60_000.0) - 960.0).abs() < 0.01);
        for (start, top) in STARTS.iter().zip(TOPS) {
            assert!((path.at(*start as f64) - top).abs() < 120.0, "{start}");
        }
    }

    #[test]
    fn only_forward_and_gently() {
        let path = path();
        let at: Vec<f64> = (0..12_000).map(|i| path.at(f64::from(i) * 5.0)).collect();
        assert!(at.windows(2).all(|w| w[1] >= w[0] - 1e-6));
        // The strict way would change by about 0.07 at a line.
        assert!(at.windows(3).all(|w| ((w[2] - w[1]) - (w[1] - w[0])).abs() / 5.0 < 0.002));
    }

    #[test]
    fn a_single_line_stands_still() {
        let one = LyricsPath::new(&[5_000], &[0.0], SMOOTHING, 48.0);
        assert_eq!((one.at(0.0), one.at(9_000.0)), (0.0, 0.0));
    }
}
