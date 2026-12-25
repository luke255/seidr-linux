//! An account's code on this computer: a four-digit PIN. Android's `Locks.kt`.
//!
//! It keeps out the rest of the household, not somebody with the file: four digits can be guessed by whoever has the hash.
//! So it's kept with the passwords.

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use subtle::ConstantTimeEq;

pub const PIN: usize = 4;
/// Wrong tries before a wait, which doubles each time it's earned again.
const TRIES: u32 = 5;
const FIRST_WAIT: Duration = Duration::from_secs(30);
const LONGEST_WAIT: Duration = Duration::from_secs(15 * 60);
const ROUNDS: u32 = 10_000;

/// As it's kept: never the code.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lock {
    kind: Kind,
    salt: String,
    hash: String,
    length: usize,
}

/// A TV's code is a run of the remote's buttons, but a lock never leaves its device.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
enum Kind {
    Pin,
}

pub fn is_valid(code: &str) -> bool {
    code.len() == PIN && code.bytes().all(|b| b.is_ascii_digit())
}

fn hash(code: &str, salt: &[u8]) -> [u8; 32] {
    let mut out = [0; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(code.as_bytes(), salt, ROUNDS, &mut out);
    out
}

impl Lock {
    /// Slow on purpose, as [`Lock::opens`] is. None: it isn't four digits.
    pub fn new(code: &str, salt: [u8; 16]) -> Option<Lock> {
        is_valid(code).then(|| Lock {
            kind: Kind::Pin,
            salt: STANDARD.encode(salt),
            hash: STANDARD.encode(hash(code, &salt)),
            length: code.len(),
        })
    }

    pub fn opens(&self, code: &str) -> bool {
        match (STANDARD.decode(&self.salt), STANDARD.decode(&self.hash)) {
            // An empty hash would match nothing, but say so.
            (Ok(salt), Ok(kept)) if kept.len() == 32 => hash(code, &salt).ct_eq(&kept).into(),
            _ => false,
        }
    }

    pub fn write(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn read(kept: &str) -> Option<Lock> {
        serde_json::from_str(kept).ok()
    }
}

/// How long `wrong` wrong tries in a row have just earned.
pub fn wait_after(wrong: u32) -> Option<Duration> {
    let earned = wrong > 0 && wrong.is_multiple_of(TRIES);
    earned.then(|| (FIRST_WAIT * (1 << (wrong / TRIES - 1).min(5))).min(LONGEST_WAIT))
}

/// How much of a wait that ends at `until` is left; both are ms since 1970, so that it outlasts a restart. A clock that's
/// been put back can't make it longer than any wait is.
pub fn left(until: i64, now: i64) -> Option<Duration> {
    let left = Duration::from_millis(u64::try_from(until.checked_sub(now)?).ok()?);
    (!left.is_zero() && left <= LONGEST_WAIT).then_some(left)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Android's LockRulesTest, but for the remote's buttons.
    #[test]
    fn what_counts_as_a_code() {
        assert!(is_valid("0420"));
        for not in ["", "123", "12345", "UDLR", "12 4", "١٢٣٤", "é12"] {
            assert!(!is_valid(not) && Lock::new(not, [1; 16]).is_none(), "{not}");
        }
    }

    #[test]
    fn wrong_tries_earn_longer_and_longer_waits() {
        let secs = |n| wait_after(n).map(|w| w.as_secs());
        assert_eq!([0, 1, 2, 3, 4, 5, 6].map(secs), [None, None, None, None, None, Some(30), None]);
        assert_eq!([10, 15, 20, 25, 30, 500].map(secs), [60, 120, 240, 480, 900, 900].map(Some));
    }

    #[test]
    fn a_lock_opens_to_its_code_alone() {
        let lock = Lock::new("1234", [1; 16]).expect("a PIN");
        assert!(lock.opens("1234") && !lock.opens("1235") && !lock.opens(""));
        assert!(lock != Lock::new("1234", [2; 16]).expect("a PIN"));
        let kept = lock.write();
        assert!(kept.contains(r#""kind":"PIN""#) && !kept.contains("1234"));
        assert!(Lock::read(&kept).expect("reads").opens("1234"));
        // Damaged: it opens to nothing.
        let cut = Lock { hash: String::new(), ..lock };
        assert!(!cut.opens("1234") && !cut.opens(""));
        assert!(Lock::read("{}").is_none());
    }

    #[test]
    fn a_clock_put_back_makes_no_wait_longer() {
        assert_eq!(left(30_000, 1_000), Some(Duration::from_secs(29)));
        assert_eq!((left(30_000, 30_000), left(30_000, 40_000)), (None, None));
        assert_eq!(left(900_000, 0), Some(LONGEST_WAIT));
        assert_eq!((left(900_001, 0), left(i64::MAX, i64::MIN)), (None, None));
    }
}
