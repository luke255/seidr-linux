//! Colour maths from Android's `Palette.kt`, in the same order and precision (f64): CIELAB LCh with a D65 white, and
//! chroma lowered until a colour fits in sRGB.

/// An sRGB colour, `0xAARRGGBB` as Android has it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Argb(pub u32);

impl Argb {
    pub const BLACK: Self = Self(0xFF00_0000);
    pub const WHITE: Self = Self(0xFFFF_FFFF);

    /// The opaque colour of `tone` (L\*), `chroma` and `hue`, with as much of the chroma as sRGB can hold.
    pub fn lch(tone: f64, chroma: f64, hue: f64) -> Self {
        Self(lch_to_argb(tone, chroma, hue))
    }

    pub fn to_lch(self) -> Lch {
        argb_to_lch(self.0)
    }

    /// Alpha, red, green, blue.
    pub fn channels(self) -> [u8; 4] {
        self.0.to_be_bytes()
    }

    /// Relative luminance, as WCAG has it.
    pub fn luminance(self) -> f64 {
        let [_, r, g, b] = self.channels();
        0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
    }

    /// WCAG contrast, 1 to 21, whichever is on top. Text needs 4.5, controls 3.
    pub fn contrast(self, other: Self) -> f64 {
        let (a, b) = (self.luminance(), other.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// This at `opacity` over the opaque `under`, blended in sRGB as GTK does.
    pub fn over(self, opacity: f64, under: Self) -> Self {
        let (a, b) = (self.channels(), under.channels());
        let mix = |i: usize| (f64::from(a[i]) * opacity + f64::from(b[i]) * (1.0 - opacity)).round() as u8;
        Self(u32::from_be_bytes([0xFF, mix(1), mix(2), mix(3)]))
    }

    /// `t` of the way to `other`, through Oklab as Compose's `lerp` goes (so two bright colours don't meet in mud).
    pub fn lerp(self, other: Self, t: f32) -> Self {
        // Compose keeps everything but sRGB in half floats; the rounding shows in the last bit.
        let (a, b) = (oklab(self).map(half), oklab(other).map(half));
        from_oklab([0, 1, 2, 3].map(|i| half((1.0 - t) * a[i] + t * b[i])))
    }
}

impl std::fmt::Debug for Argb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{:08x}", self.0)
    }
}

/// L\* 0 to 100, chroma, and hue in degrees from 0 to 360.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lch {
    pub l: f64,
    pub c: f64,
    pub h: f64,
}

/// One hue and chroma at any tone. Material proper uses HCT; LCh is close enough for picking accents.
#[derive(Clone, Copy, Debug)]
pub struct TonalPalette {
    pub hue: f64,
    pub chroma: f64,
}

impl TonalPalette {
    pub fn new(hue: f64, chroma: f64) -> Self {
        Self { hue, chroma }
    }

    pub fn tone(self, tone: i32) -> Argb {
        Argb::lch(f64::from(tone), self.chroma, self.hue)
    }
}

const MAX_CHROMA: f64 = 150.0;
/// The lowest primary tone for most hues: readable on tone-6 backgrounds, and tone-10 content on it.
pub const LIGHT_FLOOR: i32 = 65;
/// The deepest a red may ever go: still about 4.6:1 on tone 6, both ways.
pub const RED_FLOOR: i32 = 55;

/// The tone in 65..=85 where `hue` holds the most chroma. Reds may go down to `lowest_red`: red peaks near tone 53,
/// and held at 65 it's salmon, not red.
pub fn vivid_tone(hue: f64, lowest_red: i32) -> i32 {
    let red = (25.0..=50.0).contains(&(((hue % 360.0) + 360.0) % 360.0));
    let lowest = if red { lowest_red.clamp(RED_FLOOR, LIGHT_FLOOR) } else { LIGHT_FLOOR };
    most_vivid(hue, lowest..=85)
}

/// The tone among `tones` where `hue` holds the most chroma; the first of equals.
pub fn most_vivid(hue: f64, tones: impl IntoIterator<Item = i32>) -> i32 {
    first_max(tones, |t| max_chroma(f64::from(*t), hue)).unwrap_or(LIGHT_FLOOR)
}

/// How deep a red primary may go over a background of tone `under`: at least 3:1 against it, and never below
/// [`RED_FLOOR`].
pub fn lowest_red_over(under: f64) -> i32 {
    (RED_FLOOR..=LIGHT_FLOOR).find(|t| tone_contrast(f64::from(*t), under) >= 3.0).unwrap_or(LIGHT_FLOOR)
}

/// WCAG contrast between the greys of two tones.
pub fn tone_contrast(a: f64, b: f64) -> f64 {
    let y = |l: f64| lab_inv((l + 16.0) / 116.0);
    let (hi, lo) = if a > b { (y(a), y(b)) } else { (y(b), y(a)) };
    (hi + 0.05) / (lo + 0.05)
}

pub fn max_chroma(l: f64, hue: f64) -> f64 {
    let (mut lo, mut hi) = (0.0, MAX_CHROMA);
    for _ in 0..16 {
        let mid = (lo + hi) / 2.0;
        if srgb(l, mid, hue).is_some() { lo = mid } else { hi = mid }
    }
    lo
}

/// The first of the greatest, as Kotlin's `maxByOrNull` (Rust's `max_by` gives the last).
pub(super) fn first_max<T>(items: impl IntoIterator<Item = T>, key: impl Fn(&T) -> f64) -> Option<T> {
    let mut best: Option<(T, f64)> = None;
    for item in items {
        let k = key(&item);
        if best.as_ref().is_none_or(|(_, b)| k > *b) {
            best = Some((item, k));
        }
    }
    best.map(|(item, _)| item)
}

fn linear(v: u8) -> f64 {
    let s = f64::from(v) / 255.0;
    if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
}

pub fn argb_to_lch(argb: u32) -> Lch {
    let [_, r, g, b] = Argb(argb).channels().map(linear);
    let x = (0.4124564 * r + 0.3575761 * g + 0.1804375 * b) / 0.95047;
    let y = 0.2126729 * r + 0.7151522 * g + 0.0721750 * b;
    let z = (0.0193339 * r + 0.1191920 * g + 0.9503041 * b) / 1.08883;
    let f = |t: f64| if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 };
    let l = 116.0 * f(y) - 16.0;
    let a = 500.0 * (f(x) - f(y));
    let bb = 200.0 * (f(y) - f(z));
    Lch { l, c: a.hypot(bb), h: (bb.atan2(a).to_degrees() + 360.0) % 360.0 }
}

fn lch_to_argb(l: f64, c: f64, h: f64) -> u32 {
    if l <= 0.0 {
        return Argb::BLACK.0;
    }
    if l >= 100.0 {
        return Argb::WHITE.0;
    }
    if let Some(argb) = srgb(l, c, h) {
        return argb;
    }
    let (mut lo, mut hi) = (0.0, c);
    for _ in 0..20 {
        let mid = (lo + hi) / 2.0;
        if srgb(l, mid, h).is_some() { lo = mid } else { hi = mid }
    }
    srgb(l, lo, h).or_else(|| srgb(l, 0.0, h)).unwrap_or(Argb::BLACK.0)
}

/// None if sRGB can't show it.
fn srgb(l: f64, c: f64, hue: f64) -> Option<u32> {
    let h = hue.to_radians();
    let fy = (l + 16.0) / 116.0;
    let fx = fy + c * h.cos() / 500.0;
    let fz = fy - c * h.sin() / 200.0;
    let x = 0.95047 * lab_inv(fx);
    let y = lab_inv(fy);
    let z = 1.08883 * lab_inv(fz);
    let r = 3.2404542 * x - 1.5371385 * y - 0.4985314 * z;
    let g = -0.9692660 * x + 1.8760108 * y + 0.0415560 * z;
    let b = 0.0556434 * x - 0.2040259 * y + 1.0572252 * z;
    let eps = 1e-4;
    if [r, g, b].iter().any(|v| *v < -eps || *v > 1.0 + eps) {
        return None;
    }
    Some(0xFF00_0000 | (channel(r) << 16) | (channel(g) << 8) | channel(b))
}

fn lab_inv(t: f64) -> f64 {
    let t3 = t * t * t;
    if t3 > 216.0 / 24389.0 { t3 } else { (116.0 * t - 16.0) / (24389.0 / 27.0) }
}

fn channel(linear: f64) -> u32 {
    let v = linear.clamp(0.0, 1.0);
    let s = if v <= 0.0031308 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    ((s * 255.0 + 0.5) as i32).clamp(0, 255) as u32
}

/// L, a, b, alpha.
fn oklab(c: Argb) -> [f32; 4] {
    let [_, r, g, b] = c.channels().map(linear);
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    [
        (0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s) as f32,
        (1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s) as f32,
        (0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s) as f32,
        f32::from(c.channels()[0]) / 255.0,
    ]
}

fn from_oklab([l, a, b, alpha]: [f32; 4]) -> Argb {
    let (l, a, b) = (f64::from(l), f64::from(a), f64::from(b));
    let [l, m, s] = [
        l + 0.3963377774 * a + 0.2158037573 * b,
        l - 0.1055613458 * a - 0.0638541728 * b,
        l - 0.0894841775 * a - 1.2914855480 * b,
    ]
    .map(|v| v * v * v);
    let r = 4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s;
    let g = -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s;
    let b = -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s;
    let alpha = (alpha * 255.0 + 0.5) as u32;
    Argb((alpha.min(255) << 24) | (channel(r) << 16) | (channel(g) << 8) | channel(b))
}

/// Rounded to a half float's 11 bits.
fn half(v: f32) -> f32 {
    if v.abs() < 6.2e-5 {
        return (v * 16_777_216.0).round_ties_even() / 16_777_216.0;
    }
    let scale = 2f32.powi(10 - v.abs().log2().floor() as i32);
    (v * scale).round_ties_even() / scale
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::Choice;

    // PaletteTest.kt; vividSchemesStayReadable is in readable.rs.

    #[test]
    fn extremes_are_black_and_white() {
        assert_eq!(Argb::lch(0.0, 50.0, 30.0), Argb::BLACK);
        assert_eq!(Argb::lch(100.0, 50.0, 30.0), Argb::WHITE);
    }

    #[test]
    fn lighter_tones_are_brighter() {
        for hue in Choice::ALL.iter().filter_map(|c| c.hue()) {
            let lum: Vec<u32> = (0..=100)
                .step_by(10)
                .map(|t| {
                    let [_, r, g, b] = Argb::lch(f64::from(t), 50.0, hue).channels().map(u32::from);
                    r * 2 + g * 7 + b
                })
                .collect();
            assert!(lum.windows(2).all(|w| w[1] > w[0]), "hue {hue}: {lum:?}");
        }
    }

    #[test]
    fn lch_round_trips() {
        for argb in [0xFFAD_A1F1, 0xFF94_B8FF, 0xFF1C_1A25, 0xFFFF_B4AB].map(Argb) {
            let Lch { l, c, h } = argb.to_lch();
            assert_eq!(Argb::lch(l, c, h), argb);
        }
    }
}
