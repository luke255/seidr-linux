//! How a year's Wrapped! looks, worked out from the year alone, so every device draws the same and no year has to be
//! designed (`WrappedYear.kt` on Android).
//!
//! **It must never change for a year that's been**: `vectors/wrapped/years.json` holds every one, to the bit. So the order
//! of every sum is Android's, the random numbers are our own ([`Dice`]), and sin, cos and hypot come from the `libm` crate:
//! the system's may round otherwise, and a ribbon can turn on the last bit.
//!
//! The parts go round in cycles of 7 layouts, 4 harmonies, 5 kinds of confetti, 3 waves and 11 pairs of lettering. Those
//! share no factors, so neighbours differ in every one. The hue takes a golden angle a year.

use std::collections::HashMap;
use std::f64::consts::PI;
use std::sync::{Arc, Mutex, PoisonError};

use libm::{cos, floor, hypot, sin};

use crate::palette::Argb;
use crate::palette::colour::{first_max, max_chroma};

/// A cover is drawn on a square this big, then scaled.
pub const SIDE: f64 = 600.0;
/// Which year's look the folder with all of them has: one before there was any music to count, and drawn without its number.
pub const NONE: i32 = 1895;
/// The one colour that's the same every year, for words.
pub const CREAM: Argb = Argb(0xFFF8_F1E1);

const FIRST_HUE: f64 = (300 - 130) as f64 * 360.0 / 285.0;
/// Degrees from the ground's hue to each of the five.
const HARMONIES: [[i32; 5]; 4] =
    [[63, 109, 142, -28, -4], [-62, -100, -140, 38, 8], [125, 160, 195, -75, -45], [180, 215, 85, -40, -15]];
/// Which of the five "Wrapped!" and the year are a pale tint of; None is cream.
#[rustfmt::skip]
const LETTERING: [[Option<usize>; 2]; 11] = [
    [None, None], [Some(2), Some(2)], [None, Some(0)], [Some(3), Some(3)], [Some(1), None], [Some(4), Some(4)],
    [Some(2), Some(3)], [Some(0), Some(0)], [None, Some(2)], [Some(1), Some(1)], [Some(3), None],
];
/// Where the two words are: left, top, right, bottom.
const WORDS: [[f64; 4]; 2] = [[46.0, 64.0, 554.0, 186.0], [156.0, 414.0, 444.0, 520.0]];
/// More chroma than any of them can have: it's lowered to fit.
const FULL: f64 = 112.0;
const STEPS: usize = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confetti {
    Triangles,
    Discs,
    Strips,
    Rings,
    Stars,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wave {
    Bars,
    Dots,
    Lines,
}

#[derive(Clone, Copy, Debug)]
pub struct Accent {
    pub tone: f64,
    pub hue: f64,
}

impl Accent {
    pub fn colour(self) -> Argb {
        Argb::lch(self.tone, FULL, self.hue)
    }

    /// The way to `to` by the hues between them: straight through RGB goes grey.
    pub fn blend(self, to: Accent) -> Vec<Argb> {
        let turn = around(to.hue - self.hue + 180.0, 360.0) - 180.0;
        (0..STEPS)
            .map(|i| {
                let t = i as f64 / (STEPS as f64 - 1.0);
                Argb::lch(self.tone + (to.tone - self.tone) * t, FULL, self.hue + turn * t)
            })
            .collect()
    }
}

/// One of a cover's ribbons, on its 600-unit square; an end outside the square runs off it.
#[derive(Clone, Debug, PartialEq)]
pub struct Ribbon {
    pub a: [f32; 2],
    pub b: [f32; 2],
    pub width: f32,
    pub colours: Vec<Argb>,
    /// `b` has a notch.
    pub tail: bool,
}

/// A piece of a cover's confetti.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flake {
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub colour: Argb,
    pub turn: f32,
    pub fall: f32,
    pub spin: f32,
}

#[derive(Clone, Debug)]
pub struct Look {
    pub year: i32,
    /// Behind everything.
    pub ground: Argb,
    /// The shared card, which lies on [`Look::ground`].
    pub card: Argb,
    /// Text on [`Look::loud`] and on the brights.
    pub ink: Argb,
    /// Pink, orange, yellow, sky and blue in 2026; whatever's as far apart in other years.
    pub accents: [Accent; 5],
    pub ground_hue: f64,
    pub bright: [Argb; 4],
    /// [`Look::bright`], light enough to read as words on the ground.
    pub bright_words: [Argb; 4],
    /// "Wrapped!", then the year.
    pub lettering: [Argb; 2],
    pub confetti: Confetti,
    pub wave: Wave,
    /// Along the waveform.
    pub wave_colours: Vec<Argb>,
    pub ribbons: Vec<Ribbon>,
    pub phase: f32,
    pub pitch: f32,
    pub flakes: Vec<Flake>,
}

/// `year`'s, worked out once.
pub fn look(year: i32) -> Arc<Look> {
    static MADE: Mutex<Option<HashMap<i32, Arc<Look>>>> = Mutex::new(None);
    let mut made = MADE.lock().unwrap_or_else(PoisonError::into_inner);
    made.get_or_insert_default().entry(year).or_insert_with(|| Arc::new(Look::new(year))).clone()
}

impl Look {
    /// Where a picture hasn't come, or there's none.
    pub fn no_picture(&self) -> Argb {
        Argb::lch(36.0, 34.0, self.ground_hue)
    }

    /// The one that stands out: big numbers and names, and buttons.
    pub fn loud(&self) -> Argb {
        self.bright_words[0]
    }

    pub fn accent_hue(&self) -> f64 {
        self.accents[2].hue
    }

    fn new(year: i32) -> Look {
        // Years from the first one made.
        let n = year - 2026;
        let mut dice = Dice::new(n);
        // Skips hues 55 to 130, which are brown and olive when dark.
        let hue = around(130.0 + around(FIRST_HUE + f64::from(n) * 137.508, 360.0) * 285.0 / 360.0, 360.0);
        let turn = |of: usize| n.rem_euclid(of as i32) as usize;
        let away = HARMONIES[turn(HARMONIES.len())];
        let accents: [Accent; 5] = std::array::from_fn(|i| {
            let (lowest, shift) = if i == 4 { (54.0, -6) } else { (60.0, 0) };
            vivid(hue + f64::from(away[i]), lowest, shift)
        });
        let [pink, orange, yellow, sky, _] = accents;
        let four = [yellow, pink, sky, orange];
        let bright = four.map(Accent::colour);
        let mut wave_colours = pink.blend(orange);
        wave_colours.extend(orange.blend(yellow).into_iter().skip(1));
        // In this order, as each takes from the dice.
        let ribbons = ribbons(n, &accents, &mut dice);
        let phase = (dice.next() * 6.0) as f32;
        let pitch = (0.2 + dice.next() * 0.22) as f32;
        let flakes = (0..28).map(|i| Flake {
            x: (dice.next() * SIDE) as f32,
            y: (dice.next() * SIDE) as f32,
            size: (8.0 + dice.next() * 14.0) as f32,
            colour: bright[i % 4],
            turn: (dice.next() * ROUND) as f32,
            fall: (8.0 + dice.next() * 14.0) as f32,
            spin: ((0.3 + dice.next() * 0.8) * if i % 2 == 0 { 1.0 } else { -1.0 }) as f32,
        });
        let flakes = flakes.collect();
        Look {
            year,
            ground: Argb::lch(25.0, 58.0, hue),
            card: Argb::lch(31.0, 58.0, hue),
            ink: Argb::lch(8.0, 30.0, hue),
            accents,
            ground_hue: hue,
            bright,
            bright_words: four.map(|a| Argb::lch(a.tone.max(82.0), FULL, a.hue)),
            lettering: LETTERING[turn(LETTERING.len())]
                .map(|i| i.map_or(CREAM, |i| Argb::lch(89.0, 48.0, hue + f64::from(away[i])))),
            confetti: [Confetti::Triangles, Confetti::Discs, Confetti::Strips, Confetti::Rings, Confetti::Stars]
                [turn(5)],
            wave: [Wave::Bars, Wave::Dots, Wave::Lines][turn(3)],
            wave_colours,
            ribbons,
            phase,
            pitch,
            flakes,
        }
    }
}

struct Line {
    a: [f64; 2],
    b: [f64; 2],
    width: f64,
    blend: (Accent, Accent),
    tail: bool,
}

/// Android's nearly whole turn, for the same picture there and here.
#[allow(clippy::approx_constant)]
const ROUND: f64 = 6.28;

fn line(a: [f64; 2], b: [f64; 2], width: f64, blend: (Accent, Accent)) -> Line {
    Line { a, b, width, blend, tail: true }
}

fn flat(a: [f64; 2], b: [f64; 2], width: f64, blend: (Accent, Accent)) -> Line {
    Line { a, b, width, blend, tail: false }
}

fn ribbons(n: i32, accents: &[Accent; 5], dice: &mut Dice) -> Vec<Ribbon> {
    let layout = n.rem_euclid(7);
    let lines = match layout {
        0 => scattered(accents),
        1 => slanted(accents, dice),
        2 => fanned(accents, dice),
        3 => folded(accents, dice),
        4 => woven(accents, dice),
        5 => upright(accents, dice),
        _ => chevrons(accents, dice),
    };
    // The second time round a layout is the other way about.
    let flip = n.div_euclid(7).rem_euclid(2) == 1;
    let x = |v: f64| if flip { SIDE - v } else { v } as f32;
    // The scattered ones are already placed clear of the words.
    let clear = lines.into_iter().filter_map(|l| if layout == 0 { Some(l) } else { clear_of_words(l) });
    let ribbon = |l: Line| Ribbon {
        a: [x(l.a[0]), l.a[1] as f32],
        b: [x(l.b[0]), l.b[1] as f32],
        width: l.width as f32,
        colours: l.blend.0.blend(l.blend.1),
        tail: l.tail,
    };
    clear.map(ribbon).collect()
}

fn scattered(&[p, o, y, s, b]: &[Accent; 5]) -> Vec<Line> {
    vec![
        flat([112.0, 505.0], [112.0, 222.0], 40.0, (b, b)),
        line([410.0, 222.0], [566.0, 350.0], 38.0, (b, b)),
        line([-30.0, 425.0], [272.0, 232.0], 46.0, (b, s)),
        flat([-30.0, 535.0], [112.0, 394.0], 46.0, (y, o)),
        flat([352.0, 212.0], [508.0, 428.0], 44.0, (p, o)),
        line([34.0, 440.0], [398.0, 250.0], 48.0, (p, o)),
        line([630.0, 164.0], [440.0, 240.0], 44.0, (o, y)),
        line([284.0, 612.0], [630.0, 467.0], 46.0, (o, y)),
        line([542.0, 388.0], [458.0, 630.0], 46.0, (s, b)),
        line([470.0, -10.0], [296.0, 46.0], 36.0, (o, o)),
        line([600.0, -28.0], [520.0, 58.0], 38.0, (s, b)),
    ]
}

fn slanted(&[p, o, y, s, b]: &[Accent; 5], dice: &mut Dice) -> Vec<Line> {
    let angle = rad(-26.0 - dice.next() * 14.0);
    let (dx, dy) = (cos(angle), sin(angle));
    let pairs = [(p, o), (b, s), (o, y)];
    let one = |i: i32| {
        let k = f64::from(i) - 5.5;
        let along = (dice.next() - 0.5) * 220.0;
        let half = 100.0 + dice.next() * 170.0;
        let width = 36.0 + dice.next() * 12.0;
        let s = if dice.next() < 0.5 { half } else { -half };
        let x = 300.0 - dy * k * 67.0 + dx * along;
        let y = 300.0 + dx * k * 67.0 + dy * along;
        let pair = pairs[(i - 5).rem_euclid(3) as usize];
        line([x - dx * s, y - dy * s], [x + dx * s, y + dy * s], width, pair)
    };
    (0..12).map(one).collect()
}

fn fanned(&[p, o, y, s, b]: &[Accent; 5], dice: &mut Dice) -> Vec<Line> {
    let from = 290.0 + dice.next() * 50.0;
    let pairs = [(b, s), (p, o), (o, y), (s, b), (p, p), (y, o)];
    let mut out = Vec::new();
    for (k, pair) in pairs.iter().enumerate() {
        let a = rad((-65 + k as i32 * 26) as f64 + (dice.next() - 0.5) * 6.0);
        let l = if k == 2 { 440.0 } else { 300.0 + dice.next() * 170.0 };
        out.push(line([-50.0, from], [-50.0 + cos(a) * l, from + sin(a) * l], 44.0, *pair));
    }
    for k in 0..3 {
        let a = rad(196.0 + f64::from(k * 32));
        let l = 170.0 + dice.next() * 110.0;
        out.push(line([640.0, 640.0], [640.0 + cos(a) * l, 640.0 + sin(a) * l], 40.0, pairs[k as usize + 1]));
    }
    let to = [470.0 + dice.next() * 30.0, 215.0 + dice.next() * 20.0];
    out.push(line([640.0, 250.0], to, 38.0, (o, y)));
    let to = [470.0 + dice.next() * 30.0, 330.0 + dice.next() * 20.0];
    out.push(line([640.0, 390.0], to, 38.0, (p, o)));
    out
}

fn folded(&[p, o, y, s, b]: &[Accent; 5], dice: &mut Dice) -> Vec<Line> {
    let folds = 5 + floor(dice.next() * 2.0) as i32;
    let pairs = [(p, o), (b, s), (o, y)];
    let zigzag = |x: f64, high: f64, low: f64, count: i32, step: f64, width: f64, first: i32| {
        (0..count).map(move |i| {
            let (from, to) = if i % 2 == 0 { (low, high) } else { (high, low) };
            let blend = pairs[((i + first) % 3) as usize];
            let (a, b) = ([x + f64::from(i) * step, from], [x + f64::from(i + 1) * step, to]);
            Line { a, b, width, blend, tail: i == count - 1 }
        })
    };
    zigzag(-40.0, 218.0, 392.0, folds, 680.0 / f64::from(folds), 46.0, 0)
        .chain(zigzag(-30.0, 530.0, 620.0, 2, 80.0, 38.0, 1))
        .chain(zigzag(530.0, 530.0, 620.0, 1, 100.0, 38.0, 2))
        .chain(zigzag(-20.0, -20.0, 44.0, 4, 160.0, 28.0, 1))
        .collect()
}

fn woven(&[p, o, y, s, b]: &[Accent; 5], dice: &mut Dice) -> Vec<Line> {
    let tilt = 40.0 + dice.next() * 10.0;
    let pairs = [(p, o), (b, s), (o, y), (s, b)];
    let mut out = Vec::new();
    for row in (-20..=640).step_by(106) {
        for column in (-10..=640).step_by(150) {
            let a = rad(if (column + 10) / 150 % 2 == 0 { -tilt } else { tilt });
            let half = 74.0 + dice.next() * 46.0;
            let x = f64::from(column) + (dice.next() - 0.5) * 36.0 + if row % 4 != 0 { 20.0 } else { 0.0 };
            let y = f64::from(row) + (dice.next() - 0.5) * 24.0;
            let pair = pairs[floor(dice.next() * 4.0) as usize];
            let (dx, dy) = (cos(a) * half, sin(a) * half);
            out.push(line([x - dx, y - dy], [x + dx, y + dy], 38.0, pair));
        }
    }
    out
}

fn upright(&[p, o, y, s, b]: &[Accent; 5], dice: &mut Dice) -> Vec<Line> {
    let pairs = [(b, s), (p, o), (o, y)];
    let mut out = Vec::new();
    for i in 0..9 {
        let x = 20.0 + f64::from(i * 70);
        let mut to = |from: f64, to: f64, pair: i32| {
            out.push(line([x, from], [x, to], 38.0, pairs[(pair % 3) as usize]));
        };
        let up = dice.next() < 0.5;
        let l = 95.0 + dice.next() * 105.0;
        if up {
            to(404.0, 404.0 - l, i)
        } else {
            to(196.0, 196.0 + l, i)
        }
        // Longer either side of the year.
        let end = if !(140.0..=450.0).contains(&x) { 440.0 + dice.next() * 110.0 } else { 536.0 + dice.next() * 20.0 };
        to(640.0, end, i + 1);
        to(-30.0, 18.0 + dice.next() * 36.0, i + 2);
    }
    out
}

fn chevrons(&[p, o, y, s, b]: &[Accent; 5], dice: &mut Dice) -> Vec<Line> {
    let pairs = [(b, s), (p, o), (o, y), (s, b)];
    let first = floor(dice.next() * 4.0) as i32;
    let arm = 88.0 + dice.next() * 18.0;
    let mut out = Vec::new();
    for i in 0..6 {
        let x = 10.0 + f64::from(i * 122);
        let pair = pairs[((i + first) % 4) as usize];
        out.push(flat([x - arm, 302.0 - arm], [x + 10.0, 312.0], 40.0, pair));
        out.push(flat([x - arm, 302.0 + arm], [x + 10.0, 292.0], 40.0, pair));
    }
    for i in 0..5 {
        let x = 20.0 + f64::from(i * 140);
        let pair = pairs[((i + first + 2) % 4) as usize];
        out.push(flat([x - 50.0, 640.0], [x + 30.0, 560.0], 34.0, pair));
        out.push(flat([x - 50.0, -46.0], [x + 30.0, 34.0], 34.0, pair));
    }
    out
}

/// The longest part of `l` that touches neither word, or None if there's too little of it.
fn clear_of_words(l: Line) -> Option<Line> {
    let (dx, dy) = (l.b[0] - l.a[0], l.b[1] - l.a[1]);
    let length = hypot(dx, dy);
    let room = l.width / 2.0 + 4.0;
    let at = |s: f64| [l.a[0] + dx * s / length, l.a[1] + dy * s / length];
    let (mut start, mut longest) = (None, None::<(i32, i32)>);
    let mut s = 0;
    while f64::from(s) <= length {
        let [x, y] = at(f64::from(s));
        let on = |w: &[f64; 4]| x > w[0] - room && x < w[2] + room && y > w[1] - room && y < w[3] + room;
        if WORDS.iter().any(on) {
            start = None;
        } else {
            let from = *start.get_or_insert(s);
            if longest.is_none_or(|(a, b)| s - from > b - a) {
                longest = Some((from, s));
            }
        }
        s += 4;
    }
    let (from, to) = longest.map(|(a, b)| (f64::from(a), f64::from(b))).filter(|(a, b)| b - a >= l.width * 1.25)?;
    Some(Line { a: at(from), b: at(to), tail: l.tail || to < length - 5.0, ..l })
}

fn rad(degrees: f64) -> f64 {
    degrees * PI / 180.0
}

/// `hue` at the tone where it's most vivid, kept light enough for the ground.
fn vivid(hue: f64, lowest: f64, shift: i32) -> Accent {
    let h = around(floor(hue + 0.5), 360.0);
    let tone = first_max(42..=88, |t| max_chroma(f64::from(*t), h)).unwrap_or(42);
    Accent { tone: f64::from(tone + shift).clamp(lowest, 86.0), hue: around(hue, 360.0) }
}

fn around(a: f64, b: f64) -> f64 {
    ((a % b) + b) % b
}

/// Random numbers from 0 to 1, the same for a seed for good (mulberry32).
struct Dice(u32);

impl Dice {
    fn new(seed: i32) -> Dice {
        Dice((seed as u32 ^ 0x5E1D).wrapping_mul(0x9E37_79B1))
    }

    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6D2B_79F5);
        let s = self.0;
        let mut t = (s ^ (s >> 15)).wrapping_mul(s | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dice_never_change() {
        let first = |year: i32| {
            let mut d = Dice::new(year - 2026);
            [d.next(), d.next(), d.next()]
        };
        assert_eq!(first(2025), [0.7281607277691364, 0.5682814705651253, 0.7988432724960148]);
        assert_eq!(first(2026), [0.49330200534313917, 0.5175635903142393, 0.2616222961805761]);
    }

    #[test]
    fn words_can_be_read_in_every_year() {
        for look in (1900..2200).map(Look::new) {
            for under in [look.ground, look.card] {
                for over in look.lettering.iter().chain(&look.bright_words).chain([&CREAM]) {
                    assert!(over.contrast(under) >= 4.5, "{}: {over:?} on {under:?}", look.year);
                }
            }
            for under in look.bright.iter().chain([&look.loud()]) {
                assert!(look.ink.contrast(*under) >= 4.5, "{}: ink on {under:?}", look.year);
            }
        }
    }

    #[test]
    fn neighbours_differ_and_any_year_has_a_look() {
        for (a, b) in (2000..2100).map(|y| (Look::new(y), Look::new(y + 1))) {
            assert!(a.ground != b.ground && a.confetti != b.confetti && a.wave != b.wave, "{}", a.year);
            assert!(a.ribbons != b.ribbons, "{}", a.year);
        }
        for year in [1900, 1999, 2100, 2500] {
            assert!(look(year).ribbons.len() >= 8, "{year}");
        }
    }
}
