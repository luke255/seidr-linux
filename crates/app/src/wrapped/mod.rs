//! Wrapped!: a year in numbers, on Home, as a page and as a story. What a year looks like, down to the last ribbon, is
//! `core::wrapped`'s, and the engine makes them and plays the music; here they're drawn. Everything that moves does so
//! through [`moving::Moving`], which stops whenever it can't be seen.

pub mod backdrop;
pub mod banner;
pub mod card;
pub mod cover;
mod dates;
mod moving;
mod pages;
pub mod paint;
mod reader;
mod story;
pub mod text;

use gtk::prelude::*;
use seidr_core::wrapped::{Wrapped, is_current};

use crate::{backend, state::Kind, window::Window};
pub use moving::Moving;
pub use story::{follow, open};

/// The user's own Wrapped! that this playlist is.
pub fn of(playlist: &str) -> Option<Wrapped> {
    let engine = backend::engine().ok()?;
    let all = engine.library.wrapped().borrow().clone();
    all.iter().find(|w| w.playlist.id == playlist).cloned()
}

pub fn year_of(playlist: &str) -> Option<i32> {
    of(playlist).map(|w| w.year.into())
}

/// Whether it's one to ask them to look at: all of the year, this season's, and not seen by them on any device.
pub fn is_new(window: &Window, w: &Wrapped) -> bool {
    let guest = window.state().kind() == Some(Kind::Guest);
    let today = jiff::ZonedDateTime::now().date();
    let seen = || backend::engine().is_ok_and(|e| e.synced.watched().contains(&w.year.into()));
    !guest && w.stats.finished && is_current(w.year, today) && !seen()
}

/// Asked now and then while Seiðr is open: at the turn of a month one may leave the playlists for Past years.
pub fn look_at_the_date() {
    let today = std::cell::Cell::new(jiff::ZonedDateTime::now().date());
    gtk::glib::timeout_add_seconds_local(60, move || {
        let now = jiff::ZonedDateTime::now().date();
        if today.replace(now) != now
            && let Ok(engine) = backend::engine()
        {
            engine.library.new_day();
        }
        gtk::glib::ControlFlow::Continue
    });
}

/// How much larger than usual the desktop has its text.
fn text_scale(widget: &impl IsA<gtk::Widget>) -> f32 {
    let dpi = widget.settings().gtk_xft_dpi();
    if dpi > 0 { dpi as f32 / 1024.0 / 96.0 } else { 1.0 }
}
