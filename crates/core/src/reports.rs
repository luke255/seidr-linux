//! Reporting songs that something's wrong with: three playlists somebody works through, outside Seiðr, taking each song off
//! once it's put right. Android's `BadReports.kt`.

use std::collections::{HashMap, HashSet};

use crate::server::model::Playlist;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Report {
    /// Kept out of the queue until it's put right.
    Song,
    Art,
    Lyrics,
}

impl Report {
    pub const ALL: [Report; 3] = [Report::Song, Report::Art, Report::Lyrics];

    /// Its playlist's name on the server, never translated.
    pub fn list(self) -> &'static str {
        match self {
            Report::Song => "Bad: Songs",
            Report::Art => "Bad: Art",
            Report::Lyrics => "Bad: Lyrics",
        }
    }

    fn is(self, name: &str) -> bool {
        name.trim().eq_ignore_ascii_case(self.list())
    }

    /// The one that can be added to, if there is one.
    pub fn find(self, all: &[Playlist]) -> Option<&Playlist> {
        all.iter().find(|p| !p.readonly && self.is(&p.name))
    }

    /// There's nothing at all by that name, so one may be made. One that can't be added to counts.
    pub fn is_missing(self, all: &[Playlist]) -> bool {
        !all.iter().any(|p| self.is(&p.name))
    }
}

/// What somebody wants of songs that the server's list doesn't show yet: true is reported.
pub type Wanted = HashMap<(Report, String), bool>;

/// The songs reported: the server's list as last seen, but for what's on its way there.
pub fn reported<'a>(kind: Report, on_server: impl IntoIterator<Item = &'a String>, wanted: &Wanted) -> HashSet<String> {
    let mut all: HashSet<String> = on_server.into_iter().cloned().collect();
    for ((k, song), on) in wanted {
        if *k != kind {
            continue;
        }
        if *on {
            all.insert(song.clone());
        } else {
            all.remove(song);
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(id: &str, name: &str, readonly: bool) -> Playlist {
        Playlist { id: id.into(), name: name.into(), readonly, ..Playlist::default() }
    }

    #[test]
    fn finds_each_kind_by_name() {
        let all = [
            list("1", "Bad: Songs", false),
            list("2", "bad: art ", false),
            // A smart playlist can't be added to.
            list("3", "Bad: Lyrics", true),
            list("4", "Good stuff", false),
        ];
        let found = Report::ALL.map(|k| k.find(&all).map(|p| p.id.as_str()));
        assert_eq!(found, [Some("1"), Some("2"), None]);
        assert!(!Report::Lyrics.is_missing(&all) && Report::Lyrics.is_missing(&all[..2]));
    }

    #[test]
    fn whats_on_its_way_counts() {
        let server = ["a".to_owned(), "b".to_owned()];
        let wanted = Wanted::from([
            ((Report::Song, "b".into()), false),
            ((Report::Song, "c".into()), true),
            ((Report::Art, "d".into()), true),
        ]);
        assert_eq!(reported(Report::Song, &server, &wanted), HashSet::from(["a".into(), "c".into()]));
        assert_eq!(reported(Report::Art, &[], &wanted), HashSet::from(["d".into()]));
    }
}
