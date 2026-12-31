//! The one place pages start music from.

use gtk::prelude::*;
use seidr_core::{queue::Context, server::model::Song};
use seidr_i18n::tr;

use crate::{backend, connect::where_to, sheets::Layer, together, window::Window};

/// Where songs were played from, for the queue to say and for what depends on it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct From {
    /// The queue's name: an album's, a playlist's, "Search: blue".
    pub name: String,
    pub playlist: Option<String>,
    /// The playlist's own picture, or none if it's a mosaic.
    pub picture: Option<String>,
    /// What it counts as a play of, for Recent: a playlist's id or a built-in one's key.
    pub counts: Option<String>,
}

/// All that can play here now, from the song at `at`, which was pressed.
pub fn from_here(window: &Window, songs: &[Song], at: usize, from: From) {
    let window = window.downgrade();
    start(songs, Some(at), None, from, move || {
        // A kid's in somebody else's queue: the one that was picked is there now, among the others'.
        if let Some(window) = window.upgrade().filter(|_| together::only_adds()) {
            window.toasts().say(&tr!(menu_added_to_queue, count = 1));
        }
    });
}

/// The page's Play or Shuffle button, which opens Now Playing as well.
pub fn all(window: &Window, songs: &[Song], shuffle: bool, from: From) {
    let window = window.downgrade();
    start(songs, None, Some(shuffle), from, move || {
        if let Some(window) = window.upgrade() {
            window.open_sheet(Layer::NowPlaying);
        }
    });
}

/// From the first of them, in the order given. If that's what's playing, it plays on.
pub fn in_order(songs: &[Song], from: From) {
    let Ok(engine) = backend::engine() else { return };
    let songs = songs.to_vec();
    where_to::settle(&engine, move || {
        if let Ok(engine) = backend::engine() {
            engine.queue.carry_on(&songs, &Context { name: from.name, playlist: from.playlist, art: from.picture });
        }
    });
}

/// In place of what's playing, here or where they say. What's in Next in queue stays.
fn start(songs: &[Song], at: Option<usize>, shuffle: Option<bool>, from: From, started: impl FnOnce() + 'static) {
    let Ok(engine) = backend::engine() else { return };
    let songs = songs.to_vec();
    where_to::settle(&engine, move || {
        let Ok(engine) = backend::engine() else { return };
        let context = Context { name: from.name, playlist: from.playlist, art: from.picture };
        if !engine.queue.start(&songs, at, &context, shuffle) {
            return;
        }
        if let Some(counts) = from.counts.filter(|_| !together::only_adds()) {
            engine.plays.record(&counts);
        }
        started();
    });
}

pub fn queue(window: &Window, song: &Song) {
    let Ok(engine) = backend::engine() else { return };
    if engine.queue.add(std::slice::from_ref(song)) > 0 {
        window.toasts().say(&tr!(menu_added_to_queue, count = 1));
    }
}
