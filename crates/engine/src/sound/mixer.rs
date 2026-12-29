//! The mixer: one thread that takes ten milliseconds at a time from the song that's playing, carries on into the next
//! one inside the same block, sets the volume of every sample, and writes to one output that never stops for a song.
//!
//! It owns everything about what's playing, so nothing is ever half-changed: others send it a [`Cmd`] and read
//! [`Shared`]. Leaving a sound (a pause, a jump, a seek) is always a fade to silence, then [`Mixer::arrive`], which does
//! whatever was asked meanwhile; only the last of it counts.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use seidr_core::sound::fade::{self, Fade};
use seidr_core::sound::loudness;
use seidr_core::sound::next::{self, MOST_FAILURES, Repeat};
use seidr_core::sound::quality::Choice;
use seidr_core::sound::source::{Refused, Source, source};
use tokio::sync::{broadcast, watch};

use super::deck::{Deck, From, Mp3};
use super::output::{BUFFER, Block, Ear, Output};
use super::stream::{Means, Stream, What};
use super::{Heard, Item, Line, News, Now, Spot, Surroundings, Why};
use crate::lock;

/// Blocks in a second.
const BLOCKS: u32 = 100;
/// Decoded seconds to have before starting, and before going on after running out.
const START: f64 = 0.3;
const AGAIN: f64 = 2.0;
/// The next song gets ready once this one's this far ahead: it comes first on a slow connection.
const FIRST: f64 = 3.0;
/// Songs shorter than this in a row are got ready together, up to so many.
const SHORT: u32 = 10;
const MOST_AHEAD: usize = 4;
/// A stream this long without a sound is given up.
const STALL: Duration = Duration::from_secs(10);
/// How long the mixer waits when there's nothing to write.
const IDLE: Duration = Duration::from_millis(5);
/// An output that won't open is tried again this often, and so many times.
const REOPEN: Duration = Duration::from_millis(500);
const REOPENS: u32 = 20;
/// Seconds that a changed gain takes in the middle of a song.
const GLIDE: f32 = 0.05;
/// How much the visualiser can look back on, in blocks.
const TAP: usize = 200;

pub(super) enum Cmd {
    Load {
        line: Line,
        at: usize,
        from: f64,
        play: bool,
    },
    Line(Line),
    Jump {
        key: String,
        from: f64,
        play: Option<bool>,
    },
    Next,
    Play(f32),
    Pause(f32),
    /// What it was playing through is gone: silence at once.
    Unplugged,
    /// Another app started playing.
    OtherApp,
    Seek(f64),
    PauseAtEnd(bool),
    /// Even out volume was switched.
    Levels,
    Quit,
    /// The mixer does nothing for this long, as on a machine that's far too busy.
    #[cfg(any(test, feature = "testing"))]
    Nap(Duration),
}

/// What was being played from `at` on.
#[derive(Clone)]
struct Mark {
    at: u64,
    epoch: u64,
    serial: u64,
    key: Option<Arc<str>>,
    pos: f64,
    /// Seconds of this song heard so far.
    played: f64,
    moving: bool,
}

#[derive(Default)]
struct Trail {
    marks: VecDeque<Mark>,
    /// Sound before any volume, while the visualiser's listening. Each is shared, so reading them never keeps the mixer
    /// waiting for a copy.
    tap: VecDeque<Arc<Block>>,
    /// Where it was told to go last. It shows at once, though it's not heard yet.
    asked: Option<(u64, Spot)>,
    /// What was last heard, for while there's nothing to hear it by.
    last: Option<(u64, Spot)>,
}

/// What anybody may read at any time.
pub(super) struct Shared {
    trail: Mutex<Trail>,
    tapped: AtomicBool,
    pub ear: Arc<dyn Ear>,
    pub now: watch::Sender<Now>,
    pub news: broadcast::Sender<News>,
}

impl Shared {
    pub fn new(ear: Arc<dyn Ear>) -> Shared {
        Shared {
            trail: Mutex::default(),
            tapped: AtomicBool::default(),
            ear,
            now: watch::Sender::new(Now::default()),
            news: broadcast::Sender::new(256),
        }
    }

    /// Which playing of a song is heard, and where in it.
    fn heard(&self) -> Option<(u64, Spot)> {
        let ear = self.ear.heard();
        let mut trail = lock(&self.trail);
        let mark = ear.and_then(|t| trail.marks.iter().rev().find(|m| m.at <= t).map(|m| (t, m)));
        let epoch = trail.asked.as_ref().map_or(0, |a| a.0);
        let found = match mark {
            Some((t, m)) if m.epoch >= epoch => {
                let since = if m.moving { (t - m.at) as f64 / 1e9 } else { 0.0 };
                let spot = |key: &Arc<str>| Spot { key: key.to_string(), at: m.pos + since, played: m.played + since };
                // Paused at its start, it hasn't been heard.
                m.key.as_ref().map(|k| (if m.moving { m.serial } else { 0 }, spot(k)))
            }
            // Not heard yet, or there's nothing to hear it by.
            _ => match (&trail.last, &trail.asked) {
                (Some(last), Some(asked)) if last.0 >= asked.0 && ear.is_none() => return Some((0, last.1.clone())),
                (_, asked) => asked.as_ref().map(|a| (0, a.1.clone())),
            },
        };
        if ear.is_some() {
            trail.last = found.as_ref().map(|f| (epoch, f.1.clone()));
        }
        found
    }

    pub fn spot(&self) -> Option<Spot> {
        self.heard().map(|h| h.1)
    }

    /// Whether anybody wants what's heard, before any volume.
    pub fn tap(&self, on: bool) {
        self.tapped.store(on, SeqCst);
        if !on {
            lock(&self.trail).tap.clear();
        }
    }

    /// The last `frames` heard, before any volume.
    pub fn audible(&self, frames: usize) -> Option<Heard> {
        let now = self.ear.heard()?;
        let (rate, upto, blocks, ahead) = {
            let trail = lock(&self.trail);
            let last = trail.tap.iter().rposition(|b| b.at <= now)?;
            let Block { at, rate, .. } = *trail.tap[last];
            let upto = ((now - at) as u128 * u128::from(rate) / 1_000_000_000) as usize;
            let mut blocks = vec![trail.tap[last].clone()];
            let mut have = upto;
            // Back through what came before, at one rate: another starts afresh.
            for b in trail.tap.range(..last).rev() {
                if have >= frames || b.rate != rate {
                    break;
                }
                have += b.data.len() / 2;
                blocks.push(b.clone());
            }
            let newest =
                trail.tap.back().map_or(0, |b| b.at + (b.data.len() as u64 / 2) * 1_000_000_000 / u64::from(b.rate));
            (rate, upto, blocks, newest.saturating_sub(now))
        };
        let pieces = blocks.iter().enumerate().rev();
        let mut samples: Vec<f32> = pieces
            .flat_map(|(i, b)| if i == 0 { &b.data[..(upto * 2).min(b.data.len())] } else { &b.data[..] })
            .copied()
            .collect();
        samples.drain(..samples.len().saturating_sub(frames * 2));
        Some(Heard { rate, samples, at: Duration::from_nanos(now), ahead: Duration::from_nanos(ahead) })
    }

    fn say(&self, news: News) {
        let _ = self.news.send(news);
    }
}

/// Where to go once it's quiet.
struct To {
    at: usize,
    key: String,
    from: f64,
    /// Open already, unless it's to stay paused.
    deck: Option<Arc<Deck>>,
}

enum Made {
    Block {
        rate: u32,
        raw: Vec<f32>,
        out: Vec<f32>,
    },
    /// The output has to open again, at this rate.
    Open(u32),
    /// Nothing yet, in a test that waits for its songs.
    Wait,
}

pub(super) struct Mixer {
    pub means: Means,
    pub around: Arc<Surroundings>,
    pub shared: Arc<Shared>,
    pub out: Box<dyn Output>,
    /// News that it's stopped, for once `Shared::now` says so too: whoever hears it looks there.
    stopped: Option<News>,
    line: Line,
    /// Which of the line it's at, or would be if `gone`.
    at: usize,
    /// What's playing was taken out of the line: what's at `at` now comes next.
    gone: bool,
    cur: Option<Arc<Deck>>,
    /// Where to begin when nothing's open.
    rest: f64,
    ahead: Vec<Arc<Deck>>,
    /// What's wanted, and shown.
    playing: bool,
    /// What's happening: samples are being taken.
    sounding: bool,
    /// Fading to silence, to arrive at something.
    leaving: bool,
    to: Option<To>,
    seek: Option<f64>,
    /// Comes up from silence over so many seconds, once there's sound.
    rise: Option<f32>,
    fade: Fade,
    gain: f32,
    gain_to: f32,
    pause_at_end: bool,
    /// Decoded seconds wanted before going on.
    need: f64,
    dry: Option<Instant>,
    /// The stall rule's been applied to this one, and there was nowhere to go.
    gave: bool,
    failures: u32,
    /// Frames heard since the last failure.
    sounded: u64,
    epoch: u64,
    serial: u64,
    decided: HashMap<String, Choice>,
    /// The output's rate, if it's open.
    open: Option<u32>,
    asleep: bool,
    /// The next block's time and rate, and how much silence was written last.
    clock: u64,
    rate: u32,
    quiet: f64,
    raw: Vec<f32>,
    made: Vec<f32>,
    reopen: Option<Instant>,
    reopens: u32,
    /// The last playing of a song that was news.
    shown: u64,
    /// The song's length, which playing it was asked about, and when.
    length: (u64, Option<f64>, Option<Instant>),
    /// When the output will have played all it holds, while it's about to be opened again at another rate.
    drained: Option<u64>,
}

impl Mixer {
    pub fn new(means: Means, around: Arc<Surroundings>, shared: Arc<Shared>, out: Box<dyn Output>) -> Mixer {
        Mixer {
            means,
            around,
            shared,
            out,
            line: Line::default(),
            at: 0,
            gone: false,
            cur: None,
            rest: 0.0,
            ahead: vec![],
            playing: false,
            sounding: false,
            leaving: false,
            to: None,
            seek: None,
            rise: None,
            fade: Fade::default(),
            gain: 1.0,
            gain_to: 1.0,
            pause_at_end: false,
            need: START,
            dry: None,
            gave: false,
            failures: 0,
            sounded: 0,
            epoch: 0,
            serial: 0,
            decided: HashMap::new(),
            open: None,
            asleep: false,
            clock: 0,
            rate: 48000,
            quiet: 0.0,
            raw: vec![],
            made: vec![],
            reopen: None,
            reopens: 0,
            shown: 0,
            stopped: None,
            length: (0, None, None),
            drained: None,
        }
    }

    pub fn run(mut self, first: Cmd, orders: &Receiver<Cmd>) {
        self.obey(first);
        self.publish();
        loop {
            // With the output asleep there's nothing to keep time by.
            let wait = match (self.is_running(), self.sounding) {
                (true, _) => None,
                (false, true) => Some(IDLE),
                (false, false) => Some(Duration::from_secs(3600)),
            };
            let got = match wait {
                Some(wait) => orders.recv_timeout(wait),
                None => orders.try_recv().map_err(|e| match e {
                    TryRecvError::Empty => RecvTimeoutError::Timeout,
                    TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
                }),
            };
            match got {
                Ok(Cmd::Quit) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(order) => {
                    self.obey(order);
                    self.publish();
                    continue;
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.refill();
            self.tick();
            self.stalled();
            self.publish();
        }
        self.out.close();
        for d in self.cur.iter().chain(&self.ahead).chain(self.to.iter().filter_map(|t| t.deck.as_ref())) {
            d.close();
        }
    }

    fn is_running(&self) -> bool {
        self.open.is_some() && !self.asleep
    }

    // What's asked for.

    fn obey(&mut self, order: Cmd) {
        match order {
            Cmd::Load { line, at, from, play } => {
                self.ahead.drain(..).for_each(|d| d.close());
                self.line = line;
                if self.line.items.is_empty() {
                    return self.empty();
                }
                self.go(at.min(self.line.items.len() - 1), from, play);
            }
            Cmd::Line(line) => {
                let here = self.cur.as_ref().map(|d| d.item.key.clone());
                let here = here.or_else(|| Some(self.line.items.get(self.at)?.key.clone()));
                self.line = line;
                if self.line.items.is_empty() {
                    return self.empty();
                }
                let place = here.and_then(|k| self.place(&k));
                if let Some(mut to) = self.to.take() {
                    to.at = self.place(&to.key).unwrap_or(to.at.min(self.line.items.len() - 1));
                    self.to = Some(to);
                }
                self.gone = place.is_none() && self.cur.is_some();
                self.at = place.unwrap_or(self.at.min(self.line.items.len()));
                if self.cur.is_none() {
                    self.at = self.at.min(self.line.items.len() - 1);
                }
                self.level();
            }
            Cmd::Jump { key, from, play } => {
                if let Some(at) = self.place(&key) {
                    self.go(at, from, play.unwrap_or(self.playing));
                }
            }
            Cmd::Next => {
                let next = match &self.to {
                    Some(to) => next::skip(self.line.items.len(), to.at, self.line.repeat),
                    None => self.after(next::skip),
                };
                if let Some(at) = next {
                    self.go(at, 0.0, true);
                }
            }
            Cmd::Play(secs) => self.play(secs),
            Cmd::Pause(secs) => {
                if std::mem::take(&mut self.playing) {
                    self.leave(secs);
                }
            }
            Cmd::Unplugged => {
                if self.playing {
                    let here = self.shared.spot();
                    self.playing = false;
                    // What's written but not heard goes with it, rather than out of the speakers.
                    self.shut();
                    self.fade.silence();
                    self.arrive();
                    if let Some(here) = here.filter(|_| self.cur.is_some()) {
                        self.ask(here);
                    }
                    self.shared.say(News::Unplugged);
                }
            }
            Cmd::OtherApp => {
                if std::mem::take(&mut self.playing) {
                    self.leave(fade::PAUSE);
                    self.shared.say(News::OtherApp);
                }
            }
            Cmd::Seek(to) => self.seek_to(to),
            Cmd::PauseAtEnd(on) => self.pause_at_end = on,
            Cmd::Levels => self.level(),
            Cmd::Quit => {}
            #[cfg(any(test, feature = "testing"))]
            Cmd::Nap(long) => std::thread::sleep(long),
        }
    }

    fn empty(&mut self) {
        self.playing = false;
        self.gone = true;
        (self.at, self.rest) = (0, 0.0);
        self.epoch += 1;
        {
            let mut trail = lock(&self.shared.trail);
            (trail.asked, trail.last) = (None, None);
            // Nothing's shown, whatever's still fading.
            trail.marks.iter_mut().for_each(|m| m.key = None);
        }
        self.to = Some(To { at: 0, key: String::new(), from: 0.0, deck: None });
        self.leave(fade::LEAVE);
    }

    /// Goes to another song, or another place in a new line.
    fn go(&mut self, at: usize, from: f64, play: bool) {
        if let Some(d) = self.to.take().and_then(|t| t.deck) {
            d.close();
        }
        self.seek = None;
        self.failures = 0;
        let deck = play.then(|| self.deck(at, from));
        let key = self.line.items[at].key.clone();
        self.to = Some(To { at, key: key.clone(), from, deck });
        self.playing = play;
        self.ask(Spot { key, at: from, played: 0.0 });
        self.leave(fade::LEAVE);
    }

    fn play(&mut self, secs: f32) {
        if self.playing || self.line.items.is_empty() {
            return;
        }
        self.playing = true;
        self.failures = 0;
        if self.leaving {
            // Only a pause was on its way: back up from wherever it's got to.
            if self.to.is_none() && self.seek.is_none() {
                self.leaving = false;
                self.fade.go(1.0, secs);
            }
            return;
        }
        if self.cur.is_none() {
            let at = self.at.min(self.line.items.len() - 1);
            let deck = self.deck(at, self.rest);
            self.take_up(at, deck);
        }
        self.rise = Some(secs);
        self.start();
    }

    fn seek_to(&mut self, to: f64) {
        let to = to.max(0.0);
        if let Some(mut t) = self.to.take() {
            t.from = to;
            if let Some(d) = t.deck.take() {
                d.close();
                t.deck = Some(self.deck(t.at, to));
            }
            self.ask_at(to);
            self.to = Some(t);
            return;
        }
        self.ask_at(to);
        if self.cur.is_none() {
            self.rest = to;
            return;
        }
        self.seek = Some(to);
        self.leave(fade::CUT);
    }

    /// Out of sound. A test's output waits a while for its songs before it says so.
    fn is_dry(&self) -> bool {
        self.dry.is_some_and(|d| self.out.is_live() || d.elapsed() > Duration::from_millis(500))
    }

    /// Fades out if there's anything to hear, then arrives.
    fn leave(&mut self, secs: f32) {
        let audible = self.sounding && !self.is_dry() && self.rise.is_none() && !self.fade.silent();
        if audible && self.is_running() {
            self.leaving = true;
            self.fade.go(0.0, secs);
        } else {
            self.arrive();
        }
    }

    /// It's quiet: whatever was asked for meanwhile happens now.
    fn arrive(&mut self) {
        self.leaving = false;
        self.fade.silence();
        if let Some(To { at, from, deck, .. }) = self.to.take() {
            match deck {
                Some(deck) => self.take_up(at, deck),
                None => {
                    self.put_down();
                    (self.at, self.rest, self.gone) = (at, from, false);
                }
            }
            self.rise = Some(fade::ARRIVE);
        }
        if let (Some(to), Some(cur)) = (self.seek.take(), self.cur.clone()) {
            if cur.converted() {
                let deck = self.make_deck(cur.item.clone(), to);
                deck.played.store(cur.played.load(SeqCst), SeqCst);
                self.take_up(self.at, deck);
            } else {
                cur.seek(to);
            }
            self.rise = Some(fade::CUT);
            (self.need, self.dry, self.gave) = (START, None, false);
        }
        if self.playing && self.cur.is_some() {
            self.rise.get_or_insert(fade::PLAY);
            self.start();
        } else {
            self.sounding = false;
            self.rise = None;
        }
    }

    fn start(&mut self) {
        self.sounding = true;
        (self.dry, self.gave) = (None, false);
    }

    /// `deck` is what's playing now.
    fn take_up(&mut self, at: usize, deck: Arc<Deck>) {
        self.put_down();
        if let Some(s) = &deck.stream {
            s.stream.plays();
            let choice = deck.mp3.map_or(Choice::Original, |m| Choice::Mp3(m.kbps));
            self.decided.insert(deck.item.song.clone(), choice);
        }
        // The line may have changed while it was on its way.
        let place = self.place(&deck.item.key);
        self.gone = place.is_none();
        self.at = place.unwrap_or(at);
        self.cur = Some(deck);
        self.need = START;
        (self.dry, self.gave) = (None, false);
        self.level();
        self.gain = self.gain_to;
    }

    fn put_down(&mut self) {
        if let Some(d) = self.cur.take() {
            d.close();
        }
        let songs: Vec<_> = self.cur.iter().chain(&self.ahead).map(|d| d.item.song.clone()).collect();
        // Its next play decides afresh.
        self.decided.retain(|s, _| songs.contains(s));
    }

    // Where things are.

    fn place(&self, key: &str) -> Option<usize> {
        let items = &self.line.items;
        items.get(self.at).filter(|i| i.key == key).map(|_| self.at).or_else(|| items.iter().position(|i| i.key == key))
    }

    fn after(&self, by: fn(usize, usize, Repeat) -> Option<usize>) -> Option<usize> {
        let len = self.line.items.len();
        if !self.gone {
            return by(len, self.at, self.line.repeat);
        }
        (self.at < len).then_some(self.at).or_else(|| (len > 0 && self.line.repeat == Repeat::All).then_some(0))
    }

    /// It shows as being here from now on.
    fn ask(&mut self, spot: Spot) {
        self.epoch += 1;
        lock(&self.shared.trail).asked = Some((self.epoch, spot));
    }

    fn ask_at(&mut self, at: f64) {
        if let Some(spot) = self.shared.spot() {
            self.ask(Spot { at, ..spot.clone() });
            self.shared.say(News::Seeked { key: spot.key, at });
        }
    }

    /// The volume of what's playing, given its neighbours.
    fn level(&mut self) {
        let items = &self.line.items;
        let Some(item) = self.cur.as_ref().map(|d| &d.item).or(items.get(self.at)) else { return };
        let album = |i: Option<usize>| items.get(i.filter(|_| !self.gone)?)?.album.as_deref();
        let (before, after) = (album(self.at.checked_sub(1)), album(Some(self.at + 1)));
        let mode = loudness::album_mode(item.album.as_deref(), before, after);
        let on = self.around.even_out();
        self.gain_to = if on { loudness::volume(item.track_gain, item.album_gain, mode) } else { 1.0 };
    }

    // Songs.

    /// The song at `at`, from `from` seconds: the one that's ready, if there is one.
    fn deck(&mut self, at: usize, from: f64) -> Arc<Deck> {
        let key = &self.line.items[at].key;
        if from == 0.0
            && let Some(i) = self.ahead.iter().position(|d| d.item.key == *key && d.dead().is_none())
        {
            let found = self.ahead.remove(i);
            self.ahead.drain(..i).for_each(|d| d.close());
            return found;
        }
        self.make_deck(self.line.items[at].clone(), from)
    }

    fn make_deck(&mut self, item: Item, from: f64) -> Arc<Deck> {
        self.serial += 1;
        let (bytes, mp3) = self.find(&item, from);
        Deck::open(self.serial, item, bytes, mp3, from)
    }

    /// Where a song comes from, decided now: whatever was true when it was queued.
    fn find(&mut self, item: &Item, from: f64) -> (From, Option<Mp3>) {
        let songs = self.around.songs();
        let file = songs.file(&item.song);
        let client = match (source(songs.allowed(&item.song), file, self.around.status.online()), &self.line.client) {
            (Err(Refused::NotApproved), _) => return (From::None(Why::NotApproved), None),
            (Ok(Source::File(file)), _) => return (From::File(file), None),
            (Ok(Source::Stream), Some(client)) => client.clone(),
            _ => return (From::None(Why::Offline), None),
        };
        let mut choice = *self.decided.entry(item.song.clone()).or_insert_with(|| self.around.quality.choose(&client));
        if choice == Choice::Ask {
            choice = Choice::Original;
        }
        let (what, mp3) = match choice {
            Choice::Mp3(kbps) => (What::Mp3 { kbps, from: from as u64 }, Some(Mp3 { kbps, from: from as u64 })),
            _ => (What::Original, None),
        };
        (From::Stream(Stream::open(&self.means, client, &item.song, item.secs, what)), mp3)
    }

    /// Gets the next ones ready, and lets go of any that aren't next any more.
    fn refill(&mut self) {
        if !self.sounding || self.to.is_some() {
            return;
        }
        let Some(cur) = self.cur.clone() else { return };
        let len = self.line.items.len();
        let (mut at, mut n) = (self.after(next::follows), 0);
        while let Some(i) = at {
            let item = &self.line.items[i];
            match self.ahead.get(n) {
                Some(d) if d.item.key == item.key => {}
                Some(_) => {
                    self.ahead.drain(n..).for_each(|d| d.close());
                    continue;
                }
                None => {
                    // This one comes first, and then each in turn.
                    let behind = self.ahead.last().unwrap_or(&cur);
                    if self.need > 0.0 || !behind.has(FIRST) {
                        return;
                    }
                    let deck = self.make_deck(item.clone(), 0.0);
                    self.ahead.push(deck);
                }
            }
            n += 1;
            if item_is_long(&self.line.items[i]) || n >= MOST_AHEAD {
                break;
            }
            at = next::follows(len, i, self.line.repeat);
        }
        self.ahead.drain(n..).for_each(|d| d.close());
    }

    // When songs end, one way or another.

    /// The song's over.
    fn over(&mut self) {
        if self.leaving && self.to.is_some() {
            return self.arrive();
        }
        let next = self.after(next::follows);
        if std::mem::take(&mut self.pause_at_end) {
            self.playing = false;
            match next {
                Some(at) => {
                    let deck = self.deck(at, 0.0);
                    self.take_up(at, deck);
                    let key = self.line.items[at].key.clone();
                    self.ask(Spot { key, at: 0.0, played: 0.0 });
                }
                None => self.rest_at_the_end(),
            }
            self.leaving = false;
            self.fade.silence();
            self.arrive();
            self.stopped = Some(News::PausedAtEnd);
            return;
        }
        match next {
            Some(at) => {
                let deck = self.deck(at, 0.0);
                let ready = deck.has(0.0);
                self.take_up(at, deck);
                // Straight on, if there's anything there.
                self.need = if ready { 0.0 } else { START };
                // A pause's fade carries on into it: a sleep timer's is long.
            }
            None => {
                self.playing = false;
                self.leaving = false;
                self.rest_at_the_end();
                self.fade.silence();
                self.arrive();
                self.stopped = Some(News::Ended);
            }
        }
    }

    /// Play starts the last song again.
    fn rest_at_the_end(&mut self) {
        self.put_down();
        self.rest = 0.0;
        self.at = self.at.min(self.line.items.len().saturating_sub(1));
        if let Some(item) = self.line.items.get(self.at) {
            let key = item.key.clone();
            self.ask(Spot { key, at: 0.0, played: 0.0 });
        }
    }

    /// The song won't play: on to one that might, unless too many haven't.
    fn failed(&mut self, why: Why) {
        let Some(cur) = self.cur.clone() else { return };
        // A converted stream can't be mended, but it can be asked for again from here.
        if let (Why::Unreachable(_), true, Some(here)) = (&why, cur.converted(), self.reached())
            && self.sounded > u64::from(self.rate) * 5
        {
            self.sounded = 0;
            self.seek = Some(here);
            return self.arrive();
        }
        log::info!("a song won't play: {why}");
        self.shared.say(News::Failed { key: cur.item.key.clone(), song: cur.item.song.clone(), why });
        if self.leaving || !self.playing {
            return self.arrive();
        }
        self.failures += 1;
        self.sounded = 0;
        let next = (self.failures < MOST_FAILURES).then(|| self.instead(self.around.status.online())).flatten();
        match next {
            Some(at) => self.carry_on(at),
            None => self.give_up(&cur),
        }
    }

    /// Where the last block had got to.
    fn reached(&self) -> Option<f64> {
        let trail = lock(&self.shared.trail);
        let last = trail.marks.back().filter(|m| m.epoch == self.epoch || m.moving)?;
        Some(last.pos + if last.moving { (self.clock.saturating_sub(last.at)) as f64 / 1e9 } else { 0.0 })
    }

    fn instead(&self, online: bool) -> Option<usize> {
        let items = &self.line.items;
        let songs = self.around.songs();
        let has = |i: usize| songs.file(&items[i].song).is_some() && songs.allowed(&items[i].song);
        if self.gone && online {
            return self.after(next::skip);
        }
        next::instead(items.len(), self.at, self.line.repeat, online, has)
    }

    /// To another song without being asked.
    fn carry_on(&mut self, at: usize) {
        let failures = self.failures;
        self.go(at, 0.0, true);
        self.failures = failures;
        // There's nothing of the last one to fade.
        if self.to.is_some() {
            self.arrive();
        }
    }

    /// Rests on `cur`, which wouldn't play, for Play to try again. What's heard may still be the song before.
    fn give_up(&mut self, cur: &Deck) {
        self.playing = false;
        self.leaving = false;
        self.failures = 0;
        self.rest = self.stands(cur, self.when());
        self.put_down();
        self.fade.silence();
        self.arrive();
        let played = cur.played.load(SeqCst) as f64 / 1e9;
        self.ask(Spot { key: cur.item.key.clone(), at: self.rest, played });
        self.shared.say(News::GaveUp);
    }

    /// A song that's been out of sound this long is given up, however many bytes still trickle in.
    fn stalled(&mut self) {
        let long = self.dry.is_some_and(|d| d.elapsed() >= self.means.pace.limit(STALL));
        let Some(cur) = self.cur.clone().filter(|_| long && self.playing && self.sounding && !self.gave) else {
            return;
        };
        self.gave = true;
        let stream = !cur.is_file();
        log::info!("nothing to play for {} s, from a {}", STALL.as_secs(), if stream { "stream" } else { "file" });
        if stream && let Some(client) = &self.line.client {
            client.stream_broke();
        }
        // The status may take a moment to change: a stream that's stuck is reason enough.
        if let Some(at) = self.instead(!stream) {
            self.shared.say(News::Failed { key: cur.item.key.clone(), song: cur.item.song.clone(), why: Why::Stalled });
            self.carry_on(at);
        }
    }

    // Sound.

    /// Writes the next block, if it's time for one.
    fn tick(&mut self) {
        if !self.is_running() && !self.sounding {
            return;
        }
        if self.is_running() && self.out.is_live() && self.drained.is_none() {
            // Held up, and the output ran dry: go on from now rather than write into the past.
            if let Some(now) = self.out.now().filter(|now| *now > self.clock && self.clock > 0) {
                if self.quiet == 0.0 {
                    log::info!("the output ran dry by {} ms", (now - self.clock) / 1_000_000);
                }
                // A system output that's had nothing for seconds loses its sense of time.
                if now - self.clock > 1_000_000_000 {
                    self.shut();
                }
                self.clock = now + BUFFER.as_nanos() as u64 / 2;
            }
        }
        match self.block() {
            Made::Wait => std::thread::sleep(Duration::from_millis(1)),
            Made::Open(rate) => self.reopen(rate),
            Made::Block { rate, raw, out } => {
                self.drained = None;
                let secs = f64::from(raw.len() as u32 / 2) / f64::from(rate);
                let silent = !self.sounding || self.dry.is_some();
                self.quiet = if silent { self.quiet + secs } else { 0.0 };
                if !self.is_running() {
                    if silent {
                        return;
                    }
                    self.asleep = false;
                    self.out.sleep(false);
                    if let Some(now) = self.out.now() {
                        self.shift(now + BUFFER.as_nanos() as u64 / 2);
                    }
                }
                let at = self.clock;
                if self.shared.tapped.load(SeqCst) {
                    let block = Arc::new(Block { at, rate, data: raw });
                    let mut trail = lock(&self.shared.trail);
                    trail.tap.push_back(block);
                    while trail.tap.len() > TAP {
                        trail.tap.pop_front();
                    }
                }
                self.clock += (secs * 1e9).round() as u64;
                match self.out.write(Block { at, rate, data: out }) {
                    Ok(()) => self.reopens = 0,
                    Err(e) => {
                        log::warn!("the output broke: {e}");
                        self.shut();
                    }
                }
                // Enough silence behind the last sound that none of it's left in the output: the device can sleep.
                if self.quiet > BUFFER.as_secs_f64() + 0.1 {
                    self.out.sleep(true);
                    self.asleep = true;
                }
            }
        }
    }

    /// The block that's just been made is heard later than it thought.
    fn shift(&mut self, to: u64) {
        let Some(later) = to.checked_sub(self.clock) else { return };
        let mut trail = lock(&self.shared.trail);
        trail.marks.iter_mut().rev().take_while(|m| m.at >= self.clock).for_each(|m| m.at += later);
        self.clock = to;
    }

    fn shut(&mut self) {
        self.out.close();
        self.open = None;
        self.asleep = false;
        self.quiet = 0.0;
        if self.sounding && !self.leaving {
            self.rise.get_or_insert(fade::CUT);
        }
    }

    /// Opens the output at `rate`, once all it holds has been heard.
    fn reopen(&mut self, rate: u32) {
        if self.is_running() && self.out.is_live() {
            let drained = *self.drained.get_or_insert(self.clock + 40_000_000);
            if self.out.now().is_some_and(|now| now < drained) {
                return std::thread::sleep(Duration::from_millis(5));
            }
        }
        if self.reopen.is_some_and(|at| at > Instant::now()) {
            return std::thread::sleep(IDLE);
        }
        self.drained = None;
        let from = self.out.now().unwrap_or(0).max(self.clock);
        match self.out.open(rate, from) {
            Ok(()) => {
                self.clock = from;
                self.open = Some(rate);
                (self.asleep, self.quiet, self.reopen) = (false, 0.0, None);
            }
            Err(e) => {
                log::warn!("no sound can come out: {e}");
                self.open = None;
                self.reopens += 1;
                self.reopen = Some(Instant::now() + REOPEN);
                if self.reopens >= REOPENS {
                    self.reopens = 0;
                    self.playing = false;
                    self.leaving = false;
                    self.arrive();
                    self.shared.say(News::NoOutput);
                }
            }
        }
    }

    fn mark(&self, at: u64, pos: f64, moving: bool) {
        let cur = self.cur.as_ref();
        let items = &self.line.items;
        let key = cur.map(|d| d.item.key.as_str()).or_else(|| Some(items.get(self.at)?.key.as_str()));
        let mark = Mark {
            at,
            // Still on its way out, it isn't where it's been told to be.
            epoch: self.epoch - u64::from(self.leaving && (self.to.is_some() || self.seek.is_some())),
            serial: cur.map_or(0, |d| d.serial),
            // An emptied queue shows nothing, even while the last of it fades.
            key: key.filter(|_| !items.is_empty()).map(Into::into),
            pos,
            played: cur.map_or(0.0, |d| d.played.load(SeqCst) as f64 / 1e9),
            moving,
        };
        let mut trail = lock(&self.shared.trail);
        trail.marks.push_back(mark);
        while trail.marks.len() > 400 {
            trail.marks.pop_front();
        }
    }

    /// Where in `cur` it has got to by `when`, or where it's to start.
    fn stands(&self, cur: &Deck, when: u64) -> f64 {
        let trail = lock(&self.shared.trail);
        let last = trail.marks.iter().rev().find(|m| m.serial == cur.serial && m.epoch == self.epoch);
        last.map_or_else(
            || cur.starts(),
            |m| m.pos + if m.moving { when.saturating_sub(m.at) as f64 / 1e9 } else { 0.0 },
        )
    }

    /// Fills the block with silence from here.
    fn still(&mut self, want: usize) {
        let when = self.when();
        let pos = match &self.cur {
            None => self.rest,
            Some(cur) => self.stands(cur, when),
        };
        self.mark(when, pos, false);
        self.raw.resize(want * 2, 0.0);
        self.made.resize(want * 2, 0.0);
    }

    /// When the next frame of the block is heard.
    fn when(&self) -> u64 {
        self.clock + (self.raw.len() / 2) as u64 * 1_000_000_000 / u64::from(self.rate)
    }

    fn block(&mut self) -> Made {
        loop {
            let want = (self.rate / BLOCKS) as usize;
            let have = self.raw.len() / 2;
            if have >= want {
                break;
            }
            let Some(deck) = self.cur.clone().filter(|_| self.sounding) else {
                self.still(want);
                break;
            };
            if self.need > 0.0 && (deck.dead().is_some() || deck.has(self.need)) {
                self.need = 0.0;
            }
            let piece = if self.need > 0.0 { None } else { deck.take() };
            let Some(mut p) = piece else {
                if self.need == 0.0 {
                    if let Some(why) = deck.dead() {
                        self.failed(why);
                        continue;
                    }
                    if deck.ended() {
                        if deck.is_empty() {
                            self.failed(Why::Broken("there's no sound in it".into()))
                        } else {
                            self.over()
                        }
                        continue;
                    }
                }
                if self.leaving && (self.out.is_live() || self.is_dry()) {
                    // Nothing left to fade.
                    self.arrive();
                    continue;
                }
                if let Some(s) = &deck.stream {
                    s.stream.need(true);
                }
                if !self.out.is_live() {
                    self.dry.get_or_insert_with(Instant::now);
                    return Made::Wait;
                }
                if self.dry.is_none() {
                    self.dry = Some(Instant::now());
                    if self.need == 0.0 {
                        self.need = if deck.played.load(SeqCst) == 0 { START } else { AGAIN };
                    }
                }
                self.rise.get_or_insert(fade::CUT);
                self.fade.silence();
                self.still(want);
                break;
            };
            // From silence, the output takes the song's own rate. That means opening it again, so never between songs.
            if self.open.is_none() || (self.rise.is_some() && self.open != Some(p.rate)) {
                let rate = p.rate;
                deck.put_back(p);
                if have == 0 {
                    return Made::Open(rate);
                }
                self.still(want);
                break;
            }
            if p.rate != self.rate {
                if have > 0 {
                    // A short block: the next one's at the new rate.
                    deck.put_back(p);
                    break;
                }
                self.rate = p.rate;
                deck.put_back(p);
                continue;
            }
            if self.dry.take().is_some()
                && let Some(s) = &deck.stream
            {
                s.stream.need(false);
            }
            if let Some(secs) = self.rise.take() {
                self.fade.rise(secs);
            }
            self.mark(self.when(), p.pos, true);
            let tail = (fade::CUT * p.rate as f32) as usize * 2;
            let n = ((want - have) * 2).min(p.left());
            if self.out.is_live() && p.left() - n < tail && deck.is_dry() {
                p.doomed = true;
            }
            let done = self.mix(&p, n, tail);
            p.off += done;
            let secs = (done / 2) as f64 / f64::from(p.rate);
            p.pos += secs;
            deck.played.fetch_add((secs * 1e9) as u64, SeqCst);
            self.sounded += done as u64 / 2;
            if self.sounded > u64::from(p.rate) / 2 {
                self.failures = 0;
            }
            if p.left() > 0 {
                deck.put_back(p);
            } else if p.doomed {
                self.rise.get_or_insert(fade::CUT);
            }
            if self.leaving && self.fade.silent() {
                self.arrive();
            }
        }
        Made::Block { rate: self.rate, raw: std::mem::take(&mut self.raw), out: std::mem::take(&mut self.made) }
    }

    /// Adds `n` samples of `p` at the volume they should have. Fewer, if a fade's got to its end.
    fn mix(&mut self, p: &super::deck::Piece, n: usize, tail: usize) -> usize {
        let glide = 1.0 / (GLIDE * p.rate as f32);
        let mut done = 0;
        for f in p.data[p.off..p.off + n].as_chunks::<2>().0 {
            if self.gain != self.gain_to {
                let by = (self.gain_to - self.gain).clamp(-glide, glide);
                self.gain = if (self.gain_to - self.gain).abs() <= glide { self.gain_to } else { self.gain + by };
            }
            let mut v = self.fade.next(p.rate) * self.gain;
            let left = p.left() - done;
            if p.doomed && left < tail {
                v *= (left as f32 / tail as f32).powi(2);
            }
            self.raw.extend(f);
            self.made.extend([f[0] * v, f[1] * v]);
            done += 2;
            if self.leaving && self.fade.silent() {
                break;
            }
        }
        done
    }

    // What everybody sees.

    fn publish(&mut self) {
        let heard = self.shared.heard();
        let key = heard.as_ref().map(|h| h.1.key.clone());
        let item = key.as_ref().and_then(|k| self.place(k)).map(|i| &self.line.items[i]);
        let deck = self.cur.as_ref().filter(|d| Some(&d.item.key) == key.as_ref());
        let item = item.or(deck.map(|d| &d.item));
        let serial = deck.map_or(0, |d| d.serial);
        if serial != self.length.0 || self.length.2.is_none_or(|t| t.elapsed() > Duration::from_millis(500)) {
            self.length = (serial, deck.and_then(|d| d.length()), Some(Instant::now()));
        }
        let now = Now {
            song: item.map(|i| i.song.clone()),
            length: self.length.1.or_else(|| item.map(|i| f64::from(i.secs)).filter(|s| *s > 0.0)),
            key,
            playing: self.playing,
            waiting: self.playing && (self.dry.is_some() || self.need > 0.0),
            steps: None,
        };
        // Each playing of a song is news once, when it's first heard.
        let news = heard.filter(|h| h.0 != 0 && h.0 != self.shown).zip(now.song.clone());
        self.shared.now.send_if_modified(|was| {
            let changed = *was != now;
            *was = now;
            changed
        });
        if let Some(((serial, spot), song)) = news {
            self.shown = serial;
            self.shared.say(News::Started { key: spot.key, song });
        }
        if let Some(news) = self.stopped.take() {
            self.shared.say(news);
        }
    }
}

fn item_is_long(item: &Item) -> bool {
    item.secs == 0 || item.secs >= SHORT
}
