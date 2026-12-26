//! Now Playing left alone with the screen kept on, so that nothing burns in: after two minutes the controls fade away and the
//! rest draws in and dims. Side by side, the cover and the song swap sides every few minutes, when nobody would lose their
//! place in the lyrics. Stacked, it all moves somewhere else each minute. The first press only brings it back.

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

use adw::prelude::*;
use gtk::{gdk, glib};

use super::stage::Stage;
use crate::window::Window;

const AFTER: Duration = Duration::from_secs(120);
const MOVE: Duration = Duration::from_secs(60);
const SWAP: Duration = Duration::from_secs(5 * 60);
const SWAP_FADE_MS: u32 = 800;
/// The quiet a swap needs in lyrics, in ms: both fades, and time to find the next line.
pub const QUIET: i64 = 2 * SWAP_FADE_MS as i64 + 1400;
const LOOK: Duration = Duration::from_millis(250);
const SETTLE_MS: u32 = 2000;
const WAKE_MS: u32 = 250;
/// Every edge and corner, each far from the last.
const SPOTS: [(f32, f32); 9] =
    [(0.0, 0.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 0.0), (-1.0, -1.0), (1.0, 1.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)];

struct Resting {
    moved: Instant,
    swapped: Instant,
    /// The song that was on when a swap was due: it doesn't wait beyond that one.
    due: Option<String>,
}

pub struct Rest {
    window: glib::WeakRef<Window>,
    stage: Stage,
    /// Whether it may: the setting's on, there's a song, and this is what's showing.
    may: Box<dyn Fn() -> bool>,
    /// The current song's key.
    song: Box<dyn Fn() -> String>,
    /// Nobody would lose their place in the lyrics.
    quiet: Box<dyn Fn() -> bool>,
    touched: Cell<Instant>,
    resting: RefCell<Option<Resting>>,
    /// The press that woke it isn't over.
    waking: Cell<bool>,
    pointer: Cell<(f64, f64)>,
    spot: Cell<usize>,
    looking: RefCell<Option<glib::SourceId>>,
    fades: RefCell<[Option<adw::TimedAnimation>; 3]>,
}

impl Rest {
    /// `view` is all of it: what's pressed anywhere in it counts.
    pub fn new(
        window: &Window,
        view: &impl IsA<gtk::Widget>,
        stage: &Stage,
        may: impl Fn() -> bool + 'static,
        song: impl Fn() -> String + 'static,
        quiet: impl Fn() -> bool + 'static,
    ) -> Rc<Self> {
        let rest = Rc::new(Self {
            window: window.downgrade(),
            stage: stage.clone(),
            may: Box::new(may),
            song: Box::new(song),
            quiet: Box::new(quiet),
            touched: Cell::new(Instant::now()),
            resting: RefCell::default(),
            waking: Cell::default(),
            pointer: Cell::default(),
            spot: Cell::default(),
            looking: RefCell::default(),
            fades: RefCell::default(),
        });
        let events = gtk::EventControllerLegacy::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let weak = Rc::downgrade(&rest);
        events.connect_event(move |_, event| match weak.upgrade() {
            Some(rest) if rest.takes(event) => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        });
        view.add_controller(events);
        let weak = Rc::downgrade(&rest);
        // Another window's turn, or this one's again.
        window.connect_is_active_notify(move |_| {
            if let Some(rest) = weak.upgrade() {
                rest.touch();
            }
        });
        rest
    }

    /// Whenever what `may` goes by has changed.
    pub fn look(self: &Rc<Self>) {
        if !(self.may)() {
            if let Some(looking) = self.looking.take() {
                looking.remove();
            }
            self.touch();
        } else if self.looking.borrow().is_none() {
            self.touched.set(Instant::now());
            self.look_in(Duration::from_secs(1));
        }
    }

    fn look_in(self: &Rc<Self>, wait: Duration) {
        let weak = Rc::downgrade(self);
        let looking = glib::timeout_add_local_once(wait, move || {
            let Some(rest) = weak.upgrade() else { return };
            rest.looking.take();
            let wait = rest.minute();
            rest.look_in(wait);
        });
        self.looking.replace(Some(looking));
    }

    /// Does what's due, and says when to look again.
    fn minute(self: &Rc<Self>) -> Duration {
        let now = Instant::now();
        let mut resting = self.resting.borrow_mut();
        let Some(r) = &mut *resting else {
            if !self.alone() {
                self.touched.set(now);
            } else if self.touched.get().elapsed() >= AFTER {
                *resting = Some(Resting { moved: now, swapped: now, due: None });
                drop(resting);
                self.stage.set_cursor_from_name(Some("none"));
                self.stage.set_resting(true);
                self.fade(0, self.stage.depth(), 1.0, SETTLE_MS, |rest, depth| rest.stage.set_depth(depth));
                self.move_on();
            }
            return Duration::from_secs(1);
        };
        if now - r.moved >= MOVE {
            r.moved = now;
            self.move_on();
        }
        if now - r.swapped >= SWAP {
            let song = (self.song)();
            if r.due.get_or_insert_with(|| song.clone()) != &song || (self.quiet)() {
                (r.swapped, r.due) = (now, None);
                self.swap();
            } else {
                return LOOK;
            }
        }
        Duration::from_secs(1)
    }

    /// Nobody's at a menu or a question, where a press would seem to do nothing.
    fn alone(&self) -> bool {
        let Some(window) = self.window.upgrade() else { return false };
        let mut at = gtk::prelude::GtkWindowExt::focus(&window);
        while let Some(widget) = at {
            if widget.is::<gtk::Popover>() {
                return false;
            }
            at = widget.parent();
        }
        window.is_active() && window.visible_dialog().is_none()
    }

    fn move_on(self: &Rc<Self>) {
        let spot = (self.spot.get() + 1) % SPOTS.len();
        self.spot.set(spot);
        let ((x, y), (to_x, to_y)) = (self.stage.place(), SPOTS[spot]);
        self.fade(1, 0.0, 1.0, SETTLE_MS, move |rest, t| {
            let t = t as f32;
            rest.stage.set_place((x + (to_x - x) * t, y + (to_y - y) * t));
        });
    }

    fn swap(self: &Rc<Self>) {
        if !self.stage.is_wide() {
            return;
        }
        // Out to 1, over at the other side, and in again.
        let over = Cell::new(false);
        self.fade(2, 0.0, 2.0, 2 * SWAP_FADE_MS, move |rest, t| {
            if t >= 1.0 && !over.replace(true) {
                rest.stage.swap();
            }
            rest.stage.set_shown((1.0 - t).abs());
        });
    }

    fn fade(self: &Rc<Self>, which: usize, from: f64, to: f64, ms: u32, f: impl Fn(&Self, f64) + 'static) {
        let weak: Weak<Self> = Rc::downgrade(self);
        let target = adw::CallbackAnimationTarget::new(move |value| {
            if let Some(rest) = weak.upgrade() {
                f(&rest, value);
            }
        });
        let animation = adw::TimedAnimation::new(&self.stage, from, to, ms, target);
        animation.set_easing(if which == 2 { adw::Easing::Linear } else { adw::Easing::EaseInOutCubic });
        if let Some(before) = self.fades.borrow_mut()[which].replace(animation.clone()) {
            before.pause();
        }
        animation.play();
    }

    /// Somebody's here. True if it was resting, so that's all their press does.
    fn touch(self: &Rc<Self>) -> bool {
        self.touched.set(Instant::now());
        let was = self.resting.take().is_some();
        if was {
            self.stage.set_cursor(None);
            self.stage.set_resting(false);
            self.fade(0, self.stage.depth(), 0.0, WAKE_MS, |rest, depth| rest.stage.set_depth(depth));
            if let Some(swapping) = self.fades.borrow_mut()[2].take() {
                swapping.pause();
                self.stage.set_shown(1.0);
            }
        }
        was
    }

    /// What's pressed, before anything else hears of it. True: nothing else does.
    fn takes(self: &Rc<Self>, event: &gdk::Event) -> bool {
        use gdk::EventType::*;
        match event.event_type() {
            MotionNotify => {
                // It's told of the pointer whenever something moves beneath it, too.
                let (at, was) = (event.position().unwrap_or_default(), self.pointer.get());
                if (at.0 - was.0).hypot(at.1 - was.1) > 3.0 {
                    self.pointer.set(at);
                    self.touch();
                }
                self.waking.get()
            }
            ButtonPress | TouchBegin | KeyPress => {
                if self.touch() {
                    self.waking.set(true);
                }
                self.waking.get()
            }
            ButtonRelease | TouchEnd | TouchCancel | KeyRelease => {
                self.touch();
                self.waking.replace(false)
            }
            Scroll => self.touch(),
            TouchUpdate => self.waking.get(),
            _ => false,
        }
    }
}
