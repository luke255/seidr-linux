//! A player on another device: what drives it by [`RemoteOp`]s, whichever way they get there. Android's `RemotePlayer.kt`.
//!
//! What's asked for shows at once. While anything's still to be answered, what the device says is kept but not shown, as
//! it may be from before; once it has answered, or hasn't for too long, it's what the device says that shows. The queue
//! is told so by whoever hears from the device: [`Remote::heard`] gives it, under the queue's own lock
//! ([`Queue::mirror`](crate::queue::Queue)), so nothing's changed here in between.

use std::sync::Mutex;
use std::time::Duration;

use seidr_core::connect::message::{BUFFERING, ENDED, READY, SEEK_NEXT, SEEK_PREVIOUS, State};
use seidr_core::connect::{QueueEntry, RemoteOp};
use seidr_core::queue::remote::{changes, told_apart};
use seidr_core::queue::{Entry, Queue};
use seidr_core::sound::next::skip;
use tokio::sync::{broadcast, watch};

use crate::clock::boottime;
use crate::lock;
use crate::sound::{Heard, How, Line, News, Now, Player, Repeat, Spot, Steps, Theirs};

/// This much before a song's end, one that's changed did so by itself: reports take a moment to get here.
const NEAR_THE_END: f64 = 2.0;
/// A place this far from where it should be is a jump.
const JUMP: f64 = 2.0;

/// Asks the device for something, with the queue as it was before. Its number, by which it's answered; None if it can't
/// be asked now, or there's nothing left to ask.
pub(crate) type Ask = Box<dyn Fn(RemoteOp, &Queue) -> Option<i64> + Send + Sync>;

/// A place in a song that moves by itself, by the clock that runs while the computer sleeps.
#[derive(Clone, Copy, Default)]
struct Place {
    at: f64,
    since: Duration,
    moves: bool,
}

impl Place {
    fn new(at: f64, moves: bool) -> Place {
        Place { at, since: boottime(), moves }
    }

    fn now(&self) -> f64 {
        self.at + if self.moves { boottime().saturating_sub(self.since).as_secs_f64() } else { 0.0 }
    }
}

struct Inside {
    /// What it last said, but for the queue.
    said: State,
    entries: Vec<Entry>,
    said_place: Place,
    /// As it's shown: what it said, and what's been asked of it since.
    list: Queue,
    playing: bool,
    waiting: bool,
    place: Place,
    length: Option<f64>,
    steps: Option<Steps>,
    /// Asked, and when it's not waited for any longer.
    asked: Vec<(i64, Duration)>,
    last: i64,
    shuffled: i64,
    pause_next: bool,
    /// The queue here is ahead of the device's, which couldn't be told.
    refused: bool,
}

pub(crate) struct Remote {
    inside: Mutex<Inside>,
    now: watch::Sender<Now>,
    news: broadcast::Sender<News>,
    ask: Ask,
    /// How long an answer's waited for.
    patience: Duration,
    /// It reorders its queue itself.
    shuffles: bool,
}

fn seconds(ms: i64) -> f64 {
    ms.max(0) as f64 / 1000.0
}

fn millis(secs: f64) -> i64 {
    (secs * 1000.0) as i64
}

fn number(n: usize) -> i32 {
    i32::try_from(n).unwrap_or(i32::MAX)
}

pub(crate) fn mode(repeat: Repeat) -> i32 {
    match repeat {
        Repeat::Off => 0,
        Repeat::One => 1,
        Repeat::All => 2,
    }
}

pub(crate) fn repeat_of(mode: i32) -> Option<Repeat> {
    match mode {
        0 => Some(Repeat::Off),
        1 => Some(Repeat::One),
        2 => Some(Repeat::All),
        _ => None,
    }
}

impl Inside {
    fn key(&self) -> Option<String> {
        self.list.current().map(|e| e.key.clone())
    }

    fn at(&self) -> f64 {
        let at = self.place.now();
        self.length.map_or(at, |l| at.min(l))
    }

    /// To another song, or another place in this one.
    fn go(&mut self, at: f64) {
        self.length = self.list.current().map(|e| f64::from(e.duration)).filter(|d| *d > 0.0);
        self.place = Place::new(at, self.playing);
    }

    fn plays(&mut self, on: bool) {
        self.place = Place::new(self.at(), on);
        self.playing = on;
    }

    /// What it said is what shows.
    fn believe(&mut self) -> Theirs {
        let s = &self.said;
        self.refused = false;
        self.list.take_over(self.entries.clone(), s.index);
        self.list.repeat = repeat_of(s.repeat).unwrap_or_default();
        // It may have said so before it saw the last one that was asked for.
        let shuffle = (s.ack >= self.shuffled).then_some(s.shuffle);
        self.list.shuffle = shuffle.unwrap_or(self.list.shuffle);
        self.playing = s.play_when_ready && s.playback_state != ENDED;
        self.waiting = self.playing && s.playback_state == BUFFERING;
        self.place = self.said_place;
        let own = self.list.current().map(|e| f64::from(e.duration));
        self.length = Some(seconds(s.duration_ms)).filter(|l| *l > 0.0).or(own).filter(|l| *l > 0.0);
        let level = s.volume.clamp(0, s.max_volume.max(0));
        self.steps = (s.max_volume > 0).then_some(Steps { level, max: s.max_volume, only: s.volume_steps });
        Theirs { entries: self.list.entries().into(), at: s.index, shuffle, repeat: self.list.repeat }
    }
}

impl Remote {
    pub fn new(ask: Ask, patience: Duration, shuffles: bool) -> Remote {
        let inside = Inside {
            said: State::default(),
            entries: vec![],
            said_place: Place::default(),
            list: Queue::default(),
            playing: false,
            waiting: false,
            place: Place::default(),
            length: None,
            steps: None,
            asked: vec![],
            last: 0,
            shuffled: 0,
            pause_next: false,
            refused: false,
        };
        Remote {
            inside: Mutex::new(inside),
            now: watch::Sender::default(),
            news: broadcast::Sender::new(64),
            ask,
            patience,
            shuffles,
        }
    }

    /// It said how it is. Its queue as it's to be shown, unless something's still to be answered.
    pub fn heard(&self, mut state: State) -> Option<Theirs> {
        let mut i = lock(&self.inside);
        if let Some(queue) = state.queue.take() {
            i.entries = told_apart(queue);
        }
        let moves = state.play_when_ready && state.playback_state == READY;
        i.said_place = Place::new(seconds(state.position_ms), moves);
        i.asked.retain(|(n, _)| *n > state.ack);
        i.said = state;
        i.asked.is_empty().then(|| self.settle(&mut i))
    }

    /// The same once something hasn't been answered for too long.
    pub fn give_up(&self) -> Option<Theirs> {
        let mut i = lock(&self.inside);
        let (any, now) = (!i.asked.is_empty(), boottime());
        i.asked.retain(|(_, until)| *until > now);
        (any && i.asked.is_empty()).then(|| self.settle(&mut i))
    }

    /// Its queue and all, whatever's been asked since.
    pub fn as_said(&self) -> Theirs {
        let mut i = lock(&self.inside);
        i.asked.clear();
        self.settle(&mut i)
    }

    /// How it was when it was last heard, and its queue: where it's got to by now, if it carries on.
    pub fn last(&self) -> (State, Vec<QueueEntry>) {
        let i = lock(&self.inside);
        let mut at = i.said_place.now();
        if i.said.duration_ms > 0 {
            at = at.min(seconds(i.said.duration_ms));
        }
        let state = State { position_ms: millis(at), ..i.said.clone() };
        (state, i.entries.iter().map(|e| QueueEntry::clone(e)).collect())
    }

    fn settle(&self, i: &mut Inside) -> Theirs {
        let (key, at, length, was_playing) = (i.key(), i.place.now(), i.length, i.playing);
        let mut theirs = i.believe();
        let now = i.key();
        let ran_out = was_playing && length.is_some_and(|l| at >= l - NEAR_THE_END);
        let again = key == now && ran_out && i.at() < NEAR_THE_END;
        if let Some(e) = i.list.current().filter(|_| key != now || again) {
            _ = self.news.send(News::Started { key: e.key.clone(), song: e.song_id.clone() });
            if key.is_some() && ran_out && i.playing && std::mem::take(&mut i.pause_next) {
                // It can't stop at the very end there.
                self.ask(i, RemoteOp::Play { play: false }, |i| i.plays(false));
                _ = self.news.send(News::PausedAtEnd);
            }
        } else if let Some(key) = now.filter(|_| (i.at() - at).abs() > JUMP) {
            _ = self.news.send(News::Seeked { key, at: i.at() });
        }
        theirs.entries = i.list.entries().into();
        self.show(i);
        theirs
    }

    /// Asks for `op`, and shows it as done if it could be.
    fn ask(&self, i: &mut Inside, op: RemoteOp, done: impl FnOnce(&mut Inside)) -> bool {
        let shuffle = matches!(op, RemoteOp::Shuffle { .. });
        let Some(n) = (self.ask)(op, &i.list) else { return false };
        i.asked.push((n, boottime() + self.patience));
        i.last = n;
        if shuffle {
            i.shuffled = n;
        }
        done(i);
        true
    }

    fn show(&self, i: &Inside) {
        let now = Now {
            key: i.key(),
            song: i.list.current().map(|e| e.song_id.clone()),
            playing: i.playing,
            waiting: i.waiting && i.playing,
            length: i.length,
            steps: i.steps,
        };
        self.now.send_if_modified(|was| std::mem::replace(was, now.clone()) != now);
    }

    fn with(&self, f: impl FnOnce(&mut Inside)) {
        let mut i = lock(&self.inside);
        f(&mut i);
        self.show(&i);
    }

    fn step(&self, i: &mut Inside, command: i32, to: Option<String>) {
        let (index, at) = (number(i.list.at().unwrap_or(0)), millis(i.at()));
        self.ask(i, RemoteOp::Seek { index, position_ms: at, command }, |i| {
            if let Some(key) = to {
                i.list.moved_to(&key);
            }
            i.go(0.0);
        });
    }
}

impl Player for Remote {
    fn load(&self, line: Line, at: usize, from: f64, play: bool) {
        self.with(|i| {
            let op = RemoteOp::SetQueue {
                entries: line.entries.iter().map(|e| QueueEntry::clone(e)).collect(),
                index: number(at),
                position_ms: millis(from),
                play: Some(play),
                shuffle: Some(line.shuffle),
                repeat: Some(mode(line.repeat)),
            };
            let done = self.ask(i, op, |i| {
                i.shuffled = i.last;
                i.list.take_over(line.entries.to_vec(), number(at));
                (i.list.shuffle, i.list.repeat) = (line.shuffle, line.repeat);
                (i.playing, i.waiting) = (play, false);
                i.go(from);
            });
            i.refused |= !done;
        });
    }

    fn line(&self, line: Line) {
        self.with(|i| {
            let key = i.key();
            let ops = changes(i.list.entries(), &line.entries, key.as_deref());
            for op in ops {
                let done = self.ask(i, op.clone(), |i| match op {
                    RemoteOp::Add { index, entries } => i.list.insert(index, entries),
                    RemoteOp::Move { from, to, new_index } => drop(i.list.move_range(from, to, new_index)),
                    RemoteOp::Remove { from, to } => drop(i.list.remove_range(from, to)),
                    _ => {}
                });
                if !done {
                    i.refused = true;
                    return;
                }
            }
            if i.key() != key {
                i.go(0.0);
            }
            if i.list.repeat != line.repeat {
                let asked = RemoteOp::Repeat { mode: mode(line.repeat) };
                i.refused |= !self.ask(i, asked, |i| i.list.repeat = line.repeat);
            }
            if i.list.shuffle != line.shuffle {
                let asked = RemoteOp::Shuffle { on: line.shuffle };
                i.refused |= !self.ask(i, asked, |i| i.list.shuffle = line.shuffle);
            }
        });
    }

    fn jump(&self, key: &str, from: f64, play: Option<bool>) {
        self.with(|i| {
            let Some(index) = i.list.place(key) else { return };
            let op = RemoteOp::Seek { index: number(index), position_ms: millis(from), command: 0 };
            let done = self.ask(i, op, |i| {
                i.list.moved_to(key);
                i.go(from);
            });
            i.refused |= !done;
            if let Some(play) = play.filter(|_| done) {
                self.ask(i, RemoteOp::Play { play }, |i| i.plays(play));
            }
        });
    }

    fn next(&self) {
        self.with(|i| {
            let to = i.list.at().and_then(|at| skip(i.list.entries().len(), at, i.list.repeat));
            let Some(key) = to.and_then(|to| i.list.entries().get(to)).map(|e| e.key.clone()) else { return };
            self.step(i, SEEK_NEXT, Some(key));
            if !i.playing {
                self.ask(i, RemoteOp::Play { play: true }, |i| i.plays(true));
            }
        });
    }

    fn previous(&self) -> bool {
        self.with(|i| {
            let to = i.list.previous(i.at()).map(|e| e.key.clone());
            self.step(i, SEEK_PREVIOUS, to);
        });
        true
    }

    fn play(&self, _how: How) {
        self.with(|i| _ = self.ask(i, RemoteOp::Play { play: true }, |i| i.plays(true)));
    }

    fn pause(&self, _how: How) {
        self.with(|i| _ = self.ask(i, RemoteOp::Play { play: false }, |i| i.plays(false)));
    }

    fn seek(&self, to: f64) {
        self.with(|i| {
            let index = number(i.list.at().unwrap_or(0));
            let done = self.ask(i, RemoteOp::Seek { index, position_ms: millis(to), command: 0 }, |i| {
                i.place = Place::new(to, i.playing);
            });
            if let Some(key) = i.key().filter(|_| done) {
                _ = self.news.send(News::Seeked { key, at: to });
            }
        });
    }

    fn pause_at_end(&self, on: bool) {
        lock(&self.inside).pause_next = on;
    }

    fn now(&self) -> watch::Receiver<Now> {
        self.now.subscribe()
    }

    /// Whoever plays it counts it, so nothing's been heard here.
    fn spot(&self) -> Option<Spot> {
        let i = lock(&self.inside);
        Some(Spot { key: i.key()?, at: i.at(), played: 0.0 })
    }

    fn news(&self) -> broadcast::Receiver<News> {
        self.news.subscribe()
    }

    fn volume(&self) -> Option<f64> {
        lock(&self.inside).steps.map(|s| f64::from(s.level) / f64::from(s.max))
    }

    fn set_volume(&self, to: f64) {
        self.with(|i| {
            let Some(s) = i.steps.filter(|s| !s.only) else { return };
            let level = (to.clamp(0.0, 1.0) * f64::from(s.max)).round() as i32;
            if level != s.level {
                let op = RemoteOp::Volume { volume: level, step: 0 };
                self.ask(i, op, |i| i.steps = Some(Steps { level, ..s }));
            }
        });
    }

    /// From the level that's shown, which counts presses that haven't been answered yet. A device that only takes steps
    /// takes fewer than a held key sends, so then its own level shows, not where they'd add up to.
    fn press_volume(&self, up: bool) {
        self.with(|i| {
            let Some(s) = i.steps else { return };
            let step = if up { 1 } else { -1 };
            let level = (s.level + step).clamp(0, s.max);
            let op = RemoteOp::Volume { volume: level, step };
            if s.only {
                _ = (self.ask)(op, &i.list);
            } else {
                self.ask(i, op, |i| i.steps = Some(Steps { level, ..s }));
            }
        });
    }

    fn audible(&self, _frames: usize) -> Option<Heard> {
        None
    }

    fn sees_part(&self) -> bool {
        self.shuffles
    }

    fn shuffles(&self, on: bool) -> bool {
        if self.shuffles {
            self.with(|i| _ = self.ask(i, RemoteOp::Shuffle { on }, |i| i.list.shuffle = on));
        }
        self.shuffles
    }

    fn theirs(&self) -> Option<Theirs> {
        let mut i = lock(&self.inside);
        if !i.refused {
            return None;
        }
        i.asked.clear();
        Some(self.settle(&mut i))
    }

    fn is_behind(&self) -> bool {
        let i = lock(&self.inside);
        i.last > i.said.ack
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI64, Ordering};

    use super::*;

    /// One whose device hears everything, with what it was asked.
    fn remote(patience: Duration) -> (Remote, Arc<Mutex<Vec<RemoteOp>>>) {
        let asked: Arc<Mutex<Vec<RemoteOp>>> = Arc::default();
        let (to, n) = (asked.clone(), AtomicI64::new(0));
        let ask = move |op, _: &Queue| {
            lock(&to).push(op);
            Some(n.fetch_add(1, Ordering::Relaxed) + 1)
        };
        (Remote::new(Box::new(ask), patience, false), asked)
    }

    fn state(ids: &str, index: i32, ack: i64) -> State {
        let entry = |id: char| QueueEntry { duration: 100, ..QueueEntry::new(format!("{id}|1"), id, id) };
        State {
            ack,
            index,
            queue: Some(ids.chars().map(entry).collect()),
            duration_ms: 100_000,
            play_when_ready: true,
            playback_state: READY,
            volume: 10,
            max_volume: 20,
            ..State::default()
        }
    }

    const LONG: Duration = Duration::from_secs(5);

    #[test]
    fn whats_asked_shows_until_its_answered() {
        let (r, asked) = remote(LONG);
        assert_eq!(r.heard(state("abc", 0, 0)).map(|t| t.at), Some(0));
        r.pause(How::Fade);
        assert!(!r.now().borrow().playing && r.is_behind());
        // It hadn't seen it yet.
        assert!(r.heard(state("abc", 0, 0)).is_none());
        assert!(!r.now().borrow().playing);
        let paused = State { play_when_ready: false, ..state("abc", 0, 1) };
        assert!(r.heard(paused).is_some() && !r.is_behind());
        // Next plays, as it does here.
        r.next();
        assert_eq!((r.now().borrow().key.as_deref(), r.now().borrow().playing), (Some("b|1"), true));
        assert_eq!(lock(&asked).len(), 3);
        r.previous();
        assert_eq!(r.now().borrow().key.as_deref(), Some("a|1"));
        // What it says is so, whatever was expected.
        r.heard(state("abc", 2, 4));
        assert_eq!(r.now().borrow().key.as_deref(), Some("c|1"));
    }

    #[test]
    fn one_that_doesnt_answer_is_believed_again() {
        let (r, _) = remote(Duration::ZERO);
        r.heard(state("abc", 0, 0));
        r.pause(How::Fade);
        assert!(!r.now().borrow().playing);
        assert!(r.give_up().is_some() && r.now().borrow().playing);
        assert!(r.give_up().is_none());
    }

    #[test]
    fn the_place_goes_on_to_the_end_and_no_further() {
        let (r, _) = remote(LONG);
        r.heard(State { position_ms: 99_990, ..state("abc", 0, 0) });
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(r.spot().map(|s| s.at), Some(100.0));
        r.heard(State { position_ms: 50_000, playback_state: BUFFERING, ..state("abc", 0, 0) });
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(r.spot().map(|s| s.at), Some(50.0));
        assert!(r.now().borrow().waiting);
    }

    #[test]
    fn shuffle_isnt_believed_till_its_been_seen() {
        let (r, _) = remote(LONG);
        r.heard(state("abc", 0, 0));
        let mut line = Line { entries: r.last().1.into_iter().map(Arc::new).collect(), ..Line::default() };
        line.shuffle = true;
        r.line(line);
        assert_eq!(r.as_said().shuffle, None);
        assert_eq!(r.heard(State { shuffle: true, ..state("abc", 0, 1) }).and_then(|t| t.shuffle), Some(true));
    }

    #[test]
    fn it_pauses_as_the_next_song_begins() {
        let (r, asked) = remote(LONG);
        let mut news = r.news();
        r.heard(State { position_ms: 50_000, ..state("abc", 0, 0) });
        r.pause_at_end(true);
        // Somebody there pressed Next.
        r.heard(state("abc", 1, 0));
        assert!(lock(&asked).is_empty());
        r.heard(State { position_ms: 99_000, ..state("abc", 1, 0) });
        while news.try_recv().is_ok() {}
        r.heard(state("abc", 2, 0));
        assert_eq!(*lock(&asked), [RemoteOp::Play { play: false }]);
        assert!(matches!(news.try_recv(), Ok(News::Started { .. })));
        assert!(matches!(news.try_recv(), Ok(News::PausedAtEnd)));
        assert!(!r.now().borrow().playing);
    }

    #[test]
    fn its_volume_goes_in_its_own_steps() {
        let (r, asked) = remote(LONG);
        r.heard(state("a", 0, 0));
        r.set_volume(0.75);
        r.press_volume(true);
        r.press_volume(false);
        assert_eq!(r.now().borrow().steps, Some(Steps { level: 15, max: 20, only: false }));
        let volume = |volume, step| RemoteOp::Volume { volume, step };
        assert_eq!(*lock(&asked), [volume(15, 0), volume(16, 1), volume(15, -1)]);
        // One that only takes steps can't be set, and nothing's guessed.
        let steps = State { volume: 50, max_volume: 100, volume_steps: true, ..state("a", 0, 3) };
        r.heard(steps);
        r.set_volume(0.1);
        r.press_volume(true);
        r.press_volume(true);
        assert_eq!(lock(&asked)[3..], [volume(51, 1), volume(51, 1)]);
        assert_eq!(r.now().borrow().steps.map(|s| s.level), Some(50));
    }
}
