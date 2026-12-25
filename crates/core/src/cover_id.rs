//! Navidrome's cover ids, which change whenever the album or playlist they're of does.

use crate::server::model::Song;

/// Without the stamp of when it changed: `al-4svs_aaf57efc` is `al-4svs`. A disc's (`dc-<album>:<disc>`) is its album's.
/// Other servers' ids are left as they are.
pub fn stable(id: &str) -> String {
    let id = unstamped(id).unwrap_or(id);
    let disc = || {
        let (album, n) = id.strip_prefix("dc-")?.split_once([':', '_'])?;
        let ok = |s: &str, good: fn(&u8) -> bool| !s.is_empty() && s.bytes().all(|b| good(&b));
        (ok(album, u8::is_ascii_alphanumeric) && ok(n, u8::is_ascii_digit)).then(|| format!("al-{album}"))
    };
    disc().unwrap_or_else(|| id.to_owned())
}

fn unstamped(id: &str) -> Option<&str> {
    let (rest, stamp) = id.rsplit_once('_')?;
    let hex = stamp.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    (stamp.len() >= 8 && hex).then_some(rest)
}

/// It names one version of its picture, so a saved copy never goes stale.
pub fn is_stamped(id: &str) -> bool {
    unstamped(id).is_some()
}

/// The album's own cover, for a song whose cover is its own (art in the file): the album's page asks for that one.
pub fn album_of(song_cover: Option<&str>, album: Option<&str>) -> Option<String> {
    song_cover?.starts_with("mf-").then(|| album.map(|a| format!("al-{a}")))?
}

/// The same picture, or a newer one of the same thing: what's showing can stay until it's in.
pub fn same(a: &str, b: &str) -> bool {
    a == b || stable(a) == stable(b)
}

/// The covers of a playlist with no picture of its own: four different ones, one from each album, or just the one.
pub fn mosaic(songs: &[Song], server: Option<&str>) -> Vec<String> {
    let (mut albums, mut covers) = (vec![], Vec::<String>::new());
    for s in songs {
        if albums.contains(&&s.album_id) {
            continue;
        }
        albums.push(&s.album_id);
        if let Some(c) = s.cover_art.as_ref().filter(|c| !covers.contains(c)) {
            covers.push(c.clone());
        }
        if covers.len() == 4 {
            return covers;
        }
    }
    covers.truncate(1);
    if covers.is_empty() { server.map(str::to_owned).into_iter().collect() } else { covers }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_mean_what_android_takes_them_for() {
        let all: serde_json::Value =
            serde_json::from_str(include_str!("../../../vectors/library/covers.json")).expect("JSON");
        for c in all["cases"].as_array().expect("cases") {
            let Some(id) = c["in"].as_str() else {
                assert_eq!(album_of(c["in"][0].as_str(), c["in"][1].as_str()).as_deref(), c["out"].as_str(), "{c}");
                continue;
            };
            assert_eq!(is_stamped(id), c["versioned"].as_bool().expect("a bool"), "{c}");
            // Android leaves the disc on a stamped one, so an album's saved cover isn't found for it.
            let want = if id == "dc-4gH2:12_65a1b2c3" { "al-4gH2" } else { c["stable"].as_str().expect("text") };
            assert_eq!(stable(id), want, "{c}");
        }
    }

    #[test]
    fn a_stamp_comes_off() {
        for (id, stays) in [
            ("al-4svsSu8UW3XBHtB3ALK03f_aaf57efc43e57651", "al-4svsSu8UW3XBHtB3ALK03f"),
            ("pl-abc_65f1a2b3", "pl-abc"),
            ("dc-album1:2_65f1a2b3", "al-album1"),
            ("al-abc_short", "al-abc_short"),
            ("some-id", "some-id"),
        ] {
            assert_eq!(stable(id), stays);
        }
        assert!(same("pl-a_65f1a2b3", "pl-a_65f1a2b4") && !same("pl-a_65f1a2b3", "pl-b_65f1a2b3"));
    }

    #[test]
    fn a_mosaic_is_of_four_albums_or_it_is_one_cover() {
        let song = |album: &str, cover: &str| Song {
            album_id: Some(album.into()),
            cover_art: Some(cover.into()),
            ..Song::default()
        };
        let mut songs = vec![song("1", "a"), song("1", "b"), song("2", "c"), song("3", "d")];
        assert_eq!(mosaic(&songs, Some("pl")), ["a"]);
        songs.push(song("4", "e"));
        assert_eq!(mosaic(&songs, Some("pl")), ["a", "c", "d", "e"]);
        assert_eq!(mosaic(&[], Some("pl")), ["pl"]);
    }
}
