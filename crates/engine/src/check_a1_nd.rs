//! Written by A1's checker, not its builder: against the throwaway Navidrome, as `navidrome.rs` is. Skipped without it:
//! start one with `nd.py`, and put its folder in `SEIDR_TEST_ND`.

#![allow(clippy::unwrap_used, reason = "a test: where it stops is what's wrong")]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::bus::{Change, Everything, Heard, SyncAsk};
use crate::http::Limits;
use crate::server::Client;
use crate::session::Who;
use crate::{Dirs, Engine, Pace, Setup};
use seidr_core::server::{AccountId, Login, PlaylistChange, Secret, Starred};
use seidr_core::star::Starrable;
use serde_json::{Map, Value, json};
use tokio::sync::{Mutex, MutexGuard};

static TURN: Mutex<()> = Mutex::const_new(());

struct Nd(PathBuf, Value, #[expect(dead_code, reason = "held")] MutexGuard<'static, ()>);

impl Nd {
    async fn get() -> Option<Nd> {
        let dir = PathBuf::from(std::env::var_os("SEIDR_TEST_ND")?);
        let turn = TURN.lock().await;
        let info = serde_json::from_slice(&std::fs::read(dir.join("info.json")).unwrap()).unwrap();
        let s = Nd(dir, info, turn);
        s.fault(json!([])).await;
        Some(s)
    }

    async fn fault(&self, what: Value) {
        std::fs::write(self.0.join("faults.json.new"), what.to_string()).unwrap();
        std::fs::rename(self.0.join("faults.json.new"), self.0.join("faults.json")).unwrap();
        a_while(200).await;
    }

    fn asked(&self, what: &str) -> usize {
        let log = std::fs::read_to_string(self.0.join("requests.log")).unwrap_or_default();
        log.lines().filter(|l| l.contains(what)).count()
    }

    fn list(&self, name: &str) -> String {
        self.1["playlists"][name].as_str().unwrap().to_owned()
    }

    fn who(&self, name: &str) -> Who {
        Who::account(AccountId::new("main", name), Login::new(self.1["url"].as_str().unwrap(), name, "seidr"))
    }

    fn app(&self, name: &str, pace: u32) -> App {
        self.app_in(name, pace, tempfile::tempdir().unwrap())
    }

    fn app_in(&self, name: &str, pace: u32, dir: tempfile::TempDir) -> App {
        let dirs = Dirs { data: dir.path().join("data"), cache: dir.path().join("cache") };
        let limits = Limits { screens: Duration::from_secs(5), truth: Duration::from_secs(8), ..Limits::default() };
        let engine = Engine::start(Setup {
            limits,
            pace: Pace(pace),
            ..Setup::new(dirs, "test", crate::testing::FakeKeys::open())
        })
        .unwrap();
        engine.sign_in_as(Some(self.who(name))).unwrap();
        App { engine, dir }
    }
}

struct App {
    engine: Engine,
    dir: tempfile::TempDir,
}

impl App {
    fn client(&self) -> Arc<Client> {
        self.engine.client().unwrap()
    }
}

async fn a_while(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

async fn until(what: &str, mut is: impl FnMut() -> bool) {
    for _ in 0..1500 {
        if is() {
            return;
        }
        a_while(20).await;
    }
    panic!("never happened: {what}");
}

async fn hear<T: Clone + Everything>(from: &mut Heard<T>, fits: impl Fn(&T) -> bool) -> bool {
    let wait = async {
        while let Some(t) = from.next().await {
            if fits(&t) {
                return;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait).await.is_ok()
}

fn fields(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

// LIB-004, LIB-006, LIB-018 to LIB-021, LIB-023
#[tokio::test(flavor = "multi_thread")]
async fn every_call_there_is() {
    let Some(s) = Nd::get().await else { return };
    let app = s.app("ALICE", 10);
    let c = app.client();
    let lists = c.strict.playlists().await.unwrap().into_inner();
    let mix = lists.iter().find(|p| p.name == "Morning Mix").unwrap();
    assert_eq!(mix.owner.as_deref(), Some("alice"));
    assert!(mix.owned_by("ALICE") && !app.engine.library.is_others(mix));
    let song = c.strict.playlist(&mix.id).await.unwrap().entry[0].clone();
    c.strict.extensions().await.unwrap();
    assert_eq!(c.strict.random_songs(7).await.unwrap().len(), 7);
    c.strict.user("alice").await.unwrap();
    let artist = song.artist_id.clone().unwrap();
    let album = song.album_id.clone().unwrap();
    c.strict.artist(&artist).await.unwrap();
    c.strict.album(&album).await.unwrap();
    c.strict.album_info(&album).await.unwrap();
    c.strict.song(&song.id).await.unwrap();
    c.strict.scan_status().await.unwrap();
    c.strict.bookmarks().await.unwrap();
    for order in ["newest", "recent", "frequent", "random", "alphabeticalByName"] {
        c.strict.album_list(order, 5, 0).await.unwrap();
    }
    c.strict.create_bookmark(&song.id, 0, "Seidr lyrics offset: +650ms").await.unwrap();
    let marks = c.strict.bookmarks().await.unwrap();
    assert!(marks.iter().any(|b| b.comment.as_deref() == Some("Seidr lyrics offset: +650ms")));
    c.strict.delete_bookmark(&song.id).await.unwrap();
    c.strict.scrobble(&song.id, 1_700_000_000_000, false).await.unwrap();
    c.strict.now_playing().await.unwrap();
    c.strict.report_playback(&song.id, 1000, "playing").await.unwrap();
    c.strict.report_playback(&song.id, 1000, "stopped").await.unwrap();
    // A list that repeats, taken from by place.
    let made = c.strict.create_playlist("a1 check", &[song.id.clone(), song.id.clone()]).await.unwrap().unwrap();
    let change = PlaylistChange { remove: vec![1], name: Some("a1 & checked é".into()), ..Default::default() };
    c.strict.update_playlist(&made.id, &change).await.unwrap();
    let now = c.strict.playlist(&made.id).await.unwrap();
    assert_eq!((now.entry.len(), now.name.as_str()), (1, "a1 & checked é"));
    // Taken off, a comment is empty; not mentioned, it stays.
    c.strict
        .update_playlist(&made.id, &PlaylistChange { comment: Some("x".into()), ..Default::default() })
        .await
        .unwrap();
    c.strict.update_playlist(&made.id, &PlaylistChange { public: Some(true), ..Default::default() }).await.unwrap();
    let now = c.strict.playlist(&made.id).await.unwrap();
    assert_eq!((now.comment.as_deref(), now.public), (Some("x"), true));
    c.strict.ring(&made.id).await;
    c.strict.delete_playlist(&made.id).await.unwrap();
    assert!(c.strict.playlist(&made.id).await.unwrap_err().not_found());

    // Somebody else takes over in the middle of a download: it goes on, as who began it.
    let songs: Vec<Value> = serde_json::from_slice(&std::fs::read(s.0.join("songs.json")).unwrap()).unwrap();
    let long = songs.iter().find(|x| x["path"].as_str().unwrap().ends_with(".flac")).unwrap();
    let id = long["id"].as_str().unwrap();
    s.fault(json!([{"what": "delay", "ms": 700, "match": "download"}])).await;
    let of_alice = c.clone();
    let address = c.download(id).unwrap();
    let going = app.engine.spawn(async move { of_alice.fetch(&address, &[]).await.unwrap().body().await.unwrap() });
    a_while(200).await;
    app.engine.sign_in_as(Some(s.who("Björn"))).unwrap();
    let got = going.await;
    let file = std::fs::read(s.0.join("music").join(long["path"].as_str().unwrap())).unwrap();
    assert!(got == file, "{} of {}", got.len(), file.len());
    let part = c.fetch(&c.stream(id).unwrap(), &[("range", "bytes=1000-1999")]).await.unwrap();
    assert_eq!(part.status(), 206);
    assert!(part.body().await.unwrap() == file[1000..2000]);
    app.engine.sign_in_as(Some(s.who("alice"))).unwrap();
    let c = app.client();
    assert_eq!(c.can_convert().await, Some(true));
    let part = c.fetch(&c.converted(id, 128, 0).unwrap(), &[]).await.unwrap().body().await.unwrap().len();
    let later = c.fetch(&c.converted(id, 128, 2).unwrap(), &[]).await.unwrap().body().await.unwrap().len();
    assert!(later < part && part < file.len(), "{later} {part} {}", file.len());
}

// LIB-017, LIB-034, SET-090, with the real waits.
#[tokio::test(flavor = "multi_thread")]
async fn stopped_for_a_while_and_started() {
    let Some(s) = Nd::get().await else { return };
    let app = s.app("alice", 1);
    app.engine.live.look(true);
    let news = app.engine.live.connected();
    until("news", || *news.borrow()).await;
    s.fault(json!([{"what": "refuse"}])).await;
    until("offline", || !app.engine.status.online()).await;
    a_while(40_000).await;
    let mut syncs = app.engine.bus.syncs();
    let began = Instant::now();
    s.fault(json!([])).await;
    while !app.engine.status.online() {
        a_while(50).await;
        assert!(began.elapsed() < Duration::from_secs(32));
    }
    println!("back after {:?}", began.elapsed());
    assert_eq!(syncs.next().await, Some(SyncAsk::All));
    assert!(tokio::time::timeout(Duration::from_secs(3), syncs.next()).await.is_err(), "a second sync");
    until("news again", || *news.borrow()).await;
    println!("news after {:?}", began.elapsed());
}

// LIB-030
#[tokio::test(flavor = "multi_thread")]
async fn plays_while_the_log_is_read() {
    let Some(s) = Nd::get().await else { return };
    let app = s.app("alice", 10);
    let c = app.client();
    let nd = c.native().unwrap();
    let song = c.strict.random_songs(1).await.unwrap()[0].id.clone();
    // More than a page of them.
    let now = crate::clock::now_ms();
    for n in (0..60).map(|n| n * 10) {
        let ten = (0..10).map(|i| c.strict.scrobble(&song, now - (n + i + 1) * 60_000, true));
        for one in ten {
            one.await.unwrap();
        }
    }
    let before = nd.plays_since(0).await.unwrap().len();
    assert!(before > 1000, "{before}");
    println!("{before} plays");
    let (writer, id) = (c.clone(), song.clone());
    let writing = app.engine.spawn(async move {
        for _ in 0..40 {
            writer.strict.scrobble(&id, crate::clock::now_ms(), true).await.unwrap();
            a_while(25).await;
        }
    });
    for _ in 0..8 {
        let all = nd.plays_since(0).await.unwrap();
        let ids: std::collections::HashSet<_> = all.iter().map(|p| &p.id).collect();
        assert!(ids.len() == all.len() && all.len() >= before);
    }
    writing.await;
    assert_eq!(nd.plays_since(0).await.unwrap().len(), before + 40);
    let first = nd.first_play().await.unwrap().unwrap();
    assert_eq!(first.at, nd.plays_since(0).await.unwrap().iter().map(|p| p.at).min().unwrap());
}

// LIB-025, LIB-027, LIB-028, LIB-031, LIB-032
#[tokio::test(flavor = "multi_thread")]
async fn smart_lists_and_pictures() {
    let Some(s) = Nd::get().await else { return };
    let app = s.app("alice", 10);
    let c = app.client();
    let nd = c.native().unwrap();
    let rules = json!({"all": [{"gt": {"year": 1900}}], "sort": "title", "limit": 5});
    let id = nd
        .create_playlist(fields(json!({"name": "a1 smart", "public": true, "comment": "c", "rules": rules})))
        .await
        .unwrap();
    assert_eq!(c.strict.playlist(&id).await.unwrap().entry.len(), 5);
    nd.update_playlist(&id, fields(json!({"name": "a1 smarter"}))).await.unwrap();
    let now = nd.playlist(&id).await.unwrap();
    assert_eq!((now.name.as_str(), now.public, now.rules), ("a1 smarter", true, rules.as_object().cloned()));
    assert!(nd.playlists().await.unwrap().takes_pictures);
    // Its own picture, seen through Subsonic too.
    let cover = c.strict.playlist(&id).await.unwrap().cover_art.clone();
    let jpeg = app
        .engine
        .covers
        .get(
            &c,
            c.strict
                .playlists()
                .await
                .unwrap()
                .iter()
                .find(|p| p.name == "Morning Mix")
                .unwrap()
                .cover_art
                .as_deref()
                .unwrap(),
            300,
        )
        .await
        .unwrap();
    nd.set_picture(&id, &jpeg).await.unwrap();
    assert!(nd.playlist(&id).await.unwrap().has_picture);
    let pictured = c.strict.playlist(&id).await.unwrap().cover_art.clone();
    nd.remove_picture(&id).await.unwrap();
    assert!(!nd.playlist(&id).await.unwrap().has_picture);
    println!("cover ids: {cover:?} {pictured:?}");
    // Its session has ended: one try more, and nobody notices.
    let logins = s.asked("/auth/login");
    s.fault(json!([{"what": "status", "code": 401, "match": "/api/", "times": 1}])).await;
    nd.delete_playlist(&id).await.unwrap();
    assert_eq!(s.asked("/auth/login"), logins + 1);
    assert!(c.strict.playlist(&id).await.unwrap_err().not_found());
}

// LIB-033
#[tokio::test(flavor = "multi_thread")]
async fn a_new_password_changes_nothing_else() {
    let Some(s) = Nd::get().await else { return };
    let app = s.app("admin", 10);
    let c = app.client();
    let nd = c.native().unwrap();
    let guest = nd.user("  GUEST ").await.unwrap().unwrap();
    let raw = |url: String, token: String| async move {
        // By hand: the user exactly as the server has them.
        let u: url::Url = url.parse().unwrap();
        let mut t = tokio::net::TcpStream::connect(("127.0.0.1", u.port().unwrap())).await.unwrap();
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        t.write_all(format!("GET {} HTTP/1.0\r\nx-nd-authorization: Bearer {token}\r\n\r\n", u.path()).as_bytes())
            .await
            .unwrap();
        let mut out = vec![];
        t.read_to_end(&mut out).await.unwrap();
        let out = String::from_utf8_lossy(&out).into_owned();
        let body = out.split_once("\r\n\r\n").unwrap().1.to_owned();
        serde_json::from_str::<Value>(&body[body.find('{').unwrap()..=body.rfind('}').unwrap()]).unwrap()
    };
    let token = {
        let body = json!({"username": "admin", "password": "seidr"}).to_string();
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let u: url::Url = s.1["behind"].as_str().unwrap().parse().unwrap();
        let mut t = tokio::net::TcpStream::connect(("127.0.0.1", u.port().unwrap())).await.unwrap();
        t.write_all(
            format!(
                "POST /auth/login HTTP/1.0\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
        let mut out = String::new();
        t.read_to_string(&mut out).await.unwrap();
        out.split_once("\"token\":\"").unwrap().1.split('"').next().unwrap().to_owned()
    };
    let at = format!("{}/api/user/{}", s.1["behind"].as_str().unwrap(), guest.id);
    let before = raw(at.clone(), token.clone()).await;
    nd.set_password(&guest, &Secret::new("né w+&pass")).await.unwrap();
    let after = raw(at, token).await;
    let differ: Vec<_> =
        before.as_object().unwrap().iter().filter(|(k, v)| after.get(k) != Some(v)).map(|(k, _)| k).collect();
    println!("changed: {differ:?}; libraries {:?}", after.get("libraries").and_then(Value::as_array).map(Vec::len));
    assert!(differ.iter().all(|k| ["updatedAt", "lastAccessAt", "lastLoginAt"].contains(&k.as_str())), "{differ:?}");
    let mut new = s.who("guest");
    new.login.password = Secret::new("né w+&pass");
    app.engine.client_of(&new).unwrap().strict.ping().await.unwrap();
    assert!(app.engine.client_of(&s.who("guest")).unwrap().strict.ping().await.unwrap_err().login_refused());
    let admin = nd.user("Admin").await.unwrap().unwrap();
    assert!(nd.set_password(&admin, &Secret::new("x")).await.is_err());
    nd.set_password(&guest, &Secret::new("seidr")).await.unwrap();
}

// LIB-034 to LIB-038, LIB-046, LIB-047, LIB-059 to LIB-062
#[tokio::test(flavor = "multi_thread")]
async fn what_happens_elsewhere() {
    let Some(s) = Nd::get().await else { return };
    let (here, there) = (s.app("alice", 1), s.app("alice", 1));
    let phone = there.client();
    here.engine.live.look(true);
    let news = here.engine.live.connected();
    until("news", || *news.borrow()).await;
    here.engine.library.refresh_playlists().await.unwrap();
    a_while(3000).await;
    let shown = here.engine.library.playlists();
    let count = |id: &str| shown.borrow().as_ref().unwrap().iter().find(|p| p.id == id).map(|p| p.song_count);

    let twelve: Vec<_> = phone.strict.random_songs(12).await.unwrap().iter().map(|x| x.id.clone()).collect();
    let (secret, empty) = (s.list("Secret Plans"), s.list("Empty"));
    let mut edits = here.engine.bus.edits();
    let began = Instant::now();
    phone
        .strict
        .update_playlist(&secret, &PlaylistChange { add: vec![twelve[0].clone()], ..Default::default() })
        .await
        .unwrap();
    until("Home's count", || count(&secret) == Some(13)).await;
    println!("an edit shows after {:?}", began.elapsed());
    assert!(hear(&mut edits, |e| *e == crate::bus::Edited::One(secret.clone())).await);

    // Twelve loves: hearts after one fetch.
    let already = here.engine.library.loved().borrow().songs.clone();
    a_while(3000).await;
    let fetched = s.asked("getStarred2");
    for id in &twelve {
        phone.strict.star(Starred::Id(id), true).await.unwrap();
    }
    let loved = here.engine.library.loved();
    until("hearts", || twelve.iter().all(|id| loved.borrow().songs.contains(id))).await;
    a_while(3000).await;
    println!("{} fetches for twelve loves", s.asked("getStarred2") - fetched);
    assert!(s.asked("getStarred2") - fetched <= 2);
    // Last loved first.
    let order = here.engine.library.loved_songs().await.unwrap();
    println!("newest loved first: {}", order[0].id == twelve[11]);
    let at = |s: &seidr_core::server::model::Song| s.starred.as_ref().unwrap().parse::<jiff::Timestamp>().unwrap();
    assert!(
        order.windows(2).all(|w| at(&w[0]) >= at(&w[1])),
        "{:?}",
        order.iter().map(|s| s.starred.clone()).collect::<Vec<_>>()
    );
    for id in twelve.iter().filter(|id| !already.contains(*id)) {
        phone.strict.star(Starred::Id(id), false).await.unwrap();
    }

    // With the news blocked, opening one puts the listing right.
    s.fault(json!([{"what": "status", "code": 500, "match": "api/events"}])).await;
    here.engine.live.look(false);
    a_while(300).await;
    phone
        .strict
        .update_playlist(&empty, &PlaylistChange { add: vec![twelve[0].clone()], ..Default::default() })
        .await
        .unwrap();
    assert_eq!(count(&empty), Some(0));
    assert_eq!(here.engine.library.playlist(&empty).await.unwrap().entry.len(), 1);
    until("its count", || count(&empty) == Some(1)).await;
    phone.strict.update_playlist(&empty, &PlaylistChange { remove: vec![0], ..Default::default() }).await.unwrap();
    s.fault(json!([])).await;

    // A scan while nobody was looking.
    let mut changes = here.engine.bus.changes();
    let admin = Login::new(s.1["behind"].as_str().unwrap(), "admin", "seidr");
    let scan =
        format!("{}/rest/startScan.view?u={}&p=seidr&v=1.16.1&c=t&f=json&fullScan=true", admin.url, admin.username);
    here.engine.http.public(&scan.parse().unwrap()).await.unwrap();
    a_while(6000).await;
    here.engine.live.look(true);
    assert!(hear(&mut changes, |c| *c == Change::Music).await, "a scan was missed for good");

    // Made elsewhere, which Navidrome doesn't announce: within a minute.
    let began = Instant::now();
    let made = phone.strict.create_playlist("a1 made elsewhere", &[]).await.unwrap().unwrap();
    while count(&made.id).is_none() {
        a_while(200).await;
        assert!(began.elapsed() < Duration::from_secs(62));
    }
    println!("a new list shows after {:?}", began.elapsed());
    phone.strict.delete_playlist(&made.id).await.unwrap();
}

// LIB-059 to LIB-063, LIB-066, LIB-067
#[tokio::test(flavor = "multi_thread")]
async fn hearts_and_stars() {
    let Some(s) = Nd::get().await else { return };
    let app = s.app("alice", 10);
    let (lib, c) = (app.engine.library.clone(), app.client());
    until("stars can be", || *lib.can_star_playlists().borrow()).await;
    let list = s.list("Secret Plans");
    let albums = c.strict.album_list("newest", 3, 0).await.unwrap().into_inner();
    let artist = c.screens.artists().await.unwrap()[0].clone();
    lib.set_starred(Starrable::Artist(artist.clone()), true).await.unwrap();
    a_while(1100).await;
    lib.set_starred(Starrable::Playlist(list.clone()), true).await.unwrap();
    a_while(1100).await;
    lib.set_starred(Starrable::Album(albums[0].clone()), true).await.unwrap();
    // Asked again of the server, in its three ways of writing a time.
    lib.refresh_stars().await;
    let ids: Vec<_> = lib.stars().borrow().iter().take(3).map(|x| x.what.id().to_owned()).collect();
    assert_eq!(ids, [albums[0].id.clone(), list.clone(), artist.id.clone()]);
    // Offline, each goes back.
    s.fault(json!([{"what": "refuse"}])).await;
    let before = lib.loved().borrow().clone();
    let library = lib.clone();
    let mut hearts = lib.loved();
    hearts.borrow_and_update();
    let going = app.engine.spawn(async move { library.set_loved("some-song", true).await });
    hearts.changed().await.unwrap();
    let filled = hearts.borrow_and_update().songs.contains("some-song");
    assert!(going.await.unwrap_err().out_of_reach());
    assert!(filled && lib.loved().borrow().songs == before.songs);
    assert!(lib.set_starred(Starrable::Album(albums[0].clone()), false).await.is_err());
    assert!(lib.stars().borrow().iter().any(|x| x.what.id() == albums[0].id));
    s.fault(json!([])).await;
    until("back", || app.engine.status.online()).await;
    for x in [Starrable::Artist(artist), Starrable::Playlist(list), Starrable::Album(albums[0].clone())] {
        lib.set_starred(x, false).await.unwrap();
    }
    let found = lib.search("the").await.unwrap();
    println!("search: {} {} {}", found.artist.len(), found.album.len(), found.song.len());
    assert!(found.artist.len() <= 5 && found.album.len() <= 10 && !found.song.is_empty() && found.song.len() <= 20);
    assert!(lib.top_songs("Nobody at All").await.is_empty());
    let asked = s.asked("getArtists") + s.asked("getAlbumList2");
    let (one, all) = (lib.artists(false).await.unwrap().len(), lib.albums(false).await.unwrap().len());
    lib.artists(false).await.unwrap();
    lib.albums(false).await.unwrap();
    assert_eq!((all, s.asked("getArtists") + s.asked("getAlbumList2") - asked), (28, 2));
    println!("{one} artists");
}

// LIB-007 to LIB-011, LIB-056, LIB-057, SET-099
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_with_no_server() {
    let Some(s) = Nd::get().await else { return };
    let app = s.app("alice", 10);
    app.engine.library.refresh_playlists().await.unwrap();
    app.engine.library.warm().await;
    let never = s.list("Gapless");
    app.engine.sign_in_as(Some(s.who("Björn"))).unwrap();
    app.engine.library.refresh_playlists().await.unwrap();
    let App { engine, dir } = app;
    drop(engine);
    // As a crash leaves it: half a reply beside, and one that's there but cut.
    s.fault(json!([{"what": "refuse"}])).await;
    let app = s.app_in("alice", 10, dir);
    let lib = &app.engine.library;
    until("last seen lists", || lib.playlists().borrow().is_some()).await;
    until("offline", || !app.engine.status.online()).await;
    let began = Instant::now();
    let seen = lib.playlist(&never).await.unwrap();
    assert!(seen.kept && !seen.entry.is_empty());
    assert!(began.elapsed() < Duration::from_millis(100), "{:?}", began.elapsed());
    let theirs: Vec<_> = lib.playlists().borrow().as_ref().unwrap().iter().map(|p| p.name.clone()).collect();
    assert!(theirs.contains(&"Secret Plans".to_owned()) && !theirs.contains(&"Björn's Private".to_owned()));
    assert!(app.client().strict.playlists().await.unwrap_err().out_of_reach());
    assert!(app.client().strict.playlist(&never).await.unwrap_err().out_of_reach());
    app.engine.sign_in_as(Some(s.who("Björn"))).unwrap();
    until("his", || lib.playlists().borrow().is_some()).await;
    let his: Vec<_> = lib.playlists().borrow().as_ref().unwrap().iter().map(|p| p.name.clone()).collect();
    assert!(his.contains(&"Björn's Private".to_owned()) && !his.contains(&"Secret Plans".to_owned()));
    assert!(lib.playlist(&s.list("Secret Plans")).await.is_err(), "hers, from his copies");
    app.engine.sign_in_as(None).unwrap();
    app.engine.forget(&s.who("alice"));
    assert_eq!(std::fs::read_dir(app.dir.path().join("data/responses")).unwrap().count(), 1);
    // A reply half the length it was, that says it's whole.
    s.fault(json!([{"what": "truncate", "part": 0.5, "match": "getPlaylist"}])).await;
    let fresh = s.app("alice", 10);
    assert!(fresh.client().strict.playlist(&never).await.unwrap_err().out_of_reach());
    assert!(fresh.engine.library.playlist(&never).await.is_err());
    s.fault(json!([{"what": "status", "code": 500, "match": "getPlaylist"}])).await;
    assert!(fresh.engine.library.playlist(&never).await.is_err());
    s.fault(json!([])).await;
}
