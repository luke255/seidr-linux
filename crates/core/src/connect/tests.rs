//! `ConnectProtocolTest` and `VolumeRulesTest`, ported (by the same names), and `vectors/connect` and
//! `vectors/media/volume.json`.

use std::cmp::Ordering;

use super::json;
use super::keys::{self, AccountKey, Identity, OwnKeys};
use super::line::{Handshake, KeyOf, Line, LineError, Takes, With};
use super::message::*;
use super::proof::*;
use super::text::{hex, unhex};
use super::{discovery, volume};
use crate::share::{Ask, ShareNote};

/// Both ends, until neither has more to say. `step`: how many bytes arrive at once.
fn talk(mut dials: Handshake, mut answers: Handshake, step: usize) -> [Result<Option<Line>, LineError>; 2] {
    let mut ended = [Ok(None), Ok(None)];
    loop {
        let mut quiet = true;
        for side in [0, 1] {
            let sent = if side == 0 { dials.outgoing() } else { answers.outgoing() };
            let hears = if side == 0 { &mut answers } else { &mut dials };
            for part in sent.chunks(step) {
                quiet = false;
                if matches!(ended[1 - side], Ok(None)) {
                    ended[1 - side] = hears.feed(part);
                }
            }
        }
        if quiet {
            return ended;
        }
    }
}

fn joined(dials: Handshake, answers: Handshake) -> (Line, Line) {
    let [d, a] = talk(dials, answers, 7);
    (d.unwrap().unwrap(), a.unwrap().unwrap())
}

fn send(from: &mut Line, to: &mut Line, m: &Message) -> Result<Option<Message>, LineError> {
    to.receive.feed(&from.send.seal(m, [7; 12]).unwrap());
    to.receive.next()
}

fn who(seed: u8) -> Identity {
    Identity::new(&[seed; 32]).unwrap()
}

fn account(name: &str) -> AccountKey {
    AccountKey::from_bytes(&[name.as_bytes()[0]; 32]).unwrap()
}

fn own(name: &str) -> OwnKeys {
    OwnKeys::of(&account(name), Some(&[7; 32]))
}

fn dial(name: &str) -> Handshake {
    Handshake::dial_account(&own(name), who(12))
}

fn nobody() -> KeyOf {
    Box::new(|_| None)
}

fn on_visit(of: &Identity) -> KeyOf {
    let key = of.public().to_vec();
    Box::new(move |s| (s == "visit").then(|| key.clone()))
}

fn host_of(name: Option<&str>, guests: bool) -> Handshake {
    Handshake::answer(Takes::network(name.map(|n| (own(n), who(11))), guests, nobody()), who(1), [1; 16])
}

fn same_account() -> (Line, Line) {
    joined(dial("luke"), host_of(Some("luke"), false))
}

fn hello() -> Hello {
    Hello { id: "fold".into(), name: "Fold".into(), version: PROTOCOL, verify: false, visit: false, key: None }
}

fn state() -> State {
    State { version: 1, playback_state: IDLE, ..State::default() }
}

// ConnectProtocolTest

#[test]
fn same_user_same_key_whatever_the_case() {
    let a = AccountKey::derive("Luke", "pw");
    let b = AccountKey::derive(" luke", "pw");
    assert_eq!(a.as_bytes(), b.as_bytes());
    assert_eq!(a.old_tag(), b.old_tag());
}

#[test]
fn other_user_or_password_differs() {
    let tag = AccountKey::derive("luke", "pw").old_tag();
    assert_ne!(tag, AccountKey::derive("jake", "pw").old_tag());
    assert_ne!(tag, AccountKey::derive("luke", "pw2").old_tag());
}

#[test]
fn account_key_is_pbkdf2_of_the_login() {
    let pw = hex(&*keys::sha256(&["pässwörd".as_bytes()]));
    let mut want = [0; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(pw.as_bytes(), b"seidr-connect/2\0luke", 600_000, &mut want);
    assert_eq!(AccountKey::derive("Luke", "pässwörd").as_bytes(), &want);
}

#[test]
fn login_id_is_cheap_and_distinct() {
    assert_eq!(keys::login_id("Luke", "pw"), keys::login_id("luke ", "pw"));
    assert_ne!(keys::login_id("luke", "pw"), keys::login_id("luke", "pw2"));
    assert_ne!(&*keys::login_id("luke", "pw"), AccountKey::derive("luke", "pw").as_bytes());
}

#[test]
fn round_trips_a_large_queue() {
    let (mut c, mut h) = same_account();
    let queue: Vec<_> = (0..5_000)
        .map(|i| QueueEntry {
            artist: "Artist".into(),
            album: "Album".into(),
            duration: 200,
            ctx_index: i,
            ctx_name: Some("Liked".into()),
            ..QueueEntry::new(format!("s{i}|k{i}"), format!("s{i}"), format!("Title {i}"))
        })
        .collect();
    let first = Message::Hello(hello());
    assert_eq!(send(&mut c, &mut h, &first), Ok(Some(first)));
    let s = Message::State(Box::new(State { ack: 3, queue: Some(queue), index: 7, shuffle: true, ..state() }));
    assert_eq!(send(&mut h, &mut c, &s), Ok(Some(s)));
}

#[test]
fn a_stranger_cant_ask_for_much_memory() {
    let (_, mut h) = same_account();
    // Refused on the length alone: it never waits for the rest.
    h.receive.feed(&(1024 * 1024 + 1u32).to_be_bytes());
    assert_eq!(h.receive.next(), Err(LineError::WrongAccount));
}

#[test]
fn a_guest_sends_little_until_trusted() {
    let big = Message::Synced { lists: [("a".to_string(), "x".repeat(3 * 1024 * 1024))].into() };
    for trusted in [false, true] {
        let (mut c, mut h) = joined(Handshake::dial_guest(who(2), [2; 16]), host_of(None, true));
        send(&mut c, &mut h, &Message::Hello(hello())).unwrap().unwrap();
        if trusted {
            h.receive.trust();
        }
        assert_eq!(send(&mut c, &mut h, &big).is_ok(), trusted);
    }
}

#[test]
fn hello_states_its_version() {
    assert_eq!(written(&Message::Hello(hello()))["version"], PROTOCOL);
    // A peer up to 1.9.3 left it out: it must not pass for a current one.
    let Message::Hello(old) = Message::read(r#"{"type":"hello","id":"tv","name":"TV"}"#).unwrap() else { panic!() };
    assert!(old.version < KIDS);
}

#[test]
fn another_account_fails_on_the_first_frame() {
    let (mut c, mut h) = joined(dial("jake"), host_of(Some("luke"), false));
    assert_eq!(send(&mut c, &mut h, &Message::Hello(hello())), Err(LineError::WrongAccount));
}

#[test]
fn ops_survive_the_trip() {
    let (mut c, mut h) = same_account();
    let ops = [
        RemoteOp::Seek { index: 2, position_ms: 0, command: 9 },
        RemoteOp::Release { to: Some("tv".into()) },
        RemoteOp::Release { to: None },
        RemoteOp::Private { on: true },
        RemoteOp::Answer { session: "visit".into(), let_in: true },
        RemoteOp::LetGo { session: None },
        RemoteOp::Volume { volume: 5, step: 0 },
        RemoteOp::Volume { volume: 5, step: -1 },
    ];
    for (seq, op) in (1..).zip(ops) {
        let m = Message::Op { seq, op };
        assert_eq!(send(&mut c, &mut h, &m), Ok(Some(m)));
    }
}

#[test]
fn volume_reads_the_same_to_older_and_newer_versions() {
    // Up to 1.16 a volume is just a level, both ways.
    let v = RemoteOp::Volume { volume: 5, step: 0 };
    let op = json::to_string(&v).unwrap();
    assert_eq!(op, r#"{"type":"volume","volume":5}"#);
    assert_eq!(json::from_str::<RemoteOp>(&op).unwrap(), v);
    let s = r#"{"type":"state","ack":0,"version":1,"index":0,"positionMs":0,"playWhenReady":false,"playbackState":1,"repeat":0,"shuffle":false,"volume":7,"maxVolume":15}"#;
    let Message::State(s) = Message::read(s).unwrap() else { panic!() };
    assert!(!s.volume_steps && s.volume == 7);
}

#[test]
fn nobody_in_the_queue_isnt_the_same_as_no_joining() {
    let (mut c, mut h) = same_account();
    for members in [Some(vec![]), None] {
        let m = Message::State(Box::new(State { members, ..state() }));
        assert_eq!(send(&mut h, &mut c, &m), Ok(Some(m)));
    }
}

#[test]
fn a_sender_that_says_little_is_understood() {
    let g = r#"{"type":"guest","url":"u","username":"ha","password":"p","session":"s","kidOf":"luke","once":true,"open":true}"#;
    let Message::Guest(g) = Message::read(g).unwrap() else { panic!() };
    assert!(g.once && g.open && !g.resume && !g.private);
    let op = |s| json::from_str::<RemoteOp>(s).unwrap();
    assert_eq!(op(r#"{"type":"release","to":null}"#), RemoteOp::Release { to: None });
    let s = r#"{"type":"state","ack":0,"version":1,"index":0,"positionMs":0,"playWhenReady":false,"playbackState":1,"repeat":0,"shuffle":false,"session":"s"}"#;
    let Message::State(s) = Message::read(s).unwrap() else { panic!() };
    assert!(s.members.is_none() && s.requests.is_empty());
    let seek = RemoteOp::Seek { index: 0, position_ms: 9_000, command: 0 };
    assert_eq!(op(r#"{"type":"seek","index":0,"positionMs":9000}"#), seek);
    // A song with no album tag; and one sent on from here always says so.
    let bare: QueueEntry = json::from_str(r#"{"key":"a|1","songId":"a","title":"A"}"#).unwrap();
    assert_eq!(bare.album, "");
    assert!(json::to_string(&bare).unwrap().contains(r#""album":"""#));
}

#[test]
fn guest_handshake_agrees_on_key_and_code() {
    let (mut c, mut h) = joined(Handshake::dial_guest(who(2), [2; 16]), host_of(None, true));
    let (With::Guest { host_key, code }, With::Guest { code: theirs, .. }) = (&c.with, &h.with) else { panic!() };
    assert_eq!(code, theirs);
    assert!(code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()));
    assert_eq!(host_key, who(1).public());
    let first = Message::Hello(Hello { verify: true, ..hello() });
    assert_eq!(send(&mut c, &mut h, &first), Ok(Some(first)));
    let tablet = Message::Hello(Hello { id: "tab".into(), name: "Tablet".into(), ..hello() });
    assert_eq!(send(&mut h, &mut c, &tablet), Ok(Some(tablet)));
    let guest =
        Message::Guest(Box::new(Guest { username: "luke".into(), theme: Some("neutral".into()), ..Guest::default() }));
    assert_eq!(send(&mut c, &mut h, &guest), Ok(Some(guest)));
}

#[test]
fn each_guest_connection_has_its_own_code() {
    let codes: std::collections::HashSet<_> = (1..=3)
        .map(|n| match joined(Handshake::dial_guest(who(n + 1), [n; 16]), host_of(None, true)).0.with {
            With::Guest { code, .. } => code,
            with => panic!("{with:?}"),
        })
        .collect();
    assert_eq!(codes.len(), 3);
}

#[test]
fn signed_in_host_refuses_a_guest_and_signed_out_host_refuses_an_account() {
    // A guest hears why, sealed by the host's own key: nobody else can say it.
    let (mut guest, mut host) = joined(Handshake::dial_guest(who(2), [2; 16]), host_of(Some("luke"), false));
    assert_eq!(host.with, With::Refused);
    assert!(matches!(&guest.with, With::Guest { host_key, .. } if host_key == who(1).public()));
    assert_eq!(send(&mut guest, &mut host, &Message::Hello(hello())), Ok(Some(Message::Hello(hello()))));
    let why = Message::Ended { reason: "Luke signed in".into() };
    assert_eq!(send(&mut host, &mut guest, &why), Ok(Some(why)));
    let signed_out = talk(dial("luke"), host_of(None, true), 99);
    assert!(signed_out.iter().all(|e| *e.as_ref().unwrap_err() == LineError::SignedInOrOut));
}

/// One from before protocol 7, whichever of the two calls.
#[test]
fn an_older_version_isnt_answered_but_its_told_something_it_knows() {
    for host in [|| host_of(Some("luke"), false), || host_of(Some("luke"), true), || host_of(None, true)] {
        let mut host = host();
        // All it sent is read first.
        assert_eq!(host.feed(&[&b"SLC2"[..], &[2; 15]].concat()).unwrap().map(|_| ()), None);
        assert_eq!(host.outgoing(), b"");
        assert_eq!(host.feed(&[2]).unwrap_err(), LineError::SignedInOrOut);
        assert_eq!(host.outgoing(), b"SLG1");
    }
    // It hangs up on a call it doesn't know; answered with its own, it's the same.
    let mut call = dial("luke");
    assert_eq!(call.feed(b"SLC2").unwrap_err(), LineError::SignedInOrOut);
}

/// Up to protocol 6 a guess at the password could be tried on the advert, or on anything recorded.
#[test]
fn nothing_seen_or_recorded_says_whether_a_guess_is_right() {
    let key = AccountKey::derive("robin", "hunter2");
    let hears = |line: &mut Line, frame: &[u8]| {
        line.receive.feed(frame);
        line.receive.next()
    };
    let old = |k: &AccountKey, host| Line::with_key(*keys::old_session(k, &[1; 16], &[2; 16]), host, false);
    let frame = old(&key, false).send.seal(&Message::Hello(hello()), [3; 12]).unwrap();
    assert!(hears(&mut old(&AccountKey::derive("robin", "hunter2"), true), &frame).is_ok());

    let mine = OwnKeys::of(&key, Some(&[7; 32]));
    let guessed = OwnKeys::of(&key, None);
    assert!(mine.tag() != key.old_tag() && mine.tag() != guessed.tag());
    let host = Handshake::answer(Takes::network(Some((mine.clone(), who(11))), false, nobody()), who(1), [1; 16]);
    let (mut c, _h) = joined(Handshake::dial_account(&mine, who(12)), host);
    let frame = c.send.seal(&Message::Hello(hello()), [3; 12]).unwrap();
    // All that went by was the two throwaway public keys, whose secrets are gone, even to someone with the password and
    // the server's secret.
    let (c_key, h_key) = (who(12), who(11));
    for k in [&mine, &guessed] {
        let shared = who(5).agree(h_key.public()).unwrap();
        let session = keys::own_session(k, &shared, c_key.public(), h_key.public());
        assert_eq!(hears(&mut Line::with_key(*session, true, false), &frame), Err(LineError::WrongAccount));
    }
    // Nor does calling it with a guess.
    let host = Handshake::answer(Takes::network(Some((mine, who(11))), false, nobody()), who(1), [1; 16]);
    let (mut c, mut h) = joined(Handshake::dial_account(&guessed, who(5)), host);
    assert_eq!(send(&mut c, &mut h, &Message::Hello(hello())), Err(LineError::WrongAccount));
}

/// RFC 5869's first example, its salt filled up with noughts as HMAC does.
#[test]
fn the_keys_are_made_by_hkdf() {
    let mut salt = [0; 32];
    salt[..13].copy_from_slice(&unhex("000102030405060708090a0b0c").unwrap());
    let known = keys::extract(&salt, &[0x0b; 22]);
    assert_eq!(hex(&*known), "077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5");
    let out = keys::expand(&known, &unhex("f0f1f2f3f4f5f6f7f8f9").unwrap());
    assert_eq!(hex(&*out), "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf");
}

#[test]
fn asking_whos_listening_takes_an_accounts_devices_and_guests() {
    let host = || host_of(Some("luke"), true);
    let (_, own) = joined(dial("luke"), host());
    assert!(matches!(own.with, With::Account));
    let (theirs, guest) = joined(Handshake::dial_guest(who(2), [2; 16]), host());
    let (With::Guest { code: a, .. }, With::Guest { code: b, .. }) = (theirs.with, guest.with) else { panic!() };
    assert_eq!(a, b);
}

fn shared() -> Message {
    let ask = Ask {
        session: "visit".into(),
        device: "tab".into(),
        to_user: "luke".into(),
        to_device: "fold".into(),
        ..Ask::default()
    };
    Message::Shared { note: Box::new(ShareNote::ask(ask)) }
}

fn knock(session: &str, with: u8, believing: u8, name: Option<&str>, near: bool) -> Result<String, LineError> {
    let own = name.map(|n| (own(n), who(11)));
    let takes = if near { Takes::near(on_visit(&who(2))) } else { Takes::network(own, false, on_visit(&who(2))) };
    let dials = Handshake::dial_share(session, who(with), who(believing).public(), [2; 16]);
    let [c, h] = talk(dials, Handshake::answer(takes, who(1), [1; 16]), 5);
    let mut h = h?.unwrap();
    assert_eq!(send(&mut c?.unwrap(), &mut h, &shared())?, Some(shared()));
    match h.with {
        With::Share { session } => Ok(session),
        with => panic!("{with:?}"),
    }
}

#[test]
fn two_peoples_devices_talk_by_their_long_term_keys() {
    assert_eq!(knock("visit", 2, 1, Some("luke"), false).as_deref(), Ok("visit"));
}

#[test]
fn nobody_else_gets_into_a_shared_queue() {
    assert!(knock("visit", 2, 1, None, false).is_ok());
    assert_eq!(knock("another", 2, 1, None, false), Err(LineError::Nobody));
    // Knows the session (an admin could read it), but isn't the device.
    assert_eq!(knock("visit", 3, 1, None, false), Err(LineError::WrongAccount));
    // And a host that isn't who the list says can't read what's sent.
    assert_eq!(knock("visit", 2, 3, None, false), Err(LineError::WrongAccount));
}

#[test]
fn strangers_near_each_other_can_talk_and_share_a_salt() {
    let host = Handshake::answer(Takes::near(nobody()), who(1), [1; 16]);
    let (mut c, mut h) = joined(Handshake::meet(who(2), [2; 16]), host);
    let m = Message::Knock { user: "jake".into(), places: vec!["a".into()], ask: None };
    assert_eq!(send(&mut c, &mut h, &m), Ok(Some(m)));
    let (With::Met { key: theirs, salt: a }, With::Met { key: mine, salt: b }) = (&c.with, &h.with) else { panic!() };
    assert_eq!((theirs.as_slice(), mine.as_slice()), (who(1).public(), who(2).public()));
    assert!(a == b && a.len() == 32);
}

#[test]
fn someone_already_in_comes_back_over_bluetooth() {
    assert_eq!(knock("visit", 2, 1, None, true).as_deref(), Ok("visit"));
}

#[test]
fn codes_come_only_from_the_exchanged_values() {
    let (a, b, n1, n2) = ([1; 91], [2; 91], [3; 16], [4; 16]);
    assert_eq!(keys::code(&a, &b, &n1, &n2), keys::code(&a, &b, &n1, &n2));
    assert_ne!(keys::code(&a, &b, &n1, &n2), keys::code(&b, &a, &n1, &n2));
}

// The vectors

#[test]
fn vectors_keys() {
    let v = Vectors::of("connect/keys.json");
    let want = json!({"protocol": PROTOCOL, "own": OWN, "session": SESSION, "signInPrompt": SIGN_IN_PROMPT, "kids": KIDS, "unstated": UNSTATED});
    assert_eq!(v.shared("versions"), &want);
    for c in v.cases() {
        let (i, out) = (&c["in"], &c["out"]);
        let b = |k: &str| bytes(&i[k]);
        let key = |k: &str| zeroize::Zeroizing::new(fixed::<32>(&i[k]));
        let got = match text(&c["fn"]) {
            "account" => {
                let k = AccountKey::derive(text(&i["username"]), text(&i["password"]));
                json!({"key": hex(k.as_bytes()), "oldTag": k.old_tag()})
            }
            "loginId" => json!(hex(&*keys::login_id(text(&i["username"]), text(&i["password"])))),
            "own" => {
                let secret = i["secret"].as_str().map(|s| unhex(s).unwrap().try_into().unwrap());
                let own = OwnKeys::of(&AccountKey::from_bytes(&b("account")).unwrap(), secret.as_ref());
                json!({"tag": own.tag(), "key": hex(own.key())})
            }
            "ownSession" => {
                let own = recorded(&i["own"]);
                json!(hex(&*keys::own_session(&own, &key("shared"), &b("cKey"), &b("hKey"))))
            }
            "commit" => json!(hex(&*keys::commit(&b("hNonce"), &b("cKey"), &b("hKey")))),
            "guestSession" => {
                json!(hex(&*keys::guest_session(&key("shared"), &b("cKey"), &b("hKey"), &b("cNonce"), &b("hNonce"))))
            }
            "shareSession" => {
                json!(hex(&*keys::share_session(&key("shared"), text(&i["session"]), &b("cNonce"), &b("hNonce"))))
            }
            "code" => json!(keys::code(&b("cKey"), &b("hKey"), &b("cNonce"), &b("hNonce"))),
            "fingerprint" => json!(keys::fingerprint(&bytes(i))),
            "agree" => {
                let mine = Identity::new(&fixed(&i["mine"]["scalar"])).unwrap();
                assert_eq!(mine.public(), bytes(&i["mine"]["public"]));
                match mine.agree(&b("theirs")) {
                    Some(k) => json!({"ok": hex(&*k)}),
                    None => json!({"refused": "IOException", "why": "Bad key"}),
                }
            }
            f => panic!("{f}?"),
        };
        assert_eq!(&got, out, "{c}");
    }
}

fn recorded(own: &Json) -> OwnKeys {
    OwnKeys::recorded(text(&own["tag"]), fixed(&own["key"]))
}

fn identity(v: &Json) -> Identity {
    Identity::new(&fixed(&v["scalar"])).unwrap()
}

#[test]
fn vectors_handshakes() {
    let v = Vectors::of("connect/handshakes.json");
    let ids = v.shared("identities").clone();
    for c in v.cases() {
        let given = &c["given"];
        let name = text(&c["name"]);
        let sends = |k: &str| -> Vec<u8> { c[k].as_array().unwrap().iter().flat_map(bytes).collect() };
        let (says, answers) = (sends("controllerSends"), sends("hostSends"));
        // The nonces are the last thing each sends that isn't worked out from the rest.
        let last = |b: &[u8]| -> [u8; 16] { *b.last_chunk().unwrap() };
        let guest_key = bytes(&ids["guest"]["public"]);
        let (dials, takes) = match name.split(',').next().unwrap() {
            "SLC3" => {
                let own = recorded(&given["own"]);
                let dials = Handshake::dial_account(&own, identity(&given["controllerKey"]));
                (dials, Takes::network(Some((own, identity(&given["hostKey"]))), false, nobody()))
            }
            "SLG1" => (
                Handshake::dial_guest(identity(&given["controllerKey"]), last(&says)),
                Takes::network(None, true, nobody()),
            ),
            "SLS1" => {
                let s = text(&given["session"]).to_owned();
                let host = bytes(&ids["host"]["public"]);
                let dials = Handshake::dial_share(&s, identity(&ids["guest"]), &host, last(&says));
                (dials, Takes::network(None, false, Box::new(move |t| (t == s).then(|| guest_key.clone()))))
            }
            "SLB1" => (Handshake::meet(identity(&ids["guest"]), last(&says)), Takes::near(nobody())),
            n => panic!("{n}? {given}"),
        };
        let mut dials = dials;
        let mut host = Handshake::answer(takes, identity(&ids["host"]), last(&answers));
        // A byte at a time, so nothing hangs on how it's cut up. Only what's sent when it should be is right.
        let (mut heard, mut said) = (dials.outgoing(), Vec::new());
        let (mut from, mut to) = (heard.clone(), Vec::new());
        let (mut line, mut theirs) = (None, None);
        while !from.is_empty() || !to.is_empty() {
            for b in std::mem::take(&mut from) {
                theirs = host.feed(&[b]).unwrap().or(theirs);
            }
            to.extend(host.outgoing());
            said.extend(&to);
            for b in std::mem::take(&mut to) {
                line = dials.feed(&[b]).unwrap().or(line);
            }
            from.extend(dials.outgoing());
            heard.extend(&from);
        }
        assert_eq!((hex(&heard), hex(&said)), (hex(&says), hex(&answers)), "{name}");
        let (mut line, mut theirs) = (line.unwrap(), theirs.unwrap());
        let settled = &c["settled"];
        match (&line.with, &theirs.with) {
            (With::Account, With::Account) => assert_eq!(settled, &json!({})),
            (With::Guest { host_key, code }, With::Guest { host_key: h, code: d }) => {
                assert_eq!((host_key, code), (h, d));
                assert_eq!(settled["code"], *code);
                assert_eq!(bytes(&ids["host"]["public"]), *host_key);
            }
            (_, With::Share { session }) => assert_eq!(settled["session"], *session),
            (With::Met { salt, .. }, With::Met { salt: t, .. }) => {
                assert_eq!(salt, t);
                assert_eq!(bytes(&settled["salt"]), *salt);
            }
            with => panic!("{with:?}"),
        }
        assert!(!c["then"].as_array().unwrap().is_empty());
        for f in c["then"].as_array().unwrap() {
            let to = if text(&f["from"]) == "controller" { &mut theirs } else { &mut line };
            to.receive.feed(&bytes(&f["frame"]));
            assert_eq!(to.receive.next(), Ok(Some(read(&f["says"]))), "{name}");
        }
    }
}

#[test]
fn vectors_handshake_refusals() {
    let v = Vectors::of("connect/handshake-refusals.json");
    let ids = v.shared("identities").clone();
    for c in v.cases() {
        let name = text(&c["name"]);
        let (hears, answers) = (bytes(&c["hears"]), bytes(&c["answers"]));
        // A refusal in words comes after the whole handshake: magic, key, promise and nonce.
        let (answers, said) = answers.split_at(if c["sealed"].is_object() { 149 } else { answers.len() });
        let nonce = answers.last_chunk::<16>().copied().unwrap_or([9; 16]);
        let host = text(&c["side"]) == "host";
        let mut h = if host {
            let takes = &c["takes"];
            let guest = bytes(&ids["guest"]["public"]);
            let key_of = Box::new(move |s: &str| (s == "a-visit").then(|| guest.clone()));
            // Fresh, so only the recording knew it.
            let own = takes["own"].is_object().then(|| (recorded(&takes["own"]), who(5)));
            let takes = if yes(&takes["bluetooth"]) {
                Takes::near(key_of)
            } else {
                Takes::network(own, yes(&takes["guests"]), key_of).or_for_a_lock(yes(&takes["forgotten"]))
            };
            Handshake::answer(takes, identity(&ids["host"]), nonce)
        } else {
            match answers.get(..4).unwrap() {
                b"SLC3" => dial("robin"),
                // Its key is fresh, and only the recording knew it.
                b"SLG1" => Handshake::dial_guest(who(5), nonce),
                b"SLS1" => {
                    Handshake::dial_share("a-visit", identity(&ids["guest"]), &bytes(&ids["host"]["public"]), nonce)
                }
                b"SLB1" => Handshake::meet(identity(&ids["guest"]), nonce),
                m => panic!("{m:?}"),
            }
        };
        let got = h.feed(&hears);
        let out = &c["out"];
        let right = match &got {
            Ok(None) => out["refused"] == "EOFException",
            Ok(Some(line)) if line.with == With::Refused => out["refused"] == "SignedInOrOutException",
            Ok(Some(_)) => out["ok"] == "accepted",
            Err(LineError::SignedInOrOut) => out["refused"] == "SignedInOrOutException",
            Err(LineError::NotSeidr) => out["why"] == "Not a Seiðr device",
            Err(LineError::Nobody) => out["why"] == "nobody's here as that",
            Err(LineError::BadHandshake) => out["why"] == "Bad handshake",
            Err(LineError::BadKey) => out["why"] == "Bad key",
            Err(LineError::NotPromised) => out["why"] == "Handshake didn't verify",
            Err(_) => false,
        };
        assert!(right, "{name}: {got:?}, not {out}");
        if let (Ok(Some(mut line)), sealed @ Json::Object(_)) = (got, &c["sealed"]) {
            assert!(matches!(line.receive.next(), Ok(Some(Message::Hello(_)))), "{name}");
            let mut theirs = Line::with_key(fixed(&sealed["key"]), false, false);
            let why = Message::read(text(&sealed["json"])).unwrap();
            theirs.receive.feed(said);
            assert_eq!(theirs.receive.next(), Ok(Some(why.clone())), "{name}");
            theirs = Line::with_key(fixed(&sealed["key"]), false, false);
            assert_eq!(send(&mut line, &mut theirs, &why), Ok(Some(why)), "{name}");
        }
        // Nothing's given away that Android wouldn't have.
        let sent = h.outgoing();
        assert_eq!(sent.len(), answers.len(), "{name}");
        // Not the keys made for the one call.
        let same = if answers.starts_with(b"SLC3") || !host && answers.starts_with(b"SLG1") { 4 } else { sent.len() };
        assert_eq!(sent.get(..same), answers.get(..same), "{name}");
    }
}

#[test]
fn vectors_frames() {
    for c in Vectors::of("connect/frames.json").cases() {
        let host = match text(&c["side"]) {
            "h" => true,
            "c" => false,
            s => panic!("{s}?"),
        };
        let mut from = Line::with_key(fixed(&c["key"]), host, false);
        let mut to = Line::with_key(fixed(&c["key"]), !host, false);
        from.send.skip_to(long(&c["seq"]).try_into().unwrap());
        to.receive.skip_to(long(&c["seq"]).try_into().unwrap());
        let frame = bytes(&c["frame"]);
        assert_eq!(hex(&from.send.seal_bytes(&bytes(&c["zlib"]), fixed(&c["nonce"]))), hex(&frame));
        // In two parts: the first has nothing to say yet.
        let (a, b) = frame.split_at(frame.len() / 2);
        to.receive.feed(a);
        assert_eq!(to.receive.next(), Ok(None));
        to.receive.feed(b);
        let want = Message::read(text(&c["json"])).unwrap();
        assert_eq!(to.receive.next(), Ok(Some(want)), "{c}");
        assert_eq!(to.receive.next(), Ok(None));
    }
}

pub(crate) fn zlib(text: &[u8]) -> Vec<u8> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut z, text).unwrap();
    z.finish().unwrap()
}

#[test]
fn vectors_frame_refusals() {
    let v = Vectors::of("connect/frame-refusals.json");
    let key: [u8; 32] = fixed(v.shared("key"));
    for c in v.cases() {
        let name = text(&c["name"]);
        let guest = c.get("guest");
        let mut from = Line::with_key(key, false, false);
        let mut to = Line::with_key(key, true, guest.is_some());
        if !yes(&c["first"]) {
            send(&mut from, &mut to, &Message::Hello(hello())).unwrap().unwrap();
            if guest.is_some_and(|g| yes(&g["trusted"])) {
                to.receive.trust();
            }
        }
        if let Some(n) = c.get("length") {
            to.receive.feed(&(long(n) as u32).to_be_bytes());
        } else if let Some(n) = c.get("unpacked") {
            let empty = r#"{"type":"synced","lists":{"a":""}}"#;
            let m = empty.replace(r#""a":""#, &format!(r#""a":"{}"#, "x".repeat(place(n) - empty.len())));
            to.receive.feed(&from.send.seal_bytes(&zlib(m.as_bytes()), [3; 12]));
        } else {
            to.receive.feed(&bytes(&c["frame"]));
        }
        let got = to.receive.next();
        let out = &c["out"];
        let right = match &got {
            Ok(Some(m)) => out["ok"] == "read" || out.get("ok").is_some_and(|w| read::<Message>(w) == *m),
            Ok(None) => out["refused"] == "EOFException",
            Err(LineError::WrongAccount) => out["refused"] == "WrongAccountException",
            Err(_) => out.get("refused").is_some_and(|r| r != "EOFException" && r != "WrongAccountException"),
        };
        assert!(right, "{name}: {:?}, not {out}", got.map(|m| m.is_some()));
    }
}

#[test]
fn vectors_messages() {
    for c in Vectors::of("connect/messages.json").cases() {
        let sent: Message = read(&c["sent"]);
        assert_eq!(sent, read(&c["means"]), "{}", c["name"]);
        let out = written(&sent);
        assert!(has(&out, &c["sent"]), "{out} hasn't all of {}", c["sent"]);
        assert!(has(&c["means"], &out), "{out} says more than {}", c["means"]);
        assert_eq!(out.as_object().unwrap().keys().next().unwrap(), "type");
    }
}

#[test]
fn vectors_reading() {
    for c in Vectors::of("connect/reading.json").cases() {
        let got = Message::read(text(&c["json"]));
        match c["out"].get("means") {
            Some(means) => assert_eq!(got.unwrap(), read(means), "{}", c["name"]),
            None => assert!(c["out"].get("refused").is_some() && got.is_err(), "{}: {got:?}", c["name"]),
        }
    }
}

/// The device the vectors were recorded on.
const OWN_ID: &str = "1b9d6bcd-bbfd-4b2d-9b5d-ab8dfbbd4bed";

#[test]
fn vectors_mdns() {
    let v = Vectors::of("connect/mdns.json");
    assert_eq!(v.shared("type"), discovery::SERVICE);
    let robin = AccountKey::derive("robin", "not a real password");
    assert_eq!(v.shared("oldTag"), &robin.old_tag());
    let own = OwnKeys::recorded(text(v.shared("tag")), [0; 32]);
    for c in v.cases() {
        let (i, name) = (&c["in"], &c["name"]);
        match text(&c["fn"]) {
            "advertise" => {
                let id = text(&i["id"]);
                let got = discovery::txt(&discovery::Advert {
                    id,
                    name: text(&i["name"]),
                    kind: text(&i["kind"]),
                    own: (yes(&i["signedIn"]) && !yes(&i["waiting"])).then_some(&own),
                    lent: yes(&i["visited"]).then_some(&own),
                    signed_in: yes(&i["signedIn"]),
                    open: yes(&i["anyonePlays"]) || yes(&i["picker"]) || !yes(&i["signedIn"]) && !yes(&i["visited"]),
                    welcoming: yes(&i["picker"]),
                    forgot: yes(&i["forgot"]),
                });
                let want: Vec<_> = c["out"]["txt"]
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(k, v)| (k.as_str(), text(v).to_owned()))
                    .collect();
                assert_eq!(got, want, "{name}");
                assert_eq!(c["out"]["service"], discovery::instance(id));
            }
            "resolved" => {
                let found = discovery::Found {
                    txt: i["txt"]
                        .as_object()
                        .unwrap()
                        .iter()
                        .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").into()))
                        .collect(),
                    addresses: i["address"].as_str().into_iter().map(|a| a.parse().unwrap()).collect(),
                    port: place(&i["port"]).try_into().unwrap(),
                };
                let tag = (!yes(&i["waiting"])).then_some(own.tag());
                let peer = |v: &Json| (!v.is_null()).then(|| read::<Peer>(v));
                let got = found.device(OWN_ID, tag, &robin.old_tag()).filter(|_| yes(&i["signedIn"]));
                assert_eq!(got, peer(&c["device"]), "{name}");
                assert_eq!(found.nearby(OWN_ID), peer(&c["nearby"]), "{name}");
            }
            f => panic!("{f}?"),
        }
    }
}

#[test]
fn only_a_device_nearby_is_called_back() {
    let request = "0123456789abcdef0123456789abcdef";
    let asks = |to: &str, c: &str, ip: &str, port: u16| {
        let txt = discovery::call_back_txt(to, c).into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
        discovery::Found { txt, addresses: vec![ip.parse().unwrap()], port }.call_back("me", false)
    };
    for ip in ["10.0.0.219", "192.168.1.2", "172.16.0.9", "169.254.3.4", "100.64.0.1", "fd00::1"] {
        assert_eq!(asks("me", request, ip, 40000).map(|c| c.request), Some(request.into()), "{ip}");
    }
    for ip in ["1.1.1.1", "127.0.0.1", "0.0.0.0", "224.0.0.251", "100.128.0.1", "::1", "2606:4700::1111"] {
        assert_eq!(asks("me", request, ip, 40000), None, "{ip}");
    }
    assert_eq!(asks("somebody", request, "10.0.0.2", 40000), None);
    assert_eq!(asks("me", "short", "10.0.0.2", 40000), None);
    assert_eq!(asks("me", &request.replace('0', "\n"), "10.0.0.2", 40000), None);
    assert_eq!(asks("me", request, "10.0.0.2", 22), None, "a service of the whole computer's");
}

#[test]
fn devices_and_speakers_are_listed_once_and_in_order() {
    let peer = |id: &str, name: &str, host: &str, port| {
        let found = discovery::Found {
            txt: vec![("id".into(), id.into()), ("n".into(), name.into())],
            addresses: vec![host.parse().unwrap()],
            port,
        };
        found.nearby("me").unwrap()
    };
    let cast = |id, host: &str, port| discovery::cast_peer(id, id, vec![host.into()], port, None, 0);
    let (devices, speakers) = discovery::listed(
        vec![peer("b", "TV", "192.0.2.2", 1), peer("a", "Fold", "192.0.2.1", 1), peer("b", "TV", "192.0.2.2", 1)],
        // The TV's own, this device's, a group led by the TV, and a speaker.
        vec![
            cast("tv", "192.0.2.2", 8009),
            cast("me", "192.0.2.9", 8009),
            cast("group", "192.0.2.2", 32_000),
            cast("den", "192.0.2.3", 8009),
        ],
        &["192.0.2.9".into()],
        |a, b| a.cmp(b),
    );
    let ids = |l: Vec<Peer>| l.into_iter().map(|p| p.id).collect::<Vec<_>>().join(" ");
    assert_eq!(ids(devices), "a b");
    let speakers = ids(speakers);
    assert!(
        speakers.contains("den") && speakers.contains("group") && !speakers.contains("tv") && !speakers.contains("me"),
        "{speakers}"
    );
}

#[test]
fn an_identity_is_kept_as_android_keeps_it() {
    let me = who(9);
    let back = Identity::from_pkcs8(&me.to_pkcs8().unwrap()).unwrap();
    assert_eq!(back.public(), me.public());
    assert!(Identity::new(&[0; 32]).is_none() && Identity::new(&[0xff; 32]).is_none());
    assert!(Identity::from_pkcs8(b"nonsense").is_none());
}

#[test]
fn a_frame_opens_once_and_in_its_place() {
    let (mut c, mut h) = same_account();
    let first = c.send.seal(&Message::Hello(hello()), [1; 12]).unwrap();
    let op = |n| Message::Op { seq: n, op: RemoteOp::Prepare };
    let (second, third) = (c.send.seal(&op(1), [2; 12]).unwrap(), c.send.seal(&op(2), [3; 12]).unwrap());
    for (then, why) in [(&first, "again"), (&third, "out of turn")] {
        let mut h = Line::with_key([1; 32], true, false);
        let mut c = Line::with_key([1; 32], false, false);
        assert!(send(&mut c, &mut h, &op(0)).unwrap().is_some());
        h.receive.feed(then);
        assert_eq!(h.receive.next(), Err(LineError::NotVerified), "{why}");
    }
    h.receive.feed(&[first.clone(), first].concat());
    assert!(h.receive.next().unwrap().is_some());
    assert_eq!(h.receive.next(), Err(LineError::NotVerified));
    // And once over it stays over.
    h.receive.feed(&second);
    assert_eq!(h.receive.next(), Err(LineError::NotVerified));
}

#[test]
fn a_side_cant_be_sent_its_own_words() {
    let (mut c, _) = same_account();
    let said = c.send.seal(&Message::Hello(hello()), [1; 12]).unwrap();
    c.receive.feed(&said);
    assert_eq!(c.receive.next(), Err(LineError::WrongAccount));
}

#[test]
fn whats_after_the_handshake_isnt_lost() {
    let mut dials = dial("luke");
    let mut host = host_of(Some("luke"), false);
    let hers = dials.outgoing();
    let mut answer = { host_of(Some("luke"), false) };
    answer.feed(&hers).unwrap().unwrap();
    let mut c = dials.feed(&answer.outgoing()).unwrap().unwrap();
    let hello = Message::Hello(hello());
    let all = [hers, c.send.seal(&hello, [1; 12]).unwrap()].concat();
    let mut h = host.feed(&all).unwrap().unwrap();
    assert_eq!(h.receive.next(), Ok(Some(hello)));
}

#[test]
fn nothing_secret_is_ever_printed() {
    let key = AccountKey::from_bytes(&[0xab; 32]).unwrap();
    let (c, h) = joined(Handshake::dial_guest(who(2), [2; 16]), host_of(None, true));
    let With::Guest { code, .. } = &c.with else { panic!() };
    let guest = Message::Guest(Box::new(Guest { password: Secret::new("hunter2"), ..Guest::default() }));
    let sign_in = Message::SignIn(SignIn { password: Secret::new("hunter2"), ..SignIn::default() });
    let own = OwnKeys::of(&key, Some(&[0xab; 32]));
    let dials = Handshake::dial_account(&own, who(0xab));
    let takes = Takes::network(Some((own.clone(), who(0xab))), true, nobody());
    let all = format!("{key:?} {own:?} {:?} {c:?} {h:?} {guest:?} {sign_in:?} {dials:?} {takes:?}", who(0xab));
    for secret in ["hunter2", "171, 171", "abab", "ABAB", code] {
        assert!(!all.contains(secret), "{secret} in {all}");
    }
}

// VolumeRulesTest, and its vectors

use volume::{Action, Link, Output, Shown, StepPacer, VolumeRules};

const SPEAKER_OUT: Output = Output { kind: 2, link: Link::Other };
const ARC: Output = Output { kind: 10, link: Link::Arc };
const HDMI: Output = Output { kind: 9, link: Link::Hdmi };
const UP: Action = Action::Step { up: true };
const DOWN: Action = Action::Step { up: false };
const HIDDEN: Shown = shown(50, 100, true);

const fn shown(level: i32, max: i32, steps_only: bool) -> Shown {
    Shown { level, max, steps_only }
}

fn rules() -> VolumeRules {
    VolumeRules::new(false)
}

#[test]
fn ordinary_devices_keep_their_levels() {
    let mut r = rules();
    assert_eq!(r.shown(SPEAKER_OUT, 7, 15, 0), shown(7, 15, false));
    assert_eq!(r.ask(SPEAKER_OUT, 12, 0, 7, 7, 15), Action::Level(12));
    assert_eq!(r.ask(SPEAKER_OUT, 8, 1, 7, 7, 15), Action::Level(8));
    assert_eq!(r.ask(SPEAKER_OUT, 99, 0, 7, 7, 15), Action::Level(15));
    assert_eq!(r.ask(SPEAKER_OUT, 15, 0, 15, 15, 15), Action::Level(15));
    // A safe-volume warning can hold a level back: that's no reason to start stepping.
    assert_eq!(r.did_set(SPEAKER_OUT, 12, 7, 7), None);
}

#[test]
fn a_receiver_takes_one_step_however_far_is_asked() {
    let mut r = rules();
    assert_eq!(r.shown(ARC, 15, 15, 0), HIDDEN);
    for (asked, way) in [(51, UP), (49, DOWN), (100, UP), (0, DOWN)] {
        assert_eq!(r.ask(ARC, asked, 0, 50, 15, 15), way);
    }
}

#[test]
fn a_receiver_that_reports_its_level_shows_it() {
    let mut r = rules();
    r.shown(ARC, 20, 100, 0);
    assert_eq!(r.shown(ARC, 20, 100, 10_000), HIDDEN);
    assert_eq!(r.shown(ARC, 21, 100, 11_000), shown(21, 100, true));
    assert_eq!(r.shown(ARC, 21, 100, 60_000), shown(21, 100, true));
    // Its ends still take a press: Android's level may lag the receiver's.
    assert_eq!(r.ask(ARC, 100, 0, 100, 100, 100), UP);
    assert_eq!(r.ask(ARC, 0, 0, 0, 0, 100), DOWN);
    // A press that crossed a new level on the way: 1.16's doesn't say which way it meant.
    assert_eq!(r.ask(ARC, 21, 0, 21, 21, 100), Action::None);
    assert_eq!(r.ask(ARC, 21, 1, 21, 21, 100), UP);
    assert_eq!(r.ask(ARC, 21, -1, 21, 21, 100), DOWN);
}

#[test]
fn switching_outputs_is_not_the_receiver_reporting() {
    let mut r = rules();
    r.shown(SPEAKER_OUT, 7, 15, 0);
    r.shown(ARC, 7, 15, 10_000); // read a moment before Android's level switched too
    assert_eq!(r.shown(ARC, 15, 15, 11_000), HIDDEN);
    assert_eq!(r.shown(ARC, 15, 15, 20_000), HIDDEN);
    r.shown(ARC, 14, 15, 21_000);
    // And a receiver that has reported its level once is believed from then on, only there.
    assert_eq!(r.shown(SPEAKER_OUT, 7, 15, 22_000), shown(7, 15, false));
    assert_eq!(r.shown(ARC, 14, 15, 23_000), shown(14, 15, true));
}

#[test]
fn a_receiver_known_to_report_is_believed_after_a_restart() {
    let mut r = rules();
    let mut told = 0;
    for (level, now) in [(20, 0), (21, 10_000), (22, 11_000)] {
        r.shown(ARC, level, 100, now);
        told += i32::from(r.learned());
    }
    assert_eq!(told, 1);
    assert_eq!(VolumeRules::new(true).shown(ARC, 32, 100, 0), shown(32, 100, true));
}

#[test]
fn an_hdmi_box_whose_level_is_ignored_steps_instead() {
    let mut r = rules();
    assert_eq!(r.shown(HDMI, 15, 15, 0), shown(15, 15, false));
    assert_eq!(r.ask(HDMI, 14, 0, 15, 15, 15), Action::Level(14));
    assert_eq!(r.did_set(HDMI, 14, 15, 15), Some(false));
    assert_eq!(r.shown(HDMI, 15, 15, 5_000), HIDDEN);
    assert_eq!(r.ask(HDMI, 51, 0, 50, 15, 15), UP);
}

#[test]
fn an_hdmi_box_that_takes_levels_keeps_them() {
    let mut r = rules();
    r.shown(HDMI, 10, 15, 0);
    assert_eq!(r.did_set(HDMI, 14, 10, 14), None);
    assert_eq!(r.shown(HDMI, 14, 15, 5_000), shown(14, 15, false));
    // Up at the top would otherwise never reach a receiver that only takes steps.
    assert_eq!(r.ask(HDMI, 15, 0, 15, 15, 15), UP);
}

#[test]
fn a_held_key_goes_at_the_receivers_pace() {
    let mut pacer = StepPacer::default();
    let (mut due, mut sent) = (None, 0);
    // 13 presses a second for 2 s, as a phone sends them.
    for now in 0..=2_000 {
        if now % 75 == 0 && now < 2_000 {
            due = pacer.press(true, now).map(|wait| now + wait).or(due);
        }
        if due == Some(now) {
            due = None;
            assert_eq!(pacer.take(0, now), Some(true));
            sent += 1;
        }
    }
    assert!((9..=11).contains(&sent), "{sent}");
    // Let go: at most the one that was waiting.
    if let Some(late) = due {
        pacer.take(0, late);
    }
    assert_eq!(pacer.take(0, 9_000), None);
}

#[test]
fn the_latest_press_is_the_one_that_counts() {
    let mut p = StepPacer::default();
    assert_eq!(p.press(true, 1_000), Some(0));
    assert_eq!(p.take(20, 1_000), Some(true));
    assert_eq!(p.press(true, 1_050), Some(150));
    assert_eq!(p.press(false, 1_100), None);
    assert_eq!(p.take(20, 1_200), Some(false));
}

#[test]
fn the_level_is_the_last_that_settled() {
    let mut p = StepPacer::default();
    assert_eq!(p.level(20, 1_000), 20);
    p.press(true, 1_000);
    p.take(20, 1_000);
    assert_eq!(p.level(21, 1_050), 20); // Android's guess
    assert_eq!(p.level(20, 1_300), 20);
    p.press(true, 1_400);
    p.take(20, 1_400);
    assert_eq!(p.level(21, 1_400 + volume::ANSWER_MS), 21);
}

fn way(up: Option<bool>) -> Json {
    json!(up.map(|up| if up { "up" } else { "down" }))
}

fn output(v: &Json) -> Output {
    let link = match text(&v[1]) {
        "ARC" => Link::Arc,
        "HDMI" => Link::Hdmi,
        "OTHER" => Link::Other,
        l => panic!("{l}?"),
    };
    Output { kind: int(&v[0]), link }
}

#[test]
fn vectors_volume() {
    let v = Vectors::of("media/volume.json");
    let want = json!({"gapMs": volume::GAP_MS, "settleMs": volume::ANSWER_MS, "standIn": volume::STAND_IN, "standInMax": volume::STAND_IN_MAX});
    assert_eq!(v.shared("consts"), &want);
    for c in v.cases() {
        match text(&c["fn"]) {
            "rules" => {
                let mut r = VolumeRules::new(yes(&c["followed"]));
                let mut follows = 0;
                for s in c["steps"].as_array().unwrap() {
                    if let Some(a) = s.get("shown") {
                        let got = r.shown(output(&a[0]), int(&a[1]), int(&a[2]), long(&a[3]));
                        assert_eq!(json!([got.level, got.max, got.steps_only]), s["out"], "{} {s}", c["name"]);
                        follows += i64::from(r.learned());
                        assert_eq!(follows, long(&s["follows"]), "{} {s}", c["name"]);
                    } else if let Some(a) = s.get("ask") {
                        let n = |i: usize| int(&a[i]);
                        let got = match r.ask(output(&a[0]), n(1), n(2), n(3), n(4), n(5)) {
                            Action::Level(l) => format!("level {l}"),
                            Action::Step { up: true } => "up".into(),
                            Action::Step { up: false } => "down".into(),
                            Action::None => "nothing".into(),
                        };
                        assert_eq!(s["out"], got, "{} {s}", c["name"]);
                    } else {
                        let a = &s["didSet"];
                        let got = r.did_set(output(&a[0]), int(&a[1]), int(&a[2]), int(&a[3]));
                        assert_eq!(way(got), s["out"], "{} {s}", c["name"]);
                    }
                }
            }
            "pacer" => {
                let (mut p, mut android) = (StepPacer::default(), 20);
                for s in c["steps"].as_array().unwrap() {
                    let at = |k: &str| s.get(k).map(long);
                    if let Some(now) = at("press") {
                        assert_eq!(json!(p.press(yes(&s["up"]), now)), s["wait"], "{} {s}", c["name"]);
                        assert_eq!(p.level(android, now), int(&s["shown"]), "{} {s}", c["name"]);
                    } else if let Some(now) = at("take") {
                        assert_eq!(p.take(android, now), Some(yes(&s["up"])), "{} {s}", c["name"]);
                        android = int(&s["android"]);
                    } else {
                        assert_eq!(p.level(android, at("look").unwrap()), int(&s["shown"]), "{} {s}", c["name"]);
                    }
                }
            }
            "take" => assert_eq!(json!(StepPacer::default().take(20, 0)), c["out"]),
            f => panic!("{f}?"),
        }
    }
}

#[test]
fn names_sort_as_java_does() {
    // By UTF-16 units: 𝄞 (a surrogate pair) before ﬁ.
    assert_eq!(super::text::java_order("𝄞", "ﬁ"), Ordering::Less);
}
