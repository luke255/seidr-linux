//! What another device does to the queue while it plays its music here (`connect::host`). Its owner's rules were asked where
//! it came from, so nothing's left out of it here, and it's never written down.

use std::sync::Arc;

use seidr_core::connect::QueueEntry;
use seidr_core::queue::{self, Hid};
use seidr_core::share::ShareOp;
use seidr_core::share::rules::{KidAnswer, kid_may_add, kid_place, place_after};
use seidr_core::sound::next::skip;

use super::{Queue, Tell};
use crate::remote::repeat_of;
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
        self.go_on(None);
    }

    /// The next one, and whether to play it if that's to change.
    pub(super) fn go_on(&self, play: Option<bool>) {
        let shown = self.shown();
        let queue = &shown.queue;
        let next = queue.at().and_then(|at| skip(queue.entries().len(), at, queue.repeat));
        if let Some(key) = next.and_then(|i| queue.entries().get(i)).map(|e| e.key.clone()) {
            self.change(|i, _| {
                let there = i.queue.moved_to(&key);
                ((), if there { Tell::Jump { play } } else { Tell::Nothing })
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

    /// What another device asked for, by the songs' keys: a place there may be another here by now. `by`: whoever's in this
    /// queue and asked. None: another of this person's own devices.
    pub(crate) fn carry_out(&self, op: ShareOp, by: Option<&str>) {
        let shown = self.shown();
        let queue = &shown.queue;
        let at = queue.at().unwrap_or(0);
        let entries = |q: &queue::Queue| q.entries().iter().map(|e| QueueEntry::clone(e)).collect::<Vec<_>>();
        let number = |n: usize| i32::try_from(n).unwrap_or(i32::MAX);
        let mark = |e: &mut QueueEntry| {
            if let Some(by) = by.filter(|_| e.user) {
                e.by = Some(by.to_owned());
            }
        };
        match op {
            ShareOp::Set { mut entries, position_ms, shuffle } => {
                // What was added by hand before keeps the name of whoever added it.
                for e in &mut entries {
                    match queue.place(&e.key) {
                        Some(i) => e.by = queue.entries()[i].by.clone(),
                        None => mark(e),
                    }
                }
                let current = queue.current().map(|e| e.key.as_str());
                if current.is_some() && entries.first().map(|e| e.key.as_str()) == current {
                    // It's another queue around the same song, which plays on.
                    self.change(|i, _| {
                        i.queue.replace(entries, 0);
                        i.queue.shuffle = shuffle.unwrap_or(i.queue.shuffle);
                        ((), Tell::Line)
                    });
                } else if !entries.is_empty() {
                    let from = position_ms.max(0) as f64 / 1000.0;
                    self.replace(Replace { entries, at: 0, from, play: None, shuffle, repeat: None });
                }
            }
            ShareOp::Add { after, entries: mut more } => {
                more.retain(|e| queue.place(&e.key).is_none());
                more.iter_mut().for_each(mark);
                self.insert(number(place_after(&entries(queue), at, after.as_deref())), more);
            }
            ShareOp::Move { keys, mut after } => {
                for key in keys {
                    let shown = self.shown();
                    let queue = &shown.queue;
                    let at = queue.at().unwrap_or(0);
                    let Some(from) = queue.place(&key).filter(|from| *from > at) else { continue };
                    let mut others = entries(queue);
                    others.remove(from);
                    let to = place_after(&others, at, after.as_deref());
                    if from != to {
                        self.move_range(number(from), number(from + 1), number(to));
                    }
                    after = Some(key);
                }
            }
            ShareOp::Remove { keys } => {
                for key in keys {
                    let shown = self.shown();
                    if let Some(i) = shown.queue.place(&key).filter(|i| Some(*i) != shown.queue.at()) {
                        self.remove_range(number(i), number(i + 1));
                    }
                }
            }
            ShareOp::Go { key: None, position_ms } => self.go_to(number(at), position_ms.max(0) as f64 / 1000.0),
            ShareOp::Go { key: Some(key), position_ms } => {
                if let Some(i) = queue.place(&key) {
                    self.go_to(number(i), position_ms.max(0) as f64 / 1000.0);
                }
            }
            // Two who skip one song skip it once.
            ShareOp::Skip { next, from } => {
                if from.as_deref() == queue.current().map(|e| e.key.as_str()) {
                    if next { self.next_item() } else { self.previous() }
                }
            }
            ShareOp::Play { play: true } => self.play(),
            ShareOp::Play { play: false } => self.pause(),
            ShareOp::Repeat { mode } => repeat_of(mode).into_iter().for_each(|r| self.set_repeat(r)),
            ShareOp::Shuffle { on } => {
                if on != queue.shuffle {
                    self.set_shuffle(on);
                }
            }
            // Its player's, or this computer's own: `own` sees to it.
            ShareOp::Volume { .. } => {}
        }
    }

    /// Whether a kid may add it now. One that's come before isn't added again.
    pub(crate) fn kid_may(&self, e: &QueueEntry, by: &str) -> KidAnswer {
        let shown = self.shown();
        let queue: Vec<_> = shown.queue.entries().iter().map(|e| QueueEntry::clone(e)).collect();
        if queue.iter().any(|q| q.key == e.key) {
            return KidAnswer::AlreadyThere;
        }
        kid_may_add(&queue, shown.queue.at().unwrap_or(0), by, &e.song_id)
    }

    /// A kid's song, where it's their turn. What it came from isn't said. Why not, if it can't be.
    pub(crate) fn kid_adds(&self, e: QueueEntry, by: &str, kids: &[&str]) -> KidAnswer {
        let answer = self.kid_may(&e, by);
        let shown = self.shown();
        let queue: Vec<_> = shown.queue.entries().iter().map(|e| QueueEntry::clone(e)).collect();
        let at = shown.queue.at().unwrap_or(0);
        if answer == KidAnswer::Ok {
            let to = if queue.is_empty() { 0 } else { kid_place(&queue, at, by, kids) };
            let e = QueueEntry {
                user: true,
                by: Some(by.to_owned()),
                ctx_index: -1,
                ctx_name: None,
                ctx_playlist: None,
                ctx_art: None,
                ..e
            };
            self.insert(i32::try_from(to).unwrap_or(i32::MAX), vec![e]);
        }
        answer
    }

    /// The button alone: the order comes by itself.
    pub(crate) fn mark_shuffled(&self, on: bool) {
        self.change(|i, _| (i.queue.shuffle = on, Tell::Shown));
    }
}
