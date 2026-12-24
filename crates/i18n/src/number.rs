//! Numbers as the language writes them.

use crate::current;
use icu_decimal::input::Decimal;
use icu_decimal::options::{DecimalFormatterOptions, GroupingStrategy};
use icu_decimal::{DecimalFormatter, DecimalFormatterPreferences};

/// "1,234,567", "1 234 567" or "1.234.567".
pub fn number(n: u64) -> String {
    write(Decimal::from(n), GroupingStrategy::Auto)
}

/// "1.2" or "1,2": rounded, half away from zero, with exactly this many decimals and no thousands separators.
pub fn decimal(n: f64, places: u8) -> String {
    let scaled = (n * 10f64.powi(places.into())).round();
    // `as` keeps a number too big, or not a number, within bounds.
    let mut d = Decimal::from(scaled as i64);
    d.multiply_pow10(-i16::from(places));
    write(d, GroupingStrategy::Never)
}

fn write(n: Decimal, grouping: GroupingStrategy) -> String {
    let mut options = DecimalFormatterOptions::default();
    options.grouping_strategy = Some(grouping);
    let language = current();
    // A reader whose language isn't translated reads English text, so its numbers are English too.
    let untranslated = language.name == "en" && language.locale.id.language.as_str() != "en";
    let locale = if untranslated { &icu_locale_core::locale!("en-GB") } else { &language.locale };
    match DecimalFormatter::try_new(DecimalFormatterPreferences::from(locale), options) {
        Ok(f) => f.format(&n).to_string(),
        Err(_) => n.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{in_language, tr};

    #[test]
    fn separators_follow_the_language() {
        for (language, whole, part) in [
            ("en_GB", "1,234,567", "1.3"),
            ("de", "1.234.567", "1,3"),
            ("fr", "1\u{202f}234\u{202f}567", "1,3"),
            ("sv", "1\u{a0}234\u{a0}567", "1,3"),
            ("ja", "1,234,567", "1.3"),
            ("es_MX", "1,234,567", "1.3"),
            ("es_ES", "1.234.567", "1,3"),
            ("ar_EG", "1,234,567", "1.3"),
            ("C", "1,234,567", "1.3"),
        ] {
            assert_eq!(
                in_language(language, || (number(1_234_567), decimal(1.25, 1))),
                (whole.into(), part.into()),
                "{language}"
            );
        }
    }

    #[test]
    fn sizes_are_rounded_in_the_text() {
        assert_eq!(in_language("en", || tr!(common_size_gb, size = 1.0)), "1.0 GB");
        assert_eq!(in_language("en", || tr!(common_size_mb, size = 1023.4)), "1023 MB");
        assert_eq!(in_language("de", || tr!(common_size_gb, size = 1.26)).replace('\u{a0}', " "), "1,3 GB");
        assert_eq!(decimal(f64::NAN, 1), decimal(0.0, 1));
    }

    #[test]
    fn wrapped_counts_have_separators() {
        assert_eq!(in_language("en", || tr!(wrapped_minutes, count = 21_600)), "21,600 minutes");
        assert_eq!(in_language("en", || tr!(wrapped_minutes, count = 1)), "1 minute");
        // French says "de minutes" after exact millions.
        assert!(in_language("fr", || tr!(wrapped_minutes, count = 1_000_000)).ends_with(" de minutes"));
        // Counts past 32 bits still go by their last digits: Polish 5,000,000,002 takes the form for 2.
        let polish =
            |n: u64| in_language("pl", || tr!(wrapped_plays, count = n)).split(' ').next_back().map(str::to_owned);
        assert_eq!(polish(5_000_000_002), polish(2));
        assert_ne!(polish(5_000_000_002), polish(5));
    }
}
