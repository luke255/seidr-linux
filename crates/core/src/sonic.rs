//! What's made of the server's word on which songs sound alike (OpenSubsonic's `sonicSimilarity`: Navidrome with a plugin
//! for it, such as AudioMuse-AI's). Android's `SonicRules`. Its answers are used as they come: never shuffled, sampled or
//! mixed with one another.

use std::collections::HashSet;

use crate::server::model::{Artist, Song};

pub const EXTENSION: &str = "sonicSimilarity";
/// How many songs a radio is. A kid's asks for more, as most won't be approved.
pub const RADIO: usize = 50;
pub const RADIO_KID: usize = 200;
/// How many songs a journey is at most, both ends included.
pub const JOURNEY: usize = 25;

fn once(songs: impl IntoIterator<Item = Song>) -> Vec<Song> {
    let mut seen = HashSet::new();
    songs.into_iter().filter(|s| !s.locked && seen.insert(s.id.clone())).collect()
}

/// `from`, then what sounds like it, in the server's order. Empty if there's nothing but `from`.
pub fn radio(from: &Song, similar: Vec<Song>) -> Vec<Song> {
    let mut all = once(std::iter::once(from.clone()).chain(similar));
    all.truncate(RADIO);
    if all.len() > 1 { all } else { vec![] }
}

/// The way the server found, or nothing if there's none between its two ends.
pub fn journey(path: Vec<Song>) -> Vec<Song> {
    let all = once(path);
    if all.len() > 2 { all } else { vec![] }
}

/// Navidrome can name an artist twice.
pub fn artists(of: &str, similar: Vec<Artist>) -> Vec<Artist> {
    let mut seen = HashSet::from([String::new(), of.to_owned()]);
    similar.into_iter().filter(|a| seen.insert(a.id.clone())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn songs(ids: &str) -> Vec<Song> {
        ids.chars().map(|c| Song { id: c.into(), ..Song::default() }).collect()
    }

    fn ids(songs: &[Song]) -> String {
        songs.iter().map(|s| s.id.as_str()).collect()
    }

    #[test]
    fn a_radio_is_the_song_then_the_servers_list_in_its_order() {
        let a = &songs("a")[0];
        assert_eq!(ids(&radio(a, songs("dcb"))), "adcb");
        assert_eq!(ids(&radio(a, songs("dadc"))), "adc", "said twice, or the song itself: once is enough");
        assert_eq!(ids(&radio(a, songs("a"))) + &ids(&radio(a, vec![])), "");
    }

    #[test]
    fn a_radio_leaves_out_what_a_kid_cant_play_and_stops_at_its_length() {
        let mut list = songs("bcd");
        list[1].locked = true;
        assert_eq!(ids(&radio(&songs("a")[0], list)), "abd");
        let many = (0..300).map(|i| Song { id: format!("s{i}"), ..Song::default() }).collect();
        assert_eq!(radio(&songs("a")[0], many).len(), RADIO);
    }

    #[test]
    fn a_journey_is_the_servers_way_if_theres_anything_on_it() {
        assert_eq!(ids(&journey(songs("axyb"))), "axyb");
        assert_eq!(ids(&journey(songs("ab"))), "");
    }

    #[test]
    fn an_artist_named_twice_shows_once_and_never_as_like_themselves() {
        let list = ["d", "s", "a", "d", ""].map(|id| Artist { id: id.into(), ..Artist::default() });
        let shown: Vec<_> = artists("a", list.to_vec()).into_iter().map(|a| a.id).collect();
        assert_eq!(shown, ["d", "s"]);
    }
}
