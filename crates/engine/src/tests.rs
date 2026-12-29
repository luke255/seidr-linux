//! The engine whole, against a fake server, with its waits fifty times shorter.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use seidr_core::load::Page;
use seidr_core::server::{Error, Login};
use tokio::sync::broadcast;

use crate::bus::{Change, Edited, Hook, LOVED, SyncAsk};
use crate::server::tests::{LISTS, account, alice, quick};
use crate::testing::{Answer, Asked, FakeKeys, Server, until};
use crate::{Boxed, Dirs, Engine, Pace, Setup, StartError, lock};

const PACE: u32 = 50;

pub(crate) struct Rig {
    pub engine: Engine,
    pub dir: tempfile::TempDir,
}

pub(crate) fn start(dir: tempfile::TempDir) -> Rig {
    let dirs = Dirs { data: dir.path().join("data"), cache: dir.path().join("cache") };
    let setup = Setup { limits: quick(), pace: Pace(PACE), ..Setup::new(dirs, "test", FakeKeys::open()) };
    Rig { engine: Engine::start(setup).expect("starts"), dir }
}

pub(crate) fn rig() -> Rig {
    start(tempfile::tempdir().expect("folder"))
}

pub(crate) async fn a_moment() {
    tokio::time::sleep(Duration::from_millis(150)).await;
}

/// Navidrome with one playlist and a stream of events.
struct Fake {
    server: Server,
    feed: broadcast::Sender<Vec<u8>>,
    lists: Arc<Mutex<String>>,
    scan: Arc<Mutex<u64>>,
}

impl Fake {
    async fn start() -> Fake {
        let (feed, _) = broadcast::channel(64);
        let lists = Arc::new(Mutex::new(LISTS.to_owned()));
        let scan = Arc::new(Mutex::new(1));
        let server = Server::start(Fake::answers(&feed, &lists, &scan)).await;
        Fake { server, feed, lists, scan }
    }

    fn answers(
        feed: &broadcast::Sender<Vec<u8>>,
        lists: &Arc<Mutex<String>>,
        scan: &Arc<Mutex<u64>>,
    ) -> impl Fn(&Asked) -> Answer + Send + Sync + 'static {
        let (feed, lists, scan) = (feed.clone(), lists.clone(), scan.clone());
        move |a| match a.what() {
            "login" => Answer::json(r#"{"token":"t"}"#),
            "events" => Answer::stream("text/event-stream", feed.subscribe()),
            "getPlaylists" => Answer::ok(&lock(&lists)),
            "getScanStatus" => {
                let n = *lock(&scan);
                Answer::ok(&format!(r#""scanStatus":{{"scanning":false,"count":{n},"lastScan":"2026-12-{n:02}"}}"#))
            }
            _ => Answer::ok(""),
        }
    }

    fn say(&self, event: &str, data: &str) {
        self.feed.send(format!("event: {event}\ndata: {data}\n\n").into()).expect("somebody's listening");
    }
}

/// Notes what it's told.
#[derive(Default)]
struct Ear {
    heard: Mutex<Vec<String>>,
    loved: AtomicBool,
    wants_ours: AtomicBool,
    minutes: AtomicUsize,
}

impl Ear {
    fn note(&self, s: &str) {
        lock(&self.heard).push(s.into());
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.heard))
    }
}

impl Hook for Ear {
    fn music(&self) {
        self.note("music");
    }
    fn stars(&self) -> Boxed<'_, bool> {
        self.note("stars");
        Box::pin(async { self.loved.load(Ordering::SeqCst) })
    }
    fn playlists(&self, ids: &[String]) {
        self.note(&ids.join(","));
    }
    fn every_minute(&self) -> Boxed<'_, ()> {
        self.minutes.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {})
    }
    fn listening(&self) -> bool {
        self.note("listening");
        self.wants_ours.load(Ordering::SeqCst)
    }
    fn sharing(&self) -> bool {
        self.note("sharing");
        false
    }
    fn own_queue(&self) -> bool {
        self.note("own");
        false
    }
}

/// Everything heard so far, and nothing more to come for a while.
pub(crate) async fn all<T: Clone + crate::bus::Everything>(from: &mut crate::bus::Heard<T>) -> Vec<T> {
    let mut out = vec![];
    while let Ok(Some(t)) = tokio::time::timeout(Duration::from_millis(150), from.next()).await {
        out.push(t);
    }
    out
}

async fn listening() -> (Rig, Fake, Arc<Ear>) {
    let (rig, fake, ear) = (rig(), Fake::start().await, Arc::new(Ear::default()));
    rig.engine.bus.hook(ear.clone());
    rig.engine.sign_in_as(Some(alice(&fake.server.url()))).expect("in");
    rig.engine.live.look(true);
    let connected = rig.engine.live.connected();
    until("live", || *connected.borrow() && rig.engine.listing.now().is_some()).await;
    until("the scan's noted", || fake.server.count("getScanStatus") == 1).await;
    a_moment().await;
    ear.take();
    (rig, fake, ear)
}

// LIB-017, SET-090, LIB-016
#[tokio::test]
async fn notices_the_server_going_and_coming_back() {
    let (rig, mut server) = (rig(), Server::start(|_| Answer::ok("")).await);
    let e = &rig.engine;
    let mut syncs = e.bus.syncs();
    e.sign_in_as(Some(alice(&server.url()))).expect("in");
    until("a ping on signing in", || server.count("ping") == 1).await;
    // Its answer's read before the server goes, or it'd count as the server coming back.
    a_moment().await;
    server.down().await;
    assert!(e.client().expect("in").strict.playlists().await.is_err());
    assert!(!e.status.online());
    assert_eq!(all(&mut syncs).await, []);
    server.up().await;
    // 30 s, fifty times shorter, and nobody does anything.
    until("it's back", || e.status.online()).await;
    assert_eq!(all(&mut syncs).await, [SyncAsk::All]);
    let pings = server.count("ping");
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(server.count("ping"), pings, "none while all's well");
    assert_eq!(e.status.now().returns, 1);
}

// SET-088
#[tokio::test]
async fn ten_asks_during_a_slow_ping_make_one_more() {
    let (rig, server) = (rig(), Server::start(|_| Answer::ok("").after(Duration::from_millis(200))).await);
    rig.engine.sign_in_as(Some(alice(&server.url()))).expect("in");
    until("the first", || server.count("ping") == 1).await;
    (0..10).for_each(|_| rig.engine.status.doubt());
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(server.count("ping"), 2);
}

// SET-089, LIB-017
#[tokio::test]
async fn a_burst_of_network_changes_makes_one_ping() {
    let (rig, server) = (rig(), Server::start(|_| Answer::ok("")).await);
    let e = &rig.engine;
    e.sign_in_as(Some(alice(&server.url()))).expect("in");
    until("the first", || server.count("ping") == 1).await;
    let mut syncs = e.bus.syncs();
    for n in 0..6 {
        e.set_network(n % 2 == 1, false);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    a_moment().await;
    assert_eq!(server.count("ping"), 2);
    // It's on this computer, so no network was no matter.
    assert_eq!(all(&mut syncs).await, []);
    e.set_network(false, false);
    assert!(e.status.online());
}

// LIB-017
#[tokio::test]
async fn waking_asks_again_at_once_on_a_new_connection() {
    let (rig, server) = (rig(), Server::start(|_| Answer::ok("")).await);
    rig.engine.sign_in_as(Some(alice(&server.url()))).expect("in");
    until("the first", || server.count("ping") == 1).await;
    a_moment().await;
    let before = server.connections();
    rig.engine.woke();
    until("another", || server.count("ping") == 2).await;
    assert_eq!(server.connections(), before + 1);
}

// LIB-034, LIB-039
#[tokio::test]
async fn everything_changed() {
    let (rig, fake, ear) = listening().await;
    let (mut syncs, mut changes) = (rig.engine.bus.syncs(), rig.engine.bus.changes());
    let lists = fake.server.count("getPlaylists");
    fake.say("refreshResource", r#"{"*":"*"}"#);
    until("a listing", || fake.server.count("getPlaylists") > lists).await;
    assert_eq!(all(&mut syncs).await, [SyncAsk::All]);
    assert_eq!(all(&mut changes).await, [Change::Music]);
    assert_eq!(ear.take(), ["music"]);
}

// LIB-038
#[tokio::test]
async fn a_scan_that_ends() {
    let (rig, fake, _ear) = listening().await;
    let (mut syncs, mut changes) = (rig.engine.bus.syncs(), rig.engine.bus.changes());
    fake.say("scanStatus", r#"{"scanning":true,"count":1}"#);
    assert_eq!(all(&mut changes).await, []);
    fake.say("scanStatus", r#"{"scanning":false,"count":9}"#);
    assert_eq!(all(&mut changes).await, [Change::Music]);
    assert_eq!(all(&mut syncs).await, [SyncAsk::All]);
}

// LIB-037
#[tokio::test]
async fn a_scan_that_was_missed() {
    let (rig, fake, _ear) = listening().await;
    let mut changes = rig.engine.bus.changes();
    let connected = rig.engine.live.connected();
    let again = async |n| {
        rig.engine.live.look(false);
        until("hung up", || !*connected.borrow()).await;
        rig.engine.live.look(true);
        until("asked", || fake.server.count("getScanStatus") == n).await;
    };
    again(2).await;
    assert_eq!(all(&mut changes).await, [], "nothing new");
    *lock(&fake.scan) = 7;
    again(3).await;
    assert_eq!(all(&mut changes).await, [Change::Music]);
}

// LIB-040, LIB-041
#[tokio::test]
async fn our_own_lists() {
    let (rig, fake, ear) = listening().await;
    let (mut syncs, mut changes) = (rig.engine.bus.syncs(), rig.engine.bus.changes());
    let lists = fake.server.count("getPlaylists");
    fake.say("nowPlayingCount", r#"{"count":1}"#);
    until("listening", || !lock(&ear.heard).is_empty()).await;
    assert_eq!(ear.take(), ["listening"]);
    // One it doesn't know may be ours: nobody wants it, so one look for the lot.
    for _ in 0..3 {
        fake.say("refreshResource", r#"{"playlist":["new"]}"#);
    }
    until("a look", || fake.server.count("getPlaylists") == lists + 1).await;
    a_moment().await;
    assert_eq!(fake.server.count("getPlaylists"), lists + 1);
    assert_eq!(ear.take(), ["listening", "sharing", "own"].repeat(3));
    // Listening now wants it, and will fetch the listing itself. Sharing hears all the same.
    ear.wants_ours.store(true, Ordering::SeqCst);
    fake.say("refreshResource", r#"{"playlist":["new"]}"#);
    a_moment().await;
    assert_eq!(ear.take(), ["listening", "sharing"]);
    assert_eq!(fake.server.count("getPlaylists"), lists + 1);
    assert_eq!((all(&mut syncs).await, all(&mut changes).await), (vec![], vec![]));
}

#[tokio::test]
async fn edits_in_a_row_sync_once() {
    let rig = rig();
    let bus = &rig.engine.bus;
    let mut syncs = bus.syncs();
    ["p1", "p2", "p1"].iter().for_each(|id| bus.edited(id));
    let these = SyncAsk::These(["playlist:p1".to_owned(), "playlist:p2".to_owned()].into());
    let first = tokio::time::timeout(Duration::from_secs(20), syncs.next()).await;
    assert_eq!(first.expect("in time"), Some(these));
    assert_eq!(all(&mut syncs).await, []);
}

// LIB-042, LIB-043, LIB-046
#[tokio::test]
async fn a_playlist_and_loves_changed_elsewhere() {
    let (rig, fake, ear) = listening().await;
    let bus = &rig.engine.bus;
    let (mut syncs, mut edits, mut changes) = (bus.syncs(), bus.edits(), bus.changes());
    *lock(&fake.lists) =
        r#""playlists":{"playlist":[{"id":"p1","name":"One","songCount":3},{"id":"p2","name":"Two"}]}"#.into();
    fake.say("refreshResource", r#"{"playlist":["p1"]}"#);
    until("the count's right", || rig.engine.listing.now().is_some_and(|l| l.playlists.len() == 2)).await;
    assert_eq!(all(&mut edits).await.iter().filter(|e| **e == Edited::One("p2".into())).count(), 1);
    assert_eq!(ear.take(), ["p1", "stars"]);
    let these = SyncAsk::These(["playlist:p1".to_owned(), "playlist:p2".to_owned()].into());
    // In one go (`edits_in_a_row_sync_once`), or two if the listing was slow to come.
    let first = tokio::time::timeout(Duration::from_secs(20), syncs.next()).await.expect("in time");
    let asked: Vec<_> = first.into_iter().chain(all(&mut syncs).await).collect();
    assert!(asked.last() == Some(&these) && asked.len() <= 2, "{asked:?}");
    all(&mut changes).await;

    // A whole album loved: one fetch.
    ear.loved.store(true, Ordering::SeqCst);
    for n in 0..12 {
        fake.say("refreshResource", &format!(r#"{{"song":["s{n}"]}}"#));
    }
    assert_eq!(all(&mut changes).await, [Change::Annotations]);
    assert_eq!(ear.take(), ["stars"]);
    assert_eq!(all(&mut syncs).await, [SyncAsk::These([LOVED.to_owned()].into())]);
}

// LIB-034
#[tokio::test]
async fn a_dropped_stream_comes_back_by_itself() {
    let (rig, mut fake, _ear) = listening().await;
    let connected = rig.engine.live.connected();
    fake.server.down().await;
    until("it's noticed", || !*connected.borrow() && !rig.engine.status.online()).await;
    let streams = fake.server.count("events");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(fake.server.count("events"), streams, "no knocking while it's away");
    fake.server.up().await;
    until("it's back", || *connected.borrow()).await;
}

// LIB-034, LIB-231, LIB-232
#[tokio::test]
async fn a_server_without_events_is_asked_once() {
    for sign_in in [|| Answer::status(404), || Answer::new(200, "text/html", "<!DOCTYPE html>")] {
        let answers = move |a: &Asked| if a.what() == "login" { sign_in() } else { Answer::ok(LISTS) };
        let (rig, server) = (rig(), Server::start(answers).await);
        rig.engine.sign_in_as(Some(alice(&server.url()))).expect("in");
        rig.engine.live.look(true);
        // The listing's looked at all the same, every minute.
        let look = async |n| until("another look", || server.count("getPlaylists") >= n).await;
        for n in 3..=5 {
            look(n).await;
        }
        // For events, starred playlists and playlists' pictures, some of them sharing an answer. Not again at each look.
        let logins = server.count("login");
        assert!(logins >= 1);
        look(6).await;
        look(7).await;
        assert_eq!(server.count("login"), logins);
        assert_eq!(server.count("events"), 0);
        assert!(rig.engine.status.online());
    }
}

// LIB-035, LIB-036, LIB-048
#[tokio::test]
async fn listens_only_while_somebody_wants_it() {
    let (rig, fake, ear) = listening().await;
    let e = &rig.engine;
    let connected = e.live.connected();
    let on = || *connected.borrow();
    let keeper = e.live.keep();
    e.live.look(false);
    a_moment().await;
    assert!(on(), "kept");
    assert_eq!(fake.server.count("events"), 1, "the same stream");
    let (looks, minutes) = (fake.server.count("getPlaylists"), ear.minutes.load(Ordering::SeqCst));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(fake.server.count("getPlaylists"), looks, "nobody's looking");
    assert_eq!(ear.minutes.load(Ordering::SeqCst), minutes);
    drop(keeper);
    until("hung up", || !on()).await;
    until("closed", || fake.feed.receiver_count() == 0).await;

    let old = e.live.keep();
    until("on", on).await;
    e.sign_in_as(None).expect("in");
    until("hung up", || !on() && fake.feed.receiver_count() == 0).await;
    // What kept it open was the last person's.
    e.sign_in_as(Some(alice(&fake.server.url()))).expect("in");
    a_moment().await;
    assert!(!on());
    drop(old);
    let new = e.live.keep();
    until("on", on).await;
    // What was still being asked for the last person may have signed in once more.
    assert!(fake.server.count("login") >= 2, "the token went with them");
    drop(new);
    until("off", || !on()).await;
}

// LIB-044
#[tokio::test]
async fn pages_reload_once_a_burst_is_over() {
    let rig = rig();
    let mut album = rig.engine.reloads(Page::Other);
    let mut home = rig.engine.reloads(Page::Home);
    let quiet = async |r: &mut crate::engine::Reloads, ms| {
        tokio::time::timeout(Duration::from_millis(ms), r.next()).await.is_err()
    };
    for _ in 0..5 {
        rig.engine.bus.changed(Change::Music);
        assert!(quiet(&mut album, 20).await);
    }
    assert_eq!(home.next().await, Some(()));
    let began = std::time::Instant::now();
    assert_eq!(album.next().await, Some(()));
    assert!(began.elapsed() < Duration::from_millis(100), "3 s after the last, not the first");
    assert!(quiet(&mut album, 200).await);
    while !quiet(&mut home, 50).await {}
    rig.engine.bus.changed(Change::Annotations);
    assert!(quiet(&mut home, 300).await && quiet(&mut album, 1).await);
    assert_eq!(home.next().await, Some(()));
    assert!(quiet(&mut album, 100).await);
    rig.engine.bus.changed(Change::Kids);
    assert!(!quiet(&mut album, 50).await && !quiet(&mut home, 50).await);
}

// LIB-047
#[tokio::test]
async fn a_fresh_page_corrects_the_listing() {
    let list = |changed: &str, readonly: bool| {
        format!(r#"{{"id":"p1","name":"One","songCount":1,"changed":"{changed}","readonly":{readonly}}}"#)
    };
    let (rig, server) = (rig(), Server::start(|_| Answer::ok("")).await);
    let answer = |listed: String, page: String| {
        server.answer(move |a| match a.what() {
            "getPlaylists" => Answer::ok(&format!(r#""playlists":{{"playlist":[{listed}]}}"#)),
            "getPlaylist" => Answer::ok(&format!(r#""playlist":{page}"#)),
            _ => Answer::ok(""),
        });
    };
    let e = &rig.engine;
    e.sign_in_as(Some(alice(&server.url()))).expect("in");
    answer(list("a", false), list("a", false));
    e.listing.refresh().await.expect("listed");
    e.library.playlist("p1").await.expect("open");
    a_moment().await;
    assert_eq!(server.count("getPlaylists"), 1);
    answer(list("b", false), list("b", false));
    assert_eq!(e.library.playlist("p1").await.expect("open").name, "One");
    until("listed again", || server.count("getPlaylists") == 2).await;
    a_moment().await;
    // A smart one changes on every read.
    answer(list("b", true), list("c", true));
    e.library.playlist("p1").await.expect("open");
    a_moment().await;
    assert_eq!(server.count("getPlaylists"), 2);
}

// LIB-046, LIB-009
#[tokio::test]
async fn the_listing_is_whoever_is_in_use_and_never_goes_back() {
    let (rig, mut server) = (rig(), Server::start(|_| Answer::ok(LISTS)).await);
    let e = &rig.engine;
    let mut edits = e.bus.edits();
    e.sign_in_as(Some(alice(&server.url()))).expect("in");
    e.listing.refresh().await.expect("listed");
    assert_eq!(all(&mut edits).await, [], "the first says nothing");
    // The first asked for is the last to arrive.
    let n = AtomicUsize::new(0);
    server.answer(move |a| match (a.what(), n.fetch_add(1, Ordering::SeqCst)) {
        ("getPlaylists", 0) => Answer::ok(LISTS).after(Duration::from_millis(150)),
        _ => Answer::ok(r#""playlists":{"playlist":[]}"#),
    });
    let slow = async {
        tokio::time::sleep(Duration::from_millis(30)).await;
        e.listing.refresh().await
    };
    let _ = tokio::join!(e.listing.refresh(), slow);
    assert!(e.listing.now().expect("listed").playlists.is_empty(), "the newer stays");
    assert_eq!(all(&mut edits).await, [Edited::One("p1".into())]);
    server.down().await;
    let kept = e.listing.refresh().await.expect("kept");
    assert!(kept.kept && !e.listing.now().expect("listed").kept);

    e.sign_in_as(Some(account(&server.url(), "bob"))).expect("in");
    assert!(e.listing.now().is_none());
    assert_eq!(all(&mut edits).await, []);
}

// LIB-009, SET-074
#[tokio::test]
async fn a_restart_keeps_an_accounts_and_drops_a_visitors() {
    let (rig, mut server) = (rig(), Server::start(|_| Answer::ok(LISTS)).await);
    let who = alice(&server.url());
    rig.engine.sign_in_as(Some(who.clone())).expect("in");
    rig.engine.client().expect("in").screens.playlists().await.expect("answers");
    let cover = rig.engine.client().expect("in").cover("al", 300).expect("address").expose().clone();
    rig.engine.sign_in_as(None).expect("in");
    assert_eq!(rig.engine.client().err(), Some(Error::NotSignedIn));
    rig.engine.visitor(Some(Login::new(server.url(), "carol", "x"))).expect("in");
    rig.engine.client().expect("a visitor").screens.playlists().await.expect("answers");
    let Rig { engine, dir } = rig;
    let visitors = dir.path().join("cache/visitors");
    assert!(visitors.exists());
    // As if killed: nothing's tidied up.
    std::mem::forget(engine.client());
    drop(engine);
    server.down().await;
    let rig = start(dir);
    assert!(!visitors.exists());
    rig.engine.sign_in_as(Some(who)).expect("in");
    let client = rig.engine.client().expect("in");
    assert!(client.screens.playlists().await.expect("kept").kept);
    assert_eq!(client.cover("al", 300).expect("address").expose(), &cover);
}

// SET-097
#[tokio::test]
async fn only_plain_http_over_the_internet_is_exposed() {
    for url in ["http://8.8.8.8:4533", "http://[2001:4860:4860::8888]/music", "HTTP://8.8.8.8"] {
        assert!(crate::http::exposed(url).await, "{url}");
    }
    let fine =
        ["https://8.8.8.8", "http://192.168.1.20:4533", "http://100.101.2.3", "http://localhost:4533", "nonsense"];
    for url in fine.into_iter().chain(["http://no-such-place.invalid", "http://[::ffff:10.0.0.1]"]) {
        assert!(!crate::http::exposed(url).await, "{url}");
    }
}

#[test]
fn why_it_cant_start_is_an_answer() {
    let dir = tempfile::tempdir().expect("folder");
    let begin = || {
        let dirs = Dirs { data: dir.path().join("data"), cache: dir.path().join("cache") };
        Engine::start(Setup::new(dirs, "test", FakeKeys::open())).map(drop)
    };
    let file = dir.path().join("data");
    std::fs::write(&file, "in the way").expect("written");
    assert!(matches!(begin(), Err(StartError::Files(_))));
    std::fs::remove_file(&file).expect("gone");
    assert!(begin().is_ok(), "and another try can work");
    let newer = rusqlite::Connection::open(file.join("seidr.db")).expect("opens");
    newer.pragma_update(None, "user_version", 9999).expect("set");
    assert!(matches!(begin(), Err(StartError::Db(crate::db::DbError::Newer(9999)))));
    drop(newer);
    std::fs::remove_dir_all(&file).expect("gone");
    std::fs::create_dir(&file).expect("made");
    std::fs::write(file.join("seidr.db"), "nonsense, and more than a header's worth of it ".repeat(20))
        .expect("written");
    assert!(matches!(begin(), Err(StartError::Db(crate::db::DbError::Sql(_)))));
}
