//! Where the sound goes: one stream to the system that never seeks, flushes or stops between songs, only silence when
//! there's nothing to play.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gst::prelude::*;
use gst_audio::prelude::StreamVolumeExt;

use crate::lock;

/// How much sound is written ahead of what's heard.
pub const BUFFER: Duration = Duration::from_millis(100);

/// Sound, in stereo, for the next while.
pub struct Block {
    /// When it's to be heard, in ns since the first there ever was.
    pub at: u64,
    pub rate: u32,
    pub data: Vec<f32>,
}

/// What the mixer writes to. The real one is [`System`]; tests have one with no clock.
pub trait Output: Send {
    /// Starts at `rate`, with the first block at `at`. Whatever it held is dropped.
    fn open(&mut self, rate: u32, at: u64) -> Result<(), String>;
    fn close(&mut self);
    /// Waits until there's room.
    fn write(&mut self, block: Block) -> Result<(), String>;
    /// Lets the device sleep, or wakes it. Only once all that was written has been heard.
    fn sleep(&mut self, asleep: bool);
    /// Now, on the clock that `at` is measured by: past what's been written if it ran dry.
    fn now(&self) -> Option<u64>;
    /// What's being heard, for anybody to ask at any time.
    fn ear(&self) -> Arc<dyn Ear>;
    /// Sound may be late here. False if it waits for the songs instead: only in tests.
    fn is_live(&self) -> bool {
        true
    }
}

pub trait Ear: Send + Sync {
    /// The `at` of what's being heard, or None while nothing can be.
    fn heard(&self) -> Option<u64>;
    /// The volume the user's set for this app, from 0 to 1, as the system's own slider shows it.
    fn volume(&self) -> Option<f64> {
        None
    }
    fn set_volume(&self, _to: f64) {}
}

/// Makes the last element. Tests pass a pretend sound card.
pub type Sink = Box<dyn Fn() -> Result<gst::Element, String> + Send>;

struct Line {
    pipe: gst::Pipeline,
    src: gst_app::AppSrc,
    sink: gst::Element,
    /// What the pipeline's zero is on our clock.
    base: u64,
    rate: u32,
}

#[derive(Default)]
struct Shared {
    line: Mutex<Option<Line>>,
    /// Asked for while there was no line.
    volume: Mutex<Option<f64>>,
}

pub struct System {
    make: Sink,
    shared: Arc<Shared>,
}

/// The system's own sound server. `tag` marks our stream among all the others there.
pub fn pulse(app_id: &str, tag: &str) -> Sink {
    let (app_id, tag) = (app_id.to_owned(), tag.to_owned());
    Box::new(move || {
        let props = gst::Structure::builder("props")
            .field("media.role", "music")
            .field("application.id", &app_id)
            .field("application.icon_name", &app_id)
            .field(super::outputs::TAG, &tag)
            .build();
        gst::ElementFactory::make("pulsesink")
            .property("client-name", "Seiðr")
            .property("stream-properties", &props)
            .property("buffer-time", BUFFER.as_micros() as i64)
            .build()
            .map_err(|_| "GStreamer has no pulsesink".to_owned())
    })
}

impl System {
    pub fn new(make: Sink) -> System {
        System { make, shared: Arc::default() }
    }

    fn trouble(line: &Line) -> Option<String> {
        let m = line.pipe.bus()?.pop_filtered(&[gst::MessageType::Error])?;
        match m.view() {
            gst::MessageView::Error(e) => Some(e.error().to_string()),
            _ => None,
        }
    }
}

impl Output for System {
    fn open(&mut self, rate: u32, at: u64) -> Result<(), String> {
        self.close();
        let went = |e: gst::glib::BoolError| e.to_string();
        let make = |name: &str| gst::ElementFactory::make(name).build().map_err(went);
        let pipe = gst::Pipeline::new();
        let src = gst_app::AppSrc::builder()
            .format(gst::Format::Time)
            .block(true)
            .max_time(gst::ClockTime::from_mseconds(10))
            .max_bytes(0)
            .max_buffers(0)
            .build();
        let (convert, resample, sink) = (make("audioconvert")?, make("audioresample")?, (self.make)()?);
        // Every song in this line is brought to its first one's rate. A new line has another.
        let fixed = make("capsfilter")?;
        fixed.set_property("caps", gst::Caps::builder("audio/x-raw").field("rate", rate as i32).build());
        let all = [src.upcast_ref(), &convert, &resample, &fixed, &sink];
        pipe.add_many(all).map_err(went)?;
        gst::Element::link_many(all).map_err(went)?;
        if let Err(e) = pipe.set_state(gst::State::Playing) {
            let line = Line { pipe, src, sink, base: at, rate: 0 };
            let why = System::trouble(&line).unwrap_or_else(|| e.to_string());
            let _ = line.pipe.set_state(gst::State::Null);
            return Err(why);
        }
        if let Some(v) = lock(&self.shared.volume).take() {
            set_volume(&sink, v);
        }
        *lock(&self.shared.line) = Some(Line { pipe, src, sink, base: at, rate: 0 });
        Ok(())
    }

    fn close(&mut self) {
        let line = lock(&self.shared.line).take();
        if let Some(line) = line {
            let _ = line.pipe.set_state(gst::State::Null);
        }
    }

    fn write(&mut self, block: Block) -> Result<(), String> {
        let src = {
            let mut line = lock(&self.shared.line);
            let Some(line) = line.as_mut() else { return Err("closed".into()) };
            if let Some(e) = System::trouble(line) {
                return Err(e);
            }
            if line.rate != block.rate {
                line.rate = block.rate;
                let caps = gst_audio::AudioCapsBuilder::new_interleaved()
                    .format(gst_audio::AUDIO_FORMAT_F32)
                    .channels(2)
                    .rate(block.rate as i32);
                line.src.set_caps(Some(&caps.build()));
            }
            (line.src.clone(), line.base)
        };
        let (src, base) = src;
        let frames = block.data.len() as u64 / 2;
        let bytes: Vec<u8> = block.data.iter().flat_map(|f| f.to_ne_bytes()).collect();
        let mut buffer = gst::Buffer::from_mut_slice(bytes);
        if let Some(b) = buffer.get_mut() {
            b.set_pts(gst::ClockTime::from_nseconds(block.at - base));
            b.set_duration(gst::ClockTime::from_nseconds(frames * 1_000_000_000 / u64::from(block.rate)));
        }
        // Not with the lock: this waits, and anybody may ask what's heard.
        src.push_buffer(buffer).map(|_| ()).map_err(|e| e.to_string())
    }

    fn sleep(&mut self, asleep: bool) {
        if let Some(line) = lock(&self.shared.line).as_ref() {
            let _ = line.pipe.set_state(if asleep { gst::State::Paused } else { gst::State::Playing });
        }
    }

    fn now(&self) -> Option<u64> {
        // Not the position, which stops at the last sample written.
        let line = lock(&self.shared.line);
        let line = line.as_ref()?;
        Some(line.base + line.pipe.current_running_time()?.nseconds())
    }

    fn ear(&self) -> Arc<dyn Ear> {
        self.shared.clone()
    }
}

impl Drop for System {
    fn drop(&mut self) {
        self.close();
    }
}

impl Ear for Shared {
    fn heard(&self) -> Option<u64> {
        let line = lock(&self.line);
        let line = line.as_ref()?;
        Some(line.base + line.pipe.query_position::<gst::ClockTime>()?.nseconds())
    }

    fn volume(&self) -> Option<f64> {
        let line = lock(&self.line);
        let sink = line.as_ref()?.sink.clone();
        drop(line);
        Some(sink.dynamic_cast::<gst_audio::StreamVolume>().ok()?.volume(gst_audio::StreamVolumeFormat::Cubic))
    }

    fn set_volume(&self, to: f64) {
        match lock(&self.line).as_ref() {
            Some(line) => set_volume(&line.sink, to),
            None => *lock(&self.volume) = Some(to),
        }
    }
}

fn set_volume(sink: &gst::Element, to: f64) {
    if let Some(v) = sink.dynamic_cast_ref::<gst_audio::StreamVolume>() {
        v.set_volume(gst_audio::StreamVolumeFormat::Cubic, to.clamp(0.0, 1.0));
    }
}
