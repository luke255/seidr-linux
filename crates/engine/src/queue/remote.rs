//! What another device does to the queue while it plays its music here (`connect::host`). Its owner's rules were asked where
//! it came from, so nothing's left out of it here, and it's never written down.

use std::sync::Arc;

use seidr_core::connect::QueueEntry;
use seidr_core::queue::{self, Hid};
use seidr_core::sound::next::skip;

use super::{Queue, Tell};
use crate::server::Client;
use crate::sound::Repeat;

/// Another queue, and what else is set with it. None leaves it as it was.
#[derive(Debug)]
pub(crate) struct Replace {
    pub entries: Vec<QueueEntry>,
    pub at: i32,
    /// Seconds.
    pub from: f64,
    pub play: Option<bool>,
    pub shuffle: Option<bool>,
    pub repeat: Option<Repeat>,
}

impl Queue {
    /// Nobody's queue any more, but one for `client`'s music, empty until some comes. Whoever's was here has been put away.
    pub(crate) fn welcome(&self, client: Arc<Client>) {
        self.change(|i, _| {
            (i.owner, i.client, i.queue) = (None, Some(client), queue::Queue::default());
            ((), Tell::Line)
        });
    }

    pub(crate) fn replace(&self, with: Replace) {
        self.change(|i, player| {
            let play = with.play.unwrap_or_else(|| player.now().borrow().playing);
            i.queue.replace(with.entries, with.at);
            i.queue.shuffle = with.shuffle.unwrap_or(i.queue.shuffle);
            i.queue.repeat = with.repeat.unwrap_or(i.queue.repeat);
            if i.queue.is_empty() { ((), Tell::Line) } else { ((), Tell::Load { from: with.from.max(0.0), play }) }
        });
    }

    pub(crate) fn insert(&self, to: i32, more: Vec<QueueEntry>) {
        self.change(|i, player| {
            let first = i.queue.is_empty();
            i.queue.insert(to, more);
            let play = player.now().borrow().playing;
            ((), if first && !i.queue.is_empty() { Tell::Load { from: 0.0, play } } else { Tell::Line })
        });
    }

    pub(crate) fn move_range(&self, from: i32, to: i32, new: i32) {
        self.edit(|q| q.move_range(from, to, new));
    }

    /// True if what was playing went, with nothing after it.
    pub(crate) fn remove_range(&self, from: i32, to: i32) -> bool {
        self.change(|i, player| match i.queue.remove_range(from, to) {
            None => (false, Tell::Nothing),
            Some(_) if i.queue.is_empty() => (true, Tell::Line),
            Some(Hid::Others) => (false, Tell::Line),
            Some(Hid::Current) => (false, Tell::Load { from: 0.0, play: player.now().borrow().playing }),
            Some(Hid::TheRest) => (true, Tell::Load { from: 0.0, play: false }),
        })
    }

    /// The song at `at`, `to` seconds in, playing or not as it was.
    pub(crate) fn go_to(&self, at: i32, to: f64) {
        let shown = self.shown();
        let Some(key) = usize::try_from(at).ok().and_then(|at| shown.queue.entries().get(at)).map(|e| e.key.clone())
        else {
            return;
        };
        if shown.queue.current().is_some_and(|e| e.key == key) {
            return self.seek(to);
        }
        let went = self.change(|i, _| {
            let there = i.queue.moved_to(&key);
            (there, if there { Tell::Jump { play: None } } else { Tell::Nothing })
        });
        if went && to > 0.0 {
            self.player().seek(to);
        }
    }

    /// The next one. Unlike [`Queue::next`] it stays paused if it was: the other device says so if it's to play.
    pub(crate) fn next_item(&self) {
        let shown = self.shown();
        let queue = &shown.queue;
        let next = queue.at().and_then(|at| skip(queue.entries().len(), at, queue.repeat));
        if let Some(key) = next.and_then(|i| queue.entries().get(i)).map(|e| e.key.clone()) {
            self.change(|i, _| {
                let there = i.queue.moved_to(&key);
                ((), if there { Tell::Jump { play: None } } else { Tell::Nothing })
            });
        }
    }

    /// The one before, however far this one has got.
    pub(crate) fn previous_item(&self) {
        self.change(|i, _| match i.queue.previous(0.0).map(|e| e.key.clone()) {
            Some(key) => {
                i.queue.moved_to(&key);
                ((), Tell::Jump { play: None })
            }
            None => ((), Tell::Nothing),
        });
    }

    /// The button alone: the order comes by itself.
    pub(crate) fn mark_shuffled(&self, on: bool) {
        self.change(|i, _| (i.queue.shuffle = on, Tell::Shown));
    }
}
