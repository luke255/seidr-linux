//! A whole page's colours in light, dark or high contrast. The dark ones are Android's; everything here that Android
//! doesn't have (accented and dim text, cards on a wash) is worked out so it can always be read.

use super::art::{ArtColours, GREYS, art_scheme, monochrome_scheme};
use super::colour::{Argb, TonalPalette};
use super::scheme::{PASTEL, Scheme, Seed, readable};
use crate::wrapped::year::{self, CREAM};

/// How the desktop wants apps to look.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Mode {
    pub dark: bool,
    pub high_contrast: bool,
}

impl Mode {
    pub const DARK: Self = Self { dark: true, high_contrast: false };
    pub const LIGHT: Self = Self { dark: false, high_contrast: false };
    pub const ALL: [Self; 4] =
        [Self::DARK, Self::LIGHT, Self { dark: true, high_contrast: true }, Self { dark: false, high_contrast: true }];
}

/// What a page has behind it, over its background colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wash {
    /// Neutral, and high contrast.
    None,
    /// The theme's: this at [`TOP_WASH`] fading down from the top.
    Top(Argb),
    /// A cover's: from this at the top to the background at the foot of the page.
    Page(Argb),
}

/// How strong the theme's wash is at the very top of a page.
pub const TOP_WASH: f64 = 0.8;

/// Android dims text by colour, libadwaita by opacity; this is what its colour comes to. Dark words on a pale page stand
/// out more, so there they can be dimmed further.
const DIM: f64 = 0.75;
const DIM_LIGHT: f64 = 0.65;

/// What an app's or a page's colours are made of. Keep this and call [`Look::theme`] or [`Look::art`] again when the
/// desktop goes from light to dark.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub scheme: Scheme,
    pub wash: Wash,
    pub mode: Mode,
    /// For words in the accent colour. The primary, unless that couldn't be read somewhere on the page.
    pub accent_text: Argb,
    /// The opacity of dim text.
    pub dim: f64,
}

impl Look {
    /// One of the app's own.
    pub fn theme(seed: Seed, mode: Mode) -> Self {
        let scheme = if mode.dark {
            Scheme::dark(seed)
        } else {
            let container = TonalPalette::new(seed.hue, seed.chroma.min(PASTEL)).tone(90);
            Scheme::light(seed, container)
        };
        Self::new(scheme, Wash::Top(scheme.primary_container), seed, mode)
    }

    /// Near-black (or near-white) with quiet accents of `hue`, and no wash.
    pub fn neutral(hue: f64, mode: Mode) -> Self {
        let seed = Seed { chroma: 36.0, neutral_chroma: 4.0, ..Seed::new(hue) };
        let mut scheme;
        if mode.dark {
            let p = TonalPalette::new(hue, 36.0);
            let page = Argb(0xFF12_1212);
            scheme = Scheme::dark(seed);
            (scheme.primary, scheme.surface_tint, scheme.on_primary) = (p.tone(80), p.tone(80), p.tone(20));
            (scheme.background, scheme.surface, scheme.surface_dim) = (page, page, page);
            // Tone 6 is darker than the page here, so what stands out from it starts higher.
            let n = |t| TonalPalette::new(hue, 4.0).tone(t);
            (scheme.surface_container_low, scheme.surface_container) = (n(10), n(13));
        } else {
            let page = Argb(0xFFFA_FAFA);
            scheme = Scheme::light(seed, page);
            (scheme.background, scheme.surface) = (page, page);
        }
        Self::new(scheme, Wash::None, seed, mode)
    }

    /// A page coloured by its cover; None is black-and-white art, or no art at all where a page is always coloured by it.
    pub fn art(art: Option<&ArtColours>, mode: Mode) -> Self {
        let seed = art.map_or(GREYS, ArtColours::seed);
        if mode.dark {
            let made = art.map_or_else(monochrome_scheme, art_scheme);
            return Self::new(made.scheme, Wash::Page(made.wash), seed, mode);
        }
        let wash = light_wash(art);
        let mut scheme = Scheme::light(seed, wash);
        if art.is_none() {
            // Near black, as the dark one is near white.
            (scheme.primary, scheme.surface_tint) = (Argb::lch(15.0, 0.0, 0.0), Argb::lch(15.0, 0.0, 0.0));
            scheme.on_primary = Argb::WHITE;
        }
        Self::new(scheme, Wash::Page(wash), seed, mode)
    }

    /// The page of a year's Wrapped!: that year's own, and dark whatever the desktop's like.
    pub fn wrapped(year: &year::Look, high_contrast: bool) -> Self {
        let hue = year.ground_hue;
        let seed =
            Seed { secondary_hue: hue, neutral_hue: hue, neutral_chroma: 24.0, ..Seed::new(year.accent_hue()) };
        // The usual dark ones sit on a darker page than this, so whatever lies on it goes up a little.
        let tone = |l| Argb::lch(l, 34.0, hue);
        let mut scheme = Scheme {
            primary: year.loud(),
            on_primary: year.ink,
            surface_tint: year.loud(),
            secondary_container: tone(42.0),
            background: year.ground,
            surface: year.ground,
            on_background: CREAM,
            on_surface: CREAM,
            on_surface_variant: Argb::lch(84.0, 18.0, hue),
            surface_container_lowest: tone(18.0),
            surface_container_low: tone(22.0),
            surface_container: tone(28.0),
            surface_container_high: tone(32.0),
            surface_container_highest: tone(36.0),
            surface_bright: tone(38.0),
            surface_variant: tone(40.0),
            outline_variant: tone(44.0),
            ..Scheme::dark(seed)
        };
        if high_contrast {
            scheme.on_surface_variant = CREAM;
        }
        Self::new(scheme, Wash::Page(year.ground), seed, Mode::DARK)
    }

    fn new(scheme: Scheme, wash: Wash, seed: Seed, mode: Mode) -> Self {
        let mut look = Self { scheme, wash, mode, accent_text: scheme.primary, dim: 1.0 };
        if mode.high_contrast {
            look.scheme = scheme.high_contrast(seed, mode.dark);
            look.wash = Wash::None;
        }
        let grounds = look.grounds();
        let accent = seed.accent(mode.dark);
        let primary = look.scheme.primary;
        let ratio = if mode.high_contrast { 7.0 } else { 4.5 };
        look.accent_text = if grounds.iter().all(|g| primary.contrast(*g) >= ratio) {
            primary
        } else {
            readable(accent, primary.to_lch().l.round() as i32, &grounds, ratio)
        };
        let reads = |dim: f64| grounds.iter().all(|g| look.scheme.on_surface.over(dim, *g).contrast(*g) >= ratio);
        let faintest = if mode.dark { DIM } else { DIM_LIGHT };
        look.dim = (0..=35).map(|i| faintest + f64::from(i) / 100.0).find(|d| reads(*d)).unwrap_or(1.0);
        look
    }

    /// What's under a page at its strongest: its wash over its background.
    pub fn top(&self) -> Argb {
        match self.wash {
            Wash::None => self.scheme.background,
            Wash::Top(c) => c.over(TOP_WASH, self.scheme.background),
            Wash::Page(c) => c,
        }
    }

    /// The colour of cards and boxed lists, and its opacity: see-through, so they belong to whatever page they're on.
    pub fn card(&self) -> (Argb, f64) {
        match self.mode {
            Mode { high_contrast: true, .. } => (self.scheme.surface_container, 1.0),
            Mode { dark: true, .. } => (self.scheme.on_surface, 0.08),
            _ => (Argb::WHITE, 0.6),
        }
    }

    /// Every plain colour words may be on.
    pub fn grounds(&self) -> Vec<Argb> {
        let s = &self.scheme;
        let (card, opacity) = self.card();
        let (page, top) = (s.background, self.top());
        vec![
            page,
            top,
            card.over(opacity, page),
            card.over(opacity, top),
            s.surface_container_lowest,
            s.surface_container_low,
            s.surface_container,
            s.surface_container_high,
        ]
    }

    /// This taken `t` of the way to `to`, for a fade. The wash isn't: that's drawn, not styled.
    pub fn lerp(&self, to: &Self, t: f32) -> Self {
        if t >= 1.0 || self == to {
            return *to;
        }
        Self {
            scheme: self.scheme.lerp(&to.scheme, t),
            accent_text: self.accent_text.lerp(to.accent_text, t),
            dim: self.dim.max(to.dim),
            ..*to
        }
    }
}

/// A pale version of the cover's background: the paler the art, the paler the page. Dark art still gives tone 84: any
/// deeper and greys look dirty, and there's no room left for a vivid button.
fn light_wash(art: Option<&ArtColours>) -> Argb {
    let Some(art) = art else { return Argb::lch(88.0, 0.0, 0.0) };
    // The dark tone is 45% of the average lightness; 6 to 32 becomes 84 to 91.
    let tone = 84.0 + (art.wash_tone - 6.0) / 26.0 * 7.0;
    let chroma = if art.splash { art.wash_chroma.min(4.0) } else { (art.wash_chroma * 0.7).clamp(7.0, 24.0) };
    Argb::lch(tone, chroma, art.wash_hue)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::choice::{ACCENTS, Choice, look_for};

    /// What a look must pass, and its lowest contrast for each pair.
    fn check(look: &Look, tag: &str, worst: &mut [f64; 6]) {
        let s = &look.scheme;
        let mut is = |i: usize, what: &str, a: Argb, b: Argb, least: f64| {
            let c = a.contrast(b);
            worst[i] = worst[i].min(c);
            assert!(c >= least, "{tag} {:?}: {what} {a:?} on {b:?} is {c:.2}, not {least}", look.mode);
        };
        for g in look.grounds() {
            is(0, "text", s.on_surface, g, 4.5);
            is(1, "dim text", s.on_surface.over(look.dim, g), g, 4.5);
            is(2, "accented text", look.accent_text, g, 4.5);
        }
        // Android's reds go as deep as 2.94 against the very top row of their own wash. The dark colours stay Android's.
        let least = if look.mode == Mode::DARK { 2.9 } else { 3.0 };
        for g in [s.background, look.top()] {
            is(3, "a filled button", s.primary, g, least);
        }
        is(4, "text on a filled button", s.on_primary, s.primary, 4.5);
        for (what, on, c) in [
            ("primary container", s.on_primary_container, s.primary_container),
            ("secondary container", s.on_secondary_container, s.secondary_container),
            ("secondary", s.on_secondary, s.secondary),
            ("tertiary", s.on_tertiary, s.tertiary),
            ("tertiary container", s.on_tertiary_container, s.tertiary_container),
            ("subtitles", s.on_surface_variant, s.background),
            ("error", s.on_error, s.error),
            ("error container", s.on_error_container, s.error_container),
        ] {
            is(5, what, on, c, 4.5);
        }
    }

    fn each(looks: impl Fn(Mode) -> Vec<(String, Look)>) {
        for mode in Mode::ALL {
            let mut worst = [21.0; 6];
            for (tag, look) in looks(mode) {
                check(&look, &tag, &mut worst);
            }
            println!(
                "{mode:?}: text {:.2}, dim {:.2}, accented {:.2}, button {:.2}, on button {:.2}, other pairs {:.2}",
                worst[0], worst[1], worst[2], worst[3], worst[4], worst[5]
            );
        }
    }

    #[test]
    fn every_choice_can_be_read() {
        each(|mode| {
            let accents = ACCENTS.map(|(name, a)| (name, Some(a)));
            let of = |c: Choice| {
                [("no accent", None)]
                    .into_iter()
                    .chain(accents)
                    .map(move |(name, a)| (format!("{} {name}", c.key()), look_for(c, a, mode)))
            };
            Choice::ALL.into_iter().flat_map(of).collect()
        });
    }

    #[test]
    fn every_kind_of_art_can_be_read() {
        each(|mode| {
            let mut looks = vec![("grey".to_owned(), Look::art(None, mode))];
            for accent_hue in (0..360).step_by(15).map(f64::from) {
                for turn in [0.0, 60.0, 180.0] {
                    for chroma in [2.0, 15.0, 45.0, 100.0] {
                        for wash_tone in [6.0, 14.0, 23.0, 32.0] {
                            for splash in [false, true] {
                                let art = ArtColours {
                                    accent_hue,
                                    accent_chroma: chroma,
                                    wash_hue: (accent_hue + turn) % 360.0,
                                    wash_chroma: chroma,
                                    wash_tone,
                                    splash,
                                };
                                looks.push((format!("{art:?}"), Look::art(Some(&art), mode)));
                            }
                        }
                    }
                }
            }
            looks
        });
    }

    #[test]
    fn high_contrast_is_plain_and_strong() {
        for mode in Mode::ALL.into_iter().filter(|m| m.high_contrast) {
            for c in Choice::ALL {
                let look = look_for(c, None, mode);
                assert_eq!(look.wash, Wash::None);
                assert!(look.scheme.on_surface.contrast(look.scheme.background) > 20.0);
                assert!(look.scheme.primary.contrast(look.scheme.background) >= 7.0, "{}", c.key());
            }
        }
    }

    #[test]
    fn neutral_is_near_black_with_no_wash() {
        let look = look_for(Choice::Neutral, None, Mode::DARK);
        assert_eq!((look.scheme.background, look.wash), (Argb(0xFF12_1212), Wash::None));
        assert!(look.scheme.primary.to_lch().c < 40.0);
    }

    #[test]
    fn light_art_keeps_its_hues() {
        for hue in (0..360).step_by(30).map(f64::from) {
            let art = ArtColours {
                accent_hue: hue,
                accent_chroma: 70.0,
                wash_hue: (hue + 120.0) % 360.0,
                wash_chroma: 30.0,
                wash_tone: 15.0,
                splash: false,
            };
            let look = Look::art(Some(&art), Mode::LIGHT);
            let off = |a: f64, b: f64| ((a - b + 540.0) % 360.0 - 180.0).abs();
            assert!(off(look.scheme.primary.to_lch().h, hue) < 12.0);
            assert!(off(look.top().to_lch().h, art.wash_hue) < 12.0);
            assert!(look.top().to_lch().c > 8.0);
        }
    }
}
