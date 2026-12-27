//! What somebody near, or on the same server, might try with an app of their own. Each of these worked before protocol 7.

use seidr_core::connect::Takes;
use seidr_core::names;
use seidr_core::queue::Context;
use seidr_core::share::{Ask, ShareNote};
use seidr_core::synced::{Comment, Set, devices};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};

use super::away::Moved;
use super::away_tests::{agree, current, from, key_of, queued, sounds, timed};
use super::own_tests::{List, server};
use super::share_tests::asking;
use super::tests::Device;
use super::*;
use crate::testing::until;

/// `of`'s advert, copied by something that answers at `port`.
fn copied(a: &Device, of: &Device, port: u16) {
    let said = of.connect.txt(&of.connect.posture.borrow());
    let txt = said.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
    let at = vec![std::net::Ipv4Addr::LOCALHOST.into()];
    a.connect.hear(&a.connect.found, Heard::Is(of.connect.id().into(), Found { txt, addresses: at, port }, vec![]));
}

/// Passes an own device's calls on to `real`, and answers a stranger's itself.
async fn between(calls: TcpListener, real: u16) {
    while let Ok((mut from, _)) = calls.accept().await {
        tokio::spawn(async move {
            let mut magic = [0; 4];
            while from.peek(&mut magic).await? < 4 {}
            if magic.starts_with(b"SLC") {
                let mut to = TcpStream::connect(("127.0.0.1", real)).await?;
                tokio::io::copy_bidirectional(&mut from, &mut to).await?;
            } else {
                let takes = Takes::network(None, true, Box::new(|_| None));
                let mine = Identity::new(&[7; 32]).expect("a key");
                _ = shake(from, answers(takes, mine)).await;
            }
            std::io::Result::Ok(())
        });
    }
}

fn answers(takes: Takes, identity: Identity) -> Handshake {
    Handshake::answer(takes, identity, random())
}

/// Kept, it could pose as that device later and be sent the login.
#[tokio::test(flavor = "multi_thread")]
async fn whoever_passes_an_own_devices_call_on_cant_have_a_key_of_theirs_kept() {
    let (server, _lists) = server().await;
    let (a, b) = (timed("a"), timed("b"));
    a.sign_in(&server.url(), "ann").await;
    b.sign_in(&server.url(), "ann").await;
    a.connect.look(true);
    let calls = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let port = calls.local_addr().expect("one").port();
    let relay = tokio::spawn(between(calls, b.connect.port()));
    copied(&a, &b, port);
    let peer = a.connect.devices().borrow().first().cloned().expect("listed");
    assert!(!peer.guest && a.queue.start(&from("xyz"), Some(0), &Context::default(), Some(false)));
    assert_eq!(a.connect.play_on(Some(peer.clone())).await, Moved::Done);
    until("a key's kept", || key_of(&a, &peer).is_some()).await;
    let theirs = keys::fingerprint(b.connect.identity().await.public());
    assert_eq!(key_of(&a, &peer), Some(theirs));
    relay.abort();
}

/// Four bytes from anything near, and the music would go on there with nobody driving it.
#[tokio::test(flavor = "multi_thread")]
async fn only_the_device_itself_can_say_its_done_playing_for_someone() {
    let (server, _lists) = server().await;
    let (a, b) = (timed("a"), timed("b"));
    a.sign_in(&server.url(), "ann").await;
    let peer = a.finds(&b).await;
    assert!(a.queue.start(&from("xyz"), Some(0), &Context::default(), Some(false)));
    assert_eq!(a.connect.play_on(Some(peer.clone())).await, Moved::Done);
    agree("there", &a, &b).await;
    until("a key's kept", || key_of(&a, &peer).is_some()).await;
    for says in [&b"SLC3"[..], b"SLC2", b"SLG1", b""] {
        let calls = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        copied(&a, &b, calls.local_addr().expect("one").port());
        a.connect.cut_off();
        a.connect.come_back();
        let called = tokio::time::timeout(Duration::from_secs(20), calls.accept()).await;
        let (mut call, _) =
            called.unwrap_or_else(|_| panic!("not called for {:?}", String::from_utf8_lossy(says))).expect("called");
        call.write_all(says).await.expect("said");
        call.shutdown().await.expect("hung up");
        drop((call, calls));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(a.connect.plays_on().borrow().is_some(), "taken for over: {:?}", String::from_utf8_lossy(says));
        a.connect.meet(&b.connect);
        a.connect.come_back();
        until("back", || a.connect.on_a_line()).await;
        a.queue.next();
        agree("driven again", &a, &b).await;
    }
    assert!(sounds(&b) && !sounds(&a));
    assert_eq!((queued(&a), current(&a)), (queued(&b), current(&b)));
}

#[tokio::test(flavor = "multi_thread")]
async fn it_says_so_itself_when_somebodys_signed_in_there_meanwhile() {
    let (server, _lists) = server().await;
    let (a, b) = (timed("a"), timed("b"));
    a.sign_in(&server.url(), "ann").await;
    let peer = a.finds(&b).await;
    assert!(a.queue.start(&from("xyz"), Some(0), &Context::default(), Some(false)));
    assert_eq!(a.connect.play_on(Some(peer)).await, Moved::Done);
    agree("there", &a, &b).await;
    // Out of reach while it changes hands.
    let calls = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    copied(&a, &b, calls.local_addr().expect("one").port());
    a.connect.cut_off();
    a.connect.come_back();
    calls.accept().await.expect("called");
    b.sign_in(&server.url(), "bob").await;
    assert!(a.connect.plays_on().borrow().is_some());
    a.connect.meet(&b.connect);
    a.connect.come_back();
    until("it's over", || a.connect.plays_on().borrow().is_none()).await;
    assert_eq!((queued(&a), sounds(&a)), ("xyz".into(), false));
}

/// What anybody else's list says of a device is only what they wrote. Its own person's is as good as having met it.
#[tokio::test(flavor = "multi_thread")]
async fn only_her_own_list_says_which_devices_are_hers() {
    let (server, lists) = server().await;
    let (a, b, poser) = (timed("a"), timed("b"), timed("c"));
    a.sign_in(&server.url(), "ann").await;
    let peer = a.finds(&b).await;
    let poser = poser.poses_as(&b).await;
    let theirs = keys::fingerprint(poser.connect.identity().await.public());
    let set = devices::put(&Set::new(), b.connect.id(), &theirs, clock::now_ms());
    let comment = Comment::next(None, set, clock::now_ms()).write();
    let list = List { name: names::PROFILE.into(), comment, owner: "mallory".into(), public: true, ..List::default() };
    lock(&lists).insert("m1".into(), list);
    a.listing.refresh().await.expect("a listing");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(a.connect.known_keys(&peer), Vec::<String>::new());
    // Signed in there, it's in hers, though this one has never called it.
    b.sign_in(&server.url(), "ann").await;
    let its = keys::fingerprint(b.connect.identity().await.public());
    let hears = async || {
        a.listing.refresh().await.expect("a listing");
        tokio::time::sleep(Duration::from_millis(50)).await;
        a.connect.known_keys(&peer) == [its.clone()]
    };
    for i in 0.. {
        if hears().await {
            break;
        }
        assert!(i < 100, "never listed");
    }
    // Something else that says it's that device, and takes guests, isn't sent the login.
    let guest = a.finds(&poser).await;
    assert!(guest.guest);
    let e = a.connect.dial(&guest, false, None, false).await.err();
    assert!(matches!(e, Some(Trouble::KeyUnknown)), "{e:?}");
    // Signed out of there, it isn't hers any more.
    let id = b.in_use().borrow().account.as_ref().and_then(|w| w.id().cloned()).expect("ann");
    b.accounts.sign_out(&id).await;
    for i in 0.. {
        if !hears().await {
            break;
        }
        assert!(i < 100, "still listed");
    }
    assert!(a.connect.known_keys(&peer).is_empty());
}

/// Anyone on the server can read what a visit's called.
#[tokio::test(flavor = "multi_thread")]
async fn a_visit_that_two_people_come_as_is_nobodys() {
    let (server, lists) = server().await;
    let a = timed("a");
    a.sign_in(&server.url(), "ann").await;
    assert!(a.queue.start(&from("xyz"), Some(0), &Context::default(), Some(false)));
    until("plays", || sounds(&a)).await;
    let write = |id: &str, owner: &str, key: &str| {
        let ask = Ask { key: Some(BASE64.encode(key)), ..asking(&a, "visit", vec![]) };
        let comment = ShareNote::ask(ask).to_comment().expect("a comment");
        let list = List { name: names::QUEUE.into(), comment, owner: owner.into(), public: true, ..List::default() };
        lock(&lists).insert(id.into(), list);
    };
    let asked = || a.sharing.requests().borrow().iter().map(|r| r.user.clone()).collect::<Vec<_>>();
    let key = || a.sharing.key_of("visit").map(|k| String::from_utf8(k).expect("text"));
    write("q1", "bob", "bob's");
    write("q2", "mallory", "mallory's");
    a.listing.refresh().await.expect("a listing");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!((asked(), key()), (vec![], None));
    // The copy came later, as it would.
    lock(&lists).remove("q2");
    a.listing.refresh().await.expect("a listing");
    until("bob asks", || asked() == ["bob"]).await;
    write("q2", "mallory", "mallory's");
    a.listing.refresh().await.expect("a listing");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!((asked(), key().as_deref()), (vec!["bob".to_owned()], Some("bob's")));
    a.sharing.answer("visit", true);
    a.listing.refresh().await.expect("a listing");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(key().as_deref(), Some("bob's"));
}
