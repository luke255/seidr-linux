//! Which song comes next: by itself, by the Next button, and when one won't play.

use serde::{Deserialize, Serialize};

/// Failures in a row before giving up, so repeat all can't spin for ever.
pub const MOST_FAILURES: u32 = 5;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

/// The song that follows the one at `at` of `len` by itself.
pub fn follows(len: usize, at: usize, repeat: Repeat) -> Option<usize> {
    if repeat == Repeat::One { (at < len).then_some(at) } else { skip(len, at, repeat) }
}

/// Where Next goes, and where to go from a song that won't play: repeat one doesn't hold either back.
pub fn skip(len: usize, at: usize, repeat: Repeat) -> Option<usize> {
    match at + 1 {
        next if next < len => Some(next),
        _ if len > 0 && repeat == Repeat::All => Some(0),
        _ => None,
    }
}

/// The next one that's `downloaded`, past the end only with repeat all. Never `at` itself.
pub fn downloaded(len: usize, at: usize, repeat: Repeat, downloaded: impl Fn(usize) -> bool) -> Option<usize> {
    let end = if repeat == Repeat::All { at + len } else { len };
    (at + 1..end).map(|i| i % len).find(|i| downloaded(*i))
}

/// Where to go when the song at `at` won't play or has stalled. Out of reach, only a downloaded one is worth trying.
pub fn instead(len: usize, at: usize, repeat: Repeat, online: bool, has: impl Fn(usize) -> bool) -> Option<usize> {
    if online { skip(len, at, repeat) } else { downloaded(len, at, repeat, has) }
}
