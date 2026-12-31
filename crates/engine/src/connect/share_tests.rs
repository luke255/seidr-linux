//! Queues that several people are in (`sharing`), each person on a computer of their own with a server between them.

use seidr_core::connect::message::Guest;
use seidr_core::listening::{NAME, StatusList};
use seidr_core::names;
use seidr_core::queue::Context;
use seidr_core::share::notes::{Ask, Member, VERSION};
use seidr_core::share::{Room, ShareNote, ShareOp};

use super::away::Moved;
use super::away_tests::{current, from, queued, sounds, timed, timely};
use super::own_tests::{List, Lists, server};
use super::tests::{Device, Sender, guest, set};
use super::*;
use crate::sharing::Someone;
use crate::testing::{Server, until};

mod casting;

pub(super) fn rooms(lists: &Lists) -> Vec<Room> {
    let all = lock(lists);
    all.values().filter(|l| l.name == names::QUEUE).filter_map(|l| ShareNote::from_comment(&l.comment)?.room).collect()
}

/// How many notes there are of queues that are shared, and of those who ask or are in them.
pub(super) fn notes(lists: &Lists) -> usize {
    let all = lock(lists);
    all.values().filter(|l| l.name == names::QUEUE && ShareNote::from_comment(&l.comment).is_some()).count()
}

pub(super) fn play(d: &Device, ids: &str) -> bool {
    d.queue.start(&from(ids), Some(0), &Context::default(), Some(false))
}

pub(super) fn said(d: &Device) -> String {
    d.connect.messages().borrow().clone()
}

/// `d`'s queue, as one that could be joined.
pub(super) fn whose(d: &Device, user: &str) -> Someone {
    Someone {
        user: user.into(),
        device_id: d.connect.id().into(),
        device: "a".into(),
        kind: "computer".into(),
        output: None,
        song_id: String::new(),
    }
}

pub(super) fn members(d: &Device) -> Vec<String> {
    d.sharing.members().borrow().iter().map(|m| m.user.clone()).collect()
}

fn kid(url: &str, name: &str, of: &str) -> Login {
    Login { kid_of: Some(of.into()), ..Login::new(url, name, "right") }
}

/// `b` is on `a`'s network. They aren't listed: they're other people's.
async fn meet(b: &Device, a: &Device) {
    b.ready().await;
    a.ready().await;
    b.connect.meet(&a.connect);
}

async fn asks(b: &Device, a: &Device, user: &str) {
    b.sharing.ask(whose(a, user));
    until("asked", || !a.sharing.requests().borrow().is_empty()).await;
}

async fn joins(b: &Device, a: &Device, user: &str) {
    asks(b, a, user).await;
    let session = a.sharing.requests().borrow()[0].session.clone();
    a.sharing.answer(&session, true);
    until("in", || b.sharing.joined().borrow().is_some()).await;
}

/// Ann with `queue` playing, and bob, who's in it, with uvw of his own at v.
async fn two(queue: &str) -> (Server, Lists, Device, Device) {
    let (server, lists) = server().await;
    let (a, b) = (timed("a"), timed("b"));
    a.sign_in(&server.url(), "ann").await;
    b.sign_in(&server.url(), "bob").await;
    assert!(play(&b, "uvw"));
    b.queue.next();
    until("second", || current(&b) == "v" && sounds(&b)).await;
    b.queue.set_repeat(crate::sound::Repeat::All);
    assert!(play(&a, queue));
    until("plays", || sounds(&a)).await;
    joins(&b, &a, "ann").await;
    (server, lists, a, b)
}

/// Bob's own, as it was.
fn is_back(b: &Device) -> bool {
    let shown = b.queue.shown();
    b.sharing.joined().borrow().is_none()
        && (queued(b).as_str(), current(b).as_str(), shown.playing) == ("uvw", "v", false)
        && shown.queue.repeat == crate::sound::Repeat::All
        && !shown.queue.shuffle
}

// SHR-069, SHR-081, SHR-087, SHR-091, SHR-108, SHR-113, SHR-115..SHR-117, SHR-120
#[tokio::test(flavor = "multi_thread")]
async fn someone_let_in_drives_it_and_their_own_waits() {
    let (_server, lists, a, b) = two("xyz").await;
    until("silent", || !sounds(&b)).await;
    assert_eq!((queued(&b), current(&b)), ("xyz".into(), "x".into()));
    assert_eq!(b.sharing.joined().borrow().as_ref().map(|j| (j.user.clone(), j.limited)), Some(("ann".into(), false)));
    assert_eq!(members(&a), ["bob"]);
    b.queue.next();
    until("skipped there", || current(&a) == "y").await;
    b.queue.pause();
    until("paused there", || !sounds(&a)).await;
    b.queue.play();
    until("and plays", || sounds(&a) && !b.queue.player().is_behind()).await;
    assert_eq!(b.queue.add(&from("w")), 1);
    until("added there", || queued(&a) == "xywz").await;
    let by = |d: &Device| d.queue.shown().queue.entries().iter().find(|e| e.song_id == "w").and_then(|e| e.by.clone());
    until("with his name", || by(&a).as_deref() == Some("bob") && by(&b).as_deref() == Some("bob")).await;
    b.queue.set_shuffle(true);
    until("shuffled there", || a.queue.shown().queue.shuffle).await;
    until("and shown", || queued(&a) == queued(&b) && !b.queue.player().is_behind()).await;
    // One list each, and they can both be read by the other.
    assert_eq!(notes(&lists), 2);
    b.sharing.leave();
    assert!(is_back(&b));
    until("ann's told", || said(&a) == r#"Share(Left, "bob")"# && members(&a).is_empty()).await;
    until("no lists", || notes(&lists) == 0).await;
    assert!(sounds(&a) && !sounds(&b));
}

/// Asked for from another device, which may not see all of the queue.
#[tokio::test(flavor = "multi_thread")]
async fn a_radio_from_the_song_thats_on_leaves_it_playing_there() {
    let (_server, _lists, a, b) = two("xyz").await;
    let key = |d: &Device| d.queue.shown().queue.current().map(|e| e.key.clone());
    until("shown", || current(&b) == "x" && key(&a) == key(&b)).await;
    let (before, mut news) = (key(&a), a.queue.news());
    assert!(b.queue.carry_on(&from("xuvw"), &Context { name: "Radio".into(), ..Context::default() }));
    until("there", || queued(&a) == "xuvw" && queued(&b) == "xuvw").await;
    assert!(key(&a) == before && sounds(&a) && !a.queue.shown().queue.shuffle);
    while let Ok(n) = news.try_recv() {
        assert!(!matches!(n, crate::sound::News::Started { .. } | crate::sound::News::Seeked { .. }), "{n:?}");
    }
}

// SHR-072, SHR-073, SHR-080
#[tokio::test(flavor = "multi_thread")]
async fn turned_away_or_never_answered() {
    let (server, lists) = server().await;
    let (a, b) = (timed("a"), timed("b"));
    a.sign_in(&server.url(), "ann").await;
    b.sign_in(&server.url(), "bob").await;
    assert!(play(&a, "xyz") && play(&b, "uv"));
    until("plays", || sounds(&a) && sounds(&b)).await;
    asks(&b, &a, "ann").await;
    let r = a.sharing.requests().borrow()[0].clone();
    assert_eq!((r.user.as_str(), r.kid), ("bob", false));
    a.sharing.answer(&r.session, false);
    until("told no", || said(&b) == r#"Share(Declined, "ann")"#).await;
    // His own plays on.
    assert!(b.sharing.asking().borrow().is_none() && sounds(&b));
    until("no lists", || notes(&lists) == 0).await;
    assert!(a.sharing.requests().borrow().is_empty() && members(&a).is_empty());
    // With something to show it, it isn't a message.
    let showing = b.sharing.show();
    asks(&b, &a, "ann").await;
    until("never answered", || b.sharing.refused().borrow().is_some()).await;
    let refused = b.sharing.refused().borrow().clone();
    assert_eq!(refused, Some((a.connect.id().to_owned(), r#"Share(NoAnswer, "ann")"#.into())));
    until("withdrawn", || a.sharing.requests().borrow().is_empty()).await;
    drop(showing);
    assert!(b.sharing.refused().borrow().is_none());
}

/// A note of `owner`'s, as if some other app had written it.
fn write(lists: &Lists, id: &str, owner: &str, note: &ShareNote) {
    let comment = note.to_comment().expect("a comment");
    let list = List { name: names::QUEUE.into(), comment, owner: owner.into(), public: true, ..List::default() };
    lock(lists).insert(id.into(), list);
}

pub(super) fn asking(d: &Device, session: &str, ops: Vec<seidr_core::share::NumberedOp>) -> Ask {
    Ask {
        session: session.into(),
        device: format!("device of {session}"),
        to_user: "ann".into(),
        to_device: d.connect.id().into(),
        beat: clock::now_ms(),
        ops,
        ..Ask::default()
    }
}

// SHR-080, SHR-101, SHR-097
#[tokio::test(flavor = "multi_thread")]
async fn only_whoever_asks_for_this_queue_is_asked_about() {
    let (server, lists) = server().await;
    let a = timed("a");
    a.sign_in(&server.url(), "ann").await;
    assert!(play(&a, "xyz"));
    until("plays", || sounds(&a)).await;
    let pause = seidr_core::share::NumberedOp { n: 1, o: ShareOp::Play { play: false } };
    let ask = |session: &str| asking(&a, session, vec![pause.clone()]);
    // Her own, somebody else's queue, another of her devices, and one that's from long ago.
    write(&lists, "q1", "ann", &ShareNote::ask(ask("own")));
    write(&lists, "q2", "cat", &ShareNote::ask(Ask { to_user: "bob".into(), ..ask("other") }));
    write(&lists, "q3", "cat", &ShareNote::ask(Ask { to_device: "tv".into(), ..ask("tv") }));
    write(&lists, "q4", "cat", &ShareNote::ask(Ask { beat: clock::now_ms() - 9 * 60_000, ..ask("old") }));
    write(&lists, "q5", "bob", &ShareNote::ask(ask("new")));
    // Answered by the TV.
    write(&lists, "q6", "dan", &ShareNote::ask(ask("in")));
    let there = Member::new("in", "dan", "x");
    write(&lists, "q7", "ann", &ShareNote::room(Room { device: "tv".into(), members: vec![there], ..Room::default() }));
    let asked = || a.sharing.requests().borrow().iter().map(|r| r.session.clone()).collect::<Vec<_>>();
    a.listing.refresh().await.expect("a listing");
    until("one", || asked() == ["new"]).await;
    // Whoever hasn't been let in has no say.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(sounds(&a) && asked() == ["new"]);
    // Answering one that never asked is nothing.
    a.sharing.answer("other", true);
    assert!(members(&a).is_empty());
    // The name's the list's owner's.
    a.sharing.answer("new", true);
    until("does as they say", || !sounds(&a)).await;
    assert_eq!(members(&a), ["bob"]);
    until("done once", || rooms(&lists).iter().any(|r| r.members.iter().any(|m| m.ack == 1))).await;
    a.queue.play();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(sounds(&a));
    // Someone else with the same session isn't them.
    write(&lists, "q5", "cat", &ShareNote::ask(ask("new")));
    until("gone", || members(&a).is_empty()).await;
}

// SHR-139, SHR-140, SHR-141, SHR-106
#[tokio::test(flavor = "multi_thread")]
async fn on_the_same_network_theres_a_line_and_only_for_those_let_in() {
    let (_server, _lists, a, b) = two("xyz").await;
    meet(&b, &a).await;
    let has_line = |d: &Device| d.sharing.lines() == 1;
    until("a line", || has_line(&a) && has_line(&b)).await;
    let session = rooms_session(&a);
    // Made up, or with another's key.
    let key = keys_of(&a).await;
    assert!(b.connect.dial_share(a.connect.id(), "made up", &key).await.is_none());
    let c = timed("c");
    c.ready().await;
    c.connect.meet(&a.connect);
    let line = c.connect.dial_share(a.connect.id(), &session, &key).await;
    if let Some((_, mut ear)) = line {
        assert!(ear.next_within(Duration::from_secs(2)).await.is_err());
    }
    assert!(has_line(&b));
    b.queue.next();
    until("skipped over it", || current(&a) == "y" && current(&b) == "y").await;
    b.sharing.leave();
    until("a goodbye", || members(&a).is_empty() && said(&a) == r#"Share(Left, "bob")"#).await;
    // It isn't taken for a new request while the list goes.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(a.sharing.requests().borrow().is_empty() && is_back(&b));
    // Let out, there's no line for it either.
    assert!(b.connect.dial_share(a.connect.id(), &session, &key).await.is_none());
}

fn rooms_session(a: &Device) -> String {
    a.sharing.members().borrow()[0].session.clone()
}

async fn keys_of(a: &Device) -> Vec<u8> {
    a.connect.identity().await.public().to_vec()
}

// SHR-061, SHR-083, SHR-092, SHR-093, SHR-186
#[tokio::test(flavor = "multi_thread")]
async fn let_go_by_whoevers_queue_it_is() {
    let (_server, lists, a, b) = two("xyz").await;
    a.sharing.remove(&rooms_session(&a));
    until("back", || is_back(&b)).await;
    until("told", || said(&b) == r#"Share(Removed, "ann")"#).await;
    until("no lists", || notes(&lists) == 0).await;
    joins(&b, &a, "ann").await;
    a.sharing.leave();
    until("back", || is_back(&b)).await;
    until("told", || said(&b) == r#"Share(Ended, "ann")"#).await;
    until("no lists", || notes(&lists) == 0).await;
    joins(&b, &a, "ann").await;
    a.listening.set_private(true);
    until("back", || is_back(&b)).await;
    until("told", || said(&b) == r#"Share(Removed, "ann")"#).await;
    // Nobody's asked about, and he hears nothing.
    b.sharing.ask(whose(&a, "ann"));
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(a.sharing.requests().borrow().is_empty() && b.sharing.asking().borrow().is_some());
    b.sharing.stop_asking();
    a.listening.set_private(false);
    until("no lists", || notes(&lists) == 0).await;
    // Quitting says so too.
    joins(&b, &a, "ann").await;
    drop(a);
    assert_eq!(notes(&lists), 1, "his own");
    until("back", || is_back(&b)).await;
    until("told", || said(&b) == r#"Share(Ended, "ann")"#).await;
}

// SHR-087, SHR-109
#[tokio::test(flavor = "multi_thread")]
async fn his_own_queue_is_there_after_a_crash_or_another_account() {
    let (server, lists, _a, b) = two("xyz").await;
    let asks = |l: &&List| ShareNote::from_comment(&l.comment).is_some_and(|n| n.ask.is_some());
    let left = lock(&lists).values().find(asks).cloned().expect("his ask");
    let b = timely(b.restarts("b").await);
    until("signed in", || b.in_use().borrow().account.is_some()).await;
    until("his own", || is_back(&b)).await;
    // As if it had been killed.
    lock(&lists).insert("p99".into(), left);
    b.sign_in(&server.url(), "cat").await;
    assert_eq!(queued(&b), "");
    b.sign_in(&server.url(), "bob").await;
    until("his own", || is_back(&b)).await;
    until("swept up", || !lock(&lists).contains_key("p99")).await;
}

/// It's made first, and then says what it has: another device of his that's just started may look in between.
// SHR-109
#[tokio::test(flavor = "multi_thread")]
async fn a_list_that_was_only_just_made_is_left_alone() {
    let (server, lists) = server().await;
    let b = timed("b");
    let blank = List { name: names::QUEUE.into(), owner: "bob".into(), ..List::default() };
    let ask = Ask { device: b.connect.id().into(), ..asking(&b, "s", vec![]) };
    let left = ShareNote { v: VERSION, room: None, ask: Some(ask) }.to_comment().expect("a comment");
    lock(&lists).extend([
        ("made".to_owned(), blank.clone()),
        ("old".to_owned(), blank.clone()),
        ("mine".to_owned(), List { comment: left, ..blank }),
    ]);
    b.sign_in(&server.url(), "bob").await;
    until("swept up", || !lock(&lists).contains_key("mine")).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    lock(&lists).get_mut("made").expect("still there").comment = "seidr-own1:something".into();
    until("left by one that stopped there", || !lock(&lists).contains_key("old")).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(lock(&lists).contains_key("made"));
}

// SHR-005, SHR-062, SHR-089, CON-062
#[tokio::test(flavor = "multi_thread")]
async fn music_that_comes_here_takes_it_out_of_the_other_queue() {
    let (server, _lists, a, b) = two("xyz").await;
    // Play on: it's his own that goes.
    let c = timed("c");
    let to = b.sees(&c).await;
    assert_eq!(b.connect.play_on(Some(to)).await, Moved::Done);
    until("ann's told", || members(&a).is_empty()).await;
    assert_eq!((queued(&c).as_str(), queued(&b).as_str()), ("uvw", "uvw"));
    // Joining from there brings his back here first, paused.
    b.queue.play();
    until("plays there", || sounds(&c)).await;
    joins(&b, &a, "ann").await;
    until("let go there", || !sounds(&c)).await;
    assert!(b.connect.plays_on().borrow().is_none() && queued(&b) == "xyz");
    b.sharing.leave();
    assert!(is_back(&b));
    joins(&b, &a, "ann").await;
    // And another device's music arriving.
    b.connect.let_anyone_play(true);
    let cats = timed("cats");
    cats.sign_in(&server.url(), "cat").await;
    let to = cats.sees(&b).await;
    let mut line = Sender::call(&cats, &to, guest(&server.url(), "cat", "s")).await;
    line.ask(set(&["q"], true)).await;
    until("hers", || queued(&b) == "q" && sounds(&b)).await;
    until("ann's told", || members(&a).is_empty()).await;
    b.connect.disconnect();
    b.left().await;
    b.sign_in(&server.url(), "bob").await;
    until("his own", || is_back(&b)).await;
}

// SHR-126..SHR-132, PLY-162, PLY-163, ACC-133
#[tokio::test(flavor = "multi_thread")]
async fn a_kid_may_only_add_whats_approved() {
    let (server, lists) = server().await;
    let approved = List {
        name: seidr_core::kids::APPROVED.into(),
        owner: "ann".into(),
        public: true,
        songs: "xmnop".into(),
        ..List::default()
    };
    lock(&lists).insert("k1".into(), approved);
    let (a, k) = (timed("a"), timed("k"));
    a.sign_in(&server.url(), "ann").await;
    k.sign_in_as(kid(&server.url(), "kim", "ann")).await;
    assert!(play(&a, "xyz"));
    until("plays", || sounds(&a)).await;
    asks(&k, &a, "ann").await;
    let r = a.sharing.requests().borrow()[0].clone();
    assert!(r.kid);
    a.sharing.answer(&r.session, true);
    until("in", || k.sharing.joined().borrow().as_ref().is_some_and(|j| j.limited)).await;
    // Clean mode, with what isn't approved gone from it.
    until("clean", || a.kids.clean().borrow().on && queued(&a) == "x").await;
    until("told", || said(&a) == r#"Share(CleanModeOn, "")"#).await;
    until("rules", || k.kids.may_play("m")).await;
    // Nothing but adding: one song, from a list.
    until("shown", || queued(&k) == "x").await;
    for press in [
        (|k: &Device| k.queue.pause()) as fn(&Device),
        |k| k.queue.next(),
        |k| k.queue.seek(9.0),
        |k| k.queue.set_shuffle(true),
        |k| assert!(!k.queue.start(&from("mn"), None, &Context::default(), Some(true))),
    ] {
        k.connect.say(&Say::NotSignedIn);
        press(&k);
        until("told", || said(&k) == r#"Share(OnlyAdd, "")"#).await;
    }
    assert!(k.queue.start(&from("mn"), Some(1), &Context::default(), None));
    until("one's added", || queued(&a) == "xn").await;
    assert!(sounds(&a) && !a.queue.shown().queue.shuffle);
    assert_eq!(k.queue.add(&from("n")), 0);
    until("told", || said(&k) == r#"Share(AlreadyThere, "")"#).await;
    assert_eq!((k.queue.add(&from("m")), k.queue.add(&from("o")), k.queue.add(&from("p"))), (1, 1, 0));
    until("told", || said(&k) == r#"Share(TooMany, "")"#).await;
    until("three", || queued(&a) == "xnmo").await;
    // Their own can go, and nobody else's.
    a.queue.add(&from("p"));
    until("hers too", || queued(&k) == "xnmop").await;
    let key = |s: &str| k.queue.shown().queue.entries().iter().find(|e| e.song_id == s).map(|e| e.key.clone());
    assert!(!k.queue.remove(&key("p").expect("there")) && k.queue.remove(&key("m").expect("there")));
    until("gone", || queued(&a) == "xnop").await;
    // An app that doesn't ask first: neither that nor pausing is done.
    k.sharing.ask_for(ShareOp::Play { play: false });
    k.sharing.ask_for(ShareOp::Add { after: None, entries: queued_songs("z") });
    until("told why not", || said(&k) == r#"Share(NotApproved, "ann")"#).await;
    assert!(queued(&a) == "xnop" && sounds(&a));
    // Nor does one that knows no better go over its turns, and it's told so.
    k.sharing.ask_for(ShareOp::Add { after: None, entries: queued_songs("m") });
    until("a third", || queued(&a).len() == 5).await;
    k.sharing.ask_for(ShareOp::Add { after: None, entries: queued_songs("z") });
    until("told to wait", || said(&k) == r#"Share(TooMany, "ann")"#).await;
    k.sharing.ask_for(ShareOp::Remove { keys: vec!["m|k".into()] });
    until("gone too", || queued(&a) == "xnop").await;
    k.sharing.leave();
    until("clean mode goes too", || !a.kids.clean().borrow().on && queued(&a) == "xyznop").await;
}

fn queued_songs(ids: &str) -> Vec<seidr_core::connect::QueueEntry> {
    ids.chars().map(|c| seidr_core::connect::QueueEntry::new(format!("{c}|k"), c, c)).collect()
}

// SHR-131
#[tokio::test(flavor = "multi_thread")]
async fn a_kid_isnt_told_the_name_of_what_isnt_approved() {
    let (server, lists) = server().await;
    let approved = List {
        name: seidr_core::kids::APPROVED.into(),
        owner: "ann".into(),
        public: true,
        songs: "x".into(),
        ..List::default()
    };
    lock(&lists).insert("k1".into(), approved);
    let (b, k) = (timed("b"), timed("k"));
    b.sign_in(&server.url(), "bob").await;
    k.sign_in_as(kid(&server.url(), "kim", "ann")).await;
    until("rules", || k.kids.may_play("x")).await;
    assert!(play(&b, "xy"));
    until("plays", || sounds(&b)).await;
    joins(&k, &b, "bob").await;
    let titles = || k.queue.shown().queue.entries().iter().map(|e| e.title.clone()).collect::<Vec<_>>();
    assert_eq!(titles(), ["x", seidr_core::kids::HIDDEN_TITLE]);
    // Not bob's kid, and nothing's approved with him, so his queue's left alone.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(queued(&b), "xy");
    // Whatever's there and may not be named is still there for the others.
    assert_eq!(k.queue.add(&from("x")), 1);
    until("added", || queued(&b) == "xxy").await;
}

// SHR-134, ACC-109, CON-090, SHR-097, CON-091, CON-065, SHR-135..SHR-138, CON-064, SHR-185
#[tokio::test(flavor = "multi_thread")]
async fn they_come_along_when_it_moves() {
    let (_server, lists, a, b) = two("xyz").await;
    let c = timed("c");
    let to = a.sees(&c).await;
    assert_eq!(a.connect.play_on(Some(to)).await, Moved::Done);
    until("there", || sounds(&c) && members(&c) == ["bob"]).await;
    until("and shown", || members(&a) == ["bob"]).await;
    until("his too", || rooms(&lists).iter().any(|r| r.device == c.connect.id())).await;
    b.queue.next();
    until("skipped there", || current(&c) == "y").await;
    until("seen by both", || current(&a) == "y" && current(&b) == "y").await;
    // Asked there, and answered from here.
    let d = timed("d");
    d.sign_in(&_server.url(), "dan").await;
    d.sharing.ask(whose(&c, "ann"));
    until("asked about here", || a.sharing.requests().borrow().len() == 1).await;
    let session = a.sharing.requests().borrow()[0].session.clone();
    a.sharing.answer(&session, true);
    until("in", || d.sharing.joined().borrow().is_some() && members(&a) == ["bob", "dan"]).await;
    until("he's told", || b.sharing.joined().borrow().as_ref().is_some_and(|j| j.others == ["dan"])).await;
    let dans = a.sharing.members().borrow()[1].session.clone();
    a.sharing.remove(&dans);
    until("out", || d.sharing.joined().borrow().is_none() && members(&a) == ["bob"]).await;
    // Home again.
    assert_eq!(a.connect.play_on(None).await, Moved::Done);
    until("here", || sounds(&a) && members(&a) == ["bob"]).await;
    c.left().await;
    b.queue.next();
    until("skipped here", || current(&a) == "z").await;
    assert!(b.sharing.joined().borrow().is_some());
    assert!(!said(&b).contains("Ended") && !said(&b).contains("Removed"));
}

// SHR-182, PLY-094
#[tokio::test(flavor = "multi_thread")]
async fn they_come_along_to_another_of_her_devices() {
    let (server, _lists, a, b) = two("xyz").await;
    let c = timed("c");
    c.sign_in(&server.url(), "ann").await;
    c.connect.look(true);
    until("shown", || c.own.is_following() && queued(&c) == "xyz").await;
    until("who's in", || c.own.members().len() == 1).await;
    assert_eq!(c.connect.play_on(None).await, Moved::Done);
    until("there", || sounds(&c) && !sounds(&a) && members(&c) == ["bob"] && members(&a).is_empty()).await;
    b.queue.next();
    until("skipped there", || current(&c) == "y").await;
    assert!(b.sharing.joined().borrow().is_some());
}

// SHR-134, ACC-109, CON-090, SHR-097, CON-091
#[tokio::test(flavor = "multi_thread")]
async fn joining_a_kids_music_and_music_thats_anyones() {
    let (server, lists) = server().await;
    let approved = List {
        name: seidr_core::kids::APPROVED.into(),
        owner: "ann".into(),
        public: true,
        songs: "xm".into(),
        ..List::default()
    };
    lock(&lists).insert("k1".into(), approved);
    let (a, tv, b) = (timed("a"), timed("tv"), timed("b"));
    a.sign_in(&server.url(), "ann").await;
    b.sign_in(&server.url(), "bob").await;
    let to = a.sees(&tv).await;
    let kims = Guest { open: true, kid_of: Some("ann".into()), ..guest(&server.url(), "kim", "s") };
    let mut line = Sender::call(&a, &to, kims).await;
    line.ask(set(&["x"], true)).await;
    until("plays", || sounds(&tv)).await;
    // Straight in.
    b.sharing.ask(whose(&tv, "kim"));
    until("in", || b.sharing.joined().borrow().is_some()).await;
    assert!(!b.sharing.joined().borrow().as_ref().expect("in").limited);
    until("lists", || tv.kids.visiting().is_some_and(|r| r.playable("m"))).await;
    b.queue.add(&from("nm"));
    until("what's approved", || queued(&tv) == "xm").await;
    until("told", || said(&b) == r#"Share(NotApproved, "kim")"#).await;
    until("and shown", || queued(&b) == "xm").await;
}

// SHR-123
#[tokio::test(flavor = "multi_thread")]
async fn a_play_counts_for_everyone_once() {
    let (server, _lists, a, b) = two("xyz").await;
    for _ in 0..100 {
        a.paper.go_on(0.2);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let counted = |user: &str| {
        let is = |q: &&crate::testing::Asked| {
            q.what() == "scrobble"
                && q.field("id").as_deref() == Some("x")
                && q.field("u").as_deref() == Some(user)
                && q.field("submission").as_deref() != Some("false")
        };
        server.asked().iter().filter(is).count()
    };
    // Looked at again before the clock says it's time.
    b.queue.pause();
    until("counted", || counted("ann") == 1 && counted("bob") == 1).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!((counted("ann"), counted("bob")), (1, 1));
}

// SHR-118
#[tokio::test(flavor = "multi_thread")]
async fn a_queue_started_with_no_signal_gets_there_later() {
    let (_server, _lists, a, b) = two("xyz").await;
    b.status.set_network(false, false);
    assert!(play(&b, "mn"));
    assert_eq!(queued(&b), "mn");
    b.status.set_network(true, false);
    until("there", || queued(&a) == "mn" && sounds(&a)).await;
}

// SHR-022
#[tokio::test(flavor = "multi_thread")]
async fn others_see_it_can_be_joined() {
    let (server, lists) = server().await;
    let (a, b) = (timed("a"), timed("b"));
    a.sign_in(&server.url(), "ann").await;
    b.sign_in(&server.url(), "bob").await;
    assert!(play(&a, "xyz"));
    let joinable = || {
        let all = lock(&lists);
        let status = all
            .values()
            .filter(|l| l.owner == "ann" && l.name == NAME)
            .find_map(|l| StatusList::from_comment(&l.comment));
        status.is_some_and(|s| s.devices.iter().any(|(_, d)| d.join == VERSION))
    };
    until("said so", joinable).await;
    b.listing.refresh().await.expect("a listing");
    // On the server, but not near.
    assert!(b.sharing.others_here() && b.sharing.near().is_empty());
    meet(&b, &a).await;
    assert_eq!(b.sharing.near().iter().map(|s| s.user.as_str()).collect::<Vec<_>>(), ["ann"]);
    assert!(a.sharing.near().is_empty());
}

/// The device that plays it and the one that sent it there both take it off the list, at the same moment.
// SHR-062
#[tokio::test(flavor = "multi_thread")]
async fn private_listening_while_it_plays_elsewhere_leaves_nothing_behind() {
    let (server, lists) = server().await;
    let (a, b) = (timed("a"), timed("b"));
    a.sign_in(&server.url(), "ann").await;
    let to = a.sees(&b).await;
    let shown = || {
        let all = lock(&lists);
        let theirs = all.values().filter(|l| l.name == NAME);
        let devices = theirs.filter_map(|l| StatusList::from_comment(&l.comment)).flat_map(|l| l.devices);
        devices.filter(|(_, d)| d.song.is_some()).map(|(id, _)| id).collect::<Vec<_>>()
    };
    assert!(play(&a, "xyz"));
    until("told of", || shown() == [a.connect.id()]).await;
    assert_eq!(a.connect.play_on(Some(to)).await, Moved::Done);
    for _ in 0..3 {
        until("told of there", || shown().iter().any(|id| id == b.connect.id())).await;
        a.listening.set_private(true);
        until("private there too", || b.connect.visit().borrow().as_ref().is_some_and(|v| v.private)).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(shown(), Vec::<String>::new());
        until("it plays on there", || sounds(&b)).await;
        a.listening.set_private(false);
    }
}
