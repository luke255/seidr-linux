//! One queue for each person, on two and three of their devices with a server between them (`own`).

use std::collections::BTreeMap;

use seidr_core::connect::message::Guest;
use seidr_core::listening::{StatusList, is_status_list};
use seidr_core::names;
use seidr_core::queue::Context;
use seidr_core::server::model::Playlist;
use seidr_core::share::{OwnNote, ShareOp};

use super::away::Moved;
use super::away_tests::{current, from, long, queued, sounds, timed, timely};
use super::tests::{Device, Sender, guest, set};
use super::*;
use crate::bus::Hook;
use crate::clock::now_ms;
use crate::testing::{Answer, Server, until};

/// A playlist there, whoever's it is.
#[derive(Clone, Debug, Default)]
pub(super) struct List {
    pub name: String,
    pub comment: String,
    pub owner: String,
    pub public: bool,
    /// Each a letter.
    pub songs: String,
}

/// By id.
pub(super) type Lists = Arc<Mutex<BTreeMap<String, List>>>;

pub(super) async fn server() -> (Server, Lists) {
    let lists: Lists = Arc::default();
    let (kept, made) = (lists.clone(), Mutex::new(0));
    let server = Server::start(move |a| {
        let mut lists = lock(&kept);
        let field = |name| a.field(name).unwrap_or_default();
        let user = field("u");
        let one = |id: &str, l: &List, whole: bool| {
            let song = |c: char| serde_json::json!({ "id": c.to_string(), "title": c.to_string(), "duration": 30 });
            let songs: Vec<_> = l.songs.chars().filter(|_| whole).map(song).collect();
            let at = "2026-01-01T00:00:00Z";
            serde_json::json!({ "id": id, "name": l.name, "comment": l.comment, "owner": l.owner, "public": l.public,
                "songCount": l.songs.len(), "duration": 0, "created": at, "changed": at, "entry": songs })
        };
        let seen = |l: &List| l.public || l.owner == user;
        match a.what() {
            "getPlaylists" => {
                let all: Vec<_> = lists.iter().filter(|(_, l)| seen(l)).map(|(id, l)| one(id, l, false)).collect();
                Answer::ok(&format!(r#""playlists":{}"#, serde_json::json!({ "playlist": all })))
            }
            "getPlaylist" => match lists.get(&field("id")).filter(|l| seen(l)) {
                Some(l) => {
                    let answer = Answer::ok(&format!(r#""playlist":{}"#, one(&field("id"), l, true)));
                    // Long enough that two devices on it which write it at once have both read it before either does.
                    let on_it = StatusList::from_comment(&l.comment).map_or(0, |l| l.devices.len());
                    let slow = is_status_list(&l.name) && on_it > 1;
                    if slow { answer.after(Duration::from_millis(60)) } else { answer }
                }
                None => Answer::refused(70, "Not there"),
            },
            "createPlaylist" => {
                *lock(&made) += 1;
                let (id, new) =
                    (format!("p{}", *lock(&made)), List { name: field("name"), owner: user, ..List::default() });
                lists.insert(id.clone(), new.clone());
                Answer::ok(&format!(r#""playlist":{}"#, one(&id, &new, true)))
            }
            "updatePlaylist" => match lists.get_mut(&field("playlistId")).filter(|l| l.owner == user) {
                Some(l) => {
                    if a.field("comment").is_some() {
                        l.comment = field("comment");
                    }
                    l.public = a.field("public").map_or(l.public, |p| p == "true");
                    Answer::ok("")
                }
                None => Answer::refused(70, "Not there"),
            },
            "deletePlaylist" => {
                lists.remove(&field("id"));
                Answer::ok("")
            }
            _ => long(a),
        }
    })
    .await;
    (server, lists)
}

fn notes(lists: &Lists) -> Vec<OwnNote> {
    let all = lock(lists);
    all.values().filter(|l| l.name == names::QUEUE).filter_map(|l| OwnNote::from_comment(&l.comment)).collect()
}

fn note_of(lists: &Lists, d: &Device) -> Option<OwnNote> {
    notes(lists).into_iter().find(|n| n.device == d.connect.id())
}

fn play(d: &Device, ids: &str) {
    assert!(d.queue.start(&from(ids), Some(0), &Context::default(), Some(false)));
}

/// Two of ann's, with `queue` playing on the first and the second being looked at.
async fn two(queue: &str) -> (Server, Lists, Device, Device) {
    let (server, lists) = server().await;
    let (a, b) = (timed("a"), timed("b"));
    a.sign_in(&server.url(), "ann").await;
    b.sign_in(&server.url(), "ann").await;
    play(&a, queue);
    until("written down", || note_of(&lists, &a).is_some_and(|n| n.hold.is_some_and(|h| h.state.play))).await;
    b.connect.look(true);
    until("shown there", || b.own.is_following() && queued(&b) == queue).await;
    (server, lists, a, b)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_thats_picked_up_shows_it_and_drives_it() {
    let (server, lists, a, b) = two("xyz").await;
    until("sounds there", || sounds(&a)).await;
    assert!(b.queue.shown().playing && !sounds(&b));
    assert_eq!(b.connect.plays_on().borrow().as_ref().map(|p| p.id.clone()), Some(a.connect.id().to_owned()));
    b.queue.next();
    until("skipped there", || current(&a) == "y").await;
    until("and shown", || current(&b) == "y" && !b.queue.player().is_behind()).await;
    b.queue.pause();
    until("paused there", || !sounds(&a)).await;
    b.queue.add(&from("w"));
    until("added there", || queued(&a).contains('w')).await;
    b.queue.set_shuffle(true);
    until("shuffled there", || a.queue.shown().queue.shuffle).await;
    until("the same order", || queued(&a) == queued(&b)).await;
    b.queue.play();
    until("plays there", || sounds(&a)).await;
    assert!(!sounds(&b));
    // Something new, for there.
    assert_eq!(b.own.asks_about().as_deref(), Some("a"));
    b.own.answered(false);
    assert_eq!(b.own.asks_about(), None);
    play(&b, "uv");
    // What was added by hand plays on in it.
    until("a new queue there", || queued(&a) == "uwv" && sounds(&a)).await;
    // Nobody but the two has written anything, one list each, and it's never one that anyone sees.
    assert_eq!(notes(&lists).len(), 2);
    let theirs: Vec<String> =
        lock(&lists).iter().filter(|(_, l)| l.name == names::QUEUE).map(|(id, _)| id.clone()).collect();
    let public = server.asked().iter().any(|q| {
        let is_one = q.field("playlistId").is_some_and(|id| theirs.contains(&id));
        q.what() == "updatePlaylist" && is_one && q.field("public").is_some_and(|p| p != "false")
    });
    assert!(!public);
}

#[tokio::test(flavor = "multi_thread")]
async fn it_comes_here_from_where_it_was_and_stops_there() {
    let (_server, lists, a, b) = two("xyz").await;
    a.queue.seek(12.0);
    until("there", || b.queue.spot().is_some_and(|s| s.at >= 12.0)).await;
    assert_eq!(b.connect.play_on(None).await, Moved::Done);
    until("plays here", || sounds(&b) && !b.own.is_following()).await;
    assert_eq!((queued(&b), current(&b)), ("xyz".into(), "x".into()));
    assert!(b.queue.spot().is_some_and(|s| s.at >= 12.0));
    until("stops there", || !sounds(&a)).await;
    until("one that counts", || note_of(&lists, &a).is_none_or(|n| n.hold.is_none())).await;
    // It stays that way.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(sounds(&b) && !sounds(&a));
    // Picked up again, the first one shows it.
    a.connect.look(true);
    until("shown on the first", || a.own.is_following() && queued(&a) == "xyz").await;
    assert!(!sounds(&a));
}

#[tokio::test(flavor = "multi_thread")]
async fn whats_played_here_instead_leaves_the_last_queue_to_go_back_to() {
    let (server, _lists) = server().await;
    let (a, b) = (timed("a"), timed("b"));
    b.sign_in(&server.url(), "ann").await;
    play(&b, "uvw");
    until("plays", || sounds(&b)).await;
    b.queue.next();
    until("second", || current(&b) == "v").await;
    b.queue.pause();
    a.sign_in(&server.url(), "ann").await;
    until("silent", || !sounds(&b)).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    play(&a, "xyz");
    b.connect.look(true);
    until("shown there", || b.own.is_following() && queued(&b) == "xyz").await;
    assert!(!*b.own.has_earlier().borrow());
    assert_eq!(b.connect.play_on(None).await, Moved::Done);
    until("here", || sounds(&b) && queued(&b) == "xyz").await;
    assert!(*b.own.has_earlier().borrow());
    b.own.play_earlier();
    until("the one before", || queued(&b) == "uvw" && current(&b) == "v" && sounds(&b)).await;
    // And the other way round.
    b.own.play_earlier();
    until("and back", || queued(&b) == "xyz" && sounds(&b)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_nobodys_looking_at_only_stops() {
    let (server, _lists) = server().await;
    let (a, b) = (timed("a"), timed("b"));
    a.sign_in(&server.url(), "ann").await;
    b.sign_in(&server.url(), "ann").await;
    play(&a, "xyz");
    until("plays", || sounds(&a)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    play(&b, "uv");
    until("plays on the other, and only there", || sounds(&b) && !sounds(&a)).await;
    // Its own queue's still there.
    assert!(!a.own.is_following());
    assert_eq!(queued(&a), "xyz");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_is_played_from_a_device_thats_gone() {
    let (_server, lists, a, b) = two("xyz").await;
    a.queue.next();
    until("second", || current(&b) == "y").await;
    drop(a);
    until("its last word", || notes(&lists).iter().any(|n| n.hold.as_ref().is_some_and(|h| !h.state.play))).await;
    until("copied", || !b.own.is_following() && queued(&b) == "xyz").await;
    assert_eq!(current(&b), "y");
    assert!(!sounds(&b));
    b.queue.play();
    until("played here", || sounds(&b)).await;
    until("and it's this one's", || note_of(&lists, &b).is_some_and(|n| n.hold.is_some_and(|h| h.state.play))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn switched_off_its_queue_is_its_own() {
    let (_server, lists, a, b) = two("xyz").await;
    b.own.set_on(false);
    until("its own", || !b.own.is_following() && queued(&b).is_empty()).await;
    until("says nothing", || note_of(&lists, &b).is_none()).await;
    play(&b, "uv");
    until("plays", || sounds(&b)).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(sounds(&a) && sounds(&b));
    assert!(note_of(&lists, &b).is_none());
    let b = timely(b.restarts("b").await);
    assert!(!b.own.is_on());
}

// The sender checks: what's kept from this device is never asked for.
#[tokio::test(flavor = "multi_thread")]
async fn what_may_not_play_isnt_sent_to_it() {
    let (_server, _lists, a, b) = two("xyz").await;
    b.queue.set_blocked(Some(Arc::new(|s: &str| s == "q")));
    b.own.answered(false);
    play(&b, "qr");
    until("a new queue", || queued(&a) == "r").await;
    b.queue.add(&from("qw"));
    until("the other one's added", || queued(&a) == "rw").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sent_to_a_third_it_answers_and_is_shown_by_both() {
    let (_server, _lists, a, b) = two("xyz").await;
    let c = timed("c");
    let to = b.sees(&c).await;
    assert_eq!(b.connect.play_on(Some(to)).await, Moved::Done);
    until("plays there, and nowhere else", || sounds(&c) && !sounds(&a) && !sounds(&b)).await;
    assert_eq!(queued(&c), "xyz");
    a.connect.look(true);
    until("shown on the first", || a.own.is_following() && queued(&a) == "xyz").await;
    a.queue.next();
    until("driven from it", || current(&c) == "y").await;
    until("and seen by who sent it", || current(&b) == "y").await;
    // Brought back by the first: the one that played it is let go.
    assert_eq!(a.connect.play_on(None).await, Moved::Done);
    until("only on the first", || sounds(&a) && !sounds(&c) && !sounds(&b)).await;
    c.left().await;
}

// CON-143's own half: a Cast device can't answer for a queue, so whoever sent it there does.
#[tokio::test(flavor = "multi_thread")]
async fn on_a_speaker_the_device_that_sent_it_still_answers() {
    let (_server, lists, a, b) = two("xyz").await;
    let p = crate::cast::pretend::Pretend::start(1.0).await;
    a.connect.meet_speaker(p.found("k", "Kitchen", ("Nest Mini", "2052")));
    let kitchen = a.connect.devices().borrow().iter().find(|p| p.cast).cloned().expect("listed");
    assert_eq!(a.connect.play_on(Some(kitchen)).await, Moved::Done);
    until("there", || p.state() == "PLAYING" && !sounds(&a) && !sounds(&b)).await;
    let through = || note_of(&lists, &a)?.hold?.through;
    until("said, with nothing of where it is", || {
        through().is_some_and(|t| t.name == "Kitchen" && t.hosts.is_empty() && t.port == 0)
    })
    .await;
    assert!(b.own.is_following());
    b.queue.next();
    until("driven from the other", || p.songs().starts_with('y')).await;
    until("and seen there", || current(&b) == "y" && b.queue.shown().playing).await;
    // Taken by the other, the speaker's let go of.
    assert_eq!(b.connect.play_on(None).await, Moved::Done);
    until("only here", || sounds(&b) && !p.is_running() && !sounds(&a)).await;
}

/// Its queue may be a moment behind whose it is, and till then the last device's is all there is to read.
#[tokio::test(flavor = "multi_thread")]
async fn one_whose_queue_is_on_its_way_doesnt_give_way() {
    let (server, _lists, a, b) = two("xyz").await;
    let c = timed("c");
    let mut sent = Sender::call(&b, &b.sees(&c).await, guest(&server.url(), "ann", "s")).await;
    c.visits().await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(c.connect.visit().borrow().is_some());
    sent.ask(set(&["u", "v"], true)).await;
    until("plays there, and nowhere else", || sounds(&c) && !sounds(&a) && !sounds(&b)).await;
    assert_eq!(queued(&c), "uv");
}

/// Somebody signed out of it plays for ann, and whatever has it look at the server's lists, her queue hears what they say.
// SHR-166
#[tokio::test(flavor = "multi_thread")]
async fn one_that_plays_for_somebody_hears_every_listing() {
    #[derive(Default)]
    struct Heard(Mutex<Vec<Who>>);
    impl Hook for Heard {
        fn listed(&self, who: &Who, _: &[Playlist]) {
            lock(&self.0).push(who.clone());
        }
    }
    let (server, _lists) = server().await;
    let (a, b) = (timed("a"), timed("b"));
    a.sign_in(&server.url(), "ann").await;
    let mut line = Sender::call(&a, &a.sees(&b).await, guest(&server.url(), "ann", "s")).await;
    line.ask(set(&["x"], true)).await;
    let heard = Arc::new(Heard::default());
    b.bus.hook(heard.clone());
    b.listing.refresh().await.expect("listed");
    // Or a newer one, which this one gives way to.
    let theirs = |who: &Who| who.id().is_none() && who.login.username == "ann";
    until("heard", || lock(&heard.0).iter().any(theirs)).await;
}

/// The device that sent it let go of the queue, which the one that plays it may not have heard: its last note says it plays.
// SHR-164
#[tokio::test(flavor = "multi_thread")]
async fn a_pause_is_only_a_pause_where_the_music_was_sent() {
    let (server, lists) = server().await;
    let (a, b) = (timed("a"), timed("b"));
    a.sign_in(&server.url(), "ann").await;
    let to = a.sees(&b).await;
    play(&a, "xyz");
    let playing = || note_of(&lists, &a).filter(|n| n.hold.as_ref().is_some_and(|h| h.state.play));
    until("written down", || playing().is_some()).await;
    let old = playing().expect("one");
    assert_eq!(a.connect.play_on(Some(to)).await, Moved::Done);
    until("plays there", || sounds(&b) && !sounds(&a)).await;
    until("let go of", || note_of(&lists, &a).is_none_or(|n| n.hold.is_none())).await;
    for _ in 0..3 {
        b.own.heard_directly(OwnNote { rev: now_ms() + 60_000, ..old.clone() });
        a.queue.pause();
        until("paused there", || !sounds(&b)).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(b.connect.visit().borrow().is_some() && a.connect.plays_on().borrow().is_some(), "still there");
        assert!(!sounds(&a) && !sounds(&b), "and paused");
        a.queue.play();
        until("plays there again", || sounds(&b) && !sounds(&a)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn their_own_music_sent_to_a_device_in_use_puts_nobody_away() {
    let (server, lists, a, b) = two("xyz").await;
    let in_use = |d: &Device| d.accounts.watch().borrow().stage == crate::accounts::Stage::App;
    // What was here before is there to go back to.
    b.own.step_away();
    b.connect.look(false);
    play(&b, "w");
    // Played again at once, each time, while it may still be giving way.
    until("the first gives way", || !sounds(&a) && sounds(&b)).await;
    play(&a, "xyz");
    until("and the other", || sounds(&a) && !sounds(&b)).await;

    let to = a.sees(&b).await;
    assert_eq!(a.connect.play_on(Some(to)).await, Moved::Done);
    until("plays there", || sounds(&b) && !sounds(&a)).await;
    assert!(in_use(&b) && b.in_use().borrow().account.is_some() && b.connect.visit().borrow().is_none());
    assert_eq!((queued(&b).as_str(), *b.own.has_earlier().borrow()), ("xyz", true));
    until("it's that one's to answer for", || note_of(&lists, &b).is_some_and(|n| n.hold.is_some())).await;
    until("and not this one's", || note_of(&lists, &a).is_none_or(|n| n.hold.is_none())).await;

    // Still driven from where it was sent, and from here, with nothing asked.
    a.queue.next();
    until("skipped there", || current(&b) == "y" && current(&a) == "y").await;
    a.queue.pause();
    until("paused there", || !sounds(&b)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(a.connect.plays_on().borrow().is_some(), "and that's all");
    assert_eq!(b.own.asks_about(), None);
    play(&b, "vw");
    until("something else, played there", || sounds(&b) && queued(&a) == "vw").await;
    assert!(!sounds(&a));

    // It comes back, and leaves the device as it was: theirs, with their queue.
    assert_eq!(a.connect.play_on(None).await, Moved::Done);
    until("plays here again", || sounds(&a) && !sounds(&b)).await;
    until("over there", || !b.connect.was_sent()).await;
    assert!(in_use(&b) && queued(&b) == "vw" && queued(&a) == "vw");
    drop(server);
}

#[tokio::test(flavor = "multi_thread")]
async fn sent_back_and_forth_it_plays_in_one_place() {
    let (_server, _lists, a, b) = two("xyz").await;
    for _ in 0..3 {
        let to = a.sees(&b).await;
        assert_eq!(a.connect.play_on(Some(to)).await, Moved::Done);
        until("plays on b", || sounds(&b) && !sounds(&a) && b.connect.was_sent()).await;
        // Whoever has it sends it to the one that controls it.
        let to = b.sees(&a).await;
        assert_eq!(b.connect.play_on(Some(to)).await, Moved::Done);
        until("plays on a", || sounds(&a) && !sounds(&b) && a.connect.was_sent()).await;
        until("a's lets go of b's", || a.connect.plays_on().borrow().is_none() && !b.connect.was_sent()).await;
        assert_eq!((queued(&a).as_str(), queued(&b).as_str()), ("xyz", "xyz"));
        // From a's own, so it's a's to send.
        a.connect.end_visit().await;
        until("b hears", || b.connect.plays_on().borrow().as_ref().is_none_or(|p| p.id == a.connect.id())).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guests_music_that_anyone_may_join_is_nobodys_queue() {
    let (server, lists) = server().await;
    let (a, b) = (timed("a"), timed("b"));
    a.sign_in(&server.url(), "ann").await;
    let to = a.sees(&b).await;
    let open = Guest { open: true, ..guest(&server.url(), "ann", "s") };
    let mut line = Sender::call(&a, &to, open).await;
    line.ask(set(&["x", "y"], true)).await;
    until("plays", || sounds(&b)).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(notes(&lists).is_empty());
    drop(line);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_skip_from_two_devices_is_one() {
    let (_server, _lists, a, _b) = two("xyz").await;
    let key = a.queue.shown().queue.current().map(|e| e.key.clone());
    a.queue.carry_out(ShareOp::Skip { next: true, from: key.clone() }, None);
    a.queue.carry_out(ShareOp::Skip { next: true, from: key }, None);
    assert_eq!(current(&a), "y");
}

#[tokio::test(flavor = "multi_thread")]
async fn paused_there_and_not_answering_it_plays_here() {
    let (_server, _lists, a, b) = two("xyz").await;
    a.queue.next();
    a.queue.pause();
    until("paused", || !b.queue.shown().playing && current(&b) == "y").await;
    // It's there as far as anyone knows, and does nothing.
    a.own.stop_listening();
    b.queue.play();
    until("here", || sounds(&b) && !b.own.is_following()).await;
    assert_eq!((queued(&b), current(&b)), ("xyz".into(), "y".into()));
    assert!(b.connect.messages().borrow().starts_with("OwnNoAnswer"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_song_thats_shown_on_two_counts_once() {
    let (server, _lists, a, b) = two("xyz").await;
    until("sounds", || sounds(&a)).await;
    for _ in 0..100 {
        a.paper.go_on(0.2);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Looked at again before the clock says it's time.
    b.queue.pause();
    until("paused", || !sounds(&a)).await;
    let counted = || {
        let is = |q: &&crate::testing::Asked| {
            q.what() == "scrobble"
                && q.field("id").as_deref() == Some("x")
                && q.field("submission").as_deref() != Some("false")
        };
        server.asked().iter().filter(is).count()
    };
    until("counted", || counted() > 0).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(counted(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn started_again_its_queue_is_there_to_copy_and_theres_one_list() {
    let (_server, lists, a, b) = two("xyz").await;
    b.connect.look(false);
    b.own.set_on(false);
    a.queue.pause();
    until("written down", || note_of(&lists, &a).is_some_and(|n| n.hold.is_some_and(|h| !h.state.play))).await;
    // As if it had been killed twice.
    let left = lock(&lists).values().find(|l| l.name == names::QUEUE).cloned().expect("a list");
    lock(&lists).insert("p99".into(), left);
    let a = timely(a.restarts("a").await);
    let mine = || notes(&lists).iter().filter(|n| n.device == a.connect.id()).count();
    until("one list", || mine() == 1).await;
    until("its place", || note_of(&lists, &a).and_then(|n| n.hold).is_some_and(|h| h.until < clock::now_ms())).await;
    let hold = note_of(&lists, &a).and_then(|n| n.hold).expect("a queue");
    assert_eq!((hold.state.playback, hold.state.play, hold.state.duration_ms), (3, false, 30_000));
    b.own.set_on(true);
    b.connect.look(true);
    until("copied", || queued(&b) == "xyz").await;
    assert!(!b.own.is_following() && !sounds(&b));
    // Nothing's lost, and nothing's written twice.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!((queued(&a), mine(), note_of(&lists, &b).is_none()), ("xyz".into(), 1, true));
}

#[tokio::test(flavor = "multi_thread")]
async fn another_persons_is_never_shown() {
    let (server, lists, a, b) = two("xyz").await;
    b.sign_in(&server.url(), "bob").await;
    until("theirs", || !b.own.is_following() && queued(&b).is_empty()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!((queued(&b).as_str(), b.connect.plays_on().borrow().is_none()), ("", true));
    assert!(note_of(&lists, &b).is_none());
    until("undisturbed", || sounds(&a)).await;
}
