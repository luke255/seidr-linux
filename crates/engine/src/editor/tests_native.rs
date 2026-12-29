//! Smart playlists' rules and folders, against a Navidrome that can go away after any request.

use std::collections::BTreeMap;
use std::time::Instant;

use seidr_core::folders::{MARK, PLAIN, rules_of};
use seidr_core::names::SETTINGS;
use seidr_core::server::Login;
use seidr_core::server::model::Playlist;
use seidr_core::smart::Object;
use seidr_core::sync::SyncStore;
use serde_json::json;

use super::*;
use crate::Engine;
use crate::bus::LOVED;
use crate::engine::{Dirs, Setup};
use crate::http::Limits;
use crate::server::tests::quick;
use crate::sync_store::Account;
use crate::testing::{Answer, Asked, FakeKeys, Server, until};

#[derive(Clone, Default, Debug, PartialEq)]
struct List {
    name: String,
    comment: String,
    songs: String,
    public: bool,
    rules: Option<Object>,
}

struct World {
    lists: BTreeMap<String, List>,
    made: usize,
    /// How many more requests it answers.
    left: usize,
    /// It takes rules and keeps none.
    drops_rules: bool,
    /// It has Navidrome's own API.
    native: bool,
    /// Folders have the songs of what's in them.
    works_out: bool,
    /// And how old that may be, unless their rules have changed since.
    lag: Duration,
    worked: BTreeMap<String, (Instant, Option<Object>)>,
    /// All the music it has, and which of that's loved.
    music: BTreeSet<char>,
    loved: BTreeSet<char>,
    /// After this many more it does what it's asked, and hangs up.
    mute: Option<usize>,
    /// Once this has been read, another device takes its first song out: before whatever's asked next, or after if that writes it.
    meanwhile: Option<String>,
    read: bool,
    /// This playlist's songs take so long to come.
    slow: Option<(String, Duration)>,
    /// What's being worked out for somebody who'd asked for this, till then. New rules meanwhile are given the old ones'
    /// songs, and it's a while till it looks again: Navidrome 0.66 does that.
    at_it: Option<(String, Instant)>,
    /// All of it takes up to so long.
    slack: u64,
    /// By source: what requests took out of it, and none has put back.
    took: BTreeMap<String, BTreeSet<char>>,
}

impl World {
    fn native(&mut self, a: &Asked) -> Answer {
        let body: Object = serde_json::from_slice(&a.body).unwrap_or_default();
        let show = |id: &str, l: &List| {
            json!({"id": id, "name": l.name, "comment": l.comment, "ownerName": "luke", "public": l.public,
                "rules": l.rules, "uploadedImage": ""})
        };
        let id = a.path.strip_prefix("/api/playlist").unwrap_or_default().trim_start_matches('/').to_owned();
        let put = |l: &mut List, keep: bool| {
            let text = |k: &str| body.get(k).and_then(|v| v.as_str()).map(str::to_owned);
            l.name = text("name").unwrap_or_else(|| l.name.clone());
            l.comment = text("comment").unwrap_or_else(|| l.comment.clone());
            l.public = body.get("public").and_then(serde_json::Value::as_bool).unwrap_or(l.public);
            if let Some(rules) = body.get("rules").and_then(|r| r.as_object()).filter(|_| keep) {
                l.rules = Some(rules.clone());
            }
        };
        let empty = body.get("rules").is_some_and(|r| r["any"] == json!([]) || r["all"] == json!([]));
        if empty {
            return Answer::status(422);
        }
        match a.method.as_str() {
            "GET" if id.is_empty() => {
                Answer::json(json!(self.lists.iter().map(|(id, l)| show(id, l)).collect::<Vec<_>>()).to_string())
            }
            "POST" => {
                self.made += 1;
                let id = format!("new{}", self.made);
                let mut l = List::default();
                put(&mut l, !self.drops_rules);
                self.lists.insert(id.clone(), l);
                Answer::json(json!({"id": id}).to_string())
            }
            "DELETE" => self.lists.remove(&id).map_or_else(|| Answer::status(404), |_| Answer::json("{}")),
            method => match self.lists.get_mut(&id) {
                None => Answer::status(404),
                Some(l) => {
                    if method == "PUT" {
                        put(l, !self.drops_rules);
                    }
                    Answer::json(show(&id, l).to_string())
                }
            },
        }
    }

    fn answer(&mut self, a: &Asked) -> Answer {
        // Settings sync's own (what's been played), which has tests of its own.
        if self.left > 0 && a.field("name").as_deref() == Some(SETTINGS) {
            return Answer::refused(0, "No");
        }
        if self.left == 0 {
            return Answer::hang_up();
        }
        self.left -= 1;
        let quiet = self.mute == Some(0);
        self.mute = self.mute.map(|n| n.saturating_sub(1)).filter(|_| !quiet);
        let other = if self.read { self.meanwhile.take() } else { None };
        // A write that comes straight after the read is there first.
        let late = other.as_ref().is_some_and(|id| is_write(a, id));
        let theirs = |w: &mut World| {
            if let Some(l) = other.as_ref().and_then(|id| w.lists.get_mut(id)) {
                l.songs.remove(0);
            }
        };
        if !late {
            theirs(self);
        }
        self.read = self.meanwhile.as_ref().is_some_and(|id| is_read(a, id));
        let before = self.all_now();
        let old = self.at_it.take_if(|(id, till)| a.method == "PUT" && is_write(a, id) && Instant::now() < *till);
        let mut answer = self.does(a);
        if let Some((id, till)) = old {
            let rules = self.lists[&id].rules.clone();
            self.worked.insert(id, (till, rules));
        }
        if late {
            theirs(self);
        }
        if let Some((_, wait)) = self.slow.as_ref().filter(|(id, _)| a.what() == "getPlaylist" && is_read(a, id)) {
            answer = answer.after(*wait);
            self.at_it = a.field("id").map(|id| (id, Instant::now() + *wait));
        } else if self.slack > 0 && (a.path.starts_with("/api/") || a.what() == "getPlaylist") {
            // Some sooner than others.
            self.made += 1;
            let wait = u64::try_from(self.made * 7).unwrap_or_default() % self.slack;
            answer = answer.after(Duration::from_millis(wait));
        }
        let now = self.all_now();
        for (source, had) in before {
            let took = self.took.entry(source.clone()).or_default();
            let has = now.get(&source).cloned().unwrap_or_default();
            took.extend(had);
            took.retain(|s| !has.contains(s));
        }
        if quiet { Answer::hang_up() } else { answer }
    }

    fn does(&mut self, a: &Asked) -> Answer {
        if a.path.starts_with("/auth/login") {
            return if self.native { Answer::json(r#"{"token":"t"}"#) } else { Answer::status(404) };
        }
        if a.path.starts_with("/api/playlist") {
            return self.native(a);
        }
        let show = |id: &str, l: &List| {
            let songs: Vec<_> = l.songs.chars().map(song).collect();
            json!({"id": id, "name": l.name, "comment": l.comment, "owner": "luke", "public": l.public,
                "readonly": l.rules.is_some(), "songCount": songs.len(), "entry": songs,
                "changed": seidr_core::server::md5(&format!("{l:?}"))})
        };
        let all = |name: &str| a.form().into_iter().filter(|(n, _)| n == name).map(|(_, v)| v).collect::<Vec<_>>();
        let there = |songs: Vec<String>| songs.iter().filter_map(|s| s.chars().next()).collect::<Vec<char>>();
        let id = a.field("playlistId").or_else(|| a.field("id")).unwrap_or_default();
        match a.what() {
            "download" => Answer::new(200, "audio/flac", id.repeat(20)).header("etag", "\"1\""),
            "getStarred2" => {
                let loved: Vec<_> = self.loved.iter().map(|s| song(*s)).collect();
                Answer::ok(&format!(r#""starred2":{}"#, json!({ "song": loved })))
            }
            "star" => {
                self.loved.extend(there(all("id")).iter().filter(|s| self.music.contains(s)));
                Answer::ok("")
            }
            "unstar" => {
                there(all("id")).iter().for_each(|s| _ = self.loved.remove(s));
                Answer::ok("")
            }
            "getUser" => Answer::ok(r#""user":{"username":"luke"}"#),
            "getPlaylists" => {
                let all: Vec<_> = self.lists.iter().map(|(id, l)| show(id, l)).collect();
                Answer::ok(&format!(r#""playlists":{}"#, json!({ "playlist": all })))
            }
            "getPlaylist" if self.works_out && self.lists.get(&id).is_some_and(|l| l.rules.is_some()) => {
                self.work_out(&id);
                Answer::ok(&format!(r#""playlist":{}"#, show(&id, &self.lists[&id])))
            }
            "getPlaylist" => match self.lists.get(&id) {
                Some(l) => Answer::ok(&format!(r#""playlist":{}"#, show(&id, l))),
                None => Answer::refused(70, "not found"),
            },
            "deletePlaylist" => {
                self.lists.remove(&id).map_or_else(|| Answer::refused(70, "not found"), |_| Answer::ok(""))
            }
            "createPlaylist" => {
                self.made += 1;
                let id = format!("new{}", self.made);
                let songs = there(all("songId")).into_iter().filter(|s| self.music.contains(s)).collect();
                let l = List { name: a.field("name").unwrap_or_default(), songs, ..List::default() };
                self.lists.insert(id.clone(), l);
                Answer::ok(&format!(r#""playlist":{}"#, json!({ "id": id })))
            }
            "updatePlaylist" => {
                let Some(l) = self.lists.get_mut(&id) else { return Answer::refused(70, "not found") };
                l.name = a.field("name").unwrap_or_else(|| l.name.clone());
                l.comment = a.field("comment").unwrap_or_else(|| l.comment.clone());
                l.public = a.field("public").map_or(l.public, |p| p == "true");
                let out = all("songIndexToRemove");
                let kept = l.songs.chars().enumerate().filter(|(at, _)| !out.contains(&at.to_string())).map(|(_, s)| s);
                l.songs =
                    kept.chain(there(all("songIdToAdd")).into_iter().filter(|s| self.music.contains(s))).collect();
                Answer::ok("")
            }
            _ => Answer::ok(""),
        }
    }
}

struct Rig {
    dir: tempfile::TempDir,
    server: Server,
    world: Arc<Mutex<World>>,
}

fn ids(all: &[&str]) -> Vec<String> {
    all.iter().map(|s| (*s).to_owned()).collect()
}

fn object(text: &str) -> Object {
    serde_json::from_str(text).expect("an object")
}

/// Decades (combined) holds 90s and Pop; 90s (plain) holds Alt. Gym's by itself.
fn lists() -> BTreeMap<String, List> {
    let list = |name: &str, comment: &str, inside: &[&str]| List {
        name: name.into(),
        comment: comment.into(),
        songs: "a".into(),
        public: false,
        rules: (!inside.is_empty()).then(|| rules_of(&ids(inside))),
    };
    [
        ("d", list("Decades", MARK, &["90", "pop"])),
        ("90", list("Decades - 90s", PLAIN, &["alt"])),
        ("alt", list("Decades - 90s - Alt", "", &[])),
        ("pop", list("Decades - Pop", "", &[])),
        ("gym", list("Gym", "", &[])),
    ]
    .map(|(id, l)| (id.to_owned(), l))
    .into()
}

impl Rig {
    async fn new(lists: BTreeMap<String, List>) -> Rig {
        let world = World {
            lists,
            made: 0,
            left: usize::MAX,
            drops_rules: false,
            native: true,
            works_out: false,
            lag: Duration::ZERO,
            worked: BTreeMap::new(),
            music: ('a'..='z').collect(),
            loved: BTreeSet::new(),
            mute: None,
            meanwhile: None,
            read: false,
            slow: None,
            at_it: None,
            slack: 0,
            took: BTreeMap::new(),
        };
        let world = Arc::new(Mutex::new(world));
        let w = world.clone();
        let server = Server::start(move |a| lock(&w).answer(a)).await;
        Rig { dir: tempfile::tempdir().expect("folder"), server, world }
    }

    async fn signed_in(&self) -> Engine {
        let dirs = Dirs { data: self.dir.path().join("data"), cache: self.dir.path().join("cache") };
        let setup = Setup {
            limits: Limits { truth: Duration::from_secs(20), ..quick() },
            pace: Pace(50),
            ..Setup::new(dirs, "test", FakeKeys::open())
        };
        let e = Engine::start(setup).expect("starts");
        e.accounts.sign_in(Login::new(self.server.url(), "luke", "right"), false).await.expect("in");
        until("listed", || e.library.playlists().borrow().is_some() && e.library.pictures().borrow().native).await;
        e
    }

    fn world(&self) -> std::sync::MutexGuard<'_, World> {
        lock(&self.world)
    }

    fn list(&self, id: &str) -> List {
        self.world().lists[id].clone()
    }

    fn inside(&self, folder: &str) -> Vec<String> {
        let p = native(&self.list(folder));
        seidr_core::folders::children(&p).expect("a folder")
    }

    /// Every name, sorted by id.
    fn names(&self) -> String {
        let all = self.world();
        // This device may have written its own by now.
        let hers = all.lists.iter().filter(|(_, l)| !l.name.starts_with("Seidr: "));
        hers.map(|(id, l)| format!("{id}={}", l.name)).collect::<Vec<_>>().join(", ")
    }

    async fn back(&self, e: &Engine) {
        self.world().left = usize::MAX;
        e.set_network(true, false);
        until("in reach", || e.status.online()).await;
        e.downloads.sync_now();
        let id = e.in_use().borrow().account.as_ref().and_then(|w| w.id().cloned()).expect("signed in");
        until("sent", || e.downloads.unsent(&id) == 0).await;
    }
}

fn native(l: &List) -> seidr_core::server::native::Playlist {
    seidr_core::server::native::Playlist {
        comment: Some(l.comment.clone()),
        rules: l.rules.clone(),
        ..seidr_core::server::native::Playlist::default()
    }
}

fn who(e: &Engine) -> Who {
    e.in_use().borrow().account.clone().expect("signed in")
}

fn shown(e: &Engine) -> Vec<Playlist> {
    e.library.playlists().borrow().as_ref().map(|l| l.to_vec()).unwrap_or_default()
}

// SMT-129, SMT-131, SMT-139 to 141
#[tokio::test]
async fn moving_renaming_sharing_and_deleting() {
    let rig = Rig::new(lists()).await;
    let e = rig.signed_in().await;
    until("folders", || !e.library.folders().borrow().is_empty()).await;
    assert_eq!(shown(&e).iter().find(|p| p.id == "alt").map(|p| p.name.clone()).as_deref(), Some("Alt"));

    // The last out of 90s takes it along, and Decades keeps Pop.
    assert_eq!(e.editor.move_to(ids(&["alt"]), None).await, Outcome::Applied);
    assert_eq!(rig.names(), "alt=Alt, d=Decades, gym=Gym, pop=Decades - Pop");
    assert_eq!(rig.inside("d"), ["pop"]);
    until("noticed", || e.history.deleted(&who(&e)).iter().any(|v| v.name == "Decades - 90s")).await;

    rig.world().lists.get_mut("d").expect("there").public = true;
    assert_eq!(e.editor.move_to(ids(&["alt", "gym"]), Some("d".into())).await, Outcome::Applied);
    assert_eq!(rig.names(), "alt=Decades - Alt, d=Decades, gym=Decades - Gym, pop=Decades - Pop");
    assert!(rig.list("alt").public && rig.list("gym").public && !rig.list("pop").public);
    assert_eq!(e.editor.share("d", false).await, Outcome::Applied);
    assert!(!rig.list("alt").public && !rig.list("d").public);

    let new = e.editor.create_folder(" 90s ", ids(&["alt"]), true, Some("d".into())).await.expect("made");
    assert_eq!(rig.list("alt").name, "Decades - 90s - Alt");
    assert_eq!((rig.inside("d"), rig.inside(&new)), (ids(&["pop", "gym", &new]), ids(&["alt"])));
    assert_eq!(e.editor.combine(&new, false).await, Outcome::Applied);
    assert_eq!(rig.list(&new).comment, PLAIN);
    assert_eq!(e.editor.rename("d", " Eras ").await, Outcome::Applied);
    assert_eq!(rig.list("alt").name, "Eras - 90s - Alt");
    assert_eq!(e.editor.rename("alt", "Noise").await, Outcome::Applied);
    assert_eq!(rig.list("alt").name, "Eras - 90s - Noise");
    // Not into itself.
    assert!(matches!(e.editor.move_to(ids(&["d"]), Some(new.clone())).await, Outcome::Failed(_)));

    assert_eq!(e.editor.delete_folder(&new).await, Outcome::Applied);
    assert_eq!((rig.inside("d"), rig.list("alt").name.as_str()), (ids(&["pop", "gym", "alt"]), "Eras - Noise"));
    assert_eq!(e.editor.delete_folder("d").await, Outcome::Applied);
    assert_eq!(rig.names(), "alt=Noise, gym=Gym, pop=Pop");
}

// SMT-141
#[tokio::test]
async fn a_deleted_playlist_takes_its_empty_folders_and_undo_brings_them_back() {
    let mut start = lists();
    start.get_mut("d").expect("there").rules = Some(rules_of(&ids(&["90"])));
    start.get_mut("d").expect("there").public = true;
    let rig = Rig::new(start).await;
    let e = rig.signed_in().await;
    until("folders", || !e.library.folders().borrow().is_empty()).await;
    let gone = e.editor.delete("alt").await.expect("deleted").expect("was there");
    assert_eq!((gone.name.as_str(), rig.names().as_str()), ("Alt", "gym=Gym, pop=Decades - Pop"));
    let id = e.editor.undelete(gone).await.expect("made again");
    let tree = {
        let shown: Vec<_> = rig.world().lists.iter().map(|(id, l)| (id.clone(), l.clone())).collect();
        shown.into_iter().map(|(_, l)| (l.name, l.comment, l.public)).collect::<BTreeSet<_>>()
    };
    let one = |name: &str, comment: &str, public| (name.to_owned(), comment.to_owned(), public);
    assert_eq!(
        tree,
        [
            one("Decades", MARK, true),
            one("Decades - 90s", PLAIN, true),
            one("Decades - 90s - Alt", "", true),
            one("Decades - Pop", "", false),
            one("Gym", "", false)
        ]
        .into()
    );
    until("back in it", || e.library.folders().borrow().path(&id).as_deref() == Some("Decades › 90s")).await;

    // Another device added to the folder meanwhile, so it stays.
    let holder = e.library.folders().borrow().parent(&id).map(str::to_owned).expect("in one");
    rig.world().lists.get_mut(&holder).expect("there").rules = Some(rules_of(&[id.clone(), "gym".into()]));
    e.editor.delete(&id).await.expect("deleted");
    assert_eq!(rig.inside(&holder), ["gym"]);
}

// SMT-142
#[tokio::test]
async fn a_move_cut_short_anywhere_loses_nothing() {
    for n in 0..60 {
        // From one folder into another, which leaves the first with nothing.
        let mut start = lists();
        start.get_mut("d").expect("there").rules = Some(rules_of(&ids(&["pop"])));
        start.get_mut("90").expect("there").name = "90s".into();
        start.get_mut("alt").expect("there").name = "90s - Alt".into();
        let rig = Rig::new(start).await;
        let e = rig.signed_in().await;
        until("folders", || !e.library.folders().borrow().is_empty()).await;
        rig.world().left = n;
        let outcome = e.editor.move_to(ids(&["alt"]), Some("d".into())).await;
        let all = rig.world().lists.clone();
        assert!(["alt", "pop", "gym"].iter().all(|id| all.contains_key(*id)), "after {n}");
        let holds = |f: &str| all.contains_key(f) && rig.inside(f).contains(&"alt".to_owned());
        assert!(holds("d") || holds("90"), "after {n}: in neither");
        assert!(all.iter().filter(|(id, _)| ["d", "90"].contains(&id.as_str())).all(|(_, l)| l.rules.is_some()));
        // Done again, it comes right.
        rig.back(&e).await;
        assert_eq!(e.editor.move_to(ids(&["alt"]), Some("d".into())).await, Outcome::Applied, "after {n}");
        assert_eq!(rig.inside("d"), ["pop", "alt"], "after {n}");
        assert_eq!(rig.list("alt").name, "Decades - Alt", "after {n}");
        if outcome == Outcome::Applied {
            // Only the name may still have been to come.
            assert!(n >= 5, "it took {n} requests");
            assert!(!rig.world().lists.contains_key("90"));
            return;
        }
    }
    panic!("it never finished");
}

// SMT-129: a plain rename in a folder waits for the server like any other.
#[tokio::test]
async fn a_rename_in_a_folder_waits_offline() {
    let rig = Rig::new(lists()).await;
    let e = rig.signed_in().await;
    until("folders", || !e.library.folders().borrow().is_empty()).await;
    rig.world().left = 0;
    e.set_network(true, false);
    until("out of reach", || !e.status.online()).await;
    assert_eq!(e.editor.rename("alt", "Noise").await, Outcome::Queued);
    assert!(matches!(e.editor.rename("d", "Eras").await, Outcome::Failed(why) if why.out_of_reach()));
    rig.back(&e).await;
    assert_eq!((rig.list("alt").name.as_str(), rig.list("d").name.as_str()), ("Decades - 90s - Noise", "Decades"));
}

// SMT-143
#[tokio::test]
async fn a_folder_is_looked_at_again_after_a_change_inside() {
    let rig = Rig::new(lists()).await;
    let e = rig.signed_in().await;
    until("folders", || !e.library.folders().borrow().is_empty()).await;
    let mut edits = e.bus.edits();
    e.bus.edited("alt");
    let mut heard = BTreeSet::new();
    while heard.len() < 3 {
        if let Some(crate::bus::Edited::One(id)) = edits.next().await {
            heard.insert(id);
        }
    }
    assert_eq!(heard, ["90", "alt", "d"].map(String::from).into());
}

// SMT-130, SMT-001
#[tokio::test]
async fn folders_are_known_offline_and_stay_when_the_server_wont_say() {
    let rig = Rig::new(lists()).await;
    let e = rig.signed_in().await;
    until("folders", || !e.library.folders().borrow().is_empty()).await;
    let kept = crate::library::Pictures::kept(Some(&who(&e)), &e.prefs);
    assert!(kept.native && kept == *e.library.pictures().borrow());
}

fn song(id: char) -> serde_json::Value {
    let size = id.len_utf8() * 20;
    json!({"id": id, "title": id, "artist": "x", "size": size, "suffix": "flac"})
}

impl World {
    /// Works out `id`'s songs, as Navidrome does when it's fetched first after its rules changed, or a while after the last time.
    fn work_out(&mut self, id: &str) {
        let Some(l) = self.lists.get(id) else { return };
        let (rules, now) = (l.rules.clone(), Instant::now());
        let known = self.worked.get(id).is_some_and(|(at, by)| *by == rules && now - *at < self.lag);
        if rules.is_none() || known {
            return;
        }
        let inside = seidr_core::folders::children(&native(l));
        inside.iter().flatten().for_each(|i| self.work_out(i));
        let songs: BTreeSet<char> = match inside {
            Some(inside) => inside.iter().filter_map(|i| self.lists.get(i)).flat_map(|l| l.songs.chars()).collect(),
            None => self.now_in(id),
        };
        self.lists.get_mut(id).expect("there").songs = songs.into_iter().collect();
        self.worked.insert(id.into(), (now, rules));
    }

    /// What's in everything, by source.
    fn all_now(&self) -> BTreeMap<String, BTreeSet<char>> {
        let lists = self.lists.keys().map(|id| (source(id), self.now_in(id)));
        lists.chain([(LOVED.to_owned(), self.loved.clone())]).collect()
    }

    /// What's in it really, however late it is to say so.
    fn now_in(&self, id: &str) -> BTreeSet<char> {
        let Some(l) = self.lists.get(id) else { return BTreeSet::new() };
        match (seidr_core::folders::children(&native(l)), &l.rules) {
            (Some(inside), _) => inside.iter().flat_map(|i| self.now_in(i)).collect(),
            (None, Some(rules)) if *rules == object(LOVED_ONES) => self.loved.clone(),
            (None, Some(_)) => self.music.difference(&self.loved).copied().collect(),
            (None, None) => l.songs.chars().collect(),
        }
    }
}

const LOVED_ONES: &str = r#"{"all": [{"is": {"loved": true}}]}"#;

// SYN-190
#[tokio::test]
async fn what_a_change_here_takes_out_of_a_folder_is_noted_and_nothing_else() {
    let mut start = lists();
    for (id, songs) in [("alt", "ab"), ("90", "ab"), ("pop", "bc"), ("d", "abc"), ("gym", "xyz")] {
        start.get_mut(id).expect("there").songs = songs.into();
    }
    let rig = Rig::new(start).await;
    rig.world().works_out = true;
    let e = rig.signed_in().await;
    until("folders", || !e.library.folders().borrow().is_empty()).await;
    let _still = e.downloads.hold().await;
    let account = Account::new(e.db.clone(), &who(&e).id().expect("one").id(), who(&e).id().expect("one").pool());
    for id in ["d", "90"] {
        account.switch_on(&seidr_core::sync::Source::new(SourceType::Playlist, id, id)).expect("on");
    }
    let noted = |id: &str| -> BTreeSet<String> { account.by_hand(&source(id)).expect("reads").into_iter().collect() };
    let set = |s: &str| s.chars().map(String::from).collect::<BTreeSet<_>>();

    // Moving one in takes nothing out.
    assert_eq!(e.editor.move_to(ids(&["gym"]), Some("d".into())).await, Outcome::Applied);
    settled(&e).await;
    assert_eq!(noted("d"), set(""));
    // Out again: only its own, not what the server loses at the same time.
    rig.world().lists.get_mut("pop").expect("there").songs = "b".into();
    assert_eq!(e.editor.move_to(ids(&["gym"]), None).await, Outcome::Applied);
    settled(&e).await;
    assert_eq!(noted("d"), set("xyz"));
    // The folder over a folder hears of it too, as it does of a playlist that's deleted. It still has b, by Pop.
    e.editor.delete("alt").await.expect("deleted");
    settled(&e).await;
    assert_eq!(noted("d"), set("axyz"));
}

/// What's noted of `id`, as text, once it's been worked out.
async fn noted(e: &Engine, id: &str) -> String {
    settled(e).await;
    noted_now(e, id)
}

async fn settled(e: &Engine) {
    e.editor.takes.settled(&e.editor.client().expect("signed in")).await;
}

fn noted_now(e: &Engine, id: &str) -> String {
    let id = source(id);
    let account = Account::new(e.db.clone(), &who(e).id().expect("one").id(), who(e).id().expect("one").pool());
    account.by_hand(&id).expect("reads").into_iter().collect::<BTreeSet<_>>().into_iter().collect()
}

/// Decades and 90s downloaded, with these songs in what's under them.
async fn followed(alt: &str, pop: &str) -> (Rig, Engine) {
    let mut start = lists();
    start.get_mut("alt").expect("there").songs = alt.into();
    start.get_mut("pop").expect("there").songs = pop.into();
    let rig = Rig::new(start).await;
    rig.world().works_out = true;
    let e = rig.signed_in().await;
    until("folders", || !e.library.folders().borrow().is_empty()).await;
    let account = Account::new(e.db.clone(), &who(&e).id().expect("one").id(), who(&e).id().expect("one").pool());
    for id in ["d", "90", "alt"] {
        account.switch_on(&seidr_core::sync::Source::new(SourceType::Playlist, id, id)).expect("on");
    }
    (rig, e)
}

// SYN-190
#[tokio::test]
async fn a_playlist_moved_up_in_a_downloaded_folder_takes_nothing_out_of_it() {
    // Whether that empties the one it was in or not.
    for others in [&["alt"][..], &["alt", "gym"]] {
        let (rig, e) = followed("abc", "x").await;
        let _still = e.downloads.hold().await;
        rig.world().lists.get_mut("90").expect("there").rules = Some(rules_of(&ids(others)));
        assert_eq!(e.editor.move_to(ids(&["alt"]), Some("d".into())).await, Outcome::Applied);
        assert_eq!(noted(&e, "d").await, "");
    }
}

#[tokio::test]
async fn a_song_another_playlist_in_the_folder_has_isnt_taken_out_of_it() {
    let (_rig, e) = followed("abc", "bcx").await;
    let _still = e.downloads.hold().await;
    e.editor.remove("alt", "b", 1).await.1.expect("removed");
    assert_eq!(
        (noted(&e, "alt").await.as_str(), noted(&e, "90").await.as_str(), noted(&e, "d").await.as_str()),
        ("b", "b", "")
    );
    e.editor.delete("alt").await.expect("deleted");
    assert_eq!(noted(&e, "d").await, "a");
}

#[tokio::test]
async fn a_song_put_back_isnt_taken_out_any_more() {
    let (_rig, e) = followed("abc", "x").await;
    let _still = e.downloads.hold().await;
    let gone = async |song: &str| e.editor.remove("alt", song, 0).await.1.expect("removed");
    let all = async |e: &Engine| {
        settled(e).await;
        ["alt", "90", "d"].map(|id| noted_now(e, id))
    };
    let before = gone("a").await;
    assert_eq!(all(&e).await, ["a", "a", "a"]);
    assert_eq!(e.editor.undo_remove("alt", "a".into(), before).await, Outcome::Applied);
    assert_eq!(all(&e).await, ["", "", ""]);
    gone("b").await;
    assert_eq!(e.editor.add("alt", &ids(&["b"])).await, Outcome::Applied);
    assert_eq!(all(&e).await, ["", "", ""]);
    // By another playlist, and by one made again.
    gone("c").await;
    assert_eq!(e.editor.add("pop", &ids(&["c"])).await, Outcome::Applied);
    assert_eq!(all(&e).await, ["c", "c", ""]);
    let deleted = e.editor.delete("alt").await.expect("deleted").expect("was there");
    assert_eq!(noted(&e, "d").await, "ab");
    e.editor.undelete(deleted).await.expect("made again");
    assert_eq!(noted(&e, "d").await, "");
}

#[tokio::test]
async fn a_heart_puts_a_song_back_in_what_goes_by_hearts() {
    let (rig, e) = followed("abc", "x").await;
    let _still = e.downloads.hold().await;
    let account = Account::new(e.db.clone(), &who(&e).id().expect("one").id(), who(&e).id().expect("one").pool());
    account.took_out(LOVED, &ids(&["a", "b"])).expect("noted");
    account.took_out(&source("d"), &ids(&["a", "b"])).expect("noted");
    e.library.set_loved("a", true).await.expect("loved");
    let loved = || account.by_hand(LOVED).expect("reads").into_iter().collect::<Vec<_>>();
    assert_eq!((loved(), noted(&e, "d").await.as_str()), (ids(&["b"]), "b"));
    e.library.set_loved("a", false).await.expect("unloved");
    assert_eq!(account.by_hand(LOVED).expect("reads").len(), 2);
    // Not if it never got there.
    e.library.set_loved("b", true).await.expect("loved");
    rig.world().left = 0;
    e.library.set_loved("b", false).await.expect_err("away");
    assert_eq!(loved(), ids(&["a"]));
}

/// Everything that's been asked, till there's nothing more for a while.
async fn quiet(rig: &Rig, e: &Engine) -> usize {
    for _ in 0..60 {
        settled(e).await;
        let n = rig.server.asked().len();
        tokio::time::sleep(Duration::from_millis(150)).await;
        if rig.server.asked().len() == n {
            return n;
        }
    }
    panic!("it never stops asking");
}

fn is_read(a: &Asked, id: &str) -> bool {
    (a.what() == "getPlaylist" && a.field("id").as_deref() == Some(id))
        || (a.method == "GET" && a.path == format!("/api/playlist/{id}"))
}

fn is_write(a: &Asked, id: &str) -> bool {
    match a.what() {
        "deletePlaylist" => a.field("id").as_deref() == Some(id),
        "updatePlaylist" | "createPlaylist" => a.field("playlistId").as_deref() == Some(id),
        _ => a.method == "PUT" && a.path == format!("/api/playlist/{id}"),
    }
}

/// Each write of `id` since then came straight after a read of it. How many there were.
fn straight(rig: &Rig, since: usize, id: &str) -> usize {
    let mut asked = rig.server.asked().split_off(since);
    // Settings sync has lists of its own, and its own time for them. Whoever wants the listing isn't asking for songs.
    let own: Vec<String> =
        rig.world().lists.iter().filter(|(_, l)| l.name.starts_with("Seidr: ")).map(|(id, _)| id.clone()).collect();
    asked.retain(|a| {
        let makes = a.what() == "createPlaylist" && a.field("name").is_some_and(|n| n.starts_with("Seidr: "));
        !makes && a.what() != "getPlaylists" && !own.iter().any(|id| is_read(a, id) || is_write(a, id))
    });
    let told = || asked.iter().map(|a| format!("{} {} {:?}", a.method, a.path, a.field("id"))).collect::<Vec<_>>();
    let writes: Vec<usize> = (0..asked.len()).filter(|n| is_write(&asked[*n], id)).collect();
    for w in &writes {
        assert!(*w > 0 && is_read(&asked[w - 1], id), "{id}, at {w}: {:#?}", told());
    }
    writes.len()
}

/// Places in a playlist are only good till somebody else changes it.
#[tokio::test]
async fn nothing_is_asked_between_an_edits_reading_a_playlist_and_its_writing_it() {
    let (rig, e) = followed("abc", "bcx").await;
    until("one hears of all", || shown(&e).len() == 5).await;
    let mut n = quiet(&rig, &e).await;
    let mut next = async |id: &str, writes: usize| {
        assert_eq!(straight(&rig, n, id), writes, "{id}");
        n = quiet(&rig, &e).await;
    };
    e.editor.remove("alt", "b", 1).await.1.expect("removed");
    next("alt", 1).await;
    assert_eq!(e.editor.undo_add("alt", ids(&["c"])).await, Outcome::Applied);
    next("alt", 1).await;
    assert_eq!(e.editor.reorder("pop", ids(&["b", "c", "x"]), ids(&["x", "b", "c"])).await, Outcome::Applied);
    next("pop", 1).await;
    // Both the folder it goes in and the one it leaves.
    assert_eq!(e.editor.move_to(ids(&["gym"]), Some("90".into())).await, Outcome::Applied);
    next("90", 1).await;
    assert_eq!(e.editor.move_to(ids(&["gym"]), Some("d".into())).await, Outcome::Applied);
    assert_eq!(straight(&rig, 0, "d"), 1);
    next("90", 1).await;
    e.editor.delete("gym").await.expect("deleted");
    next("gym", 1).await;
    // Several made with the server away, and sent once it's back.
    rig.world().left = 0;
    e.set_network(true, false);
    until("out of reach", || !e.status.online()).await;
    for (list, song) in [("alt", "a"), ("pop", "x"), ("pop", "b")] {
        assert_eq!(e.editor.remove(list, song, 0).await.0, Outcome::Queued);
    }
    rig.back(&e).await;
    // The library asks for its own at the same time, but not for what's in playlists.
    let asked = rig.server.asked().split_off(n);
    let lists: Vec<_> = asked
        .iter()
        .filter_map(|a| {
            ["alt", "pop", "gym", "90", "d"]
                .into_iter()
                .find_map(|id| if is_write(a, id) { Some((id, true)) } else { is_read(a, id).then_some((id, false)) })
        })
        .collect();
    let writes: Vec<_> = (0..lists.len()).filter(|n| lists[*n].1).collect();
    assert_eq!(writes.len(), 3, "{lists:?}");
    assert!(writes.iter().all(|w| *w > 0 && lists[w - 1] == (lists[*w].0, false)), "{lists:?}");
    assert_eq!((rig.list("alt").songs, rig.list("pop").songs), (String::new(), "c".into()));
}

#[tokio::test]
async fn another_device_can_change_the_playlist_meanwhile_and_the_right_song_goes() {
    let (rig, e) = followed("abcd", "bcx").await;
    let since = quiet(&rig, &e).await;
    rig.world().meanwhile = Some("alt".into());
    e.editor.remove("alt", "c", 2).await.1.expect("removed");
    settled(&e).await;
    assert!(rig.server.asked()[since..].iter().any(|a| is_read(a, "alt")));
    assert_eq!(rig.world().meanwhile, None);
    assert_eq!(rig.list("alt").songs, "bd");
}

/// Sixty songs downloaded by way of Decades, all but one of them only in Alt.
async fn sixty() -> (Rig, Engine) {
    let songs: String = (0..60).filter_map(|n| char::from_u32(0x4e00 + n)).collect();
    let mut start = lists();
    start.get_mut("alt").expect("there").songs = songs.clone();
    start.get_mut("pop").expect("there").songs = songs.chars().take(1).collect();
    let rig = Rig::new(start).await;
    {
        let mut w = rig.world();
        (w.works_out, w.music) = (true, songs.chars().collect());
    }
    let e = rig.signed_in().await;
    until("folders", || !e.library.folders().borrow().is_empty()).await;
    assert!(e.downloads.switch(&seidr_core::sync::Source::new(SourceType::Playlist, "d", "d"), true));
    until("all here", || e.downloads.shown().done == 60).await;
    quiet(&rig, &e).await;
    (rig, e)
}

/// A whole pass, from now.
async fn pass(e: &Engine) {
    let mut s = e.downloads.syncing();
    until("quiet", || !s.borrow().running).await;
    let last = s.borrow_and_update().last;
    e.downloads.sync_now();
    let done = s.wait_for(|s| !s.running && s.last != last);
    tokio::time::timeout(Duration::from_secs(30), done).await.expect("a pass").expect("going");
}

#[tokio::test]
async fn a_sync_waits_for_whats_being_worked_out() {
    let (rig, e) = sixty().await;
    // What's asked for that is slow to come, and the rest isn't.
    rig.world().slow = Some(("pop".into(), Duration::from_secs(2)));
    e.editor.delete("alt").await.expect("deleted");
    assert_eq!(noted_now(&e, "d"), "");
    let mut asked = false;
    for _ in 0..3 {
        pass(&e).await;
        asked |= e.downloads.shown().held.is_some();
    }
    assert!(!asked);
    until("they went", || e.downloads.shown().done == 1).await;
}

#[tokio::test]
async fn one_that_cant_wait_any_longer_asks() {
    let (rig, e) = sixty().await;
    // Longer than a pass waits for it.
    rig.world().slow = Some(("pop".into(), Duration::from_secs(7)));
    e.editor.delete("alt").await.expect("deleted");
    pass(&e).await;
    until("the question", || e.downloads.shown().held.is_some()).await;
    assert_eq!(e.downloads.shown().done, 60);
}

/// What the server loses while it's being worked out isn't the edit's doing.
#[tokio::test]
async fn a_song_lost_elsewhere_meanwhile_isnt_noted() {
    let (rig, e) = followed("abc", "bcx").await;
    until("they've been seen", || e.library.playlist_songs().borrow().contains_key("pop")).await;
    quiet(&rig, &e).await;
    let _still = e.downloads.hold().await;
    let busy = e.editor.takes.busy(&e.editor.client().expect("signed in"));
    e.editor.delete("alt").await.expect("deleted");
    rig.world().lists.get_mut("pop").expect("there").songs = "cx".into();
    drop(busy);
    assert_eq!(noted(&e, "d").await, "a");
}

#[tokio::test]
async fn an_app_that_closes_before_its_worked_out_has_noted_nothing() {
    let (_rig, e) = followed("abc", "x").await;
    let _still = e.downloads.hold().await;
    let _busy = e.editor.takes.busy(&e.editor.client().expect("signed in"));
    e.editor.remove("alt", "b", 1).await.1.expect("removed");
    assert_eq!((noted_now(&e, "alt").as_str(), noted_now(&e, "d").as_str()), ("b", ""));
}

/// Smart, with the loved ones (xy) in it, and downloaded. The server takes so long over its songs.
async fn loved_ones(wait: u64) -> (Rig, Engine) {
    let mut start = lists();
    start.insert("s".into(), List { name: "Smart".into(), rules: Some(object(LOVED_ONES)), ..List::default() });
    let rig = Rig::new(start).await;
    {
        let mut w = rig.world();
        (w.works_out, w.lag) = (true, Duration::from_millis(100));
        (w.music, w.loved) = ("wxyz".chars().collect(), "xy".chars().collect());
    }
    let e = rig.signed_in().await;
    let account = Account::new(e.db.clone(), &who(&e).id().expect("one").id(), who(&e).id().expect("one").pool());
    account.switch_on(&seidr_core::sync::Source::new(SourceType::Playlist, "s", "s")).expect("on");
    until("seen", || e.library.playlist_songs().borrow().contains_key("s")).await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    rig.world().slow = Some(("s".into(), Duration::from_millis(wait)));
    (rig, e)
}

async fn songs_of(e: &Engine, id: &str) -> String {
    let p = e.editor.client().expect("signed in").strict.playlist(id).await.expect("there");
    p.entry.iter().map(|s| s.id.as_str()).collect()
}

const HATED_ONES: &str = r#"{"all": [{"is": {"loved": false}}]}"#;

// SMT-038 to SMT-040
#[tokio::test]
async fn new_rules_wait_for_whats_asked_of_the_old_ones() {
    for how in ["edited", "undone", "restored"] {
        let (rig, e) = loved_ones(0).await;
        let _still = e.downloads.hold().await;
        let (old, new) = (object(LOVED_ONES), object(HATED_ONES));
        if how != "edited" {
            e.editor.save_rules("s", old.clone(), new.clone(), None).await.expect("saved");
            settled(&e).await;
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        rig.world().slow = Some(("s".into(), Duration::from_millis(25)));
        let done = match how {
            "edited" => e.editor.save_rules("s", old, new, None).await,
            "undone" => e.editor.save_rules("s", new, old, None).await,
            _ => {
                let all = e.history.versions(&who(&e), "s");
                let first = all.iter().find(|v| crate::history::rules_of(v) == Some(object(LOVED_ONES))).expect("kept");
                e.editor.restore_rules("s", first).await
            }
        };
        assert!(matches!(done, Ok(Saved::Done(_))), "{how}: {done:?}");
        rig.world().slow = None;
        let (songs, gone) = if how == "edited" { ("wz", "xy") } else { ("xy", "wz") };
        assert_eq!((songs_of(&e, "s").await.as_str(), noted(&e, "s").await.as_str()), (songs, gone), "{how}");
    }
}

/// What's worked out after one edit is dropped for the next, but the server's still at it.
#[tokio::test]
async fn new_rules_wait_for_what_was_given_up_on_too() {
    let (rig, e) = loved_ones(0).await;
    let _still = e.downloads.hold().await;
    let (client, takes) = (e.editor.client().expect("signed in"), e.editor.takes.clone());
    rig.world().slow = Some(("s".into(), Duration::from_millis(40)));
    let asked = tokio::time::timeout(Duration::from_millis(10), takes.ask(&client, "s")).await;
    assert!(asked.is_err());
    rig.world().slow = None;
    e.editor.save_rules("s", object(LOVED_ONES), object(HATED_ONES), None).await.expect("saved");
    assert_eq!(songs_of(&e, "s").await, "wz");
}

#[tokio::test]
async fn new_rules_dont_wait_for_ever_and_then_its_looked_at_again() {
    let (rig, e) = loved_ones(7000).await;
    let _still = e.downloads.hold().await;
    let mut edits = e.bus.edits();
    let began = Instant::now();
    let saved = e.editor.save_rules("s", object(LOVED_ONES), object(HATED_ONES), None).await;
    rig.world().slow = None;
    assert!(matches!(saved, Ok(Saved::Done(_))), "{saved:?}");
    assert!(began.elapsed() < Duration::from_millis(6500), "{:?}", began.elapsed());
    // The server has the old ones' for the new ones, so nothing's to be made of that.
    assert_eq!((songs_of(&e, "s").await.as_str(), noted(&e, "s").await.as_str()), ("xy", ""));
    // Everything here looks again once the server's through and would work them out afresh.
    let again = async {
        while edits.next().await.is_some() {
            if began.elapsed() > Duration::from_secs(7) && songs_of(&e, "s").await == "wz" {
                return;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(30), again).await.expect("told");
}

/// Every kind of edit there is, in any order.
mod taken;

const ROCK: &str = r#"{"all": [{"is": {"genre": "Rock"}}], "sort": "+title"}"#;
const JAZZ: &str = r#"{"all": [{"is": {"genre": "Jazz"}}]}"#;

// SMT-036 to SMT-042, SMT-044, SMT-060, SMT-061
#[tokio::test]
async fn rules_are_saved_only_over_what_was_seen() {
    let mut start = lists();
    let smart = List { name: "Decades - Rock".into(), rules: Some(object(ROCK)), ..List::default() };
    start.insert("s".into(), smart);
    start.get_mut("d").expect("there").rules = Some(rules_of(&ids(&["90", "pop", "s"])));
    let rig = Rig::new(start).await;
    let e = rig.signed_in().await;
    until("folders", || !e.library.folders().borrow().is_empty()).await;
    let seen = e.editor.rules("s").await.expect("read");
    assert_eq!(seen, Rules { name: "Rock".into(), rules: object(ROCK) });
    assert_eq!(e.editor.rules("alt").await, Err(Error::NativeRefused(400)));

    let saved = e.editor.save_rules("s", seen.rules.clone(), object(JAZZ), Some("Jazz".into())).await;
    let now = Rules { name: "Jazz".into(), rules: object(JAZZ) };
    assert_eq!(saved, Ok(Saved::Done(now.clone())));
    assert_eq!(rig.list("s").name, "Decades - Jazz");
    // Undo.
    let undone = e.editor.save_rules("s", now.rules, seen.rules.clone(), Some(seen.name.clone())).await;
    assert_eq!(undone, Ok(Saved::Done(seen.clone())));

    // Changed elsewhere: nothing's written, whatever's said about the name.
    let theirs = object(r#"{"any": [{"is": {"loved": true}}]}"#);
    rig.world().lists.get_mut("s").expect("there").rules = Some(theirs.clone());
    let saved = e.editor.save_rules("s", seen.rules, object(JAZZ), None).await;
    assert_eq!(saved, Ok(Saved::Conflict(Rules { name: "Rock".into(), rules: theirs.clone() })));
    assert_eq!(rig.list("s").rules, Some(theirs.clone()));

    // An earlier version goes back with its name, and what was there is kept.
    let all = e.history.versions(&who(&e), "s");
    assert_eq!(crate::history::rules_of(&all[0]), Some(theirs));
    let jazz = all.iter().find(|v| v.name.ends_with("Jazz")).expect("kept");
    assert!(matches!(e.editor.restore_rules("s", jazz).await, Ok(Saved::Done(r)) if r.name == "Jazz"));
    assert_eq!((rig.list("s").rules, rig.list("s").name.as_str()), (Some(object(JAZZ)), "Decades - Jazz"));

    // Deleted and made again: its rules, its history and its folder.
    let versions = e.history.versions(&who(&e), "s").len();
    let gone = e.editor.delete("s").await.expect("deleted").expect("was there");
    // A listing on its way when it went may say it's there, until the next.
    until("noticed", || e.history.deleted(&who(&e)).iter().any(|v| v.playlist == "s")).await;
    let id = e.editor.undelete(gone).await.expect("made again");
    assert_eq!((rig.list(&id).rules, rig.list(&id).name.as_str()), (Some(object(JAZZ)), "Decades - Jazz"));
    assert!(e.history.versions(&who(&e), &id).len() >= versions);
    until("not deleted", || e.history.deleted(&who(&e)).is_empty()).await;
}

// SMT-042, SMT-063
#[tokio::test]
async fn a_new_one_without_its_rules_goes_again() {
    let rig = Rig::new(lists()).await;
    let e = rig.signed_in().await;
    let id = e.editor.create_smart(" Rock ", object(ROCK)).await.expect("made");
    let made = List { name: "Rock".into(), rules: Some(object(ROCK)), ..List::default() };
    assert_eq!(rig.list(&id), made);
    assert!(e.plays.watch().borrow().contains_key(&id));
    e.editor.delete(&id).await.expect("deleted");
    until("noticed", || !e.history.deleted(&who(&e)).is_empty()).await;
    let last = e.history.versions(&who(&e), &id).remove(0);
    let back = e.editor.bring_back(&last, "Rock (restored)".into()).await.expect("made");
    assert_eq!((rig.list(&back).name.as_str(), rig.list(&back).rules), ("Rock (restored)", Some(object(ROCK))));
    until("not deleted", || e.history.deleted(&who(&e)).is_empty()).await;

    rig.world().drops_rules = true;
    let before = rig.world().lists.len();
    assert!(e.editor.create_smart("Rock", object(ROCK)).await.is_err());
    assert_eq!(rig.world().lists.len(), before);
}
