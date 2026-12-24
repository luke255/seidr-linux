//! `ShareRulesTest` and `OwnRulesTest`, ported (by the same names), and `vectors/sharing/share.json`, `own.json`,
//! `vectors/notes/shared-queue.json`, `own-queue.json` and `vectors/connect/bluetooth.json`.

use std::collections::HashSet;

use super::near;
use super::notes::*;
use super::own::{self, Mine, Verdict, Where};
use super::rules::{self, KidAnswer};
use crate::connect::message::*;
use crate::connect::proof::*;
use crate::connect::text::{hex, same_user};
use crate::listening::{GRACE_MS, PAUSED_MS};
use crate::server::model::Playlist;

const KIDS: [&str; 2] = ["jake", "holly"];

fn e(id: &str) -> QueueEntry {
    QueueEntry::new(format!("{id}|1"), id, id)
}

fn by(id: &str, who: &str) -> QueueEntry {
    QueueEntry { user: true, by: Some(who.into()), ..e(id) }
}

fn queue() -> Vec<QueueEntry> {
    ["a", "b", "c", "d"].map(e).into()
}

fn ids(q: &[QueueEntry]) -> String {
    q.iter().map(|e| e.song_id.as_str()).collect()
}

fn list(id: &str, name: &str, owner: &str, comment: String) -> Playlist {
    Playlist {
        id: id.into(),
        name: name.into(),
        owner: Some(owner.into()),
        comment: Some(comment),
        ..Playlist::default()
    }
}

// ShareRulesTest

#[test]
fn reads_back_what_it_writes() {
    let op = |n, o| NumberedOp { n, o };
    let note = ShareNote::ask(Ask {
        session: "s".into(),
        device: "dev".into(),
        to_user: "Luke".into(),
        to_device: "fold".into(),
        kid_of: Some("Luke".into()),
        ops: vec![
            op(1, ShareOp::Add { after: Some("a|1".into()), entries: vec![by("x", "jake")] }),
            op(2, ShareOp::Play { play: false }),
            op(3, ShareOp::Go { key: None, position_ms: 5 }),
        ],
        ..Ask::default()
    });
    assert_eq!(ShareNote::from_comment(&note.to_comment().unwrap()), Some(note));
    let room = ShareNote::room(Room {
        device: "fold".into(),
        members: vec![Member { ack: 3, ..Member::new("s", "jake", "dev") }],
        state: SharedState { entries: queue(), index: 2, play: true, ..SharedState::default() },
        ..Room::default()
    });
    assert_eq!(ShareNote::from_comment(&room.to_comment().unwrap()), Some(room));
}

#[test]
fn ignores_what_it_cannot_follow() {
    let later = ShareNote { v: 2, ask: None, room: None }.to_comment().unwrap();
    for comment in ["", "hello", "seidr1:nonsense", &later] {
        assert_eq!(ShareNote::from_comment(comment), None, "{comment}");
    }
}

#[test]
fn a_long_queue_fits_in_a_comment() {
    let long: Vec<_> = (0..8_000)
        .map(|i| QueueEntry {
            artist: format!("Some Artist {i}"),
            album: format!("An Album {i}"),
            album_id: Some(format!("al{i}")),
            artist_id: Some(format!("ar{i}")),
            cover_art: Some(format!("mf-song{i}_0")),
            duration: 200,
            ..QueueEntry::new(format!("song{i}|abc{i}"), format!("song{i}"), format!("A fairly long song title {i}"))
        })
        .collect();
    let (w, i) = rules::window(&long, 4_000, rules::BEFORE, rules::AFTER);
    assert_eq!(w[i].song_id, "song4000");
    assert_eq!(w.len(), rules::BEFORE + 1 + rules::AFTER);
    let state = SharedState { entries: w.to_vec(), index: i.try_into().unwrap(), ..SharedState::default() };
    let note = ShareNote::room(Room { device: "d".into(), state, ..Room::default() });
    assert!(note.to_comment().unwrap().len() < 16_000);
    let q = queue();
    assert_eq!(rules::window(&q, 0, rules::BEFORE, rules::AFTER).1, 0);
    assert_eq!(rules::window(&q, 3, rules::BEFORE, rules::AFTER).0, q);
    assert!(rules::window(&[], 0, rules::BEFORE, rules::AFTER).0.is_empty());
}

#[test]
fn rooms_are_found_until_they_go_quiet() {
    let now = 10_000_000;
    let room = |owner: &str, beat, moved_to: Option<&str>, name| {
        let members = vec![
            Member::new("1", "jake", "a"),
            Member::new("2", "Jake", "b"),
            Member { ok: false, ..Member::new("3", "holly", "c") },
        ];
        let room = Room { device: "fold".into(), moved_to: moved_to.map(Into::into), beat, members, ..Room::default() };
        list(&format!("p-{owner}"), name, owner, ShareNote::room(room).to_comment().unwrap())
    };
    let lists = [
        room("luke", now, None, rules::NAME),
        room("sam", now - rules::QUIET_MS, None, rules::NAME),
        room("vikki", now, None, "Mine"),
    ];
    let rooms = rules::rooms(rules::posts(&lists), now);
    assert_eq!(rooms.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), ["luke"]);
    assert_eq!(rooms[0].1.people(), ["jake"]);
    // The music's gone to another device, which has a room of its own.
    assert!(rules::rooms(rules::posts(&[room("luke", now, Some("tv"), rules::NAME)]), now).is_empty());
}

#[test]
fn everyone_in_the_queue_gets_the_plays_once() {
    let p = |id: &str, started| Played { key: format!("{id}|1"), started, counted: started + 100 };
    let m = |session, user, device, since| Member { since, ..Member::new(session, user, device) };
    let room = Room {
        device: "tv".into(),
        members: vec![
            m("1", "vikki", "a", 1_000),
            m("2", "jake", "b", 2_050),
            m("3", "Vikki", "c", 1_000),
            Member { ok: false, ..m("4", "holly", "d", 0) },
        ],
        played: vec![p("a", 500), p("b", 1_000), p("c", 2_000), p("b", 3_000)],
        ..Room::default()
    };
    let owed = |session, logged: &[String]| -> String {
        let logged: HashSet<_> = logged.iter().cloned().collect();
        rules::owed(&room, session, &logged).iter().map(|p| &p.key[..1]).collect()
    };
    // Nothing from before they joined.
    assert_eq!(owed("1", &[]), "bcb");
    // Partway through a song counts, if it counted after.
    assert_eq!(owed("2", &[]), "cb");
    // Her other device, someone turned away, and a stranger.
    assert_eq!(owed("3", &[]) + &owed("4", &[]) + &owed("5", &[]), "");
    // The same song again is another play; one that's logged isn't.
    assert_eq!(owed("1", &[p("b", 1_000).id()]), "cb");
}

#[test]
fn places_become_keys() {
    let q = queue();
    let ask = |op, current| rules::by_key(&op, &q, current, rules::MAX_SET);
    let key = |k: &str| Some(format!("{k}|1"));
    let keys = |ks: &[&str]| ks.iter().map(|k| format!("{k}|1")).collect::<Vec<_>>();
    let add = |index| RemoteOp::Add { index, entries: vec![e("x")] };
    let seek = |index, position_ms, command| RemoteOp::Seek { index, position_ms, command };
    assert_eq!(ask(add(2), 0), Some(ShareOp::Add { after: key("b"), entries: vec![e("x")] }));
    assert_eq!(ask(add(99), 0), Some(ShareOp::Add { after: key("d"), entries: vec![e("x")] }));
    assert_eq!(ask(RemoteOp::Remove { from: 1, to: 3 }, 0), Some(ShareOp::Remove { keys: keys(&["b", "c"]) }));
    // As Player.moveMediaItems: the new index is among what's left.
    let moved = |keys, after| Some(ShareOp::Move { keys, after });
    assert_eq!(ask(RemoteOp::Move { from: 1, to: 2, new_index: 3 }, 0), moved(keys(&["b"]), key("d")));
    assert_eq!(ask(RemoteOp::Move { from: 3, to: 4, new_index: 1 }, 0), moved(keys(&["d"]), key("a")));
    // 10 and 5: to an item, and within this one.
    assert_eq!(ask(seek(2, 0, 10), 0), Some(ShareOp::Go { key: key("c"), position_ms: 0 }));
    assert_eq!(ask(seek(0, 900, 5), 0), Some(ShareOp::Go { key: None, position_ms: 900 }));
    let skip = |next, from| Some(ShareOp::Skip { next, from: key(from) });
    assert_eq!(ask(seek(1, 0, SEEK_NEXT), 0), skip(true, "a"));
    assert_eq!(ask(seek(1, 0, SEEK_NEXT_ITEM), 0), skip(true, "a"));
    assert_eq!(ask(seek(0, 0, SEEK_PREVIOUS), 1), skip(false, "b"));
    assert_eq!(ask(seek(0, 0, SEEK_PREVIOUS_ITEM), 1), skip(false, "b"));
    assert_eq!(ask(RemoteOp::Release { to: None }, 0), None);
}

#[test]
fn a_new_queue_starts_from_the_song_chosen() {
    let set =
        RemoteOp::SetQueue { entries: queue(), index: 2, position_ms: 0, play: None, shuffle: None, repeat: None };
    match rules::by_key(&set, &[], 0, rules::MAX_SET) {
        Some(ShareOp::Set { entries, .. }) => assert_eq!(ids(&entries), "cd"),
        op => panic!("{op:?}"),
    }
}

#[test]
fn adds_go_where_they_were_meant() {
    let q = queue();
    assert_eq!(rules::place_after(&q, 0, Some("b|1")), 2);
    assert_eq!(rules::place_after(&q, 0, Some("d|1")), 4);
    // Already played by the time it arrives, or taken out by someone else: next, then.
    assert_eq!(rules::place_after(&q, 2, Some("a|1")), 3);
    assert_eq!(rules::place_after(&q, 0, Some("gone|1")), 1);
    assert_eq!(rules::place_after(&[], 0, None), 0);
}

/// Adds each kid's songs in turn and says the order they'd play in.
fn play(adds: &[(&str, &str)]) -> String {
    let mut q = vec![e("-"), e("z")];
    for (who, song) in adds {
        q.insert(rules::kid_place(&q, 0, who, &KIDS), by(song, who));
    }
    let all = ids(&q);
    all.strip_prefix('-').unwrap().strip_suffix('z').unwrap().into()
}

#[test]
fn kids_take_turns() {
    let (a, b) = ("jake", "holly");
    assert_eq!(play(&[("Jake", "1"), (a, "2"), (a, "3"), (b, "a"), (b, "b"), (b, "c")]), "1a2b3c");
    assert_eq!(play(&[(a, "1"), (a, "2"), (a, "3"), (b, "a")]), "1a23");
    assert_eq!(play(&[(a, "1"), (b, "a"), (a, "2"), (b, "b")]), "1a2b");
}

#[test]
fn a_grown_ups_song_keeps_its_place() {
    let q = [e("-"), QueueEntry { user: true, ..e("L") }, by("1", "jake"), by("2", "jake"), e("z")];
    assert_eq!(rules::kid_place(&q, 0, "holly", &KIDS), 3);
    // A grown-up guest's songs don't count as turns.
    assert_eq!(rules::kid_place(&[e("-"), by("v", "vikki"), e("z")], 0, "jake", &KIDS), 2);
}

#[test]
fn kids_have_limits() {
    let q = [by("now", "jake"), by("1", "jake"), by("2", "jake"), e("z")];
    assert_eq!(rules::kid_may_add(&q, 0, "Jake", "3"), KidAnswer::Ok);
    assert_eq!(rules::kid_may_add(&q, 0, "holly", "2"), KidAnswer::AlreadyThere);
    // What's playing isn't waiting, and the playlist coming up doesn't count either.
    assert_eq!(rules::kid_may_add(&q, 0, "holly", "z"), KidAnswer::Ok);
    let full = [e("now"), by("1", "jake"), by("2", "jake"), by("3", "jake"), e("z")];
    assert_eq!(rules::kid_may_add(&full, 0, "jake", "4"), KidAnswer::TooMany);
    assert_eq!(rules::kid_may_add(&full, 0, "holly", "4"), KidAnswer::Ok);
}

#[test]
fn an_advert_says_where_to_connect_and_nothing_else() {
    let tag = near::tag([7; 8]);
    let mut a = near::advert(0xf3, &tag).unwrap();
    // 31 bytes in all: 3 of flags, 18 for the service's id.
    assert!(a.len() <= 10);
    assert_eq!(near::read_advert(&a), Some((0xf3, tag)));
    assert_eq!(near::read_advert(&a[..5]), None);
    a[0] = 9;
    assert_eq!(near::read_advert(&a), None);
}

#[test]
fn looks_for_any_host_or_just_one() {
    let matches = |tag: Option<&str>, data: &[u8]| {
        let (want, mask) = near::filter(tag).unwrap();
        want.iter().zip(&mask).zip(data).all(|((w, m), d)| w & m == d & m)
    };
    let tag = near::tag([1; 8]);
    let a = near::advert(200, &tag).unwrap();
    assert!(matches(None, &a) && matches(Some(&tag), &a));
    assert!(!matches(Some(&near::tag([2; 8])), &a));
}

#[test]
fn only_the_same_server_is_recognised() {
    let salt: Vec<u8> = (0..32).collect();
    let p = |id: String, public| Playlist { id, name: "Mix".into(), public, ..Playlist::default() };
    let lists = |server: &str, n| (0..n).map(|i| p(format!("{server}-{i}"), true)).collect::<Vec<_>>();
    let hosts = lists("home", 500);
    // A kid isn't told of private playlists, and lists them in any order.
    let mut kids = hosts.clone();
    kids.rotate_left(123);
    kids.push(p("theirs".into(), false));
    let mut admins = hosts.clone();
    admins.push(p("secret".into(), false));
    let meet = |a: &[Playlist], b: &[Playlist], salt_b: &[u8]| {
        near::same_server(&near::places(a, &salt), &near::places(b, salt_b))
    };
    assert!(meet(&admins, &kids, &salt));
    assert!(!meet(&hosts, &lists("elsewhere", 500), &salt));
    assert!(!meet(&hosts, &hosts, &[0; 32]));
    assert!(!meet(&[], &[], &salt));
    // What gives a private playlist away, or is gone in a minute, isn't used.
    let shared = Playlist { name: rules::NAME.into(), ..p("b".into(), true) };
    assert!(near::places(&[p("a".into(), false), shared], &salt).is_empty());
    assert!(near::places(&hosts, &salt).len() <= 80);
}

// OwnRulesTest

const NOW: i64 = 1_000_000_000;

fn hold(chosen: i64, play: bool) -> Hold {
    let state = SharedState {
        entries: vec![e("a")],
        play,
        playback: READY,
        position_ms: 10_000,
        at: NOW - 5_000,
        duration_ms: 12_000,
        ..SharedState::default()
    };
    Hold { chosen, state, until: NOW + 60_000, through: None, members: vec![], acks: Default::default() }
}

fn note(device: &str, hold: Option<Hold>) -> OwnNote {
    OwnNote { device: device.into(), name: device.into(), kind: PHONE.into(), rev: 1, hold, ask: None, v: 1 }
}

fn decide<'n>(chosen: i64, playing: bool, at: Where, notes: &'n [OwnNote]) -> Verdict<'n> {
    own::decide(&Mine { device: "me", chosen, playing, at }, notes, NOW)
}

#[test]
fn alone_it_leads() {
    assert_eq!(decide(0, false, Where::Screen, &[]), Verdict::Lead);
    // Its own note, and devices that only look on, are nobody to follow.
    let ask = OwnAsk { to: "me".into(), session: "s".into(), ..OwnAsk::default() };
    let notes = [note("me", Some(hold(9, true))), OwnNote { ask: Some(ask), ..note("tv", None) }];
    assert_eq!(decide(5, false, Where::Screen, &notes), Verdict::Lead);
}

#[test]
fn opening_another_device_shows_whats_playing() {
    let tv = [note("tv", Some(hold(5, true)))];
    assert_eq!(decide(9, false, Where::Screen, &tv), Verdict::Follow(&tv[0]));
    assert_eq!(decide(9, false, Where::Away, &tv), Verdict::Quiet);
    assert_eq!(decide(9, false, Where::Car, &tv), Verdict::Copy(&tv[0]));
}

#[test]
fn of_two_playing_the_later_wins() {
    let tv = [note("tv", Some(hold(5, true)))];
    assert_eq!(decide(6, true, Where::Away, &tv), Verdict::Lead);
    assert_eq!(decide(4, true, Where::Away, &tv), Verdict::Quiet);
    assert_eq!(decide(4, true, Where::Screen, &tv), Verdict::Follow(&tv[0]));
}

#[test]
fn playing_beats_paused_whatever_the_times() {
    let both = [note("tv", Some(hold(9, false))), note("fold", Some(hold(2, true)))];
    assert_eq!(decide(1, true, Where::Screen, &both[..1]), Verdict::Lead);
    assert_eq!(decide(1, false, Where::Screen, &both), Verdict::Follow(&both[1]));
}

#[test]
fn paused_long_ago_its_only_where_they_left_off() {
    let lately = [note("tv", Some(hold(9, false)))];
    assert_eq!(decide(1, false, Where::Screen, &lately), Verdict::Follow(&lately[0]));
    let old = [note("tv", Some(Hold { until: NOW - 1, ..hold(9, false) }))];
    assert_eq!(decide(1, false, Where::Screen, &old), Verdict::Copy(&old[0]));
    // Copied already: it's here as much as there.
    assert_eq!(decide(9, false, Where::Screen, &old), Verdict::Lead);
    // Said to be playing, but the song ended long ago and it's said nothing since.
    let lost = [note("tv", Some(Hold { until: NOW - 1, ..hold(9, true) }))];
    assert_eq!(decide(1, false, Where::Screen, &lost), Verdict::Copy(&lost[0]));
    assert_eq!(decide(1, true, Where::Screen, &lost), Verdict::Lead);
}

#[test]
fn every_device_comes_to_the_same_answer() {
    for n in 0..16 {
        let (a, b) = (if n & 1 == 0 { 3 } else { 5 }, if n & 2 == 0 { 3 } else { 5 });
        let (pa, pb) = (n & 4 == 0, n & 8 == 0);
        let (na, nb) = ([note("a", Some(hold(a, pa)))], [note("b", Some(hold(b, pb)))]);
        let here = own::decide(&Mine { device: "a", chosen: a, playing: pa, at: Where::Screen }, &nb, NOW);
        let there = own::decide(&Mine { device: "b", chosen: b, playing: pb, at: Where::Screen }, &na, NOW);
        // Paused and equal, one's a copy of the other, which says nothing of it.
        if a == b && !pa && !pb {
            continue;
        }
        assert_eq!([here, there].iter().filter(|v| **v == Verdict::Lead).count(), 1, "{a} {pa}, {b} {pb}");
    }
}

#[test]
fn its_place_moves_on_only_while_playing() {
    assert_eq!(hold(1, true).position_at(NOW), 12_000); // no further than the end
    assert_eq!(hold(1, true).position_at(NOW - 4_000), 11_000);
    assert_eq!(hold(1, false).position_at(NOW), 10_000);
    assert_eq!(own::until(true, 0, NOW, 10_000, 30_000), NOW + 20_000 + GRACE_MS);
    assert!(own::until(false, NOW - PAUSED_MS, NOW, 0, 0) <= NOW);
}

#[test]
fn reads_back_what_it_writes_and_only_this_persons() {
    let n = OwnNote { rev: 7, ..note("tv", Some(hold(5, true))) };
    let comment = n.to_comment().unwrap();
    assert_eq!(OwnNote::from_comment(&comment).as_ref(), Some(&n));
    assert_eq!(OwnNote::from_comment(&ShareNote { v: 1, ask: None, room: None }.to_comment().unwrap()), None);
    // Someone sharing their queue, and older versions, take no notice of it.
    assert_eq!(ShareNote::from_comment(&comment), None);
    let lists = [
        list("1", rules::NAME, "Luke", comment.clone()),
        list("2", rules::NAME, "jake", comment.clone()),
        list("3", "Mine", "luke", comment),
    ];
    assert_eq!(own::notes(&lists, "luke"), [("1".to_string(), n)]);
}

#[test]
fn a_long_queue_stays_reasonable() {
    let mut r = Rng(1);
    let mut id = || -> String {
        let all = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        (0..22).map(|_| char::from(all[r.below(62)])).collect()
    };
    let long: Vec<_> = (0..8_000)
        .map(|i| {
            let song = id();
            QueueEntry {
                artist: format!("Some Artist {i}"),
                album: format!("An Album {i}"),
                album_id: Some(id()),
                artist_id: Some(id()),
                cover_art: Some(format!("mf-{song}_0")),
                duration: 200,
                ..QueueEntry::new(format!("{song}|abc{i}"), song, format!("A fairly long song title {i}"))
            }
        })
        .collect();
    let (w, i) = rules::window(&long, 4_000, own::BEFORE, own::AFTER);
    assert_eq!(w[i], long[4_000]);
    let state = SharedState { entries: w.to_vec(), index: i.try_into().unwrap(), ..SharedState::default() };
    let n = note("d", Some(Hold { state, ..hold(1, false) }));
    assert!(n.to_comment().unwrap().len() < 70_000);
}

#[test]
fn people_go_with_the_music() {
    let m = Member::new("s", "holly", "moto");
    let there = Hold { members: vec![Member { ack: 4, ..m.clone() }], ..hold(1, true) };
    assert!(own::took(std::slice::from_ref(&m), &there));
    assert!(!own::took(&[m], &hold(1, true)));
    assert!(!own::took(&[], &hold(1, true)));
}

// The vectors

/// `a|1 b|2*@kit`: keys, `*` for one queued by hand, `@` for who by.
fn written_queue(v: &Json) -> Vec<QueueEntry> {
    text(v)
        .split_whitespace()
        .map(|w| {
            let (w, by) = w.split_once('@').map_or((w, None), |(w, by)| (w, Some(by.to_string())));
            let key = w.trim_end_matches('*');
            let id = key.split('|').next().unwrap();
            QueueEntry { user: w.ends_with('*'), by, ..QueueEntry::new(key, id, format!("Song {key}")) }
        })
        .collect()
}

fn keys(q: &[QueueEntry]) -> String {
    q.iter().map(|e| e.key.as_str()).collect::<Vec<_>>().join(" ")
}

fn playlists(v: &Json) -> Vec<Playlist> {
    serde_json::from_value(v.clone()).unwrap()
}

#[test]
fn vectors_share() {
    let v = Vectors::of("sharing/share.json");
    let want = json!({
        "before": rules::BEFORE, "after": rules::AFTER, "maxSet": rules::MAX_SET, "kidWaiting": rules::KID_WAITING,
        "quietMs": rules::QUIET_MS, "memberQuietMs": rules::MEMBER_QUIET_MS, "plays": rules::PLAYS,
        "noSignal": NO_SIGNAL, "noApproval": NO_APPROVAL,
    });
    assert_eq!(v.shared("consts"), &want);
    let owed_room: Room = read(v.shared("owedRoom"));
    let mut turns = written_queue(&json!("a|0 z|9"));
    for c in v.cases() {
        let (i, out, what) = (&c["in"], &c["out"], format!("{}: {}", c["fn"], c["name"]));
        match text(&c["fn"]) {
            "window" => {
                let q = written_queue(&i["queue"]);
                // Nothing's current (-1) is the first here, as it comes out there.
                let index = usize::try_from(long(&i["index"])).unwrap_or(0);
                let (w, at) = rules::window(&q, index, place(&i["before"]), place(&i["after"]));
                assert_eq!(json!({"queue": keys(w), "index": at}), *out, "{i}");
            }
            "byKey" => {
                let (op, q) = (read::<RemoteOp>(&i["op"]), written_queue(&i["queue"]));
                let got = rules::by_key(&op, &q, int(&i["current"]), place(&i["most"]));
                let want = (!out.is_null()).then(|| read::<ShareOp>(out));
                assert_eq!(got, want, "{what}");
            }
            "placeAfter" => {
                let q = written_queue(&i["queue"]);
                assert_eq!(json!(rules::place_after(&q, place(&i["current"]), i["after"].as_str())), *out, "{what}");
            }
            "kidMayAdd" => {
                let q = written_queue(&i["queue"]);
                let got = match rules::kid_may_add(&q, place(&i["current"]), text(&i["user"]), text(&i["songId"])) {
                    KidAnswer::Ok => "OK",
                    KidAnswer::TooMany => "TOO_MANY",
                    KidAnswer::AlreadyThere => "ALREADY_THERE",
                };
                assert_eq!(got, out, "{what}");
            }
            "kidPlace" if c.get("at").is_some() => {
                let who = text(&c["name"]).split(": ").nth(1).unwrap();
                let n = turns.len() - 2;
                let at = rules::kid_place(&turns, 0, who, &["kit", "alex"]);
                assert_eq!(json!(at), c["at"], "{what}");
                let key = format!("{who}|{n}");
                turns.insert(at, QueueEntry { user: true, by: Some(who.into()), ..QueueEntry::new(key, who, "") });
                assert_eq!(keys(&turns), c["then"], "{what}");
            }
            "kidPlace" => {
                let q = written_queue(&i["queue"]);
                let got = rules::kid_place(&q, place(&i["current"]), text(&i["user"]), &texts(&i["kids"]));
                assert_eq!(json!(got), *out, "{what}");
            }
            "owed" => {
                let logged = texts(&i["logged"]).into_iter().map(String::from).collect();
                let got: Vec<_> =
                    rules::owed(&owed_room, text(&i["session"]), &logged).iter().map(|p| p.id()).collect();
                assert_eq!(json!(got), *out, "{what}");
            }
            "people" => assert_eq!(json!(owed_room.people()), *out),
            "rooms" => {
                let posts = rules::posts(&playlists(i));
                let ids: Vec<_> = posts.iter().map(|p| json!({"id": p.id, "owner": p.owner})).collect();
                assert_eq!(json!(ids), c["posts"]);
                let rooms: Vec<_> = rules::rooms(posts, long(&c["now"])).into_iter().map(|r| r.0).collect();
                assert_eq!(json!(rooms), c["rooms"]);
            }
            "same" => {
                let pair = i.as_array().unwrap();
                let got = match (pair[0].as_str(), pair[1].as_str()) {
                    (Some(a), Some(b)) => same_user(a, b),
                    _ => false,
                };
                assert_eq!(json!(got), *out, "{i}");
            }
            f => panic!("{f}?"),
        }
    }
}

#[test]
fn vectors_own() {
    let v = Vectors::of("sharing/own.json");
    let want =
        json!({"before": own::BEFORE, "after": own::AFTER, "maxSet": own::MAX_SET, "watchedMs": own::WATCHED_MS});
    assert_eq!(v.shared("consts"), &want);
    let now = long(v.shared("now"));
    let notes = v.shared("notes").clone();
    let named = |names: &Json| -> Vec<OwnNote> { texts(names).iter().map(|n| read(&notes[*n])).collect() };
    for c in v.cases() {
        let (i, out) = (&c["in"], &c["out"]);
        match text(&c["fn"]) {
            "decide" => {
                let me = &c["me"];
                let at = match text(&me["where"]) {
                    "SCREEN" => Where::Screen,
                    "CAR" => Where::Car,
                    "AWAY" => Where::Away,
                    w => panic!("{w}?"),
                };
                let mine =
                    Mine { device: text(&me["device"]), chosen: long(&me["chosen"]), playing: yes(&me["playing"]), at };
                let notes = named(&c["notes"]);
                let got = match own::decide(&mine, &notes, now) {
                    Verdict::Lead => "lead".into(),
                    Verdict::Quiet => "quiet".into(),
                    Verdict::Follow(n) => format!("follow {}", n.device),
                    Verdict::Copy(n) => format!("copy {}", n.device),
                };
                assert_eq!(got, *out, "{c}");
            }
            "best" => {
                let notes = named(&c["notes"]);
                assert_eq!(json!(own::best(&notes, now).map(|n| &n.device)), *out, "{c}");
            }
            "hold" => {
                let h = read::<OwnNote>(&notes[text(&c["note"])]).hold.unwrap();
                assert_eq!((h.live(now), h.playing(now)), (yes(&c["live"]), yes(&c["playing"])), "{c}");
                assert_eq!(h.position_at(now), long(&c["positionAt"]), "{c}");
            }
            "positionAt" => assert_eq!(read::<Hold>(i).position_at(now), long(out), "{c}"),
            "until" => {
                let n = |k: &str| long(&i[k]);
                let got = own::until(yes(&i["playing"]), n("pausedAt"), n("now"), n("positionMs"), n("durationMs"));
                assert_eq!(got, long(out), "{c}");
            }
            "took" => {
                let members = |v| texts(v).iter().map(|s| Member::new(*s, "u", "d")).collect::<Vec<_>>();
                let to = Hold { members: members(&i["to"]), ..hold(1, true) };
                assert_eq!(own::took(&members(&i["from"]), &to), yes(out), "{c}");
            }
            "notes" => {
                let lists = playlists(&i["lists"]);
                let got: Vec<_> = own::notes(&lists, text(&i["user"])).into_iter().map(|n| n.0).collect();
                assert_eq!(json!(got), *out, "{c}");
            }
            f => panic!("{f}?"),
        }
    }
}

/// Encoded notes, both ways; `T`'s own reading and writing passed in.
fn note_vectors<T>(file: &str, decode: impl Fn(&str) -> Option<T>, encode: impl Fn(&T) -> String)
where
    T: PartialEq + std::fmt::Debug + serde::Serialize + serde::de::DeserializeOwned,
{
    for c in Vectors::of(file).cases() {
        let name = &c["name"];
        match text(&c["fn"]) {
            "encode" => {
                let means: T = read(&c["means"]);
                assert_eq!(decode(text(&c["comment"])).as_ref(), Some(&means), "{name}");
                assert_eq!(decode(&encode(&means)).as_ref(), Some(&means), "{name}");
                let sent: Json = serde_json::from_str(text(&c["json"])).unwrap();
                let ours = written(&means);
                assert!(has(&ours, &sent) && has(&c["means"], &ours), "{name}: {ours}, not {sent}");
            }
            "decode" => {
                let got = c["comment"].as_str().and_then(&decode);
                assert_eq!(got, (!c["out"].is_null()).then(|| read::<T>(&c["out"])), "{name}");
                if let Some(one) = c.get("isOne") {
                    assert_eq!(c["comment"].as_str().is_some_and(OwnNote::is_one), yes(one), "{name}");
                }
            }
            f => panic!("{f}?"),
        }
    }
}

#[test]
fn vectors_shared_queue() {
    note_vectors("notes/shared-queue.json", ShareNote::from_comment, |n| n.to_comment().unwrap());
}

#[test]
fn vectors_own_queue() {
    note_vectors("notes/own-queue.json", OwnNote::from_comment, |n| n.to_comment().unwrap());
}

#[test]
fn vectors_bluetooth() {
    let v = Vectors::of("connect/bluetooth.json");
    assert_eq!(v.shared("service"), near::SERVICE);
    for c in v.cases() {
        let (i, out) = (&c["in"], &c["out"]);
        let got = match text(&c["fn"]) {
            "advert" => json!(near::advert(int(&i["psm"]).try_into().unwrap(), text(&i["tag"])).map(|a| hex(&a))),
            "readAdvert" => {
                let read = (!i.is_null()).then(|| bytes(i)).and_then(|b| near::read_advert(&b));
                read.map_or(Json::Null, |(psm, tag)| json!({"psm": psm, "tag": tag}))
            }
            "advertFilter" => {
                let (data, mask) = near::filter(i.as_str()).unwrap();
                json!({"data": hex(&data), "mask": hex(&mask)})
            }
            "places" => json!(near::places(&playlists(&i["lists"]), &bytes(&i["salt"]))),
            f => panic!("{f}?"),
        };
        assert_eq!(got, *out, "{c}");
    }
}

#[test]
fn a_key_in_a_note_reads_back() {
    let key = [5; 91];
    assert_eq!(key_bytes(&key_text(&key)).as_deref(), Some(&key[..]));
    assert_eq!(key_bytes("not a key!"), None);
}
