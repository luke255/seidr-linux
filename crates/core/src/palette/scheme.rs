//! Every colour a page needs, made from a hue. [`Scheme::dark`] is Android's `vividDarkScheme`; [`Scheme::light`] and
//! [`Scheme::high_contrast`] are Linux's own, since Android has neither.

use super::colour::{Argb, LIGHT_FLOOR, TonalPalette, first_max, max_chroma, vivid_tone};

macro_rules! scheme {
    ($($role:ident),* $(,)?) => {
        /// Material's colour roles, by the names Android uses.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct Scheme { $(pub $role: Argb),* }

        impl Scheme {
            /// Each role with its name, in the order of `vectors/palette`.
            pub fn roles(&self) -> Vec<(&'static str, Argb)> {
                vec![$((stringify!($role), self.$role)),*]
            }

            /// This with every role taken `t` of the way to `to`'s.
            pub fn lerp(&self, to: &Self, t: f32) -> Self {
                if t >= 1.0 || self == to {
                    return *to;
                }
                Self { $($role: self.$role.lerp(to.$role, t)),* }
            }
        }
    };
}

scheme! {
    primary, on_primary, primary_container, on_primary_container, inverse_primary,
    secondary, on_secondary, secondary_container, on_secondary_container,
    tertiary, on_tertiary, tertiary_container, on_tertiary_container,
    background, on_background, surface, on_surface, surface_variant, on_surface_variant, surface_tint,
    inverse_surface, inverse_on_surface, error, on_error, error_container, on_error_container,
    outline, outline_variant, scrim, surface_bright, surface_dim,
    surface_container_lowest, surface_container_low, surface_container, surface_container_high, surface_container_highest,
}

/// What a scheme is made from. A lower `chroma` gives a muted accent, a lower `neutral_chroma` greyer backgrounds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seed {
    pub hue: f64,
    pub secondary_hue: f64,
    pub tertiary_hue: f64,
    pub neutral_hue: f64,
    pub chroma: f64,
    pub neutral_chroma: f64,
    /// How deep a red primary may go in the dark (see [`vivid_tone`]).
    pub lowest_red: i32,
}

impl Seed {
    pub fn new(hue: f64) -> Self {
        Self {
            hue,
            secondary_hue: hue,
            tertiary_hue: hue + 60.0,
            neutral_hue: hue,
            chroma: 90.0,
            neutral_chroma: 10.0,
            lowest_red: LIGHT_FLOOR,
        }
    }

    /// The accent at any tone. Yellow dark enough to read on a pale page is olive, so in the light it leans up to 12
    /// degrees towards orange and becomes ochre.
    pub fn accent(&self, dark: bool) -> TonalPalette {
        let from_yellow = (((self.hue - 98.0) % 360.0 + 540.0) % 360.0 - 180.0) / 14.0;
        let lean = if dark { 0.0 } else { 12.0 * (-from_yellow * from_yellow).exp() };
        TonalPalette::new(self.hue - lean, self.chroma)
    }
}

/// The page in the light.
const LIGHT_PAGE: i32 = 98;
/// The most chroma a big pale area has.
pub const PASTEL: f64 = 28.0;

impl Scheme {
    /// The primary is high in chroma, at the tone where its hue is most vivid; backgrounds carry a tint of the neutral
    /// hue.
    pub fn dark(s: Seed) -> Self {
        let p = TonalPalette::new(s.hue, s.chroma);
        let t = TonalPalette::new(s.tertiary_hue, s.chroma);
        // Containers stay off the gamut edge, where CIELAB hues drift (violet goes blue).
        let pc = TonalPalette::new(s.hue, s.chroma.min(60.0));
        let tc = TonalPalette::new(s.tertiary_hue, s.chroma.min(60.0));
        let sec = TonalPalette::new(s.secondary_hue, s.chroma.min(40.0));
        let n = TonalPalette::new(s.neutral_hue, s.neutral_chroma);
        let nv = TonalPalette::new(s.neutral_hue, s.neutral_chroma * 1.8);
        let pt = vivid_tone(s.hue, s.lowest_red);
        Self {
            primary: p.tone(pt),
            on_primary: p.tone(10),
            primary_container: pc.tone(30),
            on_primary_container: pc.tone(90),
            inverse_primary: p.tone(40),
            secondary: sec.tone(80),
            on_secondary: sec.tone(20),
            secondary_container: sec.tone(30),
            on_secondary_container: sec.tone(90),
            tertiary: t.tone(vivid_tone(s.tertiary_hue, LIGHT_FLOOR)),
            on_tertiary: t.tone(10),
            tertiary_container: tc.tone(30),
            on_tertiary_container: tc.tone(90),
            background: n.tone(6),
            on_background: n.tone(92),
            surface: n.tone(6),
            on_surface: n.tone(92),
            surface_variant: nv.tone(30),
            on_surface_variant: nv.tone(78),
            surface_tint: p.tone(pt),
            inverse_surface: n.tone(90),
            inverse_on_surface: n.tone(20),
            // Material's own reds, which Android leaves alone.
            error: Argb(0xFFF2_B8B5),
            on_error: Argb(0xFF60_1410),
            error_container: Argb(0xFF8C_1D18),
            on_error_container: Argb(0xFFF9_DEDC),
            outline: nv.tone(60),
            outline_variant: nv.tone(30),
            scrim: Argb::BLACK,
            surface_bright: n.tone(24),
            surface_dim: n.tone(6),
            surface_container_lowest: n.tone(4),
            surface_container_low: n.tone(10),
            surface_container: n.tone(12),
            surface_container_high: n.tone(17),
            surface_container_highest: n.tone(22),
        }
    }

    /// The same idea on a pale page. `wash` is the darkest thing the accent will sit on: a filled button has 3:1 against
    /// it, whatever the hue.
    pub fn light(s: Seed, wash: Argb) -> Self {
        let p = s.accent(false);
        let t = TonalPalette::new(s.tertiary_hue, s.chroma);
        // Pale reds can't hold more than about this, and a pale teal with more is neon.
        let pc = TonalPalette::new(s.hue, s.chroma.min(PASTEL));
        let tc = TonalPalette::new(s.tertiary_hue, s.chroma.min(PASTEL));
        let sec = TonalPalette::new(s.secondary_hue, s.chroma.min(PASTEL));
        let n = TonalPalette::new(s.neutral_hue, s.neutral_chroma * 0.6);
        let nv = TonalPalette::new(s.neutral_hue, s.neutral_chroma * 1.8);
        let page = n.tone(LIGHT_PAGE);
        let (primary, on_primary) = filled(p, &[wash, page]);
        let (tertiary, on_tertiary) = filled(t, &[wash, page]);
        Self {
            primary,
            on_primary,
            primary_container: pc.tone(90),
            on_primary_container: pc.tone(20),
            inverse_primary: p.tone(80),
            secondary: sec.tone(40),
            on_secondary: Argb::WHITE,
            secondary_container: sec.tone(88),
            on_secondary_container: sec.tone(20),
            tertiary,
            on_tertiary,
            tertiary_container: tc.tone(90),
            on_tertiary_container: tc.tone(20),
            background: page,
            on_background: n.tone(10),
            surface: page,
            on_surface: n.tone(10),
            surface_variant: nv.tone(88),
            on_surface_variant: readable(nv, 36, &[wash, page, n.tone(88)], 4.5),
            surface_tint: primary,
            inverse_surface: n.tone(20),
            inverse_on_surface: n.tone(95),
            error: Argb(0xFFB3_261E),
            on_error: Argb::WHITE,
            error_container: Argb(0xFFF9_DEDC),
            on_error_container: Argb(0xFF41_0E0B),
            outline: readable(nv, 50, &[wash, page], 3.0),
            outline_variant: nv.tone(80),
            scrim: Argb::BLACK,
            surface_bright: n.tone(99),
            surface_dim: n.tone(88),
            surface_container_lowest: Argb::WHITE,
            surface_container_low: n.tone(96),
            surface_container: n.tone(94),
            surface_container_high: n.tone(92),
            surface_container_highest: n.tone(88),
        }
    }

    /// For people who asked the system for more contrast: plain grounds, black or white text, a stronger accent.
    pub fn high_contrast(mut self, s: Seed, dark: bool) -> Self {
        let p = s.accent(dark);
        let nv = TonalPalette::new(s.neutral_hue, s.neutral_chroma * 0.5);
        let (ground, text, dim, line, raised) = if dark {
            (Argb::BLACK, Argb::WHITE, 90, 75, [6, 9, 13, 17])
        } else {
            (Argb::WHITE, Argb::BLACK, 20, 40, [98, 97, 95, 92])
        };
        let raised = raised.map(|t| nv.tone(t));
        self.primary = readable(p, self.primary.to_lch().l.round() as i32, &[ground, raised[3]], 7.0);
        self.surface_tint = self.primary;
        self.on_primary = if dark { Argb::BLACK } else { Argb::WHITE };
        (self.background, self.surface, self.surface_dim, self.surface_container_lowest) =
            (ground, ground, ground, ground);
        (self.on_background, self.on_surface) = (text, text);
        (self.on_surface_variant, self.outline, self.outline_variant) = (nv.tone(dim), nv.tone(line), nv.tone(line));
        [
            self.surface_container_low,
            self.surface_container,
            self.surface_container_high,
            self.surface_container_highest,
        ] = raised;
        self
    }
}

/// `palette` at `tone`, or as far from it (away from the grounds) as it takes to have `ratio` against all of `grounds`.
pub fn readable(palette: TonalPalette, tone: i32, grounds: &[Argb], ratio: f64) -> Argb {
    // 0.18 is where black and white read equally well.
    let dark = grounds.iter().map(|g| g.luminance()).sum::<f64>() < 0.18 * grounds.len() as f64;
    let mut t = tone;
    while (1..100).contains(&t) {
        let c = palette.tone(t);
        if grounds.iter().all(|g| c.contrast(*g) >= ratio) {
            return c;
        }
        t += if dark { 1 } else { -1 };
    }
    if dark { Argb::WHITE } else { Argb::BLACK }
}

/// A filled button and its text in the light: the hue at its most vivid between tones 40 and 59, no paler than 3:1 on
/// `grounds` allows. White text, unless the hue is a good deal more vivid up where only dark text can be read (between tones
/// 50 and 54 neither can, so there's nothing there).
fn filled(p: TonalPalette, grounds: &[Argb]) -> (Argb, Argb) {
    let ink = p.tone(10);
    let fits = |t: i32, text: Argb| {
        let c = p.tone(t);
        text.contrast(c) >= 4.5 && grounds.iter().all(|g| g.contrast(c) >= 3.0)
    };
    let white = (40..=59).rev().filter(|t| fits(*t, Argb::WHITE)).map(|t| (t, Argb::WHITE));
    let dark = (40..=59).filter(|t| fits(*t, ink)).map(|t| (t, ink));
    let vivid = |t: i32| max_chroma(f64::from(t), p.hue).min(p.chroma);
    let (tone, text) =
        first_max(white.chain(dark), |(t, text)| if *text == ink { vivid(*t) / 1.15 } else { vivid(*t) })
            .unwrap_or((40, Argb::WHITE));
    (p.tone(tone), text)
}
