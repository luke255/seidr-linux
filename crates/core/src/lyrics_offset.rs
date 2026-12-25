//! A song's timing nudge, as it's kept on the server for every device: a bookmark on the song with this for its comment.
//! Phones read it, so it can't change.

/// Up to this far either way, in ms.
pub const MOST: i64 = 10_000;
pub const STEP: i64 = 50;

pub fn format(ms: i64) -> String {
    format!("Seidr lyrics offset: {ms:+}ms")
}

/// None for a comment that's somebody else's.
pub fn parse(comment: &str) -> Option<i64> {
    let number = comment.trim().strip_prefix("Seidr lyrics offset: ")?.strip_suffix("ms")?;
    let digits = number.strip_prefix(['+', '-']).unwrap_or(number);
    if digits.is_empty() {
        return None;
    }
    // A phone set to Arabic or Persian may have written its own digits.
    let value = digits.chars().try_fold(0i64, |sum, c| {
        let digit = match c {
            '\u{660}'..='\u{669}' => c as i64 - 0x660,
            '\u{6F0}'..='\u{6F9}' => c as i64 - 0x6F0,
            _ => i64::from(c.to_digit(10)?),
        };
        sum.checked_mul(10)?.checked_add(digit)
    })?;
    Some(if number.starts_with('-') { -value } else { value })
}

/// To the nearest step, within bounds.
pub fn stepped(ms: f64) -> i64 {
    ((ms / STEP as f64).round() as i64 * STEP).clamp(-MOST, MOST)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_back_and_nobody_elses_does() {
        for ms in [650, -1200, 50] {
            assert_eq!(parse(&format(ms)), Some(ms));
        }
        assert_eq!(format(650), "Seidr lyrics offset: +650ms");
        assert_eq!(parse("Seidr lyrics offset: +٦٥٠ms"), Some(650));
        for other in ["", "Chapter 3", "Seidr lyrics offset: lots", "Seidr lyrics offset: ms"] {
            assert_eq!(parse(other), None, "{other}");
        }
        assert_eq!([674.0, 676.0, -99_999.0].map(stepped), [650, 700, -MOST]);
    }
}
