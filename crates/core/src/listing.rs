//! What a listing of the playlists says has changed. Nothing here decides a deletion.

use std::collections::HashMap;

use crate::names;
use crate::server::model::Playlist;

/// Playlists that differ between two listings, and any added or gone. A smart one's `changed` moves on every read, so
/// only its name and size count.
pub fn changed(before: &[Playlist], after: &[Playlist]) -> Vec<String> {
    let old: HashMap<_, _> = before.iter().map(|p| (&p.id, p)).collect();
    let now: HashMap<_, _> = after.iter().map(|p| (&p.id, p)).collect();
    let gone = before.iter().filter(|p| !now.contains_key(&p.id));
    let moved = after.iter().filter(|b| match old.get(&b.id) {
        None => true,
        Some(a) if (&a.name, a.song_count, a.duration) != (&b.name, b.song_count, b.duration) => true,
        Some(_) if b.readonly => false,
        Some(a) => (&a.changed, a.public, &a.cover_art) != (&b.changed, b.public, &b.cover_art),
    });
    // Our own lists change with every song someone plays, which is nothing to reload for.
    moved.chain(gone).filter(|p| !names::is_hidden(&p.name)).map(|p| p.id.clone()).collect()
}

/// A playlist just fetched whole isn't as the listing has it, so the listing's counts are out of date.
pub fn out_of_date(listing: &[Playlist], fresh: &Playlist) -> bool {
    !fresh.readonly && listing.iter().find(|p| p.id == fresh.id).is_none_or(|p| p.changed != fresh.changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(id: &str) -> Playlist {
        Playlist {
            id: id.into(),
            name: id.into(),
            song_count: 3,
            duration: 300,
            changed: Some("t1".into()),
            ..Playlist::default()
        }
    }

    fn at(mut p: Playlist, changed: &str) -> Playlist {
        p.changed = Some(changed.into());
        p
    }

    fn songs(mut p: Playlist, n: u32) -> Playlist {
        (p.song_count, p.duration) = (n, n * 100);
        p
    }

    fn smart(mut p: Playlist) -> Playlist {
        p.readonly = true;
        p
    }

    fn named(mut p: Playlist, name: &str) -> Playlist {
        p.name = name.into();
        p
    }

    // Android's PlaylistChangesTest.
    #[test]
    fn an_unchanged_listing_announces_nothing() {
        assert!(changed(&[p("a"), p("b")], &[p("a"), p("b")]).is_empty());
    }

    #[test]
    fn an_edit_moves_changed_or_the_count() {
        assert_eq!(changed(&[p("a"), p("b")], &[at(songs(p("a"), 2), "t2"), p("b")]), ["a"]);
        // A reorder keeps the count; only `changed` moves.
        assert_eq!(changed(&[p("a"), p("b")], &[p("a"), at(p("b"), "t2")]), ["b"]);
        assert_eq!(changed(&[p("a")], &[named(p("a"), "Renamed")]), ["a"]);
    }

    #[test]
    fn made_and_deleted_ones_count() {
        let mut ids = changed(&[p("a"), p("b")], &[p("a"), p("c")]);
        ids.sort();
        assert_eq!(ids, ["b", "c"]);
    }

    #[test]
    fn smart_playlists_ignore_changed_but_not_their_songs() {
        assert!(changed(&[smart(p("s"))], &[smart(at(p("s"), "t9"))]).is_empty());
        assert_eq!(changed(&[smart(p("s"))], &[smart(at(songs(p("s"), 4), "t9"))]), ["s"]);
    }

    // Not in Android's test.
    #[test]
    fn sharing_and_pictures_count_too() {
        let mut shared = p("a");
        shared.public = true;
        assert_eq!(changed(&[p("a")], &[shared]), ["a"]);
        let mut pictured = p("a");
        pictured.cover_art = Some("pl-a_1".into());
        assert_eq!(changed(&[p("a")], &[pictured]), ["a"]);
    }

    #[test]
    fn our_own_lists_never_count() {
        let (a, b) = (named(p("l"), names::LISTENING), named(p("q"), names::QUEUE));
        assert!(changed(&[a.clone(), b], &[at(songs(a, 9), "t2")]).is_empty());
    }

    #[test]
    fn a_fresh_page_shows_a_stale_listing() {
        let listing = [p("a"), smart(p("s"))];
        assert!(!out_of_date(&listing, &p("a")));
        assert!(out_of_date(&listing, &at(p("a"), "t2")));
        assert!(out_of_date(&listing, &p("new")));
        assert!(!out_of_date(&listing, &smart(at(p("s"), "t2"))));
    }
}
