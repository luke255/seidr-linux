//! Each language's plural forms, against Android's text for the category CLDR's own rules give (from ICU, not from us).

use icu_plurals::{PluralCategory, PluralRules, PluralRulesOptions};
use seidr_i18n::{all, in_language, languages, plural};
use std::collections::HashMap;

const COUNTS: [u64; 8] = [0, 1, 2, 5, 21, 22, 101, 1_000_000];

fn category(rules: &PluralRules, n: u64) -> &'static str {
    match rules.category_for(n) {
        PluralCategory::Zero => "zero",
        PluralCategory::One => "one",
        PluralCategory::Two => "two",
        PluralCategory::Few => "few",
        PluralCategory::Many => "many",
        PluralCategory::Other => "other",
    }
}

#[test]
fn every_plural_is_the_one_android_shows() {
    // language -> string -> category -> text, copied from Android's resources by tools/i18n.
    let mut android: HashMap<&str, HashMap<&str, HashMap<&str, &str>>> = HashMap::new();
    for line in include_str!("android-plurals.tsv").lines().filter(|l| !l.starts_with('#')) {
        let mut parts = line.splitn(4, '\t');
        let mut next = || parts.next().expect("four columns");
        let (language, name, category, text) = (next(), next(), next(), next());
        android.entry(language).or_default().entry(name).or_default().insert(category, text);
    }
    assert_eq!(android.len(), 26);
    let mut compared = 0;
    for language in languages().chain(["en"]) {
        let locale: icu_locale_core::Locale = match language {
            "zh_CN" => "zh-Hans".parse(),
            "zh_TW" => "zh-Hant".parse(),
            other => other.replace('_', "-").parse(),
        }
        .expect("a locale");
        let rules = PluralRules::try_new((&locale).into(), PluralRulesOptions::default()).expect("CLDR's rules");
        for (name, forms) in &android[language] {
            let (_, one, many) = all().iter().find(|(n, ..)| n == name).expect("a string we have");
            for n in COUNTS {
                let expected = forms.get(category(&rules, n)).unwrap_or(&forms["other"]);
                let got = in_language(language, || plural(name, one, many.expect("a plural"), n));
                assert_eq!(got, *expected, "{language}: {name} for {n} ({})", category(&rules, n));
                compared += 1;
            }
        }
    }
    let plurals = all().iter().filter(|(.., p)| p.is_some()).count();
    println!("{compared} compared: {plurals} plurals, 26 languages, {} counts", COUNTS.len());
    assert!(plurals >= 23 && compared == android["en"].len() * 26 * COUNTS.len());
}

/// The rule itself over a long run, for plurals Linux adds that Android has no text for: the form must change exactly when
/// CLDR's category does.
#[test]
fn forms_change_only_when_the_category_does() {
    let (name, one, many) = *all().iter().find(|(n, ..)| *n == "wrapped_minutes").expect("wrapped_minutes");
    for language in languages() {
        let locale: icu_locale_core::Locale = language.replace('_', "-").parse().expect("a locale");
        let rules = PluralRules::try_new((&locale).into(), PluralRulesOptions::default()).expect("CLDR's rules");
        let mut seen: HashMap<&str, &str> = HashMap::new();
        in_language(language, || {
            for n in (0..1200).chain([10_000, 999_999, 1_000_000, 1_000_001, 1_000_002, 2_000_000, 1_000_000_000]) {
                let text = plural(name, one, many.expect("a plural"), n);
                let before = seen.entry(category(&rules, n)).or_insert(text);
                assert_eq!(*before, text, "{language}: {n} is '{}'", category(&rules, n));
            }
        });
    }
}
