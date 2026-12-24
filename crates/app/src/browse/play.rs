//! The one place pages start music from. Whatever plays it says so with [`connect`]; until then nothing here offers to.

use std::{cell::RefCell, rc::Rc};

use seidr_core::server::model::Song;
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

pub struct Start {
    /// All of them can be played.
    pub songs: Vec<Song>,
    /// The first one, in `songs`.
    pub at: usize,
    /// None leaves shuffle as it is.
    pub shuffle: Option<bool>,
    pub from: From,
}

pub trait Player {
    /// In place of what's playing. What's in Next in queue stays.
    fn play(&self, start: Start);
    /// To the end of Next in queue.
    fn queue(&self, songs: Vec<Song>);
}

thread_local!(static PLAYER: RefCell<Option<Rc<dyn Player>>> = const { RefCell::new(None) });

pub fn connect(player: Rc<dyn Player>) {
    PLAYER.replace(Some(player));
}

fn player() -> Option<Rc<dyn Player>> {
    PLAYER.with_borrow(Clone::clone)
}

/// Whether there's anything to play with. Without it, leave out the buttons.
pub fn can() -> bool {
    player().is_some()
}

/// Without those a kid may not play, and where `at` is among the rest.
fn playable(songs: &[Song], at: usize) -> (Vec<Song>, usize) {
    let before = songs.iter().take(at).filter(|s| !s.locked).count();
    let songs: Vec<Song> = songs.iter().filter(|s| !s.locked).cloned().collect();
    let last = songs.len().saturating_sub(1);
    (songs, before.min(last))
}

/// From the song at `at`, which was pressed.
pub fn from_here(songs: &[Song], at: usize, from: From) {
    start(songs, at, None, from);
}

/// The page's Play or Shuffle button, which opens Now Playing as well.
pub fn all(window: &Window, songs: &[Song], shuffle: bool, from: From) {
    if start(songs, 0, Some(shuffle), from) {
        window.open_sheet(Layer::NowPlaying);
    }
}

fn start(songs: &[Song], at: usize, shuffle: Option<bool>, from: From) -> bool {
    let (songs, at) = playable(songs, at);
    let Some(player) = player().filter(|_| !songs.is_empty()) else { return false };
    if let (Some(playlist), Ok(engine)) = (&from.counts, backend::engine()) {
        engine.plays.record(playlist);
    }
    player.play(Start { songs, at, shuffle, from });
    true
}

pub fn queue(window: &Window, song: &Song) {
    if let Some(player) = player().filter(|_| !song.locked) {
        player.queue(vec![song.clone()]);
        window.toasts().say(&tr!(menu_added_to_queue, count = 1));
    }
}

/// Plays nothing, but shows what it was asked to: for looking at pages in a build that can't play yet.
#[cfg(debug_assertions)]
pub struct Pretend(pub crate::state::State);

#[cfg(debug_assertions)]
impl Player for Pretend {
    fn play(&self, start: Start) {
        let at = if start.shuffle == Some(true) { start.songs.len() / 2 } else { start.at };
        let song = &start.songs[at];
        eprintln!("play {} of {} from {:?}: {}", at, start.songs.len(), start.from, song.title);
        let playing = self.0.playing();
        playing.set_song(song.id.as_str());
        playing.set_title(song.title.as_str());
        playing.set_artist(song.artist_line());
        playing.set_duration(f64::from(song.duration));
        playing.set_playing(true);
        playing.set_queued(true);
    }

    fn queue(&self, songs: Vec<Song>) {
        eprintln!("queue {}", songs.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_locked_song_is_never_handed_over() {
        let songs =
            ["a", "-", "b", "-", "c", "-"].map(|id| Song { id: id.into(), locked: id == "-", ..Song::default() });
        let from = |at| {
            let (songs, at) = playable(&songs, at);
            (songs.iter().map(|s| s.id.as_str()).collect::<String>(), at)
        };
        assert_eq!(from(0), ("abc".into(), 0));
        assert_eq!(from(2), ("abc".into(), 1));
        assert_eq!(from(3), ("abc".into(), 2), "the next one that can be");
        assert_eq!(from(5), ("abc".into(), 2));
        assert_eq!(playable(&songs[1..2], 0), (vec![], 0));
    }
}
