//! Queues shared over Bluetooth (`sharing::near`), between whole devices: each has a pretend BlueZ of its own, and those
//! that share a folder are near each other.

use std::path::Path;

use seidr_core::names;
use seidr_core::share::Ask;
use tempfile::TempDir;

use super::away_tests::{current, queued, sounds, timely};
use super::own_tests::{List, Lists, server};
use super::share_tests::{members, notes, play, rooms, said, whose};
use super::tests::{Device, device_near};
use super::*;
use crate::bluetooth::testing::Pretend;
use crate::sharing::Someone;
use crate::testing::{Server, until};

struct Near {
    d: Device,
    air: Pretend,
}

impl std::ops::Deref for Near {
    type Target = Device;
    fn deref(&self) -> &Device {
        &self.d
    }
}

async fn near(dir: &Path, n: u8, name: &str, url: &str, user: &str) -> Near {
    let air = Pretend::new(dir, &format!("AA:00:00:00:00:{n:02X}")).await;
    let d = timely(device_near(name, air.ways()));
    d.sign_in(url, user).await;
    d.listing.refresh().await.expect("a listing");
    Near { d, air }
}

/// They've all been online since the last of them signed in, so each knows the others' devices.
async fn known(lists: &Lists, all: &[&Near]) {
    let is_listed = |d: &Near| {
        let entry = format!("\"device:{}\"", d.connect.id());
        lock(lists).values().any(|l| l.name == names::PROFILE && l.comment.contains(&entry))
    };
    for d in all {
        until("listed", || is_listed(d)).await;
    }
    for d in all {
        d.listing.refresh().await.expect("a listing");
    }
}

/// With a playlist everyone there can see, which is what shows two devices are on one server.
async fn with_a_mix(id: &str) -> (Server, Lists) {
    let (server, lists) = server().await;
    let mix = List { name: "Mix".into(), owner: "zed".into(), public: true, ..List::default() };
    lock(&lists).insert(id.into(), mix);
    (server, lists)
}

async fn signal(server: &mut Server, all: &[&Near], on: bool) {
    if on {
        server.up().await
    } else {
        server.down().await
    }
    all.iter().for_each(|d| if on { d.status.answered() } else { d.status.failed() });
}

fn found(d: &Near) -> Vec<String> {
    d.sharing.near().iter().map(|s| s.user.clone()).collect()
}

/// Ann with xyz playing, whom people near may find, and bob, who's looking and has found her.
async fn two() -> (TempDir, Server, Lists, Near, Near, crate::sharing::Looks) {
    let dir = tempfile::tempdir().expect("folder");
    let (server, lists) = with_a_mix("m1").await;
    let (a, b) =
        (near(dir.path(), 1, "a", &server.url(), "ann").await, near(dir.path(), 2, "b", &server.url(), "bob").await);
    known(&lists, &[&a, &b]).await;
    assert!(play(&b, "uvw"));
    assert!(play(&a, "xyz"));
    until("plays", || sounds(&a) && sounds(&b)).await;
    a.sharing.let_near(true);
    b.sharing.let_near(true);
    let looks = b.sharing.look_near(true);
    until("found", || found(&b) == ["ann"]).await;
    (dir, server, lists, a, b, looks)
}

fn asks(b: &Near) {
    let ann = b.sharing.near().into_iter().next().expect("ann");
    b.sharing.ask(ann);
}

async fn let_in(a: &Near, b: &Near) {
    asks(b);
    until("asked", || !a.sharing.requests().borrow().is_empty()).await;
    let r = a.sharing.requests().borrow()[0].clone();
    assert_eq!((r.user.as_str(), r.kid), ("bob", false));
    a.sharing.answer(&r.session, true);
    until("in", || b.sharing.joined().borrow().is_some()).await;
}

// SHR-142, SHR-144, SHR-150, SHR-154, SHR-155, SHR-141, SHR-036
#[tokio::test(flavor = "multi_thread")]
async fn with_no_signal_anywhere_theyre_in_and_the_server_hears_later() {
    let (_dir, mut server, lists, a, b, _looks) = two().await;
    assert!(!b.connect.around().borrow().contains(a.connect.id()));
    signal(&mut server, &[&a, &b], false).await;
    assert_eq!(a.air.adverts()[0].every, 1000);
    let_in(&a, &b).await;
    assert_eq!((queued(&b), current(&b), members(&a)), ("xyz".into(), "x".into(), vec!["bob".to_owned()]));
    until("found sooner, for the others", || a.air.adverts().first().is_some_and(|ad| ad.every == 250)).await;
    b.queue.pause();
    until("paused there", || !a.queue.shown().playing).await;
    until("said", || !b.queue.shown().playing && !b.queue.player().is_behind()).await;
    assert_eq!(notes(&lists), 0);

    // He's not thrown out for having no list, and it's put right once there's a signal.
    signal(&mut server, &[&a, &b], true).await;
    until("both lists", || notes(&lists) == 2).await;
    a.air.turn(false).await;
    b.air.turn(false).await;
    a.sharing.cut();
    b.sharing.cut();
    b.queue.play();
    until("by the server", || a.queue.shown().playing).await;
    assert_eq!((members(&a), a.sharing.lines()), (vec!["bob".to_owned()], 0));

    b.sharing.leave();
    until("ann's told", || said(&a) == r#"Share(Left, "bob")"#).await;
    until("no lists", || notes(&lists) == 0).await;
}

// SHR-153, SHR-141, SHR-102
#[tokio::test(flavor = "multi_thread")]
async fn a_line_that_went_is_found_again_and_a_goodbye_gets_there() {
    let (_dir, mut server, lists, a, b, looks) = two().await;
    drop(looks);
    until("not looked for", || b.sharing.near().is_empty() && !b.air.looks()).await;
    let looks = b.sharing.look_near(true);
    until("found", || found(&b) == ["ann"]).await;
    let_in(&a, &b).await;
    until("a line", || a.sharing.lines() == 1 && b.sharing.lines() == 1).await;
    // Not while in a queue.
    until("no more looking", || !b.air.looks()).await;
    drop(looks);
    let tagged = || rooms(&lists).first().and_then(|r| r.tag.clone());
    until("written down", || tagged().is_some()).await;
    let advert = || a.air.adverts().first().map(|ad| ad.data[2..].iter().map(|b| format!("{b:02x}")).collect());
    until("found by that", || advert().is_some_and(|told: String| tagged() == Some(told))).await;
    a.sharing.cut();
    b.sharing.cut();
    until("another", || a.sharing.lines() == 1 && b.sharing.lines() == 1).await;
    signal(&mut server, &[&a, &b], false).await;
    b.sharing.leave();
    until("ann's told", || members(&a).is_empty() && said(&a) == r#"Share(Left, "bob")"#).await;
}

// SHR-061, SHR-071, SHR-074, SHR-150
#[tokio::test(flavor = "multi_thread")]
async fn turned_away_given_up_or_hung_up_on() {
    let (_dir, mut server, lists, a, b, _looks) = two().await;
    let waits = || a.sharing.requests().borrow().len();
    // Asked by the server as well, and it's one request, and one answer.
    asks(&b);
    until("asked", || waits() == 1 && notes(&lists) == 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(waits(), 1);
    let session = a.sharing.requests().borrow()[0].session.clone();
    a.sharing.answer(&session, false);
    until("told no", || said(&b) == r#"Share(Declined, "ann")"#).await;
    until("no lists", || notes(&lists) == 0 && a.sharing.members().borrow().is_empty()).await;
    assert!(waits() == 0 && sounds(&b));

    signal(&mut server, &[&a, &b], false).await;
    asks(&b);
    until("asked", || waits() == 1).await;
    let session = a.sharing.requests().borrow()[0].session.clone();
    a.sharing.answer(&session, false);
    // It still says so from before, so this is the one that shows.
    until("told no", || b.sharing.asking().borrow().is_none()).await;
    until("told", || said(&b) == r#"Share(Declined, "ann")"#).await;
    until("forgotten", || a.sharing.lines() == 0 && a.sharing.members().borrow().is_empty()).await;

    asks(&b);
    until("asked", || waits() == 1).await;
    b.sharing.stop_asking();
    until("withdrawn", || waits() == 0).await;

    asks(&b);
    until("asked", || waits() == 1).await;
    a.listening.set_private(true);
    until("not asked about", || waits() == 0).await;
    until("nothing came of it", || said(&b) == r#"Share(NoAnswer, "ann")"#).await;
    until("not to be found", || a.air.adverts().is_empty()).await;
    until("gone", || found(&b).is_empty()).await;
    b.sharing.ask(whose(&a, "ann"));
    until("told", || said(&b) == r#"Share(CantReach, "ann")"#).await;
}

// SHR-147, SHR-149, SHR-151
#[tokio::test(flavor = "multi_thread")]
async fn only_somebody_else_on_the_same_server_is_told_whose_it_is() {
    let (dir, server, lists, a, b, _looks) = two().await;
    let (elsewhere, _) = with_a_mix("other").await;
    let cat = near(dir.path(), 3, "c", &elsewhere.url(), "cat").await;
    let anns = near(dir.path(), 4, "d", &server.url(), "ann").await;
    known(&lists, &[&a, &b, &anns]).await;
    cat.sharing.let_near(true);
    anns.sharing.let_near(true);
    let _looks = (cat.sharing.look_near(true), anns.sharing.look_near(true));
    until("they look", || cat.air.looks() && anns.air.looks()).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    // Bob's hers to find, and not herself.
    until("they're found", || !found(&anns).is_empty() && !found(&b).is_empty()).await;
    assert_eq!((found(&cat), found(&anns)), (vec![], vec!["bob".to_owned()]));
    assert_eq!(found(&b), ["ann"]);

    // The name of a visit can be read on the server. It's no way in without its key.
    let_in(&a, &b).await;
    until("a line", || a.sharing.lines() == 1 && b.sharing.lines() == 1).await;
    let visit = || rooms(&lists).first().and_then(|r| r.members.first().map(|m| m.session.clone()));
    // The line's there before the server hears of him.
    until("written down", || visit().is_some()).await;
    let session = visit().expect("one");
    let dan = near(dir.path(), 5, "e", &server.url(), "dan").await;
    known(&lists, &[&a, &dan]).await;
    dan.sharing.let_near(true);
    let _looks2 = dan.sharing.look_near(true);
    until("found", || found(&dan) == ["ann"]).await;
    let (device, to_device) = (dan.connect.id().into(), a.connect.id().into());
    let ask = Ask { session, device, to_device, ..Ask::default() };
    let hears = dan.sharing.poses(a.connect.id(), ask).await;
    assert!(hears.is_err(), "{hears:?}");
    assert!(a.sharing.lines() == 1 && b.sharing.lines() == 1 && members(&a) == ["bob"]);
}

/// In the car nobody would have been asked.
#[tokio::test(flavor = "multi_thread")]
async fn nobody_near_can_say_theyre_somebody_else() {
    let (_dir, _server, _lists, a, b, _looks) = two().await;
    let (device, to_device) = (b.connect.id(), a.connect.id());
    let ask = || Ask { session: "s".into(), device: device.into(), to_device: to_device.into(), ..Ask::default() };
    for who in ["cat", "nobody there"] {
        let hears = b.sharing.knocks_as(who, a.connect.id(), ask()).await;
        assert!(hears.is_err() && a.sharing.requests().borrow().is_empty(), "{who}: {hears:?}");
    }
}

// SHR-159, SHR-143, SHR-142
#[tokio::test(flavor = "multi_thread")]
async fn nothings_advertised_before_somebody_says_so() {
    let dir = tempfile::tempdir().expect("folder");
    let (server, _lists) = with_a_mix("m1").await;
    let a = near(dir.path(), 1, "a", &server.url(), "ann").await;
    assert!(play(&a, "xyz"));
    until("plays", || sounds(&a)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(a.air.adverts().is_empty() && a.sharing.lets_near().borrow().is_none());
    a.sharing.let_near(true);
    until("found", || a.air.adverts().len() == 1).await;
    let first = a.air.adverts()[0].data.clone();
    a.sharing.let_near(false);
    until("not any more", || a.air.adverts().is_empty()).await;
    assert_eq!(*a.sharing.lets_near().borrow(), Some(false));
    a.sharing.let_near(true);
    until("found", || a.air.adverts().len() == 1).await;
    assert_ne!(a.air.adverts()[0].data[2..], first[2..]);
    // Quitting stops it, and so does another account.
    a.sign_in(&server.url(), "cat").await;
    until("hers has gone", || a.air.adverts().is_empty()).await;
}

/// Once it's stopped for good, how often it had been asked: it also stops for a moment each time it starts afresh.
async fn stops_looking(d: &Near) -> usize {
    loop {
        until("no more looking", || !d.air.looks()).await;
        let asked = d.air.asked();
        tokio::time::sleep(Duration::from_millis(400)).await;
        if asked == d.air.asked() && !d.air.looks() {
            return asked;
        }
    }
}

// SHR-159, SHR-146, SHR-147
#[tokio::test(flavor = "multi_thread")]
async fn nobodys_looked_for_or_called_before_somebody_says_so() {
    let (_dir, server, _lists, a, b, looks) = two().await;
    drop(looks);
    until("not looked for", || !b.air.looks() && found(&b).is_empty()).await;
    let dir = tempfile::tempdir().expect("folder");
    let c = near(dir.path(), 9, "c", &server.url(), "cat").await;
    let _looks = c.sharing.look_near(true);
    let quiet = || tokio::time::sleep(Duration::from_millis(400));
    quiet().await;
    assert_eq!((c.air.asked(), c.sharing.lets_near().borrow().is_none()), (0, true));
    c.sharing.let_near(false);
    quiet().await;
    assert_eq!(c.air.asked(), 0);
    c.sharing.let_near(true);
    until("looks", || c.air.looks()).await;

    // Turned off again, whoever had been found is forgotten at once.
    let _looks2 = b.sharing.look_near(true);
    until("found", || found(&b) == ["ann"]).await;
    b.sharing.let_near(false);
    assert!(found(&b).is_empty());
    let before = stops_looking(&b).await;
    quiet().await;
    assert_eq!((b.air.asked(), found(&b)), (before, vec![]));

    // Nor for the host of the queue it's in, when the line goes.
    b.sharing.let_near(true);
    until("found", || found(&b) == ["ann"]).await;
    let_in(&a, &b).await;
    until("a line", || a.sharing.lines() == 1 && b.sharing.lines() == 1).await;
    b.sharing.let_near(false);
    let before = stops_looking(&b).await;
    a.sharing.cut();
    b.sharing.cut();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!((b.air.asked(), a.sharing.lines()), (before, 0));
    assert!(b.sharing.joined().borrow().is_some());
}

/// Somebody who's only near isn't anybody to a device with no Bluetooth.
#[tokio::test(flavor = "multi_thread")]
async fn a_computer_without_it_does_without() {
    let (_server, _lists) = with_a_mix("m1").await;
    let a = super::tests::device("a");
    let _looks = a.sharing.look_near(true);
    a.sharing.let_near(true);
    assert_eq!(*a.sharing.bluetooth().borrow(), crate::bluetooth::Radio::None);
    assert_eq!(a.sharing.near(), Vec::<Someone>::new());
}
