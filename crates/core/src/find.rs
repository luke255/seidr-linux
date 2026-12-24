//! What a search turns up besides the server's own answer: playlists by name, the top result, and searches made before.

use crate::server::model::{Playlist, SearchResult};

/// Any part of the name, whatever its case.
pub fn matches(name: &str, query: &str) -> bool {
    name.to_lowercase().contains(&query.trim().to_lowercase())
}

/// The best of what was found, by its place in its list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Top {
    Artist(usize),
    Album(usize),
    Playlist(usize),
    Song(usize),
}

/// An exact name, then one that starts so, each in the order artist, album, playlist, song; else the first artist or song.
/// Never a song a kid may not play, as it plays when pressed.
pub fn top(found: &SearchResult, playlists: &[Playlist], query: &str) -> Option<Top> {
    let q = query.trim().to_lowercase();
    let exact = |name: &str| name.to_lowercase() == q;
    let begins = |name: &str| name.to_lowercase().starts_with(&q);
    for fits in [&exact as &dyn Fn(&str) -> bool, &begins] {
        let best = found
            .artist
            .iter()
            .position(|a| fits(&a.name))
            .map(Top::Artist)
            .or_else(|| found.album.iter().position(|a| fits(&a.name)).map(Top::Album))
            .or_else(|| playlists.iter().position(|p| fits(&p.name)).map(Top::Playlist))
            .or_else(|| found.song.iter().position(|s| !s.locked && fits(&s.title)).map(Top::Song));
        if best.is_some() {
            return best;
        }
    }
    let song = || found.song.iter().position(|s| !s.locked).map(Top::Song);
    (!found.artist.is_empty()).then_some(Top::Artist(0)).or_else(song)
}

/// `query` put at the front of the searches made before: fifteen, each once.
pub fn remember(before: &[String], query: &str) -> Vec<String> {
    let q = query.trim();
    if q.is_empty() {
        return before.to_vec();
    }
    let rest = before.iter().filter(|b| b.to_lowercase() != q.to_lowercase()).cloned();
    std::iter::once(q.to_owned()).chain(rest).take(15).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::model::{Album, Artist, Song};

    fn found(artists: &[&str], albums: &[&str], songs: &[&str]) -> SearchResult {
        SearchResult {
            artist: artists.iter().map(|n| Artist { name: (*n).into(), ..Artist::default() }).collect(),
            album: albums.iter().map(|n| Album { name: (*n).into(), ..Album::default() }).collect(),
            song: songs.iter().map(|n| Song { title: (*n).into(), ..Song::default() }).collect(),
        }
    }

    #[test]
    fn an_exact_name_beats_one_that_starts_so() {
        let lists = [Playlist { name: "Blue".into(), ..Playlist::default() }];
        let r = found(&["Blue Lines", "Red"], &["Bluebird"], &["blue"]);
        assert_eq!(top(&r, &lists, " BLUE "), Some(Top::Playlist(0)));
        assert_eq!(top(&r, &[], "blue"), Some(Top::Song(0)));
        assert_eq!(top(&r, &lists, "blu"), Some(Top::Artist(0)));
        assert_eq!(top(&r, &lists, "ed"), Some(Top::Artist(0)), "nothing begins so");
        assert_eq!(top(&found(&[], &["X"], &["Y"]), &[], "z"), Some(Top::Song(0)));
        assert_eq!(top(&found(&[], &["X"], &[]), &[], "z"), None);
    }

    #[test]
    fn a_locked_song_is_never_on_top() {
        let mut r = found(&[], &[], &["Blue", "Blue Sky"]);
        r.song[0].locked = true;
        assert_eq!(top(&r, &[], "blue"), Some(Top::Song(1)));
        r.song[1].locked = true;
        assert_eq!(top(&r, &[], "zzz"), None);
    }

    #[test]
    fn searches_are_kept_newest_first_and_once() {
        let before: Vec<String> = (0..15).map(|n| format!("q{n}")).collect();
        let now = remember(&before, " Q3 ");
        assert_eq!((now.len(), now[0].as_str(), now[1].as_str()), (15, "Q3", "q0"));
        assert_eq!(remember(&before, "new").last().map(String::as_str), Some("q13"));
        assert_eq!(remember(&before, "  "), before);
    }

    #[test]
    fn any_part_of_a_name_in_any_case() {
        assert!(matches("Morning Mix", "NING m") && matches("Émile", "émi") && !matches("Mix", "max"));
    }
}
