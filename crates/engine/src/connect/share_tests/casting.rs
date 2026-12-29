//! Several people in a queue that plays on a Cast device. It can't answer for them, so the computer that sent it there does.

use super::*;
use crate::cast::pretend::{Pretend, get};
use seidr_core::share::notes::OwnNote;

/// `d`'s music on a speaker, whose songs go by `speed` times as fast.
async fn casts(d: &Device, speed: f64) -> Pretend {
    let p = Pretend::start(speed).await;
    sends(d, &p).await;
    until("sounds there", || p.state() == "PLAYING").await;
    p
}

async fn sends(d: &Device, p: &Pretend) {
    d.ready().await;
    d.connect.meet_speaker(p.found("Kitchen", "Kitchen", ("Nest Mini", "2052")));
    let peer = d.connect.devices().borrow().iter().find(|p| p.cast).cloned().expect("listed");
    assert_eq!(d.connect.play_on(Some(peer)).await, Moved::Done);
}

/// What `owner`'s devices say they play, in Listening now: the state, what it's through and whether it can be joined.
fn listening(lists: &Lists, owner: &str) -> Vec<(String, Option<String>, bool)> {
    let all = lock(lists);
    let status =
        all.values().filter(|l| l.owner == owner && l.name == NAME).find_map(|l| StatusList::from_comment(&l.comment));
    let devices = status.map(|s| s.devices).unwrap_or_default();
    devices.into_iter().map(|(_, d)| (d.state, d.output.and_then(|o| o.name), d.join == VERSION)).collect()
}

/// What anyone on the server can read says nothing of where the speaker gets its songs.
fn tells_nothing(lists: &Lists, p: &Pretend) {
    let link = p.held()[0].url().to_owned();
    let token = link.split('/').nth(3).expect("a link").to_owned();
    assert_eq!(token.len(), 32);
    let mut queues = 0;
    for l in lock(lists).values() {
        // A queue's is packed, so it's what comes out of it that's looked at.
        let shared = ShareNote::from_comment(&l.comment).map(|n| format!("{n:?}"));
        let packed = shared.or_else(|| OwnNote::from_comment(&l.comment).map(|n| format!("{n:?}")));
        queues += usize::from(packed.is_some());
        assert!(packed.is_some() || l.name != names::QUEUE || l.comment.is_empty(), "can't be read: {}", l.comment);
        let says = packed.unwrap_or_else(|| l.comment.clone());
        assert!(!says.contains(&token) && !says.contains("http"), "{} of {}: {says}", l.name, l.owner);
    }
    assert!(queues > 0);
}

// CON-143, SHR-020
#[tokio::test(flavor = "multi_thread")]
async fn they_stay_in_it_with_the_computer_that_casts() {
    let (_server, lists, a, b) = two("xyz").await;
    let p = casts(&a, 1.0).await;
    assert!(!a.queue.player().is_here() && !b.queue.player().is_here());
    until("only there", || !sounds(&a) && !sounds(&b)).await;
    assert_eq!(members(&a), ["bob"]);
    b.queue.next();
    until("skipped there", || p.songs().starts_with('y') && current(&a) == "y" && current(&b) == "y").await;
    assert_eq!(b.queue.add(&from("w")), 1);
    until("added", || queued(&a) == "xywz" && p.songs() == "ywz").await;
    let entries = a.queue.shown().queue.entries().to_vec();
    assert_eq!(entries[2].by.as_deref(), Some("bob"));
    b.queue.pause();
    until("paused there", || p.state() == "PAUSED").await;
    b.queue.play();
    until("and plays", || p.state() == "PLAYING" && !b.queue.player().is_behind()).await;
    // The speaker's volume, and not this computer's.
    let own = a.connect.own_volume();
    b.queue.player().press_volume(true);
    until("louder there", || p.volume() > 0.5).await;
    assert_eq!(a.connect.own_volume(), own);
    // One of them plays, through the speaker, and can be joined. The one who's in somebody's queue doesn't.
    until("told", || listening(&lists, "ann") == [("play".into(), Some("Kitchen".into()), true)]).await;
    until("not his", || listening(&lists, "bob").iter().all(|(state, _, _)| state == "stop")).await;
    tells_nothing(&lists, &p);
    // Somebody can still ask, and be let in.
    let dan = timed("d");
    dan.sign_in(&_server.url(), "dan").await;
    joins(&dan, &a, "ann").await;
    until("both", || members(&a) == ["bob", "dan"]).await;
    dan.sharing.leave();
    until("one", || members(&a) == ["bob"]).await;
    assert_eq!(a.connect.play_on(None).await, Moved::Done);
    until("home", || sounds(&a) && !p.is_running() && current(&a) == "y").await;
    b.queue.next();
    until("skipped here", || current(&a) == "w" && current(&b) == "w").await;
    assert!(members(&a) == ["bob"] && b.sharing.joined().borrow().is_some());
    assert!(!said(&b).contains("Ended") && !said(&b).contains("Removed"));
}

// CON-139, SHR-123
#[tokio::test(flavor = "multi_thread")]
async fn what_it_plays_counts_for_everyone_once() {
    let (server, _lists, a, b) = two("xyz").await;
    let _p = casts(&a, 1.0).await;
    // Songs of a second, as half of one has to be heard. Bob starts them.
    let mut short = from("yz");
    short.iter_mut().for_each(|s| s.duration = 1);
    assert!(b.queue.start(&short, Some(0), &Context::default(), Some(false)));
    let counted = |user: &str| {
        let is = |q: &&crate::testing::Asked| {
            q.what() == "scrobble"
                && q.field("id").as_deref() == Some("y")
                && q.field("u").as_deref() == Some(user)
                && q.field("submission").as_deref() != Some("false")
        };
        server.asked().iter().filter(is).count()
    };
    until("counted", || counted("ann") > 0 && counted("bob") > 0).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!((counted("ann"), counted("bob")), (1, 1));
}

/// A device that music arrives at clears up after itself first, and it may have been here a moment ago.
#[tokio::test(flavor = "multi_thread")]
async fn where_it_went_can_be_read_though_its_back_already() {
    let (_server, lists, a, b) = two("xyz").await;
    let c = timed("c");
    let to = a.sees(&c).await;
    assert_eq!(a.connect.play_on(Some(to)).await, Moved::Done);
    let says = || rooms(&lists).iter().any(|r| r.moved_to.as_deref() == Some(c.connect.id()));
    until("it says where", says).await;
    a.sharing.sweep();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(says());
    until("at the other", || sounds(&c) && members(&c) == ["bob"]).await;
    until("cleared up", || !says()).await;
    assert!(b.sharing.joined().borrow().is_some());
}

/// The next device says who's in the queue before it has the songs.
#[tokio::test(flavor = "multi_thread")]
async fn its_never_seen_empty_on_the_way() {
    let (_server, lists, _a, b) = two("xyz").await;
    until("joined", || queued(&b) == "xyz" && !rooms(&lists).is_empty()).await;
    let room = rooms(&lists).remove(0);
    let session = room.members[0].session.clone();
    let there = Room { device: "next".into(), rev: 1, state: Default::default(), ..room.clone() };
    b.sharing.heard_room(&session, Some(Room { moved_to: Some("next".into()), rev: room.rev + 99, ..room.clone() }));
    b.sharing.heard_room(&session, Some(there.clone()));
    assert_eq!(queued(&b), "xyz");
    b.sharing.heard_room(&session, Some(Room { rev: 2, state: room.state, ..there }));
    b.queue.next();
    until("skipped", || current(&b) == "y").await;
}

// CON-143, CON-127: from another Seiðr, to one, and from another of hers
#[tokio::test(flavor = "multi_thread")]
async fn they_come_along_to_a_speaker_and_from_one() {
    let (server, _lists, a, b) = two("xyz").await;
    let c = timed("c");
    let to = a.sees(&c).await;
    assert_eq!(a.connect.play_on(Some(to.clone())).await, Moved::Done);
    until("at the other", || sounds(&c) && members(&c) == ["bob"]).await;
    let p = casts(&a, 1.0).await;
    until("this one answers", || members(&a) == ["bob"] && members(&c).is_empty() && !sounds(&c)).await;
    b.queue.next();
    until("skipped there", || p.songs().starts_with('y') && current(&b) == "y").await;
    assert_eq!(a.connect.play_on(Some(to)).await, Moved::Done);
    until("the other again", || sounds(&c) && members(&c) == ["bob"] && !p.is_running()).await;
    b.queue.next();
    until("skipped at the other", || current(&c) == "z" && current(&b) == "z").await;
    assert_eq!(a.connect.play_on(None).await, Moved::Done);
    until("home", || sounds(&a) && members(&a) == ["bob"]).await;
    // Another of hers shows it, and sends it to the speaker: that's the one that answers then.
    let d = timed("d");
    d.sign_in(&server.url(), "ann").await;
    d.connect.look(true);
    until("shown", || d.own.is_following() && d.own.members().len() == 1).await;
    sends(&d, &p).await;
    until("hers", || p.state() == "PLAYING" && members(&d) == ["bob"] && members(&a).is_empty()).await;
    b.queue.previous();
    until("back there", || p.songs().starts_with('y') || p.place() < 1.0).await;
    until("only there", || !sounds(&a) && !sounds(&d)).await;
    assert!(b.sharing.joined().borrow().is_some(), "{}", said(&b));
}

// CON-143, CON-148, SHR-126..SHR-132: no more through a speaker than otherwise
#[tokio::test(flavor = "multi_thread")]
async fn a_kid_gets_no_more_through_a_speaker() {
    let (server, lists) = server().await;
    let approved = List {
        name: seidr_core::kids::APPROVED.into(),
        owner: "ann".into(),
        public: true,
        songs: "xmno".into(),
        ..List::default()
    };
    lock(&lists).insert("k1".into(), approved);
    let (a, k) = (timed("a"), timed("k"));
    a.sign_in(&server.url(), "ann").await;
    k.sign_in_as(kid(&server.url(), "kim", "ann")).await;
    until("rules", || k.kids.may_play("m")).await;
    assert!(play(&k, "mzo"));
    assert!(play(&a, "xyz"));
    until("plays", || sounds(&a)).await;
    let p = casts(&a, 1.0).await;
    assert_eq!(p.songs(), "xyz");
    let link = |song: &str| format!("{}/s/{song}", p.held()[0].url().rsplit_once("/s/").expect("a link").0);
    let status = |link: String| async move { get(&link, "GET", &[]).await.map(|g| g.status) };
    let (x, y, m) = (link("x"), link("y"), link("m"));
    assert_eq!((status(y.clone()).await, status(m.clone()).await), (Some(200), Some(404)));
    joins(&k, &a, "ann").await;
    // Clean mode, for as long as they're in it: what isn't approved goes from the speaker too, and can't be fetched.
    until("clean there", || p.songs() == "x" && queued(&a) == "x").await;
    assert_eq!((status(x).await, status(y.clone()).await), (Some(200), Some(404)));
    until("shown", || queued(&k) == "x").await;
    // An app that asks for more than adding, and for what isn't approved.
    let (volume, place) = (p.volume(), p.place());
    for op in [
        ShareOp::Play { play: false },
        ShareOp::Volume { volume: 20, step: 0 },
        ShareOp::Volume { volume: 0, step: 1 },
        ShareOp::Add { after: None, entries: queued_songs("z") },
        ShareOp::Set { entries: queued_songs("m"), position_ms: 0, shuffle: None },
    ] {
        k.sharing.ask_for(op);
    }
    until("told why not", || said(&k) == r#"Share(NotApproved, "ann")"#).await;
    assert!(p.volume() == volume && p.state() == "PLAYING" && p.place() >= place && p.songs() == "x");
    k.queue.player().press_volume(true);
    assert_eq!(k.queue.add(&from("m")), 1);
    until("one that is", || p.songs() == "xm" && p.volume() == volume).await;
    assert_eq!(status(m).await, Some(200));
    tells_nothing(&lists, &p);
    // Sending it to a speaker themselves, it's their own that goes, by their own rules.
    let own = Pretend::start(1.0).await;
    sends(&k, &own).await;
    until("theirs", || own.songs() == "mo").await;
    assert!(k.sharing.joined().borrow().is_none() && p.is_running());
    until("they've left", || members(&a).is_empty()).await;
    until("hers as before", || queued(&a).starts_with("xyz") && p.songs().starts_with("xyz")).await;
    assert_eq!(status(y).await, Some(200));
}
