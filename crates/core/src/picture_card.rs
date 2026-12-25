//! A song, an album or a playlist as a picture to share: what's on the card, and what its file is called.

use crate::server::model::Song;
use crate::sort::most_played;

/// Where somebody who's sent one can find Seiðr.
pub const SITE: &str = "seidr.bradshaw.eu";

/// `line` is under the title: an artist, or who made the playlist. `covers` is one, or four for a mosaic.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    pub title: String,
    pub line: Option<String>,
    pub facts: Option<String>,
    pub covers: Vec<String>,
    /// Loved's heart in place of a picture.
    pub loved: bool,
    /// The file's, before [`file_name`].
    pub name: String,
    /// What it can list too, if it's asked to.
    pub top: Vec<Top>,
}

/// One of a card's "My top songs".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Top {
    pub title: String,
    /// Only where it says something: not on an album of theirs.
    pub artist: Option<String>,
}

fn some(s: &str) -> Option<String> {
    Some(s.trim()).filter(|s| !s.is_empty()).map(str::to_owned)
}

/// "title - artist".
pub fn named(title: &str, artist: &str) -> String {
    [title, artist].into_iter().filter_map(some).collect::<Vec<_>>().join(" - ")
}

impl Card {
    pub fn song(s: &Song) -> Card {
        let facts = [s.album.as_deref().and_then(some), s.year.filter(|y| *y > 0).map(|y| y.to_string())];
        Card {
            title: s.title.clone(),
            line: some(s.artist_line()),
            facts: some(&facts.into_iter().flatten().collect::<Vec<_>>().join(" · ")),
            covers: s.cover_art.iter().cloned().collect(),
            name: named(&s.title, s.artist_line()),
            ..Card::default()
        }
    }
}

/// The most played of `songs`; see [`most_played`]. `by` is whose album they're on.
pub fn top(songs: &[Song], by: Option<&str>, shows: impl Fn(&str) -> bool) -> Vec<Top> {
    let other = |a: &String| by.is_none_or(|by| by.to_lowercase() != a.to_lowercase());
    let line = |s: &Song| Top { title: s.title.clone(), artist: some(s.artist_line()).filter(other) };
    most_played(songs, shows).into_iter().map(line).collect()
}

/// Letters and digits of any script, spaces and `. _ -`; 80 of them at most.
pub fn file_name(name: &str) -> String {
    let kept: String = name.chars().filter(|c| c.is_alphanumeric() || " ._-".contains(*c)).collect();
    let short: String = kept.trim().chars().take(80).collect();
    let short = short.trim_end();
    format!("{}.png", if short.is_empty() { "Seidr" } else { short })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_file_is_called() {
        assert_eq!(file_name(&named("?", "AC/DC")), "- ACDC.png");
        assert_eq!(file_name("???"), "Seidr.png");
        assert_eq!(file_name("Þú ert… 日本語_1.0-b"), "Þú ert 日本語_1.0-b.png");
        assert_eq!(file_name(&"é".repeat(200)).chars().count(), 84);
    }

    #[test]
    fn a_song_says_what_it_knows() {
        let s = Song { title: "T".into(), artist: Some("A".into()), album: Some("L".into()), ..Song::default() };
        let card = Card::song(&s);
        assert_eq!((card.line.as_deref(), card.facts.as_deref(), card.name.as_str()), (Some("A"), Some("L"), "T - A"));
        assert_eq!(Card::song(&Song { year: Some(2001), ..s }).facts.as_deref(), Some("L · 2001"));
        assert_eq!(Card::song(&Song { title: "T".into(), ..Song::default() }).facts, None);
    }

    /// `TopSongsTest.kt`; the rest of it is beside [`most_played`].
    #[test]
    fn an_albums_own_artist_is_left_out() {
        let song = |id: &str, plays, artist: &str| Song {
            id: id.into(),
            title: id.into(),
            play_count: Some(plays),
            artist: Some(artist.into()),
            ..Song::default()
        };
        let songs = [song("a", 3, "The Band"), song("b", 2, "the band"), song("c", 1, "The Band feat. A Guest")];
        let artists = |by| top(&songs, by, |_| true).into_iter().map(|t| t.artist).collect::<Vec<_>>();
        assert_eq!(artists(Some("The Band")), [None, None, Some("The Band feat. A Guest".into())]);
        assert_eq!(artists(None)[0].as_deref(), Some("The Band"));
        assert!(top(&songs, None, |id| id != "a").is_empty());
    }
}
