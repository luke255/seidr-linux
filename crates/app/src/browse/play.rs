//! The one place pages start music from.

use seidr_core::{queue::Context, server::model::Song};
use seidr_i18n::tr;

use crate::{backend, sheets::Layer, window::Window};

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
pub fn from_here(songs: &[Song], at: usize, from: From) {
    start(songs, Some(at), None, from);
}

/// The page's Play or Shuffle button, which opens Now Playing as well.
pub fn all(window: &Window, songs: &[Song], shuffle: bool, from: From) {
    if start(songs, None, Some(shuffle), from) {
        window.open_sheet(Layer::NowPlaying);
    }
}

/// In place of what's playing. What's in Next in queue stays.
fn start(songs: &[Song], at: Option<usize>, shuffle: Option<bool>, from: From) -> bool {
    let Ok(engine) = backend::engine() else { return false };
    let context = Context { name: from.name, playlist: from.playlist, art: from.picture };
    let started = engine.queue.start(songs, at, &context, shuffle);
    if let Some(counts) = from.counts.filter(|_| started) {
        engine.plays.record(&counts);
    }
    started
}

pub fn queue(window: &Window, song: &Song) {
    let Ok(engine) = backend::engine() else { return };
    if engine.queue.add(std::slice::from_ref(song)) > 0 {
        window.toasts().say(&tr!(menu_added_to_queue, count = 1));
    }
}
