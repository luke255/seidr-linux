//! Against a pretend BlueZ and pretend sockets ([`testing`]).

use super::testing::{Advert, Pretend};
use super::*;
use crate::testing::until;

const A: &str = "AA:00:00:00:00:01";
const B: &str = "BB:00:00:00:00:02";
const TAG: &str = "0011223344556677";

fn start(ways: Ways) -> (Arc<Bluetooth>, mpsc::Receiver<Line>, Option<Task<()>>) {
    let (b, calls) = Bluetooth::new(Some(ways), Worker::new(tokio::runtime::Handle::current()), Pace(20));
    b.allow(true);
    let going = b.start();
    (b, calls, going)
}

fn host(tag: &str, eager: bool) -> Option<(String, bool)> {
    Some((tag.to_owned(), eager))
}

// SHR-142, SHR-143, SHR-144, SHR-145, SHR-146
#[tokio::test(flavor = "multi_thread")]
async fn one_advertises_and_the_other_finds_it_and_calls() {
    let (dir, other) = (tempfile::tempdir().expect("folder"), tempfile::tempdir().expect("folder"));
    let (a, b) = (Pretend::new(dir.path(), A).await, Pretend::new(dir.path(), B).await);
    let far = Pretend::new(other.path(), "CC:00:00:00:00:03").await;
    let (host_, mut calls, _going) = start(a.ways());
    let (guest, _calls, _going2) = start(b.ways());
    let (stranger, _calls2, _going3) = start(far.ways());
    until("on", || host_.is_on() && guest.is_on() && stranger.is_on()).await;
    assert!(a.adverts().is_empty() && !b.looks());

    host_.host(host(TAG, false));
    until("advertised", || !a.adverts().is_empty()).await;
    let psm = a.adverts()[0].data[1];
    let data = [&[1, psm][..], &[0, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77]].concat();
    assert_eq!(a.adverts(), [Advert { data: data.clone(), every: 1000 }]);
    // Eager is another advert, by the same number.
    host_.host(host(TAG, true));
    until("more often", || a.adverts() == [Advert { data: data.clone(), every: 250 }]).await;

    // Heard again and again, though the adapter tells only once each time it's started.
    let mut heard = guest.heard();
    let looking = guest.look(true);
    for _ in 0..3 {
        let spot = tokio::time::timeout(Duration::from_secs(5), heard.recv()).await.expect("heard").expect("a spot");
        assert_eq!((spot.tag.as_str(), spot.psm, spot.address.random), (TAG, psm, true));
    }
    drop(looking);
    until("not looking", || !b.looks()).await;
    assert!(guest.find("ffffffffffffffff").await.is_none());
    assert!(stranger.find(TAG).await.is_none());

    let spot = guest.find(TAG).await.expect("found");
    let looking = guest.look(true);
    let mine = guest.dial(&spot).await.expect("a line");
    let theirs = calls.recv().await.expect("a call");
    assert_eq!((mine.most, theirs.most), (100, 100));
    // It looks again after.
    until("looks", || b.looks()).await;
    drop(looking);

    host_.host(None);
    until("not found any more", || a.adverts().is_empty()).await;
    assert!(guest.dial(&spot).await.is_err());
}

// SHR-142, SHR-156, SHR-157
#[tokio::test(flavor = "multi_thread")]
async fn its_off_or_restarted_and_comes_back_by_itself() {
    let dir = tempfile::tempdir().expect("folder");
    let a = Pretend::new(dir.path(), A).await;
    let (it, _calls, _going) = start(a.ways());
    let radio = it.radio();
    until("on", || it.is_on()).await;
    it.host(host(TAG, false));
    let _looking = it.look(false);
    until("both", || !a.adverts().is_empty() && a.looks()).await;
    a.turn(false).await;
    until("off", || *radio.borrow() == Radio::Off).await;
    a.turn(true).await;
    until("both again", || !a.adverts().is_empty() && a.looks()).await;
    a.restarts().await;
    until("and again", || !a.adverts().is_empty() && a.looks()).await;
}

// SHR-159
#[tokio::test(flavor = "multi_thread")]
async fn it_does_nothing_until_it_may() {
    let dir = tempfile::tempdir().expect("folder");
    let (a, b) = (Pretend::new(dir.path(), A).await, Pretend::new(dir.path(), B).await);
    let (host_, _calls, _going) = start(a.ways());
    let (it, _calls2, _going2) = start(b.ways());
    until("on", || host_.is_on() && it.is_on()).await;
    host_.host(host(TAG, false));
    let spot = it.find(TAG).await.expect("found");
    let _looking = it.look(true);
    it.host(host(TAG, false));
    until("both", || b.looks() && !b.adverts().is_empty()).await;
    it.allow(false);
    until("neither", || !b.looks() && b.adverts().is_empty()).await;
    let before = b.asked();
    assert!(it.find(TAG).await.is_none());
    assert_eq!(it.dial(&spot).await.err().map(|e| e.kind()), Some(io::ErrorKind::PermissionDenied));
    assert_eq!(b.asked(), before);
    it.allow(true);
    until("both again", || b.looks() && !b.adverts().is_empty()).await;
}

// SHR-156, SHR-160
#[tokio::test(flavor = "multi_thread")]
async fn without_sockets_or_a_bus_theres_none() {
    let dir = tempfile::tempdir().expect("folder");
    let a = Pretend::new(dir.path(), A).await;
    let (it, _calls, _going) = start(a.ways_if(false));
    let nowhere = Ways { bus: Some(format!("unix:path={}/none", dir.path().display())), ..a.ways() };
    let (none, _calls2, _going2) = start(nowhere);
    it.host(host(TAG, false));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!((*it.radio().borrow(), *none.radio().borrow()), (Radio::None, Radio::None));
    assert!(a.adverts().is_empty());
}
