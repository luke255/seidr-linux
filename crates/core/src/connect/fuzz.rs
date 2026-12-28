//! Everything that reads what another device, the server or a speaker says, against the recorded vectors gone wrong.
//!
//! Each run of the tests does a little, the same every time. For longer, and other seeds (minutes: run the test binary
//! itself, so nothing waits on a build):
//!
//! ```sh
//! SEIDR_FUZZ_SECONDS=60 SEIDR_FUZZ_SEED=1 choom -n 900 -- target/debug/build/seidr-core/…/out/seidr_core-… fuzz --nocapture
//! ```
//!
//! It's built with overflow checks, so sums that don't fit are found as well.

use std::collections::{BTreeMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

use super::json::{self, Value};
use super::keys::{Identity, OwnKeys};
use super::line::{Handshake, Line, Opener, Takes};
use super::message::{Message, QueueEntry};
use super::proof::*;
use super::volume::{Link, Output, StepPacer, VolumeRules};
use super::{discovery, message};
use crate::cast::{protocol, queue, relay, wire};
use crate::listening::{self, StatusList};
use crate::server::model::{NowPlaying, Playlist};
use crate::share::{self, near, own, rules};
use crate::synced;

/// Runs `one` on input after input; it says whether anything came of it. Prints what it takes to have a failure again.
fn fuzz(name: &str, times: u64, mut one: impl FnMut(&mut Rng) -> bool) {
    let number = |k: &str| std::env::var(k).ok().map(|s| s.parse::<u64>().unwrap());
    let budget = number("SEIDR_FUZZ_SECONDS").map(Duration::from_secs);
    let base = number("SEIDR_FUZZ_SEED").unwrap_or(0) << 40;
    let (start, mut n, mut read, mut slowest) = (Instant::now(), 0, 0, Duration::ZERO);
    while budget.map_or(n < times, |b| start.elapsed() < b) {
        let at = Instant::now();
        match catch_unwind(AssertUnwindSafe(|| one(&mut Rng(base + n)))) {
            Ok(ok) => read += u64::from(ok),
            Err(_) => panic!("{name}: seed {} number {n}", base >> 40),
        }
        slowest = slowest.max(at.elapsed());
        n += 1;
    }
    println!("{name}: {n} in {:?}, {read} of them read; the slowest took {slowest:?}", start.elapsed());
    assert!(read > 0, "{name}: nothing got through, so little was tried");
    assert!(slowest < Duration::from_secs(5), "{name}: {slowest:?} for one");
}

/// What tends to break things.
const ODD: [&[u8]; 24] = [
    b"null",
    b"-1",
    b"0",
    b"9223372036854775807",
    b"-9223372036854775808",
    b"2147483647",
    b"-2147483648",
    b"99999999999999999999",
    b"1e308",
    b"1e-400",
    b"\"\"",
    b"[]",
    b"{}",
    b"[[[[[[[[",
    b"{\"a\":",
    b"\\ud800",
    b"\\u0000",
    b"\xff\xff\xff\xff",
    b"\x00\x00\x00\x00",
    b"\x7f\xff\xff\xff",
    "é♪🎵".as_bytes(),
    b"true",
    b"\"type\":\"op\",",
    b",",
];

fn mutate(r: &mut Rng, from: &[Vec<u8>]) -> Vec<u8> {
    let mut b = from[r.below(from.len())].clone();
    // One in sixteen as it was, so what follows a good one is tried too.
    for _ in 0..r.below(16).min(5) {
        let at = r.below(b.len() + 1);
        let to = (at + r.below(24)).min(b.len());
        match r.below(8) {
            0 | 1 if at < b.len() => b[at] ^= 1 << r.below(8),
            2 if at < b.len() => b[at] = r.next() as u8,
            3 => drop(b.drain(at..to)),
            4 => drop(b.splice(at..to, ODD[r.below(ODD.len())].iter().copied())),
            5 => {
                let other = &from[r.below(from.len())];
                let x = r.below(other.len() + 1);
                b.splice(at..to, other[x..(x + r.below(64)).min(other.len())].iter().copied());
            }
            6 => {
                let again = b[at..to].to_vec();
                b.splice(at..at, again);
            }
            _ if r.below(4) == 0 => b.truncate(at),
            _ => {}
        }
    }
    b
}

/// Changes a number, a text or a whole branch and keeps it JSON, so it's read further in than bytes gone wrong are.
fn bend(r: &mut Rng, v: &mut Json) {
    match v {
        Json::Object(o) if !o.is_empty() && r.below(12) > 0 => {
            let k = o.keys().nth(r.below(o.len())).unwrap().clone();
            if r.below(16) == 0 { drop(o.remove(&k)) } else { bend(r, &mut o[&k]) }
        }
        Json::Array(a) if !a.is_empty() && r.below(12) > 0 => {
            let i = r.below(a.len());
            match r.below(8) {
                0 => drop(a.remove(i)),
                1 => a.push(a[i].clone()),
                _ => bend(r, &mut a[i]),
            }
        }
        Json::Number(_) => {
            let odd = [0, -1, 1, 2, 9, i64::from(i32::MAX), i64::from(i32::MIN), i64::MAX, i64::MIN, 1_800_000_000_000];
            *v = json!(odd[r.below(odd.len())]);
        }
        _ => {
            *v =
                [json!(null), json!(""), json!("a|1"), json!(true), json!([]), json!({}), json!(-1)][r.below(7)].clone()
        }
    }
}

fn lines(file: &str, of: impl Fn(&Json) -> Option<String>) -> Vec<Vec<u8>> {
    Vectors::of(file).cases().iter().filter_map(&of).filter(|s| s.len() < 60_000).map(String::into_bytes).collect()
}

/// Every message and note, as JSON.
fn texts_said() -> Vec<Vec<u8>> {
    let word = |k: &'static str| move |c: &Json| c.get(k)?.as_str().map(Into::into);
    let mut all = lines("connect/messages.json", |c| Some(c["sent"].to_string()));
    all.extend(lines("connect/messages.json", |c| Some(c["means"].to_string())));
    all.extend(lines("connect/reading.json", word("json")));
    all.extend(lines("notes/shared-queue.json", word("json")));
    all.extend(lines("notes/own-queue.json", word("json")));
    all.extend(lines("notes/listening.json", word("comment")));
    all.extend(lines("notes/settings.json", word("comment")));
    all.extend(lines("media/cast-protocol.json", |c| Some(c.get("in").unwrap_or(&c["out"]).to_string())));
    all
}

/// Half the time still JSON.
fn said(r: &mut Rng, from: &[Vec<u8>]) -> String {
    if r.below(2) == 0
        && let Ok(mut v) = serde_json::from_slice(&from[r.below(from.len())])
    {
        for _ in 0..=r.below(4) {
            bend(r, &mut v);
        }
        return v.to_string();
    }
    String::from_utf8_lossy(&mutate(r, from)).into_owned()
}

fn odd_long(r: &mut Rng) -> i64 {
    [0, 1, -1, i64::MAX, i64::MIN, 1_800_000_000_000, r.next() as i64, r.next() as i64 % 1_000][r.below(8)]
}

fn odd_int(r: &mut Rng) -> i32 {
    [0, 1, -1, 2, 50, 100, i32::MAX, i32::MIN, r.next() as i32, r.next() as i32 % 10][r.below(10)]
}

fn try_ops(r: &mut Rng, m: &Message) {
    if let Message::Op { op, .. } = m {
        let q: Vec<_> = (0..r.below(6)).map(|i| QueueEntry::new(format!("a|{i}"), "a", "")).collect();
        rules::by_key(op, &q, odd_int(r), r.below(4));
    }
}

fn try_queue(r: &mut Rng, q: &[QueueEntry], index: i32) {
    for i in [usize::try_from(index).unwrap_or(0), r.below(q.len() + 2), usize::MAX] {
        rules::window(q, i, rules::BEFORE, rules::AFTER);
        rules::place_after(q, i, q.first().map(|e| e.key.as_str()));
        rules::kid_may_add(q, i, "kit", "s1");
        assert!(rules::kid_place(q, i, "kit", &["kit", "alex"]) <= q.len());
    }
}

fn list(name: &str, comment: String) -> Playlist {
    Playlist {
        id: "p".into(),
        name: name.into(),
        owner: Some("robin".into()),
        comment: Some(comment),
        ..Playlist::default()
    }
}

fn try_listeners(r: &mut Rng, lists: &[Playlist]) {
    let e = NowPlaying {
        username: "sam".into(),
        minutes_ago: r.next() as u32,
        duration: r.next() as u32,
        ..NowPlaying::default()
    };
    let now = odd_long(r);
    let got = listening::listeners(Some("kit"), lists, &[e], now, None);
    for l in &got {
        l.position_at(odd_long(r));
    }
    listening::cards(&got);
}

fn try_share(r: &mut Rng, text: &str) -> bool {
    let Ok(n) = json::from_str::<share::ShareNote>(text) else { return false };
    let comment = n.to_comment().unwrap();
    if n.v == 1 {
        // A float too big for 32 bits reads as infinite, which JSON can't say again: then it's None, as it is there.
        if let Some(again) = share::ShareNote::from_comment(&comment) {
            assert_eq!(again, n);
        }
    }
    if let Some(room) = &n.room {
        let logged: HashSet<_> = room.played.first().map(|p| p.id()).into_iter().collect();
        rules::owed(room, room.members.first().map_or("", |m| &m.session), &logged);
        room.people();
        try_queue(r, &room.state.entries, room.state.index);
    }
    let lists = [list(rules::NAME, comment)];
    rules::rooms(rules::posts(&lists), odd_long(r));
    try_listeners(r, &lists);
    true
}

fn try_own(r: &mut Rng, text: &str) -> bool {
    let Ok(n) = json::from_str::<share::OwnNote>(text) else { return false };
    own::notes(&[list(rules::NAME, n.to_comment().unwrap())], "Robin");
    if let Some(h) = &n.hold {
        h.position_at(odd_long(r));
        own::took(&h.members, h);
        try_queue(r, &h.state.entries, h.state.index);
    }
    let at = [own::Where::Screen, own::Where::Car, own::Where::Away][r.below(3)];
    let mine = own::Mine { device: "77aa", chosen: odd_long(r), playing: r.below(2) == 0, at };
    own::decide(&mine, [&n, &n], odd_long(r));
    own::until(r.below(2) == 0, odd_long(r), odd_long(r), odd_long(r), odd_long(r));
    true
}

fn try_status(r: &mut Rng, text: &str) -> bool {
    let Some(l) = StatusList::from_comment(text) else { return false };
    assert_eq!(StatusList::from_comment(&l.to_comment().unwrap()).as_ref(), Some(&l));
    l.with_device("77aa", l.devices.first().map(|d| d.1.clone()), odd_long(r));
    listening::until(["play", "pause", "stop"][r.below(3)], odd_long(r), odd_long(r), odd_long(r));
    try_listeners(r, &[list(listening::NAME, text.into())]);
    true
}

fn try_settings(r: &mut Rng, text: &str) -> bool {
    synced::has_picture(Some(text));
    let theirs = synced::read(synced::List::Profile, Some(text));
    let Some(c) = synced::Comment::parse(text) else { return false };
    let mut kept = c.clone();
    kept.before.truncate(synced::KEEP);
    assert_eq!(synced::Comment::parse(&c.write()), Some(kept));
    let both = synced::merge(&c.now.set, &theirs);
    let local: BTreeMap<_, _> = theirs.iter().map(|(k, s)| (k.clone(), s.value.clone())).collect();
    let ours = |n: &str| n.len().is_multiple_of(2);
    let noted = synced::note(&both, &local, ours, odd_long(r), r.below(2) == 0);
    synced::changes(&local, &noted, ours);
    synced::Comment::next(Some(&c), noted, odd_long(r));
    true
}

fn try_cast(v: &Value<'_>) {
    let _ = protocol::receiver_status(v);
    let _ = protocol::media_status(v);
    let ids = protocol::item_ids(v);
    let items: Vec<_> = protocol::item_keys(v).into_iter().collect();
    queue::plan(&items, ids.first().copied().unwrap_or(4), &["a", "s1|k1"]);
}

#[test]
fn fuzz_text() {
    let from = texts_said();
    fuzz("text", 6_000, |r| {
        let text = said(r, &from);
        let mut read = false;
        if let Ok(v) = Value::parse(&text) {
            assert!(v.same(&Value::parse(&v.to_string()).unwrap()));
            try_cast(&v);
        }
        if let Ok(m) = Message::read(&text) {
            read = true;
            let again = m.write().unwrap();
            if !again.contains("Gain\":null") {
                assert_eq!(Message::read(&again).as_ref().ok(), Some(&m), "{text}");
            }
            try_ops(r, &m);
        }
        read |= try_share(r, &text);
        read |= try_own(r, &text);
        read |= try_status(r, &text);
        read | try_settings(r, &text)
    });
}

/// Feeds it in pieces, and reads until there's no more to be had.
fn hear(r: &mut Rng, to: &mut Opener, bytes: &[u8]) -> bool {
    let mut read = false;
    let mut rest = bytes;
    while !rest.is_empty() {
        let (a, b) = rest.split_at((1 + r.below(200)).min(rest.len()));
        to.feed(a);
        loop {
            match to.next() {
                Ok(Some(_)) => read = true,
                Ok(None) => break,
                Err(e) => {
                    assert_eq!(to.next().unwrap_err(), e);
                    return read;
                }
            }
        }
        rest = b;
    }
    read
}

#[test]
fn fuzz_frames() {
    let texts = texts_said();
    let packed: Vec<_> = texts.iter().map(|t| super::tests::zlib(t)).collect();
    let key = [3; 32];
    let good: Vec<_> = Vectors::of("connect/frames.json")
        .cases()
        .iter()
        .map(|c| (fixed::<32>(&c["key"]), bytes(&c["frame"])))
        .collect();
    fuzz("frames", 3_000, |r| {
        let stranger = r.below(2) == 0;
        let mut from = Line::with_key(key, false, false);
        let mut to = Line::with_key(key, true, stranger);
        // From someone with the key: what's inside has gone wrong. And from someone without.
        let bytes: Vec<u8> = match r.below(3) {
            0 => {
                let (a, b) = (said(r, &texts), said(r, &texts));
                [a, b].iter().flat_map(|t| from.send.seal_bytes(&super::tests::zlib(t.as_bytes()), r.bytes())).collect()
            }
            1 => from.send.seal_bytes(&mutate(r, &packed), r.bytes()),
            _ => {
                let (key, frame) = &good[r.below(good.len())];
                to = Line::with_key(*key, r.below(2) == 0, stranger);
                mutate(r, std::slice::from_ref(frame))
            }
        };
        hear(r, &mut to.receive, &bytes)
    });
}

#[test]
fn fuzz_handshakes() {
    let v = Vectors::of("connect/handshakes.json");
    let host = Identity::new(&fixed(&v.shared("identities")["host"]["scalar"])).unwrap();
    let guest = Identity::new(&fixed(&v.shared("identities")["guest"]["scalar"])).unwrap();
    let all = |k: &str| -> Vec<Vec<u8>> {
        let sent = |c: &Json| {
            let then = c["then"].as_array().unwrap().iter().flat_map(|f| bytes(&f["frame"]));
            c[k].as_array().unwrap().iter().flat_map(bytes).chain(then).collect()
        };
        v.cases().iter().map(sent).collect()
    };
    let (dialled, answered) = (all("controllerSends"), all("hostSends"));
    let given = &v.cases()[0]["given"];
    let own = OwnKeys::recorded(text(&given["own"]["tag"]), fixed(&given["own"]["key"]));
    let fresh = |side: &str| Identity::new(&fixed(&given[side]["scalar"])).unwrap();
    fuzz("handshakes", 400, |r| {
        let (mine, key) = (r.bytes(), guest.public().to_vec());
        let key_of = Box::new(move |s: &str| (s == "a-visit").then(|| key.clone()));
        let (mut h, bytes) = if r.below(2) == 0 {
            let takes = match r.below(4) {
                0 => Takes::near(key_of),
                1 => Takes::network(None, true, key_of),
                n => Takes::network(Some((own.clone(), fresh("hostKey"))), n == 2, key_of),
            };
            (Handshake::answer(takes, host.clone(), mine), mutate(r, &dialled))
        } else {
            let h = match r.below(4) {
                0 => Handshake::dial_account(&own, fresh("controllerKey")),
                1 => Handshake::dial_guest(guest.clone(), mine),
                2 => Handshake::dial_share("a-visit", guest.clone(), host.public(), mine),
                _ => Handshake::meet(guest.clone(), mine),
            };
            (h, mutate(r, &answered))
        };
        let (a, b) = bytes.split_at(r.below(bytes.len() + 1));
        h.outgoing();
        for part in [a, b] {
            match h.feed(part) {
                Ok(Some(mut line)) => {
                    h.outgoing();
                    let _ = line.receive.next();
                    hear(r, &mut line.receive, b);
                    return true;
                }
                Ok(None) => drop(h.outgoing()),
                Err(_) => {
                    // Fed again though it's over, it stays over.
                    assert!(h.feed(b).is_err());
                    return false;
                }
            }
        }
        false
    });
}

#[test]
fn fuzz_comments() {
    let texts = texts_said();
    let word = |c: &Json| c["comment"].as_str().map(Into::into);
    let mut comments = lines("notes/shared-queue.json", word);
    comments.extend(lines("notes/own-queue.json", word));
    let gzip = |b: &[u8]| {
        let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut z, b).unwrap();
        z.finish().unwrap()
    };
    let packed: Vec<_> = texts.iter().map(|t| gzip(t)).collect();
    fuzz("comments", 3_000, |r| {
        let b64 = |b: &[u8]| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b);
        let comment = match r.below(3) {
            0 => String::from_utf8_lossy(&mutate(r, &comments)).into_owned(),
            n => {
                let inside = if n == 1 { mutate(r, &packed) } else { gzip(said(r, &texts).as_bytes()) };
                ["seidr1:", "seidr-own1:"][r.below(2)].to_string() + &b64(&inside)
            }
        };
        share::notes::key_bytes(&comment);
        let own = share::OwnNote::from_comment(&comment);
        assert!(own.is_none() || share::OwnNote::is_one(&comment));
        own.is_some() | share::ShareNote::from_comment(&comment).is_some()
    });
}

#[test]
fn fuzz_cast() {
    let frames = Vectors::of("media/cast-wire.json");
    let hexed = |c: &Json| c["out"].as_str().or(c["bytes"].as_str()).map(|h| super::text::unhex(h).unwrap());
    let frames: Vec<_> = frames.cases().iter().filter_map(hexed).collect();
    let token = "0123456789abcdef0123456789abcdef";
    let heads = [
        format!("GET /{token}/s/a%20b+c HTTP/1.1\r\nHost: x\r\nRange: bytes=5-\r\n\r\nbody"),
        format!("HEAD /{token}/a/%C3%A9%FF?x=1 HTTP/1.0\nrange:bytes=-10\n\n"),
    ]
    .map(String::into_bytes);
    let ranges = ["bytes=0-", "bytes=10-19", "bytes=-10", "bytes=9223372036854775807-", "bytes=1-18446744073709551615"]
        .map(|s| s.as_bytes().to_vec());
    fuzz("cast", 10_000, |r| {
        let b = mutate(r, &frames);
        let mut read = wire::CastMessage::decode(&b).is_ok();
        let mut d = wire::Deframer::default();
        for part in b.chunks(1 + r.below(40)) {
            d.feed(part);
            while let Ok(Some(m)) = d.next() {
                read = true;
                assert!(m.frame().is_ok());
            }
        }
        if let relay::Request::Head(h) = relay::read_head(&mutate(r, &heads)) {
            relay::route(&h.path, token);
            relay::parse_range(&h.range.unwrap_or_default(), r.next());
        }
        let size = [0, 1, 100, u64::MAX, r.next()][r.below(5)];
        if let Some((a, b)) = relay::parse_range(&String::from_utf8_lossy(&mutate(r, &ranges)), size) {
            assert!(a <= b && b < size);
        }
        relay::route(&String::from_utf8_lossy(&mutate(r, &heads)), token);
        read
    });
}

#[test]
fn fuzz_around() {
    let txts: Vec<Vec<u8>> =
        ["c8414fcd8b41", "1", "Kitchen", "tv", "", "Google Home", "4101", "192.0.2.7", "fe80::1", "🎵♪"]
            .map(|s| s.as_bytes().to_vec())
            .into();
    let adverts: Vec<Vec<u8>> = vec![near::advert(200, "0011223344556677").unwrap()];
    fuzz("around", 10_000, |r| {
        let word = |r: &mut Rng| String::from_utf8_lossy(&mutate(r, &txts)).into_owned();
        let keys = ["id", "n", "k", "a", "g", "u", "h", "fn", "md", "ca", "rs", "ID"];
        let txt = (0..r.below(12)).map(|_| (keys[r.below(keys.len())].to_string(), word(r))).collect();
        let addresses = (0..r.below(3)).map(|_| std::net::IpAddr::from(r.bytes::<16>())).collect();
        let found = discovery::Found { txt, addresses, port: r.next() as u16 };
        let own = word(r);
        let peers: Vec<message::Peer> = [found.nearby(&own), found.device(&own, Some("061356fc06c5"), "c8414fcd8b41")]
            .into_iter()
            .flatten()
            .collect();
        let cast = found.cast().into_iter().collect();
        let read = !peers.is_empty();
        discovery::listed(peers, cast, &[own], |a, b| a.cmp(b));
        let tag = word(r);
        near::advert(r.next() as u8, &tag);
        near::filter(Some(&tag));
        near::read_advert(&mutate(r, &adverts));
        read
    });
}

#[test]
fn fuzz_volume() {
    fuzz("volume", 10_000, |r| {
        let (mut v, mut p) = (VolumeRules::new(r.below(2) == 0), StepPacer::default());
        for _ in 0..12 {
            let link = [Link::Arc, Link::Hdmi, Link::Other][r.below(3)];
            let o = Output { kind: odd_int(r) % 3, link };
            v.shown(o, odd_int(r), odd_int(r), odd_long(r));
            v.ask(o, odd_int(r), odd_int(r), odd_int(r), odd_int(r), odd_int(r));
            v.did_set(o, odd_int(r), odd_int(r), odd_int(r));
            p.press(r.below(2) == 0, odd_long(r));
            p.take(odd_int(r), odd_long(r));
            p.level(odd_int(r), odd_long(r));
        }
        true
    });
}
