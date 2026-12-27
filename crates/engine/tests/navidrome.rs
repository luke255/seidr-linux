//! The engine against a real Navidrome: a throwaway one with made-up music (`docs/TESTING.md`). Skipped unless
//! `SEIDR_TEST_ND` names its folder; `scripts/test-server.sh` sees to that.

#![allow(clippy::unwrap_used, reason = "a test: where it stops is what's wrong")]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use seidr_core::server::model::Playlist;
use seidr_core::server::{AccountId, Error, Login, PlaylistChange, Secret, Starred};
use seidr_core::star::Starrable;
use seidr_core::stock::Stock;
use seidr_core::sync::{Source, SourceType};
use seidr_engine::accounts::{NotIn, Stage};
use seidr_engine::bus::{Change, Edited, Hook, SyncAsk};
use seidr_engine::editor::{Outcome, Saved};
use seidr_engine::http::{Http, Limits};
use seidr_engine::library::Library;
use seidr_engine::secrets::{Keys, NoKey};
use seidr_engine::server::Client;
use seidr_engine::session::Who;
use seidr_engine::{Boxed, Dirs, Engine, Pace, Setup};
use serde_json::{Value, json};
use tokio::sync::{Mutex, MutexGuard};

/// One at a time: they share a server, and what's wrong with it.
static TURN: Mutex<()> = Mutex::const_new(());

struct Server {
    dir: PathBuf,
    info: Value,
    _turn: MutexGuard<'static, ()>,
}

impl Server {
    async fn get() -> Option<Server> {
        let Some(dir) = std::env::var_os("SEIDR_TEST_ND").map(PathBuf::from) else {
            eprintln!("skipped: SEIDR_TEST_ND isn't set (scripts/test-server.sh)");
            return None;
        };
        let turn = TURN.lock().await;
        let info = serde_json::from_slice(&std::fs::read(dir.join("info.json")).unwrap()).unwrap();
        let s = Server { dir, info, _turn: turn };
        s.fault(json!([])).await;
        Some(s)
    }

    fn url(&self) -> &str {
        self.info["url"].as_str().unwrap()
    }

    fn playlist(&self, name: &str) -> &str {
        self.info["playlists"][name].as_str().unwrap()
    }

    /// As `nd.py NAME fault` writes it.
    async fn fault(&self, what: Value) {
        std::fs::write(self.dir.join("faults.json.new"), what.to_string()).unwrap();
        std::fs::rename(self.dir.join("faults.json.new"), self.dir.join("faults.json")).unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    fn asked(&self, what: &str) -> usize {
        let log = std::fs::read_to_string(self.dir.join("requests.log")).unwrap_or_default();
        log.lines().filter(|l| l.contains(what)).count()
    }

    /// A song as it was made, by title: its path and length.
    fn song(&self, title: &str) -> Value {
        let all: Vec<Value> = serde_json::from_slice(&std::fs::read(self.dir.join("songs.json")).unwrap()).unwrap();
        all.into_iter().find(|s| s["title"] == title).unwrap()
    }

    async fn scan(&self, http: &Http) {
        let of = |m: &str| {
            format!("{}/rest/{m}.view?u=admin&p=seidr&v=1.16.1&c=test&f=json", self.info["behind"].as_str().unwrap())
        };
        http.public(&(of("startScan") + "&fullScan=true").parse().unwrap()).await.unwrap();
        loop {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let body = http.public(&of("getScanStatus").parse().unwrap()).await.unwrap().body().await.unwrap();
            let now: Value = serde_json::from_slice(&body).unwrap();
            if now["subsonic-response"]["scanStatus"]["scanning"] == false {
                return;
            }
        }
    }
}

struct App {
    engine: Engine,
    dir: tempfile::TempDir,
}

impl App {
    /// Signed in, or still signed in, with waits ten times shorter.
    async fn new(server: &Server, name: &str) -> App {
        App::start(server, name, tempfile::tempdir().unwrap()).await
    }

    async fn start(server: &Server, name: &str, dir: tempfile::TempDir) -> App {
        let dirs = Dirs { data: dir.path().join("data"), cache: dir.path().join("cache") };
        let limits = Limits { screens: Duration::from_secs(3), truth: Duration::from_secs(5), ..Limits::default() };
        let engine =
            Engine::start(Setup { limits, pace: Pace(10), ..Setup::new(dirs, "test", Arc::new(Key)) }).unwrap();
        let mut now = engine.accounts.watch();
        if now.borrow().accounts.is_empty() {
            engine.accounts.sign_in(Login::new(server.url(), name, "seidr"), false).await.unwrap();
        }
        now.wait_for(|n| n.stage == Stage::App).await.unwrap();
        App { engine, dir }
    }

    fn client(&self) -> Arc<Client> {
        self.engine.client().unwrap()
    }
}

fn who(url: &str, name: &str) -> Who {
    Who::account(AccountId::new("main", name), Login::new(url, name, "seidr"))
}

/// A keyring that's always open.
struct Key;

impl Keys for Key {
    fn key(&self) -> Boxed<'_, Result<Vec<u8>, NoKey>> {
        Box::pin(async { Ok(vec![1; 64]) })
    }
}

async fn until(what: &str, mut is: impl FnMut() -> bool) {
    for _ in 0..1000 {
        if is() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never happened: {what}");
}

/// The next that fits, within 10 s.
async fn hear<T: Clone + std::fmt::Debug + seidr_engine::bus::Everything>(
    from: &mut seidr_engine::bus::Heard<T>,
    fits: impl Fn(&T) -> bool,
) {
    let wait = async {
        while let Some(t) = from.next().await {
            if fits(&t) {
                return;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait).await.expect("never heard");
}

fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}

// LIB-001, LIB-004, LIB-006, LIB-047
#[tokio::test]
async fn browses() {
    let Some(s) = Server::get().await else { return };
    let app = App::new(&s, "björn").await;
    let c = app.client();
    let lists = c.strict.playlists().await.unwrap();
    let mine = |name: &str| lists.iter().find(|p| p.name == name).unwrap().owned_by("björn");
    assert!(mine("Björn's Party") && !mine("Morning Mix"));

    let app = App::new(&s, "alice").await;
    let c = app.client();
    let pong = c.strict.ping().await.unwrap();
    assert_eq!((pong.kind.as_deref(), pong.open_subsonic), (Some("navidrome"), true));
    let all = c.strict.playlist(s.playlist("Everything")).await.unwrap();
    assert_eq!((all.song_count, all.entry.len()), (200, 200));
    assert!(c.strict.playlist(s.playlist("Empty")).await.unwrap().entry.is_empty());
    let twice = c.strict.playlist(s.playlist("Twice Over")).await.unwrap();
    assert_eq!(twice.entry.len(), twice.song_count as usize);
    assert!(c.strict.playlist("no-such-list").await.unwrap_err().not_found());
    assert!(c.screens.album("no-such-album").await.unwrap_err().gone());

    let albums = c.screens.album_list("alphabeticalByName", 500, 0).await.unwrap();
    assert_eq!(albums.len(), 28);
    let album = c.screens.album(&albums[0].id).await.unwrap();
    assert_eq!(album.song.len(), album.song_count as usize);
    let artists = c.screens.artists().await.unwrap();
    assert!(artists.iter().any(|a| a.name == "1999"));
    assert!(!c.screens.artist(&artists[0].id).await.unwrap().album.is_empty());
    let found = c.screens.search("Dimma", (5, 10, 20)).await.unwrap();
    assert!(found.song.iter().any(|x| x.title == "Dimma"));
    assert!(!c.screens.starred().await.unwrap().song.is_empty());
    assert!(!c.strict.album_info(&album.id).await.is_err_and(|e| !e.not_found()));
    assert!(!c.strict.user("alice").await.unwrap().admin_role);
    c.strict.bookmarks().await.unwrap();
    c.strict.now_playing().await.unwrap();
    let nobody = app.engine.client_of(&who(s.url(), "nobody")).unwrap();
    let e = nobody.strict.playlists().await.unwrap_err();
    assert!(e.login_refused() && !e.refused_for_good());
}

// LIB-003, LIB-004
#[tokio::test]
async fn edits_a_playlist() {
    let Some(s) = Server::get().await else { return };
    let app = App::new(&s, "alice").await;
    let c = app.client();
    let songs: Vec<_> =
        c.strict.playlist(s.playlist("Everything")).await.unwrap().entry.iter().map(|e| e.id.clone()).collect();
    let made = c.strict.create_playlist("Ny lista & så", &songs[..3]).await.unwrap().expect("says which");
    let now = async || c.strict.playlist(&made.id).await.unwrap().into_inner();
    let ids = |p: &seidr_core::server::model::Playlist| p.entry.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
    assert_eq!((now().await.name.as_str(), ids(&now().await)), ("Ny lista & så", songs[..3].to_vec()));
    let change = PlaylistChange {
        name: Some("Döpt om".into()),
        add: vec![songs[5].clone()],
        remove: vec![0],
        ..Default::default()
    };
    c.strict.update_playlist(&made.id, &change).await.unwrap();
    let p = now().await;
    assert_eq!((p.name.as_str(), ids(&p)), ("Döpt om", vec![songs[1].clone(), songs[2].clone(), songs[5].clone()]));
    // Ten times over: 2,000 songs, in one go.
    let many: Vec<_> = songs.iter().rev().cycle().take(2000).cloned().collect();
    c.strict.replace_songs(&made.id, &many).await.unwrap();
    assert_eq!(ids(&now().await), many);
    c.strict.delete_playlist(&made.id).await.unwrap();
    assert!(c.strict.playlist(&made.id).await.unwrap_err().not_found());
}

// SYN-134 to SYN-160, SMT-065 to SMT-070, LIB-176, SMT-109
#[tokio::test]
async fn changes_playlists_and_makes_its_own() {
    let Some(s) = Server::get().await else { return };
    let app = App::new(&s, "alice").await;
    let (c, e) = (app.client(), &app.engine);
    let songs: Vec<_> =
        c.strict.playlist(s.playlist("Everything")).await.unwrap().entry.iter().map(|e| e.id.clone()).collect();
    let pick = |all: &[usize]| all.iter().map(|n| songs[*n].clone()).collect::<Vec<_>>();
    let made = e.editor.create("Redigerad", pick(&[0, 1, 2])).await.unwrap();
    let now = async |id: &str| {
        let p = c.strict.playlist(id).await.unwrap().into_inner();
        let songs: Vec<_> = p.entry.iter().map(|e| songs.iter().position(|s| *s == e.id).unwrap()).collect();
        (p.name, p.public, songs)
    };
    assert_eq!(e.editor.add(&made, &pick(&[3, 0])).await, Outcome::Applied);
    let (_, before) = e.editor.remove(&made, &songs[0], 0).await;
    assert_eq!(now(&made).await.2, [1, 2, 3, 0]);
    assert_eq!(e.editor.undo_remove(&made, songs[0].clone(), before.unwrap()).await, Outcome::Applied);
    assert_eq!(e.editor.reorder(&made, pick(&[0, 1, 2, 3, 0]), pick(&[3, 0, 0, 1, 2])).await, Outcome::Applied);
    assert_eq!(e.editor.rename(&made, "Döpt om").await, Outcome::Applied);
    assert_eq!(e.editor.share(&made, true).await, Outcome::Applied);
    assert_eq!(now(&made).await, ("Döpt om".into(), true, vec![3, 0, 0, 1, 2]));

    // A broken server is told of there and then. One that isn't there is waited for.
    s.fault(json!([{"what": "status", "code": 500, "match": "updatePlaylist"}])).await;
    assert!(matches!(e.editor.add(&made, &pick(&[4])).await, Outcome::Failed(Error::Http(500))));
    s.fault(json!([{"what": "refuse"}])).await;
    assert_eq!(e.editor.add(&made, &pick(&[4])).await, Outcome::Queued);
    assert_eq!(e.editor.remove(&made, &songs[0], 1).await.0, Outcome::Queued);
    let me = c.who().id().unwrap().clone();
    assert_eq!(e.accounts.unsent(&me), 2);
    s.fault(json!([])).await;
    e.set_network(true, false);
    until("in reach", || e.status.online()).await;
    e.downloads.sync_now();
    until("sent", || e.accounts.unsent(&me) == 0).await;
    assert_eq!(now(&made).await.2, [3, 0, 1, 2, 4]);

    // Its picture, which a new listing agrees with.
    until("takes pictures", || e.library.pictures().borrow().taken).await;
    let cover = c.strict.playlist(&made).await.unwrap().cover_art.clone().unwrap();
    let jpeg = e.covers.get(&c, &cover, 300).await.unwrap();
    e.library.set_picture(&made, Some(&jpeg)).await.unwrap();
    assert!(e.library.pictures().borrow().own.contains(&made));
    e.library.set_picture(&made, None).await.unwrap();
    assert!(!e.library.pictures().borrow().own.contains(&made));

    let gone = e.editor.delete(&made).await.unwrap().unwrap();
    assert!(c.strict.playlist(&made).await.unwrap_err().not_found());
    let again = e.editor.undelete(gone).await.unwrap();
    assert_eq!(now(&again).await, ("Döpt om".into(), true, vec![3, 0, 1, 2, 4]));
    e.editor.delete(&again).await.unwrap();
    // A smart one comes back with its rules, not with today's songs.
    let smart = e.editor.delete(s.playlist("Smart: Matches Nothing")).await.unwrap().unwrap();
    let smart = e.editor.undelete(smart).await.unwrap();
    assert!(c.native().unwrap().playlist(&smart).await.unwrap().rules.is_some());

    // The most played lately, before the songs there's little to say of.
    let hot: BTreeSet<_> = s.info["hot"].as_array().unwrap().iter().map(|id| id.as_str().unwrap()).collect();
    let made = e.library.stock_songs(Stock::Hot).await.unwrap();
    assert_eq!(made.iter().take(hot.len()).map(|s| s.id.as_str()).collect::<BTreeSet<_>>(), hot);
    for which in [Stock::Anthems, Stock::Rediscover] {
        assert!(!e.library.stock_songs(which).await.unwrap().is_empty(), "{which:?}");
    }
}

// SMT-036 to SMT-042, SMT-061, SMT-127 to SMT-143
#[tokio::test]
async fn smart_rules_and_folders() {
    let Some(s) = Server::get().await else { return };
    let app = App::new(&s, "alice").await;
    let (c, e) = (app.client(), &app.engine);
    until("Navidrome", || e.library.pictures().borrow().native).await;
    let rules = |text: Value| text.as_object().unwrap().clone();
    let year = |y: i32| rules(json!({"all": [{"gt": {"year": y}}], "sort": "-year,+title", "limit": 5}));
    let smart = e.editor.create_smart("Nytt", year(1900)).await.unwrap();
    assert!(!c.strict.playlist(&smart).await.unwrap().entry.is_empty());
    let seen = e.editor.rules(&smart).await.unwrap();
    assert_eq!(seen.rules, year(1900), "as they were sent");
    let saved = e.editor.save_rules(&smart, seen.rules.clone(), year(2990), Some("Nyare".into())).await.unwrap();
    assert!(matches!(&saved, Saved::Done(r) if r.name == "Nyare" && r.rules == year(2990)));
    assert!(matches!(e.editor.save_rules(&smart, seen.rules, year(5), None).await, Ok(Saved::Conflict(_))));
    let empty = e.editor.save_rules(&smart, year(2990), rules(json!({"all": []})), None).await;
    assert!(matches!(empty, Err(Error::NativeRefused(_))), "{empty:?}");
    let first = e.history.versions(c.who(), &smart).pop().unwrap();
    assert!(matches!(e.editor.restore_rules(&smart, &first).await, Ok(Saved::Done(r)) if r.name == "Nytt"));

    let listed = e.library.folders();
    let one = e.editor.create("Ett", vec![]).await.unwrap();
    let outer = e.editor.create_folder("Ytter", vec![smart.clone(), one.clone()], true, None).await.unwrap();
    let inner = e.editor.create_folder("Inner", vec![one.clone()], false, Some(outer.clone())).await.unwrap();
    until("in it", || listed.borrow().path(&one).as_deref() == Some("Ytter › Inner")).await;
    let name = async |id: &str| c.strict.playlist(id).await.unwrap().name.clone();
    assert_eq!((name(&one).await.as_str(), name(&smart).await.as_str()), ("Ytter - Inner - Ett", "Ytter - Nytt"));
    assert_eq!(e.library.playlist(&one).await.unwrap().name, "Ett");
    // It plays as what's in it, once the server has worked that out.
    assert_eq!(e.editor.rename(&outer, "Yttre").await, Outcome::Applied);
    assert_eq!(e.editor.share(&outer, true).await, Outcome::Applied);
    assert_eq!(e.editor.combine(&inner, true).await, Outcome::Applied);
    until("combined", || !listed.borrow().is_plain(&inner)).await;
    assert_eq!(name(&one).await, "Yttre - Inner - Ett");
    assert!(c.strict.playlist(&one).await.unwrap().public);
    // The last one out takes the folder with it, and Undo makes it again.
    let gone = e.editor.delete(&one).await.unwrap().unwrap();
    assert!(c.strict.playlist(&inner).await.unwrap_err().not_found());
    let again = e.editor.undelete(gone).await.unwrap();
    assert_eq!(name(&again).await, "Yttre - Inner - Ett");
    let mut left = listed.borrow().descendants(&outer);
    assert_eq!(left.len(), 3);
    assert_eq!(e.editor.delete_folder(&outer).await, Outcome::Applied);
    assert_eq!(name(&smart).await, "Nytt");
    left.retain(|id| !listed.borrow().is_folder(id));
    for id in left {
        e.editor.delete(&id).await.unwrap();
    }
    let names: Vec<_> = c.strict.playlists().await.unwrap().iter().map(|p| p.name.clone()).collect();
    assert!(!names.iter().any(|n| n.contains("Inner") || n.contains("Yttre") || n == "Nytt"), "{names:?}");
}

/// Asked for a playlist at the moment its rules change, Navidrome may keep what the old ones make as the new ones' songs.
// SMT-038
#[tokio::test]
async fn new_rules_never_show_the_old_ones_songs() {
    let Some(s) = Server::get().await else { return };
    let app = App::new(&s, "alice").await;
    let (c, e) = (app.client(), &app.engine);
    until("Navidrome", || e.library.pictures().borrow().native).await;
    // Many songs, so the server's at it for a while.
    let rules = |min: u32| json!({"all": [{"gt": {"duration": min}}], "sort": "title"}).as_object().unwrap().clone();
    let (old, new) = (rules(0), rules(30));
    let songs = async |id: &str| -> BTreeSet<String> {
        c.strict.playlist(id).await.unwrap().entry.iter().map(|s| s.id.clone()).collect()
    };
    let mut made = vec![];
    for n in 0..21 {
        made.push(e.editor.create_smart(&format!("Test {n:02}"), old.clone()).await.unwrap());
    }
    let olds = songs(&made[0]).await;
    // Something downloaded that goes by rules, so what an edit takes out matters.
    let few = json!({"all": [{"gt": {"year": 1900}}], "limit": 1}).as_object().unwrap().clone();
    let one = e.editor.create_smart("Test one", few).await.unwrap();
    assert!(e.downloads.switch(&Source::new(SourceType::Playlist, &one, "Test one"), true));
    until("it's here", || e.downloads.shown().done == 1).await;
    let news = e.editor.create_smart("Test new", new.clone()).await.unwrap();
    let news = songs(&news).await;
    assert!(olds.len() > 150 && news.len() > 50 && olds.len() > news.len(), "{} {}", olds.len(), news.len());
    let mut wrong = vec![];
    // Edited, undone, and then the first version put back: each once the server would work them out again.
    for (how, rules, right) in [("edited", &new, &news), ("undone", &old, &olds), ("restored", &new, &news)] {
        tokio::time::sleep(Duration::from_millis(5500)).await;
        for id in &made {
            let done = if how == "restored" {
                let all = e.history.versions(c.who(), id);
                let v = all.iter().find(|v| v.rules.as_deref().is_some_and(|r| r.contains("30"))).unwrap();
                e.editor.restore_rules(id, v).await
            } else {
                let was = if how == "edited" { &old } else { &new };
                e.editor.save_rules(id, was.clone(), rules.clone(), None).await
            };
            assert!(matches!(done, Ok(Saved::Done(_))), "{done:?}");
            if songs(id).await != *right {
                wrong.push(how);
            }
        }
    }
    for id in made.iter().chain([&one]) {
        e.editor.delete(id).await.unwrap();
    }
    assert!(wrong.is_empty(), "{} of 63: {wrong:?}", wrong.len());
}

// LIB-018 to LIB-023, SET-098
#[tokio::test]
async fn songs_covers_and_lyrics() {
    let Some(s) = Server::get().await else { return };
    let app = App::new(&s, "alice").await;
    let c = app.client();
    let all = c.strict.playlist(s.playlist("Everything")).await.unwrap();
    let song = |title: &str| all.entry.iter().find(|e| e.title == title).unwrap_or_else(|| panic!("{title}")).clone();
    let first = all.entry.iter().find(|e| e.suffix.as_deref() == Some("flac")).unwrap();
    let file = s.dir.join("music").join(s.song(&first.title)["path"].as_str().unwrap());
    let original = read(&file);
    for address in [c.stream(&first.id), c.download(&first.id)] {
        assert!(c.fetch(&address.unwrap(), &[]).await.unwrap().body().await.unwrap() == original, "not the original");
    }
    let part = c.fetch(&c.stream(&first.id).unwrap(), &[("range", "bytes=1000-1999")]).await.unwrap();
    assert_eq!((part.status(), part.body().await.unwrap()), (206, original[1000..2000].to_vec()));

    assert_eq!(c.can_convert().await, Some(true));
    let long = song(s.song(&first.title)["title"].as_str().unwrap());
    let size = async |offset| {
        c.fetch(&c.converted(&long.id, 128, offset).unwrap(), &[]).await.unwrap().body().await.unwrap().len()
    };
    let (whole, rest) = (size(0).await, size(u64::from(long.duration / 2)).await);
    assert!(rest > 0 && rest < whole * 3 / 4, "{rest} of {whole}");

    let art = first.cover_art.clone().unwrap();
    let covers = &app.engine.covers;
    let picture = covers.get(&c, &art, 300).await.unwrap();
    assert!(picture.len() > 500);
    let before = s.asked("getCoverArt");
    assert_eq!(covers.get(&c, &art, 300).await.unwrap(), picture);
    assert_eq!(s.asked("getCoverArt"), before);

    let timed = all.entry.iter().find(|e| e.album.as_deref() == Some("Första ljuset")).unwrap();
    let found = c.lyrics(&timed.id, "", &timed.title, true).await.unwrap().expect("has lyrics");
    assert!(found.lines.len() > 1 && found.lines[1].start.is_some());
    let none = all.entry.iter().find(|e| e.album.as_deref() == Some("Tin Roof")).unwrap();
    assert_eq!(c.lyrics(&none.id, "", &none.title, true).await.unwrap(), None);
}

// LIB-024 to LIB-033
#[tokio::test]
async fn navidromes_own_api() {
    let Some(s) = Server::get().await else { return };
    let app = App::new(&s, "alice").await;
    let c = app.client();
    let nd = c.native().unwrap();
    let logins = s.asked("/auth/login");
    let (lists, starred, songs) = tokio::join!(nd.playlists(), nd.starred_playlists(), nd.songs_by_plays(0, 50));
    let (lists, songs) = (lists.unwrap(), songs.unwrap());
    assert_eq!(s.asked("/auth/login"), logins + 1);
    assert!(lists.takes_pictures);
    let one = |name: &str| lists.list.iter().find(|p| p.name == name).unwrap();
    assert!(one("Morning Mix").has_picture && !one("Gapless").has_picture);
    assert!(one("Smart: Most Played").rules.is_some() && one("Gapless").rules.is_none());
    assert_eq!((songs.rows.len(), songs.total), (50, 200));
    assert!(songs.rows.is_sorted_by(|a, b| a.plays >= b.plays));

    // A love for a playlist, which Subsonic takes but never shows.
    let id = s.playlist("Gapless");
    let before: Vec<_> = starred.unwrap().into_iter().map(|(id, _)| id).collect();
    assert!(!before.iter().any(|x| x == id) && before.len() < lists.list.len());
    c.strict.star(Starred::Id(id), true).await.unwrap();
    assert!(nd.starred_playlists().await.unwrap().iter().any(|(x, at)| x == id && at.is_some()));
    c.strict.star(Starred::Id(id), false).await.unwrap();

    // Its name alone.
    let smart = one("Smart: Loved Lately");
    let name = |n: &str| json!({"name": n}).as_object().unwrap().clone();
    nd.update_playlist(&smart.id, name("Renamed")).await.unwrap();
    let after = nd.playlist(&smart.id).await.unwrap();
    assert_eq!((after.name.as_str(), &after.rules, after.public), ("Renamed", &smart.rules, smart.public));
    nd.update_playlist(&smart.id, name(&smart.name)).await.unwrap();
    let rules = json!({"name": "Made here", "rules": {"all": [{"is": {"loved": true}}], "sort": "title", "limit": 5}});
    let made = nd.create_playlist(rules.as_object().unwrap().clone()).await.unwrap();
    assert_eq!(Value::Object(nd.playlist(&made).await.unwrap().rules.unwrap())["limit"], 5);
    nd.delete_playlist(&made).await.unwrap();
    assert_eq!(nd.playlist(&made).await.unwrap_err(), Error::NativeRefused(404));

    let art = c.strict.album_list("newest", 1, 0).await.unwrap()[0].cover_art.clone().unwrap();
    let jpeg = app.engine.covers.get(&c, &art, 300).await.unwrap();
    nd.set_picture(id, &jpeg).await.unwrap();
    assert!(nd.playlist(id).await.unwrap().has_picture);
    nd.remove_picture(id).await.unwrap();
    assert!(!nd.playlist(id).await.unwrap().has_picture);
}

// LIB-004, LIB-030
#[tokio::test]
async fn plays() {
    let Some(s) = Server::get().await else { return };
    let app = App::new(&s, "alice").await;
    let c = app.client();
    let nd = c.native().unwrap();
    let before = nd.plays_since(0).await.unwrap();
    assert!(before.len() >= s.info["plays"]["alice"].as_u64().unwrap() as usize);
    assert_eq!(nd.first_play().await.unwrap().unwrap().id, before.last().unwrap().id);
    let at = seidr_engine::clock::now_ms() / 1000 * 1000;
    let song = before[0].song.clone();
    c.strict.scrobble(&song, at, true).await.unwrap();
    let after = nd.plays_since(at - 1).await.unwrap();
    assert!(after.iter().any(|p| p.song == song && p.at == at), "in milliseconds, both ways");
    assert_eq!(nd.plays_since(0).await.unwrap().len(), before.len() + 1);
    let ids: Vec<_> =
        c.strict.playlist(s.playlist("Everything")).await.unwrap().entry.iter().map(|e| e.id.clone()).collect();
    assert_eq!(nd.tracks(&ids).await.unwrap().len(), 200, "in twos of a hundred");
    assert!(nd.missing_songs(&ids).await.unwrap().is_empty());
    // Björn's own, not hers.
    let his = App::new(&s, "Björn").await;
    assert_eq!(his.client().native().unwrap().plays_since(0).await.unwrap().len() as u64, s.info["plays"]["Björn"]);
}

// LIB-033
#[tokio::test]
async fn an_admin_sets_a_password() {
    let Some(s) = Server::get().await else { return };
    let (root, alice) = (App::new(&s, "admin").await, App::new(&s, "alice").await);
    assert_eq!(
        alice.client().native().unwrap().user("guest").await.map(|_| ()).unwrap_err(),
        Error::NativeRefused(403)
    );
    let c = root.client();
    let nd = c.native().unwrap();
    let name = format!("made-{}", seidr_engine::clock::now_ms());
    nd.create_user(&name, &Secret::new("one")).await.unwrap();
    let user = nd.user(&name.to_uppercase()).await.unwrap().expect("made");
    assert!(!user.is_admin);
    nd.set_password(&user, &Secret::new("two")).await.unwrap();
    let ping = async |password: &str| {
        let who = Who::trying(Login::new(s.url(), &name, password));
        root.engine.client_of(&who).unwrap().strict.ping().await.map(|_| ())
    };
    assert!(ping("two").await.is_ok());
    assert!(ping("one").await.unwrap_err().login_refused());
    let me = nd.user("admin").await.unwrap().unwrap();
    assert_eq!(nd.set_password(&me, &Secret::new("x")).await.unwrap_err(), Error::NativeRefused(403));
}

// LIB-007, LIB-010, LIB-011, LIB-015, LIB-017, SET-090, SET-104
#[tokio::test]
async fn the_server_misbehaves() {
    let Some(s) = Server::get().await else { return };
    let app = App::new(&s, "alice").await;
    let (e, c, id) = (&app.engine, app.client(), s.playlist("Gapless"));
    let mut syncs = e.bus.syncs();
    let whole = c.screens.playlist(id).await.unwrap().into_inner();
    let half = json!([{"what": "truncate", "part": 0.5, "match": "getPlaylist"}]);
    let bad = [json!([{"what": "status", "code": 503}]), json!([{"what": "refuse"}]), half, json!([{"what": "hang"}])];
    for fault in bad {
        until("online", || e.status.online()).await;
        s.fault(fault.clone()).await;
        assert!(c.strict.playlist(id).await.unwrap_err().out_of_reach(), "{fault}");
        let seen = c.screens.playlist(id).await.unwrap();
        assert!(seen.kept && *seen == whole, "{fault}");
        s.fault(json!([])).await;
    }
    until("online", || e.status.online()).await;
    hear(&mut syncs, |s| *s == SyncAsk::All).await;
    s.fault(json!([{"what": "status", "code": 500}])).await;
    assert_eq!(c.screens.playlist(id).await.unwrap_err(), Error::Http(500));

    // Started again with no server at all.
    s.fault(json!([{"what": "refuse"}])).await;
    let App { engine, dir } = app;
    drop(engine);
    let app = App::start(&s, "alice", dir).await;
    assert!(app.client().screens.playlist(id).await.unwrap().kept);
    s.fault(json!([])).await;
    until("it finds it by itself", || app.engine.status.online() && app.engine.status.now().returns == 1).await;
}

#[derive(Default)]
struct Ear {
    ours: AtomicUsize,
    stars: AtomicUsize,
    listed: std::sync::Mutex<Vec<String>>,
}

impl Hook for Ear {
    fn listed(&self, _who: &Who, all: &[Playlist]) {
        *self.listed.lock().unwrap() = all.iter().map(|p| p.id.clone()).collect();
    }
    fn listening(&self) -> bool {
        self.ours.fetch_add(1, Ordering::SeqCst);
        false
    }
    fn stars(&self) -> Boxed<'_, bool> {
        self.stars.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { true })
    }
}

// LIB-034 to LIB-043, LIB-048
#[tokio::test]
async fn hears_what_others_do() {
    let Some(s) = Server::get().await else { return };
    let (app, phone, bjorn) = (App::new(&s, "alice").await, App::new(&s, "alice").await, App::new(&s, "Björn").await);
    let (e, elsewhere, ear) = (&app.engine, phone.client(), Arc::new(Ear::default()));
    e.bus.hook(ear.clone());
    let (mut edits, mut changes, mut syncs) = (e.bus.edits(), e.bus.changes(), e.bus.syncs());
    e.live.look(true);
    let connected = e.live.connected();
    until("live", || *connected.borrow() && e.library.playlists().borrow().is_some()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;

    // From the phone, to a list she has open here.
    let id = s.playlist("Gapless").to_owned();
    let songs = elsewhere.strict.playlist(&id).await.unwrap().entry.clone();
    let add = PlaylistChange { add: vec![songs[0].id.clone()], ..Default::default() };
    elsewhere.strict.update_playlist(&id, &add).await.unwrap();
    hear(&mut edits, |x| *x == Edited::One(id.clone())).await;
    let source = format!("playlist:{id}");
    hear(&mut syncs, |x| matches!(x, SyncAsk::These(t) if t.contains(&source))).await;
    let shown = e.library.playlists();
    let there = |id: &str| shown.borrow().iter().flat_map(|l| l.iter()).any(|p| p.id == id);
    let count = || shown.borrow().as_ref()?.iter().find(|p| p.id == id).map(|p| p.song_count as usize);
    until("the count moves", || count() == Some(songs.len() + 1)).await;
    let undo = PlaylistChange { remove: vec![songs.len()], ..Default::default() };
    elsewhere.strict.update_playlist(&id, &undo).await.unwrap();

    // A new one, which Navidrome says nothing of.
    let made = elsewhere.strict.create_playlist("From the phone", &[]).await.unwrap().unwrap().id;
    until("it's listed", || there(&made)).await;
    elsewhere.strict.delete_playlist(&made).await.unwrap();
    until("it's gone", || !there(&made)).await;

    // Loves.
    let stars = ear.stars.load(Ordering::SeqCst);
    for song in &songs {
        elsewhere.strict.star(Starred::Id(&song.id), true).await.unwrap();
    }
    hear(&mut changes, |c| *c == Change::Annotations).await;
    assert!(ear.stars.load(Ordering::SeqCst) - stars <= 2, "not one for each");
    hear(&mut syncs, |x| matches!(x, SyncAsk::These(t) if t.contains(seidr_engine::bus::LOVED))).await;
    for song in &songs {
        elsewhere.strict.star(Starred::Id(&song.id), false).await.unwrap();
    }

    // One of our own lists, rung by somebody else.
    let theirs = bjorn.client();
    let made = theirs.strict.create_playlist(seidr_core::names::LISTENING, &[]).await.unwrap().unwrap().id;
    let share = PlaylistChange { public: Some(true), comment: Some("{}".into()), ..Default::default() };
    theirs.strict.update_playlist(&made, &share).await.unwrap();
    until("she has it", || ear.listed.lock().unwrap().contains(&made)).await;
    assert!(!there(&made), "but it doesn't show");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let ours = ear.ours.load(Ordering::SeqCst);
    theirs.strict.ring(&made).await;
    until("rung", || ear.ours.load(Ordering::SeqCst) > ours).await;
    theirs.strict.delete_playlist(&made).await.unwrap();

    // A song goes, and a scan notices.
    let gone = s.song("Dimma")["path"].as_str().unwrap().to_owned();
    let (here, away) = (s.dir.join("music").join(&gone), s.dir.join("away/song"));
    std::fs::create_dir_all(away.parent().unwrap()).unwrap();
    std::fs::rename(&here, &away).unwrap();
    s.scan(&e.http).await;
    hear(&mut changes, |c| *c == Change::Music).await;
    // It's put back while nobody's looking.
    e.live.look(false);
    until("hung up", || !*connected.borrow()).await;
    std::fs::rename(&away, &here).unwrap();
    s.scan(&e.http).await;
    let mut changes = e.bus.changes();
    e.live.look(true);
    hear(&mut changes, |c| *c == Change::Music).await;

    // The server goes, and comes back.
    s.fault(json!([{"what": "refuse"}])).await;
    until("noticed", || !*connected.borrow() && !e.status.online()).await;
    s.fault(json!([])).await;
    until("back", || *connected.borrow() && e.status.online()).await;
    let id = e.accounts.watch().borrow().in_use.clone().unwrap();
    e.accounts.sign_out(&id).await;
    until("closed", || !*connected.borrow()).await;
}

// LIB-056 to LIB-059, LIB-061, LIB-066, LIB-067
#[tokio::test]
async fn the_library() {
    let Some(s) = Server::get().await else { return };
    let (app, phone) = (App::new(&s, "alice").await, App::new(&s, "alice").await);
    let (e, l) = (&app.engine, &app.engine.library);
    until("filled", || *l.can_star_playlists().borrow()).await;
    let lists = l.refresh_playlists().await.unwrap();
    assert!(!lists.is_empty());
    l.warm().await;
    // The first sync may have been at it already.
    until("kept", || lists.iter().all(|p| l.playlist_songs().borrow().contains_key(&p.id))).await;

    let (albums, artists) = (l.albums(false).await.unwrap(), l.artists(false).await.unwrap());
    let asked = s.asked("getAlbumList2");
    assert_eq!(l.albums(false).await.unwrap(), albums);
    assert_eq!(s.asked("getAlbumList2"), asked, "from memory");
    let album = l.album(&albums[0].id).await.unwrap();
    assert!(!album.song.is_empty());
    let artist = l.artist(&artists[0].id).await.unwrap();
    assert_eq!(artist.id, artists[0].id);
    l.top_songs(&artist.name).await;
    let song = &album.song[0];
    let found = l.search(&song.title).await.unwrap();
    assert!(found.song.iter().any(|f| f.id == song.id) && found.song.len() <= 20 && found.album.len() <= 10);

    // A love and stars of each kind, as another device sees them.
    let gapless = s.playlist("Gapless").to_owned();
    let all =
        [Starrable::Album(albums[0].clone()), Starrable::Artist(artists[0].clone()), Starrable::Playlist(gapless)];
    l.set_loved(&song.id, true).await.unwrap();
    for what in &all {
        l.set_starred(what.clone(), true).await.unwrap();
    }
    let theirs = &phone.engine.library;
    theirs.refresh_stars().await;
    assert!(theirs.loved().borrow().songs.contains(&song.id));
    assert_eq!(theirs.loved_songs().await.unwrap()[0].id, song.id, "last loved first");
    let starred = |l: &Library| l.stars().borrow().iter().map(|s| s.what.id().to_owned()).collect::<Vec<_>>();
    for what in &all {
        assert!(starred(theirs).contains(&what.id().to_owned()), "{}", what.id());
        l.set_starred(what.clone(), false).await.unwrap();
    }
    l.set_loved(&song.id, false).await.unwrap();
    theirs.refresh_stars().await;
    assert!(!theirs.loved().borrow().songs.contains(&song.id));
    assert!(all.iter().all(|what| !starred(theirs).contains(&what.id().to_owned())));

    // Out of reach, a heart goes back.
    s.fault(json!([{"what": "refuse"}])).await;
    assert!(l.set_loved(&song.id, true).await.is_err());
    assert!(!l.loved().borrow().songs.contains(&song.id));
    s.fault(json!([])).await;
    until("online", || e.status.online()).await;
}

// ACC-001, ACC-004 to ACC-006, ACC-008, ACC-032, ACC-039, ACC-045
#[tokio::test]
async fn several_people_on_one_computer() {
    let Some(s) = Server::get().await else { return };
    let app = App::new(&s, "ALICE").await;
    let a = &app.engine.accounts;
    let now = a.watch();
    let named = |name: &str| now.borrow().accounts.iter().find(|a| a.name() == name).map(|a| a.id.clone());
    until("the server's spelling", || named("alice").is_some()).await;
    // Seen, so the server's known by them.
    app.client().screens.playlists().await.unwrap();

    let wrong = a.sign_in(Login::new(s.url(), "Björn", "wrong"), false).await.unwrap_err();
    assert!(matches!(wrong, NotIn::Failed { ref error, .. } if error.login_refused()), "{wrong:?}");
    assert_eq!(now.borrow().accounts.len(), 1);

    // By another address, it's still the same server.
    let other = s.url().replace("127.0.0.1", "localhost");
    assert_ne!(other, s.url());
    a.sign_in(Login::new(&other, "björn", "seidr"), false).await.unwrap();
    let bjorn = now.borrow().in_use.clone().unwrap();
    assert_eq!(bjorn.pool(), "main");
    assert_eq!(now.borrow().stage, Stage::App);

    a.sign_out(&bjorn).await;
    assert_eq!((now.borrow().stage.clone(), now.borrow().in_use.clone()), (Stage::Picker { can_cancel: false }, None));
    assert!(app.engine.client().is_err());
    a.pick(&named("alice").unwrap());
    until("alice", || now.borrow().stage == Stage::App).await;
    assert!(app.client().strict.playlists().await.is_ok());
}
