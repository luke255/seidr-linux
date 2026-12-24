//! Lengths and sizes as text, as Android's `Common.kt` writes them.

/// "3:05". Minutes run past 59: "75:12".
pub fn duration(seconds: i64) -> String {
    let s = seconds.max(0);
    format!("{}:{:02}", s / 60, s % 60)
}

/// A file size in the unit it's shown in, in 1024s (`g_format_size` counts in 1000s, so never mix the two).
/// The words around the number belong to the translations: "%.1f GB", "%.0f MB", "%.0f KB".
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    Gb(f64),
    Mb(f64),
    Kb(f64),
}

impl Size {
    pub fn of(bytes: u64) -> Self {
        const KB: f64 = 1024.0;
        let b = bytes as f64;
        match bytes {
            0..0x10_0000 => Self::Kb(b / KB),
            0x10_0000..0x4000_0000 => Self::Mb(b / KB / KB),
            _ => Self::Gb(b / KB / KB / KB),
        }
    }
}

/// The untranslated form.
impl std::fmt::Display for Size {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Gb(n) => write!(f, "{n:.1} GB"),
            Self::Mb(n) => write!(f, "{n:.0} MB"),
            Self::Kb(n) => write!(f, "{n:.0} KB"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minutes_run_past_59() {
        for (seconds, text) in [(0, "0:00"), (185, "3:05"), (3600, "60:00"), (4512, "75:12"), (-5, "0:00")] {
            assert_eq!(text, duration(seconds));
        }
    }

    #[test]
    fn sizes_count_in_1024s() {
        for (bytes, text) in [
            (0, "0 KB"),
            (12 * 1024, "12 KB"),
            (1024 * 1024 - 1, "1024 KB"),
            (1024 * 1024, "1 MB"),
            (340 * 1024 * 1024, "340 MB"),
            (1 << 30, "1.0 GB"),
            (1_288_490_189, "1.2 GB"),
        ] {
            assert_eq!(text, Size::of(bytes).to_string());
        }
    }
}
