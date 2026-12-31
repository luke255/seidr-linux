//! The player with an output that has no clock: to the sample, faster than it would be heard, and the same however busy
//! the computer is. What needs a clock is still in `prototypes/audio`.

use std::sync::atomic::Ordering::SeqCst;
use std::time::{Duration, Instant};

use seidr_engine::sound::testing::Taken;
use seidr_engine::sound::{How, Item, Line, News, Player, Repeat, Why};

use crate::analyse::{self, Kind, Run};
use crate::bench::*;
use crate::signal::*;

const S: [&str; 5] = ["file/s48_0.flac", "file/s48_1.flac", "file/s48_2.flac", "file/s48_3.flac", "file/s48_4.flac"];

/// The first frame of each of `S`, and the end.
fn starts() -> [u64; 6] {
    let mut at = [0; 6];
    for i in 0..5 {
        at[i + 1] = at[i] + SHORT48[i];
    }
    at
}

fn read(t: &Taken, bits: u32, gains: &[f32]) -> Vec<Run> {
    analyse::runs(&t.data, t.opens.last().expect("something was heard").1, bits, gains)
}

/// The stretches that are exact, joined across changes of volume that lose nothing: from, to.
fn stretches(t: &Taken) -> Vec<(u64, u64)> {
    let mut out: Vec<(u64, u64)> = vec![];
    for r in read(t, 16, &[1.0]) {
        if let Kind::Source { from, .. } = r.kind
            && r.len > 200
        {
            out.push((from, from + r.len as u64));
        }
    }
    out
}

/// How much louder or quieter one frame is than the one before, at the most, where the volume can be told.
fn steepest(t: &Taken) -> f32 {
    let d = t.data.as_chunks::<2>().0;
    let quiet = |f: &[f32; 2]| f[0].abs().max(f[1].abs());
    let env: Vec<f32> = d.chunks(48).map(|c| c.iter().map(quiet).fold(0.0, f32::max)).collect();
    // The end of the last song isn't a step.
    let last = env.iter().rposition(|v| *v > 0.0).map_or(0, |l| l.saturating_sub(1));
    env[..last].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
}

/// The start rises, so its first frames can't be read: this many ms of them.
const RISE: u64 = 48 * 210;

#[track_caller]
fn from_the_start(t: &Taken, bits: u32, rate: u64, end: u64) {
    let runs = read(t, bits, &[1.0]);
    let sound: Vec<_> = runs.iter().filter(|r| r.len > 200 && matches!(r.kind, Kind::Source { .. })).collect();
    let gaps = runs.iter().filter(|r| r.kind == Kind::Silence && (r.at as u64) < end).map(|r| r.len).max();
    assert!(gaps.is_none_or(|g| g < 100), "{}", analyse::text(&runs));
    let [Run { kind: Kind::Source { from, .. }, len, at }] = sound[..] else { panic!("{}", analyse::text(&runs)) };
    assert_eq!((*from + *len as u64, *at as u64), (end, *from), "{}", analyse::text(&runs));
    assert!(*from <= RISE * rate / 48000, "{from}");
    assert_eq!(t.data.len() as u64 / 2 - end, t.data.len() as u64 / 2 - (*at + *len) as u64);
}

// PLY-003.
#[test]
fn songs_join_to_the_sample() {
    let d = Desk::new();
    d.play(&S);
    let t = d.end();
    from_the_start(&t, 16, 48000, starts()[5]);
    assert_eq!(d.started(), ["1", "2", "3", "4", "5"]);
    assert_eq!(t.opens, [(0, 48000)]);
}

#[test]
fn songs_join_at_24_bits_and_96_khz() {
    let d = Desk::new();
    d.play(&["file/s96_0.flac", "file/s96_1.flac", "file/s96_2.flac"]);
    let t = d.end();
    from_the_start(&t, 24, 96000, starts()[3] * 2);
    assert_eq!(t.opens, [(0, 96000)]);
}

#[test]
fn songs_of_every_kind_join_without_a_gap() {
    for (kind, rate) in [("mp3", 44100), ("opus", 48000), ("m4a", 44100), ("ogg", 44100)] {
        let d = Desk::new();
        d.play(&[0, 1, 2].map(|i| format!("file/q_{i}.{kind}")).each_ref().map(String::as_str));
        let t = d.end();
        let first = t.data.iter().position(|v| *v != 0.0).expect("sound") as i64 / 2;
        for (at, near) in [(1.0, "in the first"), (1.94, "before"), (2.07, "after"), (3.44, "before"), (3.57, "after")]
        {
            let frame = (at * f64::from(rate)).round() as usize;
            let (off, left) = analyse::shift(&t.data, rate, frame, 2000, frame as f64 / f64::from(rate), 1500);
            assert!(
                off == 0 && left < 0.05,
                "{kind}, {near} a join: {off} frames out, {left:.4} left over ({first}) {:?}",
                d.told()
            );
        }
        let whole = (5.5 * f64::from(rate)) as i64;
        let heard = t.data.iter().rposition(|v| v.abs() > 1e-4).expect("sound") as i64 / 2;
        assert!((heard - whole).abs() < 100, "{kind} ends at {heard} of {whole}");
    }
}

#[test]
fn repeat_one_and_repeat_all_join_too() {
    let d = Desk::new();
    d.load(Line { repeat: Repeat::One, ..d.line(&S[..2]) }, 0, 0.0, true);
    let s = starts();
    // Round twice, then on to the next, which is now the last.
    d.then(5.0, |p| p.line(Line { repeat: Repeat::Off, ..d.line(&S[..2]) }));
    let t = d.end();
    let r = stretches(&t);
    assert!(r.len() == 2 && r[0].1 == s[1] && r[1] == (0, s[2]), "{r:?}");
    assert_eq!(d.started(), ["1", "1", "2"]);

    let d = Desk::new();
    d.load(Line { repeat: Repeat::All, ..d.line(&S[..2]) }, 1, 0.0, true);
    d.then(2.0, |p| p.line(Line { repeat: Repeat::Off, ..d.line(&S[..2]) }));
    let t = d.end();
    let r = stretches(&t);
    assert_eq!((r[0].1, r[1]), (s[2], (0, s[2])), "{r:?}");
}

/// Whoever still holds its player.
#[test]
fn nothing_plays_on_once_the_engine_has_gone() {
    let d = Desk::new();
    let (paper, _sound) = (d.paper.clone(), d.sound.clone());
    d.load(Line { repeat: Repeat::All, ..d.line(&S[..2]) }, 0, 0.0, true);
    d.then(1.0, |_| ());
    drop(d);
    let t = Instant::now();
    while !paper.is_closed() {
        assert!(t.elapsed() < Duration::from_secs(10), "it plays on");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn an_edit_never_touches_the_song_thats_playing() {
    let d = Desk::new();
    let s = starts();
    d.play(&[S[0], S[1], S[2]]);
    // Half a second before the end, the next one's another.
    let item = |k: &str, s: &str| Item { key: k.into(), song: s.into(), ..Item::default() };
    d.then(s[1] as f64 / 48000.0 - 0.5, |p| p.line(d.of(vec![item("9", S[4]), item("1", S[0]), item("4", S[3])])));
    let t = d.end();
    let r = stretches(&t);
    assert_eq!((r.len(), r[0].1, r[1]), (2, s[1], (s[3], s[4])), "{r:?}");
    // Taken out itself, it plays on, and what's in its place follows.
    let d = Desk::new();
    d.play(&[S[0], S[1], S[2]]);
    d.then(1.0, |p| p.line(d.of(vec![item("2", S[1]), item("3", S[2])])));
    from_the_start(&d.end(), 16, 48000, s[3]);
    // Everything goes.
    let d = Desk::new();
    d.play(&[S[0], S[1]]);
    d.then(1.0, |p| p.line(d.of(vec![])));
    d.quiet();
    assert_eq!((d.sound.spot(), d.sound.now().borrow().key.clone()), (None, None));
}

// PLY-007 to 009.
#[test]
fn a_pause_and_a_play_fade_and_lose_nothing() {
    let d = Desk::new();
    let s = starts();
    d.play(&S[..2]);
    d.then(1.0, |p| p.pause(FADE));
    d.paper.run();
    d.until("paused", || !d.sound.now().borrow().playing);
    let t = d.quiet();
    let here = d.spot();
    assert!((here.at - 1.25).abs() < 0.02, "{here:?}");
    assert!(steepest(&t) < 0.2, "{}", steepest(&t));
    d.sound.play(FADE);
    let t = d.end();
    let r = stretches(&t);
    let (down, up) = (r[0].1, r[1].0);
    // Counting frames from the sound before to the sound after: a quarter second each way, and nothing missing.
    let sound: usize = t.data.as_chunks::<2>().0.iter().filter(|f| f[0] != 0.0 || f[1] != 0.0).count();
    assert!((up - down).abs_diff(24_000) < 700, "{r:?}");
    assert!((s[2] as usize).abs_diff(sound) < 200, "{sound} of {}", s[2]);
    assert_eq!(d.started(), ["1", "2"]);
}

#[test]
fn play_during_a_pauses_fade_comes_back_up() {
    let d = Desk::new();
    d.play(&S[..1]);
    d.then(1.0, |p| p.pause(FADE));
    d.then(1.1, |p| {
        assert!(!p.now().borrow().playing, "it shows at once");
        p.play(FADE);
    });
    let t = d.end();
    assert!(t.data[96_000..2 * 48000 * 2].chunks(960).all(|c| c.iter().any(|v| *v != 0.0)), "never silent");
    from_there(&t, 1.25, SHORT48[0]);
    // Pressed twice, nothing new happens.
    let d = Desk::new();
    d.play(&S[..1]);
    d.then(1.0, |p| p.pause(FADE));
    d.then(1.1, |p| p.pause(How::Now));
    d.quiet();
    assert!((d.spot().at - 1.25).abs() < 0.02, "{:?}", d.spot());
}

/// What was heard after `secs` is in its place, and runs to `end`.
#[track_caller]
fn from_there(t: &Taken, secs: f64, end: u64) {
    let runs = read(t, 16, &[1.0]);
    let last = runs.iter().rev().find(|r| r.len > 200 && r.kind != Kind::Silence).expect("sound");
    let Kind::Source { from, .. } = last.kind else { panic!("{}", analyse::text(&runs)) };
    assert_eq!((from + last.len as u64, from), (end, last.at as u64), "{}", analyse::text(&runs));
    assert!(from as f64 / 48000.0 < secs, "{}", analyse::text(&runs));
}

// PLY-010, 011, 013.
#[test]
fn a_skip_fades_out_then_in_and_shows_at_once() {
    let d = Desk::new();
    let s = starts();
    d.play(&S);
    d.then(1.0, |p| p.next());
    d.paper.run_to(1.05);
    d.until("shown", || d.sound.now().borrow().key.as_deref() == Some("2"));
    assert_eq!(d.spot().at, 0.0);
    let t = d.end();
    let r = stretches(&t);
    assert!(r[0].1.abs_diff(48_500) < 600, "{r:?}");
    assert!((9000..=9700).contains(&(r[1].0 - s[1])) && r[1].1 == s[5], "up in 200 ms: {r:?}");
    assert!(steepest(&t) < 0.2, "{}", steepest(&t));
}

#[test]
fn five_fast_nexts_are_five_songs_on() {
    let d = Desk::new();
    let mut songs = vec![S[0]; 5];
    songs.extend([S[3], S[4]]);
    d.play(&songs);
    d.then(1.0, |p| (0..5).for_each(|_| p.next()));
    d.end();
    assert_eq!(d.started(), ["1", "6", "7"]);
}

#[test]
fn new_music_over_a_playing_song_fades() {
    let d = Desk::new();
    let s = starts();
    d.play(&S[..1]);
    let other = d.of(vec![Item { key: "x".into(), song: S[3].into(), ..Item::default() }]);
    d.then(1.0, |p| p.load(other, 0, 0.0, true));
    let t = d.end();
    let r = stretches(&t);
    assert!(r.len() == 2 && r[0].1.abs_diff(48_500) < 600 && r[1].1 == s[4], "{r:?}");
    assert!(steepest(&t) < 0.2, "{}", steepest(&t));
    assert_eq!(d.started(), ["1", "x"]);
}

#[test]
fn next_while_paused_plays_and_previous_stays_paused() {
    let d = Desk::new();
    d.load(d.line(&S), 2, 1.0, false);
    d.paper.run();
    d.until("shown", || d.sound.spot().is_some_and(|s| s.key == "3" && s.at == 1.0));
    d.sound.jump("2", 0.0, None);
    d.until("back one", || d.spot().key == "2");
    std::thread::sleep(Duration::from_millis(50));
    assert!(!d.sound.now().borrow().playing && d.paper.taken().data.is_empty());
    d.sound.next();
    d.until("played", || d.started() == ["3", "4", "5"] && d.has(&News::Ended));
    // At the end, nothing to go to.
    d.sound.next();
    d.sound.pause(FADE);
    d.until("paused", || !d.sound.now().borrow().playing);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!((d.spot().key.as_str(), d.spot().at, d.sound.now().borrow().playing), ("5", 0.0, false));
    d.sound.play(FADE);
    d.until("the last song again", || d.started().len() == 4);
}

// PLY-012, 057.
#[test]
fn a_seek_lands_on_the_frame_and_doesnt_fade() {
    let d = Desk::new();
    let s = starts();
    d.play(&S[..2]);
    d.then(1.0, |p| p.seek(2.0));
    let t = d.end();
    let r = stretches(&t);
    let gap = r[1].0 - 96_000;
    assert!(gap < 300 && r[1].1 == s[2] && r[0].1.abs_diff(48_100) < 600, "{r:?}");
    assert!(d.has(&News::Seeked { key: "1".into(), at: 2.0 }));
    // Before it's ever been played.
    let d = Desk::new();
    d.load(d.line(&S[..2]), 0, 0.5, false);
    d.sound.seek(1.0);
    d.sound.play(FADE);
    let t = d.end();
    let r = stretches(&t);
    assert!(r.len() == 1 && (48_000..48_000 + 12_600).contains(&r[0].0) && r[0].1 == s[2], "{r:?}");
}

// PLY-015, 073, 074.
#[test]
fn a_long_fade_carries_on_into_the_next_song() {
    let d = Desk::new();
    let s = starts();
    let end = s[1] as f64 / 48000.0;
    d.play(&S[..2]);
    d.then(end - 0.5, |p| p.pause(How::Over(Duration::from_secs(1))));
    let t = d.quiet();
    let here = d.spot();
    assert!(here.key == "2" && (here.at - 0.5).abs() < 0.03, "{here:?}");
    assert!(steepest(&t) < 0.2, "{}", steepest(&t));
}

#[test]
fn pausing_at_the_end_lets_nothing_of_the_next_be_heard() {
    let d = Desk::new();
    let s = starts();
    d.play(&S[..3]);
    d.then(1.0, |p| p.pause_at_end(true));
    let t = d.quiet();
    from_the_start(&t, 16, 48000, s[1]);
    d.until("told", || d.has(&News::PausedAtEnd));
    assert_eq!(d.started(), ["1"]);
    d.sound.play(FADE);
    let t = d.end();
    assert_eq!((stretches(&t).last().expect("sound").1, d.started().len()), (s[3], 3));
}

// PLY-021, 022, 001.
#[test]
fn what_wont_play_is_skipped() {
    let d = Desk::new();
    let s = starts();
    d.play(&[S[1], "file/broken.flac", "404/x.flac", "json/x.flac", "no/x.flac", S[2]]);
    let t = d.end();
    let r = stretches(&t);
    assert_eq!((r[0].1, r.last().expect("sound").1), (s[2], s[3]), "{r:?}");
    let failed = d.told().into_iter().filter_map(|n| match n {
        News::Failed { key, why, .. } => Some((key, matches!(why, Why::Broken(_)), why == Why::NotApproved)),
        _ => None,
    });
    let failed: Vec<_> = failed.collect();
    let want = [("2", true, false), ("3", true, false), ("4", true, false), ("5", false, true)];
    assert_eq!(failed, want.map(|(k, b, n)| (k.to_owned(), b, n)));
    assert!(!d.asked().iter().any(|a| a.starts_with("no/")), "asked for nothing that isn't allowed");
}

#[test]
fn five_failures_in_a_row_are_enough() {
    let d = Desk::new();
    d.load(Line { repeat: Repeat::All, ..d.line(&["file/broken.flac"; 6]) }, 0, 0.0, true);
    d.until("given up", || d.has(&News::GaveUp) && !d.sound.now().borrow().playing);
    let failed = d.told().iter().filter(|n| matches!(n, News::Failed { .. })).count();
    assert_eq!(failed, 5);
    // One good song among them, and the count starts again.
    let d = Desk::new();
    let b = "file/broken.flac";
    d.play(&[b, b, b, b, S[1], b, b, b, b, S[2]]);
    d.end();
    assert_eq!(d.started(), ["5", "10"]);
}

#[test]
fn out_of_reach_it_goes_to_the_next_downloaded_song() {
    let d = Desk::new();
    d.down.store(true, SeqCst);
    // A ping that was already on its way may still say otherwise.
    d.until("offline", || {
        d.engine.status.failed();
        std::thread::sleep(Duration::from_millis(100));
        !d.engine.status.online()
    });
    let t = Instant::now();
    d.play(&["ok/s48_0.flac", "ok/s48_1.flac", "ok/s48_2.flac", S[1]]);
    d.end();
    assert!(d.started() == ["4"] && t.elapsed() < Duration::from_secs(5), "{:?}", d.told());
    assert!(d.has(&News::Failed { key: "1".into(), song: "ok/s48_0.flac".into(), why: Why::Offline }));
    assert!(d.asked().is_empty());
    d.play(&["ok/s48_0.flac", "ok/s48_1.flac"]);
    d.until("given up", || d.has(&News::GaveUp));
    assert_eq!(d.spot().key, "1", "where it was");
}

#[test]
fn with_nothing_in_reach_it_stops_at_the_start_of_the_song_that_wont_play() {
    let d = Desk::new();
    d.down.store(true, SeqCst);
    d.play(&[S[1], "ok/s48_1.flac", "ok/s48_2.flac"]);
    d.quiet();
    d.until("given up", || d.has(&News::GaveUp));
    let here = d.spot();
    assert_eq!((here.key.as_str(), here.at, here.played), ("2", 0.0, 0.0));
    // Within reach again, that's the one that plays.
    d.down.store(false, SeqCst);
    d.until("online", || {
        d.engine.status.answered();
        std::thread::sleep(Duration::from_millis(100));
        d.engine.status.online()
    });
    // No further than a moment of it, or it's long past that by the time it's looked at.
    d.paper.hold();
    d.sound.play(FADE);
    d.paper.go_on(0.5);
    d.until("started", || d.started().contains(&"2".to_owned()));
    assert!(d.spot().at < 1.0, "{:?}", d.spot());
}

// PLY-023, 024: ten times faster.
#[test]
fn a_stall_goes_on_to_a_downloaded_song_and_the_app_offline() {
    let d = Desk::paced(10);
    d.play(&["stall=100000:9000/s48_0.flac", "ok/s48_1.flac", S[3]]);
    d.end();
    assert_eq!(d.started(), ["1", "3"]);
    assert!(d.has(&News::Failed { key: "1".into(), song: "stall=100000:9000/s48_0.flac".into(), why: Why::Stalled }));
}

#[test]
fn a_stream_that_breaks_for_good_turns_the_app_offline() {
    let d = Desk::new();
    d.play(&["drop=50000/s48_0.flac", "ok/s48_1.flac", S[3]]);
    d.until("asked for", || !d.asked().is_empty());
    d.down.store(true, SeqCst);
    d.paper.run();
    d.until("offline", || !d.engine.status.online());
    d.end();
    assert_eq!(d.started().last().map(String::as_str), Some("3"), "{:?}", d.told());
}

// PLY-002, 004, 005, 006.
#[test]
fn streams_join_whatever_the_server_does() {
    let s = starts();
    let ways = [
        ["ok"; 3],
        ["norange"; 3],
        ["kbps=9000"; 3],
        ["drop=100000", "drop=50000", "ok"],
        ["stall=100000:300", "ok", "stall=0:300"],
    ];
    for way in ways {
        let d = Desk::new();
        let songs: Vec<String> = way.iter().enumerate().map(|(i, m)| format!("{m}/s48_{i}.flac")).collect();
        d.play(&songs.iter().map(String::as_str).collect::<Vec<_>>());
        from_the_start(&d.end(), 16, 48000, s[3]);
        assert!(d.asked().iter().all(|a| !a.contains("mp3")));
    }
}

#[test]
fn a_seek_in_a_stream_asks_for_the_rest_from_there() {
    let d = Desk::new();
    let s = starts();
    d.play(&["ok/s48_0.flac"]);
    d.then(0.5, |p| p.seek(2.5));
    let r = stretches(&d.end());
    assert!((r[1].0 - 120_000) < 300 && r[1].1 == s[1], "{r:?}");
}

#[test]
fn a_seek_in_an_mp3_with_no_index_lands_nearby() {
    let d = Desk::new();
    d.play(&["ok/bare.mp3"]);
    d.then(0.5, |p| p.seek(12.0));
    d.then(2.5, |_| {});
    let (t, here) = (d.paper.taken(), d.spot());
    assert!(here.at > 13.0, "{here:?}");
    let at = t.data.len() / 2 - 4000;
    let (off, left) = analyse::shift(&t.data, 44100, at, 3500, here.at - 4000.0 / 44100.0, 4000);
    assert!(left < 0.05, "{off} frames out, {left:.4} left over");
}

// PLY-025, 026, 027.
#[test]
fn a_song_streamed_lately_isnt_fetched_again() {
    let d = Desk::new();
    let s = starts();
    d.play(&["ok/s48_0.flac", "ok/s48_1.flac"]);
    d.end();
    let once = d.asked();
    assert_eq!(once.len(), 2, "{once:?}");
    d.told.lock().expect("told").clear();
    d.play(&["ok/s48_0.flac", "ok/s48_1.flac"]);
    let t = d.end();
    assert_eq!((d.asked(), stretches(&t).last().expect("sound").1), (once, s[2]));
}

/// Its size is known from the start then, which has GStreamer look at the end of some kinds before the beginning.
#[test]
fn a_kept_song_plays_from_its_start_whatever_kind_it_is() {
    let mut wrong = vec![];
    for (kind, args, rate) in [
        ("opus", &["-c:a", "libopus", "-b:a", "192k"][..], 48000),
        ("ogg", &["-c:a", "libvorbis", "-q:a", "8"], 44100),
        ("mp3", &["-b:a", "256k"], 44100),
        ("flac", &[], 44100),
        ("m4a", &["-c:a", "aac", "-b:a", "256k"], 44100),
    ] {
        toned(&files(), &format!("whole.{kind}"), rate, 2, 0.0, 12.0, args);
        let d = Desk::new();
        let mut asked = 0;
        // From the server, from the copy that's kept of it, and downloaded.
        for from in ["ok", "ok", "file"] {
            d.told.lock().expect("told").clear();
            let before = d.paper.taken().data.len();
            d.play(&[&format!("{from}/whole.{kind}")]);
            let t = d.end();
            let heard = t.data[before..].iter().filter(|v| v.abs() > 1e-4).count() as f64 / 2.0 / f64::from(rate);
            // The tone crosses nothing now and then.
            if !(11.5..12.1).contains(&heard) {
                wrong.push(format!("{kind}, {from}: {heard:.2} s"));
            }
            // Only the first time.
            assert!(asked == 0 || asked == d.asked().len(), "{kind}: {:?}", d.asked());
            asked = d.asked().len();
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// Whether the server's slow to say how long the file is, or it's known at once.
#[test]
fn an_ogg_stream_starts_and_seeks_to_the_sample() {
    toned(&files(), "whole.opus", 48000, 2, 0.0, 12.0, &["-c:a", "libopus", "-b:a", "192k"]);
    for from in ["kbps=2000", "ok"] {
        let d = Desk::new();
        d.load(d.line(&[&format!("{from}/whole.opus")]), 0, 5.0, true);
        d.then(1.0, |p| p.seek(9.0));
        let t = d.end();
        let last = t.data.iter().rposition(|v| v.abs() > 1e-4).expect("sound") / 2;
        // One second of it from 5, then three from 9.
        assert!((3.9..4.1).contains(&(last as f64 / 48000.0)), "{from}: {last}");
        for (frame, at) in [(24_000, 5.5), (last - 48_000, 11.0)] {
            let (off, left) = analyse::shift(&t.data, 48000, frame, 2000, at, 1500);
            assert!(off.abs() < 2 && left < 0.05, "{from}, at {at}: {off} frames out, {left:.4} left over");
        }
    }
}

// PLY-028 to 031.
#[test]
fn saving_data_streams_an_mp3_and_a_seek_asks_for_another() {
    let d = Desk::new();
    let client = d.engine.client().expect("signed in");
    d.sound.quality.set_save(true);
    d.engine.set_network(true, true);
    // It isn't known yet whether the server can: the original, meanwhile.
    d.play(&["ok/after.flac"]);
    d.end();
    assert!(!d.asked()[0].contains("mp3"), "{:?}", d.asked());
    d.engine.prefs.set(seidr_engine::db::Store::Device, &format!("transcode:{}", client.who().login.url), Some("true"));
    d.told.lock().expect("told").clear();
    let begin = d.paper.hold();
    d.play(&["ok/tone.flac", "ok/after.flac"]);
    d.then(begin + 1.0, |p| {
        // The network's changed, but a song keeps its format.
        d.engine.set_network(true, false);
        p.seek(7.4);
    });
    d.then(begin + 2.0, |_| {});
    let (t, here) = (d.paper.taken(), d.spot());
    let asked = d.asked()[1..].to_vec();
    assert!(asked[0].contains("tone.flac mp3 from 0"), "{asked:?}");
    assert!(asked.iter().any(|a| a.contains("tone.flac mp3 from 7")), "{asked:?}");
    assert!(!asked.iter().any(|a| a.contains("tone.flac N") || a.contains("tone.flac S")), "{asked:?}");
    // What's heard is what it says it is.
    let at = t.data.len() / 2 - 4000;
    let (off, left) = analyse::shift(&t.data, 44100, at, 3500, here.at - 4000.0 / 44100.0, 1000);
    assert!(off.abs() <= 1 && left < 0.05 && here.at > 8.3, "{here:?}: {off} frames out, {left:.4} left over");
    d.told.lock().expect("told").clear();
    d.end();
}

// PLY-033, 034.
#[test]
fn each_song_has_its_own_volume_from_its_first_sample() {
    let d = Desk::new();
    let s = starts();
    d.engine.evenly.choose(Some(true));
    let item = |i: usize, album: &str, track, album_gain| Item {
        key: i.to_string(),
        song: S[i].into(),
        album: Some(album.into()),
        track_gain: track,
        album_gain,
        secs: 0,
    };
    // Two of an album, which play at its level, one alone at its own, and one without tags.
    let line = vec![
        item(0, "a", Some(-3.0), Some(-6.0)),
        item(1, "a", Some(-9.0), Some(-6.0)),
        item(2, "b", Some(-4.0), Some(-1.0)),
        item(3, "c", None, None),
    ];
    d.load(d.of(line), 0, 0.0, true);
    let t = d.end();
    let v = |db: f32| seidr_core::sound::loudness::volume(Some(db), None, false);
    let runs = read(&t, 16, &[v(-6.0), v(-4.0), v(-8.0)]);
    let sound = runs.iter().filter(|r| r.len > 200).filter_map(|r| match r.kind {
        Kind::Source { from, gain } => Some((from, from + r.len as u64, gain)),
        _ => None,
    });
    let sound: Vec<_> = sound.collect();
    assert_eq!((sound.len(), sound[0].1, sound[0].2), (3, s[2], v(-6.0)), "{}", analyse::text(&runs));
    assert_eq!(sound[1..], [(s[2], s[3], v(-4.0)), (s[3], s[4], v(-8.0))]);
}

// PLY-066 needs this.
#[test]
fn time_really_played_survives_a_pause_and_ignores_a_seek() {
    let d = Desk::new();
    d.play(&S[..1]);
    d.then(1.0, |p| p.seek(2.0));
    d.then(1.5, |p| p.pause(How::Now));
    d.quiet();
    let here = d.spot();
    assert!((here.played - 1.5).abs() < 0.03 && (here.at - 2.5).abs() < 0.04, "{here:?}");
}

// What the visualiser draws.
#[test]
fn the_tap_has_the_sound_before_its_volume() {
    let d = Desk::new();
    d.engine.evenly.choose(Some(true));
    d.play(&S[..1]);
    d.paper.run_to(1.0);
    assert!(d.sound.audible(4096).is_none(), "nobody's listening");
    d.sound.tap(true);
    d.paper.run_to(2.0);
    d.until("heard", || d.sound.audible(4096).is_some());
    let h = d.sound.audible(4096).expect("sound");
    let runs = analyse::runs(&h.samples, 48000, 16, &[1.0]);
    let [Run { kind: Kind::Source { from, .. }, len: 4096, .. }] = runs[..] else { panic!("{}", analyse::text(&runs)) };
    assert!((from + 4096).abs_diff(96_000) <= 480, "{from}");
}

// On an output that keeps time, which is where being late can go wrong.
#[test]
fn a_song_at_another_rate_and_a_held_up_mixer_both_carry_on() {
    let clock = Ticker::default();
    let b = Bench::new(Some(Box::new(clock.clone())), files(), 1);
    b.play(&["file/s48_0.flac", "file/s96_0.flac", "ok/s48_1.flac"]);
    b.until("the first", || b.started() == ["1"] && b.spot().at > 0.3);
    b.sound.next();
    let asked = Instant::now();
    b.until("the second", || b.started() == ["1", "2"] && b.spot().at > 0.1);
    assert!(asked.elapsed() < Duration::from_secs(4) && clock.rates() == [48000, 96000], "{:?}", clock.rates());
    // The length is the file's own, though nobody's said it.
    b.until("its length", || b.sound.now().borrow().length.is_some_and(|l| (l - 3.0).abs() < 0.01));
    b.sound.nap(Duration::from_millis(1500));
    let was = b.spot().at;
    b.until("on from there", || b.spot().at > was + 0.5);
    b.until("the third", || b.started() == ["1", "2", "3"]);
}

/// An hour, a minute's worth at a time. `cargo test --release -- --ignored an_hour` takes a few minutes.
#[test]
#[ignore = "long"]
fn an_hour_joins_to_the_sample() {
    let d = Desk::new();
    let laps = 8;
    let songs: Vec<&str> = S.iter().copied().cycle().take(5 * laps).collect();
    let lap = starts()[5];
    let mut heard = 0;
    while heard < 3600 * 48000 {
        d.told.lock().expect("told").clear();
        d.paper.forget();
        d.play(&songs);
        let t = d.end();
        let runs = read(&t, 16, &[1.0]);
        let long: Vec<_> = runs.iter().filter(|r| r.len > 200 && matches!(r.kind, Kind::Source { .. })).collect();
        assert_eq!(long.len(), laps, "{}", analyse::text(&runs));
        // Each lap follows the one before, to the frame.
        assert!(long.windows(2).all(|w| w[1].at - (w[0].at + w[0].len) == 0), "{}", analyse::text(&runs));
        heard += lap * laps as u64;
    }
}
