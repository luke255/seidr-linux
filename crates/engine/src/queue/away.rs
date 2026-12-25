//! The queue while another device plays it: one it was sent to (`connect`), or another of this person's whose queue is
//! shown here (`own`). This computer's own waits meanwhile, paused, and stays in its file as it was. What's shown is the
//! other device's, as it says it is, and comes here only when somebody has it brought back.

use std::sync::Arc;

use seidr_core::connect::{QueueEntry, RemoteOp};
use seidr_core::queue::{self, Entry};
use seidr_core::server::AccountId;

use super::store::Job;
use super::{Inside, Queue, Tell};
use crate::lock;
use crate::remote::mode;
use crate::sound::{How, Player, Repeat, Theirs};

/// Whose the queue that's shown is.
#[derive(Clone, Debug)]
pub(crate) enum Whose {
    /// This computer's, sent there from here, so what may be in it is for here to say.
    Sent,
    /// Another of this person's devices'.
    Own,
    /// Somebody else's, and this person's in it.
    Theirs(Guest),
}

/// Someone in somebody else's queue.
#[derive(Clone)]
pub(crate) struct Guest {
    pub user: String,
    /// A kid: they may only add songs, and take out their own.
    pub limited: bool,
    /// Tells them why nothing's happened.
    pub say: Arc<dyn Fn(CantDo) + Send + Sync>,
}

impl std::fmt::Debug for Guest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Guest").field("limited", &self.limited).finish_non_exhaustive()
    }
}

/// Why a kid's song or press did nothing in somebody else's queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CantDo {
    OnlyAdd,
    AlreadyThere,
    TooMany,
}

pub(super) struct Away {
    /// This computer's own, and how far into its song it was.
    home: queue::Queue,
    at: f64,
    pub whose: Whose,
}

impl Away {
    pub fn is_sent(&self) -> bool {
        matches!(self.whose, Whose::Sent)
    }
}

/// A queue on its way from one device to another.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Handed {
    pub entries: Vec<Entry>,
    pub at: usize,
    /// Seconds into the song.
    pub from: f64,
    pub play: bool,
    pub shuffle: bool,
    pub repeat: Repeat,
}

impl Handed {
    fn queue(&self) -> queue::Queue {
        let mut q = queue::Queue::default();
        q.take_over(self.entries.clone(), i32::try_from(self.at).unwrap_or(0));
        (q.shuffle, q.repeat) = (self.shuffle, self.repeat);
        q
    }

    pub fn key(&self) -> Option<&str> {
        self.entries.get(self.at).map(|e| e.key.as_str())
    }

    pub fn op(&self) -> RemoteOp {
        RemoteOp::SetQueue {
            entries: self.entries.iter().map(|e| QueueEntry::clone(e)).collect(),
            index: i32::try_from(self.at).unwrap_or(0),
            position_ms: (self.from.max(0.0) * 1000.0) as i64,
            play: Some(self.play),
            shuffle: Some(self.shuffle),
            repeat: Some(mode(self.repeat)),
        }
    }
}

pub(super) fn earlier(id: &AccountId) -> String {
    format!("{}-earlier", id.key())
}

impl Inside {
    /// Whether it's any different from what's here.
    pub(super) fn believe(&mut self, theirs: Theirs) -> bool {
        self.going = None;
        let same = |a: &[Entry], b: &[Entry]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Arc::ptr_eq(a, b));
        let shuffle = theirs.shuffle.unwrap_or(self.queue.shuffle);
        let at = usize::try_from(theirs.at).ok();
        if same(self.queue.entries(), &theirs.entries)
            && (self.queue.at(), self.queue.shuffle, self.queue.repeat) == (at, shuffle, theirs.repeat)
        {
            return false;
        }
        self.queue.take_over(theirs.entries.to_vec(), theirs.at);
        (self.queue.shuffle, self.queue.repeat) = (shuffle, theirs.repeat);
        true
    }
}

impl Queue {
    /// The queue that's shown, wherever it plays, with where it's got to. None if there's nothing in it.
    pub(crate) fn handed(&self) -> Option<Handed> {
        let spot = self.spot();
        let shown = self.shown();
        let q = &shown.queue;
        let key = &q.current()?.key;
        Some(Handed {
            entries: q.entries().to_vec(),
            at: q.at()?,
            from: spot.filter(|s| s.key == *key).map_or(0.0, |s| s.at),
            play: shown.playing,
            shuffle: q.shuffle,
            repeat: q.repeat,
        })
    }

    /// The same, from a player that says at once which song it's on, as a Cast device's does: what's heard of it in the
    /// background may be a skip behind.
    pub(crate) fn handed_now(&self) -> Option<Handed> {
        lock(&self.inside).going = None;
        self.look();
        self.handed()
    }

    /// This computer's own while another's is shown, as [`Queue::handed`]; else the one that's here.
    pub(crate) fn at_home(&self) -> Option<Handed> {
        let i = lock(&self.inside);
        let Some(a) = &i.away else {
            drop(i);
            return self.handed();
        };
        let q = &a.home;
        Some(Handed {
            entries: q.entries().to_vec(),
            at: q.at()?,
            from: a.at,
            play: false,
            shuffle: q.shuffle,
            repeat: q.repeat,
        })
    }

    // The queue this device had before it took up another's (`own`), in a file of its own beside the other.

    pub(crate) fn keep_earlier(&self, id: &AccountId, was: Option<&Handed>) {
        let q = was.map(|h| (h.queue(), h.from));
        let (queue, place) = q.map_or((None, None), |(q, at)| (Some(q.saved()), q.place_at(at)));
        self.files.keep(Job { key: earlier(id), queue: Some(queue), place });
        let files = self.files.clone();
        self.work.blocking(move || files.write()).detach();
    }

    pub(crate) fn earlier(&self, id: &AccountId) -> Option<Handed> {
        let (saved, place) = self.files.read(&earlier(id))?;
        let (q, from) = queue::Queue::restored(saved, place);
        Some(Handed {
            at: q.at()?,
            entries: q.entries().to_vec(),
            from,
            play: false,
            shuffle: q.shuffle,
            repeat: q.repeat,
        })
    }

    /// Shows and drives what `player` plays, which is `theirs`. This computer's own waits, paused.
    pub(crate) fn go_away(&self, player: Arc<dyn Player>, theirs: Theirs, whose: Whose) {
        let mut i = lock(&self.inside);
        if i.away.is_none() {
            let here = self.player();
            here.pause(How::Fade);
            let place = self.place(&i);
            self.save_at(&i, true, place.clone());
            i.away = Some(Away { home: i.queue.clone(), at: place.map_or(0.0, |p| p.at), whose });
            if i.away.as_ref().is_some_and(|a| !a.is_sent()) {
                i.queue = queue::Queue::default();
            }
        }
        i.believe(theirs);
        let now = player.now().borrow().clone();
        self.player.send_replace(player);
        self.show(&i, &now, true);
        drop(i);
        self.after_theirs();
    }

    /// Whose guest whoever's here is.
    pub(super) fn guest(&self) -> Option<Guest> {
        match &lock(&self.inside).away.as_ref()?.whose {
            Whose::Theirs(guest) => Some(guest.clone()),
            _ => None,
        }
    }

    /// A kid in somebody else's queue has tried something they can't do there, and is told.
    pub(super) fn only_adds(&self) -> bool {
        let kid = self.guest().filter(|g| g.limited);
        kid.inspect(|g| (g.say)(CantDo::OnlyAdd)).is_some()
    }

    pub(crate) fn plays_with(&self, player: &Arc<crate::remote::Remote>) -> bool {
        let now = self.player();
        std::ptr::addr_eq(Arc::as_ptr(&now), Arc::as_ptr(player))
    }

    /// Something's been heard from the device that plays it: `heard` says what its queue is, if that's to be shown.
    pub(crate) fn mirror(&self, heard: impl FnOnce() -> Option<Theirs>) {
        {
            let mut i = lock(&self.inside);
            let Some(theirs) = heard() else { return };
            if i.away.is_none() {
                return;
            }
            let changed = i.believe(theirs);
            let now = self.player().now().borrow().clone();
            self.show(&i, &now, changed);
        }
        self.after_theirs();
    }

    /// Someone may have put songs in it there that may not be.
    fn after_theirs(&self) {
        self.change(|i, player| {
            let ours = i.away.as_ref().is_some_and(Away::is_sent);
            ((), if ours { self.go_over(i, player) } else { Tell::Nothing })
        });
    }

    /// Back to this computer's player, with the queue `with`, or its own as it was.
    pub(crate) fn come_back(&self, with: Option<Handed>) {
        let mut i = lock(&self.inside);
        let Some(away) = i.away.take() else { return };
        self.player.send_replace(self.sound.clone());
        i.going = None;
        // One that was sent and comes back is the same queue still, with what's kept out of it to be put back some time.
        if with.is_none() {
            i.queue = away.home;
        } else if !away.is_sent() {
            i.queue = queue::Queue::default();
            i.client = self.clients.now().ok();
        }
        drop(i);
        let with = with.ok_or(away.at);
        self.change(|i, _| {
            let (from, play) = match with {
                Ok(h) => {
                    i.put(&h);
                    (h.from, h.play)
                }
                Err(at) => (at, false),
            };
            ((), self.start_over(i, from, play))
        });
    }

    /// `handed` plays through `player`, which is given it as this computer's own would be.
    pub(crate) fn play_through(&self, player: Arc<dyn Player>, handed: &Handed) {
        let theirs = Theirs {
            entries: handed.entries.clone().into(),
            at: i32::try_from(handed.at).unwrap_or(0),
            shuffle: Some(handed.shuffle),
            repeat: handed.repeat,
        };
        self.go_away(player, theirs, Whose::Sent);
        self.change(|i, _| ((), self.start_over(i, handed.from, handed.play)));
    }

    /// `handed` is this computer's queue now, whatever it had.
    pub(crate) fn take_in(&self, handed: Handed) {
        let client = self.clients.now().ok();
        self.change(|i, _| {
            (i.queue, i.client) = (queue::Queue::default(), client);
            i.put(&handed);
            ((), self.start_over(i, handed.from, handed.play))
        });
    }

    fn start_over(&self, i: &mut Inside, from: f64, play: bool) -> Tell {
        let stays = i.queue.hide(|s| self.keeps_out(s)).is_none_or(|h| h == queue::Hid::Others);
        if i.queue.is_empty() { Tell::Line } else { Tell::Load { from: if stays { from } else { 0.0 }, play } }
    }
}

impl Inside {
    fn put(&mut self, h: &Handed) {
        self.queue.take_over(h.entries.clone(), i32::try_from(h.at).unwrap_or(0));
        (self.queue.shuffle, self.queue.repeat) = (h.shuffle, h.repeat);
    }
}
