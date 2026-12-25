//! MilkDrop, which draws what's playing: projectM on a thread of its own, with an OpenGL context of its own that shares its
//! textures with GTK's. No GTK here: whoever shows it hands over GTK's context as two addresses, tells it when the screen
//! refreshes, and takes finished frames. docs/prototypes/projectm.md has why it's done this way.
//!
//! What's next, how well it's drawn and when are `core::vis`'s to say; the presets and what's remembered, `engine::vis`'s.

mod egl;
mod glyphs;
mod projectm;
mod render;

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use seidr_engine::vis::Visualiser;

pub use egl::Share;
pub use projectm::version;

/// What it's to draw, and for whom.
pub struct Setup {
    /// GTK's OpenGL. None: frames come as pixels, which is slower.
    pub share: Option<Share>,
    pub vis: Arc<Visualiser>,
    pub hear: Hear,
    /// Just this one, for as long as it's open.
    pub preview: Option<String>,
    /// There's a frame, or news. From the thread that draws.
    pub wake: Arc<dyn Fn() + Send + Sync>,
}

/// Adds what's been heard since the last time, in stereo, and says at what rate, and how much more is ready
/// (`engine::vis::Ears`).
pub type Hear = Box<dyn FnMut(&mut Vec<f32>) -> (u32, Duration) + Send>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Logo {
    #[default]
    None,
    Eth,
    /// luke255's.
    Circles,
}

/// What it's told.
enum Cmd {
    Next,
    Previous,
    Hide,
    Logo(Logo),
}

/// What there is to say of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Told {
    /// The one that's on, by its path in the pack.
    pub preset: Option<String>,
    /// The frame rate, the size and so on.
    pub stats: String,
    /// It can't draw here at all.
    pub failed: bool,
}

/// A finished frame, in device pixels, the right way up.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub picture: Picture,
}

pub enum Picture {
    /// A texture in the shared context, there to be read until the lease is dropped.
    Texture(u32, Lease),
    /// Four bytes a pixel: red, green, blue and one that's full.
    Pixels(Vec<u8>),
}

/// Gives the texture back to be drawn on again.
pub struct Lease {
    at: usize,
    back: mpsc::Sender<usize>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        // The thread may be gone.
        let _ = self.back.send(self.at);
    }
}

#[derive(Default)]
struct Bell {
    cmds: Vec<Cmd>,
    /// The last refresh of the screen, in microseconds, and how many there have been.
    refresh: i64,
    count: u64,
    size: (u32, u32),
    stop: bool,
}

#[derive(Default)]
struct Desk {
    bell: Mutex<Bell>,
    rings: Condvar,
    frame: Mutex<Option<Frame>>,
    told: Mutex<Told>,
    hz: AtomicU32,
    /// A wake-up's on its way.
    woken: AtomicBool,
}

/// Nothing that's kept here is ever half-changed.
fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// It draws for as long as this is kept, at every refresh it's told of. Dropping it stops it, without waiting.
pub struct Renderer {
    desk: Arc<Desk>,
    thread: Option<JoinHandle<()>>,
}

impl Renderer {
    pub fn start(setup: Setup) -> Renderer {
        let desk = Arc::new(Desk::default());
        let of = desk.clone();
        let thread = std::thread::Builder::new().name("visualiser".into()).spawn(move || render::run(setup, &of));
        if let Err(e) = &thread {
            log::warn!("no thread for the visualiser: {e}");
            lock(&desk.told).failed = true;
        }
        Renderer { desk, thread: thread.ok() }
    }

    fn ring(&self, f: impl FnOnce(&mut Bell)) {
        f(&mut lock(&self.desk.bell));
        self.desk.rings.notify_one();
    }

    /// The screen's refreshed, at `at` microseconds. While there are none it rests.
    pub fn refreshed(&self, at: i64) {
        self.ring(|bell| (bell.refresh, bell.count) = (at, bell.count + 1));
    }

    /// How many times a second it does.
    pub fn set_screen(&self, hz: f32) {
        self.desk.hz.store(hz.to_bits(), Relaxed);
    }

    /// The size it's shown at, in device pixels.
    pub fn set_size(&self, width: u32, height: u32) {
        self.ring(|bell| bell.size = (width, height));
    }

    pub fn next(&self) {
        self.ring(|bell| bell.cmds.push(Cmd::Next));
    }

    pub fn previous(&self) {
        self.ring(|bell| bell.cmds.push(Cmd::Previous));
    }

    /// The one that's on goes for good, and the next comes.
    pub fn hide(&self) {
        self.ring(|bell| bell.cmds.push(Cmd::Hide));
    }

    pub fn set_logo(&self, logo: Logo) {
        self.ring(|bell| bell.cmds.push(Cmd::Logo(logo)));
    }

    /// The newest frame, if it hasn't been taken.
    pub fn frame(&self) -> Option<Frame> {
        self.desk.woken.store(false, Relaxed);
        lock(&self.desk.frame).take()
    }

    pub fn told(&self) -> Told {
        lock(&self.desk.told).clone()
    }

    /// It's stopped, and everything it held is given back. For whoever closes the app, or a test.
    pub fn is_over(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    pub fn stop(&self) {
        self.ring(|bell| bell.stop = true);
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        self.stop();
    }
}
