//! Written by A1's checker, not its builder: the engine through its front door against a server that lies, dies and dawdles.

#![allow(clippy::unwrap_used, reason = "a test: where it stops is what's wrong")]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::bus::Hook;
use crate::http::{Http, Limits};
use crate::session::Who;
use crate::{Dirs, Engine, Pace, Setup};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use seidr_core::server::model::Playlist;
use seidr_core::server::{AccountId, Error, Login, PlaylistChange, Secret, Starred, md5};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

#[derive(Clone, Debug)]
struct Asked {
    method: String,
    target: String,
    head: String,
    body: Vec<u8>,
}

impl Asked {
    fn what(&self) -> &str {
        let path = self.target.split('?').next().unwrap();
        path.rsplit('/').next().unwrap().trim_end_matches(".view")
    }

    fn field(&self, name: &str) -> Option<String> {
        let query = self.target.split_once('?').map_or("", |(_, q)| q);
        url::form_urlencoded::parse(query.as_bytes()).find(|(k, _)| k == name).map(|(_, v)| v.into_owned())
    }
}

enum Act {
    Say(u16, &'static str, Vec<u8>),
    /// Says it's this much longer than it is, and hangs up.
    Short(Vec<u8>, usize),
    Hang,
    After(u64, Box<Act>),
    /// For ever.
    Endless,
    /// This, and then nothing more, still open.
    Open(Vec<u8>),
}

impl Act {
    /// A 302 to there.
    fn to(self, url: &str) -> Act {
        let kind = format!("x\r\nlocation: {url}/rest/ping.view");
        Act::Say(302, Box::leak(kind.into_boxed_str()), vec![])
    }
}

fn ok(fields: &str) -> Act {
    let comma = if fields.is_empty() { "" } else { "," };
    Act::Say(200, "application/json", reply(&format!("{comma}{fields}")))
}

fn reply(fields: &str) -> Vec<u8> {
    format!(r#"{{"subsonic-response":{{"status":"ok","version":"1.16.1"{fields}}}}}"#).into_bytes()
}

type Rule = dyn Fn(&Asked) -> Act + Send + Sync;

struct Front {
    url: String,
    asked: Arc<Mutex<Vec<Asked>>>,
    rule: Arc<Mutex<Arc<Rule>>>,
    open: Arc<AtomicUsize>,
    freeze: watch::Sender<u32>,
}

impl Front {
    async fn start(rule: impl Fn(&Asked) -> Act + Send + Sync + 'static) -> Front {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let front = Front {
            url: format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port()),
            asked: Arc::default(),
            rule: Arc::new(Mutex::new(Arc::new(rule))),
            open: Arc::default(),
            freeze: watch::Sender::new(0),
        };
        let (asked, rule, open, freeze) =
            (front.asked.clone(), front.rule.clone(), front.open.clone(), front.freeze.clone());
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let (asked, rule, open, mut frozen) = (asked.clone(), rule.clone(), open.clone(), freeze.subscribe());
                tokio::spawn(async move {
                    open.fetch_add(1, Ordering::SeqCst);
                    let mut serving = std::pin::pin!(serve(socket, asked, rule));
                    tokio::select! {
                        _ = &mut serving => { open.fetch_sub(1, Ordering::SeqCst); }
                        // As a socket is after a sleep, or on a network that's gone: still open, and nobody there.
                        _ = frozen.changed() => std::future::pending().await,
                    }
                });
            }
        });
        front
    }

    fn rule(&self, rule: impl Fn(&Asked) -> Act + Send + Sync + 'static) {
        *self.rule.lock().unwrap() = Arc::new(rule);
    }

    /// Every connection there is now goes dead; new ones are fine.
    fn freeze(&self) {
        self.freeze.send_modify(|n| *n += 1);
    }

    fn count(&self, what: &str) -> usize {
        self.asked.lock().unwrap().iter().filter(|a| a.what() == what).count()
    }

    fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }
}

/// None once they've hung up.
async fn serve(mut socket: TcpStream, asked: Arc<Mutex<Vec<Asked>>>, rule: Arc<Mutex<Arc<Rule>>>) -> Option<()> {
    loop {
        let mut head = vec![];
        while !head.ends_with(b"\r\n\r\n") {
            head.push(socket.read_u8().await.ok()?);
        }
        let head = String::from_utf8(head).unwrap();
        let length =
            head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:")?.trim().parse().ok());
        let mut body = vec![0; length.unwrap_or(0)];
        socket.read_exact(&mut body).await.ok()?;
        let mut first = head.split(' ');
        let (method, target) = (first.next()?.to_owned(), first.next()?.to_owned());
        let one = Asked { method, target, head, body };
        asked.lock().unwrap().push(one.clone());
        let rule = rule.lock().unwrap().clone();
        let mut act = rule(&one);
        while let Act::After(ms, next) = act {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            act = *next;
        }
        let (status, kind, body, longer) = match act {
            Act::Say(status, kind, body) => (status, kind, body, 0),
            Act::Short(body, longer) => (200, "application/json", body, longer),
            Act::Hang | Act::After(..) => std::future::pending().await,
            Act::Open(body) => {
                let head = b"HTTP/1.1 200 X\r\ncontent-type: text/event-stream\r\n\r\n";
                socket.write_all(&[head, &body[..]].concat()).await.ok()?;
                // Until they hang up.
                let _ = socket.read_u8().await;
                return None;
            }
            Act::Endless => {
                socket.write_all(b"HTTP/1.1 200 X\r\ncontent-type: application/json\r\n\r\n").await.ok()?;
                loop {
                    socket.write_all(&[b' '; 65536]).await.ok()?;
                }
            }
        };
        let head = format!(
            "HTTP/1.1 {status} X\r\ncontent-type: {kind}\r\nx-total-count: 10\r\ncontent-length: {}\r\n\r\n",
            body.len() + longer
        );
        socket.write_all(&[head.as_bytes(), &body].concat()).await.ok()?;
        if longer > 0 {
            return None;
        }
    }
}

struct App {
    engine: Engine,
    dir: tempfile::TempDir,
}

/// What must never be in a line of ours: a password, a token, or an address with either in it.
const SECRETS: [&str; 7] = ["sesame-9", "tok-", "jwt", "&t=", "&s=", "127.0.0.1", "/rest/"];
static LEAKS: Mutex<Vec<String>> = Mutex::new(vec![]);
static LINES: AtomicUsize = AtomicUsize::new(0);

struct Ears;
impl log::Log for Ears {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, r: &log::Record<'_>) {
        let line = format!("{}: {}", r.target(), r.args());
        if r.target().starts_with("seidr") {
            LINES.fetch_add(1, Ordering::SeqCst);
            if SECRETS.iter().any(|s| line.contains(s)) {
                LEAKS.lock().unwrap().push(line);
            }
        }
    }
    fn flush(&self) {}
}

impl Drop for App {
    fn drop(&mut self) {
        let leaks = std::mem::take(&mut *LEAKS.lock().unwrap());
        assert!(leaks.is_empty() || std::thread::panicking(), "logged: {leaks:?}");
    }
}

const QUICK: Limits =
    Limits { connect: Duration::from_secs(2), screens: Duration::from_secs(2), truth: Duration::from_secs(3) };

fn app_in(dir: tempfile::TempDir, limits: Limits, pace: u32) -> App {
    if log::set_logger(&Ears).is_ok() {
        log::set_max_level(log::LevelFilter::Trace);
    }
    let dirs = Dirs { data: dir.path().join("data"), cache: dir.path().join("cache") };
    App {
        engine: Engine::start(Setup {
            limits,
            pace: Pace(pace),
            ..Setup::new(dirs, "test", crate::testing::FakeKeys::open())
        })
        .unwrap(),
        dir,
    }
}

fn app() -> App {
    app_in(tempfile::tempdir().unwrap(), QUICK, 20)
}

fn who(url: &str, name: &str) -> Who {
    Who::account(AccountId::new("main", name), Login::new(url, name, "sesame-9"))
}

async fn until(what: &str, mut is: impl FnMut() -> bool) {
    for _ in 0..1000 {
        if is() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never happened: {what}");
}

async fn a_while(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

/// Everything `status` goes through until it's dropped: true for each time it went offline.
fn flickers(engine: &Engine) -> Arc<AtomicUsize> {
    let (n, mut status) = (Arc::new(AtomicUsize::new(0)), engine.status.watch());
    let out = n.clone();
    tokio::spawn(async move {
        while status.changed().await.is_ok() {
            if !status.borrow_and_update().online() {
                n.fetch_add(1, Ordering::SeqCst);
            }
        }
    });
    out
}

const LISTS: &str = r#""playlists":{"playlist":[{"id":"p1","name":"One","songCount":2,"changed":"a","owner":"alice"},{"id":"p2","name":"Two","songCount":1,"changed":"b","owner":"alice"}]}"#;

fn plain(a: &Asked) -> Act {
    match a.what() {
        "login" => Act::Say(404, "text/plain", vec![]),
        "getPlaylists" => ok(LISTS),
        "getStarred2" => ok(r#""starred2":{"song":[]}"#),
        "getScanStatus" => ok(r#""scanStatus":{"scanning":false,"count":1}"#),
        "getAlbum" => ok(r#""album":{"id":"a","name":"A"}"#),
        _ => ok(""),
    }
}

// LIB-017, SET-089, SET-090: waking with connections that are dead without knowing it.
#[tokio::test(flavor = "multi_thread")]
async fn waking_never_looks_like_the_server_went() {
    assert_eq!(wakes(false).await, 0, "with nobody looking");
    let went = wakes(true).await;
    assert_eq!(went, 0, "went offline after waking, {went} times of 10, with the server there all along");
}

/// How many wakes of ten turned it offline.
async fn wakes(looked_at: bool) -> usize {
    let mut went = 0;
    for _ in 0..10 {
        let (front, app) = (Front::start(plain).await, app());
        app.engine.sign_in_as(Some(who(&front.url, "alice"))).unwrap();
        app.engine.live.look(looked_at);
        until("a ping", || (front.count("getPlaylists") > 0 || !looked_at) && front.count("ping") > 0).await;
        a_while(200).await;
        let off = flickers(&app.engine);
        front.freeze();
        app.engine.woke();
        a_while(2600).await;
        went += usize::from(off.load(Ordering::SeqCst) > 0);
    }
    went
}

// The same for what was under way when the network changed: the server has answered on the new one since.
#[tokio::test(flavor = "multi_thread")]
async fn what_was_under_way_on_the_last_network_says_nothing_of_this_one() {
    let (front, app) = (Front::start(plain).await, app());
    app.engine.sign_in_as(Some(who(&front.url, "alice"))).unwrap();
    until("a ping", || front.count("ping") > 0).await;
    a_while(200).await;
    front.rule(|a| if a.what() == "getAlbum" { Act::Hang } else { plain(a) });
    let library = app.engine.library.clone();
    let page = app.engine.spawn(async move { library.album("a").await });
    until("asked", || front.count("getAlbum") == 1).await;
    let pings = front.count("ping");
    app.engine.set_network(true, false);
    until("a ping on the new network", || front.count("ping") > pings).await;
    a_while(200).await;
    assert!(app.engine.status.online());
    let off = flickers(&app.engine);
    a_while(2500).await;
    drop(page);
    println!("offline {} times", off.load(Ordering::SeqCst));
    assert_eq!(off.load(Ordering::SeqCst), 0, "a request from before the change turned the app offline");
}

/// What history would be told.
#[derive(Default)]
struct History(Mutex<Vec<usize>>);
impl Hook for History {
    fn listed(&self, _: &Who, all: &[Playlist]) {
        self.0.lock().unwrap().push(all.len());
    }
}

// LIB-005, LIB-008, LIB-065: "ok" without what was asked for.
#[tokio::test(flavor = "multi_thread")]
async fn an_ok_with_nothing_in_it_isnt_an_empty_library() {
    let (front, app) = (Front::start(plain).await, app());
    let history = Arc::new(History::default());
    app.engine.bus.hook(history.clone());
    app.engine.sign_in_as(Some(who(&front.url, "alice"))).unwrap();
    assert_eq!(app.engine.library.refresh_playlists().await.unwrap().len(), 2);
    front.rule(|a| if a.what() == "getPlaylists" { ok("") } else { plain(a) });
    let shown = app.engine.library.refresh_playlists().await.map(|l| l.len());
    let told = history.0.lock().unwrap().clone();
    front.rule(|_| Act::Say(503, "text/plain", vec![]));
    let kept = app.engine.library.refresh_playlists().await.map(|l| l.len());
    assert!(!told.contains(&0), "history was told every playlist is gone (shown {shown:?}, last seen {kept:?})");
    assert_eq!(kept, Ok(2), "the last good listing was written over");
}

// LIB-007, LIB-011: cut anywhere, by a connection that broke or a proxy that says that's all.
#[tokio::test(flavor = "multi_thread")]
async fn half_a_reply_is_never_an_answer() {
    let (front, app) = (Front::start(plain).await, app());
    app.engine.sign_in_as(Some(who(&front.url, "alice"))).unwrap();
    let client = app.engine.client().unwrap();
    let whole = reply(&format!(",{LISTS}"));
    for at in 0..whole.len() {
        let part = whole[..at].to_vec();
        front.rule(move |_| {
            if at % 2 == 0 { Act::Say(200, "application/json", part.clone()) } else { Act::Short(part.clone(), 9) }
        });
        let e = client.strict.playlists().await.expect_err("cut");
        assert!(e.out_of_reach() && !e.refused_for_good() && !e.not_found(), "cut at {at}: {e:?}");
        let e = client.strict.star(Starred::Id("s"), true).await.expect_err("cut");
        assert!(e.maybe_done() && !e.refused_for_good(), "cut at {at}: {e:?}");
    }
    assert!(client.screens.playlists().await.is_err(), "nothing cut was kept");
    assert!(LINES.load(Ordering::SeqCst) > 0, "the log is listened to");
}

// LIB-011: nothing a proxy says while the server restarts is the server's refusal, of any write.
#[tokio::test(flavor = "multi_thread")]
async fn a_proxy_never_refuses_for_the_server() {
    let (front, app) = (Front::start(plain).await, app());
    app.engine.sign_in_as(Some(who(&front.url, "alice"))).unwrap();
    let client = app.engine.client().unwrap();
    for code in [500, 502, 503, 504, 404, 429, 401, 403, 413] {
        front.rule(move |a| match a.what() {
            "login" => Act::Say(200, "application/json", br#"{"token":"tok-77"}"#.to_vec()),
            _ => Act::Say(code, "text/html", b"<html>no</html>".to_vec()),
        });
        let s = &client.strict;
        let change = PlaylistChange { add: vec!["x".into()], ..Default::default() };
        let all = [
            s.scrobble("s", 1, true).await.unwrap_err(),
            s.star(Starred::Id("s"), true).await.unwrap_err(),
            s.update_playlist("p", &change).await.unwrap_err(),
            s.replace_songs("p", &["x".into()]).await.unwrap_err(),
            s.delete_playlist("p").await.unwrap_err(),
            s.create_playlist("p", &[]).await.unwrap_err(),
            s.playlist("p").await.map(drop).unwrap_err(),
            client.native().unwrap().delete_playlist("p").await.unwrap_err(),
        ];
        for (n, e) in all.iter().enumerate() {
            assert!(!e.refused_for_good() && !e.not_found() && !e.gone(), "{code} for {n}: {e:?}");
            assert_eq!(e.out_of_reach(), (502..=504).contains(&code), "{code} for {n}: {e:?}");
        }
        assert_eq!(app.engine.status.now().reachable, !(502..=504).contains(&code), "{code}");
    }
}

// LIB-005: no status at all isn't the server's no, which would throw a waiting play away.
#[tokio::test(flavor = "multi_thread")]
async fn a_reply_that_says_neither_yes_nor_no() {
    let (front, app) = (Front::start(plain).await, app());
    app.engine.sign_in_as(Some(who(&front.url, "alice"))).unwrap();
    let client = app.engine.client().unwrap();
    let mut wrong = vec![];
    for body in [
        r#"{"subsonic-response":{}}"#,
        r#"{"subsonic-response":{"status":null}}"#,
        "{}",
        "null",
        "[]",
        r#"{"error":"x"}"#,
    ] {
        front.rule(move |_| Act::Say(200, "application/json", body.into()));
        let e = client.strict.scrobble("s", 1, true).await.unwrap_err();
        if e.refused_for_good() {
            wrong.push((body, e));
        }
    }
    assert!(wrong.is_empty(), "a play would be dropped: {wrong:?}");
}

// LIB-012, LIB-055, LIB-009: two people on one slow server, back and forth.
#[tokio::test(flavor = "multi_thread")]
async fn nobody_sees_or_does_anothers() {
    // Each answer has the name it was asked with in it.
    let front = Front::start(|a| {
        let me = a.field("u").unwrap_or_default();
        let answer = match a.what() {
            "login" => {
                let body = String::from_utf8_lossy(&a.body).into_owned();
                let me = if body.contains("alice") { "alice" } else { "bo" };
                Act::Say(200, "application/json", format!(r#"{{"token":"tok-{me}"}}"#).into())
            }
            "getPlaylists" => {
                ok(&format!(r#""playlists":{{"playlist":[{{"id":"p","name":"{me}'s","owner":"{me}"}}]}}"#))
            }
            "getStarred2" => ok(&format!(r#""starred2":{{"song":[{{"id":"{me}-loves"}}]}}"#)),
            "getAlbum" => ok(&format!(r#""album":{{"id":"a","name":"{me}"}}"#)),
            "getArtists" => ok(&format!(r#""artists":{{"index":[{{"artist":[{{"id":"1","name":"{me}"}}]}}]}}"#)),
            _ => ok(""),
        };
        Act::After(30, Box::new(answer))
    })
    .await;
    let app = app();
    let people = [who(&front.url, "alice"), who(&front.url, "bo")];
    let wrong = Arc::new(Mutex::new(vec![]));
    for n in 0..60 {
        let me = &people[n % 2];
        app.engine.sign_in_as(Some(me.clone())).unwrap();
        // From when that returns until the next one, nothing of the other's shows.
        for _ in 0..3 {
            let lib = &app.engine.library;
            let mut shown: Vec<_> = lib.loved().borrow().songs.iter().cloned().collect();
            shown.extend(lib.playlists().borrow().iter().flat_map(|l| l.iter()).map(|p| p.name.clone()));
            if shown.iter().any(|s| !s.starts_with(&me.login.username)) {
                wrong.lock().unwrap().push(format!("{} is shown {shown:?}", me.login.username));
            }
            a_while([1, 15, 27, 7][n % 4]).await;
        }
        let (library, name) = (app.engine.library.clone(), me.login.username.clone());
        let (bad, in_use) = (wrong.clone(), app.engine.in_use());
        app.engine
            .spawn(async move {
                // Whoever was in use both before and after a call was asked is who it's for.
                let me = || in_use.borrow().now().map(|w| w.login.username.clone());
                let before = me();
                let (album, after_album) = (library.album("a").await, me());
                let album = album.map(|a| a.name.clone());
                let (artists, after_artists) = (library.artists(true).await, me());
                let artists = artists.map(|a| a[0].name.clone());
                if before.as_ref() == Some(&name) {
                    for (what, got, after) in [("album", album, after_album), ("artists", artists, after_artists)] {
                        if after.as_ref() == Some(&name) && got.as_ref().is_ok_and(|g| *g != name) {
                            bad.lock().unwrap().push(format!("{name} asked for {what} and got {got:?}"));
                        }
                    }
                }
            })
            .detach();
        a_while([2, 45, 80, 20][n % 4]).await;
    }
    a_while(500).await;
    assert_eq!(*wrong.lock().unwrap(), Vec::<String>::new());

    // A native request as each, with whoever's in use changing half-way: always one's own token.
    let alice = app.engine.client_of(&people[0]).unwrap();
    let ask = {
        let c = alice.clone();
        app.engine.spawn(async move { c.native().unwrap().delete_playlist("mine").await })
    };
    app.engine.sign_in_as(Some(people[1].clone())).unwrap();
    app.engine.sign_in_as(Some(people[0].clone())).unwrap();
    app.engine.sign_in_as(Some(people[1].clone())).unwrap();
    ask.await.unwrap();
    let sent = front.asked().into_iter().find(|a| a.method == "DELETE").unwrap();
    assert!(sent.head.contains("Bearer tok-alice"), "{}", sent.head);
}

// LIB-009, SET-099: an account that signs out leaves nothing, however late its answers and whatever password it had.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_brings_a_signed_out_accounts_folder_back() {
    assert!(!comes_back(0).await, "it came back");
    assert!(!comes_back(13).await, "it came back, once enough others had been in use");
}

async fn comes_back(others: usize) -> bool {
    let (front, app) = (Front::start(|a| Act::After(150, Box::new(plain(a)))).await, app());
    let responses = app.dir.path().join("data/responses");
    let old = who(&front.url, "alice");
    let mut new = old.clone();
    new.login.password = Secret::new("another");
    app.engine.sign_in_as(Some(old.clone())).unwrap();
    app.engine.library.refresh_playlists().await.unwrap();
    assert_eq!(std::fs::read_dir(&responses).unwrap().count(), 1);
    use std::os::unix::fs::PermissionsExt;
    let folder = std::fs::read_dir(&responses).unwrap().next().unwrap().unwrap().path();
    assert_eq!(std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);
    let late = app.engine.client().unwrap();
    // Enough others that this login's client is let go of while it's still at work.
    for n in 0..others {
        app.engine.client_of(&who(&front.url, &format!("u{n}"))).unwrap();
    }
    let asked = front.count("getPlaylists");
    let slow = app.engine.spawn(async move { late.screens.playlists().await });
    until("asked", || front.count("getPlaylists") > asked).await;
    app.engine.sign_in_as(None).unwrap();
    app.engine.forget(&new);
    let _ = slow.await;
    a_while(200).await;
    folder.exists()
}

// LIB-015
#[tokio::test(flavor = "multi_thread")]
async fn flicking_between_albums_never_flashes_offline() {
    let front =
        Front::start(|a| if a.what() == "getAlbum" { Act::After(100, Box::new(plain(a))) } else { plain(a) }).await;
    let app = app();
    app.engine.sign_in_as(Some(who(&front.url, "alice"))).unwrap();
    until("a ping", || front.count("ping") > 0).await;
    let off = flickers(&app.engine);
    for n in 0..60 {
        let library = app.engine.library.clone();
        let page = app.engine.spawn(async move { library.album("a").await });
        a_while(n % 12).await;
        drop(page);
    }
    a_while(300).await;
    assert!(front.count("getAlbum") > 20);
    assert_eq!(off.load(Ordering::SeqCst), 0);
}

// LIB-013, with the waits people have.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes a minute"]
async fn the_real_waits() {
    let front = Front::start(|a| if a.what() == "ping" { ok("") } else { Act::Hang }).await;
    let app = app_in(tempfile::tempdir().unwrap(), Limits::default(), 1);
    app.engine.sign_in_as(Some(who(&front.url, "alice"))).unwrap();
    let client = app.engine.client().unwrap();
    let took = |began: Instant| began.elapsed().as_secs_f32().round();
    let began = Instant::now();
    let (screens, strict, stream, dark) = tokio::join!(
        async { (client.screens.album("a").await.map(drop), took(began)) },
        async { (client.strict.album("a").await.map(drop), took(began)) },
        async { (client.fetch(&client.stream("a").unwrap(), &[]).await.map(drop), took(began)) },
        async {
            // Never answers a connection: its queue is full.
            let full = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let at = full.local_addr().unwrap();
            let mut waiting = vec![];
            while let Ok(s) = std::net::TcpStream::connect_timeout(&at, Duration::from_millis(100)) {
                waiting.push(s);
                if waiting.len() > 5000 {
                    break;
                }
            }
            let trying = app.engine.client_of(&who(&format!("http://{at}"), "zed")).unwrap();
            let began = Instant::now();
            (trying.strict.ping().await.map(drop), took(began))
        }
    );
    assert_eq!(
        (screens.1, strict.1, stream.1, dark.1),
        (30.0, 60.0, 60.0, 8.0),
        "{screens:?} {strict:?} {stream:?} {dark:?}"
    );
}

// LIB-001, LIB-002, LIB-003
#[tokio::test(flavor = "multi_thread")]
async fn every_request_is_signed_under_the_path() {
    let front = Front::start(|a| match a.what() {
        "login" => Act::Say(200, "application/json", br#"{"token":"t"}"#.to_vec()),
        "playlist" => Act::Say(200, "application/json", b"[]".to_vec()),
        _ => plain(a),
    })
    .await;
    for path in ["/music", "/music/", "/a/b%20c/"] {
        front.asked.lock().unwrap().clear();
        let app = app();
        app.engine.sign_in_as(Some(who(&format!("{}{path}", front.url), "Åsa +&="))).unwrap();
        let client = app.engine.client().unwrap();
        client.strict.playlists().await.unwrap();
        client.strict.playlists().await.unwrap();
        client
            .strict
            .replace_songs("p", &(0..2000).map(|n| format!("song-{n}-0123456789abcdef")).collect::<Vec<_>>())
            .await
            .unwrap();
        client.fetch(&client.stream("s").unwrap(), &[]).await.unwrap();
        client.native().unwrap().playlists().await.unwrap();
        let all = front.asked();
        let base = path.trim_end_matches('/');
        let mut salts = std::collections::HashSet::new();
        let subsonic: Vec<_> = all.iter().filter(|a| a.target.starts_with(&format!("{base}/rest/"))).collect();
        assert!(
            all.iter().all(|a| ["/rest/", "/api/", "/auth/login"]
                .iter()
                .any(|p| a.target.starts_with(&format!("{base}{p}")))),
            "{base}: {:?}",
            all.iter().map(|a| a.target.split('?').next()).collect::<Vec<_>>()
        );
        for a in &subsonic {
            let salt = a.field("s").unwrap();
            assert!(salt.len() == 16 && salts.insert(salt.clone()), "{salt}");
            assert_eq!(a.field("u").as_deref(), Some("Åsa +&="));
            assert_eq!(a.field("t"), Some(md5(&format!("sesame-9{salt}"))));
            assert_eq!([a.field("v"), a.field("c"), a.field("f")].map(Option::unwrap), ["1.16.1", "seidr", "json"]);
        }
        let writes: Vec<_> = subsonic.iter().filter(|a| a.method == "POST").collect();
        assert_eq!((writes.len(), writes[0].target.split_once('?').unwrap().1.split('&').count()), (1, 6));
        assert_eq!(url::form_urlencoded::parse(&writes[0].body).filter(|(k, _)| k == "songId").count(), 2000);
    }
}

// LIB-025, LIB-026, LIB-029
#[tokio::test(flavor = "multi_thread")]
async fn nine_rows_of_ten() {
    let front = Front::start(plain).await;
    fn native(api: impl Fn(&Asked) -> Act) -> impl Fn(&Asked) -> Act {
        move |a| match a.what() {
            "login" => Act::Say(200, "application/json", br#"{"token":"t"}"#.to_vec()),
            _ if a.target.starts_with("/api/") => api(a),
            _ => plain(a),
        }
    }
    let rows = |n: usize| {
        let all: Vec<_> = (0..n)
            .map(|i| {
                format!(r#"{{"id":"r{i}","mediaFileId":"s{i}","submissionTime":{},"name":"P","playCount":1}}"#, 99 - i)
            })
            .collect();
        Act::Say(200, "application/json", format!("[{}]", all.join(",")).into())
    };
    let app = app();
    app.engine.sign_in_as(Some(who(&front.url, "alice"))).unwrap();
    let client = app.engine.client().unwrap();
    let nd = client.native().unwrap();
    // The server says there are ten.
    front.rule(native(move |_| rows(10)));
    assert_eq!(nd.plays_since(0).await.unwrap().len(), 10);
    front.rule(native(move |_| rows(9)));
    assert!(nd.plays_since(0).await.is_err() && nd.songs_by_plays(0, 50).await.is_err());
    // A server that doesn't know the filter stars nothing.
    front.rule(native(move |_| rows(9)));
    assert_eq!(nd.starred_playlists().await.unwrap(), []);
    // An old one: no pictures, and no play log, which isn't an empty one.
    assert!(!nd.playlists().await.unwrap().takes_pictures);
    front.rule(native(|_| Act::Say(404, "text/plain", vec![])));
    assert_eq!(nd.plays_since(0).await.err(), Some(Error::NativeRefused(404)));
    // Turned away for good, it asks twice and says so.
    front.rule(native(|_| Act::Say(401, "text/plain", vec![])));
    // The pass that follows a sign-in asks as well, so it's counted once that's over.
    let mut asked = (0, 0);
    for _ in 0..50 {
        let before = (front.count("playlist"), front.count("login"));
        assert!(nd.playlists().await.is_err());
        asked = (front.count("playlist") - before.0, front.count("login") - before.1);
        if asked == (2, 1) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(asked, (2, 1));
    // Songs looked up by id: some of the rows it says there are.
    front.rule(native(move |_| rows(2)));
    let short = nd.missing_songs(&(0..10).map(|n| format!("r{n}")).collect::<Vec<_>>()).await;
    println!("missing_songs with 2 rows of a total of 10: {short:?}");
}

// SET-096: Setup::tls is "what the user's server is trusted by, and shown".
#[derive(Debug)]
struct Anyone(Arc<rustls::crypto::CryptoProvider>);
impl rustls::server::danger::ClientCertVerifier for Anyone {
    fn root_hint_subjects(&self) -> &[rustls::DistinguishedName] {
        &[]
    }
    fn client_auth_mandatory(&self) -> bool {
        false
    }
    fn verify_client_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::server::danger::ClientCertVerified, rustls::Error> {
        Ok(rustls::server::danger::ClientCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }
    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_users_server_is_shown_the_certificate() {
    const CERT: &[u8] = include_bytes!("testdata/cert.der");
    const KEY: &[u8] = include_bytes!("testdata/key.der");
    #[expect(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let shown = Arc::new(Mutex::new(vec![]));
    let config = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_client_cert_verifier(Arc::new(Anyone(provider.clone())))
        .with_single_cert(vec![CertificateDer::from_slice(CERT)], PrivatePkcs8KeyDer::from(KEY).into())
        .unwrap();
    let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("https://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let seen = shown.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let Ok(mut s) = tls.accept(socket).await else { continue };
            let _ = s.read(&mut [0; 4096]).await;
            seen.lock().unwrap().push(s.get_ref().1.peer_certificates().is_some());
            let body = String::from_utf8(reply("")).unwrap();
            let answer = format!("HTTP/1.1 200 X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            let _ = s.write_all(answer.as_bytes()).await;
            let _ = s.shutdown().await;
        }
    });
    let config = |mine: bool| {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(CertificateDer::from_slice(CERT)).unwrap();
        let b = rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots);
        if mine {
            b.with_client_auth_cert(vec![CertificateDer::from_slice(CERT)], PrivatePkcs8KeyDer::from(KEY).into())
                .unwrap()
        } else {
            b.with_no_client_auth()
        }
    };
    let ask = async |http: &Http| {
        shown.lock().unwrap().clear();
        http.public(&url.parse().unwrap()).await.unwrap();
        shown.lock().unwrap()[0]
    };
    // Put there later, as ENGINE.md has it.
    let http = Http::new("x".into(), QUICK, config(false));
    http.set_tls(config(true));
    assert!(!ask(&http).await, "set_tls");
    // Put there at the start, as Setup's own words have it.
    let http = Http::new("x".into(), QUICK, config(true));
    assert!(!ask(&http).await, "a certificate given at the start is offered to everybody");
}

// LIB-014: every kind of request there is, from https to http, and the other way about.
#[tokio::test(flavor = "multi_thread")]
async fn https_never_becomes_http() {
    const CERT: &[u8] = include_bytes!("testdata/cert.der");
    const KEY: &[u8] = include_bytes!("testdata/key.der");
    #[expect(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let plain_one = Front::start(plain).await;
    let config = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from_slice(CERT)], PrivatePkcs8KeyDer::from(KEY).into())
        .unwrap();
    let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let secure = format!("https://127.0.0.1:{}", listener.local_addr().unwrap().port());
    // First to itself, then to http: the second hop counts as well.
    let (to, me) = (plain_one.url.clone(), secure.clone());
    let answers = Arc::new(Mutex::new(true));
    let away = answers.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let Ok(mut s) = tls.accept(socket).await else { continue };
            let mut b = [0; 4096];
            let n = s.read(&mut b).await.unwrap_or(0);
            let asked = String::from_utf8_lossy(&b[..n]).into_owned();
            let next = if asked.contains("/hop") { &to } else { &me };
            let answer = if *away.lock().unwrap() {
                format!("HTTP/1.1 307 X\r\nlocation: {next}/hop\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
            } else {
                let body = String::from_utf8(reply("")).unwrap();
                format!("HTTP/1.1 200 X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len())
            };
            let _ = s.write_all(answer.as_bytes()).await;
            let _ = s.shutdown().await;
        }
    });
    let mut roots = rustls::RootCertStore::empty();
    roots.add(CertificateDer::from_slice(CERT)).unwrap();
    let mine = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let app = app();
    app.engine.http.set_tls(mine);
    let c = app.engine.client_of(&who(&secure, "alice")).unwrap();
    let all = [
        c.strict.ping().await.map(drop),
        c.strict.star(Starred::Id("s"), true).await,
        c.fetch(&c.stream("s").unwrap(), &[]).await.map(drop),
        c.fetch(&c.cover("s", 300).unwrap(), &[]).await.map(drop),
        c.native().unwrap().playlists().await.map(drop),
    ];
    for r in all {
        assert_eq!(r.unwrap_err().to_string(), "The server redirects from https to http");
    }
    assert!(plain_one.asked().is_empty());
    *answers.lock().unwrap() = false;
    let up = Front::start(plain).await;
    let there = secure.clone();
    up.rule(move |_| ok("").to(&there));
    let c = app.engine.client_of(&who(&up.url, "bo")).unwrap();
    c.strict.ping().await.expect("http to https is followed");
}

// SET-141
#[tokio::test(flavor = "multi_thread")]
async fn an_endless_reply_ends() {
    let (front, app) = (Front::start(|a| if a.what() == "getAlbum" { Act::Endless } else { plain(a) }).await, app());
    app.engine.sign_in_as(Some(who(&front.url, "alice"))).unwrap();
    let client = app.engine.client().unwrap();
    let got =
        tokio::time::timeout(Duration::from_secs(60), client.strict.album("a")).await.expect("it stopped reading");
    assert!(got.unwrap_err().out_of_reach());
}

// What Connect will do: both ways of changing who's in use, at once.
#[tokio::test(flavor = "multi_thread")]
async fn signing_out_while_a_visitor_leaves() {
    let (front, app) = (Front::start(plain).await, app());
    let mut wrong = 0;
    for _ in 0..3000 {
        app.engine.visitor(Some(Login::new(&front.url, "visitor", "v"))).unwrap();
        app.engine.sign_in_as(Some(who(&front.url, "alice"))).unwrap();
        std::thread::scope(|s| {
            s.spawn(|| app.engine.visitor(None).unwrap());
            s.spawn(|| app.engine.sign_in_as(None).unwrap());
        });
        wrong += usize::from(app.engine.in_use().borrow().now().is_some());
    }
    assert_eq!(wrong, 0, "somebody who'd gone was still in use, {wrong} times of 3000");
}

// LIB-048: "no connection to the server remains"
#[tokio::test(flavor = "multi_thread")]
async fn signing_out_hangs_up() {
    let (front, app) = (Front::start(plain).await, app());
    app.engine.sign_in_as(Some(who(&front.url, "alice"))).unwrap();
    app.engine.live.look(true);
    until("a listing", || front.count("getPlaylists") > 0).await;
    a_while(200).await;
    app.engine.sign_in_as(None).unwrap();
    let asked = front.asked().len();
    a_while(1500).await;
    assert_eq!(front.asked().len(), asked, "nobody's signed in, and it still asks");
    assert_eq!(front.open.load(Ordering::SeqCst), 0, "connections still open 1.5 s after signing out");
}

// LIB-053: a kid's or the guest's login through every way in there is.
#[tokio::test(flavor = "multi_thread")]
async fn a_kids_login_is_turned_away_everywhere() {
    let (front, app) = (Front::start(plain).await, app());
    let mut kid = who(&front.url, "kid");
    kid.login.kid_of = Some("alice".into());
    let mut guest = who(&front.url, "guest");
    guest.login.guest = true;
    for w in [kid, guest] {
        assert_eq!(app.engine.sign_in_as(Some(w.clone())), Err(Error::Limited));
        assert_eq!(app.engine.visitor(Some(w.login.clone())), Err(Error::Limited));
        assert_eq!(app.engine.client_of(&w).err(), Some(Error::Limited));
        assert_eq!(app.engine.client_of(&Who::trying(w.login.clone())).err(), Some(Error::Limited));
        assert_eq!(app.engine.client().err(), Some(Error::NotSignedIn));
        assert_eq!(app.engine.library.album("a").await.err(), Some(Error::NotSignedIn));
    }
    assert!(front.asked().is_empty());
}

// LIB-058, LIB-066
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_page_isnt_the_end_of_the_albums() {
    fn page(a: &Asked, total: usize) -> Act {
        let from: usize = a.field("offset").unwrap().parse().unwrap();
        let rows: Vec<_> = (from..total.min(from + 500)).map(|n| format!(r#"{{"id":"a{n}","name":"N{n}"}}"#)).collect();
        ok(&format!(r#""albumList2":{{"album":[{}]}}"#, rows.join(",")))
    }
    let (front, app) =
        (Front::start(|a| if a.what() == "getAlbumList2" { page(a, 1200) } else { plain(a) }).await, app());
    app.engine.sign_in_as(Some(who(&front.url, "alice"))).unwrap();
    until("a ping", || front.count("ping") > 0).await;
    // The second page fails, in each way.
    for how in [0, 1, 2] {
        front.rule(|a| if a.what() == "getAlbumList2" { page(a, 1200) } else { plain(a) });
        until("back", || app.engine.status.online()).await;
        assert_eq!(app.engine.library.albums(true).await.unwrap().len(), 1200);
        front.rule(move |a| match a.what() {
            "getAlbumList2" if a.field("offset").as_deref() == Some("500") => match how {
                0 => Act::Say(500, "text/plain", vec![]),
                1 => Act::Short(b"{".to_vec(), 5),
                _ => ok(""),
            },
            "getAlbumList2" => page(a, 1200),
            _ => plain(a),
        });
        let got = app.engine.library.albums(true).await.map(|l| l.len());
        println!("a second page that fails (way {how}): {got:?}");
        // Out of reach, the page as last seen fills in.
        if how == 0 {
            assert!(got.is_err());
        } else if how == 1 {
            assert_eq!(got.unwrap(), 1200);
        } else {
            front.rule(|a| if a.what() == "getAlbumList2" { page(a, 1200) } else { plain(a) });
            until("back", || app.engine.status.online()).await;
            let next = app.engine.library.albums(false).await.unwrap().len();
            assert_eq!(next, 1200, "a page that never came was taken for the end, and remembered");
        }
    }
}

fn navidrome(events: &'static str) -> impl Fn(&Asked) -> Act {
    move |a| match a.what() {
        "login" => Act::Say(200, "application/json", br#"{"token":"tok-1"}"#.to_vec()),
        "events" => Act::Open(events.into()),
        "playlist" => Act::Say(200, "application/json", b"[]".to_vec()),
        _ => plain(a),
    }
}

// LIB-016, SET-088, SET-089, with the real wait after a change of network.
#[tokio::test(flavor = "multi_thread")]
async fn networks_and_pings() {
    let front = Front::start(|a| if a.what() == "ping" { Act::After(400, Box::new(ok(""))) } else { plain(a) }).await;
    let app = app_in(tempfile::tempdir().unwrap(), Limits::default(), 1);
    // This computer by a name it isn't known by: one on localhost needs no network.
    let url = front.url.replace("127.0.0.1", "0.0.0.0");
    app.engine.sign_in_as(Some(who(&url, "alice"))).unwrap();
    until("the first", || front.count("ping") == 1).await;
    for _ in 0..10 {
        app.engine.status.doubt();
    }
    a_while(1300).await;
    assert_eq!(front.count("ping"), 2, "ten asks during a ping make one more");
    let (mut syncs, returns) = (app.engine.bus.syncs(), app.engine.status.now().returns);
    app.engine.set_network(false, false);
    assert!(!app.engine.status.online());
    for _ in 0..5 {
        a_while(300).await;
        app.engine.set_network(true, false);
    }
    assert_eq!(front.count("ping"), 2);
    let last = Instant::now();
    until("a ping", || front.count("ping") >= 3).await;
    let after = last.elapsed().as_millis();
    assert!((1400..1700).contains(&after), "{after} ms after the last change");
    a_while(1500).await;
    // One more is the sync's own, before it starts.
    assert_eq!((front.count("ping"), app.engine.status.now().returns), (4, returns + 1));
    assert!(syncs.next().await.is_some());
    assert!(tokio::time::timeout(Duration::from_millis(300), syncs.next()).await.is_err(), "one sync");
}

// LIB-024, LIB-034, LIB-035, LIB-039, LIB-048
#[tokio::test(flavor = "multi_thread")]
async fn news_from_the_server() {
    let front = Front::start(navidrome("event: refreshResource\ndata: {\"*\":\ndata: \"*\"}\n\n")).await;
    let app = app();
    let (mut syncs, mut changes) = (app.engine.bus.syncs(), app.engine.bus.changes());
    app.engine.sign_in_as(Some(who(&front.url, "alice"))).unwrap();
    let c = app.engine.client().unwrap();
    let nd = || async { c.native().unwrap().playlists().await.unwrap() };
    tokio::join!(nd(), nd(), nd(), nd(), nd(), nd());
    a_while(200).await;
    assert_eq!((front.count("login"), front.count("events")), (1, 0), "nobody's looking");
    let lists = front.count("getPlaylists");
    let keeper = app.engine.live.keep();
    until("listening", || *app.engine.live.connected().borrow()).await;
    assert!(syncs.next().await.is_some() && changes.next().await.is_some());
    until("a listing", || front.count("getPlaylists") > lists).await;
    // From kept to seen and back it's the same stream, and it ends with the last who wants it.
    app.engine.live.look(true);
    drop(keeper);
    a_while(200).await;
    assert!(*app.engine.live.connected().borrow());
    assert_eq!((front.count("events"), front.count("login")), (1, 1));
    app.engine.live.look(false);
    until("hung up", || !*app.engine.live.connected().borrow()).await;
    // Signed out, the token has gone too.
    let _keeper = app.engine.live.keep();
    until("listening", || front.count("events") == 2).await;
    app.engine.sign_in_as(None).unwrap();
    until("hung up", || !*app.engine.live.connected().borrow()).await;
    app.engine.sign_in_as(Some(who(&front.url, "alice"))).unwrap();
    a_while(300).await;
    assert_eq!(front.count("events"), 2, "what kept it open was the last one's");
    app.engine.client().unwrap().native().unwrap().playlists().await.unwrap();
    // One more if a sync was still finishing as she left.
    assert!((2..=3).contains(&front.count("login")));
    // LMS: its web page for anything it doesn't know.
    front.rule(|a| {
        if a.what() == "login" { Act::Say(200, "text/html;charset=utf-8", b"<html>".to_vec()) } else { plain(a) }
    });
    let lms = app.engine.client_of(&who(&front.url, "lms")).unwrap();
    assert_eq!(lms.native().unwrap().playlists().await.err(), Some(Error::NotNavidrome));
}

// LIB-023, and SET-074
#[tokio::test(flavor = "multi_thread")]
async fn lyrics_and_the_salt() {
    let (front, app) = (Front::start(plain).await, app());
    app.engine.sign_in_as(Some(who(&front.url, "alice"))).unwrap();
    let lib = app.engine.library.clone();
    // gonic: no such call.
    front.rule(|a| match a.what() {
        "getLyricsBySongId" => Act::Say(404, "text/plain", vec![]),
        "getLyrics" => ok(r#""lyrics":{"value":"la la"}"#),
        _ => plain(a),
    });
    assert!(lib.lyrics("s1", "A", "T").await.unwrap().is_some());
    front.rule(|a| if a.what() == "getLyricsBySongId" { ok(r#""lyricsList":{}"#) } else { plain(a) });
    assert!(lib.lyrics("s2", "A", "T").await.unwrap().is_none());
    let asked = front.asked().len();
    assert!(lib.lyrics("s1", "A", "T").await.unwrap().is_some() && lib.lyrics("s2", "A", "T").await.unwrap().is_none());
    assert_eq!(front.asked().iter().skip(asked).filter(|a| a.what().starts_with("getLyrics")).count(), 0);
    front.rule(|_| Act::Say(503, "text/plain", vec![]));
    assert!(lib.lyrics("s3", "A", "T").await.unwrap_err().out_of_reach(), "couldn't say, which isn't none");
    front.rule(plain);

    let cover = |app: &App| app.engine.client().unwrap().cover("al-1", 300).unwrap().expose().to_string();
    let one = cover(&app);
    let id = app.engine.client().unwrap().who().clone();
    // Not dropped as an App, whose folder would go with it.
    let dir = tempfile::tempdir().unwrap();
    let first = app_in(dir, QUICK, 20);
    first.engine.sign_in_as(Some(id.clone())).unwrap();
    let before = cover(&first);
    assert_ne!(before, one, "another install has another salt");
    let path = first.dir.path().to_owned();
    first.engine.sign_in_as(None).unwrap();
    let dirs = Dirs { data: path.join("data"), cache: path.join("cache") };
    let again =
        Engine::start(Setup { limits: QUICK, ..Setup::new(dirs, "test", crate::testing::FakeKeys::open()) }).unwrap();
    again.sign_in_as(Some(id)).unwrap();
    assert_eq!(again.client().unwrap().cover("al-1", 300).unwrap().expose().to_string(), before);
}

// LIB-046, LIB-062, SET-142: cases of my own.
#[test]
fn small_rules() {
    use seidr_core::{address::literal, listing::changed, star::newest_first};
    for no in [
        "256.1.1.1",
        "1.2.3",
        "evil.com:80",
        "10.0.0.1 ",
        "",
        "0x7f.1",
        "1.2.3.4%eth0",
        "fe80::1%",
        "fe80::1%a/b",
        "[::1]",
        "localhost",
        "127.1",
    ] {
        assert!(literal(no).is_none(), "{no}");
    }
    assert!(
        literal("fe80::1%wlan0").is_some() && literal("::ffff:1.2.3.4").is_some() && literal("192.168.1.20").is_some()
    );
    let mut t = ["2026-01-01T10:00:00+02:00", "2026-01-01T09:00:00.123456789Z", "rubbish", "2026-01-01T09:00:00.2Z"];
    newest_first(&mut t, |s| Some(*s));
    assert_eq!(t, ["2026-01-01T09:00:00.2Z", "2026-01-01T09:00:00.123456789Z", "2026-01-01T10:00:00+02:00", "rubbish"]);
    let p = |id: &str, name: &str| Playlist { id: id.into(), name: name.into(), ..Playlist::default() };
    let smart = |at: &str| Playlist { readonly: true, changed: Some(at.into()), ..p("s", "S") };
    assert!(changed(&[smart("1"), p("q", "Seidr: Queue")], &[smart("2")]).is_empty());
    assert_eq!(changed(&[p("a", "A"), p("b", "B")], &[p("b", "C"), p("c", "C")]).len(), 3);
    let public = Playlist { public: true, ..p("a", "A") };
    assert_eq!(changed(&[p("a", "A")], &[public]), ["a"]);
}

// LIB-024: a login page in front (a portal on another host) isn't handed the password.
#[tokio::test(flavor = "multi_thread")]
async fn the_password_stays_with_the_server() {
    let portal = Front::start(|_| Act::Say(200, "text/html", b"<html>Sign in</html>".to_vec())).await;
    let to = portal.url.clone();
    let front = Front::start(move |_| ok("").to(&to)).await;
    let app = app();
    let c = app.engine.client_of(&who(&front.url, "alice")).unwrap();
    let _ = c.native().unwrap().playlists().await;
    let got: Vec<_> = portal.asked().iter().map(|a| String::from_utf8_lossy(&a.body).into_owned()).collect();
    assert!(!got.iter().any(|b| b.contains("sesame-9")), "the portal was sent {got:?}");
}

// LIB-005, SET-097: cases of my own.
#[tokio::test]
async fn odd_replies_and_addresses() {
    use seidr_core::server::model::Reply;
    let odd = br#"{"x":1,"subsonic-response":{"status":"ok","new":[],"album":{"id":7,"name":null,"songCount":null,"artist":null,
        "song":[{"id":"s","title":null,"duration":null,"track":"x","coverArt":null,"replayGain":[],"extra":{}}]}}}"#;
    let album = Reply::read(odd).unwrap().album.unwrap();
    assert_eq!(
        (album.id.as_str(), album.song_count, album.song[0].duration, &album.song[0].cover_art),
        ("7", 0, 0, &None)
    );
    for (url, is) in [
        ("http://8.8.8.8", true),
        ("http://8.8.8.8:4533/music", true),
        ("https://8.8.8.8", false),
        ("http://100.101.2.3", false),
        ("http://100.128.0.1", true),
        ("http://[::ffff:8.8.8.8]", true),
        ("http://[::ffff:192.168.1.2]", false),
        ("http://172.32.0.1", true),
        ("http://no-such-host.invalid", false),
    ] {
        assert_eq!(crate::http::exposed(url).await, is, "{url}");
    }
}

// LIB-038
#[tokio::test(flavor = "multi_thread")]
async fn a_scan_ends() {
    let scan = "event: scanStatus\ndata: {\"scanning\":true,\"count\":1}\n\nevent: scanStatus\ndata: {\"scanning\":false,\"count\":2}\n\nevent: scanStatus\ndata: {\"scanning\":false}\n\n";
    let (front, app) = (Front::start(navidrome(scan)).await, app());
    let (mut syncs, mut changes) = (app.engine.bus.syncs(), app.engine.bus.changes());
    app.engine.sign_in_as(Some(who(&front.url, "alice"))).unwrap();
    app.engine.live.look(true);
    assert!(syncs.next().await.is_some() && changes.next().await.is_some());
    a_while(300).await;
    let more = tokio::time::timeout(Duration::from_millis(100), async {
        tokio::select! { _ = syncs.next() => {}, _ = changes.next() => {} }
    });
    assert!(more.await.is_err(), "once");
}

// LIB-020
#[tokio::test(flavor = "multi_thread")]
async fn whether_it_converts() {
    fn can(stream: impl Fn() -> Act) -> impl Fn(&Asked) -> Act {
        move |a| match a.what() {
            "getOpenSubsonicExtensions" => {
                ok(r#""openSubsonicExtensions":[{"name":"transcodeOffset","versions":[1]}]"#)
            }
            "getRandomSongs" => ok(r#""randomSongs":{"song":[{"id":"m","suffix":"MP3"},{"id":"f","suffix":"flac"}]}"#),
            "stream" => stream(),
            _ => plain(a),
        }
    }
    let audio = |b: &'static [u8]| move || Act::Say(200, "audio/mpeg", b.to_vec());
    let (front, app) = (Front::start(can(audio(b"\xff\xfb\x90\x00"))).await, app());
    let c = app.engine.client_of(&who(&front.url, "alice")).unwrap();
    assert_eq!(c.can_convert().await, Some(true));
    let asked = front.asked().into_iter().find(|a| a.what() == "stream").unwrap();
    assert_eq!((asked.field("id").as_deref(), asked.field("maxBitRate").as_deref()), (Some("f"), Some("128")));
    front.rule(can(audio(b"fLaC....")));
    assert_eq!(c.can_convert().await, Some(false), "the original came back");
    front.rule(can(|| Act::Say(200, "application/json", br#"{"subsonic-response":{"status":"failed"}}"#.to_vec())));
    assert_eq!(c.can_convert().await, Some(false));
    front.rule(can(|| Act::Say(503, "text/plain", vec![])));
    assert_eq!(c.can_convert().await, None);
    front.rule(can(|| Act::Short(vec![0xff], 900)));
    assert_eq!(c.can_convert().await, None, "cut short");
    front.rule(plain);
    assert_eq!(c.can_convert().await, Some(false), "no such extension");
}
