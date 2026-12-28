//! Listening now: what the others are told of what plays here, and what's shown of them.

use std::sync::atomic::Ordering::SeqCst;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use seidr_core::listening::{DeviceStatus, PLAY, STOP, StatusList};
use seidr_core::queue::Context;
use seidr_core::server::Login;
use seidr_core::share::notes::VERSION;
use seidr_engine::Engine;
use seidr_engine::cast::pretend::Pretend;
use seidr_engine::connect::Moved;
use seidr_engine::testing::{Answer, Asked, Server, until};

use crate::plays::{LONG, Rig, SHORT, sign_in, songs};

#[derive(Clone, Debug)]
struct List {
    id: String,
    name: String,
    owner: String,
    comment: String,
    public: bool,
}

#[derive(Default)]
struct There {
    lists: Vec<List>,
    n: u32,
    /// Hasn't got `reportPlayback`.
    old: bool,
    /// What another app plays, as the server lists it.
    playing: String,
}

type World = Arc<Mutex<There>>;

fn answer(a: &Asked, there: &World) -> Answer {
    let mut t = there.lock().unwrap();
    let of = |name| a.field(name).unwrap_or_default();
    let json = |l: &List| {
        let (comment, name) = (serde_json::to_string(&l.comment).unwrap(), &l.name);
        let (id, owner, public) = (&l.id, &l.owner, l.public);
        format!(
            r#"{{"id":"{id}","name":"{name}","owner":"{owner}","created":"{id}","public":{public},"comment":{comment}}}"#
        )
    };
    match a.what() {
        "getUser" => Answer::ok(&format!(r#""user":{{"username":"{}"}}"#, of("u"))),
        "getPlaylists" => {
            let mine = t.lists.iter().filter(|l| l.public || l.owner == of("u"));
            Answer::ok(&format!(r#""playlists":{{"playlist":[{}]}}"#, mine.map(json).collect::<Vec<_>>().join(",")))
        }
        "getPlaylist" => match t.lists.iter().find(|l| l.id == of("id")) {
            Some(l) => Answer::ok(&format!(r#""playlist":{}"#, json(l))),
            None => Answer::refused(70, "not found"),
        },
        "createPlaylist" => {
            t.n += 1;
            let id = format!("made{}", t.n);
            let list = List { id, name: of("name"), owner: of("u"), comment: String::new(), public: false };
            t.lists.push(list.clone());
            Answer::ok(&format!(r#""playlist":{}"#, json(&list)))
        }
        "updatePlaylist" => {
            let list = t.lists.iter_mut().find(|l| l.id == of("playlistId")).expect("one of them");
            assert_eq!(list.owner, of("u"));
            list.comment = a.field("comment").unwrap_or(list.comment.clone());
            list.public |= of("public") == "true";
            Answer::ok("")
        }
        "deletePlaylist" => {
            t.lists.retain(|l| l.id != of("id"));
            Answer::ok("")
        }
        "getNowPlaying" => Answer::ok(&format!(r#""nowPlaying":{{"entry":[{}]}}"#, t.playing)),
        "reportPlayback" if t.old => Answer::refused(0, "what?"),
        "getSong" if of("id") == "secret" => Answer::ok(
            r#""song":{"id":"secret","title":"Rude","artist":"A","album":"B","albumId":"al","duration":60,"coverArt":"c"}"#,
        ),
        _ => Answer::ok(""),
    }
}

async fn world() -> (Server, World) {
    let there = World::default();
    let t = there.clone();
    (Server::start(move |a: &Asked| answer(a, &t)).await, there)
}

/// What `owner`'s list says: None if there isn't one.
fn says(there: &World, owner: &str) -> Option<Vec<DeviceStatus>> {
    let t = there.lock().unwrap();
    let list = t.lists.iter().find(|l| l.owner == owner && l.name == "Seidr: Listening")?;
    assert!(list.public || list.comment.is_empty());
    let all = StatusList::from_comment(&list.comment).map(|l| l.devices).unwrap_or_default();
    Some(all.into_iter().map(|d| d.1).collect())
}

/// The one device's state and song.
fn state(there: &World, owner: &str) -> Option<(String, Option<String>)> {
    says(there, owner)?.pop().map(|d| (d.state, d.song))
}

fn is(state: &str, song: &str) -> Option<(String, Option<String>)> {
    Some((state.into(), Some(song).filter(|s| !s.is_empty()).map(Into::into)))
}

/// With a queue of its own, whose list would be counted as well.
fn started(rig: &Rig) -> Engine {
    let e = rig.start();
    e.own.set_on(false);
    e
}

fn reports(s: &Server) -> Vec<String> {
    s.asked().iter().filter(|a| a.what() == "reportPlayback").map(|a| a.field("state").unwrap()).collect()
}

fn play(e: &Engine, song: &str) {
    let from = Context { name: "Mine".into(), playlist: Some("p1".into()), art: None };
    e.queue.start(&songs(&[(song, 3)]), None, &from, None);
}

// SHR-007 to SHR-013, 017, 022, 025, 057.
#[tokio::test(flavor = "multi_thread")]
async fn others_hear_what_plays_and_nothing_once_its_private() {
    let (s, there) = world().await;
    let rig = Rig::new();
    let e = started(&rig);
    sign_in(&e, &s, "ann").await;
    // A queue that nobody's played is no reason for a list.
    e.queue.add(&songs(&[(SHORT, 1)]));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(says(&there, "ann"), None);
    play(&e, LONG);
    until("told", || state(&there, "ann") == is(PLAY, LONG)).await;
    let said = says(&there, "ann").unwrap().remove(0);
    assert_eq!((said.kind.as_str(), said.playlist.as_deref(), said.join), ("computer", Some("p1"), VERSION));
    assert!(said.until > said.at + 60_000 && said.until <= said.at + 64_000, "{said:?}");
    assert!(there.lock().unwrap().lists.iter().all(|l| !l.comment.contains("Mine")), "only the playlist's id");
    until("announced", || reports(&s) == ["playing"]).await;
    e.queue.pause();
    until("paused", || state(&there, "ann") == is("pause", LONG)).await;
    // Nothing new, so nothing's written.
    let written =
        || there.lock().unwrap().lists.iter().find(|l| l.name == "Seidr: Listening").map(|l| l.comment.clone());
    let before = written();
    e.queue.add(&songs(&[(SHORT, 1)]));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(written(), before);
    assert_eq!(*e.listening.private().borrow(), Some(false));
    e.listening.set_private(true);
    until("gone", || says(&there, "ann").is_none()).await;
    until("the server's own list too", || reports(&s) == ["playing", "paused", "stopped"]).await;
    e.queue.play();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(says(&there, "ann").is_none() && reports(&s).len() == 3);
    e.listening.set_private(false);
    until("back", || state(&there, "ann").is_some_and(|s| s.0 == PLAY)).await;
}

/// Each device writes the whole list, so one that had read it before this one wrote takes this one off again.
#[tokio::test(flavor = "multi_thread")]
async fn it_says_so_again_when_another_device_wrote_over_it() {
    let (s, there) = world().await;
    let phone = format!(r#"{{"devices":{{"phone":{{"n":"Phone","k":"phone","u":{}}}}}}}"#, i64::MAX / 2);
    let (t, over) = (there.clone(), std::sync::atomic::AtomicUsize::new(2));
    s.answer(move |a| {
        let said = answer(a, &t);
        if let Some(l) = t.lock().unwrap().lists.iter_mut().find(|l| l.name == "Seidr: Listening")
            && a.what() == "updatePlaylist"
            && a.field("playlistId").as_ref() == Some(&l.id)
            && over.try_update(SeqCst, SeqCst, |n| n.checked_sub(1)).is_ok()
        {
            l.comment = phone.clone();
        }
        said
    });
    let rig = Rig::new();
    let e = started(&rig);
    sign_in(&e, &s, "ann").await;
    play(&e, LONG);
    until("both", || says(&there, "ann").is_some_and(|d| d.len() == 2 && d[0].name == "Phone" && d[1].state == PLAY))
        .await;
    assert_eq!(reports(&s), ["playing"]);
    // Taken down whole, they've gone private on another device: that's not to be put right.
    e.queue.pause();
    until("paused", || says(&there, "ann").is_some_and(|d| d.iter().any(|d| d.state == "pause"))).await;
    there.lock().unwrap().lists.retain(|l| l.name != "Seidr: Listening");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(says(&there, "ann"), None);
}

// CON-140, SHR-020. The speaker can't tell anybody, so this computer does.
#[tokio::test(flavor = "multi_thread")]
async fn on_a_speaker_its_told_by_this_computer_and_through_what() {
    let (s, there) = world().await;
    let rig = Rig::new();
    let e = started(&rig);
    sign_in(&e, &s, "ann").await;
    let speaker = Pretend::start(1.0).await;
    e.connect.meet_speaker(speaker.found("k", "Kitchen", ("Nest Mini", "2052")));
    // Not before the account's key is worked out: that's slow on purpose, and the song's file is only 3 s.
    let mut devices = e.connect.devices();
    let listed = devices.wait_for(|all| all.iter().any(|p| p.cast));
    _ = tokio::time::timeout(Duration::from_secs(40), listed).await.expect("listed");
    let kitchen = devices.borrow().iter().find(|p| p.cast).cloned().unwrap();
    play(&e, LONG);
    until("told", || state(&there, "ann") == is(PLAY, LONG)).await;
    let me = says(&there, "ann").unwrap().remove(0).name;
    assert_eq!(e.connect.play_on(Some(kitchen)).await, Moved::Done);
    let through = || says(&there, "ann")?.pop().filter(|d| d.name == me && d.state == PLAY)?.output;
    let told = async {
        while !through().is_some_and(|o| o.kind == "speaker" && o.name.as_deref() == Some("Kitchen")) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(40), told).await.expect("through it");
    assert_eq!(says(&there, "ann").unwrap().len(), 1, "one entry");
    assert_eq!(e.connect.play_on(None).await, Moved::Done);
    until("here again", || state(&there, "ann") == is(PLAY, LONG) && through().is_none_or(|o| o.name.is_none())).await;
}

// SHR-014 to SHR-016, 023, 024. Each is told as themselves.
#[tokio::test(flavor = "multi_thread")]
async fn it_stops_for_whoever_leaves_quits_or_comes_back_online() {
    let (mut s, there) = world().await;
    there.lock().unwrap().old = true;
    let old = |id: &str, comment: &str| List {
        id: id.into(),
        name: "Seidr: Listening".into(),
        owner: "ann".into(),
        comment: comment.into(),
        public: true,
    };
    let phone = format!(r#"{{"devices":{{"phone":{{"n":"Phone","k":"phone","u":{}}}}}}}"#, i64::MAX / 2);
    there.lock().unwrap().lists = vec![old("a", &phone), old("b", "")];
    let rig = Rig::new();
    let e = started(&rig);
    sign_in(&e, &s, "ann").await;
    play(&e, LONG);
    until("beside the phone, in the older list", || {
        says(&there, "ann").is_some_and(|d| d.len() == 2 && d[0].name == "Phone" && d[1].state == PLAY)
    })
    .await;
    let left = there.lock().unwrap().lists.iter().filter(|l| l.name == "Seidr: Listening").count();
    assert_eq!(left, 1);
    // It hasn't got the call: asked once, and rung instead.
    let rung = || s.asked().iter().filter(|a| a.what() == "setRating" && a.field("id").as_deref() == Some("a")).count();
    until("rung", || rung() == 1).await;
    e.queue.pause();
    until("rung again", || rung() == 2).await;
    assert_eq!(reports(&s).len(), 1);
    // The list's deleted meanwhile: made again.
    there.lock().unwrap().lists.clear();
    e.queue.play();
    until("made again", || state(&there, "ann") == is(PLAY, LONG)).await;
    s.down().await;
    e.queue.pause();
    until("noticed", || !e.status.online()).await;
    s.up().await;
    // Half a minute at worst: a server that fails once more just after it's back is only counted as back again then.
    let told = async {
        while state(&there, "ann") != is("pause", LONG) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(40), told).await.expect("told once it's back");
    sign_in(&e, &s, "bob").await;
    until("ann's stopped", || state(&there, "ann") == is(STOP, "")).await;
    assert_eq!(says(&there, "bob"), None);
    play(&e, LONG);
    until("bob's told", || state(&there, "bob") == is(PLAY, LONG)).await;
    tokio::task::block_in_place(|| drop(e));
    assert_eq!(state(&there, "bob"), is(STOP, ""));
}

// SHR-062. Going private is owed while the server can't be reached, and quitting doesn't settle it.
#[tokio::test(flavor = "multi_thread")]
async fn private_while_offline_and_quit_is_made_good_at_the_next_start() {
    let (s, there) = world().await;
    private_offline_and_quit(s, there).await;
}

/// Whatever's written to a listening list is taken in, and answered with `end`.
fn heard_but(there: &World, end: fn() -> Answer) -> impl Fn(&Asked) -> Answer + use<> {
    let t = there.clone();
    move |a| {
        let said = answer(a, &t);
        let is_it = |l: &List| Some(&l.id) == a.field("playlistId").as_ref() && l.name == "Seidr: Listening";
        if a.what() == "updatePlaylist" && t.lock().unwrap().lists.iter().any(is_it) { end() } else { said }
    }
}

/// The server took what it was told, but its answer never came: it's to be taken back all the same.
#[tokio::test(flavor = "multi_thread")]
async fn what_the_server_may_have_heard_is_made_good_too() {
    let (s, there) = world().await;
    s.answer(heard_but(&there, Answer::hang_up));
    private_offline_and_quit(s, there).await;
}

async fn private_offline_and_quit(mut s: Server, there: World) {
    let rig = Rig::new();
    let e = started(&rig);
    sign_in(&e, &s, "ann").await;
    play(&e, LONG);
    until("told", || state(&there, "ann") == is(PLAY, LONG)).await;
    s.down().await;
    e.listening.set_private(true);
    until("noticed", || !e.status.online()).await;
    tokio::task::block_in_place(|| drop(e));
    assert_eq!(state(&there, "ann"), is(PLAY, LONG), "nobody could be told");
    s.up().await;
    let e = started(&rig);
    until("gone", || says(&there, "ann").is_none()).await;
    until("the server's own list too", || reports(&s).last().is_some_and(|r| r == "stopped")).await;
    tokio::task::block_in_place(|| drop(e));
    // Once it's done it's done: a list that another of their devices makes later is left alone.
    let theirs = List {
        id: "later".into(),
        name: "Seidr: Listening".into(),
        owner: "ann".into(),
        comment: String::new(),
        public: true,
    };
    there.lock().unwrap().lists.push(theirs);
    let before = s.count("deletePlaylist");
    let _e = started(&rig);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(s.count("deletePlaylist"), before);
}

/// It's still waiting for the server's answer when they go private and quit.
#[tokio::test(flavor = "multi_thread")]
async fn private_and_quit_while_the_server_hangs_is_made_good_at_the_next_start() {
    let (s, there) = world().await;
    s.answer(heard_but(&there, Answer::hang));
    let rig = Rig::new();
    let e = started(&rig);
    sign_in(&e, &s, "ann").await;
    play(&e, LONG);
    until("heard", || state(&there, "ann") == is(PLAY, LONG)).await;
    e.listening.set_private(true);
    tokio::task::block_in_place(|| drop(e));
    let t = there.clone();
    s.answer(move |a| answer(a, &t));
    let _e = started(&rig);
    until("gone", || says(&there, "ann").is_none()).await;
}

// SHR-019, ACC-126.
#[tokio::test(flavor = "multi_thread")]
async fn a_kid_always_shares_and_the_guest_never() {
    let (s, there) = world().await;
    let rig = Rig::new();
    let e = started(&rig);
    let kid = Login { kid_of: Some("ann".into()), ..Login::new(s.url(), "kim", "pw") };
    // As it's added: under a grown-up, like a kid.
    let guest = Login { guest: true, kid_of: Some("ann".into()), ..Login::new(s.url(), "gus", "pw") };
    e.accounts.sign_in(kid, false).await.unwrap();
    e.listening.set_private(true);
    assert_eq!(*e.listening.private().borrow(), None);
    play(&e, LONG);
    until("the kid's told of", || state(&there, "kim") == is(PLAY, LONG)).await;
    e.accounts.sign_in(guest, false).await.unwrap();
    play(&e, LONG);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(*e.listening.private().borrow(), None);
    assert!(e.queue.shown().playing && says(&there, "gus").is_none());
    assert!(s.asked().iter().all(|a| a.what() != "reportPlayback" || a.field("u").unwrap() == "kim"));
}

// SHR-026 to SHR-033, ACC-118.
#[tokio::test(flavor = "multi_thread")]
async fn others_show_while_theyre_looked_at_and_a_kid_sees_who_but_not_what() {
    let (s, there) = world().await;
    let now = seidr_engine::clock::now_ms();
    let entry = format!(r#"{{"n":"Phone","k":"phone","s":"secret","st":"play","at":{now},"u":{}}}"#, now + 60_000);
    there.lock().unwrap().lists.push(List {
        id: "l".into(),
        name: "Seidr: Listening".into(),
        owner: "Ann".into(),
        comment: format!(r#"{{"devices":{{"phone":{entry}}}}}"#),
        public: true,
    });
    there.lock().unwrap().playing =
        r#"{"id":"x","title":"Known","username":"cat","playerName":"Feishin","minutesAgo":0,"duration":60}"#.into();
    let rig = Rig::new();
    let e = started(&rig);
    sign_in(&e, &s, "bob").await;
    let others = e.listening.others();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(others.borrow().listeners.is_empty() && s.count("getNowPlaying") == 0, "nobody's looking");
    let looking = e.listening.look();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(s.count("getNowPlaying"), 0, "the window's closed");
    e.live.look(true);
    until("both", || others.borrow().listeners.len() == 2).await;
    let titles = |o: &seidr_engine::listening::Others| -> Vec<String> {
        o.listeners.iter().filter_map(|l| o.song(l)).map(|s| s.title.clone()).collect()
    };
    assert!(titles(&others.borrow()).contains(&"Rude".into()));
    assert_eq!(others.borrow().from_album("al").len(), 1);
    let kid = Login { kid_of: Some("ann".into()), ..Login::new(s.url(), "kim", "pw") };
    e.accounts.sign_in(kid, false).await.unwrap();
    assert!(!titles(&others.borrow()).contains(&"Rude".into()));
    until("both again", || others.borrow().listeners.len() == 2).await;
    {
        let o = others.borrow();
        for song in o.listeners.iter().filter_map(|l| o.song(l)) {
            assert!(song.locked && song.cover_art.is_none() && song.album.is_none() && song.artist.is_none());
            assert!(song.title != "Rude" && song.title != "Known" && song.duration == 60, "{song:?}");
        }
        assert!(o.from_album("al").is_empty());
    }
    drop(looking);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let polled = s.count("getNowPlaying");
    tokio::time::sleep(Duration::from_millis(2000)).await;
    assert_eq!(s.count("getNowPlaying"), polled);
}
