//! What somebody near, or on the same server, might try with an app of their own. Each of these worked before protocol 7.

use seidr_core::connect::message::Guest;
use seidr_core::connect::{QueueEntry, RemoteOp, Takes};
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
use super::tests::{Device, Sender, guest, patient};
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
    // The next song takes a moment to start.
    until("it plays there, and only there", || sounds(&b) && !sounds(&a)).await;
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

/// Whoever has called `of` as a guest, and said hello.
async fn stranger(of: &Device, verify: bool) -> (Mouth, Ear) {
    let stream = TcpStream::connect(("127.0.0.1", of.connect.port())).await.expect("reached");
    let (mut mouth, mut ear, _) = shake(stream, Handshake::dial_guest(fresh(), random())).await.expect("taken");
    let hello = Hello { id: "x".into(), name: "x".into(), version: PROTOCOL, verify, visit: false, key: None };
    mouth.say(&Message::Hello(hello)).await.expect("said");
    let said = ear.next().await;
    assert!(matches!(said, Ok(Message::Hello(_))), "{said:?}");
    (mouth, ear)
}

/// Android closed on this. Here it stopped whoever's music it was, for nobody's.
#[tokio::test(flavor = "multi_thread")]
async fn an_address_that_isnt_one_is_hung_up_on() {
    let (server, _lists) = server().await;
    let a = timed("a");
    a.sign_in(&server.url(), "ann").await;
    a.connect.let_anyone_play(true);
    // Not what it welcomed as while it was nobody's.
    until("open", || a.connect.posture.borrow().open).await;
    for url in ["http://[", "", "http://a b/", "http://:80", "http://x:99999"] {
        for signs_in in [false, true] {
            let (mut mouth, mut ear) = stranger(&a, false).await;
            let (url, username) = (url.to_owned(), "x".to_owned());
            let wants = if signs_in {
                Message::SignIn(SignIn { url, username, ..SignIn::default() })
            } else {
                Message::Guest(Box::new(Guest { url, username, session: "s".into(), ..Guest::default() }))
            };
            mouth.say(&wants).await.expect("said");
            let said = ear.next_within(Duration::from_secs(8)).await;
            assert!(matches!(said, Err(Trouble::Gone | Trouble::Io(_))), "{said:?}");
        }
    }
    assert!(a.connect.visit().borrow().is_none() && a.in_use().borrow().account.is_some());
}

/// Nothing a player or a list on screen would choke on.
#[tokio::test(flavor = "multi_thread")]
async fn numbers_and_keys_that_cant_be_do_no_harm() {
    let (server, _lists) = server().await;
    let (a, b) = (timed("a"), timed("b"));
    a.sign_in(&server.url(), "ann").await;
    let peer = a.sees(&b).await;
    let mut s = Sender::call(&a, &peer, guest(&server.url(), "ann", "s")).await;
    let song = |key: &str| QueueEntry { duration: i32::MIN, ctx_index: i32::MIN, ..QueueEntry::new(key, "x", "x") };
    let three = || vec![song("k"), song("k"), song("k#1")];
    for (index, position_ms) in [(i32::MIN, i64::MIN), (i32::MAX, i64::MAX)] {
        let (entries, play, shuffle) = (three(), Some(true), None);
        s.ask(RemoteOp::SetQueue { entries, index, position_ms, play, shuffle, repeat: Some(index) }).await;
        s.ask(RemoteOp::Add { index, entries: three() }).await;
        s.ask(RemoteOp::Move { from: index, to: index, new_index: index }).await;
        s.ask(RemoteOp::Remove { from: index, to: index }).await;
        s.ask(RemoteOp::Seek { index: 1, position_ms, command: 0 }).await;
        s.ask(RemoteOp::Seek { index, position_ms, command: index }).await;
        s.ask(RemoteOp::Repeat { mode: index }).await;
        s.ask(RemoteOp::Volume { volume: index, step: index }).await;
        let shown = b.queue.shown();
        let keys: BTreeSet<_> = shown.queue.entries().iter().map(|e| e.key.clone()).collect();
        assert_eq!((shown.queue.entries().len(), keys.len()), (6, 6));
    }
    s.ask(super::tests::set(&["y"], true)).await;
    until("plays on", || sounds(&b) && current(&b) == "y").await;
}

/// Each holds a socket while it's listened to, and there are only so many.
#[tokio::test(flavor = "multi_thread")]
async fn callers_who_say_nothing_dont_keep_anybody_out() {
    let (server, _lists) = server().await;
    let (a, b) = (timed("a"), patient("b"));
    a.sign_in(&server.url(), "ann").await;
    let peer = a.sees(&b).await;
    let mut idle = vec![];
    for i in 0..30 {
        if i % 2 == 0 {
            idle.push(TcpStream::connect(("127.0.0.1", b.connect.port())).await.expect("reached"));
        } else {
            // A guest that has said hello was waited for much longer.
            let (mouth, ear) = stranger(&b, true).await;
            tokio::spawn(async move { (mouth, { ear }.next().await.is_err()) });
        }
    }
    let gone = async |s: &mut TcpStream| {
        let mut byte = [0; 1];
        let read = tokio::io::AsyncReadExt::read(s, &mut byte);
        matches!(tokio::time::timeout(Duration::from_millis(500), read).await, Ok(Ok(0) | Err(_)))
    };
    assert!(gone(&mut idle[0]).await && gone(&mut idle[8]).await && !gone(&mut idle[14]).await);
    let mut s = Sender::call(&a, &peer, guest(&server.url(), "ann", "s")).await;
    s.ask(super::tests::set(&["x"], false)).await;
    // Nor does one session have more lines than it needs.
    let mut more = vec![];
    for _ in 0..4 {
        more.push(Sender::call(&a, &peer, guest(&server.url(), "ann", "s")).await);
    }
    s.is_cut_off().await;
    assert_eq!(b.connect.lines(), 4);
}
