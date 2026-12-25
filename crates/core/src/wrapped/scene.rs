//! What's drawn behind a story's pages and on its card, and how a cover moves: places, sizes and times. The drawing is in
//! `crates/app/src/wrapped`.

use std::f32::consts::TAU;

use super::Page;
use super::year::{Accent, Look, Ribbon, SIDE};
use crate::palette::Argb;

/// Out fast, in gently.
pub fn ease_out(t: f32) -> f32 {
    let left = 1.0 - t.clamp(0.0, 1.0);
    1.0 - left * left * left
}

/// A ribbon that unrolls, in units from a corner (0 or 1 each way), so a scene keeps its shape in any window.
#[derive(Clone, Debug)]
pub struct Strip {
    pub corner: [f32; 2],
    pub from: [f32; 2],
    pub to: [f32; 2],
    pub width: f32,
    pub colours: Vec<Argb>,
    pub delay: f32,
    pub tail: bool,
}

/// A piece of a scene's confetti: its place as shares of the part it falls in, and which of the four bright colours.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bit {
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub colour: usize,
    pub fall: f32,
    pub spin: f32,
    pub turn: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scene {
    Intro,
    Minutes,
    Crossed,
    Cornered,
    Hung,
    Confetti,
    Card,
    CardWide,
}

type Laid = ([f32; 2], [f32; 2], [f32; 2], f32, usize, usize, f32, bool);

const PINK: usize = 0;
const ORANGE: usize = 1;
const YELLOW: usize = 2;
const SKY: usize = 3;
const BLUE: usize = 4;
const TL: [f32; 2] = [0.0, 0.0];
const TR: [f32; 2] = [1.0, 0.0];
const BL: [f32; 2] = [0.0, 1.0];
const BR: [f32; 2] = [1.0, 1.0];

const CROSSED: [Laid; 4] = [
    (BL, [-30.0, -40.0], [120.0, -170.0], 44.0, BLUE, BLUE, 0.0, false),
    (BL, [-40.0, -190.0], [150.0, -20.0], 40.0, SKY, BLUE, 0.15, true),
    (BR, [40.0, -150.0], [-190.0, -30.0], 46.0, PINK, ORANGE, 0.3, true),
    (TR, [40.0, 20.0], [-120.0, 110.0], 38.0, YELLOW, ORANGE, 0.2, true),
];
const CORNERED: [Laid; 4] = [
    (TR, [20.0, -30.0], [-110.0, 130.0], 44.0, SKY, BLUE, 0.0, true),
    (TR, [40.0, 150.0], [-170.0, 70.0], 34.0, PINK, PINK, 0.2, true),
    (BL, [-30.0, -90.0], [170.0, -24.0], 48.0, YELLOW, ORANGE, 0.1, true),
    (BL, [20.0, 40.0], [70.0, -150.0], 36.0, BLUE, SKY, 0.3, true),
];
const HUNG: [Laid; 4] = [
    (TL, [-40.0, 130.0], [130.0, 64.0], 40.0, ORANGE, PINK, 0.0, true),
    (TL, [60.0, -30.0], [20.0, 170.0], 34.0, YELLOW, YELLOW, 0.2, true),
    (BR, [30.0, -50.0], [-150.0, -130.0], 46.0, BLUE, SKY, 0.1, true),
    (BR, [-40.0, 40.0], [-90.0, -160.0], 36.0, PINK, ORANGE, 0.3, true),
];
const CARD: [Laid; 5] = [
    (TL, [262.0, -30.0], [318.0, 104.0], 34.0, YELLOW, ORANGE, 0.0, true),
    (TL, [-30.0, 190.0], [170.0, 292.0], 34.0, BLUE, SKY, 0.0, false),
    (TL, [180.0, 270.0], [22.0, 300.0], 30.0, YELLOW, YELLOW, 0.0, true),
    (TL, [400.0, 130.0], [180.0, 230.0], 38.0, PINK, ORANGE, 0.0, false),
    (TL, [180.0, 220.0], [336.0, 296.0], 34.0, BLUE, SKY, 0.0, true),
];
const CARD_WIDE: [Laid; 4] = [
    (TL, [560.0, -30.0], [632.0, 70.0], 30.0, YELLOW, ORANGE, 0.0, true),
    (TL, [-30.0, 130.0], [110.0, 220.0], 30.0, BLUE, SKY, 0.0, false),
    (TL, [110.0, 190.0], [238.0, 128.0], 34.0, ORANGE, PINK, 0.0, true),
    (TL, [110.0, 220.0], [234.0, 276.0], 30.0, BLUE, SKY, 0.0, true),
];

impl Scene {
    /// A different corner each time, and never where a list runs down a page's left.
    pub fn of(page: Page) -> Self {
        match page {
            Page::Intro => Self::Intro,
            Page::Minutes => Self::Minutes,
            Page::Months | Page::Artists => Self::Hung,
            Page::Genres | Page::Songs => Self::Crossed,
            Page::Album | Page::TopSong => Self::Cornered,
            Page::Summary => Self::Confetti,
        }
    }

    pub fn strips(self, look: &Look) -> Vec<Strip> {
        let laid: &[Laid] = match self {
            Self::Intro | Self::Crossed => &CROSSED,
            Self::Minutes | Self::Cornered => &CORNERED,
            Self::Hung => &HUNG,
            Self::Confetti => &[],
            Self::Card => &CARD,
            Self::CardWide => &CARD_WIDE,
        };
        let accent = |i: usize| -> Accent { look.accents[i] };
        let strip = |&(corner, from, to, width, a, b, delay, tail): &Laid| Strip {
            corner,
            from,
            to,
            width,
            colours: accent(a).blend(accent(b)),
            delay,
            tail,
        };
        laid.iter().map(strip).collect()
    }

    /// How far down the waveform runs, as a share of the height.
    pub fn wave(self, width: f32, height: f32) -> Option<f32> {
        let share = match self {
            Self::Intro => 0.7,
            Self::Minutes => 0.76,
            _ => return None,
        };
        // Where it's wider than tall the words come further down.
        Some(if width > height * 1.2 { 0.86 } else { share })
    }

    pub fn on_card(self) -> bool {
        matches!(self, Self::Card | Self::CardWide)
    }

    /// The part confetti falls in, as shares of the size.
    pub fn falls_in(self) -> [f32; 2] {
        match self {
            Self::Card => [1.0, 0.5],
            Self::CardWide => [0.36, 0.75],
            _ => [1.0, 1.0],
        }
    }

    /// How plain a piece is at these shares of the size: faint in the middle, where the words are.
    pub fn plain(self, x: f32, y: f32) -> f32 {
        if self.on_card() {
            return 1.0;
        }
        let out = ((x - 0.5).abs() / 0.5).max((y - 0.5).abs() / 0.5);
        0.15 + 0.85 * ((out - 0.6) / 0.3).clamp(0.0, 1.0)
    }

    /// The same each time.
    pub fn confetti(self, count: usize) -> Vec<Bit> {
        let mut dice = Dice::new(self as i32 + 11);
        let bit = |_| Bit {
            x: dice.share(),
            y: dice.share(),
            size: 5.0 + dice.share() * 8.0,
            colour: dice.quarter(),
            fall: 6.0 + dice.share() * 16.0,
            spin: 0.4 + dice.share() * 1.2,
            turn: dice.share() * TAU,
        };
        (0..count).map(bit).collect()
    }
}

/// As Kotlin's `Random(seed)` is written, so the pieces lie as they do on Android.
struct Dice([u32; 5], u32);

impl Dice {
    fn new(seed: i32) -> Self {
        let (a, b) = (seed as u32, (seed >> 31) as u32);
        let mut dice = Dice([a, b, 0, 0, !a], (a << 10) ^ (b >> 4));
        for _ in 0..64 {
            dice.next();
        }
        dice
    }

    fn next(&mut self) -> u32 {
        let [x, y, z, w, v] = self.0;
        let t = x ^ (x >> 2);
        let t = (t ^ (t << 1)) ^ v ^ (v << 4);
        self.0 = [y, z, w, v, t];
        self.1 = self.1.wrapping_add(362_437);
        t.wrapping_add(self.1)
    }

    fn share(&mut self) -> f32 {
        (self.next() >> 8) as f32 / (1 << 24) as f32
    }

    fn quarter(&mut self) -> usize {
        (self.next() >> 30) as usize
    }
}

impl Look {
    /// How high the waveform is, 0 to 1, `i` bars along.
    pub fn swell(&self, i: f32) -> f32 {
        0.3 + 0.7 * ((i * self.pitch + self.phase).sin() * (i * 0.11 + 1.0).cos()).abs()
    }
}

impl Ribbon {
    /// The part of its length within the cover's square, or `beyond` its sides. None if it hardly shows.
    pub fn inside(&self, beyond: f32) -> Option<(f32, f32)> {
        let side = SIDE as f32;
        let (mut from, mut to) = (0f32, 1f32);
        let d = [self.b[0] - self.a[0], self.b[1] - self.a[1]];
        for (at, by, low, high) in [(self.a[0], d[0], -beyond, side + beyond), (self.a[1], d[1], 0.0, side)] {
            if by == 0.0 {
                if !(low..=high).contains(&at) {
                    return None;
                }
                continue;
            }
            let (p, q) = ((low - at) / by, (high - at) / by);
            from = from.max(p.min(q));
            to = to.min(p.max(q));
        }
        ((to - from) * d[0].hypot(d[1]) >= self.width / 2.0).then_some((from, to))
    }

    /// Where it lies `t` seconds in, swaying a little, each in its own time. `i` is its place among them.
    pub fn at(&self, i: usize, t: f32, (from, to): (f32, f32)) -> ([f32; 2], [f32; 2]) {
        let full = [self.b[0] - self.a[0], self.b[1] - self.a[1]];
        let long = full[0].hypot(full[1]);
        let across = [-full[1] / long, full[0] / long];
        let n = i as f32;
        let sway = 0.55 + (i % 4) as f32 * 0.12;
        let (start, end) = (5.0 * (t * sway + n * 1.9).sin(), 7.0 * (t * sway * 1.2 + n * 2.6 + 1.0).sin());
        let end_of = |part: f32, by: f32| [0, 1].map(|k| self.a[k] + full[k] * part + across[k] * by);
        (end_of(from, start), end_of(to, end))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wrapped::year;

    #[test]
    fn confetti_falls_the_same_each_time() {
        let bits = Scene::Intro.confetti(50);
        assert_eq!(bits[..24], Scene::Intro.confetti(24)[..]);
        assert!(bits.iter().all(|b| (0.0..1.0).contains(&b.x) && (5.0..13.0).contains(&b.size) && b.colour < 4));
        assert_ne!(bits, Scene::Card.confetti(50));
    }

    #[test]
    fn what_shows_of_a_ribbon_without_an_edge() {
        let ribbon = |a, b| Ribbon { a, b, width: 40.0, colours: vec![], tail: true };
        assert_eq!(ribbon([100.0, 100.0], [300.0, 300.0]).inside(60.0), Some((0.0, 1.0)));
        assert_eq!(ribbon([-160.0, 300.0], [440.0, 300.0]).inside(40.0), Some((0.2, 1.0)));
        assert_eq!(ribbon([-160.0, -5.0], [440.0, -5.0]).inside(40.0), None);
        assert_eq!(ribbon([300.0, -100.0], [300.0, 10.0]).inside(40.0), None);
        for look in (2020..2030).map(year::look) {
            assert!(look.ribbons.iter().filter(|r| r.inside(60.0).is_some()).count() >= 6);
            assert!((0..60).map(|i| look.swell(i as f32)).all(|s| (0.29..=1.0).contains(&s)));
        }
    }

    #[test]
    fn a_wave_where_the_words_arent() {
        assert_eq!(Scene::of(Page::Intro).wave(360.0, 640.0), Some(0.7));
        assert_eq!(Scene::of(Page::Minutes).wave(1280.0, 800.0), Some(0.86));
        assert_eq!(Scene::of(Page::Genres).wave(1280.0, 800.0), None);
        assert_eq!(
            (Scene::Hung.plain(0.5, 0.5), Scene::Hung.plain(0.02, 0.5), Scene::Card.plain(0.5, 0.5)),
            (0.15, 1.0, 1.0)
        );
    }
}
