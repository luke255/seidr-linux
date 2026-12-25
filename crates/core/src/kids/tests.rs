//! Android's KidRulesTest.

use super::*;
use crate::server::model::ArtistRef;

fn song(id: &str) -> Song {
    song_by(id, &format!("al-{id}"), &format!("ar-{id}"))
}

fn song_by(id: &str, album: &str, artist: &str) -> Song {
    Song {
        id: id.into(),
        title: format!("Title {id}"),
        album_id: Some(album.into()),
        artist_id: Some(artist.into()),
        cover_art: Some(format!("mf-{id}")),
        ..Song::default()
    }
}

fn kid_song(id: &str, album: &str, artist: &str) -> KidSong {
    KidSong { id: id.into(), album_id: Some(album.into()), artist_ids: vec![artist.into()] }
}

fn rules() -> KidRules {
    KidRules::new(KidLists {
        approved: vec![kid_song("ok", "al-1", "ar-1")],
        titles: vec![kid_song("t", "al-2", "ar-2")],
        art: vec![kid_song("a", "al-3", "ar-3")],
        playlist_ids: vec!["pl-approved".into()],
        ..KidLists::default()
    })
}

fn album(id: &str, cover: &str) -> Album {
    Album { id: id.into(), cover_art: Some(cover.into()), ..Album::default() }
}

fn artist(id: &str) -> Artist {
    Artist { id: id.into(), cover_art: Some("pic".into()), ..Artist::default() }
}

fn playlist(id: &str, name: &str) -> Playlist {
    Playlist { id: id.into(), name: name.into(), cover_art: Some(format!("pl-{id}_0060")), ..Playlist::default() }
}

#[test]
fn approved_songs_play_with_title_and_art() {
    assert!(rules().playable("ok"));
    assert_eq!(rules().song(song("ok")), Some(song("ok")));
}

#[test]
fn safe_titles_and_safe_art_show_just_that_disabled() {
    let t = rules().song(song("t")).expect("shows");
    assert!(!rules().playable("t") && t.locked);
    assert_eq!((t.title.as_str(), t.cover_art), ("Title t", None));
    let a = rules().song(song("a")).expect("shows");
    assert!(a.locked && title_hidden(&a));
    assert_eq!(a.cover_art.as_deref(), Some("mf-a"));
}

#[test]
fn songs_on_no_list_dont_show_at_all() {
    assert!(rules().song(song("x")).is_none() && !rules().playable("x"));
}

#[test]
fn a_song_someones_listening_to_shows_but_says_nothing_it_shouldnt() {
    let r = rules();
    assert_eq!(r.heard(&song("ok")), song("ok"));
    assert_eq!(Some(r.heard(&song("t"))), r.song(song("t")));
    let rude = |s: &str| Some(s.to_owned());
    let x = Song {
        album: rude("Rude"),
        artist: rude("Ruder"),
        display_artist: rude("Ruder"),
        artists: vec![ArtistRef { id: rude("ar-x"), name: "Ruder".into() }],
        ..song("x")
    };
    let nothing = Song { id: "x".into(), title: HIDDEN_TITLE.into(), locked: true, ..Song::default() };
    assert_eq!(r.heard(&x), nothing);
    let known = r.heard(&Song { album: rude("Album"), artist: rude("Artist"), ..song_by("y", "al-1", "ar-1") });
    let shown = [known.album, known.album_id, known.artist, known.artist_id].map(Option::unwrap);
    assert_eq!(shown, ["Album", "al-1", "Artist", "ar-1"]);
    assert!(known.locked && known.cover_art.is_none());
    assert_eq!(KidRules::default().heard(&song("ok")).title, HIDDEN_TITLE);
}

// SHR-131
#[test]
fn a_queue_someone_else_has_says_nothing_of_whats_on_no_list() {
    let entry = |id: &str| QueueEntry {
        artist: "Ruder".into(),
        album: "Rude".into(),
        album_id: Some("al-9".into()),
        artist_id: Some("ar-9".into()),
        cover_art: Some("mf-x".into()),
        ctx_art: Some("pl-x".into()),
        by: Some("bob".into()),
        ..QueueEntry::new(format!("{id}|1"), id, "Rude title")
    };
    assert_eq!(rules().queued(entry("ok")), entry("ok"));
    let hidden = QueueEntry { by: Some("bob".into()), ..QueueEntry::new("x|1", "x", HIDDEN_TITLE) };
    assert_eq!(rules().queued(entry("x")), hidden);
    let title = QueueEntry { title: "Rude title".into(), artist: "Ruder".into(), album: "Rude".into(), ..hidden };
    assert_eq!(rules().queued(entry("t")), QueueEntry { key: "t|1".into(), song_id: "t".into(), ..title });
    let art = rules().queued(entry("a"));
    assert_eq!((art.title.as_str(), art.cover_art.as_deref(), art.album_id), (HIDDEN_TITLE, Some("mf-x"), None));
}

#[test]
fn no_lists_means_nothing_shows_or_plays() {
    let none = KidRules::default();
    assert!(none.song(song("ok")).is_none() && !none.playable("ok") && !none.cover_allowed("mf-ok"));
    assert!(none.albums(vec![album("al-1", "c")]).is_empty() && none.artists(vec![artist("ar-1")]).is_empty());
}

#[test]
fn albums_show_while_a_song_does_with_art_only_if_thats_safe() {
    let all = vec![album("al-1", "c1"), album("al-2", "c2"), album("al-3", "c3"), album("al-9", "c9")];
    let shown: Vec<_> = rules().albums(all).into_iter().map(|a| (a.id, a.cover_art)).collect();
    let some = |s: &str| Some(s.to_owned());
    assert_eq!(shown, [("al-1".into(), some("c1")), ("al-2".into(), None), ("al-3".into(), some("c3"))]);
}

#[test]
fn an_albums_songs_are_filtered_and_its_counts_stay() {
    let songs = vec![song_by("ok", "al-1", "ar-1"), song_by("x", "al-1", "ar-1")];
    let a = rules().album(Album { song_count: 2, duration: 300, song: songs, ..album("al-1", "c") }).expect("shows");
    assert_eq!((a.song.len(), a.song[0].id.as_str(), a.song_count, a.duration), (1, "ok", 2, 300));
}

#[test]
fn artists_show_without_pictures_and_only_with_albums_that_show() {
    let a = Artist { album: vec![album("al-1", "c"), album("al-9", "c")], ..artist("ar-1") };
    let a = rules().artist(a).expect("shows");
    assert_eq!((a.cover_art, a.album.len()), (None, 1));
    assert!(rules().artist(artist("ar-9")).is_none());
}

#[test]
fn playlists_show_filtered_and_the_kids_lists_never_do() {
    let p = Playlist { song_count: 2, entry: vec![song("ok"), song("x")], ..playlist("p", "Anyone's") };
    let p = rules().playlist(p).expect("shows");
    assert_eq!((p.entry.len(), p.song_count, p.cover_art), (1, 2, None));
    for name in [APPROVED, SAFE_TITLES, SAFE_ART] {
        assert!(rules().playlist(playlist("k", name)).is_none());
    }
}

#[test]
fn only_the_grown_ups_with_the_exact_name_are_trusted() {
    let p = |name: &str, owner: Option<&str>| Playlist { owner: owner.map(str::to_owned), ..playlist("1", name) };
    assert!(trusted(&p(APPROVED, Some("Luke")), APPROVED, "luke"));
    assert!(!trusted(&p(APPROVED, Some("kid")), APPROVED, "luke"));
    assert!(!trusted(&p("seidr: kids approved", Some("luke")), APPROVED, "luke"));
    assert!(!trusted(&p(APPROVED, None), APPROVED, "luke"));
}

#[test]
fn search_results_are_filtered() {
    let r = rules().search(SearchResult {
        artist: vec![artist("ar-1"), artist("ar-9")],
        album: vec![album("al-2", "c"), album("al-9", "c")],
        song: vec![song("x"), song("t")],
    });
    assert_eq!((r.artist.len(), r.album.len(), r.song.len()), (1, 1, 1));
    assert_eq!((&*r.artist[0].id, &*r.album[0].id, &*r.song[0].id), ("ar-1", "al-2", "t"));
}

#[test]
fn covers_only_where_the_art_would_show() {
    let r = KidRules::new(KidLists { pictures: vec!["p".into()], ..rules().lists().clone() });
    for yes in ["mf-ok", "mf-a_5f2c", "al-al-1_a4609b56", "al-al-3", "dc-al-1:1", "pl-p_0060"] {
        assert!(r.cover_allowed(yes), "{yes}");
    }
    let no =
        ["mf-t", "mf-x", "al-al-2", "ar-ar-1_1a18", "pl-pl-approved_0060", "pl-q_0060", "ok", "dc-al-2:1", "", "åäö"];
    for no in no {
        assert!(!r.cover_allowed(no), "{no}");
    }
    assert_eq!(r.playlist(playlist("p", "Car songs")).and_then(|p| p.cover_art).as_deref(), Some("pl-p_0060"));
    assert_eq!(r.playlist(playlist("q", "Mine")).and_then(|p| p.cover_art), None);
}

#[test]
fn fetched_again_the_same_lists_are_the_same_rules() {
    let versions = [("a".to_owned(), "2".to_owned())].into();
    let again = KidRules::new(KidLists { versions, ..rules().lists().clone() });
    assert!(rules().same_as(&again) && !rules().same_as(&KidRules::default()));
}
