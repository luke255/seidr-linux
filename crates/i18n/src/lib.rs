//! Everything Seiðr says, in the reader's language. Strings are looked up by their Android name:
//!
//! ```
//! use seidr_i18n::tr;
//! let mut said = vec![tr!(nav_home).to_owned()];
//! said.push(tr!(accounts_sign_out_title, user = "sam"));
//! said.push(tr!(library_songs, count = 12)); // the count picks the plural form
//! # assert_eq!(seidr_i18n::in_language("en", || tr!(library_songs, count = 12)), "12 songs");
//! ```
//!
//! A name that doesn't exist, or a placeholder that isn't in the text (or is left out), doesn't compile:
//!
//! ```compile_fail
//! seidr_i18n::tr!(nav_hoem);
//! ```
//! ```compile_fail
//! seidr_i18n::tr!(accounts_sign_out_title, name = "sam");
//! ```
//! ```compile_fail
//! seidr_i18n::tr!(login_sign_in_request, device = "Pixel", user = "sam");
//! ```
//!
//! The text is in `po/`, and `po/README.md` says how to add to it. The translations are built into the program, so there's
//! nothing to install, and they work even where the C library lacks the language (common in a Flatpak).

mod catalog;
mod locale;
mod number;
mod order;

use catalog::Catalog;
pub use number::{decimal, number};
pub use order::{compare_names, sort_by_name};
use std::cell::Cell;
use std::fmt::{Display, Write as _};
use std::sync::OnceLock;

include!(concat!(env!("OUT_DIR"), "/catalogs.rs"));

/// Every string: a constant [`Msg`] for one with no placeholders, which can go in a table, or a struct with a field for each.
/// Use [`tr!`] rather than the structs.
#[allow(non_upper_case_globals, non_camel_case_types)]
pub mod msg {
    use crate::{Count, Msg, decimal, fill, number};
    include!(concat!(env!("OUT_DIR"), "/messages.rs"));
}

/// The text of a string, by its name, with its placeholders: `tr!(share_joined, user = name)`. A variable called the same as
/// the placeholder can be given alone: `tr!(share_joined, user)`.
#[macro_export]
macro_rules! tr {
    ($name:ident) => {
        $crate::msg::$name.text()
    };
    ($name:ident, $($slot:ident $(= $value:expr)?),+ $(,)?) => {
        ($crate::msg::$name { $($slot $(: $value)?),+ }).text()
    };
}

/// A string with no placeholders.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Msg {
    name: &'static str,
    english: &'static str,
}

impl Msg {
    const fn new(name: &'static str, english: &'static str) -> Self {
        Self { name, english }
    }

    pub fn text(self) -> &'static str {
        plain(self.name, self.english)
    }
}

/// The language in use, worked out once from the environment.
struct Language {
    /// Its name in `po/`, or "en".
    name: &'static str,
    /// What sorting and numbers follow.
    locale: icu_locale_core::Locale,
    catalog: Option<Catalog>,
    order: OnceLock<order::Order>,
}

impl Language {
    fn new(locale::Choice { name, locale }: locale::Choice) -> Self {
        let data = CATALOGS.iter().find(|(n, _)| *n == name).map(|(_, data)| *data);
        let catalog = data.map(|data| Catalog::new(data).expect("msgfmt made it, and a test reads every one"));
        Self { name, locale, catalog, order: OnceLock::new() }
    }
}

thread_local! {
    static OVERRIDE: Cell<Option<&'static Language>> = const { Cell::new(None) };
}

fn current() -> &'static Language {
    static CURRENT: OnceLock<Language> = OnceLock::new();
    OVERRIDE.get().unwrap_or_else(|| CURRENT.get_or_init(|| Language::new(locale::choose(|k| std::env::var(k).ok()))))
}

/// Settles the language, from `LANGUAGE`, `LC_ALL`, `LC_MESSAGES` and `LANG` as other programs do. The first text does it
/// too, from any thread; calling it first in `main` keeps it before anything that might change the environment.
/// Returns the language's name: a po file's, such as "pt_BR", or "en".
pub fn init() -> &'static str {
    current().name
}

/// Runs `f` with everything on this thread in another language, for tests: a po file's name, or a locale such as "es_MX".
pub fn in_language<T>(locale: &str, f: impl FnOnce() -> T) -> T {
    struct Back(Option<&'static Language>);
    impl Drop for Back {
        fn drop(&mut self) {
            OVERRIDE.set(self.0);
        }
    }
    let choice = locale::choose(|k| (k == "LANG").then(|| locale.to_owned()));
    // Only tests come here, a handful of times, so it's never freed.
    let _back = Back(OVERRIDE.replace(Some(Box::leak(Box::new(Language::new(choice))))));
    f()
}

/// Every string's name, English, and English plural if it has one.
#[doc(hidden)]
pub fn all() -> &'static [(&'static str, &'static str, Option<&'static str>)] {
    msg::ALL
}

/// The languages in `po/`.
#[doc(hidden)]
pub fn languages() -> impl Iterator<Item = &'static str> {
    CATALOGS.iter().map(|(name, _)| *name)
}

#[doc(hidden)]
pub fn plain(name: &str, english: &'static str) -> &'static str {
    current().catalog.as_ref().and_then(|c| c.get(name, english)?.next()).unwrap_or(english)
}

#[doc(hidden)]
pub fn plural(name: &str, english: &'static str, many: &'static str, n: u64) -> &'static str {
    let found = current().catalog.as_ref().and_then(|c| c.get(name, english)?.nth(c.form(n)));
    found.unwrap_or(if n == 1 { english } else { many })
}

/// Puts the values in. A value that itself has braces is left as it is.
fn fill(text: &str, values: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(text.len() + 16 * values.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        let (name, after) = after.split_once('}').unwrap_or((after, ""));
        // tools/i18n's check keeps translations to the English's placeholders, so there's always a value.
        if let Some((_, value)) = values.iter().find(|(n, _)| *n == name) {
            let _ = write!(out, "{value}");
        }
        rest = after;
    }
    out + rest
}

/// What can choose a plural form: any whole number. Below zero counts as its size.
pub trait Count: Copy {
    fn count(self) -> u64;
}

macro_rules! count {
    ($n:ident => $size:expr; $($t:ty)*) => { $(impl Count for $t {
        fn count(self) -> u64 {
            let $n = self;
            $size
        }
    })* };
}
count!(n => n; u64);
count!(n => n.unsigned_abs(); i64);
count!(n => u64::from(n); u8 u16 u32);
count!(n => u64::from(n.unsigned_abs()); i8 i16 i32);
count!(n => n as u64; usize);
count!(n => n.unsigned_abs() as u64; isize);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_put_in_wherever_the_translation_wants_them() {
        let request = || tr!(login_sign_in_request, device = "Pixel", user = "sam", server = "music.example.com");
        assert_eq!(in_language("en_GB", request), "Pixel wants to sign this device in as sam on music.example.com.");
        for language in languages() {
            let text = in_language(language, request);
            assert!(["Pixel", "sam", "music.example.com"].iter().all(|v| text.contains(v)), "{language}: {text}");
            assert!(!text.contains(['{', '}']), "{language}: {text}");
        }
    }

    #[test]
    fn a_value_with_braces_is_not_filled_in_again() {
        let (user, device) = ("{device}", "x");
        assert_eq!(in_language("en", || tr!(player_playing_for, user, device)), "{device} is playing from x");
    }

    #[test]
    fn a_singular_may_leave_the_number_out() {
        let added = |n: usize| tr!(menu_added_to_queue, count = n);
        assert_eq!(in_language("en", || added(1)), "Added to queue");
        assert_eq!(in_language("en", || added(0)), "Added 0 songs to queue");
        assert!(in_language("ru", || added(21)).contains("21"));
        assert!(in_language("fr", || added(0)).contains('0'));
    }

    #[test]
    fn percent_signs_are_where_each_language_puts_them() {
        let done = || tr!(vis_pack_downloading, percent = 35);
        assert!(in_language("en", done).ends_with("35%"));
        assert!(in_language("tr", done).contains("%35"));
        assert!(in_language("de", done).contains("35 %") || in_language("de", done).contains("35\u{a0}%"));
    }

    #[test]
    fn the_same_english_can_differ_by_place() {
        // "Loved" is a list of songs, a thing just done, and a field of a smart playlist.
        let loved = || [tr!(loved_title), tr!(common_loved), tr!(smart_field_loved)];
        assert_eq!(in_language("en", loved), ["Loved"; 3]);
        assert!(languages().any(|l| in_language(l, loved).iter().any(|t| *t != in_language(l, loved)[0])));
    }

    #[test]
    fn names_on_the_server_are_never_translated() {
        for language in languages() {
            let text = in_language(language, || {
                tr!(settings_report_info, songs = "Bad: Songs", art = "Bad: Art", lyrics = "Bad: Lyrics")
            });
            assert!(["Bad: Songs", "Bad: Art", "Bad: Lyrics"].iter().all(|n| text.contains(n)), "{language}: {text}");
        }
    }

    #[test]
    fn every_string_is_there_in_every_language() {
        for language in languages() {
            in_language(language, || {
                let c = current().catalog.as_ref().expect("its messages");
                for (name, english, plural) in all() {
                    let forms = c.get(name, english).unwrap_or_else(|| panic!("{language}: no {name}")).count();
                    assert_eq!(forms, if plural.is_some() { c.forms() } else { 1 }, "{language}: {name}");
                }
            });
        }
    }
}
