//! Colours: the app's own themes, and the ones read from a cover.
//!
//! From a cover to a page (`crates/app/src/theme` does all of this for a screen):
//!
//! ```ignore
//! let sample = sample(&rgba, 900, 900, Format::of(&file)).unwrap();                // Android's 112 and 224 px copies
//! let colours = extract(&sample.small, Some(&sample.fine), SAMPLE_WIDTH);          // None: black and white
//! let look = Look::art(colours.as_ref(), Mode::DARK);                              // every colour a page needs
//! ```
//!
//! `colour`, `art` and [`Scheme::dark`] are Android's `Palette.kt` and `ArtPalette.kt`, checked against
//! `vectors/palette`, which was recorded by running those files. Light mode, high contrast and `look` are Linux's own.

mod art;
mod choice;
pub(crate) mod colour;
mod look;
mod sample;
mod scheme;
#[cfg(test)]
mod vectors;

pub use art::{ArtColours, ArtScheme, art_scheme, extract, monochrome_scheme};
pub use choice::{Choice, look_for, look_for_key, portable_key};
pub use colour::{Argb, Lch, TonalPalette};
pub use look::{Look, Mode, TOP_WASH, Wash};
pub use sample::{Format, SAMPLE_WIDTH, Sample, sample};
pub use scheme::{Scheme, Seed};

/// How many steps a page's styles take during a fade. Only the wash behind it moves every frame.
pub const FADE_STEPS: i32 = 12;

/// Where the styles are when a fade is at `p`.
pub fn fade_step(p: f32) -> f32 {
    if p >= 1.0 { 1.0 } else { (p * FADE_STEPS as f32).floor() / FADE_STEPS as f32 }
}
