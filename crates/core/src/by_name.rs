//! Playing something by its name, from outside the window: `seidr --play "…"` and the search in Activities (Android's
//! `LibraryTree.search`).

use std::collections::HashMap;

use crate::server::model::{Playlist, SearchResult, Song};
use crate::stock::Stock;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Listed {
    /// Its id.
    Playlist(String),
    Stock(Stock),
}

impl Listed {
    /// What it counts as a play of.
    pub fn key(&self) -> &str {
        match self {
            Listed::Playlist(id) => id,
            Listed::Stock(s) => s.key(),
        }
    }
}

/// What a server search comes to.
#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    /// In order, by its id.
    Album(String),
    /// In order, under the words that were asked for.
    Songs(Vec<Song>),
    /// Their top songs, by name.
    Artist(String),
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Which playlist it is. With no words, the one played last; else one called exactly that, the user's own before the
/// built-in ones (`stock`, by what they're called here).
pub fn listed(
    words: &str,
    playlists: &[Playlist],
    stock: &[(Stock, &str)],
    played: &HashMap<String, i64>,
) -> Option<Listed> {
    let words = words.trim();
    if words.is_empty() {
        let last = playlists.iter().filter_map(|p| Some((played.get(&p.id)?, p))).max_by_key(|(at, _)| **at)?;
        return Some(Listed::Playlist(last.1.id.clone()));
    }
    let playlist = playlists.iter().find(|p| same(&p.name, words)).map(|p| Listed::Playlist(p.id.clone()));
    playlist.or_else(|| stock.iter().find(|(_, title)| same(title, words)).map(|(s, _)| Listed::Stock(*s)))
}

/// Only the first album counts: if it's called exactly that, or there are no songs.
pub fn found(words: &str, all: SearchResult) -> Option<Found> {
    let words = words.trim();
    if let Some(a) = all.album.into_iter().next().filter(|a| all.song.is_empty() || same(&a.name, words)) {
        return Some(Found::Album(a.id));
    }
    if !all.song.is_empty() {
        return Some(Found::Songs(all.song));
    }
    all.artist.into_iter().next().map(|a| Found::Artist(a.name))
}

/// For a list as somebody types: every word is somewhere in the name.
pub fn matches(name: &str, words: &[String]) -> bool {
    let name = name.to_lowercase();
    !words.is_empty() && words.iter().all(|w| name.contains(&w.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::model::{Album, Artist};

    fn playlist(id: &str, name: &str) -> Playlist {
        Playlist { id: id.into(), name: name.into(), ..Playlist::default() }
    }

    fn result(albums: &[&str], songs: &[&str], artists: &[&str]) -> SearchResult {
        let album = |n: &&str| Album { id: format!("al-{n}"), name: (*n).into(), ..Album::default() };
        let song = |n: &&str| Song { id: (*n).into(), title: (*n).into(), ..Song::default() };
        let artist = |n: &&str| Artist { name: (*n).into(), ..Artist::default() };
        SearchResult {
            album: albums.iter().map(album).collect(),
            song: songs.iter().map(song).collect(),
            artist: artists.iter().map(artist).collect(),
        }
    }

    #[test]
    fn a_playlist_by_its_exact_name() {
        let all = [playlist("1", "Active library"), playlist("2", "Älvor"), playlist("3", "loved")];
        let stock = [(Stock::Loved, "Loved"), (Stock::Hot, "On repeat")];
        let played = HashMap::from([("1".to_owned(), 5), ("2".to_owned(), 9), ("gone".to_owned(), 99)]);
        let is = |words| listed(words, &all, &stock, &played);
        let one = |id: &str| Some(Listed::Playlist(id.into()));
        assert_eq!(is(" active LIBRARY "), one("1"));
        assert_eq!(is("älvor"), one("2"));
        assert_eq!(is("Loved"), one("3"), "their own first");
        assert_eq!(is("on repeat"), Some(Listed::Stock(Stock::Hot)));
        assert_eq!(is("active"), None);
        assert_eq!(is("  "), one("2"), "nothing said: the last one played");
        assert_eq!(listed("", &all, &stock, &HashMap::new()), None);
    }

    #[test]
    fn else_whatever_the_server_finds() {
        let song = |f: Option<Found>| matches!(f, Some(Found::Songs(s)) if s.len() == 1);
        assert_eq!(found("dimma", result(&["Dimma"], &["x"], &[])), Some(Found::Album("al-Dimma".into())));
        assert_eq!(found("dim", result(&["Dimma"], &[], &["y"])), Some(Found::Album("al-Dimma".into())));
        assert!(song(found("dim", result(&["Dimma", "dim"], &["x"], &["y"]))), "only the first album is looked at");
        assert_eq!(found("y", result(&[], &[], &["Y"])), Some(Found::Artist("Y".into())));
        assert_eq!(found("z", result(&[], &[], &[])), None);
    }

    #[test]
    fn every_word_somewhere() {
        let words = |w: &[&str]| w.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
        assert!(matches("Morning Mix", &words(&["mix", "MORN"])));
        assert!(!matches("Morning Mix", &words(&["mix", "evening"])) && !matches("x", &[]));
    }
}
