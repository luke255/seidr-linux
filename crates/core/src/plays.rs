//! When a song counts as played.

/// Seconds that have to be really heard: half the song or four minutes, whichever is first. A song that doesn't say how
/// long it is never counts.
pub fn counts_after(length: Option<f64>) -> Option<f64> {
    length.filter(|l| *l > 0.0).map(|l| (l / 2.0).min(240.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_or_four_minutes() {
        assert_eq!(counts_after(Some(200.0)), Some(100.0));
        assert_eq!(counts_after(Some(480.0)), Some(240.0));
        assert_eq!(counts_after(Some(3600.0)), Some(240.0));
        assert_eq!((counts_after(None), counts_after(Some(0.0))), (None, None));
    }
}
