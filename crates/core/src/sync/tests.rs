//! Android's SyncPlannerTest, SyncEngineTest, SharedPoolTest and EditResolverTest, case by case and by name, then its
//! recorded answers (`vectors/library`), then what this one does better.

use serde_json::Value;

use super::edits::{Whole, move_song, remove_index, reorder, undo_add, undo_remove};
use super::planner::{FilePlan, diff_claims, is_trustworthy, plan_files};
use super::testing::*;
use super::*;

/// Every test there: its file, its name, and ours. `scripts/sync-ported.py` compares this with Android's source;
/// [`every_ported_test_is_here`] checks that ours exist.
const PORTED: &str = include_str!("ported.tsv");

#[test]
fn every_ported_test_is_here() {
    let here = include_str!("tests.rs");
    let mut count = std::collections::BTreeMap::new();
    let mut ours = std::collections::HashSet::new();
    for line in PORTED.lines().skip(1) {
        let [file, _, name] = line.split('\t').collect::<Vec<_>>()[..] else { panic!("{line}") };
        assert!(here.contains(&format!("#[test]\nfn {name}() {{")), "{name} isn't a test here");
        assert!(ours.insert(name), "{name} stands for two");
        *count.entry(file).or_insert(0) += 1;
    }
    let want = [("EditResolverTest", 10), ("SharedPoolTest", 4), ("SyncEngineTest", 41), ("SyncPlannerTest", 5)];
    assert_eq!(count.into_iter().collect::<Vec<_>>(), want);
}

fn strings(ids: &str) -> Vec<String> {
    ids.split_whitespace().map(String::from).collect()
}

fn sorted(l: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut l: Vec<String> = l.into_iter().collect();
    l.sort();
    l
}

fn ids(l: &[ServerTrack]) -> Vec<&str> {
    l.iter().map(|t| t.id.as_str()).collect()
}

// --- SyncPlannerTest ---------------------------------------------------------------------------------------------------

/// A row for a file: done or waiting.
fn row(id: &str, done: bool, size: i64, suffix: &str) -> Download {
    let mut d = Download::queued(&sized(id, size, suffix), 0);
    if done {
        d.state = DownloadState::Done;
    }
    d
}

fn sized(id: &str, size: i64, suffix: &str) -> ServerTrack {
    ServerTrack { size, suffix: suffix.into(), ..track(id) }
}

fn deletes(plan: &FilePlan) -> Vec<&str> {
    plan.delete.iter().map(Doomed::track).collect()
}

#[test]
fn diff_adds_new_and_removes_gone() {
    let (add, remove) = diff_claims(["a", "b", "b", "c"], &set("c d"));
    assert_eq!(add, ["a".to_string(), "b".into()].into());
    assert_eq!(remove, ["d".to_string()].into());
}

#[test]
fn trust_rules() {
    assert!(is_trustworthy(3, Some(3), 3, false));
    assert!(!is_trustworthy(2, Some(3), 3, false), "count mismatch");
    assert!(!is_trustworthy(0, None, 3, false), "unconfirmed empty");
    assert!(is_trustworthy(0, Some(0), 3, true), "confirmed empty");
    assert!(is_trustworthy(0, Some(0), 0, false), "empty with no claims");
}

#[test]
fn file_plan_never_deletes_claimed_or_protected_files() {
    let rows = [("a", true), ("x", true), ("y", false), ("z", true)].map(|(id, done)| row(id, done, 1000, "flac"));
    let plan = plan_files("main", &set("a b"), &rows, &tracks("b a"), &set("z"));
    assert_eq!(deletes(&plan), ["x", "y"]);
    assert_eq!(plan.deferred, ["z"]);
    assert_eq!(ids(&plan.queue), ["b"]);
    assert!(plan.redownload.is_empty());
}

#[test]
fn suffix_comparison_ignores_case_and_zero_size_is_unknown() {
    let plan = plan_files("main", &set("a"), &[row("a", true, 1000, "FLAC")], &[sized("a", 0, "flac")], &set(""));
    assert!(plan.redownload.is_empty());
}

#[test]
fn a_queued_row_with_a_stale_size_is_re_queued_with_the_servers() {
    let plan = plan_files("main", &set("a"), &[row("a", false, 1000, "flac")], &[sized("a", 2000, "flac")], &set(""));
    assert_eq!(plan.redownload.iter().map(|t| t.size).collect::<Vec<_>>(), [2000]);
}

// --- SyncEngineTest ----------------------------------------------------------------------------------------------------

type Engine = SyncEngine<Login, FakeStore, FakeAround>;

/// Luke's account on a made-up server.
struct Desk {
    server: FakeServer,
    home: FakeHome,
    store: FakeStore,
    disk: FakeFiles,
    files: Files<FakeFiles>,
    around: FakeAround,
    engine: Engine,
}

impl Desk {
    fn new() -> Desk {
        let (server, home, disk) = (FakeServer::default(), FakeHome::default(), FakeFiles::default());
        let around = FakeAround::default();
        let engine = SyncEngine::new(server.login("luke"), home.account("luke", "main"), around.clone());
        let store = home.account("luke", "main");
        Desk { server, home, store, files: Files::new(disk.clone()), disk, around, engine }
    }

    fn playlist(&self, id: &str, songs: &str) {
        self.server.now().playlist(id, songs);
    }

    fn album(&self, id: &str, songs: &str) {
        self.server.now().albums.insert(id.into(), tracks(songs));
    }

    fn loved(&self, songs: &str) {
        self.server.now().starred.insert("luke".into(), tracks(songs));
    }

    fn hot(&self, songs: &str) {
        self.server.now().stock.insert(("luke".into(), "hot".into()), tracks(songs));
    }

    fn approve(&self, songs: &str) {
        self.server.now().approved.insert("luke".into(), set(songs));
    }

    fn edit(&self, id: &str, f: impl FnOnce(&mut Vec<ServerTrack>)) {
        self.server.now().edit(id, f);
    }

    /// Switches Download on, by source id.
    fn enable(&self, sources: &str) {
        for s in sources.split_whitespace() {
            let (kind, id) = s.split_once(':').expect("type:id");
            self.store.switch_on(&Source::new(SourceType::of(kind), id, id)).expect("switched on");
        }
    }

    fn sync(&mut self) -> SyncReport {
        self.force("")
    }

    fn force(&mut self, sources: &str) -> SyncReport {
        run(self.engine.sync(&mut self.files, &set(sources))).expect("a store that works")
    }

    fn sync_and_download(&mut self) -> SyncReport {
        let r = self.sync();
        complete_all(&self.store);
        r
    }

    fn on_disk(&self) -> Vec<String> {
        sorted(on_disk(&self.store))
    }

    fn row(&self, id: &str) -> Download {
        self.store.downloads().expect("reads").into_iter().find(|d| d.track.id == id).expect("a row")
    }

    fn source(&self, id: &str) -> Option<Source> {
        self.store.sources().expect("reads").into_iter().find(|s| s.id == id)
    }

    fn calls(&self) -> Vec<String> {
        std::mem::take(&mut self.server.now().calls)
    }
}

/// With these switched on, synced and downloaded.
fn desk(sources: &str, set_up: impl FnOnce(&Desk)) -> Desk {
    let mut d = Desk::new();
    set_up(&d);
    d.enable(sources);
    d.sync_and_download();
    d.calls();
    d
}

fn without(id: &str) -> impl FnOnce(&mut Vec<ServerTrack>) {
    move |l| l.retain(|t| t.id != id)
}

fn with(id: &str) -> impl FnOnce(&mut Vec<ServerTrack>) {
    move |l| l.push(track(id))
}

#[test]
fn enabling_a_playlist_downloads_all_its_tracks() {
    let mut d = Desk::new();
    d.playlist("p", "a b c");
    d.enable("playlist:p");
    assert_eq!(d.sync_and_download().queued, 3);
    assert_eq!(d.on_disk(), ["a", "b", "c"]);
}

#[test]
fn tracks_added_on_the_server_download_automatically() {
    let mut d = desk("playlist:p", |d| d.playlist("p", "a"));
    d.edit("p", with("b"));
    d.sync_and_download();
    assert_eq!(d.on_disk(), ["a", "b"]);
}

#[test]
fn tracks_removed_on_the_server_are_deleted() {
    let mut d = desk("playlist:p", |d| d.playlist("p", "a b"));
    d.edit("p", without("b"));
    assert_eq!(d.sync_and_download().deleted, ["b"]);
    assert_eq!(d.disk.deleted(), ["b"]);
    assert_eq!(d.on_disk(), ["a"]);
}

#[test]
fn duplicate_songs_in_a_playlist_are_one_claim_and_one_file() {
    let mut d = Desk::new();
    d.playlist("p", "a a b");
    d.enable("playlist:p");
    assert_eq!(d.sync_and_download().queued, 2);
    d.edit("p", |l| drop(l.remove(0))); // One "a" left.
    d.sync_and_download();
    assert_eq!(d.on_disk(), ["a", "b"]);
    assert!(d.disk.deleted().is_empty());
}

#[test]
fn unchanged_timestamp_skips_the_full_fetch() {
    let mut d = desk("playlist:p", |d| d.playlist("p", "a"));
    let r = d.sync_and_download();
    assert_eq!(d.calls(), ["listing"]);
    assert_eq!(r.unchanged, ["playlist:p"]);
}

#[test]
fn a_day_old_fetch_is_redone_even_with_the_same_timestamp() {
    let mut d = desk("playlist:p", |d| d.playlist("p", "a"));
    d.around.wait(FULL_RECHECK_MS + 1);
    d.sync_and_download();
    assert_eq!(d.calls(), ["listing", "playlist:p"]);
}

#[test]
fn forced_source_is_fetched_even_when_unchanged() {
    let mut d = desk("playlist:p", |d| d.playlist("p", "a"));
    d.force("playlist:p");
    assert_eq!(d.calls(), ["listing", "playlist:p"]);
}

#[test]
fn size_or_suffix_change_triggers_a_re_download() {
    let mut d = desk("playlist:p", |d| d.playlist("p", "a b"));
    d.edit("p", |l| *l = vec![sized("a", 2000, "flac"), sized("b", 1000, "opus")]); // Re-tagged, and in another format.
    assert_eq!(d.sync().redownload, 2);
    // The old files stay, and keep playing, until the new ones replace them.
    assert!(d.disk.deleted().is_empty());
    let (a, b) = (d.row("a"), d.row("b"));
    assert_eq!((a.path.as_deref(), a.state, a.track.size), (Some("/music/a.flac"), DownloadState::Queued, 2000));
    assert_eq!((b.path.as_deref(), b.track.suffix.as_str()), (Some("/music/b.flac"), "opus"));
}

#[test]
fn a_track_dropped_mid_re_download_loses_its_old_file_too() {
    let mut d = desk("playlist:p", |d| d.playlist("p", "a b"));
    d.edit("p", |l| l[0].size = 2000);
    d.sync();
    d.edit("p", without("a"));
    d.sync();
    assert_eq!(d.disk.deleted(), ["a"]);
    assert_eq!(d.store.downloads().expect("reads").len(), 1);
}

#[test]
fn a_kept_file_takes_the_servers_new_cover_id_without_re_downloading() {
    let cover = |c: &str| {
        let c = Some(c.to_string());
        |l: &mut Vec<ServerTrack>| l[0].cover_art = c
    };
    let mut d = desk("playlist:p", |d| {
        d.playlist("p", "a");
        d.edit("p", cover("al-x_1"));
    });
    d.edit("p", cover("al-x_2"));
    assert_eq!(d.sync().redownload, 0);
    let a = d.row("a");
    assert_eq!((a.state, a.track.cover_art.as_deref()), (DownloadState::Done, Some("al-x_2")));
}

#[test]
fn a_downloaded_playlists_picture_follows_the_listing() {
    let mut d = desk("playlist:p", |d| d.playlist("p", "a"));
    d.server.now().playlists.get_mut("p").expect("p").cover_art = Some("pl-p_2".into());
    assert_eq!(d.sync().unchanged, ["playlist:p"]);
    assert_eq!(d.source("playlist:p").expect("p").cover_art.as_deref(), Some("pl-p_2"));
}

#[test]
fn turning_download_off_deletes_files_nothing_else_claims() {
    let mut d = desk("playlist:p playlist:q", |d| {
        d.playlist("p", "a b");
        d.playlist("q", "b");
    });
    d.server.now().offline = true;
    switch_off(&mut d.files, &d.store, "playlist:p", &d.around).expect("switched off"); // What the Download switch does.
    assert_eq!(d.on_disk(), ["b"]);
    assert_eq!(d.disk.deleted(), ["a"]);
    assert!(d.calls().is_empty());
}

#[test]
fn edge_1_track_removed_from_playlist_but_in_an_offline_album_stays() {
    let mut d = desk("playlist:p album:al", |d| {
        d.playlist("p", "a b");
        d.album("al", "b c");
    });
    d.edit("p", without("b"));
    assert!(d.sync_and_download().deleted.is_empty());
    assert_eq!(d.on_disk(), ["a", "b", "c"]);
}

#[test]
fn edge_2_playlist_deleted_on_the_server_drops_source_claims_and_unclaimed_files() {
    let mut d = desk("playlist:p playlist:q", |d| {
        d.playlist("p", "a b");
        d.playlist("q", "b");
    });
    d.server.now().playlists.remove("p");
    let r = d.sync_and_download();
    assert_eq!(r.gone, ["playlist:p"]);
    assert_eq!(d.source("playlist:p"), None);
    assert_eq!(r.deleted, ["a"]);
    assert_eq!(d.on_disk(), ["b"]);
}

#[test]
fn edge_3_track_deleted_from_the_library_loses_its_claims_and_file() {
    let mut d = desk("playlist:p playlist:p2 album:al starred:starred", |d| {
        d.playlist("p", "a b");
        d.album("al", "b c");
        d.playlist("p2", "b");
        d.loved("b");
    });
    d.server.now().delete_song("b");
    assert_eq!(d.sync_and_download().deleted, ["b"]);
    assert_eq!(d.on_disk(), ["a", "c"]);
}

#[test]
fn edge_4_removed_track_that_is_playing_finishes_then_gets_deleted() {
    let mut d = desk("playlist:p", |d| d.playlist("p", "a b"));
    d.around.play("b");
    d.edit("p", without("b"));
    assert_eq!(d.sync_and_download().deferred, ["b"]);
    assert!(d.disk.deleted().is_empty());
    assert_eq!(d.on_disk(), ["a", "b"]);
    // The next song; the sweep run on the change takes it.
    d.around.play("a");
    assert_eq!(d.engine.sweep(&mut d.files).expect("swept").deleted, ["b"]);
    assert_eq!(d.on_disk(), ["a"]);
}

#[test]
fn edge_5_claimed_files_are_never_evicted_whatever_happens_to_downloads() {
    // A full disk is the downloader's to handle. The engine's half is that nothing claimed is ever deleted.
    let mut d = Desk::new();
    d.playlist("p", "a b c");
    d.enable("playlist:p");
    d.sync();
    let a = Download { state: DownloadState::Done, path: Some("/a".into()), ..d.row("a") };
    let b = Download { state: DownloadState::Failed, error: Some("No space left".into()), ..d.row("b") };
    d.store.save_downloads(&[a, b]).expect("saves");
    for _ in 0..3 {
        d.sync();
    }
    assert!(d.disk.deleted().is_empty());
    assert_eq!(d.store.downloads().expect("reads").len(), 3);
    // Failed downloads get another go at the next whole pass.
    assert_eq!(d.row("b").state, DownloadState::Queued);
}

#[test]
fn edge_6_server_unreachable_deletes_nothing() {
    let mut d = desk("playlist:p playlist:p2 album:al starred:starred", |d| {
        d.playlist("p", "a b");
        d.album("al", "c");
        d.playlist("p2", "d");
        d.loved("e");
    });
    d.server.now().offline = true;
    let r = d.sync_and_download();
    assert_eq!(r.failed.len(), 4);
    assert!(r.deleted.is_empty() && d.disk.deleted().is_empty());
    assert_eq!(d.on_disk(), ["a", "b", "c", "d", "e"]);
    assert_eq!(d.store.sources().expect("reads").len(), 4);
}

// The safety rule.

#[test]
fn truncated_playlist_response_is_not_read_as_removals() {
    let mut d = desk("playlist:p", |d| d.playlist("p", "a b c"));
    d.edit("p", with("d"));
    d.server.now().lie("playlist:p", Lie::Cut(1));
    let r = d.sync_and_download();
    assert_eq!(r.failed["playlist:p"], "incomplete playlist response (1 of 4, listing 4)");
    assert!(d.disk.deleted().is_empty());
    assert_eq!(d.on_disk(), ["a", "b", "c"]);
}

#[test]
fn playlist_missing_from_listing_but_still_loadable_is_left_alone() {
    let mut d = desk("playlist:p", |d| d.playlist("p", "a"));
    d.server.now().lie("playlist:p", Lie::Unlisted);
    let r = d.sync_and_download();
    assert_eq!(r.failed["playlist:p"], "playlist missing from listing but still loads");
    assert!(d.source("playlist:p").is_some());
    assert_eq!(d.on_disk(), ["a"]);
}

#[test]
fn listing_failure_fails_every_playlist_without_deleting() {
    let mut d = desk("playlist:p", |d| d.playlist("p", "a"));
    d.server.now().offline = true;
    assert_eq!(d.sync().failed["playlist:p"], "playlist listing failed: unreachable");
    assert_eq!(d.on_disk(), ["a"]);
}

#[test]
fn a_playlist_emptied_on_the_server_is_mirrored_when_both_signals_agree() {
    let mut d = desk("playlist:p", |d| d.playlist("p", "a b"));
    d.edit("p", Vec::clear);
    assert_eq!(sorted(d.sync_and_download().deleted), ["a", "b"]);
    assert!(d.on_disk().is_empty());
    assert!(d.source("playlist:p").is_some());
}

#[test]
fn a_single_album_not_found_is_not_a_deletion() {
    let mut d = desk("album:al", |d| d.album("al", "a"));
    d.server.now().lie_once("album:al", Lie::NotFound);
    assert_eq!(d.sync_and_download().failed["album:al"], "album not-found was not repeatable");
    assert_eq!(d.on_disk(), ["a"]);
}

#[test]
fn album_confirmed_gone_is_removed() {
    let mut d = desk("album:al", |d| d.album("al", "a"));
    d.server.now().albums.clear();
    let r = d.sync_and_download();
    assert_eq!(r.gone, ["album:al"]);
    assert_eq!(r.deleted, ["a"]);
}

#[test]
fn album_returning_no_songs_is_not_trusted() {
    let mut d = desk("album:al", |d| d.album("al", "a"));
    d.album("al", "");
    assert_eq!(d.sync_and_download().failed["album:al"], "album returned no songs");
    assert_eq!(d.on_disk(), ["a"]);
}

#[test]
fn one_failing_source_doesnt_stop_the_others() {
    let mut d = desk("playlist:p album:al", |d| {
        d.playlist("p", "a");
        d.album("al", "b");
    });
    d.album("al", ""); // Not believed.
    d.edit("p", with("c"));
    assert!(d.sync_and_download().failed.contains_key("album:al"));
    assert_eq!(d.on_disk(), ["a", "b", "c"]);
}

#[test]
fn disabled_sources_are_not_synced() {
    let mut d = Desk::new();
    d.playlist("p", "a");
    let off = Source { enabled: false, ..Source::new(SourceType::Playlist, "p", "p") };
    d.store.switch_on(&off).expect("saved");
    assert_eq!(d.sync().queued, 0);
    assert!(d.calls().is_empty());
}

// Kids.

#[test]
fn a_kid_downloads_only_approved_tracks() {
    let d = desk("playlist:p", |d| {
        d.approve("a c");
        d.playlist("p", "a b c");
    });
    assert_eq!(d.on_disk(), ["a", "c"]);
}

#[test]
fn un_approving_deletes_the_file_even_when_the_playlist_is_unchanged() {
    let mut d = desk("playlist:p", |d| {
        d.approve("a b");
        d.playlist("p", "a b");
    });
    d.approve("a");
    assert_eq!(d.sync_and_download().deleted, ["b"]);
    assert_eq!(d.on_disk(), ["a"]);
}

#[test]
fn approving_downloads_it_even_when_the_playlist_is_unchanged() {
    let mut d = desk("playlist:p", |d| {
        d.approve("a");
        d.playlist("p", "a b");
    });
    d.approve("a b");
    d.sync_and_download();
    assert_eq!(d.on_disk(), ["a", "b"]);
}

#[test]
fn unreachable_kids_lists_change_nothing() {
    let mut d = desk("playlist:p", |d| {
        d.approve("a b");
        d.playlist("p", "a b");
    });
    d.server.now().lie("approved", Lie::Error);
    let r = d.sync_and_download();
    assert!(r.deleted.is_empty());
    assert_eq!(d.on_disk(), ["a", "b"]);
    assert_eq!(r.failed["playlist:p"], "kids' lists unavailable: HTTP 500");
    assert_eq!(d.calls(), ["approved"]);
}

#[test]
fn an_un_approved_track_thats_playing_goes_once_its_finished() {
    let mut d = desk("playlist:p", |d| {
        d.approve("a b");
        d.playlist("p", "a b");
    });
    d.approve("a");
    d.around.play("b");
    d.sync_and_download();
    assert_eq!(d.on_disk(), ["a", "b"]);
    d.around.play("");
    d.engine.sweep(&mut d.files).expect("swept");
    assert_eq!(d.on_disk(), ["a"]);
}

// Loved.

#[test]
fn loved_list_empty_once_is_not_trusted() {
    let mut d = desk("starred:starred", |d| d.loved("a b"));
    d.server.now().lie_once(STARRED_ID, Lie::Empty); // The first answer's empty, the second isn't.
    assert_eq!(d.sync_and_download().failed[STARRED_ID], "loved list came back empty");
    assert_eq!(d.on_disk(), ["a", "b"]);
}

#[test]
fn loved_list_really_emptied_is_mirrored_after_confirmation() {
    let mut d = desk("starred:starred", |d| d.loved("a"));
    d.loved("");
    assert_eq!(d.sync_and_download().deleted, ["a"]);
    assert_eq!(d.calls(), [STARRED_ID, STARRED_ID]);
}

#[test]
fn loved_changes_are_diffed_every_pass() {
    let mut d = desk("starred:starred", |d| d.loved("a"));
    d.loved("b");
    assert_eq!(d.sync_and_download().deleted, ["a"]);
    assert_eq!(d.on_disk(), ["b"]);
}

#[test]
fn unloved_track_in_a_downloaded_playlist_stays() {
    let mut d = desk("playlist:p starred:starred", |d| {
        d.playlist("p", "a");
        d.loved("a b");
    });
    d.loved("b");
    assert!(d.sync_and_download().deleted.is_empty());
    assert_eq!(d.on_disk(), ["a", "b"]);
}

// The built-in playlists made from plays.

#[test]
fn a_built_in_playlists_songs_come_and_go_with_it() {
    let mut d = Desk::new();
    d.hot("a b");
    d.enable("stock:hot");
    assert_eq!(d.sync_and_download().queued, 2);
    d.hot("b c");
    assert_eq!(d.sync_and_download().deleted, ["a"]);
    assert_eq!(d.on_disk(), ["b", "c"]);
}

#[test]
fn an_empty_built_in_playlist_deletes_nothing_however_often_its_empty() {
    let mut d = desk("stock:hot", |d| d.hot("a b"));
    d.hot("");
    for _ in 0..3 {
        let r = d.sync_and_download();
        assert_eq!(r.unchanged, ["stock:hot"]);
        assert!(r.deleted.is_empty());
    }
    assert_eq!(d.on_disk(), ["a", "b"]);
    // Plays again: it follows them again.
    d.hot("b");
    assert_eq!(d.sync_and_download().deleted, ["a"]);
}

#[test]
fn a_built_in_playlist_that_cant_be_worked_out_keeps_its_downloads() {
    let mut d = desk("stock:hot", |d| d.hot("a"));
    d.server.now().stock.clear(); // The server lost its play log.
    assert_eq!(d.sync_and_download().failed["stock:hot"], "no play log");
    d.server.now().offline = true;
    assert_eq!(d.sync_and_download().failed["stock:hot"], "unreachable");
    assert_eq!(d.on_disk(), ["a"]);
    assert!(d.source("stock:hot").is_some());
}

#[test]
fn a_song_that_leaves_a_built_in_playlist_stays_while_something_else_claims_it() {
    let mut d = desk("playlist:p stock:hot", |d| {
        d.playlist("p", "a");
        d.hot("a b");
    });
    d.hot("c");
    assert_eq!(d.sync_and_download().deleted, ["b"]);
    assert_eq!(d.on_disk(), ["a", "c"]);
}

#[test]
fn a_kids_built_in_playlist_holds_only_approved_songs() {
    let d = desk("stock:hot", |d| {
        d.approve("b");
        d.hot("a b c");
    });
    assert_eq!(d.store.claims("stock:hot").expect("reads"), set("b"));
}

// --- SharedPoolTest ----------------------------------------------------------------------------------------------------

/// Two accounts on one server, sharing its files: each has an engine, and only its own claims to change.
struct Two {
    server: FakeServer,
    disk: FakeFiles,
    files: Files<FakeFiles>,
    luke: Engine,
    sam: Engine,
    lukes: FakeStore,
    sams: FakeStore,
}

impl Two {
    fn new(lukes: &str, sams: &str) -> Two {
        let (server, home, disk) = (FakeServer::default(), FakeHome::default(), FakeFiles::default());
        let engine = |who| SyncEngine::new(server.login(who), home.account(who, "main"), FakeAround::default());
        let (luke, sam) = (engine("luke"), engine("sam"));
        let account = |who, list: &str, songs: &str| {
            let store = home.account(who, "main");
            if !songs.is_empty() {
                server.now().playlist(list, songs);
                store.switch_on(&Source::new(SourceType::Playlist, list, list)).expect("switched on");
            }
            store
        };
        let (lukes, sams) = (account("luke", "l", lukes), account("sam", "s", sams));
        Two { server, files: Files::new(disk.clone()), disk, luke, sam, lukes, sams }
    }

    fn sync_luke(&mut self) -> SyncReport {
        run(self.luke.sync(&mut self.files, &set(""))).expect("synced")
    }

    fn sync_sam(&mut self) -> SyncReport {
        run(self.sam.sync(&mut self.files, &set(""))).expect("synced")
    }

    fn off(&mut self, lukes: bool) {
        let (store, list) = if lukes { (&self.lukes, "playlist:l") } else { (&self.sams, "playlist:s") };
        switch_off(&mut self.files, store, list, &FakeAround::default()).expect("switched off");
    }
}

#[test]
fn a_song_two_people_want_is_downloaded_once() {
    let mut t = Two::new("a b", "b c");
    assert_eq!(t.sync_luke().queued, 2);
    complete_all(&t.lukes);
    assert_eq!(t.sync_sam().queued, 1);
    complete_all(&t.lukes);
    assert_eq!(on_disk(&t.lukes), set("a b c"));
}

#[test]
fn one_person_letting_go_of_a_song_keeps_it_for_the_other() {
    let mut t = Two::new("a b", "b");
    t.sync_luke();
    t.sync_sam();
    complete_all(&t.lukes);
    t.server.now().edit("l", |l| *l = tracks("z"));
    t.sync_luke();
    assert_eq!(t.disk.deleted(), ["a"]);
    assert!(on_disk(&t.lukes).contains("b"));
}

#[test]
fn someone_signed_out_still_has_their_claims() {
    let mut t = Two::new("", "b");
    t.sync_sam();
    complete_all(&t.lukes);
    // Only Luke syncs from here on.
    t.sync_luke();
    assert!(t.disk.deleted().is_empty());
    assert_eq!(on_disk(&t.lukes), set("b"));
}

#[test]
fn the_last_one_out_takes_the_file() {
    let mut t = Two::new("a", "a");
    t.sync_luke();
    t.sync_sam();
    complete_all(&t.lukes);
    t.off(true);
    assert!(t.disk.deleted().is_empty());
    t.off(false);
    assert_eq!(t.disk.deleted(), ["a"]);
}

// --- EditResolverTest --------------------------------------------------------------------------------------------------

fn whole(l: Vec<String>) -> Whole {
    let tracks: Vec<ServerTrack> = l.iter().map(|id| track(id)).collect();
    let p = PlaylistFetch { name: "p".into(), changed: None, song_count: tracks.len(), tracks };
    Whole::of(Pretend(p)).expect("whole")
}

fn fresh(songs: &str) -> Whole {
    whole(strings(songs))
}

#[test]
fn remove_uses_the_hint_when_it_still_matches() {
    assert_eq!(remove_index(&fresh("a b a"), "a", Some(2)), Some(2));
}

#[test]
fn remove_finds_the_song_when_the_list_shifted() {
    // Somebody added a song at the top elsewhere, so "b" moved from 1 to 2.
    assert_eq!(remove_index(&fresh("x a b"), "b", Some(1)), Some(2));
}

#[test]
fn remove_picks_the_nearest_duplicate() {
    assert_eq!(remove_index(&fresh("a b c a"), "a", Some(4)), Some(3));
}

#[test]
fn remove_of_a_song_already_gone_is_dropped() {
    assert_eq!(remove_index(&fresh("a c"), "b", Some(1)), None);
}

#[test]
fn move_applies_only_to_the_list_the_user_saw() {
    assert_eq!(move_song(&fresh("a b c"), &strings("a b c"), 0, 2), Some(strings("b c a")));
    assert_eq!(move_song(&fresh("a b c d"), &strings("a b c"), 0, 2), None);
}

#[test]
fn reorder_rejects_a_changed_list_or_a_non_permutation() {
    let seen = strings("a b c");
    assert_eq!(reorder(&fresh("a b c"), &seen, strings("c a b")), Some(strings("c a b")));
    assert_eq!(reorder(&fresh("a b"), &seen, strings("c a b")), None);
    assert_eq!(reorder(&fresh("a b c"), &seen, strings("a a b")), None);
}

#[test]
fn undo_remove_puts_the_song_back_in_place() {
    assert_eq!(undo_remove(&fresh("a c b"), strings("a b c")), Some(strings("a b c")));
}

#[test]
fn undo_remove_leaves_it_on_the_end_if_something_else_changed() {
    assert_eq!(undo_remove(&fresh("a c d b"), strings("a b c")), None);
    assert_eq!(undo_remove(&fresh("a b c"), strings("a b c")), None);
}

#[test]
fn undo_add_takes_the_last_copy_off() {
    assert_eq!(undo_add(&fresh("a b c a"), &strings("a")), [3]);
    assert_eq!(undo_add(&fresh("a b a a"), &strings("a a")), [2, 3]);
    assert_eq!(undo_add(&fresh("x b c"), &strings("b c")), [1, 2]);
}

#[test]
fn undo_add_of_a_song_no_longer_there_removes_nothing() {
    assert!(undo_add(&fresh("a b"), &strings("c")).is_empty());
}

// --- Android's recorded answers ----------------------------------------------------------------------------------------

fn cases(file: &str) -> Vec<Value> {
    let v: Value = serde_json::from_str(file).expect("JSON");
    v["cases"].as_array().expect("cases").clone()
}

fn list(v: &Value) -> Vec<String> {
    v.as_array().expect("a list").iter().map(text).collect()
}

fn text(v: &Value) -> String {
    v.as_str().expect("text").into()
}

fn number(v: &Value) -> i64 {
    v.as_i64().expect("a number")
}

#[test]
fn plans_as_android_does() {
    let mut ran = 0;
    for c in cases(include_str!("../../../../vectors/library/sync.json")) {
        let (i, out) = (&c["in"], &c["out"]);
        match c["fn"].as_str().expect("fn") {
            "diffClaims" => {
                let current = list(&i["current"]).into_iter().collect();
                let (add, remove) = diff_claims(list(&i["server"]).iter().map(String::as_str), &current);
                assert_eq!((add.is_empty() && remove.is_empty()), out["isEmpty"], "{c}");
                assert_eq!(sorted(add), sorted(list(&out["add"])), "{c}");
                assert_eq!(sorted(remove), sorted(list(&out["remove"])), "{c}");
            }
            "isTrustworthy" => {
                let reported = i[1].as_u64().map(|n| n as usize);
                let (fetched, claims) = (number(&i[0]) as usize, number(&i[2]) as usize);
                assert_eq!(is_trustworthy(fetched, reported, claims, i[3] == true), *out, "{c}");
            }
            "planFiles" => {
                let all = |v: &Value| v.as_array().expect("a list").clone();
                let rows = all(&i["files"]);
                let rows: Vec<_> =
                    rows.iter().map(|f| row(&text(&f[0]), f[1] == true, number(&f[2]), &text(&f[3]))).collect();
                let known = all(&i["known"]);
                let known: Vec<_> = known.iter().map(|t| sized(&text(&t[0]), number(&t[1]), &text(&t[2]))).collect();
                let set = |v: &Value| list(v).into_iter().collect();
                let plan = plan_files("main", &set(&i["claimed"]), &rows, &known, &set(&i["protected"]));
                let ids = |l: &[ServerTrack]| sorted(l.iter().map(|t| t.id.clone()));
                assert_eq!(ids(&plan.queue), sorted(list(&out["queue"])), "{c}");
                assert_eq!(ids(&plan.redownload), sorted(list(&out["redownload"])), "{c}");
                assert_eq!(deletes(&plan), list(&out["delete"]), "{c}");
                assert_eq!(plan.deferred, list(&out["deferred"]), "{c}");
            }
            other => panic!("no {other} here"),
        }
        ran += 1;
    }
    assert_eq!(ran, 68);
}

#[test]
fn edits_as_android_does() {
    let mut ran = 0;
    for c in cases(include_str!("../../../../vectors/library/edits.json")) {
        let (i, out) = (&c["in"], &c["out"]);
        let fresh = whole(list(&i["fresh"]));
        let maybe = |l: Option<Vec<String>>| l.map_or(Value::Null, Value::from);
        let got = match c["fn"].as_str().expect("fn") {
            "removeIndex" => {
                remove_index(&fresh, &text(&i["song"]), i["hint"].as_i64()).map_or(Value::Null, Value::from)
            }
            "undoAdd" => Value::from(undo_add(&fresh, &list(&i["added"]))),
            // A position before the first can't be asked for here.
            "move" => match (i["from"].as_u64(), i["to"].as_u64()) {
                (Some(from), Some(to)) => maybe(move_song(&fresh, &list(&i["seen"]), from as usize, to as usize)),
                _ => Value::Null,
            },
            "reorder" => maybe(reorder(&fresh, &list(&i["seen"]), list(&i["desired"]))),
            "undoRemove" => maybe(undo_remove(&fresh, list(&i["before"]))),
            other => panic!("no {other} here"),
        };
        assert_eq!(got, *out, "{c}");
        ran += 1;
    }
    assert_eq!(ran, 34);
}

// --- Not tested on Android, or done better here ------------------------------------------------------------------------

#[test]
fn an_unknown_type_fails_and_keeps_what_it_has() {
    let mut d = desk("playlist:p", |d| d.playlist("p", "a"));
    // As a newer Seiðr would leave it.
    let zzz = Source { id: "playlist:p".into(), ..Source::new(SourceType::of("zzz"), "p", "p") };
    d.store.switch_on(&zzz).expect("saved");
    assert_eq!(d.sync().failed["playlist:p"], "unknown source type zzz");
    assert_eq!(d.on_disk(), ["a"]);
}

#[test]
fn a_playlist_listed_but_not_found_is_left_alone() {
    let mut d = desk("playlist:p", |d| d.playlist("p", "a"));
    d.edit("p", with("b"));
    d.server.now().lie("playlist:p", Lie::NotFound);
    assert_eq!(d.sync().failed["playlist:p"], "playlist listed but not found");
    assert_eq!(d.on_disk(), ["a"]);
}

#[test]
fn a_playlist_emptied_by_one_signal_alone_is_left_alone() {
    let mut d = desk("playlist:p", |d| d.playlist("p", "a"));
    d.server.now().lie("playlist:p", Lie::Empty);
    assert_eq!(d.force("playlist:p").failed["playlist:p"], "incomplete playlist response (0 of 0, listing 1)");
    d.server.now().lie("playlist:p", Lie::ListedEmpty);
    assert_eq!(d.force("playlist:p").ok, ["playlist:p"]);
    assert_eq!(d.on_disk(), ["a"]);
}

#[test]
fn an_empty_playlist_can_be_switched_on() {
    let mut d = Desk::new();
    d.playlist("p", "");
    d.enable("playlist:p");
    assert_eq!(d.sync().ok, ["playlist:p"]);
    d.edit("p", with("a"));
    d.sync_and_download();
    assert_eq!(d.on_disk(), ["a"]);
}

#[test]
fn a_new_playlist_that_only_looks_empty_is_asked_for_again() {
    let mut d = Desk::new();
    d.playlist("p", "a");
    d.enable("playlist:p");
    d.server.now().lie("playlist:p", Lie::Empty);
    assert_eq!(d.sync().ok, ["playlist:p"]);
    d.server.now().lies.clear();
    assert_eq!(d.sync().queued, 1);
}

#[test]
fn an_album_with_a_song_missing_is_not_trusted() {
    let mut d = desk("album:al", |d| d.album("al", "a b"));
    d.server.now().lie("album:al", Lie::Cut(1));
    assert_eq!(d.sync().failed["album:al"], "album response incomplete");
    assert_eq!(d.on_disk(), ["a", "b"]);
}

#[test]
fn a_listing_that_fails_leaves_the_rest_to_sync() {
    let mut d = desk("playlist:p album:al", |d| {
        d.playlist("p", "a");
        d.album("al", "b");
    });
    d.server.now().lie("listing", Lie::Error);
    let r = d.sync();
    assert_eq!((r.failed["playlist:p"].as_str(), r.ok), ("playlist listing failed: HTTP 500", strings("album:al")));
    // With no playlist switched on, it isn't asked for.
    let mut d = desk("album:al", |d| d.album("al", "b"));
    d.sync();
    assert_eq!(d.calls(), ["album:al"]);
}

/// Runs a pass, doing `f` just before the server answers request number `n`. `f` returns false to end the pass there.
fn during(d: &mut Desk, n: usize, f: impl Fn(&FakeStore) -> bool) -> Option<SyncReport> {
    let mut calls = 0;
    let store = &d.store;
    let nothing = set("");
    let pass = d.engine.sync(&mut d.files, &nothing);
    let r = drive(pass, || {
        calls += 1;
        calls != n || f(store)
    });
    r.map(|r| r.expect("a store that works"))
}

#[test]
fn a_source_switched_off_during_its_fetch_stays_off() {
    let mut d = Desk::new();
    d.playlist("p", "a b");
    d.enable("playlist:p");
    // Straight in the store: through [`switch_off`] it couldn't happen, as it needs the files.
    let r = during(&mut d, 2, |s| s.remove_source("playlist:p").is_ok()).expect("finished");
    assert_eq!((r.queued, d.source("playlist:p")), (0, None));
    assert!(d.store.claims("playlist:p").expect("reads").is_empty());
    assert!(d.store.downloads().expect("reads").is_empty());

    // Nor does a file deleted in that pass come back as a row.
    let mut d = desk("playlist:p", |d| d.playlist("p", "a"));
    d.edit("p", |l| l[0].title = "New".into());
    let r = during(&mut d, 2, |s| s.remove_source("playlist:p").is_ok()).expect("finished");
    assert_eq!(r.deleted, ["a"]);
    assert!(d.store.downloads().expect("reads").is_empty());
}

#[test]
fn switched_off_and_on_again_during_a_pass_its_downloads_stay() {
    let mut d = desk("playlist:p playlist:q", |d| {
        d.playlist("p", "a b");
        d.playlist("q", "c");
    });
    d.edit("p", with("d"));
    d.edit("q", with("e"));
    // While the pass waits for q, having had p.
    let again = Source::new(SourceType::Playlist, "p", "p");
    during(&mut d, 3, |s| s.remove_source("playlist:p").and_then(|()| s.switch_on(&again)).is_ok()).expect("finished");
    assert_eq!(d.store.claims("playlist:p").expect("reads"), set("a b d"));
    d.sync_and_download();
    assert_eq!((d.on_disk(), d.disk.deleted()), (strings("a b c d e"), vec![]));
}

#[test]
fn a_pass_cut_short_does_the_rest_next_time() {
    let mut d = Desk::new();
    d.playlist("p", "a");
    d.playlist("q", "b");
    d.enable("playlist:p playlist:q");
    // p has been fetched; the app closes while q is.
    assert_eq!(during(&mut d, 3, |_| false), None);
    assert!(d.store.downloads().expect("reads").is_empty());
    assert_eq!(d.sync().queued, 2);
}

#[test]
fn approving_again_what_was_taken_away_downloads_it_again() {
    let mut d = desk("playlist:p album:al", |d| {
        d.approve("a b c");
        d.playlist("p", "a b");
        d.album("al", "c");
    });
    d.approve("a c");
    d.server.now().lie("album:al", Lie::Error);
    assert_eq!(d.sync_and_download().deleted, ["b"]);
    // As it was at the start, which is the last list that was dealt with in full.
    d.approve("a b c");
    d.server.now().lies.clear();
    d.sync_and_download();
    assert_eq!(d.on_disk(), ["a", "b", "c"]);
}

#[test]
fn an_approved_list_empty_once_is_not_trusted() {
    let mut d = desk("playlist:p", |d| {
        d.approve("a");
        d.playlist("p", "a");
    });
    d.server.now().lie_once("approved", Lie::Empty);
    assert_eq!(d.sync().failed["playlist:p"], "kids' lists unavailable: the approved list came back empty");
    assert_eq!(d.on_disk(), ["a"]);
    // Really empty: nothing's approved, so nothing stays.
    d.approve("");
    assert_eq!(d.sync().deleted, ["a"]);
}

#[test]
fn a_fetch_dated_in_the_future_is_redone() {
    let mut d = Desk::new();
    d.playlist("p", "a");
    d.enable("playlist:p");
    d.around.wait(365 * FULL_RECHECK_MS); // A clock set wrong.
    d.sync();
    d.around.wait(-365 * FULL_RECHECK_MS);
    d.calls();
    d.sync();
    assert_eq!(d.calls(), ["listing", "playlist:p"]);
}

/// Refuses the first deletion.
struct Stubborn(bool);

impl FileRemover for Stubborn {
    fn remove(&mut self, _: &Doomed) -> Result<(), String> {
        if std::mem::replace(&mut self.0, false) { Err("read-only".into()) } else { Ok(()) }
    }
}

#[test]
fn a_file_that_cant_be_deleted_is_tried_again() {
    let d = desk("playlist:p", |d| d.playlist("p", "a"));
    let mut files = Files::new(Stubborn(true));
    let r = switch_off(&mut files, &d.store, "playlist:p", &d.around).expect("switched off");
    assert_eq!((r.deleted.len(), r.stuck["a"].as_str()), (0, "read-only"));
    // Its row no longer says there's a file, in case it's half gone.
    assert_eq!(d.row("a").state, DownloadState::Queued);
    assert_eq!(sweep(&mut files, &d.store, &d.around).expect("swept").deleted, ["a"]);
}

#[test]
fn two_servers_keep_a_song_with_the_same_id_apart() {
    let d = desk("playlist:p", |d| d.playlist("p", "a"));
    let other = d.home.account("ann", "other");
    other.switch_on(&Source::new(SourceType::Playlist, "p", "p")).expect("switched on");
    let mut files = Files::new(d.disk.clone());
    let mut ann = SyncEngine::new(d.server.login("ann"), d.home.account("ann", "other"), d.around.clone());
    assert_eq!(run(ann.sync(&mut files, &set(""))).expect("synced").queued, 1);
    complete_all(&other);
    switch_off(&mut files, &d.store, "playlist:p", &d.around).expect("switched off");
    assert_eq!((on_disk(&d.store), on_disk(&other)), (set(""), set("a")));
}

#[test]
fn songs_download_in_the_order_they_came() {
    let mut d = Desk::new();
    d.playlist("p", "c a b a");
    d.enable("playlist:p");
    d.sync();
    let rows = d.store.downloads().expect("reads");
    assert_eq!(rows.iter().map(|r| r.track.id.as_str()).collect::<Vec<_>>(), ["c", "a", "b"]);
}

#[test]
fn a_list_with_songs_missing_edits_nothing() {
    let cut = PlaylistFetch { name: "p".into(), changed: None, song_count: 3, tracks: tracks("a b") };
    assert_eq!(Whole::of(Pretend(cut)), None);
}

// --- asking first (SYN-190) --------------------------------------------------------------------------------------------

fn many(from: usize, to: usize) -> String {
    (from..to).map(|n| format!("s{n}")).collect::<Vec<_>>().join(" ")
}

const HOUR: i64 = 60 * 60 * 1000;

impl Desk {
    fn held(&self) -> Option<Held> {
        self.store.held().expect("reads")
    }

    fn took_out(&self, source: &str, songs: &str) {
        self.store.take_out(source, songs, self.around.now());
    }

    fn by_hand(&self, source: &str) -> std::collections::HashSet<String> {
        self.store.by_hand(source).expect("reads")
    }

    fn answer(&self, answer: Answer) {
        let mut h = self.held().expect("a question");
        h.answer = Some((answer, self.around.now()));
        self.store.set_held(Some(&h)).expect("saved");
    }

    fn empty(&self, id: &str) {
        self.server.now().edit(id, Vec::clear);
    }
}

/// 100 downloaded, and then the server's empty.
fn emptied() -> Desk {
    let mut d = desk("playlist:p", |d| d.playlist("p", &many(0, 100)));
    d.empty("p");
    let r = d.sync();
    assert_eq!((r.held, r.deleted.len()), (100, 0));
    d
}

#[test]
fn most_of_somebodys_downloads_never_go_unasked() {
    let mut d = emptied();
    let h = d.held().expect("asked");
    assert_eq!((h.songs.len(), h.from.as_slice(), h.answer), (100, &["p".to_string()][..], None));
    assert_eq!(on_disk(&d.store).len(), 100);
    // However often it says so, even unforced: it isn't taken as up to date.
    assert_eq!(d.sync().held, 100);
    // New songs come all the same.
    d.playlist("q", "new");
    d.enable("playlist:q");
    let r = d.sync();
    assert_eq!((r.queued, r.held, r.deleted.len()), (1, 100, 0));
}

#[test]
fn what_one_list_lost_counts_when_another_lets_go_of_it_later() {
    let mut d = desk("playlist:p playlist:q", |d| {
        d.playlist("p", &many(0, 40));
        d.playlist("q", &format!("{} {}", many(0, 20), many(40, 60)));
    });
    // Taken out of q here, which hasn't heard yet.
    d.took_out("playlist:q", &many(0, 20));
    d.empty("p");
    assert_eq!((d.sync().deleted.len(), d.held()), (20, None));
    d.empty("q");
    d.sync();
    assert_eq!(d.held().expect("asked").songs.len(), 20);
}

#[test]
fn delete_goes_ahead_and_keep_holds() {
    let mut d = emptied();
    d.answer(Answer::Keep);
    assert_eq!(d.sync().held, 100);
    assert!(d.held().expect("held").answer.is_some());
    // After a day it's asked again.
    d.around.wait(25 * HOUR);
    d.sync();
    assert_eq!(d.held().expect("held").answer, None);
    d.answer(Answer::Delete);
    // Not on the word of an answer that never came.
    d.server.now().offline = true;
    assert_eq!(d.sync().deleted.len(), 0);
    assert!(d.held().is_some());
    d.server.now().offline = false;
    assert_eq!(d.sync().deleted.len(), 100);
    assert_eq!(d.held(), None);
}

#[test]
fn an_answer_is_for_those_songs() {
    for answer in [Answer::Delete, Answer::Keep] {
        let mut d = desk("playlist:p playlist:q", |d| {
            d.playlist("p", &many(0, 100));
            d.playlist("q", &many(100, 110));
        });
        d.empty("p");
        d.sync();
        d.answer(answer);
        d.empty("q");
        assert_eq!((d.sync().deleted.len(), on_disk(&d.store).len()), (0, 110), "{answer:?}");
        let h = d.held().expect("asked again");
        assert_eq!((h.songs.len(), h.answer, h.from.len()), (110, None, 2), "{answer:?}");
    }
}

#[test]
fn the_question_goes_when_the_songs_are_back() {
    let mut d = emptied();
    d.server.now().edit("p", |l| *l = tracks(&many(0, 100)));
    let r = d.sync();
    assert_eq!((r.held, r.deleted.len(), r.queued), (0, 0, 0));
    assert_eq!(d.held(), None);
}

#[test]
fn songs_gone_from_the_library_are_asked_about_though_the_lists_time_stands_still() {
    let mut d = desk("playlist:p", |d| d.playlist("p", &many(0, 100)));
    d.server.now().playlists.get_mut("p").expect("there").tracks.clear();
    // What nobody knows about isn't looked for.
    assert_eq!((d.sync().unchanged, d.held()), (vec!["playlist:p".to_owned()], None));
    let all = run(d.engine.sync(&mut Files::new(d.disk.clone()), &set("playlist:p"))).expect("synced");
    assert_eq!(all.held, 100);
    assert_eq!(d.sync().held, 100);
    assert_eq!(d.held().expect("still asked").songs.len(), 100);
    d.answer(Answer::Delete);
    assert_eq!((d.sync().deleted.len(), d.held()), (100, None));
}

#[test]
fn a_question_outlasts_a_list_that_cant_be_fetched() {
    let mut d = desk("playlist:p playlist:q", |d| {
        d.playlist("p", &many(0, 60));
        d.playlist("q", &many(60, 200));
    });
    d.empty("p");
    d.server.now().edit("q", |l| l.truncate(60));
    assert_eq!(d.sync().held, 140);
    // By itself p's 60 wouldn't be most of 200.
    d.server.now().lie("playlist:q", Lie::Error);
    assert_eq!((d.sync().deleted.len(), d.held().expect("held").songs.len()), (0, 140));
    // They turn up in the one that can be asked.
    d.server.now().edit("p", |l| *l = tracks(&many(0, 60)));
    d.sync();
    assert_eq!(d.held().expect("q's").songs.len(), 80);
}

#[test]
fn few_or_less_than_half_just_go() {
    let mut d = desk("playlist:p", |d| d.playlist("p", &many(0, 49)));
    d.empty("p");
    assert_eq!(d.sync().deleted.len(), 49);
    let mut d = desk("playlist:p", |d| d.playlist("p", &many(0, 200)));
    d.server.now().edit("p", |l| l.truncate(100));
    assert_eq!(d.sync().deleted.len(), 100);
    // But a day's count together: 101 of 200.
    d.server.now().edit("p", |l| l.truncate(99));
    assert_eq!((d.sync().held, on_disk(&d.store).len()), (1, 100));
    d.around.wait(25 * HOUR);
    assert_eq!(d.sync().deleted.len(), 1);
}

#[test]
fn what_they_did_here_isnt_asked_about() {
    let mut d = desk("playlist:p", |d| d.playlist("p", &many(0, 100)));
    d.took_out("playlist:p", &many(0, 80));
    d.server.now().edit("p", |l| *l = tracks(&many(80, 100)));
    assert_eq!((d.sync().deleted.len(), d.held()), (80, None));
    // Only those: the server losing the rest at the same time is another matter.
    let mut d = desk("playlist:p", |d| d.playlist("p", &many(0, 100)));
    d.took_out("playlist:p", &many(0, 10));
    d.server.now().edit("p", |l| l.clear());
    let r = d.sync();
    assert_eq!((r.deleted.len(), r.held, d.held().expect("asked").songs.len()), (10, 90, 90));
    let mut d = desk("playlist:p", |d| d.playlist("p", &many(0, 100)));
    let r = switch_off(&mut Files::new(d.disk.clone()), &d.store, "playlist:p", &d.around).expect("off");
    assert_eq!(r.deleted.len(), 100);
    assert_eq!(d.sync().held, 0);
}

/// Navidrome works a folder's songs out again only some seconds after it last did.
#[test]
fn nor_is_a_folders_change_here_that_the_servers_list_only_shows_a_moment_later() {
    let mut d = desk("playlist:p", |d| d.playlist("p", &many(0, 80)));
    d.took_out("playlist:p", &many(1, 80));
    d.server.now().edit("p", |_| ());
    d.sync();
    d.around.wait(7_000);
    d.server.now().edit("p", |l| l.truncate(1));
    assert_eq!((d.sync().deleted.len(), d.held()), (79, None));
    assert!(d.by_hand("playlist:p").is_empty());
}

/// What's on its way out of one source doesn't make up for another's loss: when it's gone from the first, nobody would be asked.
#[test]
fn a_loss_is_asked_about_though_another_list_still_has_what_was_taken_out_of_it_here() {
    let mut d = desk("playlist:p playlist:q", |d| {
        d.playlist("p", &many(0, 80));
        d.playlist("q", &many(0, 80));
    });
    d.took_out("playlist:q", &many(0, 80));
    d.empty("p");
    let r = d.sync();
    assert_eq!((r.deleted.len(), r.held), (0, 80));
    d.server.now().edit("q", |l| l.clear());
    let r = d.sync();
    assert_eq!((r.deleted.len(), r.held), (0, 80));
    // Taken out of both, there's nothing to ask.
    d.took_out("playlist:p", &many(0, 80));
    assert_eq!((d.sync().deleted.len(), d.held()), (80, None));
}

/// A song taken out of one of a folder's playlists may be in another of them.
#[test]
fn a_change_that_has_arrived_excuses_nothing_the_server_loses_later() {
    let mut d = desk("playlist:p", |d| d.playlist("p", &many(0, 80)));
    d.took_out("playlist:p", &many(0, 60));
    d.around.wait(61_000);
    d.server.now().edit("p", |_| ());
    d.sync();
    assert!(d.by_hand("playlist:p").is_empty());
    // The app's closed, and opened again, and the server's lost its music.
    d.server.now().edit("p", |l| l.clear());
    let login = d.server.login("luke");
    d.engine = SyncEngine::new(login, d.home.account("luke", "main"), d.around.clone());
    assert_eq!((d.sync().deleted.len(), d.held().expect("asked").songs.len()), (0, 80));
}

/// The version before this one kept such marks.
#[test]
fn a_mark_on_a_whole_list_excuses_nothing() {
    let mut d = desk("playlist:p", |d| d.playlist("p", &many(0, 80)));
    d.took_out("playlist:p", "");
    d.server.now().edit("p", |l| l.clear());
    assert_eq!((d.sync().deleted.len(), d.held().expect("asked").songs.len()), (0, 80));
}

#[test]
fn a_song_taken_out_here_goes_while_the_rest_waits() {
    let mut d = emptied();
    d.took_out("playlist:p", "s5");
    assert_eq!(d.sync().deleted, ["s5"]);
    assert_eq!(on_disk(&d.store).len(), 99);
}

#[test]
fn a_list_thats_gone_waits_as_well() {
    let mut d = desk("playlist:p", |d| d.playlist("p", &many(0, 100)));
    d.server.now().playlists.clear();
    let r = d.sync();
    assert_eq!((r.held, r.gone.len(), d.store.sources().expect("reads").len()), (100, 0, 1));
    d.answer(Answer::Delete);
    assert_eq!((d.sync().gone.len(), on_disk(&d.store).len()), (1, 0));
}

#[test]
fn a_kid_is_never_asked_but_it_waits_a_day() {
    let mut d = Desk::new();
    d.approve(&many(0, 100));
    d.playlist("p", &many(0, 100));
    d.enable("playlist:p");
    d.sync_and_download();
    d.approve("s1");
    assert_eq!(d.sync().held, 99);
    d.around.wait(23 * HOUR);
    assert_eq!(d.sync().deleted.len(), 0);
    d.around.wait(2 * HOUR);
    assert_eq!((d.sync().deleted.len(), d.held()), (99, None));
}

/// `SEIDR_HISTORIES=200000` for more; `SEIDR_SEED=42` for that one alone, with everything that happened in it.
#[test]
fn made_up_histories_never_lose_a_wanted_file() {
    let var = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    if let Some(seed) = var("SEIDR_SEED") {
        histories::histories(seed..seed + 1, 80, FakeHome::default);
        return;
    }
    let tally = histories::histories(0..var("SEIDR_HISTORIES").unwrap_or(2000), 80, FakeHome::default);
    println!("{tally:?}");
    assert!(tally.is_varied(), "{tally:?}");
}
