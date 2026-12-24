//! Navidrome's cover ids, which change whenever the album or playlist they're of does.

use crate::server::model::Song;

/// Without the stamp of when it changed: `al-4svs_aaf57efc` is `al-4svs`. A disc's (`dc-<album>:<disc>`) is its album's.
/// Other servers' ids are left as they are.
pub fn stable(id: &str) -> String {
    let id = match id.rsplit_once('_') {
        Some((start, stamp)) if stamp.len() >= 8 && stamp.bytes().all(|b| b.is_ascii_hexdigit()) => start,
        _ => id,
    };
    match id.strip_prefix("dc-") {
        Some(disc) => format!("al-{}", disc.split(':').next().unwrap_or(disc)),
        None => id.to_owned(),
    }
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
