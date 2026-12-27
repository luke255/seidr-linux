//! News for whoever wants it: what changed on the server, and that a sync is wanted.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

pub use seidr_core::load::Change;
use seidr_core::server::model::Playlist;
use seidr_core::server::native;
use tokio::sync::broadcast::{self, error::RecvError};

use crate::server::Client;
use crate::session::Who;
use crate::{Boxed, lock};

/// A playlist somebody edited, here or elsewhere: open pages load it again, and downloads follow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edited {
    One(String),
    /// Too many to say.
    Any,
}

/// A sync pass is wanted, of these sources (`playlist:<id>`…) or all of them. What isn't downloaded is ignored, and so is an ask that
/// names nothing that is. One that names nothing at all is for a pass that forces nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncAsk {
    All,
    These(BTreeSet<String>),
}

/// The Loved playlist, as a sync source.
pub const LOVED: &str = "starred:starred";

/// What a listener that fell behind is told instead of what it missed.
pub trait Everything {
    const EVERYTHING: Self;
}

impl Everything for Change {
    const EVERYTHING: Change = Change::Music;
}
impl Everything for Edited {
    const EVERYTHING: Edited = Edited::Any;
}
impl Everything for SyncAsk {
    const EVERYTHING: SyncAsk = SyncAsk::All;
}

pub struct Heard<T>(broadcast::Receiver<T>);

impl<T: Clone + Everything> Heard<T> {
    /// The next one, or None when the engine's gone. Can be awaited on any thread.
    pub async fn next(&mut self) -> Option<T> {
        match self.0.recv().await {
            Ok(t) => Some(t),
            Err(RecvError::Lagged(_)) => Some(T::EVERYTHING),
            Err(RecvError::Closed) => None,
        }
    }
}

/// What a part of the app does about news from the server. Each fills in what it cares about; Android's order is kept
/// by who calls them ([`crate::live::Live`]).
pub trait Hook: Send + Sync {
    /// The music changed: forget lists kept in memory. Called before pages hear of it.
    fn music(&self) {}

    /// Fetch loves and stars again. True if the set of loved songs isn't what it was.
    fn stars(&self) -> Boxed<'_, bool> {
        Box::pin(async { false })
    }

    /// The server listed `who`'s playlists: all they can see.
    fn listed(&self, _who: &Who, _all: &[Playlist]) {}

    /// The server gave one of `who`'s own playlists, whole.
    fn seen(&self, _who: &Who, _playlist: &Playlist) {}

    /// Navidrome's own listing of `who`'s playlists, which has the rules of the smart ones.
    fn rules(&self, _who: &Who, _all: &[native::Playlist]) {}

    /// These playlists changed: they may be a kid's lists, or clean mode's.
    fn playlists(&self, _ids: &[String]) {}

    /// While Seiðr's being looked at, on coming back and then every minute.
    fn every_minute(&self) -> Boxed<'_, ()> {
        Box::pin(async {})
    }

    /// A sync of `client`'s owner is about to look at what's on the server: send what's waited for it first (playlist edits,
    /// lyrics timing). What fails is that part's own to keep for next time.
    fn before_sync<'a>(&'a self, _client: &'a Arc<Client>) -> Boxed<'a, ()> {
        Box::pin(async {})
    }

    /// A sync has the lists, and is about to judge what goes.
    fn before_judging<'a>(&'a self, _client: &'a Arc<Client>) -> Boxed<'a, ()> {
        Box::pin(async {})
    }

    /// It's over, and the server could be reached. In the background: kids' own lists, problem reports, Wrapped!. `now`:
    /// they're the ones in use.
    fn after_sync<'a>(&'a self, _client: &'a Arc<Client>, _now: bool) -> Boxed<'a, ()> {
        Box::pin(async {})
    }

    /// Listening now, shared queues, and one queue per person. True if it's going to fetch the listing.
    fn listening(&self) -> bool {
        false
    }
    fn sharing(&self) -> bool {
        false
    }
    fn own_queue(&self) -> bool {
        false
    }
}

pub struct Bus {
    changes: broadcast::Sender<Change>,
    edits: broadcast::Sender<Edited>,
    syncs: broadcast::Sender<SyncAsk>,
    hooks: Mutex<Vec<Arc<dyn Hook>>>,
}

impl Default for Bus {
    fn default() -> Bus {
        Bus {
            changes: broadcast::channel(64).0,
            edits: broadcast::channel(256).0,
            syncs: broadcast::channel(64).0,
            hooks: Mutex::default(),
        }
    }
}

impl Bus {
    pub fn changes(&self) -> Heard<Change> {
        Heard(self.changes.subscribe())
    }

    pub fn edits(&self) -> Heard<Edited> {
        Heard(self.edits.subscribe())
    }

    pub fn syncs(&self) -> Heard<SyncAsk> {
        Heard(self.syncs.subscribe())
    }

    pub fn hook(&self, hook: Arc<dyn Hook>) {
        lock(&self.hooks).push(hook);
    }

    pub(crate) fn hooks(&self) -> Vec<Arc<dyn Hook>> {
        lock(&self.hooks).clone()
    }

    pub fn changed(&self, change: Change) {
        if change == Change::Music {
            self.hooks().iter().for_each(|h| h.music());
        }
        let _ = self.changes.send(change);
    }

    pub fn edited(&self, playlist: &str) {
        let _ = self.edits.send(Edited::One(playlist.to_owned()));
    }

    pub fn sync(&self, ask: SyncAsk) {
        let _ = self.syncs.send(ask);
    }

    pub fn sync_source(&self, source: &str) {
        self.sync(SyncAsk::These([source.to_owned()].into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn one_that_falls_behind_is_told_everything_changed() {
        let bus = Bus::default();
        let mut edits = bus.edits();
        (0..1000).for_each(|n| bus.edited(&n.to_string()));
        assert_eq!(edits.next().await, Some(Edited::Any));
        assert!(matches!(edits.next().await, Some(Edited::One(_))));
        drop(bus);
        let mut last = edits.next().await;
        while last.is_some() {
            last = edits.next().await;
        }
    }
}
