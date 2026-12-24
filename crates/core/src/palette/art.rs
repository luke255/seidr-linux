//! The colours of a cover, from Android's `ArtPalette.kt`: the same rules in the same order with the same numbers. They
//! were tuned by eye on about 1,100 real covers at 112 px, so change none of them to suit one picture. Which cover each
//! rule came from is in Android's comments.

use super::colour::{Argb, Lch, argb_to_lch, first_max, lowest_red_over};
use super::scheme::{Scheme, Seed};

/// What was picked from a picture. The wash is its dominant colour, for the background; the accent is mostly how much of
/// the art a hue covers, a little how vivid it is. They usually share a hue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArtColours {
    pub accent_hue: f64,
    pub accent_chroma: f64,
    pub wash_hue: f64,
    pub wash_chroma: f64,
    /// 45% of the art's average lightness, from 6 (a dark page's own) to 32 (so text on it stays readable).
    pub wash_tone: f64,
    /// Neutral art with one deliberate vivid colour: the accent is that colour, and the wash the art's near-grey.
    pub splash: bool,
}

/// A dark scheme made from art, and the colour at the top of its page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArtScheme {
    pub scheme: Scheme,
    pub wash: Argb,
}

const BUCKETS: usize = 36;
const BUCKET_DEG: f64 = 360.0 / BUCKETS as f64;
/// The page background's tone: the wash's floor.
const PAGE_TONE: f64 = 6.0;
/// Chroma below this counts as grey.
const GREY_CHROMA: f64 = 10.0;
/// Art with less colourful area than this is black and white.
const MIN_COLOURFUL: f64 = 0.05;
const MIN_ACCENT_SHARE: f64 = 0.01;

// A splash: neutral art with one vivid colour.
const VIVID_CHROMA: f64 = 40.0;
const MUTED_CHROMA: f64 = 20.0;
const MIN_SPLASH_SHARE: f64 = 0.01;
/// Share of the vivid pixels that must be the one hue.
const SPLASH_PURITY: f64 = 0.75;
const MIN_MUTED_SHARE: f64 = 0.6;
const MAX_OTHER_SHARE: f64 = 0.05;
/// Degrees either side of the splash's hue that still count as it.
const SPLASH_SPREAD: f64 = 25.0;

// A thin line of colour on black-and-white art, looked for in the 224 px sample: at 112 px it blurs to grey.
const MONO_GREY_SHARE: f64 = 0.97;
const MONO_SPLASH_CHROMA: f64 = 25.0;
const MIN_MONO_SPLASH: f64 = 0.0005;
const MONO_PURITY: f64 = 0.9;

// A small vivid colour on art that's otherwise one colour: only the accent changes.
const ACCENT_SPLASH_CHROMA: f64 = 35.0;
const MIN_ACCENT_SPLASH: f64 = 0.002;
const MAX_ACCENT_SPLASH: f64 = 0.15;
const ACCENT_SPLASH_FAR: f64 = 60.0;
/// How much more vivid it must be than the background's colour.
const ACCENT_SPLASH_RATIO: f64 = 1.8;
const MAX_ACCENT_OTHER: f64 = 0.03;
// With one colour picked twice, a nearer hue will do if it's this much more vivid than the background, and the accent.
const NEAR_SPLASH_FAR: f64 = 25.0;
const NEAR_SPLASH_RATIO: f64 = 2.0;
const NEAR_OVER_ACCENT: f64 = 1.3;

// Two big colours: when the accent would be the background's own, the other takes it.
const SECOND_FAR: f64 = 60.0;
const MIN_SECOND_SHARE: f64 = 0.10;
const SECOND_CHROMA: f64 = 40.0;
/// A smaller one still counts when it's this vivid.
const VIVID_SECOND_SHARE: f64 = 0.05;
const VIVID_SECOND_CHROMA: f64 = 60.0;

// A vivid part of a dull colour: the accent takes that part.
const FOREGROUND_CHROMA: f64 = 40.0;
const FOREGROUND_SPREAD: f64 = 25.0;
const MIN_FOREGROUND: f64 = 0.02;
const FOREGROUND_RATIO: f64 = 1.5;

// Which colour is the background: the one round the border.
/// The border's width, as a fraction of the sample's.
const BORDER: f64 = 1.0 / 8.0;
const FLIP_EDGE: f64 = 1.2;
const FLIP_SIZE: f64 = 0.5;
const RIVAL_SIZE: f64 = 0.6;
/// The part of a colour's own pixels in the border: a subject's at most, a ground's at least (an even spread is 0.44).
const SUBJECT_EDGE: f64 = 0.25;
const GROUND_EDGE: f64 = 0.5;
// Or a far colour nearly as big, too muted for an accent, when the accent is this much more vivid.
const MUTED_SIZE: f64 = 0.8;
const MUTED_RATIO: f64 = 1.5;

// Skin: when faces take both picks, a second look leaves skin tones out.
const SKIN_CHROMA: f64 = 45.0;
const MIN_NOT_SKIN: f64 = 0.10;
const MIN_NOT_SKIN_PART: f64 = 0.3;

// Two soft colours: the accent takes the other one, and the background leans away from it.
const PAIR_SAME: f64 = 25.0;
const PAIR_MAX_CHROMA: f64 = 35.0;
const PAIR_FAR: f64 = 75.0;
const MIN_PAIR_SHARE: f64 = 0.06;
const PAIR_CHROMA: f64 = 22.0;
/// Of two about as big, the softer: this much share per unit of chroma.
const PAIR_SOFTER: f64 = 0.0002;
const PAIR_VIVID: f64 = 25.0;
const PAIR_SPREAD: f64 = 15.0;
const PAIR_LEAN: f64 = 30.0;
const PAIR_LEAN_SIZE: f64 = 0.75;

/// The colours of a cover sampled at 112 px (ARGB), or None for black-and-white art. `fine` (the same at 224 px) is only
/// read for that, to find a thin line of colour. `width` is the sample's, to find its border.
pub fn extract(pixels: &[u32], fine: Option<&[u32]>, width: usize) -> Option<ArtColours> {
    let art = Art::of(pixels, width)?;
    let wash_tone = (art.px.iter().map(|p| p.l).sum::<f64>() / art.n() * 0.45).clamp(PAGE_TONE, 32.0);
    splash(&art, wash_tone)
        .or_else(|| dominant(&art, wash_tone).map(|first| muted_pair(&art, first).unwrap_or(first)))
        .or_else(|| match fine.and_then(|f| Art::of(f, width * 2)) {
            Some(fine) => mono_splash(&fine, wash_tone),
            None => mono_splash(&art, wash_tone),
        })
}

/// The opaque pixels, and whether each is in the border.
struct Art {
    px: Vec<Lch>,
    edge: Vec<bool>,
}

impl Art {
    fn of(pixels: &[u32], width: usize) -> Option<Self> {
        let w = width.max(1);
        let height = pixels.len() / w;
        let ring = ((w as f64 * BORDER) as usize).max(1);
        let mut art = Self { px: Vec::with_capacity(pixels.len()), edge: Vec::with_capacity(pixels.len()) };
        // Neighbours are often the same colour, and this is most of the work.
        let mut last = (0, Lch { l: 0.0, c: 0.0, h: 0.0 });
        for (i, &argb) in pixels.iter().enumerate() {
            if argb >> 24 < 128 {
                continue;
            }
            if last.0 != argb {
                last = (argb, argb_to_lch(argb));
            }
            let (x, y) = (i % w, i / w);
            art.px.push(last.1);
            art.edge.push(x < ring || x + ring >= w || y < ring || y + ring >= height);
        }
        (!art.px.is_empty()).then_some(art)
    }

    fn n(&self) -> f64 {
        self.px.len() as f64
    }
}

fn bucket(h: f64) -> usize {
    ((h / BUCKET_DEG) as usize).min(BUCKETS - 1)
}

/// A bucket counted with its neighbours, so a hue spread over a gradient isn't split.
fn excited(counts: &[u32; BUCKETS], b: usize) -> f64 {
    f64::from(counts[(b + BUCKETS - 1) % BUCKETS] + counts[b] + counts[(b + 1) % BUCKETS])
}

fn hue_distance(a: f64, b: f64) -> f64 {
    (((a - b) % 360.0 + 540.0) % 360.0 - 180.0).abs()
}

/// Averages hues round the circle, weighted by chroma.
#[derive(Clone, Copy, Default)]
struct HueMean {
    a: f64,
    b: f64,
    c: f64,
    count: u32,
}

impl HueMean {
    fn add(&mut self, p: &Lch) {
        let rad = p.h.to_radians();
        self.a += p.c * rad.cos();
        self.b += p.c * rad.sin();
        self.c += p.c;
        self.count += 1;
    }

    fn of<'a>(pixels: impl Iterator<Item = &'a Lch>) -> Self {
        let mut mean = Self::default();
        pixels.for_each(|p| mean.add(p));
        mean
    }

    fn hue(&self) -> f64 {
        (self.b.atan2(self.a).to_degrees() + 360.0) % 360.0
    }

    fn chroma(&self) -> f64 {
        self.c / f64::from(self.count)
    }

    /// Lower than [`Self::chroma`] when the hues disagree.
    fn net_chroma(&self) -> f64 {
        if self.count == 0 { 0.0 } else { self.a.hypot(self.b) / f64::from(self.count) }
    }

    fn count(&self) -> f64 {
        f64::from(self.count)
    }
}

/// The hue most of `pixels` share: the middle of its bucket, if at least `purity` of them are in it or beside it.
fn one_hue<'a>(pixels: impl Iterator<Item = &'a Lch>, purity: f64) -> Option<f64> {
    let mut counts = [0; BUCKETS];
    let mut total = 0.0;
    for p in pixels {
        counts[bucket(p.h)] += 1;
        total += 1.0;
    }
    let top = first_max(0..BUCKETS, |b| excited(&counts, *b))?;
    (excited(&counts, top) >= total * purity).then_some((top as f64 + 0.5) * BUCKET_DEG)
}

fn near(p: &Lch, centre: f64) -> bool {
    hue_distance(p.h, centre) <= BUCKET_DEG * 1.5
}

/// Neutral art with one vivid colour: most of the vivid pixels, on mostly muted art with little other colour.
fn splash(art: &Art, wash_tone: f64) -> Option<ArtColours> {
    let vivid = || art.px.iter().filter(|p| p.c >= VIVID_CHROMA);
    if (vivid().count() as f64) < art.n() * MIN_SPLASH_SHARE {
        return None;
    }
    let centre = one_hue(vivid(), SPLASH_PURITY)?;
    let accent = HueMean::of(vivid().filter(|p| near(p, centre)));
    let hue = accent.hue();
    let neutral = HueMean::of(art.px.iter().filter(|p| p.c < MUTED_CHROMA));
    let other = art.px.iter().filter(|p| p.c >= MUTED_CHROMA && hue_distance(p.h, hue) > SPLASH_SPREAD).count() as f64;
    if neutral.count() < art.n() * MIN_MUTED_SHARE || other > art.n() * MAX_OTHER_SHARE {
        return None;
    }
    Some(splashed(&accent, &neutral, wash_tone))
}

/// Black-and-white art with a fine line of one colour.
fn mono_splash(art: &Art, wash_tone: f64) -> Option<ArtColours> {
    let vivid = |p: &Lch| p.c >= MONO_SPLASH_CHROMA;
    let grey = art.px.iter().filter(|p| p.c < GREY_CHROMA).count() as f64;
    let total = art.px.iter().filter(|p| vivid(p)).count() as f64;
    if grey < art.n() * MONO_GREY_SHARE || total < art.n() * MIN_MONO_SPLASH {
        return None;
    }
    let centre = one_hue(art.px.iter().filter(|p| vivid(p)), MONO_PURITY)?;
    let accent = HueMean::of(art.px.iter().filter(|p| vivid(p) && near(p, centre)));
    let neutral = HueMean::of(art.px.iter().filter(|p| p.c < MUTED_CHROMA));
    Some(splashed(&accent, &neutral, wash_tone))
}

fn splashed(accent: &HueMean, neutral: &HueMean, wash_tone: f64) -> ArtColours {
    ArtColours {
        accent_hue: accent.hue(),
        accent_chroma: accent.chroma(),
        wash_hue: neutral.hue(),
        wash_chroma: neutral.net_chroma(),
        wash_tone,
        splash: true,
    }
}

/// The general case, with a second look when skin took both picks.
fn dominant(art: &Art, wash_tone: f64) -> Option<ArtColours> {
    let first = pick(art, wash_tone, false)?;
    if !skin_hue(first.wash_hue) || !skin_hue(first.accent_hue) || first.accent_chroma >= SKIN_CHROMA {
        return Some(first);
    }
    let coloured = || art.px.iter().filter(|p| p.c >= GREY_CHROMA);
    let others = coloured().filter(|p| !is_skin(p)).count() as f64;
    if others < art.n() * MIN_NOT_SKIN || others < coloured().count() as f64 * MIN_NOT_SKIN_PART {
        return Some(first);
    }
    // Only if that finds a colour well away from skin, not just hair or paper.
    let near_skin = |h: f64| (10.0..=110.0).contains(&h);
    pick(art, wash_tone, true).filter(|c| !near_skin(c.wash_hue) || !near_skin(c.accent_hue)).or(Some(first))
}

fn skin_hue(h: f64) -> bool {
    (25.0..=85.0).contains(&h)
}

fn is_skin(p: &Lch) -> bool {
    skin_hue(p.h) && p.c < SKIN_CHROMA && (30.0..=90.0).contains(&p.l)
}

fn pick(art: &Art, wash_tone: f64, skip_skin: bool) -> Option<ArtColours> {
    let coloured = || art.px.iter().zip(&art.edge).filter(|(p, _)| p.c >= GREY_CHROMA);
    if (coloured().count() as f64) < art.n() * MIN_COLOURFUL {
        return None;
    }
    let mut pop = [0u32; BUCKETS];
    let mut edge_pop = [0u32; BUCKETS];
    let mut means = [HueMean::default(); BUCKETS];
    for (p, edge) in coloured().filter(|(p, _)| !(skip_skin && is_skin(p))) {
        let b = bucket(p.h);
        pop[b] += 1;
        edge_pop[b] += u32::from(*edge);
        means[b].add(p);
    }
    // Without skin, shares are of the colour that's left.
    let total = if skip_skin { f64::from(pop.iter().sum::<u32>()) } else { art.n() };
    if total == 0.0 {
        return None;
    }

    let share = |b: usize| excited(&pop, b) / total;
    let own_share = |b: usize| f64::from(pop[b]) / total;
    let apart = |a: usize, b: usize| hue_distance(means[a].hue(), means[b].hue());
    let occupied = || (0..BUCKETS).filter(|b| pop[*b] > 0);

    let biggest = first_max(occupied(), |b| share(*b))?;
    let accent = first_max(occupied().filter(|b| own_share(*b) >= MIN_ACCENT_SHARE), |b| {
        let c = means[*b].chroma();
        share(*b) * 70.0 + (c - 48.0) * if c < 48.0 { 0.1 } else { 0.3 }
    })
    .unwrap_or(biggest);
    let splash = accent_splash(art, means[biggest], ACCENT_SPLASH_FAR, ACCENT_SPLASH_RATIO);
    let mut wash = biggest;

    // The accent is the background's own colour: a second big colour, far enough away, takes it.
    let second = if apart(accent, wash) >= SECOND_FAR {
        None
    } else {
        let big = |b: usize| {
            let (s, c) = (share(b), means[b].chroma());
            s >= MIN_SECOND_SHARE && c >= SECOND_CHROMA || s >= VIVID_SECOND_SHARE && c >= VIVID_SECOND_CHROMA
        };
        let far = |b: usize| own_share(b) >= MIN_ACCENT_SHARE && big(b) && apart(b, wash) >= SECOND_FAR;
        first_max(occupied().filter(|b| far(*b)), |b| share(*b))
    };
    let mut chosen = second.unwrap_or(accent);
    if splash.is_none() {
        if apart(chosen, wash) >= SECOND_FAR {
            if share(chosen) >= share(wash) * FLIP_SIZE
                && excited(&edge_pop, chosen) >= excited(&edge_pop, wash) * FLIP_EDGE
            {
                std::mem::swap(&mut chosen, &mut wash);
            }
        } else {
            // One colour picked twice: a big far one may be the ground it sits on.
            let edge_ratio = |b: usize| excited(&edge_pop, b) / excited(&pop, b).max(1.0);
            let big = |b: usize| apart(b, wash) >= SECOND_FAR && share(b) >= share(wash) * RIVAL_SIZE;
            if let Some(rival) = first_max(occupied().filter(|b| big(*b)), |b| share(*b)) {
                let round_it = edge_ratio(wash) <= SUBJECT_EDGE && edge_ratio(rival) >= GROUND_EDGE;
                let muted = share(rival) >= share(wash) * MUTED_SIZE
                    && means[rival].chroma() < SECOND_CHROMA
                    && means[chosen].chroma() >= means[rival].chroma() * MUTED_RATIO;
                if round_it || muted {
                    wash = rival;
                }
            }
        }
    }

    let own = means[chosen];
    let vivid = HueMean::of(
        art.px.iter().filter(|p| p.c >= FOREGROUND_CHROMA && hue_distance(p.h, own.hue()) <= FOREGROUND_SPREAD),
    );
    let picked = if vivid.count() >= art.n() * MIN_FOREGROUND && vivid.chroma() >= own.chroma() * FOREGROUND_RATIO {
        vivid
    } else {
        own
    };
    // Still the background's own colour: a much more vivid splash nearer in hue will do, if it beats the accent too.
    let near = || {
        if hue_distance(picked.hue(), means[wash].hue()) >= NEAR_SPLASH_FAR {
            return None;
        }
        accent_splash(art, means[wash], NEAR_SPLASH_FAR, NEAR_SPLASH_RATIO)
            .filter(|s| s.chroma() >= picked.chroma() * NEAR_OVER_ACCENT)
    };
    let shown = splash.or_else(near).unwrap_or(picked);
    Some(ArtColours {
        accent_hue: shown.hue(),
        accent_chroma: shown.chroma(),
        wash_hue: means[wash].hue(),
        wash_chroma: means[wash].chroma(),
        wash_tone,
        splash: false,
    })
}

/// `first` with the art's other soft colour as its accent, when both its picks are the same muted one.
fn muted_pair(art: &Art, first: ArtColours) -> Option<ArtColours> {
    if hue_distance(first.wash_hue, first.accent_hue) >= PAIR_SAME || first.accent_chroma >= PAIR_MAX_CHROMA {
        return None;
    }
    let n = art.n();
    let mut pop = [0u32; BUCKETS];
    let mut means = [HueMean::default(); BUCKETS];
    for p in art.px.iter().filter(|p| p.c >= GREY_CHROMA && !is_skin(p)) {
        pop[bucket(p.h)] += 1;
        means[bucket(p.h)].add(p);
    }
    let share = |b: usize| excited(&pop, b) / n;
    let big = || (0..BUCKETS).filter(|b| f64::from(pop[*b]) >= n * MIN_ACCENT_SHARE);
    let other = first_max(
        big().filter(|b| {
            hue_distance(means[*b].hue(), first.wash_hue) >= PAIR_FAR
                && share(*b) >= MIN_PAIR_SHARE
                && means[*b].chroma() >= PAIR_CHROMA
        }),
        |b| share(*b) - means[*b].chroma() * PAIR_SOFTER,
    )?;

    let vivid = HueMean::of(
        art.px.iter().filter(|p| p.c >= PAIR_VIVID && hue_distance(p.h, means[other].hue()) <= PAIR_SPREAD),
    );
    let accent = if vivid.count() >= n * MIN_ACCENT_SHARE { vivid } else { means[other] };
    let biggest = big().map(share).fold(0.0, f64::max);
    let ground = first_max(
        big().filter(|b| {
            hue_distance(means[*b].hue(), first.wash_hue) <= PAIR_LEAN && share(*b) >= biggest * PAIR_LEAN_SIZE
        }),
        |b| hue_distance(means[*b].hue(), accent.hue()),
    )
    .map(|b| means[b]);
    Some(ArtColours {
        accent_hue: accent.hue(),
        accent_chroma: accent.chroma(),
        wash_hue: ground.map_or(first.wash_hue, |g| g.hue()),
        wash_chroma: ground.map_or(first.wash_chroma, |g| g.chroma()),
        ..first
    })
}

/// A small, single vivid colour more than `far` degrees from `wash`, on art that's otherwise consistently coloured.
fn accent_splash(art: &Art, wash: HueMean, far: f64, ratio: f64) -> Option<HueMean> {
    let wash_hue = wash.hue();
    let vivid = || art.px.iter().filter(|p| p.c >= ACCENT_SPLASH_CHROMA && hue_distance(p.h, wash_hue) > far);
    let total = vivid().count() as f64;
    if total < art.n() * MIN_ACCENT_SPLASH || total > art.n() * MAX_ACCENT_SPLASH {
        return None;
    }
    let centre = one_hue(vivid(), SPLASH_PURITY)?;
    let accent = HueMean::of(vivid().filter(|p| near(p, centre)));
    if accent.chroma() < wash.chroma() * ratio {
        return None;
    }
    let hue = accent.hue();
    let other = |p: &&Lch| p.c >= 15.0 && hue_distance(p.h, wash_hue) > 40.0 && hue_distance(p.h, hue) > SPLASH_SPREAD;
    (art.px.iter().filter(other).count() as f64 <= art.n() * MAX_ACCENT_OTHER).then_some(accent)
}

impl ArtColours {
    /// Muted art gives a muted accent, never neon. A splash keeps backgrounds near-grey, so the colour is only in the
    /// controls.
    pub fn seed(&self) -> Seed {
        let seed = Seed {
            neutral_hue: self.wash_hue,
            chroma: (self.accent_chroma * 1.3).clamp(32.0, 90.0),
            lowest_red: lowest_red_over(self.wash_tone),
            ..Seed::new(self.accent_hue)
        };
        if self.splash {
            Seed { neutral_chroma: self.wash_chroma.min(4.0), ..seed }
        } else {
            Seed { secondary_hue: self.wash_hue, ..seed }
        }
    }
}

/// Android's scheme for art: always dark.
pub fn art_scheme(art: &ArtColours) -> ArtScheme {
    let chroma = if art.splash { art.wash_chroma.min(6.0) } else { art.wash_chroma.clamp(8.0, 50.0) };
    ArtScheme { scheme: Scheme::dark(art.seed()), wash: Argb::lch(art.wash_tone, chroma, art.wash_hue) }
}

/// For black-and-white art, or none: greys with a near-white accent, so the page doesn't jump to the app's own colour.
pub fn monochrome_scheme() -> ArtScheme {
    let grey = |tone: f64| Argb::lch(tone, 0.0, 0.0);
    let scheme = Scheme::dark(GREYS);
    ArtScheme {
        scheme: Scheme { primary: grey(95.0), on_primary: grey(10.0), surface_tint: grey(95.0), ..scheme },
        wash: grey(26.0),
    }
}

pub(super) const GREYS: Seed = Seed {
    hue: 0.0,
    secondary_hue: 0.0,
    tertiary_hue: 60.0,
    neutral_hue: 0.0,
    chroma: 0.0,
    neutral_chroma: 0.0,
    lowest_red: 65,
};

#[cfg(test)]
mod tests {
    //! ArtPaletteTest.kt, test for test.
    use super::*;

    fn art(parts: &[(usize, u32)]) -> Vec<u32> {
        parts.iter().flat_map(|(n, argb)| std::iter::repeat_n(0xFF00_0000 | argb, *n)).collect()
    }

    /// A 112 px square: `inside` for a centred disc of `radius`, `outside` round it.
    fn disc(radius: i32, inside: u32, outside: u32) -> Vec<u32> {
        (0..112 * 112)
            .map(|i| {
                let (dx, dy) = (i % 112 - 56, i / 112 - 56);
                0xFF00_0000 | if dx * dx + dy * dy <= radius * radius { inside } else { outside }
            })
            .collect()
    }

    fn pick(pixels: &[u32]) -> Option<ArtColours> {
        extract(pixels, None, 112)
    }
    fn hue_of(rgb: u32) -> f64 {
        argb_to_lch(rgb).h
    }
    fn is(hue: f64, rgb: u32, within: f64) -> bool {
        hue_distance(hue, hue_of(rgb)) < within
    }
    fn chroma(c: Argb) -> f64 {
        c.to_lch().c
    }
    fn colours(
        accent_hue: f64,
        accent_chroma: f64,
        wash_hue: f64,
        wash_chroma: f64,
        wash_tone: f64,
        splash: bool,
    ) -> ArtColours {
        ArtColours { accent_hue, accent_chroma, wash_hue, wash_chroma, wash_tone, splash }
    }

    #[test]
    fn monochrome_art_keeps_app_theme() {
        assert_eq!(pick(&art(&[(500, 0x000000), (400, 0xFFFFFF), (100, 0x808080)])), None);
        // Specks of different colours aren't a deliberate splash.
        assert_eq!(pick(&art(&[(990, 0x202020), (5, 0xFF0000), (5, 0x2060FF)])), None);
        assert_eq!(pick(&[]), None);
    }

    #[test]
    fn dominant_hue_wins() {
        let c = pick(&art(&[(700, 0x1E4FA0), (280, 0x101010), (20, 0xFFD000)])).unwrap();
        assert!(is(c.wash_hue, 0x1E4FA0, 3.0));
        assert!(is(c.accent_hue, 0x1E4FA0, 3.0));
    }

    #[test]
    fn vivid_colour_beats_slightly_larger_muted_one() {
        // Background follows the larger muted area; the accent takes the vivid one.
        let c = pick(&art(&[(520, 0x5A4636), (480, 0xE8202A)])).unwrap();
        assert!(is(c.wash_hue, 0x5A4636, 3.0));
        assert!(is(c.accent_hue, 0xE8202A, 3.0));
    }

    #[test]
    fn one_vivid_colour_on_neutral_art_is_a_splash() {
        // Black and white, with an orange title.
        let c = pick(&art(&[(600, 0xF4F4F2), (370, 0x141414), (30, 0xF06A1E)])).unwrap();
        assert!(c.splash);
        assert!(is(c.accent_hue, 0xF06A1E, 3.0));
        assert!(c.wash_chroma < 3.0);
        // A big red umbrella over muted skin and dark hair.
        let hazy = pick(&art(&[(230, 0xD8202A), (300, 0x7A6A64), (470, 0x2A2C34)])).unwrap();
        assert!(hazy.splash);
        assert!(is(hazy.accent_hue, 0xD8202A, 3.0));
    }

    #[test]
    fn fine_colour_on_black_and_white_is_a_splash() {
        // A thin olive number on a black-and-white photo, 0.1% of the art.
        let line = art(&[(6000, 0x101010), (3990, 0xE0E0E0), (10, 0x9AA040)]);
        let c = pick(&line).unwrap();
        assert!(c.splash);
        assert!(is(c.accent_hue, 0x9AA040, 3.0));
        // Two fine colours aren't one deliberate one.
        assert_eq!(pick(&art(&[(6000, 0x101010), (3980, 0xE0E0E0), (10, 0x9AA040), (10, 0x3060FF)])), None);
        // Grey art with a little colour all over isn't black and white.
        assert_eq!(pick(&art(&[(9590, 0x101010), (400, 0x4A3A2A), (10, 0x9AA040)])), None);
        // The fine sample is what finds it: blurred to grey at 112 px, still olive at 224 px.
        let blurred = art(&[(6000, 0x101010), (4000, 0xE0E0E0)]);
        assert_eq!(pick(&blurred), None);
        assert!(extract(&blurred, Some(&line), 112).unwrap().splash);
    }

    #[test]
    fn not_splashes() {
        for parts in [
            // Two vivid colours.
            &[(900, 0x808080), (50, 0xE8202A), (50, 0x2050F0)][..],
            // Mostly vivid.
            &[(500, 0xF0C020), (500, 0xF4F4F2)],
            // Muted colour all over: the colour is the theme, not a splash.
            &[(700, 0x2A3A5A), (300, 0x101010), (3, 0x3060FF)],
            // Neutral with lots of a second, softer colour.
            &[(800, 0x808080), (50, 0xE8202A), (150, 0x4A6A9A)],
        ] {
            assert!(!pick(&art(parts)).unwrap().splash, "{parts:x?}");
        }
    }

    #[test]
    fn small_vivid_colour_on_one_colour_art_becomes_the_accent() {
        // Hazy blue sea and sky, a tiny red-orange name.
        let (blue, red) = (0x6F7FA0, 0xD0502A);
        let c = pick(&art(&[(700, blue), (296, 0x202428), (4, red)])).unwrap();
        assert!(!c.splash);
        assert!(is(c.wash_hue, blue, 3.0));
        assert!(is(c.accent_hue, red, 3.0));
        // Two different small colours aren't one deliberate splash.
        let two = pick(&art(&[(700, blue), (292, 0x202428), (4, red), (4, 0x30C040)])).unwrap();
        assert!(is(two.accent_hue, blue, 3.0));
        // Nor is a colour that's no more vivid than the art.
        let dull = pick(&art(&[(700, 0x3060D0), (296, 0x202428), (4, red)])).unwrap();
        assert!(is(dull.accent_hue, 0x3060D0, 3.0));
    }

    #[test]
    fn splash_scheme_is_neutral_with_colourful_controls() {
        let orange = argb_to_lch(0xF06A1E);
        let ArtScheme { scheme, wash } = art_scheme(&colours(orange.h, orange.c, 90.0, 2.0, 30.0, true));
        assert!(chroma(wash) < 7.0);
        assert!(chroma(scheme.background) < 5.0);
        assert!(hue_distance(scheme.primary.to_lch().h, orange.h) < 10.0);
        assert!(chroma(scheme.primary) > 50.0);
    }

    #[test]
    fn monochrome_scheme_is_grey_and_readable() {
        let ArtScheme { scheme: s, wash } = monochrome_scheme();
        for c in [s.primary, s.background, s.on_surface, s.on_surface_variant, s.secondary_container, wash] {
            assert!(chroma(c) < 1.0);
        }
        assert!(s.primary.contrast(s.background) >= 4.5);
        assert!(s.on_primary.contrast(s.primary) >= 4.5);
        assert!(s.on_background.contrast(wash) >= 4.5);
        // Shuffle and repeat on (primary) must look different from off (on_surface_variant).
        assert!(s.primary.contrast(s.on_surface_variant) >= 1.4);
    }

    #[test]
    fn dark_art_gives_darker_wash() {
        let dark = pick(&art(&[(1000, 0x101A40)])).unwrap();
        let light = pick(&art(&[(1000, 0x8FB0FF)])).unwrap();
        assert!(dark.wash_tone < light.wash_tone);
        // As dark as the art, down to the page's own background, which the wash fades into.
        assert!((6.0..20.0).contains(&dark.wash_tone) && (6.0..=32.0).contains(&light.wash_tone));
        let darkest = pick(&art(&[(950, 0x000000), (50, 0xFF9A1E)])).unwrap();
        assert!((darkest.wash_tone - 6.0).abs() < 0.01);
    }

    #[test]
    fn art_schemes_stay_readable() {
        for hue in (0..360).step_by(15).map(f64::from) {
            for c in [10.0, 30.0, 60.0, 120.0] {
                for tone in [6.0, 12.0, 20.0, 32.0] {
                    for splash in [false, true] {
                        let ArtScheme { scheme: s, wash } =
                            art_scheme(&colours(hue, c, (hue + 90.0) % 360.0, c, tone, splash));
                        let tag = format!("hue {hue} chroma {c} tone {tone} splash {splash}");
                        assert!(s.primary.contrast(s.background) >= 4.5, "{tag} primary on background");
                        assert!(s.on_primary.contrast(s.primary) >= 4.5, "{tag} on_primary on primary");
                        assert!(s.on_background.contrast(wash) >= 4.5, "{tag} text on wash");
                        assert!(s.primary.contrast(wash) >= 3.0, "{tag} icons in primary on wash");
                    }
                }
            }
        }
    }

    #[test]
    fn two_colour_art_uses_both() {
        // Big pink lettering and big yellow lettering on black.
        let (pink, yellow) = (0xF0148C, 0xFFC21A);
        let c = pick(&art(&[(420, pink), (220, yellow), (360, 0x050505)])).unwrap();
        assert!(is(c.wash_hue, pink, 5.0));
        assert!(is(c.accent_hue, yellow, 5.0));
        // A tiny second colour isn't enough: the accent stays the background's own.
        let one = pick(&art(&[(620, pink), (30, yellow), (350, 0x050505)])).unwrap();
        assert!(!is(one.accent_hue, yellow, 30.0));
    }

    #[test]
    fn ground_round_the_subject_is_the_background() {
        // A red heart a little bigger than the muted blue sky round it.
        let c = pick(&disc(46, 0xC8201E, 0x35507A)).unwrap();
        assert!(is(c.wash_hue, 0x35507A, 20.0));
        assert!(is(c.accent_hue, 0xC8201E, 20.0));
        // Two vivid colours picked: the one round the border swaps to the background.
        let two = pick(&disc(46, 0xFF8A1E, 0x2EA84A)).unwrap();
        assert!(is(two.wash_hue, 0x2EA84A, 20.0));
        assert!(is(two.accent_hue, 0xFF8A1E, 20.0));
    }

    #[test]
    fn big_muted_colour_is_the_background() {
        // Vivid red, nearly as much dull dark green, black.
        let c = pick(&art(&[(450, 0xB4281E), (400, 0x2E4A3A), (150, 0x050505)])).unwrap();
        assert!(is(c.wash_hue, 0x2E4A3A, 20.0));
        assert!(is(c.accent_hue, 0xB4281E, 20.0));
    }

    #[test]
    fn vivid_title_near_in_hue_is_the_accent() {
        // A sandy sky and a small, much more vivid red title.
        let c = pick(&art(&[(900, 0x9A8460), (30, 0xE0281E), (70, 0x101010)])).unwrap();
        assert!(is(c.wash_hue, 0x9A8460, 15.0));
        assert!(is(c.accent_hue, 0xE0281E, 15.0));
    }

    #[test]
    fn faces_dont_take_both_colours() {
        // Faces on white, with pink and blue banners and shirts.
        let (skin, pink, blue) = (0xE0B08C, 0xC8508A, 0x5070C0);
        let c = pick(&art(&[(300, skin), (90, pink), (80, blue), (530, 0xF4F4F4)])).unwrap();
        let hues = [c.wash_hue, c.accent_hue];
        assert!(hues.iter().any(|h| is(*h, pink, 20.0)) && hues.iter().any(|h| is(*h, blue, 20.0)));
        // Sepia faces with nothing else: still skin.
        let sepia = pick(&art(&[(500, skin), (100, 0xC8A060), (400, 0xF4F4F4)])).unwrap();
        assert!(is(sepia.wash_hue, skin, 30.0));
    }

    #[test]
    fn small_vivid_second_colour_is_the_accent() {
        // Orange bubbles, 7% of a blue cover.
        let c = pick(&art(&[(930, 0x4A86C8), (70, 0xFF6A10)])).unwrap();
        assert!(is(c.wash_hue, 0x4A86C8, 20.0));
        assert!(is(c.accent_hue, 0xFF6A10, 20.0));
    }

    #[test]
    fn vivid_foreground_is_the_accent() {
        // Fire on dark, dull water of the same orange family.
        let water = 0x3A2E1C;
        let c = pick(&art(&[(850, water), (80, 0xFF9A1E), (70, 0x0A0A0A)])).unwrap();
        let dull = pick(&art(&[(850, water), (150, 0x0A0A0A)])).unwrap();
        assert!(c.accent_chroma > dull.accent_chroma * 1.5);
        assert!(c.wash_chroma < c.accent_chroma);
    }

    #[test]
    fn two_muted_colours_use_both() {
        // Pale pink blossom on an olive-to-green sky, with skin tones and grey cloud.
        let (pink, olive, green, skin, cloud) = (0xB5787C, 0x5C5A2E, 0x3E5A32, 0xC09A80, 0x6A6866);
        let c = pick(&art(&[(110, pink), (260, olive), (230, green), (150, skin), (250, cloud)])).unwrap();
        assert!(is(c.accent_hue, pink, 5.0));
        assert!(is(c.wash_hue, green, 5.0));
        // Of two other colours about as big, the softer one, even if it's a shade smaller.
        let (red, violet) = (0xA8383A, 0x4E4A80);
        let flags = pick(&art(&[(83, red), (82, violet), (180, green), (655, 0xD8D8D8)])).unwrap();
        assert!(is(flags.accent_hue, violet, 5.0));
        // Too little pink, or a vivid cover: as before.
        let less = pick(&art(&[(40, pink), (260, olive), (230, green), (470, cloud)])).unwrap();
        assert!(!is(less.accent_hue, pink, 60.0));
        let vivid = pick(&art(&[(110, pink), (640, 0x1E8A2E), (250, cloud)])).unwrap();
        assert!(!is(vivid.accent_hue, pink, 60.0));
    }

    #[test]
    fn red_art_gets_red_not_salmon() {
        // Red peaks near tone 53. Over a dark wash it may go that deep; over the lightest it stays at 65.
        let tone = |hue, wash_tone, splash| {
            art_scheme(&colours(hue, 80.0, hue, 40.0, wash_tone, splash)).scheme.primary.to_lch().l
        };
        assert!(tone(40.0, 20.0, false) < 60.0);
        assert!(tone(40.0, 20.0, true) < 60.0);
        assert!(tone(40.0, 32.0, false) >= 62.0);
        // Other hues are as before.
        assert!((tone(250.0, 20.0, false) - tone(250.0, 32.0, false)).abs() < 1.0);
    }

    #[test]
    fn muted_art_gets_muted_accent() {
        let accent = |c| chroma(art_scheme(&colours(60.0, c, 60.0, c, 26.0, false)).scheme.primary);
        assert!(accent(15.0) < accent(80.0));
    }
}
