//! Playing music. [`Player`] is what the rest of the app sees; [`Sound`] is the one that plays it on this computer.
//!
//! The queue belongs to whoever drives the player: it hands over a [`Line`], in order, and a new one after every edit.
//! The player finds its own place in it by key, so an edit never interrupts the song that's playing, and it alone decides
//! when songs change: gapless, on its own thread. What it does by itself it says in [`News`].
//!
//! How it's made and why: `docs/ENGINE.md`, "Playing"; the measurements behind it: `docs/prototypes/audio.md`.

mod deck;
pub mod evenly;
mod kept;
mod mixer;
mod output;
pub mod outputs;
pub mod quality;
mod source;
mod stream;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

pub use kept::Kept;
pub use output::{Block, Ear, Output, Sink, System, pulse};
use seidr_core::queue::Entry;
use seidr_core::sound::fade;
pub use seidr_core::sound::next::Repeat;
use tokio::sync::{broadcast, watch};

use crate::db::{Prefs, Store};
use crate::lock;
use crate::server::Client;
use crate::status::ServerStatus;
use mixer::{Cmd, Mixer, Shared};
use stream::{Means, Speed, Trouble};

/// Per device, off until it's switched on.
const FOR_OTHERS: &str = "pause_for_others";

/// One place in the queue.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    /// `<song id>|<something unique>`: the same song can be in twice.
    pub key: String,
    pub song: String,
    pub album: Option<String>,
    /// ReplayGain, in dB.
    pub track_gain: Option<f32>,
    pub album_gain: Option<f32>,
    /// About how long it is, in seconds; 0 if nobody knows.
    pub secs: u32,
}

/// The queue as it's to be played, in order: shuffling is done before it gets here.
#[derive(Clone, Default)]
pub struct Line {
    pub items: Arc<[Item]>,
    /// The same as another device is told of them.
    pub entries: Arc<[Entry]>,
    pub repeat: Repeat,
    /// Only for another device's button: the order's in the list already.
    pub shuffle: bool,
    /// Whose music it is, for as long as this queue lasts. Without one only files play.
    pub client: Option<Arc<Client>>,
}

/// How to pause or play.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum How {
    /// As a person does.
    Fade,
    /// As the app itself does: at once.
    Now,
    /// Over this long: a sleep timer, or a story over the music.
    Over(Duration),
}

impl How {
    fn secs(self, fade: f32) -> f32 {
        match self {
            How::Fade => fade,
            How::Now => fade::CUT,
            How::Over(d) => d.as_secs_f32().max(fade::CUT),
        }
    }
}

/// What's playing, for whoever shows it. It says what's wanted at once, before any fade.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Now {
    pub key: Option<String>,
    pub song: Option<String>,
    /// Playing, or about to be. A pause shows from the moment it's asked for.
    pub playing: bool,
    /// It should be playing, but there's no sound yet.
    pub waiting: bool,
    /// The song's length in seconds, the file's own if it says.
    pub length: Option<f64>,
    /// Another device's volume. None for this computer, which has [`Player::volume`], and one that has none to set.
    pub steps: Option<Steps>,
}

/// A volume in the steps of the device it's of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Steps {
    pub level: i32,
    /// Never 0.
    pub max: i32,
    /// It can't be set, only nudged ([`Player::press_volume`]), and `level` may be a stand-in.
    pub only: bool,
}

/// Where it is, at the moment it's asked.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub key: String,
    /// Seconds into the song.
    pub at: f64,
    /// Seconds of it really heard since it started, for counting plays: a seek adds nothing, and a pause loses nothing.
    pub played: f64,
}

/// Why a song didn't play.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// Not on the kid's list, or clean mode's.
    NotApproved,
    Offline,
    /// The server was there when it began.
    Unreachable(String),
    /// Out of sound for ten seconds.
    Stalled,
    /// The song itself.
    Broken(String),
}

impl fmt::Display for Why {
    /// For the log.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Why::NotApproved => f.write_str("Not approved"),
            Why::Offline => f.write_str("Offline and not downloaded"),
            Why::Unreachable(e) | Why::Broken(e) => f.write_str(e),
            Why::Stalled => f.write_str("it stalled"),
        }
    }
}

impl From<Trouble> for Why {
    fn from(t: Trouble) -> Why {
        if t.reach { Why::Unreachable(t.what) } else { Why::Broken(t.what) }
    }
}

/// What the player did by itself, or has just been heard to do.
#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// The first of a song's been heard: once for each time it's played, so again for repeat one, but not for a seek.
    Started { key: String, song: String },
    /// A jump within the song: MPRIS wants to be told.
    Seeked { key: String, at: f64 },
    /// It won't play. What it does about it follows: `Started` for another, or `GaveUp`.
    Failed { key: String, song: String, why: Why },
    /// Paused, with nothing left worth trying.
    GaveUp,
    /// The end of the queue. Play starts the last song again.
    Ended,
    /// As [`Player::pause_at_end`] asked: the next song's ready, paused at its start.
    PausedAtEnd,
    /// Paused, as the headphones or whatever it played through went away.
    Unplugged,
    /// Paused, as another app started playing.
    OtherApp,
    /// Paused: the system's sound can't be reached.
    NoOutput,
}

/// Sound as it was decoded, before any volume.
#[derive(Clone, Debug)]
pub struct Heard {
    pub rate: u32,
    /// Left, right, left, right. The last pair is what's being heard now.
    pub samples: Vec<f32>,
    /// On a clock that only this player keeps, for telling two answers apart.
    pub at: Duration,
    /// How much more is ready to be heard.
    pub ahead: Duration,
}

/// Whatever plays music: this computer, or something that drives another one, a Cast speaker or someone's shared queue.
/// Nothing here waits.
pub trait Player: Send + Sync {
    /// Another queue, from `at`, `from` seconds in. Paused, nothing's opened until it's played.
    fn load(&self, line: Line, at: usize, from: f64, play: bool);
    /// The queue's been changed around what's playing, which carries on. An empty one stops it.
    fn line(&self, line: Line);
    /// To another song in the line. `play`: None leaves it as it was, playing or paused.
    fn jump(&self, key: &str, from: f64, play: Option<bool>);
    /// The Next button: it always plays, and does nothing at the end of the queue.
    fn next(&self);
    fn play(&self, how: How);
    /// It shows as paused at once.
    fn pause(&self, how: How);
    fn seek(&self, to: f64);
    /// Pauses when the song that's playing then ends, before anything of the next is heard. Once.
    fn pause_at_end(&self, on: bool);
    fn now(&self) -> watch::Receiver<Now>;
    fn spot(&self) -> Option<Spot>;
    fn news(&self) -> broadcast::Receiver<News>;
    /// The volume the user's set, from 0 to 1. None while there's nothing to ask.
    fn volume(&self) -> Option<f64>;
    fn set_volume(&self, to: f64);
    /// The last `frames` heard, for the visualiser ([`Sound::tap`]). None if this player can't say.
    fn audible(&self, frames: usize) -> Option<Heard>;
    /// It's this computer that makes the sound, which is all that the visualiser can draw.
    fn is_here(&self) -> bool {
        false
    }

    // What only a player on another device does.

    /// One step up or down.
    fn press_volume(&self, _up: bool) {}
    /// The Previous button, where the device has its own rule for it. False: it hasn't.
    fn previous(&self) -> bool {
        false
    }
    /// The queue as it's known here is only the part around the current song.
    fn sees_part(&self) -> bool {
        false
    }
    /// Shuffles, or undoes it. False: the queue's to be given to it in its new order.
    fn shuffles(&self, _on: bool) -> bool {
        false
    }
    /// Its queue as it really is, if it couldn't be told of the last change.
    fn theirs(&self) -> Option<Theirs> {
        None
    }
    /// It hasn't done all it was asked yet, so its queue as it's known here may be an old one.
    fn is_behind(&self) -> bool {
        false
    }
}

/// Another device's queue, as it said it is.
#[derive(Clone, Debug, Default)]
pub struct Theirs {
    pub entries: Arc<[Entry]>,
    pub at: i32,
    /// None: not known since it was last changed here.
    pub shuffle: Option<bool>,
    pub repeat: Repeat,
}

/// What's known about songs that isn't on the server. Asked each time one's opened, from the mixer's thread, so it has to
/// answer from memory.
pub trait Songs: Send + Sync {
    /// The downloaded file, if it's there.
    fn file(&self, song: &str) -> Option<PathBuf>;
    /// Whether a kid's list, or clean mode, lets it play.
    fn allowed(&self, song: &str) -> bool;
    /// Whether it may be in the queue at all: clean mode only hides songs, till it's off again.
    fn may_have(&self, song: &str) -> bool {
        self.allowed(song)
    }
}

/// Nothing's downloaded and anything goes, until something knows better.
struct NoSongs;

impl Songs for NoSongs {
    fn file(&self, _song: &str) -> Option<PathBuf> {
        None
    }

    fn allowed(&self, _song: &str) -> bool {
        true
    }
}

/// What the mixer asks of the rest of the engine.
struct Surroundings {
    status: Arc<ServerStatus>,
    quality: Arc<quality::Quality>,
    songs: RwLock<Arc<dyn Songs>>,
    even_out: AtomicBool,
}

impl Surroundings {
    fn songs(&self) -> Arc<dyn Songs> {
        self.songs.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    fn even_out(&self) -> bool {
        self.even_out.load(SeqCst)
    }
}

/// This computer's player.
pub struct Sound {
    orders: Sender<Cmd>,
    shared: Arc<Shared>,
    around: Arc<Surroundings>,
    outputs: Mutex<Option<outputs::Watch>>,
    output_kind: watch::Sender<outputs::Kind>,
    pause_for_others: Arc<AtomicBool>,
    prefs: Prefs,
    pub quality: Arc<quality::Quality>,
    system: Around,
}

/// What another player beside this one needs too.
#[derive(Clone)]
struct Around {
    worker: crate::Worker,
    speed: Arc<Speed>,
    pace: crate::Pace,
    app_id: String,
}

/// What it's started with.
pub(crate) struct Start {
    pub worker: crate::Worker,
    pub status: Arc<ServerStatus>,
    pub quality: Arc<quality::Quality>,
    pub prefs: Prefs,
    pub speed: Arc<Speed>,
    /// Where streams are kept.
    pub streams: PathBuf,
    pub pace: crate::Pace,
    pub app_id: String,
    /// In a test, what it plays into.
    pub output: Option<Box<dyn Output>>,
}

impl Sound {
    /// Nothing's touched, GStreamer included, until something's played.
    pub(crate) fn start(with: Start) -> Arc<Sound> {
        let Start { worker, status, quality, prefs, speed, streams, pace, app_id, output } = with;
        let around =
            Arc::new(Surroundings { status, quality, songs: RwLock::new(Arc::new(NoSongs)), even_out: false.into() });
        let others = Arc::new((prefs.get(Store::Device, FOR_OTHERS).as_deref() == Some("true")).into());
        Sound::run(Around { worker, speed, pace, app_id }, around, prefs, others, Some(streams), output)
    }

    /// Another player on this computer, for something that isn't the queue: the same songs by the same rules and
    /// settings, on a stream of its own that nothing else follows. It ends when it's let go of.
    pub(crate) fn beside(&self, output: Option<Box<dyn Output>>) -> Arc<Sound> {
        let others = self.pause_for_others.clone();
        Sound::run(self.system.clone(), self.around.clone(), self.prefs.clone(), others, None, output)
    }

    fn run(
        system: Around,
        around: Arc<Surroundings>,
        prefs: Prefs,
        pause_for_others: Arc<AtomicBool>,
        streams: Option<PathBuf>,
        output: Option<Box<dyn Output>>,
    ) -> Arc<Sound> {
        // Which stream at the sound server is ours.
        let tag = crate::random_hex(8);
        let real = output.is_none();
        let output = output.unwrap_or_else(|| Box::new(System::new(pulse(&system.app_id, &tag))));
        let shared = Arc::new(Shared::new(output.ear()));
        let (orders, inbox) = mpsc::channel();
        let sound = Arc::new(Sound {
            orders,
            shared: shared.clone(),
            quality: around.quality.clone(),
            around: around.clone(),
            outputs: Mutex::default(),
            output_kind: watch::Sender::default(),
            pause_for_others,
            prefs,
            system: system.clone(),
        });
        let here = Arc::downgrade(&sound);
        let run = move || {
            let Ok(first) = inbox.recv() else { return };
            if let Err(e) = gst::init() {
                log::error!("no GStreamer: {e}");
                let _ = shared.news.send(News::NoOutput);
                return;
            }
            if real && let Some(s) = here.upgrade() {
                let watch =
                    outputs::Watch::start(&tag, s.orders.clone(), s.pause_for_others.clone(), s.output_kind.clone());
                *lock(&s.outputs) = watch;
            }
            let Around { worker, speed, pace, .. } = system;
            let means = Means { worker, kept: streams.and_then(Kept::open), speed, pace };
            Mixer::new(means, around, shared, output).run(first, &inbox);
        };
        if let Err(e) = std::thread::Builder::new().name("seidr-mixer".into()).spawn(run) {
            log::error!("no thread to play on: {e}");
        }
        sound
    }

    /// Silent for good, whoever still holds it.
    pub(crate) fn quit(&self) {
        self.order(Cmd::Quit);
    }

    pub(crate) fn songs(&self) -> Arc<dyn Songs> {
        self.around.songs()
    }

    fn order(&self, order: Cmd) {
        let _ = self.orders.send(order);
    }

    /// Who knows what's downloaded and what's allowed. Both are asked whenever a song's opened; a change of rules for
    /// the song that's playing is for the queue to act on.
    pub fn set_songs(&self, songs: Arc<dyn Songs>) {
        *self.around.songs.write().unwrap_or_else(std::sync::PoisonError::into_inner) = songs;
    }

    /// Whether ReplayGain is applied. [`evenly::Evenly`] says when.
    pub(crate) fn set_even_out(&self, on: bool) {
        if self.around.even_out.swap(on, SeqCst) != on {
            self.order(Cmd::Levels);
        }
    }

    /// Whether what's heard is kept for [`Player::audible`]: only while the visualiser's in sight.
    pub fn tap(&self, on: bool) {
        self.shared.tap(on);
    }

    /// Headphones or Bluetooth, for whoever's told where the music comes out. None: this computer's own speaker.
    pub fn output_kind(&self) -> watch::Receiver<Option<&'static str>> {
        self.output_kind.subscribe()
    }

    /// Whether to pause when another app starts playing.
    pub fn set_pause_for_others(&self, on: bool) {
        self.prefs.set(Store::Device, FOR_OTHERS, on.then_some("true"));
        self.pause_for_others.store(on, SeqCst);
    }

    pub fn pauses_for_others(&self) -> bool {
        self.pause_for_others.load(SeqCst)
    }

    #[cfg(any(test, feature = "testing"))]
    pub fn nap(&self, long: Duration) {
        self.order(Cmd::Nap(long));
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        self.quit();
    }
}

impl Player for Sound {
    fn is_here(&self) -> bool {
        true
    }

    fn load(&self, line: Line, at: usize, from: f64, play: bool) {
        self.order(Cmd::Load { line, at, from, play });
    }

    fn line(&self, line: Line) {
        self.order(Cmd::Line(line));
    }

    fn jump(&self, key: &str, from: f64, play: Option<bool>) {
        self.order(Cmd::Jump { key: key.to_owned(), from, play });
    }

    fn next(&self) {
        self.order(Cmd::Next);
    }

    fn play(&self, how: How) {
        self.order(Cmd::Play(how.secs(fade::PLAY)));
    }

    fn pause(&self, how: How) {
        self.order(Cmd::Pause(how.secs(fade::PAUSE)));
    }

    fn seek(&self, to: f64) {
        self.order(Cmd::Seek(to));
    }

    fn pause_at_end(&self, on: bool) {
        self.order(Cmd::PauseAtEnd(on));
    }

    fn now(&self) -> watch::Receiver<Now> {
        self.shared.now.subscribe()
    }

    fn spot(&self) -> Option<Spot> {
        self.shared.spot()
    }

    fn news(&self) -> broadcast::Receiver<News> {
        self.shared.news.subscribe()
    }

    fn volume(&self) -> Option<f64> {
        self.shared.ear.volume()
    }

    fn set_volume(&self, to: f64) {
        self.shared.ear.set_volume(to);
    }

    fn audible(&self, frames: usize) -> Option<Heard> {
        self.shared.audible(frames)
    }
}
