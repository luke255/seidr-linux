//! Something starred that isn't a song: a starred song is a Loved one, which is kept apart.

use jiff::Timestamp;

use crate::server::Starred;
use crate::server::model::{Album, Artist};
use crate::stock::Stock;

/// What can be starred.
#[derive(Clone, Debug, PartialEq)]
pub enum Starrable {
    Album(Album),
    Artist(Artist),
    /// Just the id: the listing has its name and picture.
    Playlist(String),
    /// Kept by the app, as the server has nothing to star.
    Stock(Stock),
}

impl Starrable {
    pub fn id(&self) -> &str {
        match self {
            Starrable::Album(a) => &a.id,
            Starrable::Artist(a) => &a.id,
            Starrable::Playlist(id) => id,
            Starrable::Stock(s) => s.source_id(),
        }
    }

    /// As the server takes it, if it does.
    pub fn on_server(&self) -> Option<Starred<'_>> {
        match self {
            Starrable::Album(a) => Some(Starred::Album(&a.id)),
            Starrable::Artist(a) => Some(Starred::Artist(&a.id)),
            Starrable::Playlist(id) => Some(Starred::Id(id)),
            Starrable::Stock(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Star {
    pub what: Starrable,
    /// As it was written, if it's known.
    pub at: Option<String>,
}

/// Subsonic and Navidrome's own API write times their own ways, so they're compared as instants. One that's missing or
/// can't be read is the oldest there is.
pub fn instant(at: Option<&str>) -> Timestamp {
    at.and_then(|at| at.parse().ok()).unwrap_or(Timestamp::UNIX_EPOCH)
}

/// Newest first; those of the same moment stay as they were.
pub fn newest_first<T>(items: &mut [T], at: impl Fn(&T) -> Option<&str>) {
    items.sort_by_cached_key(|t| std::cmp::Reverse(instant(at(t))));
}

#[cfg(test)]
mod tests {
    use super::*;

    // Android's StarTest.
    #[test]
    fn newest_first_across_both_time_formats() {
        let mut all = [
            ("album", Some("2026-11-18T10:00:00Z")),
            // Navidrome's own API: nanoseconds.
            ("playlist", Some("2026-11-18T15:36:09.348179102Z")),
            // Subsonic: milliseconds, and some servers write an offset.
            ("artist", Some("2026-11-18T16:00:00.5+01:00")),
            ("unknown", None),
            ("garbled", Some("yesterday")),
        ];
        newest_first(&mut all, |(_, at)| *at);
        assert_eq!(all.map(|(n, _)| n), ["playlist", "artist", "album", "unknown", "garbled"]);
    }
}
