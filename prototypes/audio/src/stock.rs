//! The two ready-made designs: playbin3 with about-to-finish, and uridecodebin3 per song into `concat`.
//! Both end in the same bin: volume (with ReplayGain set as each stream starts, in the streaming thread) then the sink.
use crate::{Event, Player, Song};
use gst::prelude::*;
use std::{collections::VecDeque, sync::{Arc, Mutex, atomic::{AtomicBool, Ordering::SeqCst}}, time::{Duration, Instant}};

struct Q { cur: Option<Song>, later: VecDeque<Song>, /** Handed to GStreamer, not heard yet */ given: VecDeque<Song>, level: f64, gain: f32, off: f64, bins: VecDeque<(u32, gst::Element, gst::Pad)> }
struct Inner { concat: Option<gst::Element>, pipe: gst::Pipeline, vol: gst::Element, sink: gst::Element, q: Mutex<Q>, ev: Mutex<Vec<(Instant, Event)>>, stop: AtomicBool, last: Mutex<Option<gst::ClockTime>>, wanted: AtomicBool, sought: AtomicBool }
#[derive(Clone)]
pub struct Stock(Arc<Inner>);

fn make(n: &str) -> gst::Element { gst::ElementFactory::make(n).build().unwrap() }
impl Inner {
    fn say(&self, e: Event) { self.ev.lock().unwrap().push((Instant::now(), e)); }
    fn apply(&self, q: &Q) { self.vol.set_property("volume", q.level * q.level * q.gain as f64); }
    fn fade(&self, to: f64, ms: u64) {
        let from = self.q.lock().unwrap().level;
        for i in 1..=(ms / 16).max(1) {
            { let mut q = self.q.lock().unwrap(); q.level = from + (to - from) * i as f64 / (ms / 16).max(1) as f64; self.apply(&q); }
            std::thread::sleep(Duration::from_millis(16));
        }
    }
    fn hand(&self, q: &mut Q) {
        let Some(s) = q.later.pop_front() else { return };
        match &self.concat {
            None => self.pipe.set_property("uri", &s.uri),
            Some(c) => {
                let b = gst::Bin::new();
                let (d, conv, f, que) = (make("uridecodebin3"), make("audioconvert"), make("capsfilter"), make("queue"));
                d.set_property("uri", &s.uri); d.set_property("caps", gst::Caps::new_empty_simple("audio/x-raw"));
                f.set_property("caps", gst_audio::AudioCapsBuilder::new_interleaved().format(gst_audio::AUDIO_FORMAT_F32).channels(2).build());
                que.set_property("max-size-time", 10_000_000_000u64); que.set_property("max-size-bytes", 0u32); que.set_property("max-size-buffers", 0u32);
                b.add_many([&d, &conv, &f, &que]).unwrap(); gst::Element::link_many([&conv, &f, &que]).unwrap();
                let to = conv.static_pad("sink").unwrap();
                d.connect_pad_added(move |_, p| if !to.is_linked() { let _ = p.link(&to); });
                let g = gst::GhostPad::with_target(&que.static_pad("src").unwrap()).unwrap();
                b.add_pad(&g).unwrap();
                self.pipe.add(&b).unwrap();
                let pad = c.request_pad_simple("sink_%u").unwrap();
                g.link(&pad).unwrap();
                q.bins.push_back((s.id, b.clone().upcast(), pad));
                b.sync_state_with_parent().unwrap();
            }
        }
        q.given.push_back(s);
    }
    fn unhand(&self, q: &mut Q, at: usize) {
        let (_, b, pad) = q.bins.remove(at).unwrap();
        // The pad first: it's holding the song's thread, and stopping that would wait for ever.
        if let Some(p) = pad.peer() { let _ = p.unlink(&pad); }
        self.concat.as_ref().unwrap().release_request_pad(&pad);
        let _ = b.set_state(gst::State::Null);
        let _ = self.pipe.remove(&b);
    }
}
impl Stock {
    pub fn new(sink: &gst::Element, concat: bool) -> Stock {
        let (pre, float, vol, conv, res) = (make("audioconvert"), make("capsfilter"), make("volume"), make("audioconvert"), make("audioresample"));
        float.set_property("caps", gst_audio::AudioCapsBuilder::new_interleaved().format(gst_audio::AUDIO_FORMAT_F32).build());
        let bin = gst::Bin::new();
        bin.add_many([&pre, &float, &vol, &conv, &res, sink]).unwrap();
        gst::Element::link_many([&pre, &float, &vol, &conv, &res, sink]).unwrap();
        let pad = gst::GhostPad::with_target(&pre.static_pad("sink").unwrap()).unwrap();
        bin.add_pad(&pad).unwrap();
        let (pipe, concat) = if concat {
            let (p, c) = (gst::Pipeline::new(), make("concat"));
            p.add_many([&c, bin.upcast_ref()]).unwrap(); c.link(&bin).unwrap();
            (p, Some(c))
        } else {
            let p = make("playbin3").downcast::<gst::Pipeline>().unwrap();
            p.set_property("audio-sink", &bin);
            p.set_property_from_str("flags", "audio+buffering");
            (p, None)
        };
        let q = Q { cur: None, later: Default::default(), given: Default::default(), level: 1.0, gain: 1.0, off: 0.0, bins: Default::default() };
        let i = Arc::new(Inner { concat, pipe, vol, sink: sink.clone(), q: Mutex::new(q), ev: Default::default(), stop: false.into(), last: Default::default(), wanted: true.into(), sought: false.into() });
        let w = Arc::downgrade(&i);
        pad.add_probe(gst::PadProbeType::EVENT_DOWNSTREAM | gst::PadProbeType::BUFFER, move |p, inf| {
            let Some(i) = w.upgrade() else { return gst::PadProbeReturn::Ok };
            match &inf.data {
                Some(gst::PadProbeData::Event(e)) if e.type_() == gst::EventType::StreamStart => {
                    let mut q = i.q.lock().unwrap();
                    if let Some(s) = q.given.front() { q.gain = s.gain; i.apply(&q); }
                }
                Some(gst::PadProbeData::Buffer(b)) => if let (Some(t), Some(ev)) = (b.pts(), p.sticky_event::<gst::event::Segment>(0)) {
                    *i.last.lock().unwrap() = ev.segment().downcast_ref::<gst::ClockTime>().and_then(|s| s.to_running_time(t)).map(|r| r + b.duration().unwrap_or_default());
                },
                _ => {}
            }
            gst::PadProbeReturn::Ok
        });
        if i.concat.is_none() {
            let w = Arc::downgrade(&i);
            i.pipe.connect("about-to-finish", false, move |_| { if let Some(i) = w.upgrade() { let mut q = i.q.lock().unwrap();
                if std::env::var("ATF").is_ok() { eprintln!("  about-to-finish, sought {}, given {:?}", i.sought.load(SeqCst), q.given.iter().map(|s| s.id).collect::<Vec<_>>()); }
                // After a seek it asks again for a song it was already given: give it the same one.
                if i.sought.swap(false, SeqCst) && let Some(s) = q.given.front() { i.pipe.set_property("uri", &s.uri); return None }
                i.hand(&mut q); } None });
        }
        let t = i.clone();
        std::thread::spawn(move || {
            let bus = t.pipe.bus().unwrap();
            while !t.stop.load(SeqCst) {
                let Some(m) = bus.timed_pop(gst::ClockTime::from_mseconds(20)) else { continue };
                match m.view() {
                    gst::MessageView::StreamStart(_) => {
                        let mut q = t.q.lock().unwrap();
                        if let Some(s) = q.given.pop_front() {
                            let id = s.id;
                            q.cur = Some(s);
                            if t.concat.is_some() {
                                while q.bins.front().is_some_and(|b| b.0 != id) { t.unhand(&mut q, 0); }
                                if q.given.is_empty() { t.hand(&mut q); }
                            }
                            t.say(Event::Heard(id));
                        }
                    }
                    gst::MessageView::Buffering(b) => {
                        // As the documentation asks: pause below 100, play at 100.
                        let p = b.percent();
                        let was = t.ev.lock().unwrap().iter().rev().find_map(|e| if let Event::Buffering(b) = e.1 { Some(b) } else { None }).unwrap_or(false);
                        if p < 100 && !was { t.say(Event::Buffering(true)); let _ = t.pipe.set_state(gst::State::Paused); }
                        if p >= 100 && was { t.say(Event::Buffering(false)); if t.wanted.load(SeqCst) { let _ = t.pipe.set_state(gst::State::Playing); } }
                    }
                    gst::MessageView::Error(e) => { let id = t.q.lock().unwrap().cur.as_ref().map_or(0, |c| c.id); t.say(Event::Error(id, e.error().to_string())); }
                    gst::MessageView::Eos(_) => t.say(Event::End),
                    _ => {}
                }
            }
            let _ = t.pipe.set_state(gst::State::Null);
        });
        Stock(i)
    }
    fn restart(&self, songs: Vec<Song>, pos: f64) {
        let i = &self.0;
        let _ = i.pipe.set_state(gst::State::Ready);
        let mut q = i.q.lock().unwrap();
        if i.concat.is_some() { while !q.bins.is_empty() { i.unhand(&mut q, 0); } }
        q.given.clear(); q.later = songs.into(); q.off = 0.0;
        if q.later[0].reopen { q.off = pos.floor(); let u = format!("{}?timeOffset={}", q.later[0].uri, pos as u64); q.later[0].uri = u; }
        i.hand(&mut q);
        let off = q.off;
        drop(q);
        if pos > 0.0 && off == 0.0 {
            let _ = i.pipe.set_state(gst::State::Paused); let _ = i.pipe.state(gst::ClockTime::from_seconds(5));
            let _ = i.pipe.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, gst::ClockTime::from_seconds_f64(pos));
        }
        let _ = i.pipe.set_state(gst::State::Playing);
    }
}
impl Player for Stock {
    fn play(&self, songs: Vec<Song>, pos: f64) { self.restart(songs, pos); }
    fn set_next(&self, songs: Vec<Song>) {
        let i = &self.0;
        let mut q = i.q.lock().unwrap();
        q.later = songs.into();
        if q.given.is_empty() { return }
        // Already handed over: playbin3 is given the new address over the old one; concat's waiting song is taken out.
        q.given.clear();
        if i.concat.is_some() { while q.bins.len() > 1 { let l = q.bins.len() - 1; i.unhand(&mut q, l); } }
        i.hand(&mut q);
    }
    fn pause(&self) { self.0.wanted.store(false, SeqCst); self.0.fade(0.0, 250); let _ = self.0.pipe.set_state(gst::State::Paused); let mut q = self.0.q.lock().unwrap(); q.level = 1.0; self.0.apply(&q); }
    fn resume(&self) { self.0.wanted.store(true, SeqCst); { let mut q = self.0.q.lock().unwrap(); q.level = 0.0; self.0.apply(&q); } let _ = self.0.pipe.set_state(gst::State::Playing); self.0.fade(1.0, 250); }
    fn seek(&self, pos: f64) {
        let c = self.0.q.lock().unwrap().cur.clone();
        if let Some(mut c) = c && c.reopen {
            c.uri = c.uri.split('?').next().unwrap().into();
            let songs = { let q = self.0.q.lock().unwrap(); std::iter::once(c).chain(q.given.iter().cloned()).chain(q.later.iter().cloned()).collect() };
            return self.restart(songs, pos);
        }
        if !self.0.q.lock().unwrap().given.is_empty() { self.0.sought.store(true, SeqCst); }
        if let Err(e) = self.0.pipe.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, gst::ClockTime::from_seconds_f64(pos)) { eprintln!("  seek failed: {e}"); }
    }
    fn skip(&self) {
        self.0.fade(0.0, 150);
        let songs: Vec<Song> = { let q = self.0.q.lock().unwrap(); q.given.iter().cloned().chain(q.later.iter().cloned()).collect() };
        if self.0.concat.is_some() {
            // Its waiting song is already decoded: take the current one out and it carries on.
            let mut q = self.0.q.lock().unwrap(); self.0.unhand(&mut q, 0);
        } else { self.restart(songs, 0.0); }
        self.0.fade(1.0, 200);
    }
    fn heard(&self) -> Option<(u32, f64)> {
        let p = self.0.pipe.query_position::<gst::ClockTime>()?.nseconds() as f64 / 1e9;
        let q = self.0.q.lock().unwrap();
        q.cur.as_ref().map(|c| (c.id, p + q.off))
    }
    fn ahead(&self) -> (f64, f64) {
        let now = self.0.pipe.clock().zip(self.0.pipe.base_time()).map(|(c, b)| c.time().saturating_sub(b));
        let a = self.0.last.lock().unwrap().zip(now).map_or(0.0, |(l, n)| l.nseconds() as f64 / 1e9 - n.nseconds() as f64 / 1e9);
        let _ = &self.0.sink;
        (a, a)
    }
    fn events(&self) -> Vec<(Instant, Event)> { self.0.ev.lock().unwrap().clone() }
    fn stop(&self) { self.0.stop.store(true, SeqCst); std::thread::sleep(Duration::from_millis(300)); }
}
