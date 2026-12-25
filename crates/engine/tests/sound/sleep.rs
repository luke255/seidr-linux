//! The sleep timer over the player. A minute is half a second here, and the last fade 0.17 s.

use std::time::Duration;

use seidr_core::queue::Context;
use seidr_core::server::model::Song;
use seidr_engine::sleep::Sleep;
use seidr_engine::sound::{News, Player};

use crate::bench::*;

const PACE: u32 = 120;

fn bench(songs: &[&str]) -> Bench {
    let b = Bench::new(Some(Box::new(Ticker::default())), files(), PACE);
    let songs: Vec<_> = songs.iter().map(|id| Song { id: (*id).into(), duration: 3, ..Song::default() }).collect();
    b.engine.queue.start(&songs, None, &Context::default(), Some(false));
    b.until("playing", || !b.told().is_empty());
    b
}

fn at(b: &Bench) -> (Option<usize>, bool) {
    let s = b.engine.queue.shown();
    (s.queue.at(), s.playing)
}

const TONE: &str = "file/tone.flac";
const NEXT: &str = "file/s48_0.flac";

// PLY-071, 072.
#[test]
fn a_timed_stop_fades_and_pauses_on_time_and_is_over_as_the_fade_begins() {
    let b = bench(&[TONE, NEXT]);
    let sleep = &b.engine.sleep;
    let from = std::time::Instant::now();
    sleep.stop_in(90);
    // Set again, it's the new one that counts. Pausing meanwhile doesn't lose it.
    assert!(matches!(sleep.stop_in(3), Sleep::At { .. }));
    b.engine.queue.pause();
    b.engine.queue.play();
    b.until("the fade begins", || sleep.watch().borrow().is_none());
    let faded = from.elapsed().as_secs_f64();
    assert!((1.2..1.5).contains(&faded), "{faded}");
    b.until("it shows as paused from here", || at(&b) == (Some(0), false));
    std::thread::sleep(Duration::from_millis(400));
    let place = b.spot().at;
    std::thread::sleep(Duration::from_millis(200));
    assert!((b.spot().at - place).abs() < 0.01, "and it's stopped");
    // Turned off, nothing happens.
    b.engine.queue.play();
    sleep.stop_in(1);
    sleep.cancel();
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(at(&b), (Some(0), true));
}

// PLY-073.
#[test]
fn during_the_fade_play_goes_on_next_plays_and_a_seek_stays_paused() {
    let b = bench(&[TONE, NEXT, NEXT]);
    let (sleep, q) = (&b.engine.sleep, &b.engine.queue);
    let fading = || {
        sleep.stop_in(1);
        b.until("the fade", || sleep.watch().borrow().is_none());
    };
    let goes_on = || {
        std::thread::sleep(Duration::from_millis(400));
        let was = b.spot().at;
        std::thread::sleep(Duration::from_millis(500));
        b.spot().at > was + 0.3
    };
    fading();
    q.play();
    assert!(goes_on() && at(&b) == (Some(0), true));
    fading();
    q.seek(8.0);
    std::thread::sleep(Duration::from_millis(300));
    assert!(at(&b) == (Some(0), false) && (b.spot().at - 8.0).abs() < 0.01, "{:?}", b.spot());
    q.play();
    assert!(goes_on());
    fading();
    q.next();
    assert!(goes_on() && at(&b) == (Some(1), true), "the new song isn't stopped");
}

// PLY-074.
#[test]
fn the_end_of_the_song_is_the_one_that_plays_then() {
    let b = bench(&[TONE, NEXT, "file/s48_1.flac"]);
    b.engine.sleep.stop_at_end_of_song();
    b.engine.queue.next();
    b.until("paused", || b.has(&News::PausedAtEnd));
    b.until("off", || b.engine.sleep.watch().borrow().is_none());
    b.until("moved on", || at(&b) == (Some(2), false));
    assert_eq!(b.started().len(), 2, "nothing of the next was heard");
    // Turned off before the end, it goes on.
    b.engine.sleep.stop_at_end_of_song();
    std::thread::sleep(Duration::from_millis(50));
    b.engine.sleep.cancel();
    b.engine.queue.play();
    b.until("the end", || b.has(&News::Ended));
    assert!(b.sound.spot().is_some());
}
