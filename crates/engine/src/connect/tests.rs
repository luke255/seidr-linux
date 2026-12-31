//! Two engines on this computer, each told of the other by hand: nothing's said on the network.

use seidr_core::connect::RemoteOp;
use seidr_core::connect::message::{ENDED, Guest, IDLE, QueueEntry, READY, SEEK_NEXT, SEEK_PREVIOUS_ITEM, State};

use super::*;
use crate::bluetooth::Ways;
use crate::server::tests::quick;
use crate::sound::testing::Paper;
use crate::testing::{Answer, Asked, FakeKeys, Server, until};
use crate::{Dirs, Engine, Setup};

pub(super) fn silence(secs: usize) -> Vec<u8> {
    let (rate, data) = (8000u32, vec![0u8; secs * 16000]);
    let mut all = b"RIFF".to_vec();
    all.extend((36 + data.len() as u32).to_le_bytes());
    all.extend(b"WAVEfmt ");
    all.extend(16u32.to_le_bytes());
    all.extend([1, 0, 1, 0]);
    all.extend(rate.to_le_bytes());
    all.extend((rate * 2).to_le_bytes());
    all.extend([2, 0, 16, 0]);
    all.extend(b"data");
    all.extend((data.len() as u32).to_le_bytes());
    all.extend(data);
    all
}

pub(super) fn answer(a: &Asked) -> Answer {
    let (salt, token) = (a.field("s").unwrap_or_default(), a.field("t").unwrap_or_default());
    match a.what() {
        "login" => Answer::json(r#"{"token":"t"}"#),
        _ if token != seidr_core::server::md5(&format!("right{salt}")) => {
            Answer::refused(40, "Wrong username or password")
        }
        "stream" | "download" => Answer::new(200, "audio/wav", silence(3)),
        "getPlaylists" => Answer::ok(r#""playlists":{}"#),
        // So the password's all their devices have to know each other by.
        "createPlaylist" => Answer::refused(50, "Not here"),
        _ => Answer::ok(""),
    }
}

pub(super) struct Device {
    e: Engine,
    pub paper: Paper,
    dir: Arc<tempfile::TempDir>,
    keys: Arc<FakeKeys>,
}

impl std::ops::Deref for Device {
    type Target = Engine;
    fn deref(&self) -> &Engine {
        &self.e
    }
}

pub(super) fn device(name: &str) -> Device {
    started(name, Arc::new(tempfile::tempdir().expect("folder")), FakeKeys::open(), None)
}

/// One that has Bluetooth, of a kind.
pub(super) fn device_near(name: &str, bluetooth: Ways) -> Device {
    started(name, Arc::new(tempfile::tempdir().expect("folder")), FakeKeys::open(), Some(bluetooth))
}

/// One that waits as long as a real one.
pub(super) fn patient(name: &str) -> Device {
    at_pace(name, Arc::new(tempfile::tempdir().expect("folder")), FakeKeys::open(), None, Pace(1))
}

fn started(name: &str, dir: Arc<tempfile::TempDir>, keys: Arc<FakeKeys>, bluetooth: Option<Ways>) -> Device {
    at_pace(name, dir, keys, bluetooth, Pace(50))
}

fn at_pace(
    name: &str,
    dir: Arc<tempfile::TempDir>,
    keys: Arc<FakeKeys>,
    bluetooth: Option<Ways>,
    pace: Pace,
) -> Device {
    let dirs = Dirs { data: dir.path().join("data"), cache: dir.path().join("cache") };
    let paper = Paper::default();
    let output = Some(paper.pen());
    let machine = Some(name.to_owned());
    let setup = Setup { limits: quick(), pace, machine, output, bluetooth, ..Setup::new(dirs, "test", keys.clone()) };
    let e = Engine::start(setup).expect("starts");
    e.connect.set_name(name);
    Device { e, paper, dir, keys }
}

impl Device {
    /// Another device that says it's `other`: anybody near can read its id.
    pub async fn poses_as(self, other: &Device) -> Device {
        self.prefs.set(Store::Device, ID, Some(other.connect.id()));
        self.restarts("poser").await
    }

    /// Seiðr's quit there, and started again.
    pub async fn restarts(self, name: &str) -> Device {
        let Device { e, dir, keys, .. } = self;
        e.accounts.secrets().settled().await;
        drop(e);
        started(name, dir, keys, None)
    }

    pub async fn sign_in(&self, url: &str, name: &str) {
        self.sign_in_as(Login::new(url, name, "right")).await;
    }

    pub async fn sign_in_as(&self, login: Login) {
        self.accounts.sign_in(login, false).await.expect("signs in");
        let who = self.in_use().borrow().account.clone().expect("in use");
        for i in 0.. {
            let kept = self.connect.kept_key(&who).await.map(|k| k.old_tag());
            let is =
                |p: &Posture| matches!(&p.key, Key::Is { own: Some(_), old_tag } if Some(old_tag) == kept.as_ref());
            if is(&self.connect.posture.borrow()) {
                break;
            }
            assert!(i < 1500, "{:?}", (kept, self.connect.posture.borrow().own()));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    pub async fn ready(&self) {
        until("known whose it is", || self.connect.posture.borrow().key != Key::Unknown && self.connect.port() > 0)
            .await;
    }

    /// `other`, as this one sees it, having had its key compared before.
    pub async fn sees(&self, other: &Device) -> Peer {
        let peer = self.finds(other).await;
        self.connect.has_met(&other.connect).await;
        peer
    }

    /// `other`, as this one sees it, never met before.
    pub async fn finds(&self, other: &Device) -> Peer {
        self.ready().await;
        other.ready().await;
        self.connect.meet(&other.connect);
        let id = other.connect.id();
        self.connect.devices().borrow().iter().find(|p| p.id == id).cloned().expect("listed")
    }

    pub async fn visits(&self) -> Visit {
        until("visited", || self.connect.visit().borrow().is_some()).await;
        self.connect.visit().borrow().clone().expect("visited")
    }

    pub async fn left(&self) {
        until("nobody's playing here", || self.connect.visit().borrow().is_none()).await;
        until("nor in use", || self.in_use().borrow().visitor.is_none()).await;
    }
}

pub(super) fn guest(url: &str, name: &str, session: &str) -> Guest {
    Guest {
        url: url.into(),
        username: name.into(),
        password: Password::new("right"),
        session: session.into(),
        ..Guest::default()
    }
}

fn songs(ids: &[&str]) -> Vec<QueueEntry> {
    ids.iter().map(|id| QueueEntry { duration: 3, ..QueueEntry::new(format!("{id}|1"), *id, *id) }).collect()
}

pub(super) fn set(ids: &[&str], play: bool) -> RemoteOp {
    RemoteOp::SetQueue {
        entries: songs(ids),
        index: 0,
        position_ms: 0,
        play: Some(play),
        shuffle: Some(false),
        repeat: Some(0),
    }
}

/// The sending side, as plain as can be.
pub(super) struct Sender {
    line: Dialled,
    seq: i64,
    state: State,
    queue: Vec<String>,
}

impl Sender {
    pub async fn call(from: &Device, to: &Peer, guest: Guest) -> Sender {
        let mut line = from.connect.dial(to, false, None, false).await.expect("reached").expect("not asked");
        line.mouth.say(&Message::Guest(Box::new(guest))).await.expect("said");
        Sender { line, seq: 0, state: State::default(), queue: vec![] }
    }

    /// The next thing it's told; None is a state.
    async fn hear(&mut self) -> Option<String> {
        match self.line.ear.next_within(Duration::from_secs(8)).await.expect("something") {
            Message::State(state) => {
                self.state = *state;
                if let Some(queue) = &self.state.queue {
                    self.queue = queue.iter().map(|e| e.song_id.clone()).collect();
                }
                None
            }
            Message::Ended { reason } => Some(reason),
            other => panic!("{other:?}"),
        }
    }

    /// Hung up on, without a word.
    pub async fn is_cut_off(&mut self) {
        while self.line.ear.next_within(Duration::from_secs(8)).await.is_ok() {}
    }

    async fn ended(&mut self) -> String {
        loop {
            if let Some(why) = self.hear().await {
                return why;
            }
        }
    }

    async fn until(&mut self, what: &str, is: impl Fn(&Sender) -> bool) {
        let late = std::time::Instant::now() + Duration::from_secs(8);
        while !is(self) {
            assert!(std::time::Instant::now() < late, "{what}: still {:?} {:?}", self.state, self.queue);
            let ended = self.hear().await;
            assert!(ended.is_none(), "{what}: ended {ended:?} at {:?}", self.state);
        }
    }

    pub async fn ask(&mut self, op: RemoteOp) {
        self.seq += 1;
        let seq = self.seq;
        self.line.mouth.say(&Message::Op { seq, op }).await.expect("said");
        self.until("acked", |s| s.state.ack >= seq).await;
    }
}

#[test]
fn an_id_is_a_uuid() {
    assert_eq!(uuid([0xff; 16]), "ffffffff-ffff-4fff-bfff-ffffffffffff");
}

#[test]
fn a_link_local_address_keeps_its_network() {
    let v6: IpAddr = "fe80::1".parse().expect("one");
    let peer = Peer {
        id: "a".into(),
        name: "a".into(),
        hosts: vec!["10.0.0.2".into(), "fe80::1".into()],
        port: 5,
        kind: COMPUTER.into(),
        guest: false,
        cast: false,
        in_use: false,
        old: false,
        forgot: false,
    };
    let peer = reachable(peer, &vec![(v6, 3)]);
    assert_eq!(peer.hosts, ["10.0.0.2", "fe80::1%3"]);
    assert_eq!(address(&peer.hosts[0], 5).map(|a| a.to_string()).as_deref(), Some("10.0.0.2:5"));
    let Some(SocketAddr::V6(a)) = address(&peer.hosts[1], 5) else { panic!("not v6") };
    assert_eq!((a.scope_id(), a.port()), (3, 5));
    assert_eq!(address("fe80::1", 70000), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn who_may_play_here() {
    let server = Server::start(answer).await;
    let (a, b) = (device("a"), device("b"));
    // Nobody has ever signed in on it: it's anybody's.
    b.ready().await;
    until("welcoming", || b.connect.welcomes_as().borrow().as_deref() == Some("b")).await;
    a.sign_in(&server.url(), "ann").await;
    let peer = a.finds(&b).await;
    assert!(peer.guest && a.connect.is_new(&peer));
    a.sees(&b).await;
    assert!(!a.connect.is_new(&peer), "met");
    // Signed in, it's only its own account's.
    b.sign_in(&server.url(), "bob").await;
    until("not welcoming", || b.connect.welcomes_as().borrow().is_none()).await;
    a.connect.meet(&b.connect);
    assert!(a.connect.devices().borrow().is_empty());
    assert!(a.connect.around().borrow().contains(b.connect.id()));
    // The key's there again next time, with nothing worked out.
    let who = b.in_use().borrow().account.clone().expect("bob");
    assert!(b.connect.kept_key(&who).await.is_some());
    // By the old advert, a stranger's told it has changed.
    let e = a.connect.dial(&peer, false, None, false).await.err().expect("refused");
    assert!(matches!(e, Trouble::Refused), "{e:?}");
    // Unless anyone may.
    b.connect.let_anyone_play(true);
    until("welcoming again", || b.connect.welcomes_as().borrow().is_some()).await;
    a.connect.meet(&b.connect);
    assert!(a.connect.devices().borrow()[0].guest);
    b.connect.let_anyone_play(false);
    until("not again", || b.connect.welcomes_as().borrow().is_none()).await;
    // Adding an account, it can be signed in from another device.
    b.accounts.add();
    until("welcoming a new account", || b.connect.welcomes_as().borrow().is_some()).await;
    // And for the same account it's one of theirs.
    b.sign_in(&server.url(), "ann").await;
    let peer = a.sees(&b).await;
    assert!(!peer.guest);
    assert!(a.connect.dial(&peer, false, None, false).await.expect("reached").is_some());
}

/// Else keeping the server away would do to have it say a tag the password can be guessed from.
#[tokio::test(flavor = "multi_thread")]
async fn till_the_accounts_secret_is_known_it_says_no_tag_and_has_no_devices_of_its_own() {
    let (server, _lists) = own_tests::server().await;
    let (a, b) = (device("a"), device("b"));
    a.sign_in(&server.url(), "ann").await;
    let away = Server::start(|a| if a.what() == "createPlaylist" { Answer::status(503) } else { answer(a) }).await;
    b.accounts.sign_in(Login::new(away.url(), "ann", "right"), false).await.expect("signs in");
    until("in", || b.connect.posture.borrow().is_someones()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let said = || b.connect.txt(&b.connect.posture.borrow());
    assert!(said().iter().all(|(k, _)| *k != "a" && *k != "g") && said().contains(&("u", "1".into())), "{:?}", said());
    a.connect.meet(&b.connect);
    b.connect.meet(&a.connect);
    assert!(a.connect.devices().borrow().is_empty() && b.connect.devices().borrow().is_empty());
    // Called all the same, it's told nothing but that.
    let mut peer = a.connect.found_as(&b.connect);
    let e = a.connect.dial(&peer, false, None, false).await.err().expect("refused");
    assert!(matches!(e, Trouble::Line(LineError::SignedInOrOut)), "{e:?}");
    // It can still play on one that's anybody's, and ask to be let in a queue.
    let c = device("c");
    assert!(b.sees(&c).await.guest);
    // One of theirs from before protocol 7 is there, to be updated.
    peer.old = true;
    assert!(matches!(a.connect.dial(&peer, true, None, false).await, Err(Trouble::TooOld)));
    // The server's back.
    until("asked", || away.count("createPlaylist") > 0).await;
    away.answer(answer);
    b.synced.sync(&b.in_use().borrow().account.clone().expect("ann")).await;
    until("known", || b.connect.posture.borrow().own().is_some()).await;
    assert!(said().iter().any(|(k, _)| *k == "a"));
}

#[tokio::test(flavor = "multi_thread")]
async fn it_plays_for_another_device() {
    let server = Server::start(answer).await;
    let (a, b) = (device("a"), device("b"));
    a.sign_in(&server.url(), "ann").await;
    let peer = a.sees(&b).await;
    let first = Guest { theme: Some("blue".into()), ..guest(&server.url(), "ann", "one") };
    let mut s = Sender::call(&a, &peer, first.clone()).await;
    s.hear().await;
    assert_eq!((s.state.playback_state, s.state.session.as_deref()), (IDLE, Some("one")));
    let visit = b.visits().await;
    assert_eq!((visit.from.as_str(), visit.user.as_str(), visit.theme.as_deref()), ("a", "ann", Some("blue")));
    assert_eq!(b.accounts.watch().borrow().stage, Stage::Visitor);
    assert!(b.connect.names().contains(&("ann".into(), "<user>")));

    s.ask(set(&["x", "y", "z"], false)).await;
    s.until("ready", |s| s.state.playback_state == READY && !s.state.play_when_ready).await;
    assert_eq!(s.queue, ["x", "y", "z"]);
    assert_eq!(s.state.duration_ms, 3000);
    let version = s.state.version;
    s.ask(RemoteOp::Play { play: false }).await;
    // The same queue isn't sent again.
    assert!(s.state.queue.is_none() && s.state.version == version && !s.state.play_when_ready, "{:?}", s.state);
    s.ask(RemoteOp::Seek { index: 0, position_ms: 0, command: SEEK_NEXT }).await;
    s.until("the second", |s| s.state.index == 1).await;
    s.ask(RemoteOp::Seek { index: 0, position_ms: 0, command: SEEK_PREVIOUS_ITEM }).await;
    s.until("the first", |s| s.state.index == 0).await;
    s.ask(RemoteOp::Seek { index: 2, position_ms: 1000, command: 0 }).await;
    s.until("the third, a second in", |s| s.state.index == 2 && s.state.position_ms == 1000).await;
    s.ask(RemoteOp::Move { from: 0, to: 1, new_index: 1 }).await;
    s.until("moved", |s| s.queue == ["y", "x", "z"]).await;
    s.ask(RemoteOp::Add { index: 3, entries: songs(&["w"]) }).await;
    s.ask(RemoteOp::Remove { from: 0, to: 1 }).await;
    s.until("x, z, w", |s| s.queue == ["x", "z", "w"]).await;
    assert_eq!(s.state.index, 1);
    // Places that aren't there do nothing.
    s.ask(RemoteOp::Seek { index: 9, position_ms: 0, command: 0 }).await;
    s.ask(RemoteOp::Remove { from: 7, to: 9 }).await;
    s.ask(RemoteOp::Volume { volume: 10, step: 0 }).await;
    // This output has none to set.
    assert_eq!(s.state.max_volume, 0);
    s.ask(RemoteOp::Repeat { mode: 2 }).await;
    s.ask(RemoteOp::Shuffle { on: true }).await;
    assert_eq!((s.state.repeat, s.state.shuffle), (2, true));

    // A new line for the same visit, without the login, finds it as it was, and the old one still works.
    let again = Guest { session: first.session, resume: true, private: true, ..Guest::default() };
    let mut t = Sender::call(&a, &peer, again).await;
    t.hear().await;
    assert_eq!(t.queue, ["x", "z", "w"]);
    until("private", || b.connect.visit().borrow().as_ref().is_some_and(|v| v.private)).await;
    s.ask(RemoteOp::Private { on: false }).await;
    until("not private", || b.connect.visit().borrow().as_ref().is_some_and(|v| !v.private)).await;

    // Another visit isn't come back to.
    let other = Guest { resume: true, ..guest(&server.url(), "ann", "two") };
    let mut u = Sender::call(&a, &peer, other).await;
    assert!(u.ended().await.starts_with("TakenOver"));
    // But a new one takes over.
    let mut u = Sender::call(&a, &peer, guest(&server.url(), "ann", "two")).await;
    assert_eq!(s.ended().await, r#"TakenOver { device: "a", here: "b" }"#);
    assert!(t.ended().await.starts_with("TakenOver"));
    u.hear().await;
    assert!(u.queue.is_empty());
    // Someone here has had enough.
    b.connect.disconnect();
    assert_eq!(u.ended().await, r#"Disconnected { device: "b" }"#);
    b.left().await;
    assert!(b.queue.shown().queue.is_empty());
    assert!(!b.connect.names().iter().any(|(n, _)| n == "ann"));
}

/// Signed out there while somebody else plays on it, it isn't theirs to have back.
#[tokio::test(flavor = "multi_thread")]
async fn it_stays_whose_it_was_until_they_sign_out() {
    let server = Server::start(answer).await;
    let (a, b, c) = (device("a"), device("b"), device("c"));
    a.sign_in(&server.url(), "ann").await;
    b.sign_in(&server.url(), "ann").await;
    c.sign_in(&server.url(), "bob").await;
    b.connect.let_anyone_play(true);
    until("open", || b.connect.welcomes_as().borrow().is_some()).await;
    let id = b.in_use().borrow().account.as_ref().and_then(|w| w.id().cloned()).expect("ann");
    let peer = c.sees(&b).await;
    let mut s = Sender::call(&c, &peer, guest(&server.url(), "bob", "one")).await;
    s.hear().await;
    b.visits().await;
    until("still ann's", || b.connect.posture.borrow().visited && b.connect.posture.borrow().own().is_some()).await;
    assert!(!a.finds(&b).await.guest);
    b.accounts.sign_out(&id).await;
    until("nobody's", || !b.connect.posture.borrow().is_someones()).await;
    assert!(b.connect.visit().borrow().is_some() && a.finds(&b).await.guest);
}

#[tokio::test(flavor = "multi_thread")]
async fn its_queue_ends_and_then_so_does_it() {
    let server = Server::start(answer).await;
    let (a, b) = (device("a"), device("b"));
    a.sign_in(&server.url(), "ann").await;
    let peer = a.sees(&b).await;
    let mut s = Sender::call(&a, &peer, guest(&server.url(), "ann", "one")).await;
    s.ask(set(&["x"], true)).await;
    b.paper.run();
    s.until("at its end", |s| s.state.playback_state == ENDED).await;
    assert!(s.state.play_when_ready);
    assert_eq!(s.state.position_ms, 3000);
    // Something else in time carries on.
    s.ask(set(&["y"], false)).await;
    s.until("the next", |s| s.queue == ["y"] && s.state.playback_state == READY).await;
    // Let go of, it stops at once and is over a moment later.
    s.ask(RemoteOp::Release { to: None }).await;
    assert_eq!(s.ended().await, "");
    b.left().await;
    // An empty one that nothing comes for is over in the end (5 minutes, here 6 s).
    let mut s = Sender::call(&a, &peer, guest(&server.url(), "ann", "two")).await;
    s.hear().await;
    b.visits().await;
    assert_eq!(s.ended().await, "");
    b.left().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn whoever_was_here_makes_way_and_can_take_it_back() {
    let server = Server::start(answer).await;
    let (a, b) = (device("a"), device("b"));
    a.sign_in(&server.url(), "ann").await;
    b.sign_in(&server.url(), "ann").await;
    let peer = a.sees(&b).await;
    // Home Assistant's, say: for her, but not from a device of hers.
    let open = |session| Guest { open: true, ..guest(&server.url(), "ann", session) };
    let mut s = Sender::call(&a, &peer, open("one")).await;
    s.hear().await;
    b.visits().await;
    assert!(b.in_use().borrow().account.is_none());
    // Its owner's devices still see it as theirs.
    until("still ann's", || b.connect.posture.borrow().visited && b.connect.posture.borrow().is_someones()).await;
    let peer = a.sees(&b).await;
    assert!(!peer.guest && !peer.in_use);
    // What they tell each other isn't for whoever plays there.
    let lists =
        [("Seidr: Settings".to_owned(), r#"{"v":1,"set":{"library_grid":{"v":true,"t":5}}}"#.to_owned())].into();
    let mut line = a.connect.dial(&peer, false, None, true).await.expect("reached").expect("not asked");
    line.mouth.say(&Message::Synced { lists }).await.expect("said");
    assert!(matches!(line.ear.next().await, Err(Trouble::Gone | Trouble::Io(_))));
    assert!(b.connect.visit().borrow().is_some());
    let mut t = Sender::call(&a, &peer, open("two")).await;
    assert!(s.ended().await.starts_with("TakenOver"));
    t.hear().await;
    // Somebody signs in here.
    b.sign_in(&server.url(), "bob").await;
    assert_eq!(t.ended().await, r#"SignedIn { device: "b" }"#);
    b.left().await;
    assert!(b.in_use().borrow().account.is_some());
    // What ann's device knew of it is no good any more.
    let e = a.connect.dial(&peer, false, None, false).await.err().expect("refused");
    assert!(matches!(e, Trouble::Gone | Trouble::Io(_)), "{e:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_that_wont_do_stops_nothing() {
    let server = Server::start(answer).await;
    let (a, b) = (device("a"), device("b"));
    a.sign_in(&server.url(), "ann").await;
    b.connect.let_anyone_play(true);
    b.sign_in(&server.url(), "bob").await;
    let peer = a.sees(&b).await;
    let wrong = Guest { password: Password::new("wrong"), ..guest(&server.url(), "ann", "one") };
    let mut s = Sender::call(&a, &peer, wrong).await;
    assert_eq!(s.ended().await, "Wrong username or password");
    assert!(b.in_use().borrow().account.is_some());
    // One that can't be reached is taken on trust.
    let mut s = Sender::call(&a, &peer, guest("http://127.0.0.1:1", "ann", "one")).await;
    s.hear().await;
    b.visits().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_a_device_in() {
    let server = Server::start(answer).await;
    let (a, b) = (device("a"), device("b"));
    a.sign_in(&server.url(), "ann").await;
    let peer = a.sees(&b).await;
    let checked = |yes: bool| {
        let (mut check, mut shown) = (a.connect.check(), b.connect.shown_code());
        async move {
            let check = check.wait_for(Option::is_some).await.expect("asked").clone().expect("asked");
            let shown = shown.wait_for(Option::is_some).await.expect("shown").clone().expect("shown");
            assert_eq!((check.code.as_str(), shown.from.as_str()), (shown.code.as_str(), "a"));
            assert_eq!((check.code.len(), check.signs_in.as_deref()), (6, Some("ann")));
            check.answer.give(yes);
        }
    };
    let asked = |yes: Option<bool>| {
        let mut request = b.connect.request();
        async move {
            let r = request.wait_for(Option::is_some).await.expect("asked").clone().expect("asked");
            assert_eq!(
                (r.from.as_str(), r.username.as_str(), r.server.as_str(), r.kid),
                ("a", "ann", "127.0.0.1", false)
            );
            if let Some(yes) = yes {
                r.answer.give(yes);
            }
        }
    };
    let (done, ()) = tokio::join!(a.connect.sign_in(peer.clone(), None), checked(false));
    assert_eq!(done, SignedIn::Cancelled);
    until("not shown any more", || b.connect.shown_code().borrow().is_none()).await;
    let (done, (), ()) = tokio::join!(a.connect.sign_in(peer.clone(), None), checked(true), asked(Some(false)));
    assert_eq!(done, SignedIn::Failed(r#"NotAllowed { device: "b" }"#.into()));
    assert!(b.accounts.watch().borrow().accounts.is_empty());
    // Nobody's there: 90 s, here under 7.
    let (done, (), ()) = tokio::join!(a.connect.sign_in(peer.clone(), None), checked(true), asked(None));
    assert_eq!(done, SignedIn::Failed(r#"NobodyAnswered { device: "b" }"#.into()));
    let (done, (), ()) = tokio::join!(a.connect.sign_in(peer.clone(), None), checked(true), asked(Some(true)));
    assert_eq!(done, SignedIn::Done);
    let now = b.accounts.watch().borrow().clone();
    assert_eq!((now.stage, now.accounts[0].username.as_str()), (Stage::App, "ann"));
    assert!(b.connect.request().borrow().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn one_thats_changed_its_key_is_asked_about() {
    let server = Server::start(answer).await;
    let (a, b) = (device("a"), device("b"));
    a.sign_in(&server.url(), "ann").await;
    let peer = a.sees(&b).await;
    assert!(a.connect.dial(&peer, false, None, false).await.expect("reached").is_some());
    a.prefs.set(Store::Device, &Connect::host_key_name(&peer), Some("something else"));
    let e = a.connect.dial(&peer, false, None, false).await.err().expect("refused");
    assert!(matches!(e, Trouble::KeyUnknown), "{e:?}");
    let mut check = a.connect.check();
    let yes = async {
        let check = check.wait_for(Option::is_some).await.expect("asked").clone().expect("asked");
        assert_eq!(check.signs_in, None);
        check.answer.give(true);
    };
    let (line, ()) = tokio::join!(a.connect.dial(&peer, true, None, false), yes);
    assert!(line.expect("reached").is_some());
    // And that's remembered.
    assert!(a.connect.dial(&peer, false, None, false).await.expect("reached").is_some());
}

// CON-018
#[tokio::test(flavor = "multi_thread")]
async fn it_has_the_same_key_after_a_restart_keyring_or_not() {
    for missing in [false, true] {
        let keys = FakeKeys::open();
        if missing {
            keys.missing();
        }
        let b = started("b", Arc::new(tempfile::tempdir().expect("folder")), keys, None);
        let key = b.connect.public_key().await;
        let b = b.restarts("b").await;
        assert_eq!(b.connect.public_key().await, key, "with no keyring: {missing}");
    }
}

/// Its own devices only: what a stranger says of anyone's settings goes nowhere.
#[tokio::test(flavor = "multi_thread")]
async fn a_guest_cant_say_whats_synced() {
    let server = Server::start(answer).await;
    let (a, b) = (device("a"), device("b"));
    a.sign_in(&server.url(), "ann").await;
    let peer = a.sees(&b).await;
    let mut line = a.connect.dial(&peer, false, None, true).await.expect("reached").expect("in");
    line.mouth.say(&Message::Synced { lists: BTreeMap::new() }).await.expect("said");
    assert!(matches!(line.ear.next_within(Duration::from_secs(5)).await, Err(Trouble::Gone | Trouble::Io(_))));
}

/// Whoever sent it has checked it: a kid's rules aren't gone by here, and a login's address is tidied.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_kid_sends_isnt_filtered_again() {
    let server = Server::start(answer).await;
    let (a, b) = (device("a"), device("b"));
    a.sign_in(&server.url(), "ann").await;
    let peer = a.sees(&b).await;
    let url = format!("{}/rest/", server.url());
    let kid = Guest { kid_of: Some(" ann ".into()), ..guest(&url, " tim ", "one") };
    let mut s = Sender::call(&a, &peer, kid).await;
    s.ask(set(&["x", "y"], false)).await;
    b.visits().await;
    // Its lists are fetched meanwhile, for whoever joins.
    until("asked for", || server.count("getPlaylists") > 0).await;
    b.paper.run();
    s.ask(RemoteOp::Play { play: true }).await;
    s.until("played", |s| s.queue == ["x", "y"] && s.state.playback_state == READY).await;
    let who = b.in_use().borrow().visitor.clone().expect("tim");
    let login = who.login;
    assert_eq!((login.url, login.username.as_str(), login.kid_of.as_deref()), (server.url(), "tim", Some("ann")));
    // One with no names to it isn't a kid's.
    assert_eq!(super::host::kid_of(Some("  ".into())), None);
}

// CON-007
#[tokio::test(flavor = "multi_thread")]
async fn quitting_says_goodbye() {
    let a = device("a");
    let connect = a.connect.clone();
    assert!(!lock(&connect.near.0).over);
    drop(a);
    assert!(lock(&connect.near.0).over && !connect.near.works());
}

/// `b` as `a` sees it, behind a firewall: nobody's calls reach it. It hears requests only if `hears`.
async fn walled(a: &Device, b: &Device, hears: bool) -> Peer {
    let mut peer = a.sees(b).await;
    // Bound and not listening, so whoever calls is refused.
    let wall = back::socket(true, 0).expect("a port");
    peer.port = wall.local_addr().expect("one").port().into();
    std::mem::forget(wall);
    let other = b.connect.clone();
    let tells = move |asks: Found| {
        if hears {
            // It's heard more than once.
            other.asked(&asks);
            other.asked(&asks);
        }
    };
    lock(&a.connect.near.0).hears = Some(Box::new(tells));
    peer
}

#[tokio::test(flavor = "multi_thread")]
async fn one_that_cant_be_called_calls_back() {
    let server = Server::start(answer).await;
    let (a, b) = (device("a"), device("b"));
    a.sign_in(&server.url(), "ann").await;
    let peer = walled(&a, &b, true).await;
    let (mut check, mut shown, mut request) = (a.connect.check(), b.connect.shown_code(), b.connect.request());
    let allowed = async {
        let check = check.wait_for(Option::is_some).await.expect("asked").clone().expect("asked");
        let shown = shown.wait_for(Option::is_some).await.expect("shown").clone().expect("shown");
        // Who called whom is as it would have been.
        assert_eq!((check.code.as_str(), shown.from.as_str()), (shown.code.as_str(), "a"));
        check.answer.give(true);
        let asked = request.wait_for(Option::is_some).await.expect("asked").clone().expect("asked");
        asked.answer.give(true);
    };
    let (done, ()) = tokio::join!(a.connect.sign_in(peer, None), allowed);
    assert_eq!(done, SignedIn::Done);
    assert_eq!(b.accounts.watch().borrow().accounts[0].username, "ann");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_that_doesnt_call_back_cant_be_reached() {
    let server = Server::start(answer).await;
    let (a, b) = (device("a"), device("b"));
    a.sign_in(&server.url(), "ann").await;
    let peer = walled(&a, &b, false).await;
    let done = a.connect.sign_in(peer, None).await;
    assert_eq!(done, SignedIn::Failed(r#"Unreachable { device: "b" }"#.into()));
}

/// Nothing gets there at all, as with a firewall that says nothing, rather than nobody being home.
#[tokio::test(flavor = "multi_thread")]
async fn a_firewall_is_named_and_its_computer_told() {
    let server = Server::start(answer).await;
    let (a, b) = (device("a"), device("b"));
    a.sign_in(&server.url(), "ann").await;
    let mut peer = walled(&a, &b, false).await;
    peer.hosts = vec!["255.255.255.255".into()];
    assert_eq!(a.connect.sign_in(peer.clone(), None).await, SignedIn::Failed(r#"Firewalled { device: "b" }"#.into()));

    // It hears the request, and its own call goes nowhere either.
    let other = b.connect.clone();
    let wall = back::socket(true, 0).expect("a port");
    let port = wall.local_addr().expect("one").port();
    let tells = move |asks: Found| other.asked(&Found { port, ..asks });
    lock(&a.connect.near.0).hears = Some(Box::new(tells));
    assert!(a.connect.reach(&peer).await.is_err());
    until("told", || *b.connect.blocked().borrow() == Some(Blocked::Caller)).await;
}

/// The music may be there, with nobody looking around.
#[tokio::test(flavor = "multi_thread")]
async fn it_still_asks_with_nobody_found() {
    let server = Server::start(answer).await;
    let (a, b) = (device("a"), device("b"));
    a.sign_in(&server.url(), "ann").await;
    let peer = walled(&a, &b, true).await;
    lock(&a.connect.found).clear();
    a.connect.reach(&peer).await.expect("called back");
}

/// Anybody near can call the port that was asked for, too.
#[tokio::test(flavor = "multi_thread")]
async fn nobody_elses_call_is_taken_for_it() {
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpStream;
    let server = Server::start(answer).await;
    let (a, b) = (device("a"), device("b"));
    a.sign_in(&server.url(), "ann").await;
    let peer = walled(&a, &b, false).await;
    let other = b.connect.clone();
    let tells = move |asks: Found| {
        let other = other.clone();
        tokio::spawn(async move {
            let mut stranger = TcpStream::connect(("127.0.0.1", asks.port)).await.expect("a line");
            stranger.write_all(&[b'x'; 64]).await.expect("said");
            other.asked(&asks);
        });
    };
    lock(&a.connect.near.0).hears = Some(Box::new(tells));
    a.connect.reach(&peer).await.expect("the one that was asked");
}
