//! Days as each language writes them. The words are the C library's, in the language dates are in (`LC_TIME`), which
//! needn't be the app's.

use gtk::glib;
use jiff::civil::Date;

fn said(d: Date, format: &str) -> String {
    let at = glib::DateTime::from_local(d.year().into(), d.month().into(), d.day().into(), 12, 0, 0.0);
    at.and_then(|at| at.format(format)).map(Into::into).unwrap_or_default()
}

/// `de_DE`, or `en` if there's none.
fn language() -> String {
    let names = glib::language_names_with_category("LC_TIME");
    names.first().map(|n| n.split(['.', '@']).next().unwrap_or("en").to_owned()).unwrap_or_default()
}

/// How `language` puts a day and a month together. The year goes after, but for those that put it first.
fn with_month(language: &str, day: i8, month: &str, number: i8, short: bool) -> String {
    match language.split('_').next().unwrap_or_default() {
        "ja" | "zh" => format!("{number}月{day}日"),
        "ko" => format!("{number}월 {day}일"),
        "hu" => format!("{month} {day}."),
        "de" | "da" | "nb" | "nn" | "no" | "fi" | "cs" => format!("{day}. {month}"),
        "es" | "pt" if !short => format!("{day} de {month}"),
        "en" if ["en", "en_US", "en_PH"].contains(&language) => format!("{month} {day}"),
        _ => format!("{day} {month}"),
    }
}

/// "18 July".
pub fn day(d: Date) -> String {
    with_month(&language(), d.day(), &said(d, "%B"), d.month(), false)
}

fn between(language: &str, from: &str, to: &str, year: i16) -> String {
    match language.split('_').next().unwrap_or_default() {
        "ja" | "zh" => format!("{year}年{from} – {to}"),
        "ko" => format!("{year}년 {from} – {to}"),
        "hu" => format!("{year}. {from} – {to}"),
        "en" if ["en", "en_US", "en_PH"].contains(&language) => format!("{from} – {to}, {year}"),
        _ => format!("{from} – {to} {year}"),
    }
}

/// "28 Jan – 30 Nov 2026".
pub fn range(from: Date, to: Date) -> String {
    let language = language();
    let part = |d: Date| with_month(&language, d.day(), &said(d, "%b"), d.month(), true);
    between(&language, &part(from), &part(to), to.year())
}

/// "July", standing by itself.
pub fn month(year: i16, month: i8) -> String {
    Date::new(year, month, 1).map(|d| said(d, "%OB")).unwrap_or_default()
}

/// "J", or the number where months are only numbered.
pub fn letter(year: i16, number: i8) -> String {
    let name = month(year, number);
    match name.trim().chars().next() {
        Some(c) if !c.is_ascii_digit() && !name.contains(['月', '월']) => c.to_uppercase().collect(),
        _ => number.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_and_a_range_as_each_language_has_them() {
        for (language, day, range) in [
            ("en_GB", "18 July", "28 Jan – 30 Nov 2026"),
            ("en_US", "July 18", "Jan 28 – Nov 30, 2026"),
            ("de_DE", "18. July", "28. Jan – 30. Nov 2026"),
            ("es_ES", "18 de July", "28 Jan – 30 Nov 2026"),
            ("hu_HU", "July 18.", "2026. Jan 28. – Nov 30."),
            ("ja_JP", "7月18日", "2026年1月28日 – 11月30日"),
        ] {
            assert_eq!(with_month(language, 18, "July", 7, false), day);
            let part = |d, m, n| with_month(language, d, m, n, true);
            assert_eq!(between(language, &part(28, "Jan", 1), &part(30, "Nov", 11), 2026), range);
        }
    }
}
