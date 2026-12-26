//! Keeps the screen on. Each has its own hold, so letting go of one never undoes another's.

use std::cell::Cell;

use gtk::prelude::*;
use seidr_i18n::tr;

use crate::{backend, window::Window};

#[derive(Default)]
pub struct Awake(Cell<Option<u32>>);

impl Awake {
    pub fn set(&self, window: &Window, on: bool) {
        let Some(app) = window.application().and_then(|app| backend::still(&app.downgrade())) else { return };
        match self.0.take() {
            Some(held) if !on => app.uninhibit(held),
            None if on => {
                let why = tr!(playing_music_reason);
                let held = app.inhibit(Some(window), gtk::ApplicationInhibitFlags::IDLE, Some(why));
                self.0.set(Some(held).filter(|h| *h != 0));
            }
            as_it_was => self.0.set(as_it_was),
        }
    }
}
