//! The queue over the player: what a person does, heard. The list's own rules are tested in core.

use std::sync::Arc;
use std::time::{Duration, Instant};

use seidr_core::queue::Context;
use seidr_core::server::model::Song;
use seidr_core::server::{AccountId, Login};
use seidr_engine::accounts::Theirs;
use seidr_engine::queue::{Queue, Shown};
use seidr_engine::session::Who;
use seidr_engine::sound::News;

use crate::bench::*;

fn song(id: &str) -> Song {
    let secs = if id.contains("_0") { 3 } else { 1 };
    serde_json::from_str(&format!(r#"{{"id":"{id}","title":"{id}","duration":{secs}}}"#)).unwrap()
}

fn songs(ids: &[&str]) -> Vec<Song> {
    ids.iter().map(|id| song(id)).collect()
}

const S: [&str; 5] = ["file/s48_0.flac", "file/s48_1.flac", "file/s48_2.flac", "file/s48_3.flac", "file/s48_4.flac"];

fn album() -> Context {
    Context { name: "Album".into(), ..Context::default() }
}

/// The numbers of the songs, the current one in brackets.
fn says(s: &Shown) -> String {
    let short = |id: &str| id.chars().rfind(char::is_ascii_digit).unwrap_or('?');
    let one = |(i, e): (usize, &seidr_core::queue::Entry)| {
        let n = short(&e.song_id);
        if Some(i) == s.queue.at() { format!("[{n}]") } else { n.to_string() }
    };
    s.queue.entries().iter().enumerate().map(one).collect()
}

fn key(q: &Queue, id: &str) -> String {
    q.shown().queue.entries().iter().find(|e| e.song_id == id).unwrap().key.clone()
}

fn heard(d: &Desk) -> Vec<String> {
    let started =
        d.told().into_iter().filter_map(|n| if let News::Started { song, .. } = n { Some(song) } else { None });
    started.collect()
}

// PLY-036, 037, 042, 047.
#[test]
fn plays_from_a_song_with_whats_added_next() {
    let d = Desk::new();
    let q = d.engine.queue.clone();
    d.paper.hold();
    assert!(q.start(&songs(&S), Some(1), &album(), None));
    assert_eq!((says(&q.shown()).as_str(), q.shown().playing), ("0[1]234", true), "shown before anything's heard");
    assert_eq!(q.add(&songs(&[S[4]])), 1);
    d.end();
    assert_eq!(heard(&d), [S[1], S[4], S[2], S[3], S[4]]);
    d.until("shown", || says(&q.shown()) == "01423[4]" && !q.shown().playing);
    // At the end, Play is the last song again.
    q.play_pause();
    d.until("again", || heard(&d).len() == 6);
    // An earlier one plays, and those after it follow.
    q.play_at(&key(&q, S[2]));
    d.until("there", || heard(&d).len() == 9);
    assert_eq!(heard(&d)[6..], [S[2], S[3], S[4]]);
}

// Connect, shared queues and one queue on all devices each look at whether it's playing when they hear it's over.
#[test]
fn whoever_hears_its_over_sees_that_its_stopped() {
    let d = Desk::new();
    let q = d.engine.queue.clone();
    let (mut told, listens) = (q.news(), q.clone());
    let (tell, ends) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(n) = told.blocking_recv() {
            if n == News::Ended && tell.send(listens.shown().playing).is_err() {
                return;
            }
        }
    });
    d.paper.run();
    assert!(q.start(&songs(&S[1..2]), Some(0), &album(), None));
    for n in 0..30 {
        assert_eq!(ends.recv_timeout(Duration::from_secs(20)), Ok(false), "time {n}");
        q.play_pause();
    }
}

#[test]
fn added_to_nothing_its_shown_paused() {
    let d = Desk::new();
    let q = d.engine.queue.clone();
    d.paper.run();
    assert_eq!((q.add(&songs(&["ok/s48_1.flac", S[2]])), says(&q.shown()).as_str()), (2, "[1]2"));
    std::thread::sleep(Duration::from_millis(100));
    assert!(!q.shown().playing && d.asked().is_empty() && heard(&d).is_empty());
    q.play();
    d.until("the end", || d.has(&News::Ended));
    assert_eq!(heard(&d), ["ok/s48_1.flac", S[2]]);
}

// Song radio from the song that's on.
#[test]
fn what_begins_with_the_song_thats_playing_isnt_heard_to_start() {
    let d = Desk::new();
    let q = d.engine.queue.clone();
    q.start(&songs(&S), Some(0), &album(), Some(true));
    d.paper.run_to(0.5);
    let radio = Context { name: "Radio".into(), ..Context::default() };
    assert!(q.carry_on(&songs(&[S[0], S[3], S[1]]), &radio));
    assert_eq!((says(&q.shown()).as_str(), q.shown().queue.shuffle), ("[0]31", false));
    let t = d.end();
    assert_eq!(heard(&d), [S[0], S[3], S[1]], "each started once");
    let runs = crate::analyse::runs(&t.data[..3 * 48000 * 2], 48000, 16, &[1.0]);
    assert_eq!(runs.iter().filter(|r| r.len > 200).count(), 2, "{}", crate::analyse::text(&runs));
    // Another song's: that starts.
    assert!(q.carry_on(&songs(&[S[4], S[2]]), &radio));
    assert_eq!(says(&q.shown()), "[4]2");
}

// PLY-044 to 046, 048 to 051, 054, 055.
#[test]
fn every_edit_leaves_the_song_that_plays() {
    let d = Desk::new();
    let q = d.engine.queue.clone();
    q.start(&songs(&S), Some(0), &album(), Some(false));
    d.paper.run_to(0.5);
    q.add(&songs(&[S[4], S[4]]));
    q.shift(&key(&q, S[3]), Some(&key(&q, S[1])));
    assert!(q.remove(&key(&q, S[2])) && !q.remove(&key(&q, S[0])));
    q.clear_added();
    assert_eq!(says(&q.shown()), "[0]314");
    q.set_shuffle(true);
    q.reshuffle();
    q.set_shuffle(false);
    assert_eq!(says(&q.shown()), "[0]134", "back in the album's order");
    q.cycle_repeat();
    q.cycle_repeat();
    q.cycle_repeat();
    let t = d.end();
    assert_eq!(heard(&d), [S[0], S[1], S[3], S[4]]);
    // Not one sample of the first song was lost or repeated for all that.
    let runs = crate::analyse::runs(&t.data[..3 * 48000 * 2], 48000, 16, &[1.0]);
    assert_eq!(runs.iter().filter(|r| r.len > 200).count(), 2, "{}", crate::analyse::text(&runs));
}

#[test]
fn previous_restarts_then_goes_back() {
    let d = Desk::new();
    let q = d.engine.queue.clone();
    q.start(&songs(&["file/tone.flac", S[0], S[1]]), Some(0), &album(), None);
    d.paper.run_to(3.5);
    q.previous();
    d.paper.run_to(3.8);
    d.until("the start", || q.spot().is_some_and(|s| s.at < 0.5));
    assert_eq!(heard(&d).len(), 1, "the same play");
    q.next();
    q.next();
    d.paper.run_to(4.4);
    d.until("two on", || says(&q.shown()).ends_with("[1]"));
    q.previous();
    q.previous();
    assert!(q.shown().queue.at() == Some(0) && q.shown().playing);
    // Paused, it stays paused.
    q.next();
    d.paper.run_to(5.2);
    d.until("one on", || q.shown().queue.at() == Some(1));
    q.pause();
    d.quiet();
    q.previous();
    d.until("back", || q.shown().queue.at() == Some(0) && !q.shown().playing);
}

// PLY-039, 040, 043.
#[test]
fn what_cant_play_is_left_out() {
    let d = Desk::new();
    let q = d.engine.queue.clone();
    assert_eq!(q.add(&songs(&["no/x.flac"])), 0);
    assert!(!q.start(&songs(&["no/x.flac"]), Some(0), &album(), Some(true)) && !q.shown().queue.shuffle);
    let mut locked = song(S[0]);
    locked.locked = true;
    q.start(&[locked, song("no/x.flac"), song(S[1]), song(S[2])], Some(0), &album(), None);
    assert_eq!(says(&q.shown()), "[1]2");
    d.down.store(true, std::sync::atomic::Ordering::SeqCst);
    d.until("offline", || {
        d.engine.status.failed();
        std::thread::sleep(Duration::from_millis(100));
        !d.engine.status.online()
    });
    q.start(&songs(&["ok/s48_0.flac", S[3], "ok/s48_1.flac", S[4]]), Some(2), &album(), None);
    assert_eq!(says(&q.shown()), "[3]4");
    q.start(&songs(&[S[1], "ok/s48_0.flac", S[2]]), Some(2), &album(), None);
    assert_eq!(says(&q.shown()), "1[2]");
    assert!(!q.start(&songs(&["ok/s48_0.flac"]), Some(0), &album(), None));
    assert_eq!(says(&q.shown()), "1[2]", "what was playing plays on");
}

// PLY-061 to 063.
#[test]
fn a_blocked_song_goes_and_comes_back() {
    let d = Desk::new();
    let q = d.engine.queue.clone();
    q.start(&songs(&S), Some(1), &album(), None);
    d.paper.run_to(0.3);
    let bad =
        |ids: &'static [&'static str]| -> Option<seidr_engine::queue::Blocked> { Some(Arc::new(|s| ids.contains(&s))) };
    q.set_blocked(bad(&[S[0], S[3]]));
    assert_eq!(says(&q.shown()), "[1]24");
    q.set_blocked(None);
    assert_eq!(says(&q.shown()), "0[1]234");
    // The one that's playing: on to the next, still playing.
    q.set_blocked(bad(&[S[1]]));
    assert!(says(&q.shown()) == "0[2]34" && q.shown().playing);
    q.set_blocked(None);
    assert_eq!(says(&q.shown()), "01[2]34");
    // All of it: silence, and it's all back when it can be, paused.
    q.set_blocked(Some(Arc::new(|_| true)));
    assert!(q.shown().queue.is_empty() && !q.shown().playing);
    q.set_blocked(None);
    assert_eq!((says(&q.shown()).as_str(), q.shown().playing), ("[0]1234", false));
    // Nothing that's blocked gets in.
    q.set_blocked(bad(&[S[1]]));
    q.start(&songs(&S[..3]), Some(1), &album(), None);
    assert_eq!(says(&q.shown()), "0[2]");
}

#[test]
fn five_thousand_songs_are_hidden_in_a_moment() {
    let d = Desk::new();
    let q = d.engine.queue.clone();
    let mut many: Vec<Song> = (0..5000).map(|i| song(&format!("ok/x{i}"))).collect();
    many[2000] = song(S[0]);
    q.start(&many, Some(2000), &album(), None);
    let whole = says(&q.shown());
    // The quickest of a few: a computer that's busy with something else says nothing about this.
    let took = (0..5).map(|_| {
        let t = Instant::now();
        q.set_blocked(Some(Arc::new(|s| s.ends_with('7'))));
        let n = q.shown().queue.entries().len();
        q.set_blocked(None);
        let took = t.elapsed();
        assert_eq!((n, says(&q.shown()) == whole), (4500, true));
        took
    });
    let quickest = took.min().expect("some");
    assert!(quickest < Duration::from_millis(1000), "{quickest:?}");
}

// PLY-057 to 060, 052.
#[test]
fn it_comes_back_as_it_was_and_asks_for_nothing() {
    let d = Desk::new();
    let q = d.engine.queue.clone();
    q.start(&songs(&["ok/s48_0.flac", "ok/s48_1.flac", S[2]]), Some(1), &album(), Some(true));
    q.cycle_repeat();
    d.paper.run_to(0.2);
    q.next();
    d.paper.run_to(0.45);
    d.until("moved", || q.shown().queue.at() == Some(1));
    q.pause();
    d.quiet();
    q.seek(0.15);
    d.until("it's there", || q.spot().is_some_and(|s| s.at == 0.15));
    let was = q.shown().queue.saved();
    let asked = d.asked().len();
    // Quit, and open it again.
    let paper = seidr_engine::sound::testing::Paper::default();
    let home = d.close();
    let b = Bench::at(Some(paper.pen()), files(), 1, home);
    let q = b.engine.queue.clone();
    assert!(q.shown().queue.is_empty());
    q.arrive(&b.who);
    let s = q.shown();
    assert!(s.queue.saved() == was && !s.playing && s.queue.shuffle, "{}", says(&s));
    b.until("the place", || q.spot().is_some_and(|s| (s.at - 0.15).abs() < 1e-6));
    std::thread::sleep(Duration::from_millis(200));
    assert!(b.asked().is_empty() && asked > 0, "nothing's asked for until it's played");
    // Closed again without a note played, it still knows where.
    let place = b.home.path().join(format!("data/queues/{}.place", b.who.id().unwrap().key()));
    assert!(std::fs::read_to_string(place).unwrap().contains("0.15"));
    // Moved before it's ever been played, it starts there.
    q.seek(0.6);
    q.play();
    paper.run();
    b.until("played", || q.spot().is_some_and(|s| s.at > 0.62 && s.played < s.at - 0.5));
}

#[test]
fn a_queue_each() {
    let d = Desk::new();
    let q = d.engine.queue.clone();
    let work = tokio::runtime::Runtime::new().unwrap();
    let who = |name| Who::account(AccountId::new("main", name), Login::new("http://127.0.0.1:1", name, "seidr"));
    let (alice, bob) = (d.who.clone(), who("bob"));
    q.start(&songs(&S), Some(2), &album(), Some(true));
    d.paper.run_to(0.5);
    let hers = says(&q.shown());
    let switch = |from: &Who, to: &Who| {
        work.block_on(q.leave(from));
        assert!(q.shown().queue.is_empty() && !q.shown().playing);
        d.engine.sit(to.clone());
        q.arrive(to);
    };
    switch(&alice, &bob);
    assert!(q.shown().queue.is_empty() && !q.shown().queue.shuffle, "his own, and it was never shuffled");
    q.start(&songs(&S[3..]), Some(0), &album(), None);
    switch(&bob, &alice);
    // The player may be waiting to write some of his, and hears nothing meanwhile.
    d.paper.run();
    assert!(says(&q.shown()) == hers && !q.shown().playing && q.shown().queue.shuffle);
    d.until("its place", || q.spot().is_some_and(|s| s.at > 0.3));
    switch(&alice, &bob);
    assert_eq!(says(&q.shown()), "[3]4");
    // Signed out, nothing of his stays.
    work.block_on(q.leave(&bob));
    work.block_on(q.forget(bob.id().unwrap()));
    let left: Vec<_> =
        std::fs::read_dir(d.home.path().join("data/queues")).unwrap().map(|f| f.unwrap().file_name()).collect();
    assert!(
        left.len() == 2 && left.iter().all(|f| f.to_string_lossy().starts_with(&alice.id().unwrap().key())),
        "{left:?}"
    );
}

/// What's written while it plays is enough: killed, it's back within ten seconds of where it was.
#[test]
fn killed_while_playing_it_comes_back_close() {
    let d = Desk::paced(50);
    let q = d.engine.queue.clone();
    q.start(&songs(&["file/tone.flac", S[1]]), Some(0), &album(), None);
    let place = d.home.path().join(format!("data/queues/{}.place", d.who.id().unwrap().key()));
    let read = || -> f64 {
        let text = std::fs::read(&place).unwrap_or_default();
        serde_json::from_slice::<serde_json::Value>(&text).ok().and_then(|v| v["at"].as_f64()).unwrap_or(0.0)
    };
    d.paper.run_to(5.0);
    d.until("written", || read() > 4.5);
    d.paper.run_to(9.0);
    d.until("and again", || read() > 8.5);
}

// PLY-065.
#[test]
fn it_says_whose_file_is_playing() {
    let d = Desk::new();
    let q = d.engine.queue.clone();
    assert_eq!(q.current_song(), None);
    q.start(&songs(&S[..2]), Some(0), &album(), None);
    assert_eq!(q.current_song().as_deref(), Some(S[0]));
    d.end();
    d.until("moved on", || q.current_song().as_deref() == Some(S[1]));
}
