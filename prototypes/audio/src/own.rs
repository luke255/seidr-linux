//! Our own mixer: one pipeline per song decodes into an appsink; a feeder thread takes samples from the current one,
//! carries on into the next inside the same 10 ms block, applies volume per sample, and writes to one output pipeline
//! that never stops, seeks or flushes (silence when there's nothing to play).
use crate::{Event, Player, Song};
use gst::prelude::*;
use std::{collections::VecDeque, sync::{Arc, Condvar, Mutex, atomic::{AtomicBool, AtomicU64, Ordering::SeqCst}}, time::{Duration, Instant}};

const PRELOAD: u64 = 10; // seconds of decoded sound kept per song
const FADE_PLAY: f64 = 0.25; const FADE_PAUSE: f64 = 0.25; const FADE_OUT: f64 = 0.15; const FADE_IN: f64 = 0.2; const DECLICK: f64 = 0.005;
/// Decoded sound to have before starting, and before going on after running out.
const START: f64 = 0.3; const AGAIN: f64 = 2.0;

struct Piece { data: Vec<f32>, off: usize, rate: u32, pos: f64, /** The last there is for now: its end fades */ doomed: bool }
struct Deck { song: Song, pipe: gst::Pipeline, sink: gst_app::AppSink, base: f64, ready: AtomicBool, closed: AtomicBool, dead: Mutex<Option<String>>, left: Mutex<Option<Piece>>, next_pos: Mutex<Option<f64>>, /** All of it is decoded */ whole: Arc<AtomicBool> }

impl Deck {
    fn open(song: Song, pos: f64) -> Arc<Deck> {
        let pipe = gst::Pipeline::new();
        let (uri, base, pos) = if song.reopen { (format!("{}?timeOffset={}", song.uri, pos as u64), pos.floor(), 0.0) } else { (song.uri.clone(), 0.0, pos) };
        let src = gst::ElementFactory::make("uridecodebin3").property("uri", uri).build().unwrap();
        src.set_property("caps", gst::Caps::new_empty_simple("audio/x-raw"));
        let conv = gst::ElementFactory::make("audioconvert").build().unwrap();
        let sink = gst_app::AppSink::builder().sync(false).max_time(Some(gst::ClockTime::from_seconds(PRELOAD))).max_buffers(0).max_bytes(0)
            .caps(&gst_audio::AudioCapsBuilder::new_interleaved().format(gst_audio::AUDIO_FORMAT_F32).channels(2).build()).build();
        pipe.add_many([&src, &conv, sink.upcast_ref()]).unwrap();
        conv.link(&sink).unwrap();
        let to = conv.static_pad("sink").unwrap();
        src.connect_pad_added(move |_, p| if !to.is_linked() { let _ = p.link(&to); });
        let whole = Arc::new(AtomicBool::new(false));
        let w = whole.clone();
        sink.static_pad("sink").unwrap().add_probe(gst::PadProbeType::EVENT_DOWNSTREAM | gst::PadProbeType::EVENT_FLUSH, move |_, i| {
            if let Some(gst::PadProbeData::Event(e)) = &i.data { match e.type_() { gst::EventType::Eos => w.store(true, SeqCst), gst::EventType::FlushStop => w.store(false, SeqCst), _ => {} } }
            gst::PadProbeReturn::Ok
        });
        // mpegaudioparse trims encoder padding only if the tag is LAME's own. ffmpeg writes the same tag signed Lavc or Lavf.
        pipe.connect_deep_element_added(|_, _, e| if e.factory().is_some_and(|f| f.name() == "mpegaudioparse") {
            e.static_pad("sink").unwrap().add_probe(gst::PadProbeType::BUFFER | gst::PadProbeType::PULL, |_, i| {
                if let Some(gst::PadProbeData::Buffer(b)) = &mut i.data {
                    let find = |d: &[u8]| { let d = &d[..d.len().min(4096)]; let x = d.windows(4).position(|w| w == b"Info" || w == b"Xing")?; d.get(x + 120..x + 124).filter(|t| *t == b"Lavc" || *t == b"Lavf").map(|_| x + 120) };
                    let at = b.map_readable().ok().and_then(|m| find(&m));
                    if let Some(at) = at && let Ok(mut m) = b.make_mut().map_writable() { m[at..at + 4].copy_from_slice(b"LAME"); }
                }
                gst::PadProbeReturn::Ok
            });
        });
        let d = Arc::new(Deck { song, pipe, sink, base, ready: false.into(), closed: false.into(), dead: Default::default(), left: Default::default(), next_pos: Default::default(), whole });
        let t = d.clone();
        std::thread::spawn(move || {
            let bus = t.pipe.bus().unwrap();
            if pos == 0.0 { t.ready.store(true, SeqCst); }
            let _ = t.pipe.set_state(if pos > 0.0 { gst::State::Paused } else { gst::State::Playing });
            while !t.closed.load(SeqCst) {
                let Some(m) = bus.timed_pop(gst::ClockTime::from_mseconds(50)) else { continue };
                match m.view() {
                    gst::MessageView::AsyncDone(_) if !t.ready.load(SeqCst) => {
                        let _ = t.pipe.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, gst::ClockTime::from_seconds_f64(pos));
                        t.ready.store(true, SeqCst);
                        let _ = t.pipe.set_state(gst::State::Playing);
                    }
                    gst::MessageView::Error(e) => *t.dead.lock().unwrap() = Some(e.error().to_string()),
                    _ => {}
                }
            }
            let _ = t.pipe.set_state(gst::State::Null);
        });
        d
    }
    /// Decoded seconds waiting. Never `current-level-time`: GStreamer 1.28 cuts it to 32 bits, so it starts again every 4.29 s.
    fn level(&self) -> f64 {
        let rate = self.sink.static_pad("sink").and_then(|p| p.current_caps()).and_then(|c| c.structure(0)?.get::<i32>("rate").ok()).unwrap_or(48000);
        self.sink.property::<u64>("current-level-bytes") as f64 / 8.0 / rate as f64
    }
    /// Nothing more to play until more is decoded.
    fn dry(&self) -> bool { !self.whole.load(SeqCst) && self.sink.property::<u64>("current-level-buffers") == 0 }
    fn close(&self) { self.closed.store(true, SeqCst); }
    /// The next decoded piece, trimmed to its segment (that's where encoder padding goes; an appsink doesn't do it).
    fn take(&self) -> Option<Piece> {
        if !self.ready.load(SeqCst) { return None }
        if let Some(p) = self.left.lock().unwrap().take() { return Some(p) }
        loop {
            let s = self.sink.try_pull_sample(gst::ClockTime::ZERO)?;
            let info = gst_audio::AudioInfo::from_caps(s.caps()?).ok()?;
            let seg = s.segment()?.clone();
            // Not audio_buffer_clip: it rounds times down to frames, which leaves one frame too many now and then.
            let (seg, b) = (seg.downcast::<gst::ClockTime>().ok()?, s.buffer()?);
            let map = b.map_readable().ok()?;
            let n = map.len() as i64 / 8;
            // The AAC decoder leaves one stray frame of its padding in front.
            if n == 1 && self.next_pos.lock().unwrap().is_none() { continue }
            let (at, r) = (b.pts()?.nseconds() as f64, info.rate() as f64 / 1e9);
            let edge = |t: Option<gst::ClockTime>, or: i64| t.map_or(or, |t| ((t.nseconds() as f64 - at) * r).round() as i64).clamp(0, n);
            let (mut x, mut y) = (edge(seg.start(), 0), edge(seg.stop(), n));
            if std::env::var("DECK").is_ok() { eprintln!("  deck {} pts {:?} n {n} seg {:?}..{:?} time {:?} -> {x}..{y}", self.song.id, b.pts(), seg.start(), seg.stop(), seg.time()); }
            if self.song.reopen {
                // An MP3 made while it's sent has no tag to say so, but ffmpeg's encoder always puts 1105 frames first.
                let begin = (at * r).round() as i64;
                x = x.max(1105 - begin).min(n);
                if let Some(l) = self.song.length { y = y.min(1105 + ((l - self.base) * info.rate() as f64).round() as i64 - begin).max(0); }
            }
            if y <= x { continue }
            let late = if self.song.reopen { 1105.0 / info.rate() as f64 } else { 0.0 };
            let pts = seg.to_stream_time(gst::ClockTime::from_nseconds((at + x as f64 / r) as u64)).or(seg.to_stream_time(seg.start()?)).map_or(0.0, |t| t.nseconds() as f64 / 1e9) - late;
            let data: Vec<f32> = map[x as usize * 8..y as usize * 8].as_chunks::<4>().0.iter().map(|b| f32::from_ne_bytes(*b)).collect();
            if data.is_empty() { continue }
            // Count frames rather than trust each timestamp, but notice a jump.
            let mut n = self.next_pos.lock().unwrap();
            let pos = match *n { Some(x) if (x - pts).abs() < 0.0005 => x, Some(x) => { eprintln!("  deck {}: timestamps jump {:+.4} s at {pts:.3}", self.song.id, pts - x); pts } None => pts };
            *n = Some(pos + (data.len() / 2) as f64 / info.rate() as f64);
            return Some(Piece { data, off: 0, rate: info.rate(), pos: self.base + pos, doomed: false });
        }
    }
    fn ended(&self) -> bool { self.ready.load(SeqCst) && self.left.lock().unwrap().is_none() && self.sink.is_eos() }
}

enum Held { Pause, Jump, Seek(f64) }
#[derive(Clone, Copy, Debug)]
struct Mark { at: u64, id: u32, pos: f64, moving: bool }
struct St {
    cur: Option<Arc<Deck>>, ahead: VecDeque<Arc<Deck>>, later: VecDeque<Song>,
    playing: bool, level: f64, target: f64, secs: f64, held: Option<Held>,
    /// Set after a jump or resume: come up once there's sound, over this long.
    rise: Option<f64>,
    quiet: u32, marks: VecDeque<Mark>, tap: VecDeque<(u64, u32, Vec<f32>)>, starved: bool, rate: u32, /** Decoded seconds wanted before going on */ need: f64, /** The output's rate, and the silent blocks left to write before it changes */ out: u32, hold: u32,
}
struct Inner { st: Mutex<St>, wake: Condvar, out: gst::Pipeline, src: gst_app::AppSrc, fix: gst::Element, stop: AtomicBool, written: AtomicU64, ev: Mutex<Vec<(Instant, Event)>>, buffer: f64, fixed: Option<u32>, nap: AtomicU64 }
#[derive(Clone)]
pub struct Own(Arc<Inner>);

impl Own {
    /// `buffer`: how much the sink holds, in seconds. `fixed`: always this output rate; otherwise the rate of the song, changed only when one starts from silence.
    pub fn new(sink: &gst::Element, buffer: f64, fixed: Option<u32>) -> Own {
        if sink.has_property("buffer-time") { sink.set_property("buffer-time", (buffer * 1e6) as i64); }
        let out = gst::Pipeline::new();
        let src = gst_app::AppSrc::builder().format(gst::Format::Time).block(true).max_time(gst::ClockTime::from_mseconds(10)).max_bytes(0).max_buffers(0).build();
        let res = gst::ElementFactory::make("audioresample").build().unwrap();
        let conv = gst::ElementFactory::make("audioconvert").build().unwrap();
        let fix = gst::ElementFactory::make("capsfilter").build().unwrap();
        out.add_many([src.upcast_ref(), &conv, &res, &fix, sink]).unwrap();
        gst::Element::link_many([src.upcast_ref(), &conv, &res, &fix, sink]).unwrap();
        let st = St { cur: None, ahead: Default::default(), later: Default::default(), playing: false, level: 0.0, target: 0.0, secs: 0.0, held: None, rise: None, quiet: 0, marks: Default::default(), tap: Default::default(), starved: false, rate: 0, need: START, out: 0, hold: 0 };
        let i = Arc::new(Inner { st: Mutex::new(st), wake: Condvar::new(), out, src, fix, stop: false.into(), written: 0.into(), ev: Default::default(), buffer, fixed, nap: 0.into() });
        let (a, b) = (i.clone(), i.clone());
        std::thread::spawn(move || a.feed());
        std::thread::spawn(move || b.watch());
        Own(i)
    }
    /// Test hook: the feeder doesn't run for this long (a loaded machine).
    pub fn nap(&self, ms: u64) { self.0.nap.store(ms, SeqCst); }
    pub fn output(&self) -> &gst::Pipeline { &self.0.out }
    /// What a visualiser draws now: decoded sound before volume, up to the audible moment. Returns (rate, frames, heard position).
    pub fn audible(&self, frames: usize) -> Option<(u32, Vec<f32>, f64)> {
        let now = self.0.heard_time()?;
        let st = self.0.st.lock().unwrap();
        let k = st.tap.iter().rposition(|t| t.0 <= now)?;
        let (at, rate, d) = &st.tap[k];
        let mut v = d[..(((now - at) as f64 * *rate as f64 / 1e9) as usize * 2).min(d.len())].to_vec();
        // Back through earlier blocks for the rest (at one rate: a new rate starts afresh)
        for t in st.tap.range(..k).rev() { if v.len() >= frames * 2 || t.1 != *rate { break } let mut x = t.2.clone(); x.append(&mut v); v = x; }
        let from = v.len().saturating_sub(frames * 2);
        Some((*rate, v.split_off(from), now as f64 / 1e9))
    }
}
impl Inner {
    fn say(&self, e: Event) { self.ev.lock().unwrap().push((Instant::now(), e)); }
    fn heard_time(&self) -> Option<u64> { self.out.query_position::<gst::ClockTime>().map(|t| t.nseconds()) }
    fn heard(&self) -> Option<(u32, f64)> {
        let now = self.heard_time()?;
        let st = self.st.lock().unwrap();
        let m = st.marks.iter().rev().find(|m| m.at <= now)?;
        (m.id != 0).then(|| (m.id, m.pos + if m.moving { (now - m.at) as f64 / 1e9 } else { 0.0 }))
    }
    fn watch(&self) {
        let mut last = 0;
        while !self.stop.load(SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
            let h = self.heard().map_or(0, |h| h.0);
            if h != last { last = h; self.say(if h == 0 { Event::End } else { Event::Heard(h) }); }
        }
    }
    fn refill(&self, st: &mut St) {
        while st.ahead.len() < 2 { match st.later.pop_front() { Some(s) => st.ahead.push_back(Deck::open(s, 0.0)), None => break } }
    }
    fn advance(&self, st: &mut St) {
        if let Some(c) = st.cur.take() { c.close(); }
        st.cur = st.ahead.pop_front();
        self.refill(st);
    }
    fn act(&self, st: &mut St, h: Held) {
        match h {
            Held::Pause => { st.playing = false; st.quiet = 0; }
            Held::Jump => { self.advance(st); st.need = START; st.rise = Some(FADE_IN); }
            Held::Seek(p) => {
                let Some(c) = st.cur.clone() else { return };
                st.rise = Some(DECLICK); st.need = START;
                if c.song.reopen { c.close(); st.cur = Some(Deck::open(c.song.clone(), p)); return }
                c.ready.store(false, SeqCst);
                *c.left.lock().unwrap() = None; *c.next_pos.lock().unwrap() = None;
                // Off this thread: a seek over HTTP may take as long as it likes.
                std::thread::spawn(move || { let _ = c.pipe.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, gst::ClockTime::from_seconds_f64(p)); c.ready.store(true, SeqCst); });
            }
        }
    }
    /// Runs what's waiting for a fade-out, now.
    fn flush(&self, st: &mut St) { if let Some(h) = st.held.take() { self.act(st, h); } }
    fn ramp(&self, st: &mut St, to: f64, secs: f64) { st.target = to; st.secs = secs; }

    /// The next 10 ms: (rate, samples before volume, samples after).
    fn block(&self, st: &mut St, at: u64) -> (u32, Vec<f32>, Vec<f32>) {
        let mut rate = if st.rate > 0 { st.rate } else { 48000 };
        let (mut raw, mut out): (Vec<f32>, Vec<f32>) = (vec![], vec![]);
        loop {
            let want = rate as usize / 100;
            let have = raw.len() / 2;
            if have >= want { break }
            let when = at + have as u64 * 1_000_000_000 / rate as u64;
            let still = |st: &mut St, raw: &mut Vec<f32>, out: &mut Vec<f32>| {
                let (id, pos) = st.cur.as_ref().map_or((0, 0.0), |c| (c.song.id, st.marks.back().filter(|m| m.id == c.song.id).map_or(0.0, |m| m.pos)));
                // Where the last mark had got to by now
                let pos = st.marks.back().filter(|m| m.id == id && m.moving).map_or(pos, |m| m.pos + (when - m.at) as f64 / 1e9);
                st.marks.push_back(Mark { at: when, id, pos, moving: false });
                raw.resize(want * 2, 0.0); out.resize(want * 2, 0.0);
            };
            let Some(c) = st.cur.clone().filter(|_| st.playing) else { still(st, &mut raw, &mut out); break };
            if st.need > 0.0 && (c.ready.load(SeqCst) && (c.whole.load(SeqCst) || c.level() >= st.need) || c.dead.lock().unwrap().is_some()) { st.need = 0.0; }
            let Some(mut p) = (if st.need > 0.0 { None } else { c.take() }) else {
                let dead = c.dead.lock().unwrap().clone();
                if let Some(e) = dead.clone() { self.say(Event::Error(c.song.id, e)); }
                if dead.is_some() || c.ended() {
                    if let Some(Held::Jump) = st.held { st.held = None; }
                    self.advance(st);
                    continue;
                }
                if !st.starved { st.starved = true; self.say(Event::Buffering(true)); if st.need == 0.0 { st.need = AGAIN; } }
                // Nothing to fade: carry out what's waiting. After a drop-out come back without a click.
                if st.level > 0.0 && st.rise.is_none() { st.rise = Some(DECLICK); }
                st.level = 0.0;
                self.flush(st);
                still(st, &mut raw, &mut out);
                break;
            };
            // Starting from silence at another rate: the device is reopened, which drops what it holds, so let the fade play out first.
            if self.fixed.is_none() && st.out != 0 && st.rise.is_some() && p.rate != st.out {
                if st.hold == 0 { st.hold = (self.buffer * 100.0) as u32 + 4; }
                st.hold -= 1;
                if st.hold > 0 { *c.left.lock().unwrap() = Some(p); still(st, &mut raw, &mut out); break }
                st.out = p.rate;
            }
            if p.rate != rate { if raw.is_empty() { rate = p.rate; st.rate = rate; } else { *c.left.lock().unwrap() = Some(p); break } }
            if st.starved { st.starved = false; self.say(Event::Buffering(false)); }
            if let Some(secs) = st.rise.take() { st.level = 0.0; self.ramp(st, 1.0, secs); }
            st.marks.push_back(Mark { at: when, id: c.song.id, pos: p.pos, moving: true });
            let n = ((want - have) * 2).min(p.data.len() - p.off);
            let step = if st.secs > 0.0 { 1.0 / (st.secs * rate as f64) } else { 1.0 };
            let mut done = 0;
            let tail = (DECLICK * rate as f64) as usize * 2;
            if p.data.len() - p.off - n < tail && c.dry() { p.doomed = true; }
            for f in p.data[p.off..p.off + n].as_chunks::<2>().0 {
                let left = p.data.len() - p.off - done;
                if st.level != st.target { st.level = if st.level < st.target { (st.level + step).min(st.target) } else { (st.level - step).max(st.target) }; }
                let v = (st.level * st.level) as f32 * c.song.gain * if p.doomed && left < tail { (left as f32 / tail as f32).powi(2) } else { 1.0 };
                raw.extend(f); out.extend([f[0] * v, f[1] * v]);
                done += 2;
                if st.level == 0.0 && st.target == 0.0 && st.held.is_some() { break }
            }
            p.off += done;
            p.pos += (done / 2) as f64 / rate as f64;
            if p.off < p.data.len() { *c.left.lock().unwrap() = Some(p); } else if p.doomed && st.rise.is_none() { st.rise = Some(DECLICK); }
            if st.level == 0.0 && st.target == 0.0 { self.flush(st); }
        }
        while st.marks.len() > 2000 { st.marks.pop_front(); }
        (rate, raw, out)
    }
    fn feed(&self) {
        let (mut at, mut set) = (0u64, 0u32);
        let mut st = self.st.lock().unwrap();
        while st.cur.is_none() && !self.stop.load(SeqCst) { st = self.wake.wait_timeout(st, Duration::from_millis(100)).unwrap().0; }
        // Wait a moment for the first song, so that the output opens at its rate.
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(3) {
            if let Some(c) = st.cur.clone() && (c.whole.load(SeqCst) || c.level() >= START) && let Some(p) = c.take() { st.rate = p.rate; *c.left.lock().unwrap() = Some(p); st.need = 0.0; break }
            st = self.wake.wait_timeout(st, Duration::from_millis(5)).unwrap().0;
        }
        let first = self.fixed.unwrap_or(if st.rate > 0 { st.rate } else { 48000 });
        drop(st);
        let fixed = |r: u32| self.fix.set_property("caps", gst::Caps::builder("audio/x-raw").field("rate", r as i32).build());
        fixed(first);
        let mut outrate = first;
        self.st.lock().unwrap().out = first;
        let _ = self.out.set_state(gst::State::Playing);
        while !self.stop.load(SeqCst) {
            let nap = self.nap.swap(0, SeqCst);
            if nap > 0 { std::thread::sleep(Duration::from_millis(nap)); }
            let mut st = self.st.lock().unwrap();
            if !st.playing { st.quiet += 1; } else { st.quiet = 0; }
            // Enough silence behind the fade that nothing of it is left in the sink: let the device sleep.
            if st.quiet as f64 * 0.01 > self.buffer + 0.1 {
                let _ = self.out.set_state(gst::State::Paused);
                while !st.playing && !self.stop.load(SeqCst) { st = self.wake.wait_timeout(st, Duration::from_millis(100)).unwrap().0; }
                let _ = self.out.set_state(gst::State::Playing);
            }
            // The feeder was held up and the sink ran dry: carry on from now rather than write into the past.
            // (Not the position: that stops at the last sample written.)
            if let Some(h) = self.out.current_running_time().map(|t| t.nseconds()) && at > 0 && h > at { eprintln!("  output ran dry by {:.0} ms", (h - at) as f64 / 1e6); at = h + (self.buffer * 1e9) as u64 / 2; }
            let (rate, raw, out) = self.block(&mut st, at);
            let wants = st.out;
            let frames = raw.len() / 2;
            st.tap.push_back((at, rate, raw));
            while st.tap.len() > 150 { st.tap.pop_front(); }
            drop(st);
            if rate != set {
                set = rate;
                self.src.set_caps(Some(&gst_audio::AudioCapsBuilder::new_interleaved().format(gst_audio::AUDIO_FORMAT_F32).channels(2).rate(rate as i32).build()));
            }
            if wants != outrate { outrate = wants; fixed(wants); }
            let mut b = gst::Buffer::from_slice(out.iter().flat_map(|f| f.to_ne_bytes()).collect::<Vec<u8>>());
            let dur = frames as u64 * 1_000_000_000 / rate as u64;
            { let b = b.get_mut().unwrap(); b.set_pts(gst::ClockTime::from_nseconds(at)); b.set_duration(gst::ClockTime::from_nseconds(dur)); }
            at += dur;
            self.written.store(at, SeqCst);
            if self.src.push_buffer(b).is_err() { std::thread::sleep(Duration::from_millis(10)); }
        }
        let _ = self.out.set_state(gst::State::Null);
        let st = self.st.lock().unwrap();
        st.cur.iter().chain(&st.ahead).for_each(|d| d.close());
    }
}
impl Player for Own {
    fn play(&self, songs: Vec<Song>, pos: f64) {
        let mut st = self.0.st.lock().unwrap();
        for d in st.cur.take().into_iter().chain(st.ahead.drain(..).collect::<Vec<_>>()) { d.close(); }
        st.later = songs.into();
        let s = st.later.pop_front().unwrap();
        st.cur = Some(Deck::open(s, pos));
        self.0.refill(&mut st);
        st.playing = true; st.level = 1.0; st.target = 1.0; st.held = None; st.rise = None; st.need = START;
        self.0.wake.notify_all();
    }
    fn set_next(&self, songs: Vec<Song>) {
        let mut st = self.0.st.lock().unwrap();
        for d in st.ahead.drain(..) { d.close(); }
        st.later = songs.into();
        self.0.refill(&mut st);
    }
    fn pause(&self) {
        let mut st = self.0.st.lock().unwrap();
        self.0.flush(&mut st);
        st.held = Some(Held::Pause);
        self.0.ramp(&mut st, 0.0, FADE_PAUSE);
    }
    fn resume(&self) {
        let mut st = self.0.st.lock().unwrap();
        if let Some(Held::Pause) = st.held { st.held = None; self.0.ramp(&mut st, 1.0, FADE_PLAY); return }
        st.playing = true; st.rise = Some(FADE_PLAY);
        self.0.wake.notify_all();
    }
    fn seek(&self, pos: f64) {
        let mut st = self.0.st.lock().unwrap();
        self.0.flush(&mut st);
        if st.playing { st.held = Some(Held::Seek(pos)); self.0.ramp(&mut st, 0.0, DECLICK); } else { self.0.act(&mut st, Held::Seek(pos)); }
    }
    fn skip(&self) {
        let mut st = self.0.st.lock().unwrap();
        self.0.flush(&mut st);
        if st.playing { st.held = Some(Held::Jump); self.0.ramp(&mut st, 0.0, FADE_OUT); }
        else { self.0.act(&mut st, Held::Jump); st.playing = true; self.0.wake.notify_all(); }
    }
    fn heard(&self) -> Option<(u32, f64)> { self.0.heard() }
    fn ahead(&self) -> (f64, f64) {
        let tap = self.0.heard_time().map_or(0.0, |h| self.0.written.load(SeqCst) as f64 - h as f64) / 1e9;
        let st = self.0.st.lock().unwrap();
        (tap, tap + st.cur.iter().chain(&st.ahead).map(|d| d.level()).sum::<f64>())
    }
    fn events(&self) -> Vec<(Instant, Event)> { self.0.ev.lock().unwrap().clone() }
    fn stop(&self) { self.0.stop.store(true, SeqCst); self.0.wake.notify_all(); std::thread::sleep(Duration::from_millis(300)); }
}
