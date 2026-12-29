//! Kids' lists and clean mode with the engine whole, against a server with a decoy, and one that fails.

use std::collections::BTreeMap;

use seidr_core::kids::HIDDEN_TITLE;
use seidr_core::queue::Context;
use seidr_core::server::model::Song;
use seidr_core::sync::{Source, SourceType};
use serde_json::{Value, json};

use super::*;
use crate::Engine;
use crate::engine::{Dirs, Pace, Setup};
use crate::server::tests::quick;
use crate::testing::{Answer, Asked, FakeKeys, Server, until};

#[derive(Clone)]
pub(crate) struct List {
    pub(crate) name: String,
    pub(crate) owner: String,
    pub(crate) songs: Vec<String>,
    pub(crate) public: bool,
}

#[derive(Default)]
pub(crate) struct World {
    pub(crate) lists: BTreeMap<String, List>,
    /// Navidrome's users, and whether they're admins.
    pub(crate) users: BTreeMap<String, bool>,
    passwords: BTreeMap<String, String>,
    pictures: Vec<String>,
    pub(crate) made: usize,
    /// Leaves the last song out of whole playlists.
    short: bool,
    /// Requests that get a 500.
    pub(crate) broken: Vec<&'static str>,
}

pub(crate) fn songs(all: &str) -> Vec<String> {
    all.chars().map(String::from).collect()
}

fn song(id: &str) -> Value {
    json!({"id": id, "title": format!("Song {id}"), "albumId": format!("al{id}"), "artistId": format!("ar{id}"),
        "coverArt": format!("mf-{id}_1"), "size": 9, "suffix": "flac", "duration": 60})
}

impl World {
    pub(crate) fn list(&mut self, id: &str, name: &str, owner: &str, all: &str) {
        let list = List { name: name.into(), owner: owner.into(), songs: songs(all), public: true };
        self.lists.insert(id.into(), list);
    }

    fn answer(&mut self, a: &Asked) -> Answer {
        if self.broken == ["all"] {
            return Answer::hang_up();
        }
        if self.broken.contains(&a.what()) {
            return Answer::status(500);
        }
        let user = a.field("u").unwrap_or_default().to_lowercase();
        let known = self.passwords.get(&user).cloned().unwrap_or_else(|| "right".into());
        let token = seidr_core::server::md5(&format!("{known}{}", a.field("s").unwrap_or_default()));
        if a.field("t").is_some_and(|t| t != token) {
            return Answer::refused(40, "Wrong username or password");
        }
        let id = a.field("id").unwrap_or_default();
        let show = |id: &String, l: &List, whole: bool| {
            let mut entry: Vec<_> = l.songs.iter().map(|s| song(s)).collect();
            if self.short {
                entry.pop();
            }
            json!({"id": id, "name": l.name, "owner": l.owner, "public": l.public, "songCount": l.songs.len(),
                "coverArt": format!("pl-{id}_1"), "changed": format!("{:?}{}", l.songs, l.name),
                "entry": if whole { entry } else { vec![] }})
        };
        match a.what() {
            "getUser" => {
                let admin = self.users.get(&user).copied().unwrap_or(false);
                Answer::ok(&format!(r#""user":{{"username":"{user}","adminRole":{admin}}}"#))
            }
            "getPlaylists" => {
                let sees = |l: &&List| l.public || l.owner == user;
                let all: Vec<_> =
                    self.lists.iter().filter(|(_, l)| sees(l)).map(|(id, l)| show(id, l, false)).collect();
                Answer::ok(&format!(r#""playlists":{}"#, json!({ "playlist": all })))
            }
            "getPlaylist" => match self.lists.get_key_value(&id) {
                Some((id, l)) => Answer::ok(&format!(r#""playlist":{}"#, show(id, l, true))),
                None => Answer::refused(70, "not found"),
            },
            // Settings sync's own, which has tests of its own.
            "createPlaylist" if a.field("name").is_some_and(|n| n == seidr_core::names::SETTINGS) => {
                Answer::refused(0, "No")
            }
            "createPlaylist" => {
                self.made += 1;
                let (id, name) = (format!("new{}", self.made), a.field("name").unwrap_or_default());
                let list = List { name, owner: user, songs: vec![], public: false };
                self.lists.insert(id.clone(), list);
                Answer::ok(&format!(r#""playlist":{{"id":"{id}"}}"#))
            }
            "updatePlaylist" => {
                let l = self.lists.get_mut(&a.field("playlistId").unwrap_or_default()).expect("there");
                l.public = a.field("public").map_or(l.public, |p| p == "true");
                if let Some(at) = a.field("songIndexToRemove") {
                    l.songs.remove(at.parse().expect("a number"));
                }
                l.songs.extend(a.field("songIdToAdd"));
                Answer::ok("")
            }
            "search3" => Answer::ok(&format!(r#""searchResult3":{{"song":[{},{}]}}"#, song("a"), song("x"))),
            "getSong" => Answer::ok(&format!(r#""song":{}"#, song(&id))),
            "download" | "stream" => Answer::new(200, "audio/flac", format!("{id:9}")),
            "getCoverArt" => Answer::new(200, "image/jpeg", id),
            // Navidrome's own.
            "login" => Answer::json(r#"{"token":"t"}"#),
            "playlist" => {
                let row = |id: &String| json!({"id": id, "name": id, "uploadedImage": if self.pictures.contains(id) { "p" } else { "" }});
                let all: Vec<_> = self.lists.keys().map(row).collect();
                Answer::json(Value::from(all).to_string()).header("X-Total-Count", &self.lists.len().to_string())
            }
            "user" if a.method == "POST" => {
                let new: Value = serde_json::from_slice(&a.body).expect("json");
                let name = new["userName"].as_str().expect("a name").to_lowercase();
                assert_eq!(new["isAdmin"], false);
                self.users.insert(name.clone(), false);
                self.passwords.insert(name, new["password"].as_str().expect("one").into());
                Answer::json(r#"{"id":"n"}"#)
            }
            "user" => {
                let row = |(name, admin): (&String, &bool)| json!({"id": name, "userName": name, "isAdmin": admin});
                Answer::json(Value::from(self.users.iter().map(row).collect::<Vec<_>>()).to_string())
                    .header("X-Total-Count", &self.users.len().to_string())
            }
            // `user/<id>`: the whole record.
            name if self.users.contains_key(name) => {
                if a.method == "PUT" {
                    let new: Value = serde_json::from_slice(&a.body).expect("json");
                    assert_eq!(new["email"], "kept@x", "Navidrome clears what's left out");
                    self.passwords.insert(name.into(), new["password"].as_str().expect("one").into());
                }
                Answer::json(
                    json!({"id": name, "userName": name, "isAdmin": self.users[name], "email": "kept@x"}).to_string(),
                )
            }
            _ => Answer::ok(""),
        }
    }
}

pub(crate) struct Rig {
    dir: tempfile::TempDir,
    keys: Arc<FakeKeys>,
    pub(crate) server: Server,
    pub(crate) world: Arc<Mutex<World>>,
}

impl Rig {
    /// Ann approves a, b and c; t may show its title and v its cover. Bob has a decoy.
    pub(crate) async fn new() -> Rig {
        let mut world = World::default();
        world.list("ok", " Seidr: Kids Approved", "Ann", "abc");
        world.list("titles", SAFE_TITLES, "ann", "t");
        world.list("art", SAFE_ART, "ann", "v");
        world.list("decoy", APPROVED, "bob", "xyz");
        world.list("p", "Mix", "bob", "axbtv");
        for name in ["ann", "bob", "kit", "guest"] {
            world.users.insert(name.into(), false);
        }
        let world = Arc::new(Mutex::new(world));
        let w = world.clone();
        let server = Server::start(move |a| lock(&w).answer(a)).await;
        Rig { dir: tempfile::tempdir().expect("folder"), keys: FakeKeys::open(), server, world }
    }

    pub(crate) fn start(&self) -> Engine {
        let dirs = Dirs { data: self.dir.path().join("data"), cache: self.dir.path().join("cache") };
        let machine = Some("this one".to_owned());
        let output = Some(crate::sound::testing::Paper::default().pen());
        let setup =
            Setup { limits: quick(), pace: Pace(50), machine, output, ..Setup::new(dirs, "test", self.keys.clone()) };
        Engine::start(setup).expect("starts")
    }

    pub(crate) async fn ann(&self) -> Engine {
        let e = self.start();
        e.accounts.sign_in(Login::new(self.server.url(), "ann", "right"), false).await.expect("in");
        e
    }

    fn songs(&self, list: &str, to: &str) {
        lock(&self.world).lists.get_mut(list).expect("there").songs = songs(to);
    }
}

fn has() -> How {
    How::Has(Secret::new("right"))
}

pub(crate) fn id(name: &str) -> AccountId {
    AccountId::new("main", name)
}

pub(crate) async fn choose(e: &Engine, name: &str) {
    e.accounts.pick(&id(name));
    until(name, || e.accounts.watch().borrow().in_use == Some(id(name))).await;
}

/// Kit's in use, with the lists here.
pub(crate) async fn kit(r: &Rig) -> Engine {
    let e = r.ann().await;
    e.kids.add("kit", false, has()).await.expect("added");
    choose(&e, "kit").await;
    until("kit's lists", || e.kids.may_play("a")).await;
    e
}

pub(crate) async fn quit(e: Engine) {
    e.accounts.secrets().settled().await;
    drop(e);
}

pub(crate) fn queued(e: &Engine) -> String {
    e.queue.shown().queue.entries().iter().map(|e| e.song_id.as_str()).collect()
}

pub(crate) fn from_server(ids: &str) -> Vec<Song> {
    ids.chars().map(|c| serde_json::from_value(song(&c.to_string())).expect("a song")).collect()
}

fn plays(e: &Engine) -> String {
    ('a'..='z').filter(|c| e.kids.may_play(&c.to_string())).collect()
}

// ACC-044
#[tokio::test]
async fn a_kid_signed_in_again_keeps_what_was_approved() {
    let r = Rig::new().await;
    let e = kit(&r).await;
    // From Add account, where nobody's in use.
    e.accounts.add();
    until("nobody", || e.accounts.watch().borrow().in_use.is_none() && e.library.playlists().borrow().is_none()).await;
    e.accounts.sign_in(Login::new(r.server.url(), "kit", "right"), false).await.expect("in again");
    assert_eq!(plays(&e), "abc");
    let found = e.library.search("song").await.expect("found").song;
    assert_eq!(found.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["a"]);
}

// ACC-096, ACC-100 to ACC-105, ACC-111, ACC-112, ACC-114
#[tokio::test]
async fn a_kid_has_what_their_own_grown_up_approved() {
    let r = Rig::new().await;
    // As the kid's own list, too.
    lock(&r.world).list("own", APPROVED, "kit", "xyz");
    let e = kit(&r).await;
    assert_eq!(plays(&e), "abc");
    let l = &e.library;
    let p = l.playlist("p").await.expect("shared").into_inner();
    let rows: Vec<_> = p.entry.iter().map(|s| (s.title.as_str(), s.cover_art.is_some(), s.locked)).collect();
    let expected =
        [("Song a", true, false), ("Song b", true, false), ("Song t", false, true), (HIDDEN_TITLE, true, true)];
    assert_eq!(rows, expected);
    assert_eq!((p.cover_art, p.song_count), (None, 5));
    assert!(l.cover("mf-a_1", 100).await.is_ok() && l.cover("mf-v_1", 100).await.is_ok());
    for hidden in ["mf-x_1", "mf-t_1", "pl-p_1", "ar-ara_1"] {
        assert_eq!(l.cover(hidden, 100).await, Err(Error::Hidden), "{hidden}");
    }
    let found = l.search("song").await.expect("found").song;
    assert_eq!(found.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["a"]);
    until("listed", || l.playlists().borrow().is_some()).await;
    assert_eq!(l.playlists().borrow().iter().flat_map(|l| l.iter()).map(|p| p.id.clone()).collect::<Vec<_>>(), ["p"]);
    // Somebody gives it a picture, which is theirs to choose.
    lock(&r.world).pictures.push("p".into());
    assert_eq!(e.kids.refresh().await, Ok(true));
    assert!(l.cover("pl-p_1", 100).await.is_ok());
    // One given here counts at once.
    lock(&r.world).pictures.push("own".into());
    assert_eq!(l.cover("pl-own_1", 100).await, Err(Error::Hidden));
    e.library.set_picture("own", Some(b"jpeg")).await.ok();
    until("known", || {
        e.kids.rules_of(&e.in_use().borrow().account.clone().unwrap()).is_some_and(|r| r.lists().pictures.len() == 2)
    })
    .await;
    // The library has them a moment after.
    let shown = async {
        while l.cover("pl-own_1", 100).await == Err(Error::Hidden) {
            tokio::task::yield_now().await;
        }
        l.cover("pl-own_1", 100).await
    };
    assert!(tokio::time::timeout(std::time::Duration::from_secs(5), shown).await.expect("shown").is_ok());
}

// ACC-103, ACC-104, ACC-119, ACC-120
#[tokio::test]
async fn only_a_whole_answer_counts_and_only_a_change_is_fetched() {
    let r = Rig::new().await;
    let e = kit(&r).await;
    until("quiet", || e.downloads.syncing().borrow().last.is_some()).await;
    assert_eq!(e.kids.refresh().await, Ok(false));
    // Nothing's changed, so none is asked for. (Not counted: a pass may be asking for them too.)
    lock(&r.world).broken = vec!["getPlaylist"];
    assert_eq!(e.kids.refresh().await, Ok(false));
    lock(&r.world).broken = vec![];

    r.songs("ok", "abd");
    lock(&r.world).short = true;
    assert!(e.kids.refresh().await.is_err());
    assert_eq!(plays(&e), "abc", "not half a list");
    lock(&r.world).short = false;
    lock(&r.world).broken = vec!["getPlaylists"];
    assert!(e.kids.refresh().await.is_err());
    lock(&r.world).broken = vec!["getPlaylist"];
    assert!(e.kids.refresh().await.is_err());
    assert_eq!(plays(&e), "abc");
    lock(&r.world).broken = vec![];
    assert_eq!(e.kids.refresh().await, Ok(true));
    assert_eq!(plays(&e), "abd");

    // One that's renamed, or private, is empty. The others go on.
    lock(&r.world).lists.get_mut("titles").expect("there").name = "Seidr: kids safe titles".into();
    e.kids.refresh().await.expect("fetched");
    let entry = |p: Playlist| p.entry.iter().map(|s| s.id.clone()).collect::<String>();
    assert_eq!(entry(e.library.playlist("p").await.expect("there").into_inner()), "abv");
    lock(&r.world).lists.get_mut("ok").expect("there").public = false;
    assert!(!e.kids.nothing_approved());
    e.kids.refresh().await.expect("fetched");
    assert_eq!(plays(&e), "");
    assert!(e.kids.nothing_approved());
}

// ACC-100, ACC-104: a restart with no server goes by what was last seen, and by nothing if that's damaged.
#[tokio::test]
async fn offline_the_last_rules_stand() {
    let r = Rig::new().await;
    let e = kit(&r).await;
    assert!(e.queue.start(&from_server("ab"), None, &Context::default(), Some(false)));
    e.queue.pause();
    quit(e).await;
    let all = |r: &Rig| r.server.answer(|_| Answer::status(503));
    all(&r);
    let e = r.start();
    until("back", || e.accounts.watch().borrow().in_use == Some(id("kit"))).await;
    until("the queue", || !e.queue.shown().queue.is_empty()).await;
    assert_eq!((plays(&e).as_str(), queued(&e).as_str()), ("abc", "ab"));
    quit(e).await;

    // An unapproved song written into the queue's file never comes back into it.
    let queue = r.dir.path().join("data/queues");
    for f in std::fs::read_dir(&queue).expect("there").flatten() {
        let text = std::fs::read_to_string(f.path()).expect("reads");
        std::fs::write(f.path(), text.replace(r#""b""#, r#""x""#)).expect("written");
    }
    let e = r.start();
    until("the queue", || !e.queue.shown().queue.is_empty()).await;
    assert_eq!(queued(&e), "a");
    quit(e).await;

    for f in std::fs::read_dir(r.dir.path().join("data/kids")).expect("there").flatten() {
        std::fs::write(f.path(), "{\"approved\":[{\"id\":").expect("written");
    }
    let e = r.start();
    until("back", || e.accounts.watch().borrow().in_use == Some(id("kit"))).await;
    until("the queue", || !e.queue.shown().queue.hidden().is_empty()).await;
    assert_eq!((plays(&e).as_str(), queued(&e).as_str()), ("", ""));
}

// ACC-106, ACC-119
#[tokio::test]
async fn what_isnt_approved_any_more_leaves_the_queue_and_comes_back() {
    let r = Rig::new().await;
    let e = kit(&r).await;
    let mixed = from_server("axbtc");
    assert!(e.queue.start(&mixed, Some(1), &Context::default(), Some(false)), "it starts elsewhere");
    assert_eq!(queued(&e), "abc");
    assert!(!e.queue.start(&from_server("xt"), None, &Context::default(), None), "nothing to play");
    assert_eq!((e.queue.add(&from_server("x")), queued(&e).as_str()), (0, "abc"));
    e.queue.pause();
    let first = e.queue.current_song().expect("one's on");
    r.songs("ok", &"abc".replace(&first, ""));
    // The minute that passes while it's looked at.
    e.live.look(true);
    until("it's gone", || !queued(&e).contains(&first)).await;
    assert_ne!(e.queue.current_song(), Some(first));
    r.songs("ok", "abc");
    until("it's back", || queued(&e) == "abc").await;
}

/// Whoever sends has the say: the device that plays it never looks.
// ACC-109, PLY-061, CON-046, CON-047
#[tokio::test(flavor = "multi_thread")]
async fn a_kids_music_elsewhere_is_only_whats_approved() {
    let (r, there) = (Rig::new().await, Rig::new().await);
    let (e, b) = (kit(&r).await, there.start());
    until("it's welcome", || b.connect.welcomes_as().borrow().is_some()).await;
    let peer = || e.connect.devices().borrow().first().cloned();
    until("found", || {
        e.connect.meet(&b.connect);
        peer().is_some()
    })
    .await;
    assert!(e.queue.start(&from_server("axbtc"), Some(0), &Context::default(), Some(false)));
    assert_eq!(e.connect.play_on(peer()).await, crate::connect::Moved::Done);
    until("there", || queued(&b) == "abc").await;
    e.queue.add(&from_server("xt"));
    r.songs("ok", "ac");
    e.live.look(true);
    until("b's gone there too", || queued(&b) == "ac" && queued(&e) == "ac").await;
    r.songs("ok", "abc");
    until("and back in its place", || queued(&b) == "abc" && queued(&e) == "abc").await;
    // Put in there by somebody else, it's taken out from here.
    b.queue.insert(9, vec![seidr_core::connect::QueueEntry::new("x|9", "x", "x")]);
    assert_eq!(queued(&b), "abcx");
    until("found and taken out", || queued(&b) == "abc" && queued(&e) == "abc" && !e.queue.player().is_behind()).await;
    let visit = b.in_use().borrow().visitor.clone().expect("kit");
    assert_eq!(visit.login.kid_of.as_deref(), Some("ann"));
    assert_eq!(e.connect.play_on(None).await, crate::connect::Moved::Done);
    assert_eq!(queued(&e), "abc");
}

// ACC-108
#[tokio::test]
async fn only_approved_songs_are_kept_on_disk() {
    let r = Rig::new().await;
    let e = kit(&r).await;
    let source = Source::new(SourceType::Playlist, "p", "Mix");
    let files = || {
        let all = std::fs::read_dir(r.dir.path().join("data/music")).into_iter().flatten().flatten();
        let mut all: Vec<_> = all.map(|f| f.file_name().to_string_lossy().into_owned()).collect();
        all.retain(|f| f.ends_with(".flac"));
        all.sort();
        all
    };
    assert!(e.downloads.switch(&source, true));
    until("two of five", || files() == ["a.flac", "b.flac"]).await;
    // Out of three listings, not one that says so.
    lock(&r.world).broken = vec!["getPlaylists"];
    r.songs("ok", "ac");
    e.downloads.sync_now();
    until("a pass that failed", || e.downloads.syncing().borrow().failed > 0).await;
    assert_eq!(files(), ["a.flac", "b.flac"]);
    lock(&r.world).broken = vec![];
    e.downloads.sync_now();
    until("b's gone", || files() == ["a.flac"]).await;
    // The playlist hasn't changed, only what's approved of it.
    r.songs("ok", "abc");
    e.downloads.sync_now();
    until("b's back", || files() == ["a.flac", "b.flac"]).await;
    // Playing goes by the rules before any file is looked for.
    r.songs("ok", "c");
    e.kids.refresh().await.expect("fetched");
    assert!(!e.kids.may_play("a"));
}

// ACC-101: with somebody else's rules still here, or on the way.
#[tokio::test]
async fn nobody_goes_by_another_ones_rules() {
    let r = Rig::new().await;
    let e = kit(&r).await;
    e.accounts.sign_in(Login::new(r.server.url(), "bob", "right"), false).await.expect("in");
    e.kids.add("lou", false, has()).await.expect("added");
    assert_eq!(plays(&e).len(), 26);
    // Bob's kid goes by Bob's lists, and by none until they've come.
    lock(&r.world).broken = vec!["getPlaylists"];
    choose(&e, "lou").await;
    assert_eq!(plays(&e), "");
    assert_eq!(e.library.cover("mf-a_1", 100).await, Err(Error::Hidden));
    lock(&r.world).broken = vec![];
    e.kids.refresh().await.expect("fetched");
    assert_eq!(plays(&e), "xyz");
    // As last seen, with nobody to ask. Till that's read, nothing plays.
    lock(&r.world).broken = vec!["getPlaylists"];
    choose(&e, "kit").await;
    until("kit's", || plays(&e) == "abc").await;
}

// WRP-012, WRP-106, WRP-108, VIS-085: a story, a card and the visualiser name what these rules let them.
#[tokio::test]
async fn a_childs_rules_hold_for_what_shows_and_a_grown_ups_lists_dont() {
    let r = Rig::new().await;
    let e = kit(&r).await;
    let rules = e.kids.current().expect("kit's");
    assert!(rules.playable("a") && !rules.playable("x") && !rules.shows_title("x"));
    choose(&e, "ann").await;
    e.kids.keep_own().await.expect("fetched");
    assert!(e.kids.for_their_kids().is_some_and(|own| !own.shows_title("x")));
    assert!(e.kids.current().is_none(), "ann sees everything, clean mode or not");
    assert!(e.kids.clean_on(false).await && e.kids.current().is_none());
}

// ACC-127, ACC-130 to ACC-132, SET-065
#[tokio::test]
async fn clean_mode_hides_and_gives_back() {
    let r = Rig::new().await;
    let e = r.ann().await;
    assert!(e.queue.start(&from_server("xaybz"), None, &Context::default(), Some(false)));
    e.queue.pause();
    lock(&r.world).broken = vec!["getPlaylists"];
    assert!(!e.kids.clean_on(false).await, "nothing to go by");
    assert_eq!((queued(&e).as_str(), *e.kids.clean().borrow()), ("xaybz", Clean::default()));
    lock(&r.world).broken = vec![];
    assert!(e.kids.clean_on(false).await);
    assert_eq!((queued(&e).as_str(), *e.kids.clean().borrow()), ("ab", Clean { on: true, approved: 3 }));
    // What's started meanwhile is whole too, underneath.
    assert!(e.queue.start(&from_server("cxa"), None, &Context::default(), Some(false)));
    e.queue.pause();
    assert_eq!((queued(&e).as_str(), e.queue.add(&from_server("y"))), ("ca", 1));
    assert_eq!(e.library.search("song").await.expect("found").song.len(), 2, "browsing carries on");
    r.songs("ok", "ax");
    e.kids.refresh().await.expect("fetched");
    assert_eq!(queued(&e), "xa");

    e.kids.add("kit", false, has()).await.expect("added");
    e.accounts.sign_in(Login::new(r.server.url(), "bob", "right"), false).await.expect("in");
    assert!(!e.kids.clean().borrow().on);
    assert_eq!(plays(&e).len(), 26);
    quit(e).await;
    let e = r.start();
    until("bob", || e.accounts.watch().borrow().in_use == Some(id("bob"))).await;
    choose(&e, "ann").await;
    until("still on", || queued(&e) == "xa").await;
    assert!(e.kids.clean().borrow().on && !e.kids.is_clean_for_kids());
    // A refresh under way may be the one that puts them back, so not always before this returns.
    e.kids.clean_off();
    until("all back", || queued(&e) == "cxya").await;
    assert!(e.kids.clean_on(true).await && e.kids.is_clean_for_kids());
    choose(&e, "kit").await;
    assert!(!e.kids.clean_on(false).await, "never a kid's");
    assert_eq!(e.kids.for_their_kids().map(|_| ()), None);
}

// ACC-088, ACC-089, ACC-094, ACC-134, ACC-171
#[tokio::test]
async fn a_kid_is_added_once_checked() {
    let r = Rig::new().await;
    {
        let mut w = lock(&r.world);
        w.lists.retain(|id, _| id == "p" || id == "decoy");
        w.list("mine", APPROVED, "ann", "a");
        w.lists.get_mut("mine").expect("there").public = false;
        w.users.insert("root".into(), true);
    }
    let e = r.ann().await;
    let all = || e.accounts.watch().borrow().accounts.len();
    assert!(matches!(e.kids.add(" ANN ", false, has()).await, Err(NotAdded::Yourself)));
    assert!(matches!(e.kids.add("root", false, has()).await, Err(NotAdded::Admin(_))));
    let wrong = How::Has(Secret::new("wrong"));
    assert!(matches!(e.kids.add("kit", false, wrong).await, Err(NotAdded::Refused { made: None, .. })));
    lock(&r.world).broken = vec!["getUser"];
    assert!(matches!(e.kids.add("kit", false, has()).await, Err(NotAdded::Unchecked { .. })));
    lock(&r.world).broken = vec![];
    assert_eq!((all(), lock(&r.world).made), (1, 0), "nothing's kept, or made");

    let added = e.kids.add("kit", false, has()).await.expect("added");
    assert!(added.lists.is_ok() && added.unlocked);
    let of = |name: &str| {
        lock(&r.world)
            .lists
            .values()
            .filter(|l| l.name == name && l.owner == "ann")
            .map(|l| l.public)
            .collect::<Vec<_>>()
    };
    assert_eq!([of(APPROVED), of(SAFE_TITLES), of(SAFE_ART)], [[true], [true], [true]]);
    e.kids.add("guest", true, has()).await.expect("added");
    assert_eq!((all(), lock(&r.world).made), (3, 2), "no more lists");
    // Kept ready, clean mode or not.
    until("ann's own", || {
        e.downloads.sync_now();
        e.kids.for_their_kids().is_some_and(|o| o.playable("a"))
    })
    .await;

    // Bob's a grown-up here, till ann says he's a kid of hers.
    e.accounts.sign_in(Login::new(r.server.url(), "Bob", "right"), false).await.expect("in");
    assert!(e.queue.start(&from_server("xa"), None, &Context::default(), Some(false)));
    e.queue.pause();
    choose(&e, "ann").await;
    e.kids.add("bob", false, has()).await.expect("added");
    let now = e.accounts.watch().borrow().clone();
    assert_eq!(
        now.accounts.iter().map(|a| a.id.id()).collect::<Vec<_>>(),
        ["main|ann", "main|kit", "main|guest", "main|bob"]
    );
    assert!(now.account(&id("bob")).expect("there").last_used > 0);
    choose(&e, "bob").await;
    until("his queue", || queued(&e) == "a").await;
    // Typing the password again doesn't get round it.
    e.accounts.sign_in(Login::new(r.server.url(), "bob", "right"), false).await.expect("in");
    assert_eq!(plays(&e), "a");
    e.accounts.sign_out(&id("kit")).await;
    assert!(e.accounts.watch().borrow().account(&id("kit")).is_none());
    let kits = |f: std::fs::DirEntry| f.file_name().to_string_lossy().starts_with(&id("kit").key());
    assert!(!std::fs::read_dir(r.dir.path().join("data/kids")).expect("there").flatten().any(kits));
}

// ACC-090, ACC-091
#[tokio::test]
async fn an_admin_has_one_made() {
    let r = Rig::new().await;
    lock(&r.world).users.extend([("ann".into(), true), ("root".into(), true)]);
    let e = r.ann().await;
    assert_eq!(e.kids.is_admin().await, Some(true));
    let make = |take_over| How::Make { take_over };
    e.kids.add("test-kid", false, make(false)).await.expect("made");
    let password = |name: &str| lock(&r.world).passwords.get(name).cloned();
    assert_eq!(password("test-kid").map(|p| p.len()), Some(32));
    assert!(matches!(e.kids.add("Kit", false, make(false)).await, Err(NotAdded::Exists)));
    assert_eq!(password("kit"), None, "as it was");
    assert!(matches!(e.kids.add("root", false, make(true)).await, Err(NotAdded::Admin(_))));
    assert_eq!(password("root"), None);
    // The check fails after it's done: the password isn't lost.
    lock(&r.world).broken = vec!["ping"];
    let Err(NotAdded::Refused { made: Some(made), .. }) = e.kids.add("Kit", false, make(true)).await else {
        panic!("it can't be checked")
    };
    lock(&r.world).broken = vec![];
    e.kids.add("Kit", false, How::Has(made)).await.expect("added");
    choose(&e, "kit").await;
    until("kit's lists", || e.kids.may_play("a")).await;
}
