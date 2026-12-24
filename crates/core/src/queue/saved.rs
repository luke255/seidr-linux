//! The queue as it's kept between runs.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::{Entry, Hidden, Queue};
use crate::sound::next::Repeat;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub(super) entries: Vec<Entry>,
    pub(super) index: usize,
    shuffle: bool,
    repeat: Repeat,
    hidden: Vec<Hidden>,
}

/// Where it had got to. Kept apart, as it's written every few seconds and the queue's thousands long.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub index: usize,
    /// Which entry that is: a place from another queue doesn't count.
    pub key: String,
    /// Seconds into the song.
    pub at: f64,
}

impl Queue {
    pub fn saved(&self) -> Saved {
        Saved {
            entries: self.entries.clone(),
            index: self.at,
            shuffle: self.shuffle,
            repeat: self.repeat,
            hidden: self.hidden.clone(),
        }
    }

    pub fn place_at(&self, at: f64) -> Option<Place> {
        Some(Place { index: self.at, key: self.current()?.key.clone(), at })
    }

    /// The queue, and how far into its song it was. A damaged one never gets this far, but one written by a version with
    /// a fault might have an entry twice.
    pub fn restored(saved: Saved, place: Option<Place>) -> (Queue, f64) {
        let Saved { mut entries, mut index, shuffle, repeat, hidden } = saved;
        let there = |p: &Place| entries.get(p.index).is_some_and(|e| e.key == p.key);
        let place = place.filter(|p| there(p) && p.at.is_finite());
        index = place.as_ref().map_or(index, |p| p.index);
        let current = entries.get(index).map(|e| e.key.clone());
        let mut seen = HashSet::new();
        entries.retain(|e| seen.insert(e.key.clone()));
        let mut queue = Queue { entries, shuffle, repeat, hidden, ..Queue::default() };
        let found = current.is_some_and(|k| queue.moved_to(&k));
        (queue, place.filter(|_| found).map_or(0.0, |p| p.at.max(0.0)))
    }
}
