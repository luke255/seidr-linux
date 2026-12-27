//! Plays: what counts as one, and that none is lost, whatever the server or the user does.

use std::sync::Arc;
use std::time::Duration;

use seidr_core::queue::Context;
use seidr_core::server::Login;
use seidr_core::server::model::Song;
use seidr_core::sound::next::Repeat;
use seidr_engine::accounts::Stage;
use seidr_engine::bus::SyncAsk;
use seidr_engine::db::{Store, own};
use seidr_engine::http::Limits;
use seidr_engine::testing::{Answer, Asked, FakeKeys, Server, until};
use seidr_engine::{Dirs, Engine, Pace, Setup, clock::now_ms};

use crate::bench::{Files, Ticker, files};

pub struct Rig {
    home: tempfile::TempDir,
    keys: Arc<FakeKeys>,
}

impl Rig {
    pub fn new() -> Rig {
        Rig { home: tempfile::tempdir().unwrap(), keys: FakeKeys::open() }
    }

    pub fn start(&self) -> Engine {
        let dirs = Dirs { data: self.home.path().join("data"), cache: self.home.path().join("cache") };
        let limits = Limits { connect: Duration::from_secs(2), ..Limits::default() };
        let output = Some(Box::new(Ticker::default()) as Box<_>);
        let e = Engine::start(Setup { output, limits, pace: Pace(20), ..Setup::new(dirs, "test", self.keys.clone()) })
            .unwrap();
        e.sound.set_songs(Arc::new(Files(files())));
        e
    }
}

fn fine(a: &Asked) -> Answer {
    match a.what() {
        "getUser" => Answer::ok(&format!(r#""user":{{"username":"{}"}}"#, a.field("u").unwrap_or_default())),
        "getPlaylists" => Answer::ok(r#""playlists":{}"#),
        _ => Answer::ok(""),
    }
}

/// Everybody's plays, as the server was told: who, what and when. Those it turned down too.
fn sent(s: &Server) -> Vec<(String, String, i64)> {
    let plays = s.asked().into_iter().filter(|a| a.what() == "scrobble" && a.field("submission").unwrap() == "true");
    plays.map(|a| (a.field("u").unwrap(), a.field("id").unwrap(), a.field("time").unwrap().parse().unwrap())).collect()
}

fn reported(s: &Server) -> Vec<String> {
    let all = s.asked().into_iter().filter(|a| a.what() == "scrobble" && a.field("submission").unwrap() == "false");
    all.map(|a| a.field("id").unwrap()).collect()
}

pub async fn sign_in(e: &Engine, s: &Server, name: &str) {
    e.accounts.sign_in(Login::new(s.url(), name, "pw"), false).await.unwrap();
}

fn unsent(e: &Engine) -> usize {
    let now = e.accounts.watch().borrow().clone();
    now.accounts.iter().map(|a| e.accounts.unsent(&a.id)).sum()
}

pub fn songs(ids: &[(&str, u32)]) -> Vec<Song> {
    ids.iter().map(|(id, secs)| Song { id: (*id).into(), duration: *secs, ..Song::default() }).collect()
}

pub const LONG: &str = "file/s48_0.flac";
pub const SHORT: &str = "file/s48_1.flac";

// PLY-066, 067, 069.
#[tokio::test(flavor = "multi_thread")]
async fn a_play_is_time_really_heard_once_for_each_start() {
    let s = Server::start(fine).await;
    let e = Rig::new();
    let e = (e.start(), e);
    let e = &e.0;
    sign_in(e, &s, "ann").await;
    let mut counted = e.scrobbles.counted();
    // Paused for a while first: a play begins when it's heard.
    e.queue.add(&songs(&[(LONG, 3), (SHORT, 1)]));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(sent(&s).is_empty() && reported(&s).is_empty());
    let played = now_ms();
    e.queue.play();
    until("reported", || reported(&s) == [LONG]).await;
    // Near its end without having heard it: it doesn't count, and the next one does.
    e.queue.seek(2.6);
    until("the short one counts", || sent(&s).len() == 1).await;
    let (who, song, at) = sent(&s).remove(0);
    assert_eq!((who.as_str(), song.as_str()), ("ann", SHORT));
    assert!((played + 200..now_ms() - 400).contains(&at), "when it began: {} after", at - played);
    let c = counted.recv().await.unwrap();
    assert_eq!((c.song.as_str(), c.at), (SHORT, at));
    // Back to its start after it's counted: still the same play. Over again by itself: another.
    e.queue.set_repeat(Repeat::One);
    let key = e.queue.shown().queue.current().unwrap().key.clone();
    e.queue.play_at(&key);
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(sent(&s).len(), 1);
    until("round again", || sent(&s).len() == 3).await;
    let all = sent(&s);
    assert!(all[1].2 < all[2].2 && all.iter().all(|p| p.1 == SHORT), "{all:?}");
    e.queue.pause();
    until("crossed out", || unsent(e) == 0).await;
}

// PLY-069: private listening. The play itself is always logged.
#[tokio::test(flavor = "multi_thread")]
async fn private_listening_reports_nothing_and_still_counts() {
    let s = Server::start(fine).await;
    let rig = Rig::new();
    let e = rig.start();
    sign_in(&e, &s, "ann").await;
    let who = e.in_use().borrow().now().cloned().unwrap();
    e.prefs.set(Store::Portable, &own("share_listening", &who), Some("false"));
    e.queue.start(&songs(&[(SHORT, 1)]), None, &Context::default(), None);
    until("counted", || sent(&s).len() == 1).await;
    assert!(reported(&s).is_empty());
}

// PLY-068. Heard while the server's away, by two people, over a restart: each is sent once, as theirs, with its time.
#[tokio::test(flavor = "multi_thread")]
async fn plays_wait_for_the_server_over_a_restart_and_another_account() {
    let mut s = Server::start(fine).await;
    let rig = Rig::new();
    let e = rig.start();
    sign_in(&e, &s, "ann").await;
    s.down().await;
    e.queue.start(&songs(&[(SHORT, 1)]), None, &Context::default(), None);
    let began = now_ms();
    until("written down", || unsent(&e) == 1).await;
    let written = now_ms();
    // Older ones, noted later. Sent as they're heard or as they wait, each has its own time.
    let client = e.client().unwrap();
    e.scrobbles.log(&client, "older", 1000);
    e.scrobbles.log(&client, "old", 2000);
    s.up().await;
    // Bob's here when it comes back.
    sign_in(&e, &s, "bob").await;
    until("sent", || sent(&s).len() == 3 && unsent(&e) == 0).await;
    let mut all = sent(&s);
    all.sort_by_key(|p| p.2);
    assert_eq!(all[..2], [("ann".into(), "older".into(), 1000), ("ann".into(), "old".into(), 2000)]);
    // When it was heard, however long it took to open, and not when it was sent.
    assert!(all[2].0 == "ann" && all[2].1 == SHORT && (began..=written).contains(&all[2].2), "{all:?}");
    // Quit with one waiting, and with the server still away at the next start.
    s.down().await;
    let bob = e.client().unwrap();
    e.scrobbles.log(&bob, "his", 3000);
    assert_eq!(unsent(&e), 1);
    tokio::time::sleep(Duration::from_millis(500)).await;
    drop((e, client, bob));
    let e = rig.start();
    let mut now = e.accounts.watch();
    now.wait_for(|n| n.stage == Stage::App).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(unsent(&e), 1);
    s.up().await;
    until("sent after all", || unsent(&e) == 0).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(sent(&s)[3..], [("bob".into(), "his".into(), 3000)], "once");
}

// PLY-068.
#[tokio::test(flavor = "multi_thread")]
async fn a_no_from_the_server_drops_a_play_only_at_the_next_sync_and_only_if_its_about_the_play() {
    let s = Server::start(fine).await;
    let rig = Rig::new();
    let e = rig.start();
    sign_in(&e, &s, "ann").await;
    let client = e.client().unwrap();
    // What signing in sets off is over.
    tokio::time::sleep(Duration::from_millis(300)).await;
    s.answer(|a| match a.field("id").as_deref() {
        Some("gone") => Answer::refused(70, "not found"),
        Some("broken") => Answer::status(500),
        _ => fine(a),
    });
    for (n, song) in ["gone", "broken", "fine"].into_iter().enumerate() {
        e.scrobbles.log(&client, song, n as i64);
    }
    until("asked", || sent(&s).len() == 3).await;
    until("one done", || unsent(&e) == 2).await;
    e.bus.sync(SyncAsk::All);
    until("the one it won't have goes", || unsent(&e) == 1).await;
    // The password's been changed on the server: nothing's lost.
    s.answer(|a| if a.what() == "scrobble" { Answer::refused(40, "wrong password") } else { fine(a) });
    let before = sent(&s).len();
    e.scrobbles.log(&client, "later", 9);
    e.bus.sync(SyncAsk::All);
    until("asked again", || sent(&s).len() >= before + 2).await;
    assert_eq!(unsent(&e), 2);
    s.answer(fine);
    e.bus.sync(SyncAsk::All);
    until("all sent", || unsent(&e) == 0).await;
    // Signed out, what's waiting goes too.
    s.answer(|a| if a.what() == "scrobble" { Answer::status(500) } else { fine(a) });
    e.scrobbles.log(&client, "never", 10);
    let ann = e.accounts.watch().borrow().in_use.clone().unwrap();
    assert_eq!(e.accounts.unsent(&ann), 1);
    e.accounts.sign_out(&ann).await;
    assert_eq!(
        e.db.with(|c| c.query_row("SELECT count(*) FROM pending_scrobble", [], |r| r.get::<_, i64>(0))).unwrap(),
        0
    );
}

// PLY-068: an answer that never comes, and Seiðr quits meanwhile.
#[tokio::test(flavor = "multi_thread")]
async fn quitting_while_a_play_is_on_its_way_keeps_it() {
    let s = Server::start(fine).await;
    let rig = Rig::new();
    let e = rig.start();
    sign_in(&e, &s, "ann").await;
    s.answer(|a| if a.what() == "scrobble" { Answer::hang() } else { fine(a) });
    e.scrobbles.log(&e.client().unwrap(), "x", 5);
    until("asked", || sent(&s).len() == 1).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    drop(e);
    s.answer(fine);
    let e = rig.start();
    until("sent", || sent(&s).len() == 2).await;
    until("and crossed out", || unsent(&e) == 0).await;
}
