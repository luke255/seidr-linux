//! `LockCallTest`, ported, on two devices of one engine each, and what somebody near might try.

use seidr_core::names;
use seidr_core::synced::{Comment, List as Which, Set, devices, read};

use super::super::own_tests::{List, Lists, server};
use super::super::tests::{Device, device};
use super::*;
use crate::accounts::Tried;
use crate::testing::{Server, until};
use tokio::net::TcpStream;

/// Kit's lock is on `tv`; ann, who added them, is on `phone`.
struct Home {
    server: Server,
    lists: Lists,
    tv: Device,
    phone: Device,
    kit: AccountId,
}

impl Home {
    async fn new() -> Home {
        let (server, lists) = server().await;
        let (tv, phone) = (device("Living room TV"), device("phone"));
        phone.sign_in(&server.url(), "Ann").await;
        tv.sign_in_as(Login { kid_of: Some("ann".into()), ..Login::new(server.url(), "kit", "right") }).await;
        let kit = tv.in_use().borrow().account.as_ref().and_then(|w| w.id().cloned()).expect("kit");
        let home = Home { server, lists, tv, phone, kit };
        until("both listed", || home.has("Ann", &home.phone) && home.has("kit", &home.tv)).await;
        home.at_the_lock().await;
        home
    }

    fn has(&self, owner: &str, device: &Device) -> bool {
        let set = |l: &List| read(Which::Profile, Some(&l.comment));
        let lists = lock(&self.lists);
        let mut hers = lists.values().filter(|l| l.owner == owner && l.name == names::PROFILE);
        hers.any(|l| devices::read(&set(l), clock::now_ms()).contains_key(device.connect.id()))
    }

    async fn at_the_lock(&self) {
        assert!(self.tv.accounts.set_lock(&self.kit, "1234".into()).await);
        self.tv.accounts.ask();
        self.tv.accounts.someone_else();
        self.tv.accounts.pick(&self.kit);
        until("at the lock", || matches!(self.tv.accounts.watch().borrow().stage, Stage::Code { .. })).await;
        until("welcoming", || self.tv.connect.welcomes_as().borrow().is_some()).await;
    }

    fn is_locked(&self) -> bool {
        self.tv.accounts.account(&self.kit).expect("here").locked
    }

    /// `from` takes the lock off `peer`, saying `yes`. What it was asked, too.
    async fn off(&self, from: &Device, peer: Peer, yes: bool) -> (LockOff, Option<(String, String)>) {
        let (mut asks, connect) = (from.connect.lock_ask(), from.connect.clone());
        let done = tokio::spawn(async move { connect.take_lock_off(peer).await });
        let mut asked = None;
        while !done.is_finished() {
            if let Some(ask) = asks.borrow_and_update().clone() {
                asked = Some((ask.account.clone(), ask.device.clone()));
                ask.answer.give(yes);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        (done.await.expect("no panic"), asked)
    }

    /// A line to the TV as `mine`, and what it says to `vouch` for.
    async fn says(&self, mine: Identity, user: &str) -> Result<(Mouth, Ear, Message), Trouble> {
        let stream = TcpStream::connect(("127.0.0.1", self.tv.connect.port())).await?;
        let (mut mouth, mut ear, _) = shake(stream, Handshake::meet(mine, random())).await?;
        mouth.say(&Message::Vouch { user: user.into() }).await?;
        let said = ear.next_within(Duration::from_secs(8)).await?;
        Ok((mouth, ear, said))
    }
}

fn off() -> LockOff {
    LockOff::Off { account: "kit".into(), device: "Living room TV".into() }
}

fn asked() -> Option<(String, String)> {
    Some(("kit".into(), "Living room TV".into()))
}

#[tokio::test(flavor = "multi_thread")]
async fn the_grown_ups_phone_takes_it_off() {
    let h = Home::new().await;
    assert!(!h.phone.finds(&h.tv).await.forgot);
    // Not while Forgot isn't open.
    let peer = h.phone.finds(&h.tv).await;
    assert!(matches!(h.off(&h.phone, peer, true).await, (LockOff::Failed(_), None)));
    assert_eq!(h.tv.connect.who_can_help(&h.kit), ["kit", "ann"]);
    let forgot = h.tv.connect.forgot(&h.kit).expect("here");
    let peer = h.phone.finds(&h.tv).await;
    assert!(peer.forgot && peer.guest);
    // Not without a yes, and wrong codes make no difference.
    assert_eq!(h.off(&h.phone, peer.clone(), false).await, (LockOff::Cancelled, asked()));
    assert!(h.is_locked());
    for _ in 0..5 {
        h.tv.accounts.try_code(&h.kit, "0000".into()).await;
    }
    assert!(h.tv.accounts.must_wait(&h.kit).is_some());
    let taken = tokio::spawn(async move { forgot.taken_off().await });
    assert_eq!(h.off(&h.phone, peer.clone(), true).await, (off(), asked()));
    tokio::time::timeout(Duration::from_secs(5), taken).await.expect("told").expect("no panic");
    until("open", || h.tv.accounts.watch().borrow().stage == Stage::App).await;
    assert!(!h.is_locked() && h.tv.accounts.must_wait(&h.kit).is_none());
    assert!(!h.tv.connect.is_forgotten(), "not said any more");
}

#[tokio::test(flavor = "multi_thread")]
async fn another_name_doesnt_make_it_theirs() {
    let h = Home::new().await;
    let mallorys = device("mallory's");
    mallorys.sign_in(&h.server.url(), "mallory").await;
    until("listed", || h.has("mallory", &mallorys)).await;
    let _forgot = h.tv.connect.forgot(&h.kit).expect("here");
    let peer = mallorys.finds(&h.tv).await;
    // As themselves.
    assert!(matches!(h.off(&mallorys, peer, true).await, (LockOff::Failed(_), None)));
    // By somebody else's name, or with a key that's in nobody's list.
    let theirs = || async { mallorys.connect.identity().await.clone() };
    for mine in [theirs().await, fresh()] {
        for user in ["ann", "kit", "mallory", ""] {
            let said = h.says(mine.clone(), user).await;
            let (mut mouth, mut ear, said) = said.unwrap_or_else(|e| panic!("{user}: {e}"));
            assert!(matches!(said, Message::Ended { .. }), "{user}: {said:?}");
            _ = mouth.say(&Message::Unlock).await;
            assert!(ear.next_within(Duration::from_secs(8)).await.is_err());
        }
    }
    // Asked for without saying who.
    let stream = TcpStream::connect(("127.0.0.1", h.tv.connect.port())).await.expect("reached");
    let (mut mouth, mut ear, _) = shake(stream, Handshake::meet(fresh(), random())).await.expect("met");
    mouth.say(&Message::Unlock).await.expect("said");
    assert!(ear.next_within(Duration::from_secs(8)).await.is_err());
    assert!(h.is_locked());
}

#[tokio::test(flavor = "multi_thread")]
async fn closed_before_or_while_theyre_asked_its_too_late() {
    let h = Home::new().await;
    let forgot = h.tv.connect.forgot(&h.kit).expect("here");
    let ann = h.phone.connect.identity().await.clone();
    let (mut mouth, mut ear, said) = h.says(ann.clone(), "ann").await.expect("reached");
    let Message::Locked { account, id, name } = said else { panic!("{said:?}") };
    assert_eq!((&*account, &*id, &*name), ("kit", h.tv.connect.id(), "Living room TV"));
    // One at a time, of those who may.
    assert!(h.says(ann.clone(), "Ann ").await.is_err());
    drop(forgot);
    mouth.say(&Message::Unlock).await.expect("said");
    let said = ear.next_within(Duration::from_secs(8)).await;
    assert!(matches!(said, Ok(Message::SignedIn { error: Some(_) })), "{said:?}");
    assert!(h.is_locked());
    assert!(h.says(ann, "ann").await.is_err(), "nor can anyone call now");
}

/// The server's slow to say whose a stranger's key is. (Android's took the one place there is first.)
#[tokio::test(flavor = "multi_thread")]
async fn somebody_who_may_not_doesnt_keep_out_who_may() {
    let h = Home::new().await;
    let _forgot = h.tv.connect.forgot(&h.kit).expect("here");
    let peer = h.phone.finds(&h.tv).await;
    let which = lock(&h.tv.connect.forgotten).clone().expect("open");
    // It hangs on, having been turned down.
    let line = h.says(fresh(), "ann").await.expect("answered");
    assert!(which.line.try_lock().is_ok());
    assert_eq!(h.off(&h.phone, peer, true).await.0, off());
    drop(line);
}

/// Something near advertises as ann's tablet, and passes every byte on to the TV.
#[tokio::test(flavor = "multi_thread")]
async fn passed_on_to_another_device_it_says_which_that_is() {
    let h = Home::new().await;
    let _forgot = h.tv.connect.forgot(&h.kit).expect("here");
    let peer = h.phone.finds(&h.tv).await;
    let other = Peer { id: "tablet".into(), name: "ann's tablet".into(), ..peer.clone() };
    assert!(matches!(h.off(&h.phone, other, true).await, (LockOff::Failed(_), None)));
    assert!(h.is_locked());
    // By the TV's own id, only the name's false: it's the TV's that's asked about.
    let named = Peer { name: "ann's tablet".into(), ..peer };
    assert_eq!(h.off(&h.phone, named, false).await, (LockOff::Cancelled, asked()));
}

/// Whoever's near can answer, but not as a device the server knows.
#[tokio::test(flavor = "multi_thread")]
async fn a_device_that_isnt_what_it_says_is_told_nothing() {
    let h = Home::new().await;
    let _forgot = h.tv.connect.forgot(&h.kit).expect("here");
    let peer = h.phone.finds(&h.tv).await;
    let calls = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let port = calls.local_addr().expect("one").port();
    let heard = tokio::spawn(async move {
        let (stream, _) = calls.accept().await.expect("called");
        let takes = seidr_core::connect::Takes::network(None, true, Box::new(|_| None)).or_for_a_lock(true);
        let (_mouth, mut ear, _) = shake(stream, Handshake::answer(takes, fresh(), random())).await.expect("met");
        ear.next_within(Duration::from_secs(8)).await
    });
    let fake = Peer { port: port.into(), ..peer };
    assert!(matches!(h.off(&h.phone, fake, true).await, (LockOff::Failed(_), None)));
    assert!(heard.await.expect("no panic").is_err());
}

/// The server's last word does without it, but none at all isn't a no.
#[tokio::test(flavor = "multi_thread")]
async fn without_the_server_what_it_last_said_will_do() {
    let h = Home::new().await;
    for d in [&h.tv, &h.phone] {
        d.listing.refresh().await.ok();
    }
    let who = h.tv.accounts.who(&h.kit).expect("kit");
    let seen = h.tv.accounts.lists_of(&h.kit).await.expect("lists");
    assert!(devices::is_theirs(&seen, "ann", None, h.phone.connect.identity().await.public(), clock::now_ms()));
    let _ = h.tv.clients.of(&who).screens.playlists().await.expect("kept");
    let id = h.phone.in_use().borrow().account.as_ref().and_then(|w| w.id().cloned()).expect("ann");
    let ann = h.phone.accounts.who(&id).expect("ann");
    let _ = h.phone.clients.of(&ann).screens.playlists().await.expect("kept");
    h.server.answer(|_| crate::testing::Answer::status(503));
    let _forgot = h.tv.connect.forgot(&h.kit).expect("here");
    let peer = h.phone.finds(&h.tv).await;
    assert_eq!(h.off(&h.phone, peer, true).await, (off(), asked()));
}

/// A device that has ever been told whether to ask who's listening may have anybody at it.
#[tokio::test(flavor = "multi_thread")]
async fn where_anyone_can_say_theyre_ann_it_takes_anns_password() {
    let h = Home::new().await;
    assert_eq!(h.phone.connect.may_take_locks_off(), May::Yes);
    assert_eq!(h.tv.connect.may_take_locks_off(), May::No, "at a lock");
    // Told not to by a kid who picked ann, for all this device knows; and a lock they've put on her doesn't help.
    h.phone.accounts.set_asks_who(Some(true));
    h.phone.accounts.set_asks_who(Some(false));
    let ann = h.phone.in_use().borrow().account.as_ref().and_then(|w| w.id().cloned()).expect("ann");
    assert!(h.phone.accounts.set_lock(&ann, "1111".into()).await);
    assert_eq!(h.phone.connect.may_take_locks_off(), May::Password);
    let _forgot = h.tv.connect.forgot(&h.kit).expect("here");
    let peer = h.phone.finds(&h.tv).await;
    let (mut asks, connect) = (h.phone.connect.lock_ask(), h.phone.connect.clone());
    let done = tokio::spawn(async move { connect.take_lock_off(peer).await });
    let ask = asks.wait_for(Option::is_some).await.expect("asked").clone().expect("some");
    assert_eq!(ask.password.as_ref(), Some(&ann));
    // Wrong ones add up by themselves, whatever's done to her lock here.
    h.server.answer(|_| crate::testing::Answer::refused(40, "Wrong username or password"));
    for n in 1..=5 {
        let tried = h.phone.accounts.is_password(&ann, Secret::new("guess")).await;
        assert_eq!(tried, if n < 5 { Tried::Wrong } else { Tried::Wait });
    }
    h.phone.accounts.remove_lock(&ann).await;
    assert_eq!(h.phone.accounts.is_password(&ann, Secret::new("right")).await, Tried::Wait);
    assert!(h.phone.accounts.must_wait(&ann).is_none(), "her own code can still be tried");
    ask.answer.give(false);
    assert_eq!(done.await.expect("no panic"), LockOff::Cancelled);
    assert!(h.is_locked());
}

/// `Set` is only what a list says; nobody's in it for longer than it counts.
#[tokio::test(flavor = "multi_thread")]
async fn one_not_heard_of_for_three_months_doesnt_count() {
    let h = Home::new().await;
    let _forgot = h.tv.connect.forgot(&h.kit).expect("here");
    let ann = h.phone.connect.identity().await.clone();
    {
        let old = clock::now_ms() - devices::COUNTS_MS;
        let set = devices::put(&Set::new(), h.phone.connect.id(), &keys::fingerprint(ann.public()), old);
        let mut lists = lock(&h.lists);
        let hers = lists.values_mut().find(|l| l.owner == "Ann" && l.name == names::PROFILE).expect("hers");
        hers.comment = Comment::next(None, set, old).write();
    }
    let (.., said) = h.says(ann, "ann").await.expect("answered");
    assert!(matches!(said, Message::Ended { .. }), "{said:?}");
}
