//! A song on its way from the server. It's fetched on the engine's runtime with our own HTTP client, so certificates,
//! redirects and what may be logged are as everywhere else, and read by GStreamer from a thread of its own.
//!
//! A break is mended by asking for the rest. The reader hears of trouble only once it's out of sound, so a server that's
//! back in time is never noticed.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use bytes::Bytes;
use seidr_core::server::{Error, Signed};
use tokio::sync::Notify;
use tokio::time::{Instant, sleep, timeout};

use super::kept::{Kept, Ranges, Song};
use crate::http::Reply;
use crate::server::Client;
use crate::{Task, Worker, lock};

/// How far past the reader to fetch, for the song that's playing: about this many seconds of it.
const AHEAD: u64 = 50;
/// The same for one that's only being got ready, which reads no further than it decodes.
const LITTLE: u64 = 256 * 1024;
const LEAST: u64 = 2 * 1024 * 1024;
/// A gap this short is read through rather than asked for afresh.
const NEAR: u64 = 512 * 1024;
/// Kept behind the reader in memory, when it can't go on the disk.
const BEHIND: u64 = 4 * 1024 * 1024;
/// Far enough ahead, the connection is let go after this rather than hold up the server.
const IDLE: Duration = Duration::from_secs(20);
const SIZE_CHECK: Duration = Duration::from_secs(2);
const TRIES: u32 = 3;
const RETRY: Duration = Duration::from_millis(500);
const SLOW_RETRY: Duration = Duration::from_secs(3);

/// Why a song can't be had. `reach`: the server's to blame rather than the song.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trouble {
    pub reach: bool,
    pub what: String,
}

impl Trouble {
    fn song(what: impl Into<String>) -> Trouble {
        Trouble { reach: false, what: what.into() }
    }
}

impl From<Error> for Trouble {
    fn from(e: Error) -> Trouble {
        Trouble { reach: e.out_of_reach(), what: e.to_string() }
    }
}

/// How it can be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// From any byte.
    Anywhere,
    /// From the start, once: it's converted while it's sent.
    Once,
}

pub enum Read {
    Data(Vec<u8>),
    End,
    Stopped,
    Failed(Trouble),
}

/// How fast songs have been arriving lately, for Save data.
#[derive(Default)]
pub struct Speed(Mutex<Option<f64>>);

impl Speed {
    /// Bits a second, None before anything's been measured.
    pub fn now(&self) -> Option<u64> {
        lock(&self.0).map(|s| s as u64)
    }

    pub(crate) fn heard(&self, bytes: u64, took: Duration) {
        let took = took.as_secs_f64();
        if took < 0.05 || bytes < 64 * 1024 {
            return;
        }
        let now = bytes as f64 * 8.0 / took;
        let mut speed = lock(&self.0);
        // The more it's heard of, the more it counts.
        let weight = (bytes as f64 / (2.0 * 1024.0 * 1024.0)).clamp(0.1, 0.8);
        *speed = Some(speed.map_or(now, |was| was + (now - was) * weight));
    }
}

enum Store {
    Disk(Song),
    Memory(BTreeMap<u64, Bytes>, Ranges),
}

impl Store {
    fn ranges(&self) -> Ranges {
        match self {
            Store::Disk(s) => s.have(),
            Store::Memory(_, r) => r.clone(),
        }
    }

    /// Up to `most` bytes from `at`.
    fn read(&self, at: u64, most: usize) -> std::io::Result<Option<Vec<u8>>> {
        match self {
            Store::Disk(s) => s.read(at, most),
            Store::Memory(all, have) => {
                let end = have.end(at).min(at + most as u64);
                let mut out = Vec::with_capacity((end - at) as usize);
                let first = all.range(..=at).next_back().map_or(at, |(k, _)| *k);
                for (from, piece) in all.range(first..end) {
                    let here = at + out.len() as u64;
                    let to = (from + piece.len() as u64).min(end);
                    if *from <= here && to > here {
                        out.extend_from_slice(&piece[(here - from) as usize..(to - from) as usize]);
                    }
                }
                Ok((!out.is_empty()).then_some(out))
            }
        }
    }

    /// Without ever keeping more than it should in memory.
    fn write(&mut self, at: u64, bytes: Bytes, reader: u64) {
        if let Store::Disk(s) = self {
            match s.write(at, &bytes) {
                Ok(()) => return,
                // The network will do.
                Err(e) => {
                    log::warn!("a stream can't be kept any more: {e}");
                    *self = Store::Memory(BTreeMap::new(), Ranges::default());
                }
            }
        }
        let Store::Memory(all, have) = self else { return };
        if have.end(at) >= at + bytes.len() as u64 {
            return;
        }
        all.insert(at, bytes);
        let far = |from: u64, len: u64| from + len + BEHIND < reader || from > reader + 64 * LEAST;
        if all.iter().next().is_some_and(|(k, v)| far(*k, v.len() as u64)) {
            all.retain(|k, v| !far(*k, v.len() as u64));
        }
        have.clear();
        for (k, v) in all.iter() {
            have.add(*k, k + v.len() as u64);
        }
    }
}

struct Inside {
    store: Store,
    size: Option<u64>,
    shape: Option<Shape>,
    /// The next byte the reader wants.
    reader: u64,
    /// It's the song that's playing.
    playing: bool,
    /// It's out of sound: say so if there's trouble.
    needed: bool,
    trouble: Option<Trouble>,
    closed: bool,
}

pub struct Stream {
    inside: Mutex<Inside>,
    came: Condvar,
    poke: Notify,
    secs: u32,
}

/// What to ask for.
pub enum What {
    Original,
    Mp3 { kbps: u32, from: u64 },
}

/// What every stream needs of the engine.
pub struct Means {
    pub worker: Worker,
    pub kept: Option<Arc<Kept>>,
    pub speed: Arc<Speed>,
    /// Waits are this much shorter, for tests.
    pub pace: crate::Pace,
}

/// Goes on fetching for as long as this lives.
pub struct Open {
    pub stream: Arc<Stream>,
    _task: Task<()>,
}

impl Open {
    /// Whoever's reading stops.
    pub fn close(&self) {
        self.stream.change(|i| i.closed = true);
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.close();
    }
}

impl Stream {
    /// `secs`: about how long the song is, 0 if nobody knows.
    pub fn open(means: &Means, client: Arc<Client>, song: &str, secs: u32, what: What) -> Open {
        let stream = Arc::new(Stream {
            inside: Mutex::new(Inside {
                store: Store::Memory(BTreeMap::new(), Ranges::default()),
                size: None,
                shape: None,
                reader: 0,
                playing: false,
                needed: false,
                trouble: None,
                closed: false,
            }),
            came: Condvar::new(),
            poke: Notify::new(),
            secs,
        });
        let fetch = Fetch {
            stream: stream.clone(),
            client,
            song: song.to_owned(),
            what,
            kept: means.kept.clone(),
            speed: means.speed.clone(),
            pace: means.pace,
        };
        Open { stream, _task: means.worker.spawn(fetch.run()) }
    }

    fn change<T>(&self, f: impl FnOnce(&mut Inside) -> T) -> T {
        let out = f(&mut lock(&self.inside));
        self.came.notify_all();
        self.poke.notify_one();
        out
    }

    /// It's the song that's playing now, so fetch well ahead.
    pub fn plays(&self) {
        self.change(|i| i.playing = true);
    }

    /// Whether there's no sound left without more of it: if there's trouble, it's time to say so.
    pub fn need(&self, needed: bool) {
        if lock(&self.inside).needed != needed {
            self.change(|i| i.needed = needed);
        }
    }

    pub fn trouble(&self) -> Option<Trouble> {
        lock(&self.inside).trouble.clone()
    }

    pub fn size(&self) -> Option<u64> {
        lock(&self.inside).size
    }

    /// Wakes a reader so it sees that it's been told to stop.
    pub fn nudge(&self) {
        let _held = lock(&self.inside);
        self.came.notify_all();
    }

    /// Waits until the server's said how it can be read. None if it never will.
    pub fn shape(&self) -> Option<Shape> {
        let mut i = lock(&self.inside);
        loop {
            if i.shape.is_some() || i.closed || (i.needed && i.trouble.is_some()) {
                return i.shape;
            }
            i = self.came.wait(i).unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    /// Waits for bytes at `at`.
    pub fn read(&self, at: u64, most: usize, stop: &AtomicBool) -> Read {
        let mut i = lock(&self.inside);
        if i.reader != at {
            i.reader = at;
            self.poke.notify_one();
        }
        loop {
            if i.closed || stop.load(Ordering::SeqCst) {
                return Read::Stopped;
            }
            match i.store.read(at, most) {
                Ok(Some(bytes)) => {
                    i.reader = at + bytes.len() as u64;
                    self.poke.notify_one();
                    return Read::Data(bytes);
                }
                Ok(None) => {}
                Err(e) => {
                    log::warn!("a kept stream can't be read: {e}");
                    i.store = Store::Memory(BTreeMap::new(), Ranges::default());
                    self.poke.notify_one();
                }
            }
            if i.size.is_some_and(|s| at >= s) {
                return Read::End;
            }
            if let Some(t) = i.trouble.as_ref().filter(|_| i.needed) {
                return Read::Failed(t.clone());
            }
            i = self.came.wait(i).unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    /// How far past the reader is worth having.
    fn window(&self, i: &Inside) -> u64 {
        match i.size {
            _ if !i.playing => LITTLE,
            Some(size) if self.secs > 0 => (size * AHEAD / u64::from(self.secs)).max(LEAST),
            _ => 4 * LEAST,
        }
    }
}

struct Fetch {
    stream: Arc<Stream>,
    client: Arc<Client>,
    song: String,
    what: What,
    kept: Option<Arc<Kept>>,
    speed: Arc<Speed>,
    pace: crate::Pace,
}

/// How a request ended.
enum Done {
    /// All that was asked for, or it's no longer what's wanted.
    Fine,
    /// Part-way, after `u64` bytes.
    Broke(Trouble, u64),
    /// It won't get better.
    Never(Trouble),
}

impl Fetch {
    fn address(&self) -> Result<Signed, Error> {
        match self.what {
            What::Original => self.client.stream(&self.song),
            What::Mp3 { kbps, from } => self.client.converted(&self.song, kbps, from),
        }
    }

    async fn run(self) {
        if let What::Original = self.what {
            self.stream.change(|i| i.shape = Some(Shape::Anywhere));
            if let Some(song) = self.keep().await {
                self.stream.change(|i| {
                    i.size = song.size();
                    i.store = Store::Disk(song);
                });
            }
        }
        let mut tries = 0;
        loop {
            let Some((from, to)) = self.wanted().await else { return };
            match self.fetch(from, to).await {
                Done::Fine => {
                    tries = 0;
                    self.stream.change(|i| i.trouble = None);
                }
                Done::Never(trouble) => {
                    self.stream.change(|i| i.trouble = Some(trouble));
                    return;
                }
                Done::Broke(trouble, got) => {
                    if got > 0 {
                        tries = 0;
                    }
                    tries += 1;
                    log::info!("a stream broke, try {tries}: {}", trouble.what);
                    if self.stream.change(|i| i.shape == Some(Shape::Once)) {
                        // The rest of it can't be asked for: whoever plays it starts another from there.
                        self.stream.change(|i| i.trouble = Some(trouble));
                        return;
                    }
                    if tries >= TRIES {
                        if trouble.reach {
                            self.client.stream_broke();
                        }
                        self.stream.change(|i| i.trouble = Some(trouble));
                    }
                    let wait = if tries >= TRIES { SLOW_RETRY } else { RETRY * tries };
                    sleep(self.pace.of(wait)).await;
                }
            }
        }
    }

    /// Our copy of the song, if it's still what the server has.
    async fn keep(&self) -> Option<Song> {
        let key = format!("{}|{}", self.client.who().login.url, self.song);
        let song = self.kept.as_ref()?.song(&key)?;
        if song.is_due() {
            let ask = async {
                let reply = self.client.fetch(&self.address()?, &[("Range", "bytes=0-0")]).await?;
                Ok::<_, Error>(total(&reply))
            };
            // Can't tell: it's used.
            if let Ok(Ok(Some(size))) = timeout(SIZE_CHECK, ask).await
                && !song.is_size(size)
            {
                log::info!("a kept stream is out of date");
            }
        }
        Some(song)
    }

    /// Waits until something's worth fetching: the bytes from the first to the second, or to the end.
    async fn wanted(&self) -> Option<(u64, Option<u64>)> {
        loop {
            {
                let i = lock(&self.stream.inside);
                if i.closed {
                    return None;
                }
                let have = i.store.ranges();
                let from = have.end(i.reader);
                let there = i.size.is_some_and(|s| from >= s);
                if !there && from <= i.reader + self.stream.window(&i) {
                    return Some((from, have.next(from)));
                }
            }
            self.stream.poke.notified().await;
        }
    }

    async fn fetch(&self, from: u64, to: Option<u64>) -> Done {
        let asked = Instant::now();
        let once = matches!(self.what, What::Mp3 { .. }) && from == 0;
        let range = match to {
            Some(to) => format!("bytes={from}-{}", to - 1),
            None => format!("bytes={from}-"),
        };
        let headers = [("Range", range.as_str())];
        let reply = match self.address() {
            // Whatever's converted has no bytes to ask for by number.
            Ok(to) => self.client.fetch(&to, if once { &[] } else { &headers }).await,
            Err(e) => return Done::Never(e.into()),
        };
        let mut reply = match reply {
            Ok(r) => r,
            Err(e) if e.out_of_reach() => return Done::Broke(e.into(), 0),
            Err(e) => return Done::Never(e.into()),
        };
        let status = reply.status();
        if status >= 500 {
            return Done::Broke(Trouble::song(format!("the server says {status}")), 0);
        }
        if !reply.is_ok() {
            return Done::Never(Trouble::song(format!("the server says {status}")));
        }
        if matches!(reply.kind().as_str(), "application/json" | "text/xml" | "application/xml" | "text/html") {
            let body = reply.up_to(64 * 1024).await.unwrap_or_default();
            let said = seidr_core::server::model::Reply::read(&body).err();
            return Done::Never(said.map_or_else(|| Trouble::song("what came isn't music"), Trouble::from));
        }
        let (mut at, size) = if status == 206 { (from, total(&reply)) } else { (0, reply.length()) };
        // Navidrome sends an MP3 that's small enough as it is, from the beginning whatever it's asked.
        let shape = if once && reply.header("accept-ranges") != Some("bytes") { Shape::Once } else { Shape::Anywhere };
        let fits = self.stream.change(|i| {
            i.shape = Some(shape);
            let Some(size) = size.filter(|_| shape == Shape::Anywhere) else { return true };
            let same = match &i.store {
                Store::Disk(song) => song.is_size(size),
                Store::Memory(..) => i.size.is_none_or(|s| s == size),
            };
            i.size = Some(size);
            if let Store::Disk(song) = &i.store
                && song.too_big(size)
            {
                i.store = Store::Memory(BTreeMap::new(), Ranges::default());
            }
            same || i.reader == 0
        });
        if !fits {
            return Done::Never(Trouble::song("the file changed on the server"));
        }
        // How far this reply goes.
        let last = if status == 206 { to.or(size) } else { size };
        // A server that can't start part-way has to be read through to there.
        let through = if status == 206 { 0 } else { from };
        let (mut got, mut since, mut waited) = (0u64, asked, false);
        loop {
            match self.go_on(at, through, to.filter(|_| status == 206)).await {
                Go::On => {}
                Go::Waited => {
                    since = Instant::now();
                    waited = true;
                }
                Go::Enough => return Done::Fine,
            }
            match reply.chunk().await {
                Ok(Some(bytes)) => {
                    let len = bytes.len() as u64;
                    self.stream.change(|i| i.store.write(at, bytes, i.reader));
                    at += len;
                    got += len;
                    if got >= 512 * 1024 {
                        // What had been waiting in the pipe says nothing of its speed.
                        if !std::mem::take(&mut waited) {
                            self.speed.heard(got, since.elapsed());
                            if since.elapsed() < Duration::from_secs(5) {
                                self.client.stream_flows();
                            }
                        }
                        (got, since) = (0, Instant::now());
                    }
                }
                Ok(None) if last.is_some_and(|last| at < last) => {
                    return Done::Broke(Trouble { reach: true, what: "it stopped part-way".into() }, at - from.min(at));
                }
                Ok(None) => {
                    self.stream.change(|i| i.size = Some(at));
                    return Done::Fine;
                }
                Err(e) => return Done::Broke(e.into(), at - from.min(at)),
            }
        }
    }

    /// Whether to read on from `at`, once the reader's near enough.
    async fn go_on(&self, at: u64, through: u64, to: Option<u64>) -> Go {
        let mut waited = false;
        loop {
            {
                let i = lock(&self.stream.inside);
                let next = i.store.ranges().end(i.reader);
                // It wants something this reply won't get to soon, or already has what's coming.
                let elsewhere = i.shape == Some(Shape::Anywhere) && at >= through && (next > at + NEAR || next < at);
                if i.closed || elsewhere || to.is_some_and(|to| at >= to) {
                    return Go::Enough;
                }
                if at <= i.reader + self.stream.window(&i) {
                    return if waited { Go::Waited } else { Go::On };
                }
            }
            waited = true;
            let once = lock(&self.stream.inside).shape == Some(Shape::Once);
            let poked = timeout(self.pace.of(IDLE), self.stream.poke.notified()).await;
            if poked.is_err() && !once {
                return Go::Enough;
            }
        }
    }
}

enum Go {
    On,
    /// On, after waiting for the reader.
    Waited,
    Enough,
}

/// The whole file's size, from a reply to part of it.
fn total(reply: &Reply) -> Option<u64> {
    reply.header("content-range")?.rsplit('/').next()?.parse().ok()
}
