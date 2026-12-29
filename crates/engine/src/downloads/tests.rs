//! The downloader and its passes with the engine whole, against a server that has music, and can be made to misbehave.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use seidr_core::server::Login;
use seidr_core::sync::{Download, DownloadState, SourceType};

use super::{AccountId, Arc, Duration, Mutex, Pace, Path, Pool, SavedCovers, Songs, Source, Stuck, lock, sync_store};
use crate::Engine;
use crate::engine::{Dirs, Setup};
use crate::server::tests::quick;
use crate::testing::{Answer, Asked, FakeKeys, Server, until};

/// What the server has: playlists by id, and songs with their bytes.
#[derive(Clone, Default)]
struct Music {
    lists: BTreeMap<String, Vec<String>>,
    songs: BTreeMap<String, Vec<u8>>,
    /// What the listing says of a song's size, if it isn't so.
    says: BTreeMap<String, usize>,
}

type Shared = Arc<Mutex<Music>>;
/// Answers a request some other way.
type Odd = dyn Fn(&Asked) -> Option<Answer> + Send + Sync;

fn bytes(id: &str) -> Vec<u8> {
    id.bytes().cycle().take(3000).collect()
}

impl Music {
    fn list(&mut self, id: &str, songs: &[&str]) {
        self.lists.insert(id.into(), songs.iter().map(|s| (*s).into()).collect());
        for s in songs {
            self.songs.entry((*s).into()).or_insert_with(|| bytes(s));
        }
    }

    fn answer(&self, a: &Asked) -> Answer {
        let id = a.field("id").unwrap_or_default();
        // Navidrome's stamp moves whenever what's in it does.
        let stamp = |songs: &[String]| seidr_core::server::md5(&format!("{songs:?}"));
        let user = a.field("u").unwrap_or_default();
        match a.what() {
            "getUser" => Answer::ok(&format!(r#""user":{{"username":"{user}"}}"#)),
            "getPlaylists" => {
                let all: Vec<_> = self
                    .lists
                    .iter()
                    .map(|(id, songs)| {
                        format!(
                            r#"{{"id":"{id}","name":"{id}","songCount":{},"changed":"{}"}}"#,
                            songs.len(),
                            stamp(songs)
                        )
                    })
                    .collect();
                Answer::ok(&format!(r#""playlists":{{"playlist":[{}]}}"#, all.join(",")))
            }
            "getPlaylist" => {
                let Some(songs) = self.lists.get(&id) else { return Answer::refused(70, "not found") };
                let all: Vec<_> = songs.iter().map(|s| {
                    let size = self.says.get(s).copied().unwrap_or_else(|| self.songs[s].len());
                    format!(r#"{{"id":"{s}","title":"{s}","artist":"x","size":{size},"suffix":"flac","coverArt":"mf-{s}_1"}}"#)
                }).collect();
                Answer::ok(&format!(
                    r#""playlist":{{"id":"{id}","name":"{id}","songCount":{},"changed":"{}","entry":[{}]}}"#,
                    songs.len(),
                    stamp(songs),
                    all.join(",")
                ))
            }
            "download" => {
                let Some(all) = self.songs.get(&id) else { return Answer::refused(70, "not found") };
                let tag = format!("\"{}\"", seidr_core::server::md5(&format!("{all:?}")));
                let from = a.header("range").and_then(|r| r.strip_prefix("bytes=")?.strip_suffix('-')?.parse().ok());
                let from = from.filter(|_| a.header("if-range") == Some(&tag)).unwrap_or(0);
                if from > 0 && from >= all.len() {
                    return Answer::status(416);
                }
                let answer =
                    Answer::new(if from > 0 { 206 } else { 200 }, "audio/flac", &all[from..]).header("etag", &tag);
                if from == 0 {
                    answer
                } else {
                    answer.header("content-range", &format!("bytes {from}-{}/{}", all.len() - 1, all.len()))
                }
            }
            "getCoverArt" => Answer::new(200, "image/jpeg", format!("cover of {id}")),
            _ => Answer::ok(""),
        }
    }
}

struct Rig {
    dir: tempfile::TempDir,
    keys: Arc<FakeKeys>,
    server: Server,
    music: Shared,
    odd: Arc<Mutex<Option<Box<Odd>>>>,
}

impl Rig {
    async fn new() -> Rig {
        let music = Shared::default();
        lock(&music).list("p", &["a", "b", "c"]);
        let odd: Arc<Mutex<Option<Box<Odd>>>> = Arc::default();
        let (m, o) = (music.clone(), odd.clone());
        let server = Server::start(move |a| {
            let odd = lock(&o).as_ref().and_then(|f| f(a));
            odd.unwrap_or_else(|| lock(&m).answer(a))
        });
        Rig { dir: tempfile::tempdir().expect("folder"), keys: FakeKeys::open(), server: server.await, music, odd }
    }

    fn odd(&self, f: impl Fn(&Asked) -> Option<Answer> + Send + Sync + 'static) {
        *lock(&self.odd) = Some(Box::new(f));
    }

    fn honest(&self) {
        *lock(&self.odd) = None;
    }

    fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    fn start(&self) -> Engine {
        let dirs = Dirs { data: self.data(), cache: self.dir.path().join("cache") };
        let machine = Some("this one".to_owned());
        let setup = Setup { limits: quick(), pace: Pace(50), machine, ..Setup::new(dirs, "test", self.keys.clone()) };
        Engine::start(setup).expect("starts")
    }

    async fn signed_in(&self, name: &str) -> Engine {
        let e = self.start();
        e.accounts.sign_in(Login::new(self.server.url(), name, "right"), false).await.expect("in");
        e
    }

    /// The names in the music folder.
    fn files(&self) -> Vec<String> {
        names(&self.data().join("music"))
    }
}

/// Once the keyring has their password: nothing else is waited for.
async fn quit(e: Engine) {
    e.accounts.secrets().settled().await;
    drop(e);
}

fn names(folder: &Path) -> Vec<String> {
    let all = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut all: Vec<_> =
        all.map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n != ".seidr-music").collect();
    all.sort();
    all
}

fn playlist(id: &str) -> Source {
    Source::new(SourceType::Playlist, id, id)
}

fn switch(e: &Engine, id: &str, on: bool) {
    assert!(e.downloads.switch(&playlist(id), on));
}

async fn all_here(e: &Engine, n: usize) {
    until(&format!("{n} songs here"), || {
        let s = e.downloads.shown();
        s.done == n && s.queued == 0 && s.failed == 0 && s.batch.is_none()
    })
    .await;
}

/// Retry, pressed until they're here: a pass may have had one under way already the first time.
async fn retried(e: &Engine, n: usize) {
    until(&format!("{n} songs here, tried again"), || {
        if e.downloads.shown().failed > 0 {
            e.downloads.retry_failed();
        }
        e.downloads.shown().done == n
    })
    .await;
    all_here(e, n).await;
}

/// A whole pass, from now.
async fn pass(e: &Engine) {
    let mut s = e.downloads.syncing();
    until("quiet", || !s.borrow().running).await;
    let last = s.borrow_and_update().last;
    e.downloads.sync_now();
    let done = s.wait_for(|s| !s.running && s.last != last);
    // Longer than it waits for a server that doesn't answer.
    tokio::time::timeout(Duration::from_secs(20), done).await.expect("a pass").expect("going");
}

fn row(e: &Engine, id: &str) -> Option<Download> {
    Pool::new(e.db.clone(), "main").download(id).expect("reads")
}

#[tokio::test]
async fn a_playlist_comes_and_goes() {
    let r = Rig::new().await;
    let e = r.signed_in("luke").await;
    switch(&e, "p", true);
    all_here(&e, 3).await;
    assert_eq!(r.files(), ["a.flac", "b.flac", "c.flac"]);
    for id in ["a", "b", "c"] {
        let file = e.downloads.file(id).expect("here");
        assert_eq!(fs::read(file).expect("reads"), bytes(id));
    }
    until("covers", || names(&r.data().join("covers/main")).len() == 3).await;
    assert!(e.downloads.find("main", "mf-a_1").is_some());
    // One goes from the list on the server, another comes.
    lock(&r.music).list("p", &["a", "c", "d"]);
    pass(&e).await;
    until("d for b", || r.files() == ["a.flac", "c.flac", "d.flac"]).await;
    all_here(&e, 3).await;
    assert_eq!(e.downloads.file("b"), None);
    switch(&e, "p", false);
    until("all gone", || r.files().is_empty()).await;
    assert!(row(&e, "a").is_none());
}

// SYN-068, PLY-139
#[tokio::test]
async fn lyrics_timing_from_a_phone_comes_with_a_pass() {
    let r = Rig::new().await;
    let e = r.signed_in("luke").await;
    pass(&e).await;
    assert_eq!(e.offsets.get("a"), 0);
    r.odd(|a| {
        let mark = r#""bookmarks":{"bookmark":[{"position":0,"comment":"Seidr lyrics offset: -1200ms","entry":{"id":"a","title":"a"}}]}"#;
        (a.what() == "getBookmarks").then(|| Answer::ok(mark))
    });
    pass(&e).await;
    assert_eq!(e.offsets.get("a"), -1200);
    // It failing doesn't stop the rest.
    r.odd(|a| (a.what() == "getBookmarks").then(|| Answer::status(500)));
    switch(&e, "p", true);
    all_here(&e, 3).await;
    assert_eq!(e.offsets.get("a"), -1200);
}

/// Whoever's brought back may come while the engine's still being put together.
#[tokio::test]
async fn every_start_is_followed_by_a_pass() {
    let r = Rig::new().await;
    quit(r.signed_in("luke").await).await;
    for _ in 0..30 {
        let e = r.start();
        until("a pass", || e.downloads.syncing().borrow().last.is_some()).await;
        quit(e).await;
    }
}

#[tokio::test]
async fn switched_on_with_no_server_it_comes_when_theres_one() {
    let mut r = Rig::new().await;
    let e = r.signed_in("luke").await;
    r.server.down().await;
    switch(&e, "p", true);
    until("it's there, waiting", || e.downloads.shown().source("playlist:p").is_some_and(|l| l.songs == 0)).await;
    r.server.up().await;
    all_here(&e, 3).await;
}

#[tokio::test]
async fn a_song_that_breaks_off_goes_on_from_there() {
    let r = Rig::new().await;
    lock(&r.music).list("p", &["a"]);
    // Every time, as a pass may have another go by itself.
    r.odd(|a| {
        let half = || Answer::new(200, "audio/flac", &bytes("a")[..1000]).header("etag", &tag("a"));
        (a.what() == "download").then(|| half().cut())
    });
    let e = r.signed_in("luke").await;
    switch(&e, "p", true);
    until("half of it's kept", || e.downloads.shown().failed == 1 && r.files() == ["a.part", "a.part.since"]).await;
    assert_eq!(e.downloads.file("a"), None, "half a song is never played");
    r.honest();
    retried(&e, 1).await;
    assert_eq!(r.server.last("download").header("range"), Some("bytes=1000-"));
    assert_eq!(fs::read(e.downloads.file("a").expect("here")).expect("reads"), bytes("a"));
    assert_eq!(r.files(), ["a.flac"]);
}

fn tag(id: &str) -> String {
    format!("\"{}\"", seidr_core::server::md5(&format!("{:?}", bytes(id))))
}

// SYN-013
#[tokio::test]
async fn off_and_on_again_while_its_coming_it_still_comes() {
    let r = Rig::new().await;
    lock(&r.music).list("p", &["a"]);
    let (send, first) = tokio::sync::broadcast::channel(4);
    let first = Mutex::new(Some(first));
    r.odd(move |a| {
        let first = (a.what() == "download").then(|| lock(&first).take()).flatten()?;
        Some(Answer::stream("audio/flac", first))
    });
    let e = r.signed_in("luke").await;
    switch(&e, "p", true);
    until("it's coming", || r.files().contains(&"a.part".to_owned())).await;
    switch(&e, "p", false);
    until("nothing's here of it", || r.files().is_empty()).await;
    switch(&e, "p", true);
    until("it's wanted again", || e.downloads.shown().source("playlist:p").is_some_and(|l| l.songs == 1)).await;
    send.send(bytes("a")).expect("listening");
    drop(send);
    all_here(&e, 1).await;
    assert_eq!(fs::read(e.downloads.file("a").expect("here")).expect("reads"), bytes("a"));
}

#[tokio::test]
async fn half_of_another_version_is_never_gone_on_with() {
    let r = Rig::new().await;
    lock(&r.music).list("p", &["a"]);
    let half = |a: &Asked| {
        (a.what() == "download")
            .then(|| Answer::new(200, "audio/flac", &bytes("a")[..1000]).header("etag", &tag("a")).cut())
    };
    r.odd(half);
    let e = r.signed_in("luke").await;
    switch(&e, "p", true);
    until("it broke off", || e.downloads.shown().failed == 1).await;
    // Tagged again on the server: as long as it was, and other bytes.
    lock(&r.music).songs.insert("a".into(), vec![7; 3000]);
    r.honest();
    retried(&e, 1).await;
    assert_eq!(fs::read(e.downloads.file("a").expect("here")).expect("reads"), vec![7; 3000]);
}

#[tokio::test]
async fn what_isnt_the_song_is_never_kept() {
    let r = Rig::new().await;
    lock(&r.music).list("p", &["a"]);
    let e = r.signed_in("luke").await;
    type Say = fn() -> Answer;
    let all: [(&str, Say); 7] = [
        ("a login page", || Answer::new(200, "text/html", vec![b'x'; 3000])),
        ("the server's no", || Answer::refused(70, "not found")),
        ("HTTP 500", || Answer::status(500)),
        ("nothing", || Answer::new(200, "audio/flac", "")),
        ("part of it, said to be all", || Answer::new(200, "audio/flac", &bytes("a")[..2000])),
        ("more than it", || Answer::new(200, "audio/flac", vec![1; 4000])),
        ("no answer", Answer::hang),
    ];
    switch(&e, "p", true);
    all_here(&e, 1).await;
    for (what, say) in all {
        switch(&e, "p", false);
        until("gone", || r.files().is_empty() && e.downloads.shown().source("playlist:p").is_none()).await;
        r.odd(move |a| (a.what() == "download").then(say));
        let before = r.server.count("download");
        switch(&e, "p", true);
        until(what, || r.server.count("download") > before).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(e.downloads.file("a"), None, "{what}");
        assert!(!r.files().contains(&"a.flac".to_owned()), "{what}");
        r.honest();
        retried(&e, 1).await;
        assert_eq!(fs::read(e.downloads.file("a").expect("here")).expect("reads"), bytes("a"), "{what}");
    }
}

#[tokio::test]
async fn a_size_the_list_has_wrong_every_time_is_taken_the_second() {
    let r = Rig::new().await;
    lock(&r.music).list("p", &["a"]);
    lock(&r.music).says.insert("a".into(), 2990);
    let e = r.signed_in("luke").await;
    switch(&e, "p", true);
    let over = |s| matches!(s, DownloadState::Failed | DownloadState::Done);
    until("refused", || row(&e, "a").is_some_and(|d| over(d.state))).await;
    retried(&e, 1).await;
    // And that's not taken for a new version every time.
    pass(&e).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(r.server.count("download"), 2);
}

#[tokio::test]
async fn a_changed_song_plays_until_the_new_ones_whole() {
    let r = Rig::new().await;
    let e = r.signed_in("luke").await;
    switch(&e, "p", true);
    all_here(&e, 3).await;
    lock(&r.music).songs.insert("a".into(), vec![9; 5000]);
    r.odd(|a| (a.what() == "download").then(|| Answer::new(200, "audio/flac", vec![9; 100]).cut()));
    pass(&e).await;
    until("it broke off", || e.downloads.shown().failed == 1).await;
    assert_eq!(fs::read(e.downloads.file("a").expect("still here")).expect("reads"), bytes("a"));
    r.honest();
    retried(&e, 3).await;
    assert_eq!(fs::read(e.downloads.file("a").expect("here")).expect("reads"), vec![9; 5000]);
}

#[tokio::test]
async fn no_answer_a_wrong_one_or_an_old_one_deletes_nothing() {
    let r = Rig::new().await;
    let e = r.signed_in("luke").await;
    switch(&e, "p", true);
    all_here(&e, 3).await;
    // It's off the server, which can't quite say so.
    lock(&r.music).lists.clear();
    type Say = fn() -> Answer;
    let all: [(&str, Say); 6] = [
        ("no answer", Answer::hang),
        ("hung up", Answer::hang_up),
        ("HTTP 502", || Answer::status(502)),
        ("a page", || Answer::new(200, "text/html", "<html>")),
        ("cut short", || Answer::ok(r#""playlists":{"playlist":[]}"#).cut()),
        ("an empty ok", || Answer::ok("")),
    ];
    for (what, say) in all {
        r.odd(move |a| matches!(a.what(), "getPlaylists" | "getPlaylist").then(say));
        pass(&e).await;
        assert_eq!(r.files().len(), 3, "{what}");
        assert_eq!(e.downloads.shown().sources.len(), 1, "{what}");
    }
}

#[tokio::test]
async fn switched_off_while_it_comes_it_never_lands() {
    let r = Rig::new().await;
    lock(&r.music).list("p", &["a"]);
    r.odd(|a| {
        (a.what() == "download").then(|| Answer::new(200, "audio/flac", bytes("a")).after(Duration::from_millis(300)))
    });
    let e = r.signed_in("luke").await;
    switch(&e, "p", true);
    until("it's coming", || r.server.count("download") == 1).await;
    switch(&e, "p", false);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(r.files(), <[String; 0]>::default());
    assert!(row(&e, "a").is_none());
}

// SYN-169
#[tokio::test]
async fn switched_off_and_on_again_while_a_pass_waits_its_on() {
    let r = Rig::new().await;
    let e = r.signed_in("luke").await;
    switch(&e, "p", true);
    all_here(&e, 3).await;
    r.odd(|a| (a.what() == "getPlaylists").then(Answer::hang));
    let asked = r.server.count("getPlaylists");
    e.downloads.sync_now();
    until("a pass is waiting", || r.server.count("getPlaylists") > asked).await;
    switch(&e, "p", false);
    switch(&e, "p", true);
    r.honest();
    until("the switch has been seen to", || e.downloads.files.try_lock().is_ok()).await;
    pass(&e).await;
    all_here(&e, 3).await;
    assert_eq!((e.downloads.shown().sources.len(), r.files().len()), (1, 3));
}

#[tokio::test]
async fn stopped_in_the_middle_it_carries_on_next_time() {
    let r = Rig::new().await;
    let count = Arc::new(AtomicUsize::new(0));
    let n = count.clone();
    // The second one never ends.
    let (say, _) = tokio::sync::broadcast::channel::<Vec<u8>>(8);
    let feed = say.clone();
    r.odd(move |a| {
        let second = a.what() == "download" && n.fetch_add(1, Ordering::SeqCst) == 1;
        second.then(|| Answer::stream("audio/flac", feed.subscribe()))
    });
    let e = r.signed_in("luke").await;
    switch(&e, "p", true);
    until("one's here and one's coming", || e.downloads.shown().done == 1 && count.load(Ordering::SeqCst) == 2).await;
    quit(e).await;
    // As a crash leaves it.
    let e = r.start();
    r.honest();
    let mut syncing = e.downloads.syncing();
    until("in", || e.accounts.watch().borrow().in_use.is_some()).await;
    // It asked for a pass itself.
    let synced = syncing.wait_for(|s| s.last.is_some());
    tokio::time::timeout(Duration::from_secs(20), synced).await.expect("a pass").expect("going");
    all_here(&e, 3).await;
    assert_eq!(r.files(), ["a.flac", "b.flac", "c.flac"]);
}

#[tokio::test]
async fn nothing_comes_over_a_metered_connection_until_its_allowed() {
    let r = Rig::new().await;
    let e = r.signed_in("luke").await;
    e.set_network(true, true);
    switch(&e, "p", true);
    until("it waits", || e.downloads.shown().stuck == Some(Stuck::Metered)).await;
    assert_eq!((e.downloads.shown().queued, r.server.count("download")), (3, 0));
    e.downloads.set_only_unmetered(false);
    all_here(&e, 3).await;
    // Back on in the middle of one: it stops there and then.
    lock(&r.music).list("p", &["a", "b", "c", "d"]);
    let (say, _) = tokio::sync::broadcast::channel::<Vec<u8>>(8);
    r.odd(move |a| (a.what() == "download").then(|| Answer::stream("audio/flac", say.subscribe())));
    pass(&e).await;
    until("it's coming", || r.server.count("download") == 4).await;
    e.downloads.set_only_unmetered(true);
    until("it waits", || row(&e, "d").is_some_and(|d| d.state == DownloadState::Queued)).await;
    r.honest();
    e.set_network(true, false);
    all_here(&e, 4).await;
}

#[tokio::test]
async fn the_server_goes_away_and_comes_back() {
    let mut r = Rig::new().await;
    r.odd(|a| {
        (a.what() == "download").then(|| Answer::new(200, "audio/flac", bytes("a")).after(Duration::from_millis(200)))
    });
    let e = r.signed_in("luke").await;
    switch(&e, "p", true);
    until("it's coming", || r.server.count("download") == 1).await;
    r.server.down().await;
    until("it waits, and isn't a failure", || {
        let s = e.downloads.shown();
        s.queued == 3 && s.failed == 0
    })
    .await;
    r.honest();
    r.server.up().await;
    all_here(&e, 3).await;
}

#[tokio::test]
async fn two_people_share_a_song_and_each_keeps_it_from_the_other() {
    let r = Rig::new().await;
    lock(&r.music).list("q", &["c", "d"]);
    let e = r.signed_in("luke").await;
    switch(&e, "p", true);
    all_here(&e, 3).await;
    e.accounts.sign_in(Login::new(r.server.url(), "ann", "right"), false).await.expect("in");
    until("hers", || e.downloads.shown().who.as_ref().is_some_and(|w| w.id() == "main|ann")).await;
    switch(&e, "q", true);
    all_here(&e, 2).await;
    assert_eq!(r.server.count("download"), 4, "c is here already");
    let others = e.downloads.shown().others.clone();
    assert_eq!((others.len(), others[0].songs), (1, 3));
    // His went, and she goes on.
    e.accounts.sign_out(&AccountId::new("main", "luke")).await;
    until("his are gone", || r.files() == ["c.flac", "d.flac"]).await;
    assert!(sync_store::signed_out(&e.db).expect("reads").is_empty());
    assert_eq!(e.downloads.shown().done, 2);
}

// SYN-160
#[tokio::test]
async fn without_a_keyring_everybodys_synced_after_a_restart() {
    let r = Rig::new().await;
    r.keys.refuse();
    let e = r.signed_in("luke").await;
    switch(&e, "p", true);
    all_here(&e, 3).await;
    e.accounts.sign_in(Login::new(r.server.url(), "ann", "right"), false).await.expect("in");
    quit(e).await;
    lock(&r.music).list("p", &["a", "b", "c", "d"]);
    // The keyring may take its time to say that it isn't there.
    r.keys.wait();
    let e = r.start();
    until("she's in", || e.in_use().borrow().account.is_some()).await;
    e.downloads.clone().pass_everybody().await;
    until("his new song's here", || r.files().len() == 4).await;
    assert_eq!(e.in_use().borrow().account.as_ref().map(|w| w.login.username.clone()).as_deref(), Some("ann"));
}

#[tokio::test]
async fn a_sign_out_waits_for_no_server() {
    for silent in ["getPlaylists", "ping"] {
        let r = Rig::new().await;
        let e = r.signed_in("luke").await;
        switch(&e, "p", true);
        all_here(&e, 3).await;
        r.odd(move |a| (a.what() == silent).then(Answer::hang));
        let asked = r.server.count(silent);
        e.downloads.sync_now();
        until("a pass is waiting", || r.server.count(silent) > asked).await;
        let out = e.accounts.sign_out(&AccountId::new("main", "luke"));
        // Before it gives the server up.
        tokio::time::timeout(Duration::from_secs(6), out).await.expect(silent);
        assert_eq!(r.files(), <[String; 0]>::default());
        assert!(sync_store::owners(&e.db).expect("reads").is_empty());
    }
}

#[tokio::test]
async fn a_lot_going_at_once_is_asked_about() {
    let r = Rig::new().await;
    let many: Vec<_> = (0..60).map(|n| format!("s{n}")).collect();
    lock(&r.music).list("p", &many.iter().map(String::as_str).collect::<Vec<_>>());
    let e = r.signed_in("luke").await;
    switch(&e, "p", true);
    all_here(&e, 60).await;
    lock(&r.music).list("p", &["s0"]);
    pass(&e).await;
    until("the question", || e.downloads.shown().held.is_some()).await;
    assert_eq!(r.files().len(), 60);
    let held = e.downloads.shown().held.clone().expect("held");
    assert_eq!((held.songs.len(), held.from.clone()), (59, vec!["p".to_owned()]));
    e.downloads.answer(&held, seidr_core::sync::Answer::Keep);
    pass(&e).await;
    assert_eq!(r.files().len(), 60);
    // Asked again another time: an answer's about what was shown.
    e.downloads.answer(&held, seidr_core::sync::Answer::Delete);
    until("they're gone", || r.files() == ["s0.flac"]).await;
    until("and the question", || e.downloads.shown().held.is_none()).await;
}

// SYN-055 to 058
#[tokio::test]
async fn loved_songs_come_and_go_and_one_empty_answer_changes_nothing() {
    let r = Rig::new().await;
    let loved: Arc<Mutex<Vec<&str>>> = Arc::new(Mutex::new(vec!["a", "b", "x"]));
    lock(&r.music).songs.insert("x".into(), bytes("x"));
    let (l, once) = (loved.clone(), Arc::new(AtomicUsize::new(0)));
    let empty = once.clone();
    r.odd(move |a| {
        let none = a.what() == "getStarred2" && empty.load(Ordering::SeqCst) > 0;
        if none {
            empty.fetch_sub(1, Ordering::SeqCst);
        }
        let all = if none { Vec::new() } else { lock(&l).clone() };
        let song = |s: &&str| format!(r#"{{"id":"{s}","title":"{s}","artist":"x","size":3000,"suffix":"flac"}}"#);
        let songs = all.iter().map(song).collect::<Vec<_>>().join(",");
        (a.what() == "getStarred2").then(|| Answer::ok(&format!(r#""starred2":{{"song":[{songs}]}}"#)))
    });
    let e = r.signed_in("luke").await;
    switch(&e, "p", true);
    assert!(e.downloads.switch(&Source::new(SourceType::Starred, "starred", "Loved"), true));
    until("x too", || r.files() == ["a.flac", "b.flac", "c.flac", "x.flac"]).await;
    all_here(&e, 4).await;
    pass(&e).await;
    once.store(1, Ordering::SeqCst);
    pass(&e).await;
    assert_eq!(r.files().len(), 4);
    // Unloved elsewhere: a stays, as p has it.
    *lock(&loved) = vec!["b"];
    pass(&e).await;
    until("x gone", || r.files() == ["a.flac", "b.flac", "c.flac"]).await;
}

#[tokio::test]
async fn the_music_moves_and_its_disk_goes_away() {
    let r = Rig::new().await;
    let e = r.signed_in("luke").await;
    switch(&e, "p", true);
    all_here(&e, 3).await;
    let disk = r.dir.path().join("disk");
    fs::create_dir(&disk).expect("made");
    e.downloads.choose_folder(Some(disk.clone())).await.expect("chosen");
    let there = || disk.join("Seidr").exists() && (r.files().len(), names(&disk.join("Seidr")).len()) == (0, 3);
    until("moved, one after another", || there() && !e.downloads.shown().moving).await;
    assert!(e.downloads.file("a").is_some_and(|f| f.starts_with(&disk)));
    // Unplugged, and the list's emptied meanwhile.
    let away = r.dir.path().join("away");
    fs::rename(&disk, &away).expect("away");
    lock(&r.music).list("p", &["a", "d"]);
    pass(&e).await;
    until("it says so", || e.downloads.shown().stuck == Some(Stuck::NoFolder)).await;
    assert!(!disk.exists() && e.downloads.file("a").is_none());
    fs::rename(&away, &disk).expect("back");
    pass(&e).await;
    all_here(&e, 2).await;
    assert_eq!(names(&disk.join("Seidr")), ["a.flac", "d.flac"]);
}

// SYN-116
#[tokio::test]
async fn a_disk_thats_too_small_says_so_and_they_can_go_back() {
    let r = Rig::new().await;
    let e = r.signed_in("luke").await;
    switch(&e, "p", true);
    all_here(&e, 3).await;
    let disk = r.dir.path().join("disk");
    e.downloads.folders.no_room.store(true, Ordering::SeqCst);
    e.downloads.choose_folder(Some(disk.clone())).await.expect("chosen");
    let full = || matches!(e.downloads.shown().stuck, Some(Stuck::Full(_)));
    until("it says so", || e.downloads.shown().moving && full()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(full(), "and goes on saying so");
    assert!(["a", "b", "c"].iter().all(|s| e.downloads.file(s).is_some()));
    e.downloads.folders.no_room.store(false, Ordering::SeqCst);
    e.downloads.choose_folder(None).await.expect("back");
    until("back", || !e.downloads.shown().moving && e.downloads.shown().stuck.is_none()).await;
    assert_eq!((r.files().len(), e.downloads.folder(), r.server.count("download")), (3, None, 3));
}

#[tokio::test]
async fn a_file_somebody_deleted_is_fetched_again() {
    let r = Rig::new().await;
    let e = r.signed_in("luke").await;
    switch(&e, "p", true);
    all_here(&e, 3).await;
    quit(e).await;
    fs::remove_file(r.data().join("music/b.flac")).expect("gone");
    let e = r.start();
    until("it's back", || r.files().len() == 3).await;
    all_here(&e, 3).await;
}

#[tokio::test]
async fn a_guest_downloads_nothing() {
    let r = Rig::new().await;
    let e = r.start();
    assert!(!e.downloads.switch(&playlist("p"), true));
}
