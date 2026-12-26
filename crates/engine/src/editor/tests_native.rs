//! Smart playlists' rules and folders, against a Navidrome that can go away after any request.

use std::collections::BTreeMap;

use seidr_core::folders::{MARK, PLAIN, rules_of};
use seidr_core::names::SETTINGS;
use seidr_core::server::Login;
use seidr_core::server::model::Playlist;
use seidr_core::smart::Object;
use seidr_core::sync::SyncStore;
use serde_json::json;

use super::*;
use crate::Engine;
use crate::engine::{Dirs, Setup};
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
        if a.path.starts_with("/auth/login") {
            return if self.native { Answer::json(r#"{"token":"t"}"#) } else { Answer::status(404) };
        }
        if a.path.starts_with("/api/playlist") {
            return self.native(a);
        }
        let show = |id: &str, l: &List| {
            let songs: Vec<_> = l.songs.chars().map(|s| json!({"id": s, "title": s})).collect();
            json!({"id": id, "name": l.name, "comment": l.comment, "owner": "luke", "public": l.public,
                "readonly": l.rules.is_some(), "songCount": songs.len(), "entry": songs,
                "changed": seidr_core::server::md5(&format!("{l:?}"))})
        };
        let id = a.field("playlistId").or_else(|| a.field("id")).unwrap_or_default();
        match a.what() {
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
                let l = List { name: a.field("name").unwrap_or_default(), songs: "a".into(), ..List::default() };
                self.lists.insert(id.clone(), l);
                Answer::ok(&format!(r#""playlist":{}"#, json!({ "id": id })))
            }
            "updatePlaylist" => {
                let Some(l) = self.lists.get_mut(&id) else { return Answer::refused(70, "not found") };
                l.name = a.field("name").unwrap_or_else(|| l.name.clone());
                l.comment = a.field("comment").unwrap_or_else(|| l.comment.clone());
                l.public = a.field("public").map_or(l.public, |p| p == "true");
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
        let world = World { lists, made: 0, left: usize::MAX, drops_rules: false, native: true, works_out: false };
        let world = Arc::new(Mutex::new(world));
        let w = world.clone();
        let server = Server::start(move |a| lock(&w).answer(a)).await;
        Rig { dir: tempfile::tempdir().expect("folder"), server, world }
    }

    async fn signed_in(&self) -> Engine {
        let dirs = Dirs { data: self.dir.path().join("data"), cache: self.dir.path().join("cache") };
        let setup = Setup { limits: quick(), pace: Pace(50), ..Setup::new(dirs, "test", FakeKeys::open()) };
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
        all.lists.iter().map(|(id, l)| format!("{id}={}", l.name)).collect::<Vec<_>>().join(", ")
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

impl World {
    /// Works out `id`'s songs, as Navidrome does when it's fetched first after its rules changed.
    fn work_out(&mut self, id: &str) {
        let Some(inside) = self.lists.get(id).and_then(|l| seidr_core::folders::children(&native(l))) else { return };
        let songs: BTreeSet<char> =
            inside.iter().filter_map(|i| self.lists.get(i)).flat_map(|l| l.songs.chars()).collect();
        self.lists.get_mut(id).expect("there").songs = songs.into_iter().collect();
    }
}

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
    let account = Account::new(e.db.clone(), &who(&e).id().expect("one").id(), who(&e).id().expect("one").pool());
    for id in ["d", "90"] {
        account.switch_on(&seidr_core::sync::Source::new(SourceType::Playlist, id, id)).expect("on");
    }
    let noted = |id: &str| -> BTreeSet<String> { account.by_hand(&source(id)).expect("reads").into_iter().collect() };
    let set = |s: &str| s.chars().map(String::from).collect::<BTreeSet<_>>();

    // Moving one in takes nothing out.
    assert_eq!(e.editor.move_to(ids(&["gym"]), Some("d".into())).await, Outcome::Applied);
    assert_eq!(noted("d"), set(""));
    // Out again: only its own, not what the server loses at the same time.
    rig.world().lists.get_mut("pop").expect("there").songs = "b".into();
    assert_eq!(e.editor.move_to(ids(&["gym"]), None).await, Outcome::Applied);
    assert_eq!(noted("d"), set("xyz"));
    // The folder over a folder hears of it too, as it does of a playlist that's deleted.
    e.editor.delete("alt").await.expect("deleted");
    assert_eq!(noted("d"), set("abxyz"));
}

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
