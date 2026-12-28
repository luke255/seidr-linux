//! Edits with the engine whole, against a server that does what it's asked, says so or not, and is somebody else's too.

use std::collections::BTreeMap;

use seidr_core::names::{PROFILE, SETTINGS};
use seidr_core::server::Login;
use seidr_core::sync::Source;
use serde_json::json;

use super::*;
use crate::Engine;
use crate::engine::{Dirs, Setup};
use crate::server::tests::quick;
use crate::testing::{Answer, Asked, FakeKeys, Server, until};

#[derive(Clone, Copy, Default, PartialEq)]
enum Mood {
    #[default]
    Well,
    /// Nobody's there.
    Down,
    /// There for this one alone.
    OnlyFor(&'static str),
    /// Down after this many more writes.
    DownAfter(usize),
    /// Does the next write, and hangs up instead of saying so. Then it's down.
    LosesAnswer,
    /// Hangs up on the next write without doing it. Then it's down.
    LosesWrite,
    /// Says this to every write.
    Refuses(i64),
    WrongPassword,
    /// Leaves the last song of a list out.
    Short,
}

#[derive(Clone, Default)]
struct List {
    name: String,
    songs: Vec<String>,
    public: bool,
}

#[derive(Default)]
struct World {
    lists: BTreeMap<String, List>,
    mood: Mood,
    shares_new_ones: bool,
    made: usize,
    /// `who: what`, for each write.
    writes: Vec<String>,
}

fn songs(all: &str) -> Vec<String> {
    all.chars().map(String::from).collect()
}

impl World {
    fn answer(&mut self, a: &Asked) -> Answer {
        let user = a.field("u").unwrap_or_default();
        let writes = ["updatePlaylist", "createPlaylist", "deletePlaylist"].contains(&a.what());
        // Settings sync's own, which has tests of its own.
        let to = a.field("playlistId").and_then(|id| self.lists.get(&id)).map(|l| l.name.clone());
        let hidden = a.field("name").or(to).is_some_and(|n| [SETTINGS, PROFILE].contains(&n.as_str()));
        let there = match self.mood {
            Mood::Down | Mood::DownAfter(0) | Mood::WrongPassword => false,
            Mood::OnlyFor(who) => user == who,
            _ => true,
        };
        if writes && hidden && there {
            return Answer::refused(0, "No");
        }
        match self.mood {
            Mood::Down | Mood::DownAfter(0) => return Answer::hang_up(),
            Mood::OnlyFor(who) if user != who => return Answer::hang_up(),
            Mood::WrongPassword => return Answer::refused(40, "Wrong username or password"),
            Mood::DownAfter(n) if writes => self.mood = Mood::DownAfter(n - 1),
            Mood::Refuses(code) if writes => return Answer::refused(code, "No"),
            Mood::LosesWrite if writes => {
                self.mood = Mood::Down;
                return Answer::hang_up();
            }
            Mood::LosesAnswer if writes => {
                self.mood = Mood::Down;
                self.does(a, &user);
                return Answer::hang_up();
            }
            _ => {}
        }
        if writes || a.what() == "setRating" {
            return self.does(a, &user);
        }
        let short = usize::from(self.mood == Mood::Short);
        let show = |id: &String, l: &List, whole: bool| {
            let count = l.songs.len();
            let entry = l.songs.iter().take(count.saturating_sub(short)).map(|s| json!({"id": s, "title": s}));
            let entry: Vec<_> = if whole { entry.collect() } else { vec![] };
            // Settings sync has nothing to add to the one there.
            let says = (l.name == PROFILE).then_some(r#"{"v":1,"at":1,"set":{"picture":{"v":true,"t":1}}}"#);
            json!({"id": id, "name": l.name, "comment": says, "owner": if l.name == PROFILE { "luke" } else { "Luke" }, "public": l.public,
                "songCount": count, "changed": seidr_core::server::md5(&format!("{:?}{}", l.songs, l.name)), "entry": entry})
        };
        match a.what() {
            "getUser" => Answer::ok(&format!(r#""user":{{"username":"{user}"}}"#)),
            "getPlaylists" => {
                let all: Vec<_> = self.lists.iter().map(|(id, l)| show(id, l, false)).collect();
                Answer::ok(&format!(r#""playlists":{}"#, json!({ "playlist": all })))
            }
            "getPlaylist" => match self.lists.get_key_value(&a.field("id").unwrap_or_default()) {
                Some((id, l)) => Answer::ok(&format!(r#""playlist":{}"#, show(id, l, true))),
                None => Answer::refused(70, "not found"),
            },
            _ => Answer::ok(""),
        }
    }

    fn does(&mut self, a: &Asked, user: &str) -> Answer {
        let all = |name: &str| a.form().into_iter().filter(|(n, _)| n == name).map(|(_, v)| v).collect::<Vec<_>>();
        let one = |name: &str| a.field(name);
        let what = match a.what() {
            "setRating" => format!("ring {}", one("id").unwrap_or_default()),
            "deletePlaylist" => {
                let id = one("id").unwrap_or_default();
                if self.lists.remove(&id).is_none() {
                    return Answer::refused(70, "not found");
                }
                format!("delete {id}")
            }
            "createPlaylist" => {
                let songs = all("songId");
                let id = one("playlistId").unwrap_or_else(|| {
                    self.made += 1;
                    format!("new{}", self.made)
                });
                let l = self
                    .lists
                    .entry(id.clone())
                    .or_insert_with(|| List { public: self.shares_new_ones, ..List::default() });
                l.name = one("name").unwrap_or_else(|| l.name.clone());
                l.songs = songs;
                self.writes.push(format!("{user}: make {id} {}", l.songs.concat()));
                return Answer::ok(&format!(r#""playlist":{}"#, json!({"id": id, "name": l.name, "public": l.public})));
            }
            _ => {
                let id = one("playlistId").unwrap_or_default();
                let Some(l) = self.lists.get_mut(&id) else { return Answer::refused(70, "not found") };
                let mut remove: Vec<usize> = all("songIndexToRemove").iter().filter_map(|i| i.parse().ok()).collect();
                remove.sort_unstable();
                remove.iter().rev().for_each(|i| _ = l.songs.remove(*i));
                l.songs.extend(all("songIdToAdd"));
                let mut what = format!("+{} -{remove:?}", all("songIdToAdd").concat());
                if let Some(name) = one("name") {
                    what += &format!(" name {name}");
                    l.name = name;
                }
                if let Some(public) = one("public") {
                    what += &format!(" public {public}");
                    l.public = public == "true";
                }
                format!("{id} {what}")
            }
        };
        self.writes.push(format!("{user}: {what}"));
        Answer::ok("")
    }
}

struct Rig {
    dir: tempfile::TempDir,
    keys: Arc<FakeKeys>,
    server: Server,
    world: Arc<Mutex<World>>,
}

impl Rig {
    async fn new() -> Rig {
        let mut world = World::default();
        world.lists.insert("p".into(), List { name: "P".into(), songs: songs("abc"), public: false });
        world.lists.insert("q".into(), List { name: "Q".into(), songs: songs("xy"), public: true });
        world.lists.insert("own".into(), List { name: PROFILE.into(), songs: vec![], public: true });
        let world = Arc::new(Mutex::new(world));
        let w = world.clone();
        let server = Server::start(move |a| lock(&w).answer(a)).await;
        Rig { dir: tempfile::tempdir().expect("folder"), keys: FakeKeys::open(), server, world }
    }

    fn start(&self) -> Engine {
        let dirs = Dirs { data: self.dir.path().join("data"), cache: self.dir.path().join("cache") };
        let machine = Some("this one".to_owned());
        let setup = Setup { limits: quick(), pace: Pace(50), machine, ..Setup::new(dirs, "test", self.keys.clone()) };
        Engine::start(setup).expect("starts")
    }

    async fn signed_in(&self) -> Engine {
        let e = self.start();
        e.accounts.sign_in(Login::new(self.server.url(), "luke", "right"), false).await.expect("in");
        until("listed", || e.library.playlists().borrow().is_some()).await;
        e
    }

    fn mood(&self, mood: Mood) {
        lock(&self.world).mood = mood;
    }

    fn songs(&self, id: &str) -> String {
        lock(&self.world).lists[id].songs.concat()
    }

    /// Somebody does this on another device.
    fn elsewhere(&self, f: impl FnOnce(&mut BTreeMap<String, List>)) {
        f(&mut lock(&self.world).lists);
    }

    fn writes(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.world).writes)
    }

    /// Down, and Seiðr has noticed.
    async fn down(&self, e: &Engine) {
        self.mood(Mood::Down);
        e.set_network(true, false);
        until("out of reach", || !e.status.online()).await;
    }

    /// Back, and all that waited has been seen to.
    async fn back(&self, e: &Engine) {
        self.mood(Mood::Well);
        e.set_network(true, false);
        until("in reach", || e.status.online()).await;
        e.downloads.sync_now();
        until("sent", || waiting(e) == 0).await;
    }
}

fn waiting(e: &Engine) -> usize {
    let id = e.in_use().borrow().account.as_ref().and_then(|w| w.id().cloned()).expect("signed in");
    e.downloads.unsent(&id)
}

// SYN-134, SYN-138 to SYN-143
#[tokio::test]
async fn songs_come_and_go_and_come_back() {
    let rig = Rig::new().await;
    let e = rig.signed_in().await;
    assert_eq!(e.editor.add("p", &songs("dae")).await, Outcome::Applied);
    assert_eq!((rig.songs("p").as_str(), rig.writes()), ("abcdae", vec!["luke: p +dae -[]".to_owned()]));
    assert_eq!(e.editor.undo_add("p", songs("dae")).await, Outcome::Applied);
    assert_eq!(rig.songs("p"), "abc", "the first a keeps its place");
    // Gone already: nothing's sent.
    rig.writes();
    assert_eq!(e.editor.undo_add("p", songs("z")).await, Outcome::Applied);
    assert_eq!(e.editor.remove("p", "z", 1).await, (Outcome::Applied, None));
    assert!(rig.writes().is_empty());

    // Somebody put one on top since it was seen.
    rig.elsewhere(|l| l.get_mut("p").expect("there").songs = songs("nabcb"));
    let (done, before) = e.editor.remove("p", "b", 1).await;
    assert_eq!((done, rig.songs("p").as_str()), (Outcome::Applied, "nacb"));
    assert_eq!(e.editor.undo_remove("p", "b".into(), before.expect("to undo")).await, Outcome::Applied);
    assert_eq!(rig.songs("p"), "nabcb");
    // Another change meanwhile stays, and the song's on the end.
    let (_, before) = e.editor.remove("p", "a", 1).await;
    rig.elsewhere(|l| l.get_mut("p").expect("there").songs.push("k".into()));
    assert_eq!(e.editor.undo_remove("p", "a".into(), before.expect("to undo")).await, Outcome::Applied);
    assert_eq!(rig.songs("p"), "nbcbka");
}

// SYN-144, SYN-146
#[tokio::test]
async fn a_new_order_only_for_what_was_seen() {
    let rig = Rig::new().await;
    let e = rig.signed_in().await;
    assert_eq!(e.editor.reorder("p", songs("abc"), songs("cab")).await, Outcome::Applied);
    assert_eq!(rig.writes(), ["luke: make p cab"]);
    assert_eq!(lock(&rig.world).lists["p"].name, "P");
    // It's so already: the answer got lost the first time.
    assert_eq!(e.editor.reorder("p", songs("abc"), songs("cab")).await, Outcome::Applied);
    rig.elsewhere(|l| l.get_mut("p").expect("there").songs.push("d".into()));
    assert_eq!(e.editor.reorder("p", songs("cab"), songs("abc")).await, Outcome::Conflict);
    assert_eq!(e.editor.reorder("p", songs("cabd"), songs("abc")).await, Outcome::Conflict, "one would be lost");
    rig.mood(Mood::Short);
    assert!(matches!(e.editor.reorder("p", songs("cab"), songs("abc")).await, Outcome::Failed(_)));
    rig.mood(Mood::Well);
    assert_eq!((rig.songs("p").as_str(), rig.writes().len()), ("cabd", 0));
    rig.down(&e).await;
    assert!(
        matches!(e.editor.reorder("p", songs("cabd"), songs("abcd")).await, Outcome::Failed(why) if why.out_of_reach())
    );
    assert_eq!(waiting(&e), 0, "it never waits");
}

// SYN-148 to SYN-153
#[tokio::test]
async fn new_ones_copies_and_deleting() {
    let rig = Rig::new().await;
    let e = rig.signed_in().await;
    lock(&rig.world).shares_new_ones = true;
    let id = e.editor.create(" Mine ", songs("ab")).await.expect("made");
    assert_eq!(rig.writes(), [format!("luke: make {id} ab"), format!("luke: {id} + -[] public false")]);
    assert_eq!(lock(&rig.world).lists[&id].name, "Mine");
    assert!(e.plays.watch().borrow().contains_key(&id), "first in Recent");
    until("listed", || e.library.playlists().borrow().iter().flat_map(|l| l.iter()).any(|p| p.id == id)).await;
    let copy = e.editor.copy("q", "Q").await.expect("copied");
    assert_eq!(rig.songs(&copy), "xy");
    rig.mood(Mood::Short);
    assert!(e.editor.copy("q", "Q").await.is_err(), "never part of one");
    rig.mood(Mood::Well);

    rig.writes();
    assert_eq!(e.editor.share("p", true).await, Outcome::Applied);
    assert_eq!(rig.writes(), ["luke: p + -[] public true", "luke: ring own"]);
    assert_eq!(e.editor.rename("p", " New ").await, Outcome::Applied);
    assert_eq!(rig.writes(), ["luke: p + -[] name New", "luke: ring own"]);

    // Its downloads go with it, and Undo makes another.
    e.downloads.switch(&Source::new(SourceType::Playlist, "p", "New"), true);
    let gone = e.editor.delete("p").await.expect("deleted").expect("to undo");
    assert_eq!((gone.name.as_str(), gone.songs.concat().as_str(), gone.shared), ("New", "abc", true));
    until("switched off", || e.downloads.shown().source("playlist:p").is_none()).await;
    assert_eq!(e.editor.delete("p").await, Ok(None), "gone already");
    let again = e.editor.undelete(gone).await.expect("back");
    let l = lock(&rig.world).lists[&again].clone();
    assert_eq!((l.name.as_str(), l.songs.concat().as_str(), l.public), ("New", "abc", true));

    rig.down(&e).await;
    assert!(e.editor.delete("q").await.is_err() && e.editor.create("x", vec![]).await.is_err());
    assert_eq!(waiting(&e), 0);
    rig.back(&e).await;
    assert_eq!(rig.songs("q"), "xy");
}

// SYN-154, SYN-155, SYN-160
#[tokio::test]
async fn what_waited_is_sent_after_a_restart_onto_what_others_did() {
    let rig = Rig::new().await;
    let e = rig.signed_in().await;
    rig.down(&e).await;
    assert_eq!(e.editor.add("p", &songs("de")).await, Outcome::Queued);
    assert_eq!(e.editor.remove("p", "a", 0).await, (Outcome::Queued, None));
    // The page still shows it, so it may be pressed twice.
    assert_eq!(e.editor.remove("p", "a", 0).await.0, Outcome::Queued);
    assert_eq!(e.editor.rename("p", "New").await, Outcome::Queued);
    assert_eq!(e.editor.add("q", &songs("z")).await, Outcome::Queued);
    until("shown", || e.downloads.shown().edits == 5).await;
    e.accounts.secrets().settled().await;
    drop(e);

    rig.elsewhere(|l| l.get_mut("p").expect("there").songs = songs("kabca"));
    let e = rig.start();
    until("back in", || e.in_use().borrow().account.is_some()).await;
    assert_eq!(waiting(&e), 5);
    rig.back(&e).await;
    assert_eq!((rig.songs("p").as_str(), rig.songs("q").as_str()), ("kbcade", "xyz"));
    assert_eq!(lock(&rig.world).lists["p"].name, "New");
    // One call each, in order.
    let calls: Vec<_> = rig.writes().into_iter().filter(|w| !w.contains("ring")).collect();
    let all = ["p +d -[]", "p +e -[]", "p + -[1]", "p + -[] name New", "q +z -[]"];
    assert_eq!(calls, all.map(|w| format!("luke: {w}")));
}

/// Two copies taken out by what the page showed, which didn't change in between.
#[tokio::test]
async fn places_seen_before_an_edit_that_waited_still_hold() {
    let rig = Rig::new().await;
    rig.elsewhere(|l| l.get_mut("p").expect("there").songs = songs("axaya"));
    let e = rig.signed_in().await;
    rig.down(&e).await;
    e.editor.remove("p", "a", 0).await;
    e.editor.remove("p", "a", 2).await;
    rig.back(&e).await;
    assert_eq!(rig.songs("p"), "xya");
}

// SYN-156
#[tokio::test]
async fn cut_off_half_way_the_rest_go_next_time_and_none_twice() {
    let rig = Rig::new().await;
    let e = rig.signed_in().await;
    rig.down(&e).await;
    e.editor.add("p", &songs("12345")).await;
    rig.mood(Mood::DownAfter(2));
    e.set_network(true, false);
    until("two sent", || waiting(&e) == 3).await;
    rig.back(&e).await;
    assert_eq!(rig.songs("p"), "abc12345");
}

/// SYN-n3 on Android: a write whose answer was lost may have been done.
#[tokio::test]
async fn a_lost_answer_isnt_a_second_edit_nor_a_lost_write_none() {
    for (mood, arrived) in [(Mood::LosesAnswer, true), (Mood::LosesWrite, false)] {
        let rig = Rig::new().await;
        rig.elsewhere(|l| l.get_mut("p").expect("there").songs = songs("abcab"));
        let e = rig.signed_in().await;
        rig.mood(mood);
        assert_eq!(e.editor.add("p", &songs("aad")).await, Outcome::Queued);
        assert_eq!(rig.songs("p"), if arrived { "abcabaad" } else { "abcab" });
        rig.back(&e).await;
        assert_eq!(rig.songs("p"), "abcabaad", "arrived: {arrived}");

        rig.mood(mood);
        assert_eq!(e.editor.remove("p", "b", 4).await.0, Outcome::Queued);
        // It's put to what's there by then, whoever did what.
        rig.elsewhere(|l| l.get_mut("p").expect("there").songs.insert(0, "n".into()));
        rig.back(&e).await;
        assert_eq!(rig.songs("p"), "nabcaaad", "arrived: {arrived}");

        rig.mood(mood);
        assert_eq!(e.editor.rename("p", "New").await, Outcome::Queued);
        rig.elsewhere(|l| l.get_mut("p").expect("there").name = "Theirs".into());
        rig.back(&e).await;
        assert_eq!(lock(&rig.world).lists["p"].name, "Theirs", "the later one");
    }
}

/// The server turned the write away, so a copy somebody else adds isn't it.
#[tokio::test]
async fn one_that_was_turned_away_isnt_taken_for_done() {
    let rig = Rig::new().await;
    let e = rig.signed_in().await;
    rig.down(&e).await;
    e.editor.add("p", &songs("d")).await;
    rig.mood(Mood::Refuses(40));
    e.set_network(true, false);
    until("tried", || rig.server.count("updatePlaylist") > 0).await;
    rig.elsewhere(|l| l.get_mut("p").expect("there").songs.push("d".into()));
    rig.back(&e).await;
    assert_eq!(rig.songs("p"), "abcdd");
}

/// What's done now goes after what waited: otherwise a song put in and then taken out would be back.
#[tokio::test]
async fn an_edit_goes_after_those_that_wait_for_the_same_playlist() {
    let rig = Rig::new().await;
    let e = rig.signed_in().await;
    rig.down(&e).await;
    assert_eq!(e.editor.add("p", &songs("d")).await, Outcome::Queued);
    // The page is quicker than the sync that follows.
    rig.mood(Mood::Well);
    e.set_network(true, false);
    until("in reach", || e.status.online()).await;
    assert_eq!(e.editor.remove("p", "d", 3).await.0, Outcome::Applied);
    assert_eq!(rig.songs("p"), "abc");
    until("none left", || waiting(&e) == 0).await;
}

// SYN-157
#[tokio::test]
async fn a_no_drops_it_and_a_wrong_password_doesnt() {
    let rig = Rig::new().await;
    let e = rig.signed_in().await;
    // Asked now, it's said and not kept.
    rig.mood(Mood::Refuses(50));
    let no = Error::Refused { code: 50, message: "No".into() };
    assert_eq!(e.editor.add("p", &songs("d")).await, Outcome::Failed(no));
    assert_eq!(waiting(&e), 0);

    rig.down(&e).await;
    e.editor.add("p", &songs("d")).await;
    e.editor.rename("q", "New").await;
    rig.mood(Mood::WrongPassword);
    let asked = rig.server.count("getPlaylist") + rig.server.count("ping");
    e.set_network(true, false);
    until("asked", || rig.server.count("getPlaylist") + rig.server.count("ping") > asked + 1).await;
    assert_eq!(waiting(&e), 2);
    // Deleted elsewhere: that one can never be done, and the other still is.
    rig.elsewhere(|l| _ = l.remove("p"));
    rig.back(&e).await;
    assert_eq!(lock(&rig.world).lists["q"].name, "New");
}

/// Something wrong with one playlist holds up only its own, and is never taken for a no.
#[tokio::test]
async fn a_list_cut_short_keeps_its_edits() {
    let rig = Rig::new().await;
    let e = rig.signed_in().await;
    rig.down(&e).await;
    e.editor.remove("p", "c", 2).await;
    e.editor.add("q", &songs("z")).await;
    rig.mood(Mood::Short);
    e.set_network(true, false);
    until("the other's sent", || waiting(&e) == 1).await;
    assert_eq!((rig.songs("p").as_str(), rig.songs("q").as_str()), ("abc", "xyz"));
    rig.mood(Mood::Well);
    e.downloads.sync_now();
    until("sent", || waiting(&e) == 0).await;
    assert_eq!(rig.songs("p"), "ab");
}

// SYN-160, ACC-010
#[tokio::test]
async fn an_edit_is_whoevers_made_it_and_goes_with_them() {
    let rig = Rig::new().await;
    let e = rig.signed_in().await;
    rig.down(&e).await;
    e.editor.add("p", &songs("d")).await;
    let luke = e.in_use().borrow().account.as_ref().and_then(|w| w.id().cloned()).expect("in");
    // Luke's could be sent, as him, any moment it's back for him too.
    rig.mood(Mood::OnlyFor("bjorn"));
    e.accounts.sign_in(Login::new(rig.server.url(), "bjorn", "right"), false).await.expect("in");
    until("in reach", || e.status.online()).await;
    e.downloads.sync_now();
    assert_eq!(e.editor.add("q", &songs("b")).await, Outcome::Applied);
    assert_eq!(
        (e.downloads.unsent(&luke), rig.writes()),
        (1, vec!["bjorn: q +b -[]".to_owned()]),
        "Luke's waits for him"
    );
    let bjorn = e.in_use().borrow().account.as_ref().and_then(|w| w.id().cloned()).expect("in");
    rig.mood(Mood::Well);
    e.accounts.pick(&luke);
    until("sent", || e.downloads.unsent(&luke) == 0).await;
    assert_eq!(rig.songs("p"), "abcd");
    assert!(rig.writes().contains(&"luke: p +d -[]".to_owned()));

    e.accounts.pick(&bjorn);
    until("Bjorn", || e.in_use().borrow().account.as_ref().and_then(|w| w.id()) == Some(&bjorn)).await;
    rig.down(&e).await;
    e.editor.add("p", &songs("e")).await;
    assert_eq!(e.downloads.unsent(&bjorn), 1);
    e.accounts.sign_out(&bjorn).await;
    until("gone", || e.downloads.unsent(&bjorn) == 0).await;
}

#[tokio::test]
async fn whether_a_song_is_there_already() {
    let rig = Rig::new().await;
    let e = rig.signed_in().await;
    // Every list's kept after signing in. Once the last is, nothing looks at this one again by itself.
    until("all kept", || e.library.playlist_songs().borrow().contains_key("q")).await;
    e.library.playlist("p").await.expect("seen");
    assert!(e.editor.has("p", "a").await && !e.editor.has("p", "x").await && !e.editor.has("nowhere", "a").await);
    rig.elsewhere(|l| l.get_mut("p").expect("there").songs = songs("x"));
    assert!(!e.editor.has("p", "a").await);
    rig.down(&e).await;
    assert!(e.editor.has("p", "a").await, "as last seen");
}
