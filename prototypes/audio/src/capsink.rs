//! A pretend sound card. It is a GstAudioSink, so it has the same ring buffer, clock and timing code as the real
//! sinks, but `write` keeps every sample (silence from a starved ring buffer included) and paces itself by the clock.
use gst::glib;
use gst_audio::subclass::prelude::*;
use std::{sync::{Arc, LazyLock, Mutex}, time::{Duration, Instant}};

#[derive(Default, Clone)]
pub struct Capture {
    pub data: Vec<f32>,
    /// (first frame, when it was heard)
    pub chunks: Vec<(usize, Instant)>,
    /// (first frame, rate) each time the device was opened
    pub opens: Vec<(usize, u32)>,
}
impl Capture {
    pub fn frames(&self) -> usize { self.data.len() / 2 }
    pub fn rate(&self) -> u32 { self.opens.last().map_or(48000, |o| o.1) }
    /// When a captured frame was heard.
    pub fn heard_at(&self, frame: usize) -> Option<Instant> {
        let i = self.chunks.partition_point(|c| c.0 <= frame).checked_sub(1)?;
        Some(self.chunks[i].1 + Duration::from_secs_f64((frame - self.chunks[i].0) as f64 / self.rate() as f64))
    }
    /// Which frame was being heard at `t`.
    pub fn frame_at(&self, t: Instant) -> usize {
        let Some(i) = self.chunks.partition_point(|c| c.1 <= t).checked_sub(1) else { return 0 };
        let f = self.chunks[i].0 + ((t - self.chunks[i].1).as_secs_f64() * self.rate() as f64) as usize;
        self.chunks.get(i + 1).map_or(f, |n| f.min(n.0))
    }
}
pub type Shared = Arc<Mutex<Capture>>;

#[derive(Default)]
pub struct Imp { cap: Mutex<Shared>, next: Mutex<Option<Instant>>, rate: Mutex<u32> }

#[glib::object_subclass]
impl ObjectSubclass for Imp { const NAME: &'static str = "SeidrCapSink"; type Type = CapSink; type ParentType = gst_audio::AudioSink; }
impl ObjectImpl for Imp {}
impl GstObjectImpl for Imp {}
impl ElementImpl for Imp {
    fn metadata() -> Option<&'static gst::subclass::ElementMetadata> {
        static M: LazyLock<gst::subclass::ElementMetadata> = LazyLock::new(|| gst::subclass::ElementMetadata::new("Capture", "Sink/Audio", "Pretend sound card", "Seidr"));
        Some(&*M)
    }
    fn pad_templates() -> &'static [gst::PadTemplate] {
        static T: LazyLock<Vec<gst::PadTemplate>> = LazyLock::new(|| {
            let caps = gst_audio::AudioCapsBuilder::new_interleaved().format(gst_audio::AUDIO_FORMAT_F32).channels(2).build();
            vec![gst::PadTemplate::new("sink", gst::PadDirection::Sink, gst::PadPresence::Always, &caps).unwrap()]
        });
        T.as_ref()
    }
}
impl BaseSinkImpl for Imp {}
impl AudioBaseSinkImpl for Imp {}
impl AudioSinkImpl for Imp {
    fn prepare(&self, spec: &mut gst_audio::AudioRingBufferSpec) -> Result<(), gst::LoggableError> {
        let rate = spec.audio_info().rate();
        *self.rate.lock().unwrap() = rate;
        let c = self.cap.lock().unwrap().clone();
        let mut c = c.lock().unwrap();
        let f = c.frames();
        c.opens.push((f, rate));
        *self.next.lock().unwrap() = None;
        Ok(())
    }
    fn unprepare(&self) -> Result<(), gst::LoggableError> { Ok(()) }
    fn write(&self, data: &[u8]) -> Result<i32, gst::LoggableError> {
        let now = Instant::now();
        let mut n = self.next.lock().unwrap();
        // A card that has run dry (paused) starts again from now.
        let at = n.filter(|n| *n + Duration::from_millis(60) > now).unwrap_or(now);
        if at > now { std::thread::sleep(at - now); }
        let frames = data.len() / 8;
        *n = Some(at + Duration::from_secs_f64(frames as f64 / *self.rate.lock().unwrap() as f64));
        let c = self.cap.lock().unwrap().clone();
        let mut c = c.lock().unwrap();
        let f = c.frames();
        c.chunks.push((f, at));
        c.data.extend(data.as_chunks::<4>().0.iter().map(|b| f32::from_ne_bytes(*b)));
        Ok(data.len() as i32)
    }
    fn delay(&self) -> u32 { 0 }
    fn reset(&self) { *self.next.lock().unwrap() = None; }
}
glib::wrapper! { pub struct CapSink(ObjectSubclass<Imp>) @extends gst_audio::AudioSink, gst_audio::AudioBaseSink, gst_base::BaseSink, gst::Element, gst::Object; }
impl CapSink {
    pub fn new() -> (CapSink, Shared) {
        let s: CapSink = glib::Object::new();
        let c = s.imp().cap.lock().unwrap().clone();
        (s, c)
    }
}
