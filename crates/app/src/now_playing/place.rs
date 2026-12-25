//! Where the song is, for the bar and the lyrics, which must agree.

use std::cell::{Cell, RefCell};

use gtk::{glib, prelude::*};

use crate::{backend, together, window::Window};

/// How long a seek may take before the player's believed again, in microseconds.
const PATIENCE: i64 = 1_500_000;

pub struct Place {
    window: glib::WeakRef<Window>,
    /// Where it's been sent: the player's told, and gets there in a moment.
    sought: Cell<Option<(f64, i64)>>,
    /// The current place in the queue, by its key.
    key: RefCell<String>,
}

impl Place {
    pub fn new(window: &Window) -> Self {
        Self { window: window.downgrade(), sought: Cell::default(), key: RefCell::default() }
    }

    pub fn key(&self) -> String {
        self.key.borrow().clone()
    }

    /// Another song.
    pub fn is_at(&self, key: &str) {
        if *self.key.borrow() != key {
            self.key.replace(key.to_owned());
            self.sought.take();
        }
    }

    /// Seconds into the song.
    pub fn now(&self) -> f64 {
        let spot = backend::engine().ok().and_then(|e| e.queue.spot()).filter(|s| s.key == *self.key.borrow());
        let at = spot.map_or(0.0, |s| s.at);
        match self.sought.get() {
            Some((to, when)) if (at - to).abs() > 1.0 && glib::monotonic_time() - when < PATIENCE => to,
            _ => {
                self.sought.take();
                at
            }
        }
    }

    pub fn seek(&self, to: f64) {
        if !together::only_adds() {
            self.sought.set(Some((to, glib::monotonic_time())));
        }
        if let Some(window) = self.window.upgrade() {
            WidgetExt::activate_action(&window, "win.seek", Some(&to.to_variant())).ok();
        }
    }
}
