//! The colour somebody picks (Settings, Colour).

use super::colour::{Argb, RED_FLOOR};
use super::look::{Look, Mode};
use super::scheme::Seed;

macro_rules! choices {
    ($($name:ident $key:literal $hue:expr;)*) => {
        /// The stored value is [`Choice::key`], the same on every device.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Choice { $($name),* }

        impl Choice {
            /// In the picker's order.
            pub const ALL: [Self; 18] = [$(Self::$name),*];

            pub fn key(self) -> &'static str {
                match self { $(Self::$name => $key),* }
            }

            /// In LCh degrees; none for System and Neutral.
            pub fn hue(self) -> Option<f64> {
                match self { $(Self::$name => $hue),* }
            }
        }
    };
}

choices! {
    System "system" None;
    Neutral "neutral" None;
    Red "red" Some(38.0);
    Orange "orange" Some(55.0);
    Amber "amber" Some(75.0);
    Yellow "yellow" Some(98.0);
    Lime "lime" Some(120.0);
    Green "green" Some(140.0);
    Emerald "emerald" Some(160.0);
    Teal "teal" Some(185.0);
    Cyan "cyan" Some(210.0);
    Sky "sky" Some(240.0);
    Blue "blue" Some(268.0);
    Indigo "indigo" Some(288.0);
    Violet "violet" Some(305.0);
    Purple "purple" Some(320.0);
    Magenta "magenta" Some(338.0);
    Pink "pink" Some(0.0);
}

impl Choice {
    /// What System is where the desktop has no accent colour, and what a signed-out app always wears.
    pub const FALLBACK: Self = Self::Red;

    /// Anything unknown is System. Don't write that back: a newer Seiðr may know the key.
    pub fn from_key(key: &str) -> Self {
        Self::ALL.into_iter().find(|c| c.key() == key).unwrap_or(Self::System)
    }
}

/// An accent greyer than this keeps the app quiet instead of being made vivid. Android's limit is 8, for a phone set to
/// greys; GNOME's Slate is a grey too, but its chroma is 13. Its other accents are all above 25.
const GREY_ACCENT: f64 = 20.0;

/// The app's own look for a theme key: a [`Choice`]'s, or `hue:<degrees>` from another device. `accent` is the desktop's
/// accent colour, if it has one.
pub fn look_for_key(key: &str, accent: Option<Argb>, mode: Mode) -> Look {
    match key.strip_prefix("hue:").and_then(|h| h.parse::<f64>().ok()).filter(|h| h.is_finite()) {
        Some(hue) => Look::theme(vivid(hue), mode),
        None => look_for(Choice::from_key(key), accent, mode),
    }
}

pub fn look_for(choice: Choice, accent: Option<Argb>, mode: Mode) -> Look {
    match (choice, choice.hue(), accent.map(Argb::to_lch)) {
        // Without an accent, the hue of Android's own fallback (#FFB4A2).
        (Choice::Neutral, _, accent) => Look::neutral(accent.map_or(36.0, |a| a.h), mode),
        (_, Some(hue), _) => Look::theme(vivid(hue), mode),
        (_, None, Some(a)) if a.c < GREY_ACCENT => {
            Look::theme(Seed { chroma: a.c * 1.3, neutral_chroma: 4.0, ..vivid(a.h) }, mode)
        }
        (_, None, Some(a)) => Look::theme(vivid(a.h), mode),
        (_, None, None) => look_for(Choice::FALLBACK, None, mode),
    }
}

/// `key` as another device can show it: System becomes this desktop's hue (`hue:268.0`, with a point in every language),
/// since the other device's accent isn't ours.
pub fn portable_key(key: &str, accent: Option<Argb>) -> String {
    if key.starts_with("hue:") || Choice::from_key(key) != Choice::System {
        return key.to_owned();
    }
    match accent.map(Argb::to_lch) {
        None => Choice::FALLBACK.key().to_owned(),
        Some(a) if a.c < GREY_ACCENT => Choice::Neutral.key().to_owned(),
        Some(a) => format!("hue:{:.1}", a.h),
    }
}

fn vivid(hue: f64) -> Seed {
    Seed { lowest_red: RED_FLOOR, ..Seed::new(hue) }
}

/// GNOME 51's nine accents.
#[cfg(test)]
pub(super) const ACCENTS: [(&str, Argb); 9] = [
    ("blue", Argb(0xFF35_84E4)),
    ("teal", Argb(0xFF21_90A4)),
    ("green", Argb(0xFF3A_944A)),
    ("yellow", Argb(0xFFC8_8800)),
    ("orange", Argb(0xFFED_5B00)),
    ("red", Argb(0xFFE6_2D42)),
    ("pink", Argb(0xFFD5_6199)),
    ("purple", Argb(0xFF91_41AC)),
    ("slate", Argb(0xFF6F_8396)),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip_and_unknown_ones_are_system() {
        for c in Choice::ALL {
            assert_eq!(Choice::from_key(c.key()), c);
        }
        assert_eq!(Choice::from_key("ultraviolet"), Choice::System);
        assert_eq!(Choice::from_key(""), Choice::System);
    }

    #[test]
    fn system_follows_the_accent_and_slate_stays_grey() {
        for (name, accent) in ACCENTS {
            let look = look_for(Choice::System, Some(accent), Mode::DARK);
            let (want, got) = (accent.to_lch(), look.scheme.primary.to_lch());
            if name == "slate" {
                assert!(got.c < 20.0, "slate gave {got:?}");
                assert_eq!(portable_key("system", Some(accent)), "neutral");
            } else {
                let off = ((want.h - got.h + 540.0) % 360.0 - 180.0).abs();
                assert!(got.c > 40.0 && off < 15.0, "{name}: {want:?} gave {got:?}");
                assert_eq!(portable_key("system", Some(accent)), format!("hue:{:.1}", want.h));
            }
        }
    }

    #[test]
    fn without_an_accent_system_is_red() {
        assert_eq!(look_for(Choice::System, None, Mode::DARK), look_for(Choice::Red, None, Mode::DARK));
        assert_eq!(portable_key("system", None), "red");
        assert_eq!(portable_key("teal", None), "teal");
    }

    #[test]
    fn a_hue_from_another_device() {
        assert_eq!(look_for_key("hue:268.0", None, Mode::DARK), look_for(Choice::Blue, None, Mode::DARK));
        for bad in ["hue:", "hue:x", "hue:NaN", "hue:inf"] {
            assert_eq!(look_for_key(bad, None, Mode::DARK), look_for(Choice::Red, None, Mode::DARK), "{bad}");
        }
    }
}
