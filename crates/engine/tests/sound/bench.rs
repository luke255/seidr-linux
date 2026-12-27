//! What the tests play on: an engine with nobody's server but ours, and an output that keeps every sample.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use seidr_core::server::{AccountId, Login};
use seidr_engine::http::Limits;
use seidr_engine::session::Who;
use seidr_engine::sound::testing::{Paper, Taken};
use seidr_engine::sound::{Block, Ear, How, Item, Line, News, Output, Player, Songs, Sound, Spot};
use seidr_engine::testing::FakeKeys;
use seidr_engine::{Dirs, Engine, Pace, Setup};

use crate::server;
use crate::signal::*;

/// Where the made-up songs are: made once, and kept between runs.
pub fn files() -> PathBuf {
    static MADE: OnceLock<PathBuf> = OnceLock::new();
    let make = || {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("songs");
        std::fs::create_dir_all(&dir).unwrap();
        exact(&dir, "s48", 48000, 16, &SHORT48);
        exact(&dir, "s96", 96000, 24, &SHORT48);
        once(&dir, "broken.flac", |out| {
            std::fs::write(out, "this isn't music, whatever its name says ".repeat(100)).unwrap();
        });
        let parts = [(0.0, 2.0), (2.0, 1.5), (3.5, 2.0)];
        let kinds: [(&str, &[&str], u32); 4] = [
            ("mp3", &["-b:a", "256k"], 44100),
            ("opus", &["-c:a", "libopus", "-b:a", "192k"], 48000),
            ("m4a", &["-c:a", "aac", "-b:a", "256k"], 44100),
            ("ogg", &["-c:a", "libvorbis", "-q:a", "8"], 44100),
        ];
        for (kind, args, rate) in kinds {
            for (i, (from, secs)) in parts.into_iter().enumerate() {
                toned(&dir, &format!("q_{i}.{kind}"), rate, 2, from, secs, args);
            }
        }
        toned(&dir, "bare.mp3", 44100, 2, 0.0, 20.0, &["-b:a", "192k", "-write_xing", "0"]);
        toned(&dir, "tone.flac", 44100, 2, 0.0, 12.0, &[]);
        toned(&dir, "after.flac", 44100, 2, 12.0, 2.0, &[]);
        dir
    };
    MADE.get_or_init(make).clone()
}

/// `file/x.flac` is downloaded, and anything else comes from the server. `no/x.flac` isn't allowed.
pub struct Files(pub PathBuf);

impl Songs for Files {
    fn file(&self, song: &str) -> Option<PathBuf> {
        song.strip_prefix("file/").map(|f| self.0.join(f)).filter(|f| f.exists())
    }

    fn allowed(&self, song: &str) -> bool {
        !song.starts_with("no/")
    }
}

pub type Told = Arc<Mutex<Vec<(Instant, News)>>>;

pub struct Bench {
    pub engine: Engine,
    pub sound: Arc<Sound>,
    pub log: server::Log,
    pub down: Arc<AtomicBool>,
    pub told: Told,
    pub line: Mutex<Line>,
    pub home: Arc<tempfile::TempDir>,
    pub who: Who,
}

impl Bench {
    pub fn new(output: Option<Box<dyn Output>>, dir: PathBuf, pace: u32) -> Bench {
        Bench::at(output, dir, pace, Arc::new(tempfile::tempdir().unwrap()))
    }

    pub fn at(output: Option<Box<dyn Output>>, dir: PathBuf, pace: u32, home: Arc<tempfile::TempDir>) -> Bench {
        gst::init().unwrap();
        let (port, log, down) = server::start(dir.clone());
        let dirs = Dirs { data: home.path().join("data"), cache: home.path().join("cache") };
        let limits = Limits { connect: Duration::from_secs(2), ..Limits::default() };
        let engine =
            Engine::start(Setup { output, limits, pace: Pace(pace), ..Setup::new(dirs, "test", FakeKeys::open()) })
                .unwrap();
        let login = Login::new(format!("http://127.0.0.1:{port}"), "alice", "seidr");
        let who = Who::account(AccountId::new("main", "alice"), login);
        engine.sit(who.clone());
        let sound = engine.sound.clone();
        sound.set_songs(Arc::new(Files(dir.clone())));
        let told = Told::default();
        let (mut news, put) = (sound.news(), told.clone());
        std::thread::spawn(move || {
            while let Ok(n) = news.blocking_recv() {
                put.lock().unwrap().push((Instant::now(), n));
            }
        });
        Bench { engine, sound, log, down, told, line: Mutex::default(), home, who }
    }

    /// Each song's key is its place in this list, counting from 1.
    pub fn line(&self, songs: &[&str]) -> Line {
        let item = |(i, s): (usize, &&str)| Item { key: (i + 1).to_string(), song: (*s).into(), ..Item::default() };
        self.of(songs.iter().enumerate().map(item).collect())
    }

    pub fn of(&self, items: Vec<Item>) -> Line {
        Line { items: items.into(), client: self.engine.client().ok(), ..Line::default() }
    }

    pub fn load(&self, line: Line, at: usize, from: f64, play: bool) {
        *self.line.lock().unwrap() = line.clone();
        self.sound.load(line, at, from, play);
    }

    pub fn play(&self, songs: &[&str]) {
        self.load(self.line(songs), 0, 0.0, true);
    }

    pub fn told(&self) -> Vec<News> {
        self.told.lock().unwrap().iter().map(|n| n.1.clone()).collect()
    }

    pub fn has(&self, news: &News) -> bool {
        self.told().contains(news)
    }

    /// The keys of the songs that have been heard, in order.
    pub fn started(&self) -> Vec<String> {
        self.told()
            .into_iter()
            .filter_map(|n| if let News::Started { key, .. } = n { Some(key) } else { None })
            .collect()
    }

    pub fn spot(&self) -> Spot {
        self.sound.spot().expect("somewhere")
    }

    pub fn until(&self, what: &str, mut is: impl FnMut() -> bool) {
        let t = Instant::now();
        while !is() {
            if t.elapsed() > Duration::from_secs(60) {
                panic!(
                    "never happened: {what}. {:?} {:?} {:?}",
                    self.sound.spot(),
                    self.sound.now().borrow(),
                    self.told()
                );
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    pub fn asked(&self) -> Vec<String> {
        self.log.lock().unwrap().iter().map(|l| l.1.clone()).collect()
    }
}

/// A bench with an output that has no clock.
pub struct Desk {
    pub b: Bench,
    pub paper: Paper,
}

impl std::ops::Deref for Desk {
    type Target = Bench;
    fn deref(&self) -> &Bench {
        &self.b
    }
}

impl Drop for Desk {
    /// Whatever's waiting to write is let go.
    fn drop(&mut self) {
        self.paper.run();
    }
}

impl Desk {
    pub fn new() -> Desk {
        Desk::paced(1)
    }

    pub fn paced(pace: u32) -> Desk {
        let paper = Paper::default();
        Desk { b: Bench::new(Some(paper.pen()), files(), pace), paper }
    }

    /// Stops the clock at `secs`, does `what`, and goes on.
    pub fn then(&self, secs: f64, what: impl FnOnce(&Sound)) {
        assert!(self.paper.run_to(secs), "never got to {secs}: {:?} {:?}", self.sound.spot(), self.told());
        what(&self.sound);
    }

    /// Runs to the end of the queue, and says what was heard.
    pub fn end(&self) -> Taken {
        self.paper.run();
        self.until("the end", || self.has(&News::Ended));
        // It's said while the last of it is still being written.
        self.quiet()
    }

    /// Quits, and gives back its folder for another to start in.
    pub fn close(self) -> Arc<tempfile::TempDir> {
        self.home.clone()
    }

    /// Runs until it's paused and asleep.
    pub fn quiet(&self) -> Taken {
        self.paper.run();
        self.until("quiet", || self.paper.is_asleep() && !self.sound.now().borrow().playing);
        self.paper.taken()
    }
}

pub const FADE: How = How::Fade;

/// An output that keeps real time, as a sound card does, and holds 100 ms. It says when it was opened, and at what rate.
#[derive(Clone, Default)]
pub struct Ticker(Arc<Ticked>);

#[derive(Default)]
struct Ticked {
    /// When it was opened, and the time it was then.
    since: Mutex<Option<(Instant, u64)>>,
    pub rates: Mutex<Vec<u32>>,
}

impl Ticker {
    pub fn rates(&self) -> Vec<u32> {
        self.0.rates.lock().unwrap().clone()
    }
}

impl Output for Ticker {
    fn open(&mut self, rate: u32, at: u64) -> Result<(), String> {
        *self.0.since.lock().unwrap() = Some((Instant::now(), at));
        self.0.rates.lock().unwrap().push(rate);
        Ok(())
    }

    fn close(&mut self) {
        *self.0.since.lock().unwrap() = None;
    }

    fn write(&mut self, block: Block) -> Result<(), String> {
        while self.now().is_some_and(|now| block.at > now + 100_000_000) {
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }

    fn sleep(&mut self, _: bool) {}

    fn now(&self) -> Option<u64> {
        self.0.heard()
    }

    fn ear(&self) -> Arc<dyn Ear> {
        self.0.clone()
    }
}

impl Ear for Ticked {
    fn heard(&self) -> Option<u64> {
        self.since.lock().unwrap().map(|(t, at)| at + t.elapsed().as_nanos() as u64)
    }
}
