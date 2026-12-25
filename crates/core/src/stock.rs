//! The built-in playlists: their names, and what goes in them and in what order.

use std::collections::HashMap;

use crate::server::native::Play;

/// They aren't on the server: Loved is the starred songs, the others come from this login's own plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stock {
    Loved,
    /// The most played, ever.
    Anthems,
    /// The most played lately.
    Hot,
    /// Played a lot once, but not for a long while.
    Rediscover,
}

impl Stock {
    pub const ALL: [Stock; 4] = [Stock::Loved, Stock::Anthems, Stock::Hot, Stock::Rediscover];
    /// The ones worked out from plays.
    pub const PLAYED: [Stock; 3] = [Stock::Anthems, Stock::Hot, Stock::Rediscover];

    /// Its name wherever something's kept about it (stars, last played), on every platform: it never changes, and no real
    /// playlist's id looks like it.
    pub fn key(self) -> &'static str {
        match self {
            Stock::Loved => "loved",
            Stock::Anthems => "anthems",
            Stock::Hot => "hot",
            Stock::Rediscover => "rediscover",
        }
    }

    pub fn of(key: &str) -> Option<Stock> {
        Stock::ALL.into_iter().find(|s| s.key() == key)
    }

    /// Its download source.
    pub fn source_id(self) -> &'static str {
        match self {
            Stock::Loved => "starred:starred",
            Stock::Anthems => "stock:anthems",
            Stock::Hot => "stock:hot",
            Stock::Rediscover => "stock:rediscover",
        }
    }
}

/// Songs in each.
pub const SIZE: usize = 50;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// Hot looks back this far.
pub const HOT_MS: i64 = 90 * DAY_MS;
/// Rediscover wants songs left alone this long.
pub const REST_MS: i64 = 182 * DAY_MS;

/// How often somebody has played a song, and when last (epoch ms), if that's known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Played {
    pub song: String,
    pub plays: u64,
    pub last: Option<i64>,
}

impl Stock {
    /// The fewest plays it takes. One is trying a song out.
    pub fn least(self) -> u64 {
        if self == Stock::Rediscover { 5 } else { 2 }
    }

    /// Whether `p` belongs in Anthems or Rediscover, however it ranks.
    pub fn fits(self, p: &Played, now: i64) -> bool {
        p.plays >= self.least()
            // A last play nobody knows can't be called long ago.
            && (self != Stock::Rediscover || p.last.is_some_and(|at| at <= now - REST_MS))
    }

    /// Whether `found` already holds the whole of its top, the ranking having been read down to songs of `lowest` plays:
    /// every song level with the last one in has to be seen first.
    pub fn settled(self, found: &[Played], lowest: u64) -> bool {
        let last = || {
            let mut plays: Vec<_> = found.iter().map(|p| p.plays).collect();
            plays.sort_unstable_by(|a, b| b.cmp(a));
            plays.get(SIZE - 1).copied()
        };
        lowest < self.least() || last().is_some_and(|last| lowest < last)
    }
}

/// Most played first; between equals, the one played last. The id settles the rest, so where it's cut holds still.
pub fn rank(songs: &mut [Played]) {
    songs.sort_by(|a, b| {
        let last = |p: &Played| p.last.unwrap_or(0);
        b.plays.cmp(&a.plays).then_with(|| last(b).cmp(&last(a))).then_with(|| a.song.cmp(&b.song))
    });
}

/// Hot's songs, best first, from the log, which may reach further back than it needs.
pub fn hot(log: &[Play], now: i64) -> Vec<Played> {
    let mut songs = HashMap::<&str, (u64, i64)>::new();
    for play in log.iter().filter(|p| p.at > now - HOT_MS) {
        let (plays, last) = songs.entry(&play.song).or_insert((0, play.at));
        *plays += 1;
        *last = play.at.max(*last);
    }
    let played = songs.into_iter().map(|(song, (plays, last))| Played { song: song.into(), plays, last: Some(last) });
    let mut out: Vec<_> = played.filter(|p| p.plays >= Stock::Hot.least()).collect();
    rank(&mut out);
    out
}
