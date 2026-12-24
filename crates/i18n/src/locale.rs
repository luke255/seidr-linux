//! Which of our languages goes with the reader's settings.

use icu_locale_core::Locale;

pub(crate) struct Choice {
    /// A po file's name, or "en".
    pub name: &'static str,
    /// What sorting and numbers follow: the reader's own locale, even when it isn't translated.
    pub locale: Locale,
}

/// `env` reads an environment variable. English if nothing says otherwise.
pub(crate) fn choose(env: impl Fn(&str) -> Option<String>) -> Choice {
    let wanted = wanted(env);
    let found = wanted.iter().find_map(|w| Some((translation(w)?, w)));
    let (name, own) = found.map_or(("en", wanted.first()), |(name, w)| (name, Some(w)));
    Choice { name, locale: own.map(icu_locale).unwrap_or_else(|| "en-GB".parse().expect("a locale")) }
}

/// A locale's language, script, country and variant: "zh_Hant_HK.UTF-8" is ("zh", Some("Hant"), Some("HK")).
#[derive(Clone, Debug, PartialEq)]
struct Wanted {
    language: String,
    script: Option<String>,
    region: Option<String>,
}

/// As gettext reads them: `LANGUAGE` is a list, and counts only when the locale itself isn't "C".
fn wanted(env: impl Fn(&str) -> Option<String>) -> Vec<Wanted> {
    let set = |k: &str| env(k).filter(|v| !v.is_empty());
    let Some(locale) = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(set) else { return Vec::new() };
    if parse(&locale).is_none() {
        return Vec::new();
    }
    let list = set("LANGUAGE").unwrap_or(locale);
    list.split(':').filter(|l| !l.is_empty()).map_while(parse).collect()
}

/// None for "C" and "POSIX", and anything else that isn't a language.
fn parse(locale: &str) -> Option<Wanted> {
    let bare = locale.split(['.', '@']).next()?;
    let mut parts = bare.split(['_', '-']);
    let language = parts.next()?.to_lowercase();
    if !(2..=3).contains(&language.len()) || !language.chars().all(|c| c.is_ascii_lowercase()) {
        return None;
    }
    let (mut script, mut region) = (None, None);
    for part in parts {
        match part.len() {
            4 => script = Some(part.to_owned()),
            2 | 3 => region = Some(part.to_uppercase()),
            _ => {}
        }
    }
    Some(Wanted { language, script, region })
}

/// Where Android, following CLDR, gives es-419 rather than Spain's Spanish.
const LATIN_AMERICA: &[&str] = &[
    "419", "AR", "BO", "BR", "BZ", "CL", "CO", "CR", "CU", "DO", "EC", "GT", "HN", "MX", "NI", "PA", "PE", "PR", "PY",
    "SV", "US", "UY", "VE",
];

fn translation(w: &Wanted) -> Option<&'static str> {
    let region = w.region.as_deref().unwrap_or_default();
    let name = match w.language.as_str() {
        "en" => return Some("en"),
        "es" if LATIN_AMERICA.contains(&region) => "es_419",
        "pt" if region == "BR" => "pt_BR",
        "pt" => "pt_PT",
        "zh" if traditional(w) => "zh_TW",
        "zh" => "zh_CN",
        "no" | "nn" => "nb",
        other => other,
    };
    crate::CATALOGS.iter().map(|(have, _)| *have).find(|have| *have == name)
}

fn traditional(w: &Wanted) -> bool {
    match w.script.as_deref() {
        Some(script) => script.eq_ignore_ascii_case("hant"),
        None => matches!(w.region.as_deref(), Some("TW" | "HK" | "MO")),
    }
}

fn icu_locale(w: &Wanted) -> Locale {
    let mut tag = w.language.clone();
    if w.language == "zh" {
        tag += if traditional(w) { "-Hant" } else { "-Hans" };
    } else if let Some(script) = &w.script {
        tag = format!("{tag}-{script}");
    }
    if let Some(region) = &w.region {
        tag = format!("{tag}-{region}");
    }
    tag.parse().unwrap_or(Locale::UNKNOWN)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chosen(vars: &[(&str, &str)]) -> (&'static str, String) {
        let c = choose(|k| vars.iter().find(|(name, _)| *name == k).map(|(_, v)| (*v).to_owned()));
        (c.name, c.locale.to_string())
    }

    #[test]
    fn locales_and_their_translation() {
        for (locale, name, sorted_as) in [
            ("fr_FR.UTF-8", "fr", "fr-FR"),
            ("ca_ES.UTF-8@valencia", "ca", "ca-ES"),
            ("de_AT@euro", "de", "de-AT"),
            ("es_ES.UTF-8", "es", "es-ES"),
            ("es", "es", "es"),
            ("es_MX.UTF-8", "es_419", "es-MX"),
            ("es_AR.UTF-8", "es_419", "es-AR"),
            ("es_US.UTF-8", "es_419", "es-US"),
            ("es_419", "es_419", "es-419"),
            ("zh_CN.UTF-8", "zh_CN", "zh-Hans-CN"),
            ("zh_SG.UTF-8", "zh_CN", "zh-Hans-SG"),
            ("zh_TW.UTF-8", "zh_TW", "zh-Hant-TW"),
            ("zh_HK.UTF-8", "zh_TW", "zh-Hant-HK"),
            ("zh_MO.UTF-8", "zh_TW", "zh-Hant-MO"),
            ("zh-Hant", "zh_TW", "zh-Hant"),
            ("zh_Hans_HK", "zh_CN", "zh-Hans-HK"),
            ("pt_BR.UTF-8", "pt_BR", "pt-BR"),
            ("pt_PT.UTF-8", "pt_PT", "pt-PT"),
            ("pt_AO.UTF-8", "pt_PT", "pt-AO"),
            ("nn_NO.UTF-8", "nb", "nn-NO"),
            ("en_US.UTF-8", "en", "en-US"),
            // Not translated: English, sorted as Slovak.
            ("sk_SK.UTF-8", "en", "sk-SK"),
        ] {
            assert_eq!(chosen(&[("LANG", locale)]), (name, sorted_as.to_owned()), "{locale}");
        }
    }

    #[test]
    fn with_no_locale_it_is_english() {
        for vars in [
            &[][..],
            &[("LANG", "")],
            &[("LANG", "C")],
            &[("LANG", "C.UTF-8")],
            &[("LC_ALL", "POSIX")],
            &[("LANG", "%&/")],
        ] {
            assert_eq!(chosen(vars), ("en", "en-GB".to_owned()), "{vars:?}");
        }
        // As gettext: LANGUAGE is ignored in the C locale.
        assert_eq!(chosen(&[("LANGUAGE", "fr")]).0, "en");
        assert_eq!(chosen(&[("LANGUAGE", "fr"), ("LC_ALL", "C"), ("LANG", "de_DE.UTF-8")]).0, "en");
    }

    #[test]
    fn what_wins() {
        let lang = ("LANG", "de_DE.UTF-8");
        assert_eq!(chosen(&[lang, ("LC_MESSAGES", "it_IT.UTF-8")]).0, "it");
        assert_eq!(chosen(&[lang, ("LC_MESSAGES", "it_IT.UTF-8"), ("LC_ALL", "ja_JP.UTF-8")]).0, "ja");
        assert_eq!(chosen(&[lang, ("LANGUAGE", "fr")]), ("fr", "fr".to_owned()));
        assert_eq!(chosen(&[lang, ("LANGUAGE", "")]).0, "de");
        // The first that's translated; and English counts, though it has no po file.
        assert_eq!(chosen(&[lang, ("LANGUAGE", "sk:cs:de")]).0, "cs");
        assert_eq!(chosen(&[lang, ("LANGUAGE", "en_GB:de")]).0, "en");
        assert_eq!(chosen(&[lang, ("LANGUAGE", "C:de")]).0, "en");
    }
}
