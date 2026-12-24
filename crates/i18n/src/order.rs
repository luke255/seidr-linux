//! Names in the order a reader of the language expects.
//!
//! ICU4X's collator, in Rust with CLDR's data built in, rather than the system's. The C library (and so GLib's
//! `g_utf8_collate`) sorts by byte value when the reader's locale isn't installed, and can't ignore case while minding
//! accents. ICU's own library changes its symbols every release, so an app built for one GNOME runtime breaks on the next.

use crate::current;
use icu_collator::options::{CollatorOptions, Strength};
use icu_collator::{Collator, CollatorBorrowed, CollatorPreferences};
use icu_locale_core::Locale;
use std::cmp::Ordering;

pub(crate) struct Order(Option<CollatorBorrowed<'static>>);

impl Order {
    fn new(locale: &Locale) -> Self {
        let mut options = CollatorOptions::default();
        // As Android's: accents count after letters, case doesn't.
        options.strength = Some(Strength::Secondary);
        Self(Collator::try_new(CollatorPreferences::from(locale), options).ok())
    }
}

/// Compares two names in the reader's language: accented letters by their own letter (or after Z, where the language does
/// that), case ignored, and Chinese, Japanese and Korean by their own order.
pub fn compare_names(a: &str, b: &str) -> Ordering {
    let language = current();
    match &language.order.get_or_init(|| Order::new(&language.locale)).0 {
        Some(collator) => collator.compare(a, b),
        None => a.to_lowercase().cmp(&b.to_lowercase()),
    }
}

/// Sorts by name. Names that count as the same keep their order.
pub fn sort_by_name<T>(items: &mut [T], name: impl Fn(&T) -> &str) {
    items.sort_by(|a, b| compare_names(name(a), name(b)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::in_language;

    fn sorted(language: &str, names: &str, by: &str) -> Vec<String> {
        let mut names: Vec<String> = names.split(by).map(str::to_owned).collect();
        in_language(language, || sort_by_name(&mut names, |n| n));
        names
    }

    /// Android's NameOrderTest.
    #[test]
    fn accents_sort_with_their_letter_and_case_is_ignored() {
        for language in ["en_GB", "C"] {
            assert_eq!(
                sorted(language, "zebra Émile apple Eve", " "),
                ["apple", "Émile", "Eve", "zebra"],
                "{language}"
            );
        }
        assert_eq!(in_language("en_GB", || compare_names("ABBA", "abba")), Ordering::Equal);
        assert_eq!(in_language("en_GB", || compare_names("resume", "résumé")), Ordering::Less);
    }

    /// Android's NameOrderTest.
    #[test]
    fn chinese_sorts_by_pinyin_or_strokes() {
        assert_eq!(sorted("zh_CN", "中 阿 北", " "), ["阿", "北", "中"]);
        // 一 (1 stroke), 中 (4), 阿 (8): Taiwan and Hong Kong count strokes.
        for language in ["zh_TW", "zh_HK"] {
            assert_eq!(sorted(language, "阿 中 一", " "), ["一", "中", "阿"], "{language}");
        }
    }

    /// Android's own answers, in English (`docs/VECTORS.md`). The rest of that file is the track lists' sorting.
    #[test]
    fn sorts_as_android_does() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../vectors/library/sorting.json");
        let file: serde_json::Value = serde_json::from_slice(&std::fs::read(path).expect("there")).expect("json");
        let words = |v: &serde_json::Value| -> Vec<String> { serde_json::from_value(v.clone()).expect("names") };
        let mut checked = 0;
        for case in file["cases"].as_array().expect("cases") {
            let given = || words(&case["in"]);
            match case["fn"].as_str() {
                Some("nameOrder") => {
                    let mut names = given();
                    in_language("en_GB", || sort_by_name(&mut names, |n| n));
                    assert_eq!(names, words(&case["out"]));
                }
                Some("nameCompare") => {
                    let order = in_language("en_GB", || compare_names(&given()[0], &given()[1]));
                    assert_eq!(Some(order as i64), case["out"].as_i64(), "{case}");
                }
                Some("sort" | "orderOf" | "pick") => continue,
                other => panic!("{other:?}: a new kind of case"),
            }
            checked += 1;
        }
        assert_eq!(checked, 7);
    }

    #[test]
    fn each_language_has_its_own_order() {
        assert_eq!(sorted("sv", "Åsa Zara Anna Örjan Ärlig", " "), ["Anna", "Zara", "Åsa", "Ärlig", "Örjan"]);
        assert_eq!(
            sorted("de", "Zara Ärzte Anna Ostern Österreich", " "),
            ["Anna", "Ärzte", "Ostern", "Österreich", "Zara"]
        );
        assert_eq!(sorted("da", "Åse Ære Zoe Øre Anna", " "), ["Anna", "Zoe", "Ære", "Øre", "Åse"]);
        // Czech ch is a letter after h; Spanish ñ comes after n; Turkish ı before i.
        assert_eq!(sorted("cs", "Ida Chrám Cena Hana", " "), ["Cena", "Hana", "Chrám", "Ida"]);
        assert_eq!(sorted("es_MX", "Ñu Oso Nuez", " "), ["Nuez", "Ñu", "Oso"]);
        assert_eq!(sorted("tr", "iz ılık hız", " "), ["hız", "ılık", "iz"]);
        assert_eq!(sorted("ja", "さくら アイドル かぜ", " "), ["アイドル", "かぜ", "さくら"]);
        assert_eq!(sorted("ko", "하늘 가을 나비", " "), ["가을", "나비", "하늘"]);
        // Not translated, but still sorted as Slovak: š after s, ch after h.
        assert_eq!(sorted("sk_SK", "Šaty Tom Syr Chlieb Hora", " "), ["Hora", "Chlieb", "Syr", "Šaty", "Tom"]);
    }
}
