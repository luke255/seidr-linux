//! The play queue: one list, `[earlier] [current] [Next in queue] [the rest of what's playing]`.
//!
//! What a person adds goes straight after the current song, and is played before the album or playlist it was added to
//! goes on. Shuffle reorders the list itself, so what shows is what will play. Nothing here ever touches the current
//! song: only whoever drives the player moves it.

pub mod hidden;
pub mod remote;
mod saved;
#[cfg(test)]
mod tests;

use std::collections::{BTreeSet, HashSet};
use std::ops::Range;
use std::sync::Arc;

use crate::connect::QueueEntry;
use crate::server::model::{ReplayGain, Song};
use crate::sound::next::Repeat;

pub use hidden::Hidden;
pub use saved::{Place, Saved};

/// Shared, as every change makes a new list for the screens and they're thousands long.
pub type Entry = Arc<QueueEntry>;

/// Previous goes back to the start of a song that's got further than this, in seconds.
pub const RESTARTS_AFTER: f64 = 3.0;

/// What a song's played from: an album, a playlist, a search.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Context {
    pub name: String,
    /// The playlist's id, if it's one.
    pub playlist: Option<String>,
    /// The playlist's own picture, as whoever started it saw it.
    pub art: Option<String>,
}

/// Makes the names of places in the queue. The same song can be in it twice, so its id won't do.
#[derive(Debug)]
pub struct Keys(u64);

impl Keys {
    /// `now` in ms: a later start never makes the same key again.
    pub fn new(now: u64) -> Keys {
        Keys(now)
    }

    pub fn key(&mut self, song: &str) -> String {
        self.0 += 1;
        let (mut n, mut digits) = (self.0, vec![]);
        while n > 0 {
            digits.push(char::from_digit((n % 36) as u32, 36).unwrap_or('0'));
            n /= 36;
        }
        format!("{song}|{}", digits.iter().rev().collect::<String>())
    }

    fn entry(&mut self, song: &Song) -> QueueEntry {
        let gain = song.replay_gain.as_ref();
        QueueEntry {
            artist: song.artist_line().to_owned(),
            album: song.album.clone().unwrap_or_default(),
            album_id: song.album_id.clone(),
            artist_id: song.artist_id.clone(),
            cover_art: song.cover_art.clone(),
            duration: song.duration as i32,
            track_gain: gain.and_then(|g| g.track_gain).map(|g| g as f32),
            album_gain: gain.and_then(|g| g.album_gain).map(|g| g as f32),
            ..QueueEntry::new(self.key(&song.id), &song.id, &song.title)
        }
    }

    /// A list to play. Each keeps its place in it, to undo a shuffle.
    pub fn context(&mut self, songs: &[Song], from: &Context) -> Vec<QueueEntry> {
        let one = |(i, song): (usize, &Song)| QueueEntry {
            ctx_index: i as i32,
            ctx_name: Some(from.name.clone()),
            ctx_playlist: from.playlist.clone(),
            ctx_art: from.art.clone(),
            ..self.entry(song)
        };
        songs.iter().enumerate().map(one).collect()
    }

    /// Songs added by hand, `by` somebody if it's to a queue that's shared.
    pub fn added(&mut self, songs: &[Song], by: Option<&str>) -> Vec<QueueEntry> {
        let one = |song| QueueEntry { user: true, by: by.map(Into::into), ..self.entry(song) };
        songs.iter().map(one).collect()
    }
}

/// As much of the song as its place in the queue knows, to queue it again.
pub fn song(e: &QueueEntry) -> Song {
    let gain = |g: Option<f32>| g.map(Into::into);
    Song {
        id: e.song_id.clone(),
        title: e.title.clone(),
        artist: Some(e.artist.clone()).filter(|a| !a.is_empty()),
        album: Some(e.album.clone()).filter(|a| !a.is_empty()),
        album_id: e.album_id.clone(),
        artist_id: e.artist_id.clone(),
        cover_art: e.cover_art.clone(),
        duration: e.duration.max(0) as u32,
        replay_gain: Some(ReplayGain {
            track_gain: gain(e.track_gain),
            album_gain: gain(e.album_gain),
            ..ReplayGain::default()
        }),
        ..Song::default()
    }
}

/// The song a key's for.
pub fn song_of(key: &str) -> &str {
    key.split_once('|').map_or(key, |k| k.0)
}

/// A number below the one it's given, at random.
pub type Below<'a> = &'a mut dyn FnMut(usize) -> usize;

fn deal<T>(mut list: Vec<T>, below: Below) -> Vec<T> {
    for i in (1..list.len()).rev() {
        list.swap(i, below(i + 1));
    }
    list
}

/// What became of the current song when some were hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hid {
    /// It stays.
    Others,
    /// It went, and the next that's left is current.
    Current,
    /// It went with everything after it. The last that's left is current, if there's one.
    TheRest,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Queue {
    entries: Vec<Entry>,
    /// The current one. Means nothing while there are none.
    at: usize,
    pub shuffle: bool,
    pub repeat: Repeat,
    /// The order the shuffle that was last switched off had dealt, so that switching it on again brings that back.
    dealt: Option<Vec<Entry>>,
    hidden: Vec<Hidden>,
}

impl Queue {
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn at(&self) -> Option<usize> {
        (!self.entries.is_empty()).then_some(self.at)
    }

    pub fn current(&self) -> Option<&Entry> {
        self.entries.get(self.at)
    }

    /// Songs taken out for now, which come back.
    pub fn hidden(&self) -> &[Hidden] {
        &self.hidden
    }

    pub fn place(&self, key: &str) -> Option<usize> {
        // Nearly always where it was, or close after.
        let from = self.at.min(self.entries.len());
        let (before, after) = self.entries.split_at(from);
        let find = |part: &[Entry]| part.iter().position(|e| e.key == key);
        find(after).map(|i| i + from).or_else(|| find(before))
    }

    /// "Next in queue": what was added by hand, straight after the current one.
    pub fn added(&self) -> Range<usize> {
        let Some(at) = self.at() else { return 0..0 };
        let n = self.entries[at + 1..].iter().take_while(|e| e.user).count();
        at + 1..at + 1 + n
    }

    /// An entry of the album or playlist that's playing, or that goes on after what was added. What comes next says, as
    /// the current one may be from what was playing before ([`Queue::carry_on`]).
    pub fn context(&self) -> Option<&Entry> {
        let at = self.at()?;
        let next = self.entries[at + 1..].iter().find(|e| !e.user);
        next.or_else(|| Some(&self.entries[at]).filter(|e| e.ctx_name.is_some()))
    }

    /// The player's moved to `key`. False if it isn't here.
    pub fn moved_to(&mut self, key: &str) -> bool {
        self.place(key).inspect(|i| self.at = *i).is_some()
    }

    /// Plays `all`, from `first` or, with none chosen, the first of them (a random one, shuffled). What was added by
    /// hand and hasn't played stays next. `shuffle`: None leaves it as it was. False if there's nothing to play.
    pub fn start(&mut self, all: Vec<QueueEntry>, first: Option<usize>, shuffle: Option<bool>, below: Below) -> bool {
        if all.is_empty() {
            return false;
        }
        let kept: Vec<Entry> = self.entries[self.added()].to_vec();
        self.dealt = None;
        self.shuffle = shuffle.unwrap_or(self.shuffle);
        let mut all: Vec<Entry> = all.into_iter().map(Arc::new).collect();
        let first = first.filter(|i| *i < all.len());
        self.at = if self.shuffle {
            let first = all.remove(first.unwrap_or_else(|| below(all.len())));
            all = deal(all, below);
            all.insert(0, first);
            0
        } else {
            first.unwrap_or(0)
        };
        all.splice(self.at + 1..self.at + 1, kept);
        self.entries = all;
        true
    }

    /// [`Queue::start`] with `all` in order from the first of them, which is the current song already: that plays on, and
    /// the rest come after it. False, and nothing's changed, if it isn't.
    pub fn carry_on(&mut self, all: &[QueueEntry]) -> bool {
        let Some(current) = self.current().filter(|c| all.first().is_some_and(|f| f.song_id == c.song_id)).cloned()
        else {
            return false;
        };
        let added = self.entries[self.added()].to_vec();
        // It keeps the place it had in what it's from, so they're numbered on from that, for undoing a shuffle.
        let from = current.ctx_index.max(0);
        let rest = all.iter().zip(from..).skip(1).map(|(e, i)| Arc::new(QueueEntry { ctx_index: i, ..e.clone() }));
        self.entries = [current].into_iter().chain(added).chain(rest).collect();
        (self.at, self.shuffle, self.dealt) = (0, false, None);
        true
    }

    /// Adds to the end of "Next in queue". With nothing in the queue, they're the queue.
    pub fn add(&mut self, songs: Vec<QueueEntry>) {
        let to = if self.is_empty() { 0 } else { self.added().end };
        self.at = if self.is_empty() { 0 } else { self.at };
        self.entries.splice(to..to, songs.into_iter().map(Arc::new));
    }

    /// Puts the entry `key` where `to` is now, or at the end with none.
    pub fn shift(&mut self, key: &str, to: Option<&str>) -> bool {
        let to = match to {
            Some(k) => self.place(k),
            None => self.entries.len().checked_sub(1),
        };
        let (Some(from), Some(to)) = (self.place(key), to) else { return false };
        if from == to {
            return false;
        }
        let entry = self.entries.remove(from);
        self.entries.insert(to, entry);
        self.at = match self.at {
            at if at == from => to,
            at if from < at && to >= at => at - 1,
            at if from > at && to <= at => at + 1,
            at => at,
        };
        true
    }

    /// Never the current one.
    pub fn remove(&mut self, key: &str) -> bool {
        let Some(i) = self.place(key).filter(|i| *i != self.at) else { return false };
        self.entries.remove(i);
        self.at -= usize::from(i < self.at);
        true
    }

    /// Takes out what was added by hand and hasn't played. The album goes on.
    pub fn clear_added(&mut self) -> bool {
        let added = self.added();
        self.entries.drain(added).count() > 0
    }

    /// Everything goes, hidden songs too.
    pub fn empty(&mut self) {
        *self = Queue { shuffle: self.shuffle, repeat: self.repeat, ..Queue::default() };
    }

    /// Where Previous goes, `at` seconds into a song: None for back to its start.
    pub fn previous(&self, at: f64) -> Option<&Entry> {
        let back = if at > RESTARTS_AFTER {
            None
        } else if self.repeat == Repeat::All {
            self.at.checked_sub(1).or(self.entries.len().checked_sub(1))
        } else {
            self.at.checked_sub(1)
        };
        back.filter(|i| *i != self.at).and_then(|i| self.entries.get(i))
    }

    /// Next goes somewhere.
    pub fn has_next(&self) -> bool {
        crate::sound::next::skip(self.entries.len(), self.at, self.repeat).is_some()
    }

    /// The button: off, all, one.
    pub fn cycle_repeat(&mut self) {
        self.repeat = match self.repeat {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        };
    }

    /// Shuffles around the current song, or undoes it. `fresh`: deals a new order, even if it was on or there's one to
    /// bring back.
    pub fn set_shuffle(&mut self, on: bool, fresh: bool, below: Below) {
        let was = std::mem::replace(&mut self.shuffle, on);
        let Some(cur) = self.current().cloned() else { return };
        let added = self.entries[self.added()].to_vec();
        // With one that was added by hand playing, what's playing goes on from its next one.
        let anchor = if cur.user { self.entries[self.at..].iter().find(|e| !e.user) } else { Some(&cur) }.cloned();
        let theirs: Vec<Entry> = self.entries.iter().filter(|e| !e.user).cloned().collect();
        let others = || theirs.iter().filter(|e| e.key != cur.key).cloned();
        let (before, after) = if on {
            let keys = |l: &[Entry]| l.iter().map(|e| e.key.clone()).collect::<HashSet<_>>();
            let dealt = self.dealt.take().filter(|d| !fresh && keys(d) == keys(&theirs));
            let from = |d: &Vec<Entry>| d.iter().position(|e| anchor.as_ref().is_some_and(|a| a.key == e.key));
            match dealt.and_then(|d| from(&d).map(|i| (d, i))) {
                Some((d, i)) => (d[..i].to_vec(), d[i + usize::from(!cur.user)..].to_vec()),
                None => (vec![], deal(others().collect(), below)),
            }
        } else {
            if was {
                self.dealt = Some(theirs.clone());
            }
            let from = anchor.map_or(0, |a| a.ctx_index + i32::from(!cur.user));
            let mut sorted: Vec<Entry> = others().collect();
            sorted.sort_by_key(|e| e.ctx_index);
            sorted.into_iter().partition(|e| e.ctx_index < from)
        };
        self.at = before.len();
        self.entries = [before, vec![cur], added, after].concat();
    }

    /// Takes out what's `blocked`, to put back later. None if nothing is.
    pub fn hide(&mut self, blocked: impl Fn(&str) -> bool) -> Option<Hid> {
        hidden::of_this(&self.entries, &mut self.hidden);
        let (left, gone) = hidden::hide(&self.entries, blocked)?;
        let current = self.current().is_some_and(|c| gone.iter().any(|h| h.entry.key == c.key));
        let stay = left.iter().map(|e| e.key.as_str()).collect::<HashSet<_>>();
        let before = self.entries[..self.at].iter().filter(|e| stay.contains(e.key.as_str())).count();
        self.hidden = hidden::add(&self.entries, std::mem::take(&mut self.hidden), gone);
        let hid = match current {
            false => Hid::Others,
            true if before < left.len() || (self.repeat == Repeat::All && !left.is_empty()) => Hid::Current,
            true => Hid::TheRest,
        };
        self.at = if hid == Hid::Current { before % left.len() } else { before.min(left.len().saturating_sub(1)) };
        self.entries = left;
        Some(hid)
    }

    /// Puts back what isn't `blocked` any more. Only when what's blocked has changed: after an edit, a queue that's been
    /// replaced looks like one whose neighbours have gone. False if nothing came back.
    pub fn unhide(&mut self, blocked: impl Fn(&str) -> bool) -> bool {
        if self.hidden.is_empty() {
            return false;
        }
        let current = self.current().map(|c| c.key.clone());
        let (all, hidden) = hidden::restore(&self.entries, std::mem::take(&mut self.hidden), blocked);
        self.hidden = hidden;
        let more = all.len() > self.entries.len();
        self.entries = all;
        if let Some(key) = current {
            self.moved_to(&key);
        }
        more
    }

    /// The songs in it, each once.
    pub fn songs(&self) -> BTreeSet<&str> {
        self.entries.iter().map(|e| e.song_id.as_str()).collect()
    }
}
