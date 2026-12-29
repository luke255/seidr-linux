//! One song being decoded, ten seconds ahead, into samples the mixer takes as it needs them.
//!
//! What's trimmed where, so songs join to the sample (`docs/prototypes/audio.md` has the proofs):
//! - An encoder's padding is outside the segment, which an appsink ignores, so [`Deck::take`] cuts to it.
//! - `mpegaudioparse` believes an MP3's padding only from LAME itself; ffmpeg writes the same tag signed otherwise.
//! - An MP3 made while it's sent can't say how much padding it has, but ffmpeg's encoder always starts with [`LEAD_IN`].

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};

use gst::prelude::*;

use super::source::StreamSrc;
use super::stream::{Open, Shape};
use super::{Item, Why};
use crate::lock;

/// Seconds decoded ahead.
const AHEAD: u64 = 10;
/// Frames of nothing in front of an MP3 made by ffmpeg.
const LEAD_IN: i64 = 1105;

/// How often a song without a sound yet is looked at, how many times in a row it's held up before it's started again, and how
/// often that's done.
const LOOK: gst::ClockTime = gst::ClockTime::from_mseconds(500);
const HELD: u32 = 3;
const AGAIN: u32 = 4;

/// Decoded sound, stereo.
pub(super) struct Piece {
    pub data: Vec<f32>,
    /// How much of `data` has been used.
    pub off: usize,
    pub rate: u32,
    /// Where in the song `off` is, in seconds.
    pub pos: f64,
    /// The last there is until more arrives: it has to fade, or it would end in a click.
    pub doomed: bool,
}

impl Piece {
    pub fn left(&self) -> usize {
        self.data.len() - self.off
    }
}

/// Where a song's bytes are.
pub(super) enum From {
    File(PathBuf),
    Stream(Open),
    /// Nowhere.
    None(Why),
}

/// What a converted stream was asked for, to ask again from somewhere else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Mp3 {
    pub kbps: u32,
    pub from: u64,
}

struct Decode {
    left: Option<Piece>,
    /// Where the next sample should be.
    next: Option<f64>,
    /// Drop what's before this: a converted stream starts on a whole second.
    skip_to: f64,
    /// Whether anything has come at all.
    any: bool,
}

pub(super) struct Deck {
    pub serial: u64,
    pub item: Item,
    /// Set when it's being converted, which means it can't be moved about in.
    pub mp3: Option<Mp3>,
    pub stream: Option<Open>,
    file: Option<PathBuf>,
    pipe: gst::Pipeline,
    sink: gst_app::AppSink,
    decode: Mutex<Decode>,
    ready: AtomicBool,
    closed: AtomicBool,
    /// Everything's decoded.
    whole: Arc<AtomicBool>,
    dead: Mutex<Option<Why>>,
    /// Where it's been asked to go: seconds, and which request it was.
    goal: Mutex<(f64, u64)>,
    /// It turned out it can be read from anywhere, though it was asked for as an MP3.
    pub loose: AtomicBool,
    /// Nanoseconds of it that have been played.
    pub played: AtomicU64,
}

/// `secs` into a song, whatever another device says it is: GStreamer panics on more than it can count.
fn time(secs: f64) -> gst::ClockTime {
    gst::ClockTime::from_seconds_f64(if secs.is_nan() { 0.0 } else { secs.clamp(0.0, 1e9) })
}

impl Deck {
    /// Starts decoding `item` at `pos` seconds.
    pub fn open(serial: u64, item: Item, from: From, mp3: Option<Mp3>, pos: f64) -> Arc<Deck> {
        let (stream, file, dead) = match from {
            From::File(f) => (None, Some(f), None),
            From::Stream(s) => (Some(s), None, None),
            From::None(why) => (None, None, Some(why)),
        };
        let caps = gst_audio::AudioCapsBuilder::new_interleaved().format(gst_audio::AUDIO_FORMAT_F32).channels(2);
        let sink = gst_app::AppSink::builder()
            .sync(false)
            // Not by time, which GStreamer 1.28 can get wrong after a seek, and then it waits for ever.
            .max_buffers(0)
            .max_bytes(AHEAD * 96_000 * 8)
            .caps(&caps.build())
            .build();
        let deck = Arc::new(Deck {
            serial,
            item,
            mp3,
            stream,
            file,
            pipe: gst::Pipeline::new(),
            sink,
            decode: Mutex::new(Decode {
                left: None,
                next: None,
                skip_to: if mp3.is_some() { pos } else { 0.0 },
                any: false,
            }),
            ready: false.into(),
            closed: false.into(),
            whole: Arc::default(),
            dead: Mutex::new(dead),
            goal: Mutex::new((pos, 0)),
            loose: false.into(),
            played: 0.into(),
        });
        if lock(&deck.dead).is_none() {
            let work = deck.clone();
            let run = std::thread::Builder::new().name("seidr-song".into()).spawn(move || work.run());
            if let Err(e) = run {
                deck.fail(Why::Broken(e.to_string()));
            }
        }
        deck
    }

    fn fail(&self, why: Why) {
        lock(&self.dead).get_or_insert(why);
    }

    /// Builds it, starts it, and sees to it until it's closed. Anything that may wait on the network is done here and
    /// never on the mixer's thread.
    fn run(&self) {
        let Some(bus) = self.pipe.bus() else { return };
        // The request that's been carried out, and whether it's known what the song is.
        let (mut done, mut found) = (self.begin(), false);
        let (mut going, mut held, mut again) = (false, 0, 0);
        while !self.closed.load(SeqCst) {
            // Until there's sound, it's looked at now and then: see `is_held`.
            going = going
                || self.sink.static_pad("sink").is_none_or(|p| p.has_current_caps())
                || again == AGAIN
                || lock(&self.dead).is_some();
            let m = bus.timed_pop(if going { gst::ClockTime::NONE } else { Some(LOOK) });
            match m.as_ref().map(|m| m.view()) {
                Some(gst::MessageView::AsyncDone(_)) => found = true,
                Some(gst::MessageView::Error(e)) => {
                    let trouble = self.stream.as_ref().and_then(|s| s.stream.trouble());
                    // Never the debug text: it can hold an address.
                    self.fail(trouble.map_or_else(|| Why::Broken(e.error().to_string()), Why::from));
                }
                Some(_) => {}
                None => {
                    held = if self.is_held() { held + 1 } else { 0 };
                    if held == HELD && lock(&self.dead).is_none() {
                        log::info!("a song that never got going is started again");
                        let _ = self.pipe.set_state(gst::State::Null);
                        (done, found, held, again) = (self.begin(), false, 0, again + 1);
                    }
                }
            }
            let (pos, wanted) = *lock(&self.goal);
            if !found || done == Some(wanted) || self.converted() {
                continue;
            }
            done = Some(wanted);
            let flags = gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE;
            if let Err(e) = self.pipe.seek_simple(flags, time(pos)) {
                log::warn!("can't seek: {e}");
            }
            self.settle(wanted);
            let _ = self.pipe.set_state(gst::State::Playing);
        }
        let _ = self.pipe.set_state(gst::State::Null);
    }

    /// Builds it and starts it. The request that carries out: none yet if it's to start further in, which takes a seek, and
    /// that works only once it's found out what the song is.
    fn begin(&self) -> Option<u64> {
        if let Err(e) = self.build() {
            // Closed while it waited for the server isn't a failure.
            let why = self.stream.as_ref().and_then(|s| s.stream.trouble()).map_or(Why::Broken(e), Why::from);
            self.fail(why);
        }
        let (first, wanted) = *lock(&self.goal);
        let further = !self.converted() && first > 0.0;
        if lock(&self.dead).is_none() {
            if !further {
                self.settle(wanted);
            }
            let _ = self.pipe.set_state(if further { gst::State::Paused } else { gst::State::Playing });
        }
        (!further).then_some(wanted)
    }

    /// Something in it waits to be let through. While it works out what a song is that's so for a moment, but now and then
    /// GStreamer (1.28) forgets whoever's waiting, an MP3's parser as far as was seen, and there'd never be a sound.
    fn is_held(&self) -> bool {
        self.pipe.iterate_recurse().into_iter().flatten().any(|e| e.pads().iter().any(|p| p.is_blocking()))
    }

    /// What was asked for by request `wanted` is what comes next, unless it's been asked again since.
    fn settle(&self, wanted: u64) {
        let goal = lock(&self.goal);
        if goal.1 == wanted {
            self.ready.store(true, SeqCst);
        }
    }

    fn build(&self) -> Result<(), String> {
        let make = |name: &str| gst::ElementFactory::make(name).build().map_err(|_| format!("GStreamer has no {name}"));
        let src = match (&self.file, &self.stream) {
            (Some(file), _) => {
                let src = make("filesrc")?;
                src.set_property("location", file);
                src
            }
            (None, Some(open)) => {
                let shape = open.stream.shape().ok_or("closed")?;
                self.loose.store(self.mp3.is_some() && shape == Shape::Anywhere, SeqCst);
                StreamSrc::new(open.stream.clone(), shape).upcast()
            }
            (None, None) => return Err("nothing to play".into()),
        };
        let (decode, convert) = (make("decodebin3")?, make("audioconvert")?);
        decode.set_property("caps", gst::Caps::new_empty_simple("audio/x-raw"));
        let went = |e: gst::glib::BoolError| e.to_string();
        let sink: &gst::Element = self.sink.upcast_ref();
        // Whatever there was before it had to start again.
        let first = self.pipe.children().is_empty();
        for old in self.pipe.children().iter().filter(|e| *e != sink) {
            self.pipe.remove(old).map_err(went)?;
        }
        if first {
            self.pipe.add(sink).map_err(went)?;
        }
        self.pipe.add_many([&src, &decode, &convert]).map_err(went)?;
        src.link(&decode).map_err(went)?;
        convert.link(&self.sink).map_err(went)?;
        let to = convert.static_pad("sink").ok_or("no pad")?;
        decode.connect_pad_added(move |_, pad| {
            if !to.is_linked()
                && let Err(e) = pad.link(&to)
            {
                log::warn!("can't play what was decoded: {e}");
            }
        });
        #[cfg(test)]
        tests::hold(&self.item.song, &convert);
        if !first {
            return Ok(());
        }
        let whole = self.whole.clone();
        let kinds = gst::PadProbeType::EVENT_DOWNSTREAM | gst::PadProbeType::EVENT_FLUSH;
        self.sink.static_pad("sink").ok_or("no pad")?.add_probe(kinds, move |_, info| {
            if let Some(gst::PadProbeData::Event(e)) = &info.data {
                match e.type_() {
                    gst::EventType::Eos => whole.store(true, SeqCst),
                    gst::EventType::FlushStop => whole.store(false, SeqCst),
                    _ => {}
                }
            }
            gst::PadProbeReturn::Ok
        });
        self.pipe.connect_deep_element_added(|_, _, e| {
            if e.factory().is_some_and(|f| f.name() == "mpegaudioparse")
                && let Some(pad) = e.static_pad("sink")
            {
                pad.add_probe(gst::PadProbeType::BUFFER | gst::PadProbeType::PULL, |_, info| {
                    if let Some(gst::PadProbeData::Buffer(b)) = &mut info.data {
                        sign_as_lame(b);
                    }
                    gst::PadProbeReturn::Ok
                });
            }
        });
        Ok(())
    }

    /// It's being made while it's sent.
    pub fn converted(&self) -> bool {
        self.mp3.is_some() && !self.loose.load(SeqCst)
    }

    pub fn is_file(&self) -> bool {
        self.file.is_some()
    }

    /// Where it was last asked to go, or opened at.
    pub fn starts(&self) -> f64 {
        lock(&self.goal).0
    }

    /// Goes to `pos`. Not for one that's converted: that takes another stream.
    pub fn seek(&self, pos: f64) {
        let mut decode = lock(&self.decode);
        let mut goal = lock(&self.goal);
        self.ready.store(false, SeqCst);
        *goal = (pos, goal.1 + 1);
        (decode.left, decode.next, decode.skip_to) = (None, None, 0.0);
        drop((goal, decode));
        self.wake();
    }

    fn wake(&self) {
        let _ = self.pipe.post_message(gst::message::Application::new(gst::Structure::new_empty("wake")));
    }

    pub fn close(&self) {
        self.closed.store(true, SeqCst);
        if let Some(s) = &self.stream {
            s.close();
        }
        self.wake();
    }

    pub fn dead(&self) -> Option<Why> {
        lock(&self.dead).clone()
    }

    /// Decoded seconds waiting. Never `current-level-time`: GStreamer 1.28 cuts it to 32 bits, so it starts again every
    /// 4.29 s.
    pub fn level(&self) -> f64 {
        let caps = self.sink.static_pad("sink").and_then(|p| p.current_caps());
        let rate = caps.and_then(|c| c.structure(0)?.get::<i32>("rate").ok()).unwrap_or(48000);
        self.sink.property::<u64>("current-level-bytes") as f64 / 8.0 / f64::from(rate)
    }

    /// There's enough to start with: `secs`, or all of it.
    pub fn has(&self, secs: f64) -> bool {
        self.ready.load(SeqCst) && (self.whole.load(SeqCst) || self.level() >= secs)
    }

    pub fn is_whole(&self) -> bool {
        self.ready.load(SeqCst) && self.whole.load(SeqCst)
    }

    /// Nothing more until more is decoded.
    pub fn is_dry(&self) -> bool {
        !self.whole.load(SeqCst) && self.sink.property::<u64>("current-level-buffers") == 0
    }

    pub fn ended(&self) -> bool {
        self.is_whole() && lock(&self.decode).left.is_none() && self.sink.is_eos()
    }

    /// Ended without a sound: it's not music.
    pub fn is_empty(&self) -> bool {
        !lock(&self.decode).any
    }

    /// Its length in seconds, if it's known from the file.
    pub fn length(&self) -> Option<f64> {
        if self.converted() || lock(&self.dead).is_some() {
            return None;
        }
        // Not from the pipeline, which goes on saying it doesn't know if it's asked too early.
        let d = self.sink.static_pad("sink")?.peer_query_duration::<gst::ClockTime>()?;
        Some(d.nseconds() as f64 / 1e9).filter(|d| *d > 0.0)
    }

    pub fn put_back(&self, piece: Piece) {
        lock(&self.decode).left = Some(piece);
    }

    /// The next decoded piece, or None if there isn't one now.
    pub fn take(&self) -> Option<Piece> {
        let mut decode = lock(&self.decode);
        if !self.ready.load(SeqCst) {
            return None;
        }
        if let Some(p) = decode.left.take() {
            return Some(p);
        }
        loop {
            let sample = self.sink.try_pull_sample(gst::ClockTime::ZERO)?;
            if let Some(piece) = self.cut(&sample, &mut decode) {
                decode.any = true;
                return Some(piece);
            }
        }
    }

    /// `sample` without its padding. None if there's nothing else in it.
    fn cut(&self, sample: &gst::Sample, decode: &mut Decode) -> Option<Piece> {
        let info = gst_audio::AudioInfo::from_caps(sample.caps()?).ok()?;
        let segment = sample.segment()?.downcast_ref::<gst::ClockTime>()?;
        let buffer = sample.buffer()?;
        let map = buffer.map_readable().ok()?;
        let n = map.len() as i64 / 8;
        // The AAC decoder leaves one stray frame of its padding in front.
        if n == 1 && decode.next.is_none() {
            return None;
        }
        let rate = f64::from(info.rate());
        let at = buffer.pts()?.nseconds() as f64;
        // Rounded: GStreamer's own clipping rounds down, and leaves a frame too many now and then.
        let edge = |t: Option<gst::ClockTime>, or: i64| {
            t.map_or(or, |t| ((t.nseconds() as f64 - at) * rate / 1e9).round() as i64).clamp(0, n)
        };
        let (mut x, y) = (edge(segment.start(), 0), edge(segment.stop(), n));
        let (mut base, mut late) = (0.0, 0.0);
        if let Some(mp3) = self.mp3.filter(|_| self.converted()) {
            x = x.max(LEAD_IN - (at * rate / 1e9).round() as i64).min(n);
            (base, late) = (mp3.from as f64, LEAD_IN as f64 / rate);
        }
        if y <= x {
            return None;
        }
        let begins = gst::ClockTime::from_nseconds((at + x as f64 * 1e9 / rate) as u64);
        let time = segment.to_stream_time(begins).or_else(|| segment.to_stream_time(segment.start()?));
        let said = base + time.map_or(0.0, |t| t.nseconds() as f64 / 1e9) - late;
        // Frames are counted rather than each timestamp trusted, but a jump is noticed.
        let mut pos = decode.next.filter(|p| (p - said).abs() < 0.0005).unwrap_or(said);
        decode.next = Some(pos + (y - x) as f64 / rate);
        if pos < decode.skip_to {
            let drop = (((decode.skip_to - pos) * rate).round() as i64).min(y - x);
            x += drop;
            pos += drop as f64 / rate;
        }
        let bytes = map.get(x as usize * 8..y as usize * 8).filter(|b| !b.is_empty())?;
        let data = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_ne_bytes(*b)).collect();
        Some(Piece { data, off: 0, rate: info.rate(), pos, doomed: false })
    }
}

/// If this is the start of an MP3 with ffmpeg's tag, signs it as LAME's, which it copies.
fn sign_as_lame(buffer: &mut gst::Buffer) {
    let find = |d: &[u8]| {
        let d = &d[..d.len().min(4096)];
        let tag = d.windows(4).position(|w| w == b"Info" || w == b"Xing")? + 120;
        d.get(tag..tag + 4).filter(|t| *t == b"Lavc" || *t == b"Lavf").map(|_| tag)
    };
    let at = buffer.map_readable().ok().and_then(|m| find(&m));
    if let Some(at) = at
        && let Ok(mut map) = buffer.make_mut().map_writable()
    {
        map[at..at + 4].copy_from_slice(b"LAME");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU32;
    use std::time::{Duration, Instant};

    use super::*;

    /// How many more times a song called that is held up as it starts, as GStreamer does to one now and then.
    static HOLDS: AtomicU32 = AtomicU32::new(0);

    pub(super) fn hold(song: &str, convert: &gst::Element) {
        let held = || HOLDS.try_update(SeqCst, SeqCst, |n| n.checked_sub(1)).is_ok();
        if song == "held" && held() {
            let pad = convert.static_pad("src").expect("a pad");
            pad.add_probe(gst::PadProbeType::BLOCK_DOWNSTREAM, |_, _| gst::PadProbeReturn::Ok);
        }
    }

    /// A second of 16-bit mono at 8 kHz, each sample its own number.
    fn wav(dir: &std::path::Path) -> PathBuf {
        let data: Vec<u8> = (0..8000i16).flat_map(i16::to_le_bytes).collect();
        let mut all = b"RIFF".to_vec();
        all.extend((36 + data.len() as u32).to_le_bytes());
        all.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        all.extend([8000u32, 16000].iter().flat_map(|n| n.to_le_bytes()));
        all.extend(b"\x02\0\x10\0data");
        all.extend((data.len() as u32).to_le_bytes());
        all.extend(data);
        let file = dir.join("a.wav");
        std::fs::write(&file, all).expect("written");
        file
    }

    #[test]
    fn one_thats_held_up_as_it_starts_is_started_again() {
        gst::init().expect("GStreamer");
        let dir = tempfile::tempdir().expect("folder");
        let file = wav(dir.path());
        for (pos, holds, moved) in [(0.0, 2, None), (0.5, 1, None), (0.0, 1, Some(0.25))] {
            HOLDS.store(holds, SeqCst);
            let item = Item { key: "1".into(), song: "held".into(), ..Item::default() };
            let deck = Deck::open(1, item, From::File(file.clone()), None, pos);
            // Somewhere else is asked for while nothing comes of the first.
            if let Some(to) = moved {
                deck.seek(to);
            }
            let (since, mut all) = (Instant::now(), vec![]);
            while !deck.ended() {
                assert!(since.elapsed() < Duration::from_secs(30) && deck.dead().is_none(), "{:?}", deck.dead());
                match deck.take() {
                    Some(p) => all.extend(p.data),
                    None => std::thread::sleep(Duration::from_millis(5)),
                }
            }
            deck.close();
            assert_eq!(HOLDS.load(SeqCst), 0);
            let from = moved.unwrap_or(pos);
            let first = (from * 8000.0) as usize;
            assert_eq!(all.len(), (8000 - first) * 2, "all of it from there, once");
            let near = (all[0] * 32768.0 - first as f32).abs();
            assert!(near < 1.0, "{from}: starts with {}", all[0] * 32768.0);
        }
    }

    #[test]
    fn a_place_that_cant_be_is_near_enough() {
        let billion = gst::ClockTime::from_seconds(1_000_000_000);
        let given = [f64::NAN, -1.0, f64::NEG_INFINITY, 1.5, i64::MAX as f64 / 1000.0, f64::INFINITY].map(time);
        let none = gst::ClockTime::ZERO;
        assert_eq!(given, [none, none, none, gst::ClockTime::from_mseconds(1500), billion, billion]);
    }
}
