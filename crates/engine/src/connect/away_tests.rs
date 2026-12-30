//! Playing on another device, with a second and a third engine as the others.

use std::collections::HashSet;

use seidr_core::connect::message::{Guest, QueueEntry, READY, State};
use seidr_core::connect::{RemoteOp, Takes};
use seidr_core::queue::Context;
use seidr_core::server::model::Song;

use super::away::Moved;
use super::tests::{Device, answer, device, silence};
use super::*;
use crate::queue::Whose;
use crate::remote::Remote;
use crate::sound::Player;
use crate::testing::{Answer, Asked, Server, until};

pub(super) fn from(ids: &str) -> Vec<Song> {
    let song = |c: char| serde_json::json!({ "id": c.to_string(), "title": c.to_string(), "duration": 30 });
    ids.chars().map(|c| serde_json::from_value(song(c)).expect("a song")).collect()
}

pub(super) fn long(a: &Asked) -> Answer {
    match (a.what(), answer(a)) {
        ("stream" | "download", _) => Answer::new(200, "audio/wav", silence(30)),
        (_, answer) => answer,
    }
}

/// One whose sound goes by as it would.
pub(super) fn timely(d: Device) -> Device {
    let paper = d.paper.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(20)).await;
            paper.go_on(0.02);
        }
    });
    d
}

pub(super) fn timed(name: &str) -> Device {
    timely(device(name))
}

pub(super) fn queued(e: &Device) -> String {
    e.queue.shown().queue.entries().iter().map(|e| e.song_id.as_str()).collect()
}

pub(super) fn current(e: &Device) -> String {
    e.queue.shown().queue.current().map(|e| e.song_id.clone()).unwrap_or_default()
}

/// Its own player's making sound, or would.
pub(super) fn sounds(e: &Device) -> bool {
    e.connect.p.sound.now().borrow().playing
}

/// A server, one that's signed in with `queue` playing, and another it can play on.
async fn two(queue: &str) -> (Server, Device, Device, Peer) {
    let server = Server::start(long).await;
    let (a, b) = (timed("a"), timed("b"));
    a.sign_in(&server.url(), "ann").await;
    let peer = a.sees(&b).await;
    assert!(a.queue.start(&from(queue), Some(0), &Context::default(), Some(false)));
    until("playing", || a.queue.shown().playing).await;
    (server, a, b, peer)
}

/// Both have the same queue, at the same song.
pub(super) async fn agree(what: &str, a: &Device, b: &Device) {
    until(what, || queued(a) == queued(b) && current(a) == current(b) && !a.queue.player().is_behind()).await;
}

// CON-029, CON-040, CON-041, CON-046
#[tokio::test(flavor = "multi_thread")]
async fn the_music_goes_there_and_comes_back() {
    let (_server, a, b, peer) = two("xyz").await;
    a.queue.seek(10.0);
    until("there", || a.queue.spot().is_some_and(|s| s.at >= 10.0)).await;
    assert_eq!(a.connect.play_on(Some(peer.clone())).await, Moved::Done);
    assert_eq!(a.connect.plays_on().borrow().as_ref().map(|p| p.id.clone()), Some(peer.id.clone()));
    until("silent here", || !sounds(&a)).await;
    agree("sent", &a, &b).await;
    assert_eq!(queued(&b), "xyz");
    until("it plays there", || sounds(&b) && a.queue.shown().playing).await;
    assert!(b.queue.spot().expect("one").at >= 9.9);
    // It's asked for things, and says what it does by itself.
    a.queue.next();
    until("shown at once", || current(&a) == "y").await;
    agree("the next one", &a, &b).await;
    b.queue.next();
    until("told of it", || current(&a) == "z").await;
    let keys: Vec<_> = a.queue.shown().queue.entries().iter().map(|e| e.key.clone()).collect();
    a.queue.shift(&keys[0], Some(&keys[2]));
    a.queue.remove(&keys[1]);
    a.queue.add(&from("w"));
    let meant = queued(&a);
    agree("as it was asked", &a, &b).await;
    assert_eq!(queued(&a), meant);
    assert_eq!(current(&b), "z");
    a.queue.pause();
    until("paused there", || !b.queue.shown().playing).await;
    a.queue.play();
    until("and not", || b.queue.shown().playing).await;
    // Once more is nothing.
    assert_eq!(a.connect.play_on(Some(peer)).await, Moved::Done);
    a.queue.seek(20.0);
    until("there", || a.queue.shown().playing && b.queue.spot().is_some_and(|s| s.at >= 20.0)).await;
    assert_eq!(a.connect.play_on(None).await, Moved::Done);
    assert!(a.connect.plays_on().borrow().is_none());
    b.left().await;
    assert!(!sounds(&b));
    until("here again", || sounds(&a)).await;
    assert_eq!((queued(&a), current(&a)), (meant, "z".into()));
    assert!(a.queue.spot().expect("one").at >= 19.9);
}

// CON-047
#[tokio::test(flavor = "multi_thread")]
async fn from_one_device_to_another() {
    let (_server, a, b, to_b) = two("xyz").await;
    let c = timed("c");
    let to_c = a.sees(&c).await;
    assert_eq!(a.connect.play_on(Some(to_b)).await, Moved::Done);
    a.queue.next();
    until("shown", || current(&a) == "y").await;
    agree("there", &a, &b).await;
    assert_eq!(a.connect.play_on(Some(to_c)).await, Moved::Done);
    b.left().await;
    agree("on the third", &a, &c).await;
    assert_eq!((queued(&c), current(&c)), ("xyz".into(), "y".into()));
    until("only it plays", || sounds(&c) && !sounds(&a) && !sounds(&b)).await;
    // Signing out takes it back first, paused.
    a.connect.leave(&a.in_use().borrow().account.clone().expect("ann")).await;
    c.left().await;
    assert_eq!((queued(&a), current(&a), sounds(&a)), ("xyz".into(), "y".into(), false));
}

// CON-052, CON-055
#[tokio::test(flavor = "multi_thread")]
async fn it_goes_back_to_a_line_thats_lost() {
    let (_server, a, b, peer) = two("xyz").await;
    assert_eq!(a.connect.play_on(Some(peer)).await, Moved::Done);
    agree("there", &a, &b).await;
    a.connect.cut_off();
    // Asked for with nobody to hear it, a pause still counts later. What it was doing there goes on.
    a.queue.pause();
    until("paused once it's back", || !b.queue.shown().playing && !a.queue.shown().playing).await;
    assert!(b.connect.visit().borrow().is_some() && a.connect.plays_on().borrow().is_some());
    a.queue.next();
    until("shown", || current(&a) == "y").await;
    agree("it's driven again", &a, &b).await;
    // Someone there has had enough.
    b.connect.disconnect();
    until("told", || a.connect.plays_on().borrow().is_none()).await;
    // Said a moment after the queue's back.
    until("why", || a.connect.messages().borrow().starts_with("Disconnected")).await;
    assert_eq!((queued(&a), current(&a), a.queue.shown().playing), ("xyz".into(), "y".into(), false));
}

// CON-053, CON-054
#[tokio::test(flavor = "multi_thread")]
async fn with_nobody_answering_the_queue_is_here() {
    let (_server, a, b, peer) = two("xyz").await;
    assert_eq!(a.connect.play_on(Some(peer.clone())).await, Moved::Done);
    agree("there", &a, &b).await;
    drop(b);
    // Nobody's looking, so it's tried on and on.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(a.connect.plays_on().borrow().is_some());
    a.connect.look(true);
    until("given up", || a.connect.plays_on().borrow().is_none()).await;
    assert!(a.connect.messages().borrow().starts_with("LostConnection"));
    assert_eq!((queued(&a), a.queue.shown().playing), ("xyz".into(), false));
    let not = a.connect.play_on(Some(peer)).await;
    assert!(matches!(&not, Moved::Not(Some(why)) if why.starts_with("Unreachable")), "{not:?}");
    assert_eq!((queued(&a), a.connect.connecting().borrow().clone()), ("xyz".into(), None));
}

// CON-056, CON-057
#[tokio::test(flavor = "multi_thread")]
async fn it_plays_on_when_seidr_quits_here() {
    let (_server, a, b, peer) = two("xyz").await;
    assert_eq!(a.connect.play_on(Some(peer.clone())).await, Moved::Done);
    a.queue.next();
    until("shown", || current(&a) == "y").await;
    agree("there", &a, &b).await;
    let a = timely(a.restarts("a").await);
    assert!(b.queue.shown().playing && b.connect.visit().borrow().is_some());
    a.connect.meet(&b.connect);
    until("picked up", || a.connect.plays_on().borrow().is_some()).await;
    agree("as it was", &a, &b).await;
    assert_eq!((current(&a), sounds(&a)), ("y".into(), false));
    // Its own waits in its file all the while, and it's one queue again after.
    assert_eq!(a.connect.play_on(None).await, Moved::Done);
    assert_eq!((queued(&a), current(&a)), ("xyz".into(), "y".into()));
    b.left().await;
    let a = timely(a.restarts("a").await);
    until("kept", || queued(&a) == "xyz").await;
    assert!(a.connect.plays_on().borrow().is_none());
}

// CON-033, CON-034, CON-059
#[tokio::test(flavor = "multi_thread")]
async fn what_may_not_play_here_isnt_sent() {
    let (_server, a, b, peer) = two("xyz").await;
    let out: Arc<Mutex<HashSet<String>>> = Arc::default();
    let block = |ids: &str| {
        *lock(&out) = ids.chars().map(String::from).collect();
        let out = out.clone();
        a.queue.set_blocked(Some(Arc::new(move |s: &str| lock(&out).contains(s))));
    };
    block("x");
    assert_eq!(a.connect.play_on(Some(peer)).await, Moved::Done);
    agree("there", &a, &b).await;
    assert_eq!(queued(&b), "yz");
    // It changes while it plays there.
    block("y");
    until("y's gone and x is back", || queued(&b) == "xz" && queued(&a) == "xz").await;
    assert!(a.queue.start(&from("yxw"), Some(0), &Context::default(), None));
    until("not even started with", || queued(&b) == "xw" && current(&b) == "x").await;
    a.queue.add(&from("yv"));
    until("nor added", || queued(&b).contains('v')).await;
    assert!(!queued(&b).contains('y'));
    // Whatever way it's put there, it's taken out.
    b.queue.add(&from("y"));
    until("taken out", || queued(&b).contains('v') && !queued(&b).contains('y') && !queued(&a).contains('y')).await;
    // The checks themselves, whatever the queue did.
    let entry = |id: &str| seidr_core::connect::QueueEntry::new(format!("{id}|1"), id, id);
    let set = |ids: &str, index, position_ms| RemoteOp::SetQueue {
        entries: ids.chars().map(|c| entry(&c.to_string())).collect(),
        index,
        position_ms,
        play: Some(true),
        shuffle: None,
        repeat: None,
    };
    assert_eq!(a.connect.checked(set("ayb", 1, 5000)), Some(set("ab", 1, 0)));
    assert_eq!(a.connect.checked(set("yab", 2, 5000)), Some(set("ab", 1, 5000)));
    assert_eq!(a.connect.checked(set("aby", 2, 5000)), Some(set("ab", 0, 0)));
    assert_eq!(a.connect.checked(set("yy", 0, 0)), None);
    assert_eq!(a.connect.checked(RemoteOp::Add { index: 0, entries: vec![entry("y")] }), None);
}

/// The key `a` knows `peer` by.
pub(super) fn key_of(a: &Device, peer: &Peer) -> Option<String> {
    a.prefs.get(Store::Device, &Connect::host_key_name(peer))
}

/// Says whether the next code matches.
async fn compares(a: &Device, yes: bool) {
    until("asked", || a.connect.check().borrow().is_some()).await;
    a.connect.check().borrow().as_ref().expect("asked").answer.give(yes);
}

// CON-164
#[tokio::test(flavor = "multi_thread")]
async fn one_that_poses_as_her_own_device_is_sent_nothing() {
    let server = Server::start(long).await;
    let (a, b) = (timed("a"), timed("b"));
    a.sign_in(&server.url(), "ann").await;
    b.sign_in(&server.url(), "ann").await;
    let peer = a.finds(&b).await;
    assert!(!peer.guest && key_of(&a, &peer).is_none());
    assert!(a.queue.start(&from("xyz"), Some(0), &Context::default(), Some(false)));
    // Nothing's asked: it has shown it knows the account.
    assert_eq!(a.connect.play_on(Some(peer.clone())).await, Moved::Done);
    agree("there", &a, &b).await;
    until("its key's known", || key_of(&a, &peer).is_some()).await;
    let known = key_of(&a, &peer);
    let poser = device("poser").poses_as(&b).await;
    poser.ready().await;
    for met in [true, false] {
        if !met {
            a.prefs.set(Store::Device, &Connect::host_key_name(&peer), None);
        }
        a.connect.meet(&poser.connect);
        a.connect.cut_off();
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(poser.connect.visit().borrow().is_none(), "sent the login, met: {met}");
        assert!(a.connect.plays_on().borrow().is_some(), "taken for over, met: {met}");
        // The real one again, with nobody asked.
        a.connect.meet(&b.connect);
        a.connect.look(true);
        a.queue.next();
        agree("driven again", &a, &b).await;
        assert!(a.connect.check().borrow().is_none());
        a.connect.look(false);
    }
    // Nor when it's picked, unless somebody says its code is right.
    a.prefs.set(Store::Device, &Connect::host_key_name(&peer), known.as_deref());
    assert_eq!(a.connect.play_on(None).await, Moved::Done);
    let posing = a.finds(&poser).await;
    let (moved, ()) = tokio::join!(a.connect.play_on(Some(posing)), compares(&a, false));
    assert_eq!(moved, Moved::Not(None));
    assert!(poser.connect.visit().borrow().is_none() && key_of(&a, &peer) == known);
}

// CON-066
#[tokio::test(flavor = "multi_thread")]
async fn one_never_met_is_trusted_when_its_picked_and_known_from_then() {
    let server = Server::start(long).await;
    let (a, b) = (timed("a"), timed("b"));
    a.sign_in(&server.url(), "ann").await;
    let peer = a.finds(&b).await;
    assert!(peer.guest && a.queue.start(&from("xyz"), Some(0), &Context::default(), Some(false)));
    // Not by anything that happens by itself.
    let e = a.connect.dial(&peer, false, None, false).await.err().expect("refused");
    assert!(matches!(e, Trouble::KeyUnknown) && key_of(&a, &peer).is_none(), "{e:?}");
    assert_eq!(a.connect.play_on(Some(peer.clone())).await, Moved::Done);
    let known = key_of(&a, &peer);
    assert!(known.is_some());
    assert_eq!(a.connect.play_on(None).await, Moved::Done);
    b.left().await;
    // Another with its id isn't it.
    let poser = device("poser").poses_as(&b).await;
    let posing = a.finds(&poser).await;
    let (moved, ()) = tokio::join!(a.connect.play_on(Some(posing)), compares(&a, false));
    assert_eq!(moved, Moved::Not(None));
    assert!(poser.connect.visit().borrow().is_none() && key_of(&a, &peer) == known);
    let peer = a.finds(&b).await;
    assert_eq!(a.connect.play_on(Some(peer)).await, Moved::Done);
}

/// What a device that's called is asked to play, answered as if it did.
async fn asked_to_play(calls: &tokio::net::TcpListener) -> (Guest, Mouth, Ear) {
    let takes = Takes::network(None, true, Box::new(|_| None));
    let identity = Identity::new(&[7; 32]).expect("a key");
    let (stream, _) = calls.accept().await.expect("called");
    let (mut mouth, mut ear, _) = shake(stream, Handshake::answer(takes, identity, random())).await.expect("in");
    let Ok(Message::Hello(hello)) = ear.next().await else { panic!("no hello") };
    mouth.say(&Message::Hello(Hello { id: "tv".into(), name: "tv".into(), ..hello })).await.expect("said");
    let Ok(Message::Guest(guest)) = ear.next().await else { panic!("nothing to play") };
    let state = State { session: Some(guest.session.clone()), ..State::default() };
    mouth.say(&Message::State(Box::new(state))).await.expect("said");
    (*guest, mouth, ear)
}

/// It has it already, and whoever answers now may not be who did then.
// CON-164
#[tokio::test(flavor = "multi_thread")]
async fn a_login_isnt_sent_again_to_come_back() {
    let server = Server::start(long).await;
    let a = timed("a");
    a.sign_in(&server.url(), "ann").await;
    a.ready().await;
    let calls = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let txt = [("id", "tv"), ("n", "tv"), ("g", "1")].map(|(k, v)| (k.to_owned(), v.to_owned())).into();
    let at = vec![std::net::Ipv4Addr::LOCALHOST.into()];
    a.connect.hear(
        &a.connect.found,
        Heard::Is("tv".into(), Found { txt, addresses: at, port: calls.local_addr().expect("one").port() }, vec![]),
    );
    let peer = a.connect.devices().borrow().first().cloned().expect("listed");
    assert!(a.queue.start(&from("xyz"), Some(0), &Context::default(), Some(false)));
    let (moved, (first, ..)) = tokio::join!(a.connect.play_on(Some(peer)), async {
        let (first, mouth, ear) = asked_to_play(&calls).await;
        // The line stays up until it's moved.
        until("moved", || a.connect.plays_on().borrow().is_some()).await;
        (first, mouth, ear)
    });
    assert_eq!((moved, first.password.clone(), first.resume), (Moved::Done, Password::new("right"), false));
    let (again, ..) = tokio::time::timeout(Duration::from_secs(5), asked_to_play(&calls)).await.expect("called again");
    let expected = Guest { session: first.session, resume: true, private: first.private, ..Guest::default() };
    assert_eq!(again, expected);
}

/// Whoever changes the queue next may be the first to see that the other device has gone on.
// CON-049
#[tokio::test(flavor = "multi_thread")]
async fn what_it_has_gone_on_to_is_shown_whoever_sees_it_first() {
    let a = device("a");
    let ids: String = ('a'..='z').collect();
    let entry = |id: char| QueueEntry { duration: 100, ..QueueEntry::new(format!("{id}|1"), id, id) };
    let said = State {
        queue: Some(ids.chars().map(entry).collect()),
        play_when_ready: true,
        playback_state: READY,
        ..State::default()
    };
    let remote = Arc::new(Remote::new(Box::new(|_, _| Some(1)), Duration::from_secs(60), false));
    remote.heard(said);
    a.queue.go_away(remote.clone(), remote.as_said(), Whose::Own);
    for id in ids.chars().skip(1) {
        remote.next();
        // Nothing to take out.
        assert!(!a.queue.remove("none"));
        until("shown", || current(&a) == id.to_string()).await;
    }
}

/// Its advert may be a while coming, and it's gone back to before that.
#[tokio::test(flavor = "multi_thread")]
async fn whether_it_calls_back_is_known_after_a_restart() {
    let (_server, a, b, peer) = two("xyz").await;
    assert_eq!(a.connect.play_on(Some(peer.clone())).await, Moved::Done);
    agree("there", &a, &b).await;
    drop(b);
    let a = a.restarts("a").await;
    until("known", || a.connect.calls_back(&peer.id)).await;
}
