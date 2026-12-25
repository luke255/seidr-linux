//! Reporting problems with songs, while Settings' switch for it is on. The playlists on the server are the truth; until a
//! report has got there it counts here all the same. Songs reported as bad are kept out of the queue. The rules are
//! `core::reports`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};

use seidr_core::names::is_bad_list;
use seidr_core::reports::{Report, Wanted, reported};
use seidr_core::server::model::Playlist;
use seidr_core::server::{AccountId, Call, Error};
use seidr_core::sync::edits::Edit;
use tokio::sync::watch;

use crate::accounts::Theirs;
use crate::bus::{Bus, Edited, Hook};
use crate::db::{Db, Prefs, Store, own, own_by_id};
use crate::editor::{Editor, Outcome};
use crate::library::Library;
use crate::listing::Listing;
use crate::queue::Queue;
use crate::server::{Client, Clients};
use crate::session::{InUse, Who};
use crate::sync_store::Edits;
use crate::task::{Task, Worker};
use crate::{Boxed, lock};

/// `true` while it's on: `reporting:<account>`.
pub(crate) const ON: &str = "reporting";

pub(crate) struct Parts {
    pub clients: Arc<Clients>,
    pub in_use: watch::Receiver<InUse>,
    pub listing: Arc<Listing>,
    pub library: Arc<Library>,
    pub editor: Arc<Editor>,
    pub queue: Arc<Queue>,
    pub db: Db,
    pub prefs: Prefs,
    pub bus: Arc<Bus>,
    pub work: Worker,
}

/// For whoever's in use.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    /// Never for a kid or the guest.
    pub on: bool,
    /// The kinds there's a playlist for that can be added to.
    there: Vec<Report>,
    songs: HashMap<Report, HashSet<String>>,
    /// There's been a listing, so what isn't there is missing.
    pub listed: bool,
}

impl Shown {
    pub fn can(&self, kind: Report) -> bool {
        self.there.contains(&kind)
    }

    pub fn has(&self, kind: Report, song: &str) -> bool {
        self.songs.get(&kind).is_some_and(|s| s.contains(song))
    }
}

/// What came of a report, or of taking one back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    Reported,
    TakenBack,
    /// It'll go once the server's there.
    Waits,
    /// The playlist isn't there any more.
    NoList,
    Conflict,
    Failed(Error),
}

#[derive(Default)]
struct State {
    who: Option<Who>,
    /// As last seen, until the library has read them.
    kept: Vec<Playlist>,
    kept_songs: Vec<(String, Vec<String>)>,
    /// Edits waiting for the server.
    queued: Wanted,
    in_flight: Wanted,
    skipped: Arc<HashSet<String>>,
}

pub struct Reports {
    p: Parts,
    me: Weak<Reports>,
    state: Mutex<State>,
    shown: watch::Sender<Arc<Shown>>,
    refreshing: tokio::sync::Mutex<()>,
}

fn grown_up(who: &Who) -> bool {
    who.id().is_some() && !who.login.is_limited()
}

impl Reports {
    pub(crate) fn new(p: Parts) -> Arc<Reports> {
        let reports = Arc::new_cyclic(|me| Reports {
            p,
            me: me.clone(),
            state: Mutex::default(),
            shown: watch::Sender::default(),
            refreshing: tokio::sync::Mutex::default(),
        });
        reports.p.bus.hook(Arc::new(Follow(reports.me.clone())));
        reports
    }

    /// Follows the listing, the songs in the lists, and edits made anywhere.
    pub(crate) fn follow(self: &Arc<Self>) -> [Task<()>; 2] {
        let (me, mut listing, mut songs) = (self.me.clone(), self.p.listing.watch(), self.p.library.playlist_songs());
        let look = self.p.work.spawn(async move {
            loop {
                tokio::select! {
                    r = listing.changed() => if r.is_err() { return },
                    r = songs.changed() => if r.is_err() { return },
                }
                let Some(me) = me.upgrade() else { return };
                me.look();
            }
        });
        let (me, mut edits) = (self.me.clone(), self.p.bus.edits());
        let edited = self.p.work.spawn(async move {
            while let Some(edit) = edits.next().await {
                let Some(me) = me.upgrade() else { return };
                me.edited(&edit).await;
            }
        });
        [look, edited]
    }

    pub fn watch(&self) -> watch::Receiver<Arc<Shown>> {
        self.shown.subscribe()
    }

    pub fn now(&self) -> Arc<Shown> {
        self.shown.borrow().clone()
    }

    fn is_on(&self, who: &Who) -> bool {
        grown_up(who) && self.p.prefs.get(Store::Portable, &own(ON, who)).as_deref() == Some("true")
    }

    /// Settings' switch, for whoever's in use.
    pub fn set_on(&self, on: bool) {
        let Some(who) = self.p.in_use.borrow().account.clone().filter(grown_up) else { return };
        self.p.prefs.set(Store::Portable, &own(ON, &who), Some(if on { "true" } else { "false" }));
        self.look();
        self.refresh_soon();
    }

    /// The window's back.
    pub fn came(&self) {
        self.refresh_soon();
    }

    fn refresh_soon(&self) {
        if let Some(me) = self.me.upgrade() {
            self.p.work.spawn(async move { me.refresh().await }).detach();
        }
    }

    /// Their playlists, whether or not they can be added to.
    fn lists(&self, s: &State) -> (Vec<Playlist>, bool) {
        match self.p.listing.now().filter(|l| Some(&l.who) == s.who.as_ref()) {
            Some(l) => (l.playlists.iter().filter(|p| is_bad_list(&p.name)).cloned().collect(), true),
            None => (s.kept.clone(), false),
        }
    }

    /// Works out what's reported from everything that's known, and what that keeps out of the queue.
    fn look(&self) {
        let mut s = lock(&self.state);
        if self.p.in_use.borrow().account != s.who {
            return;
        }
        let mut now = Shown::default();
        if let Some(who) = s.who.as_ref().filter(|w| grown_up(w)) {
            now.on = self.is_on(who);
            let (lists, listed) = self.lists(&s);
            now.listed = listed;
            let seen = self.p.library.playlist_songs().borrow().clone();
            let mut wanted = s.queued.clone();
            wanted.extend(s.in_flight.clone());
            for kind in Report::ALL {
                let list = kind.find(&lists);
                let kept = |id: &str| s.kept_songs.iter().find(|(l, _)| l == id).map(|(_, songs)| &songs[..]);
                let songs = list.and_then(|p| seen.get(&p.id).map(|s| &s[..]).or_else(|| kept(&p.id)));
                now.there.extend(list.map(|_| kind));
                now.songs.insert(kind, reported(kind, songs.unwrap_or_default(), &wanted));
            }
        }
        let skipped = if now.on { now.songs.get(&Report::Song).cloned().unwrap_or_default() } else { HashSet::new() };
        let block = (*s.skipped != skipped).then(|| {
            s.skipped = Arc::new(skipped);
            s.skipped.clone()
        });
        self.shown.send_if_modified(|was| {
            let changed = **was != now;
            if changed {
                *was = Arc::new(now);
            }
            changed
        });
        // Still locked, so an older answer can't come after.
        if let Some(skipped) = block {
            let in_use = self.p.in_use.clone();
            // What another device plays here, it has checked.
            self.p.queue.set_blocked(
                (!skipped.is_empty()).then(|| {
                    Arc::new(move |song: &str| skipped.contains(song) && in_use.borrow().account.is_some()) as _
                }),
            );
        }
    }

    /// What's written down but not sent, for the playlists as they are.
    fn load_queued(&self) {
        let mut s = lock(&self.state);
        let Some(id) = s.who.as_ref().and_then(Who::id) else { return };
        let edits = Edits::new(self.p.db.clone(), &id.id()).all().unwrap_or_default();
        let (lists, _) = self.lists(&s);
        let kind_of = |id: &str| Report::ALL.into_iter().find(|k| k.find(&lists).is_some_and(|p| p.id == id));
        let mut queued = Wanted::new();
        for e in edits {
            let Some(kind) = kind_of(&e.playlist) else { continue };
            match e.edit {
                Edit::Add { song } => queued.insert((kind, song), true),
                Edit::Remove { song, .. } => queued.insert((kind, song), false),
                Edit::Rename { .. } => None,
            };
        }
        s.queued = queued;
        drop(s);
        self.look();
    }

    /// Makes what's missing, then fetches the lists again. Out of reach, those last seen stand.
    async fn refresh(&self) {
        let _one = self.refreshing.lock().await;
        let Some(who) = self.p.in_use.borrow().account.clone().filter(|w| self.is_on(w)) else { return };
        if let Err(e) = self.make_missing(&who).await {
            log::info!("the lists for reports not looked for: {e}");
        }
        if let Err(e) = self.p.library.refresh_playlists().await {
            log::info!("listing not fetched: {e}");
        }
        self.load_queued();
        let found = {
            let s = lock(&self.state);
            if s.who.as_ref() != Some(&who) {
                return;
            }
            let (lists, _) = self.lists(&s);
            Report::ALL.into_iter().filter_map(|k| k.find(&lists).map(|p| p.id.clone())).collect::<Vec<_>>()
        };
        for id in found {
            _ = self.p.library.playlist(&id).await;
        }
    }

    /// Only what two listings in a row haven't got, so a bad answer can't make another.
    async fn make_missing(&self, who: &Who) -> Result<(), Error> {
        let client = self.p.clients.of(who);
        let missing = async || -> Result<Vec<Report>, Error> {
            let all = client.strict.playlists().await?;
            Ok(Report::ALL.into_iter().filter(|k| k.is_missing(&all)).collect())
        };
        let first = missing().await?;
        if first.is_empty() {
            return Ok(());
        }
        let again = missing().await?;
        for kind in first.into_iter().filter(|k| again.contains(k)) {
            // Somebody else is in use, or it's been switched off.
            if self.p.in_use.borrow().account.as_ref() != Some(who) || !self.is_on(who) {
                return Ok(());
            }
            self.p.editor.create(kind.list(), vec![]).await?;
        }
        Ok(())
    }

    async fn edited(&self, edit: &Edited) {
        let ids: Vec<_> = {
            let s = lock(&self.state);
            if !s.who.as_ref().is_some_and(|w| self.is_on(w)) {
                return;
            }
            let (lists, _) = self.lists(&s);
            Report::ALL.into_iter().filter_map(|k| k.find(&lists).map(|p| p.id.clone())).collect()
        };
        let which = ids.into_iter().filter(|id| match edit {
            Edited::One(e) => e == id,
            Edited::Any => true,
        });
        let mut any = false;
        for id in which {
            any = true;
            _ = self.p.library.playlist(&id).await;
        }
        if any {
            self.load_queued();
        }
    }

    /// Reports `song`, or takes the report back. It counts at once.
    pub async fn toggle(&self, kind: Report, song: &str) -> Said {
        let key = (kind, song.to_owned());
        let (who, id, on) = {
            let mut s = lock(&self.state);
            let (lists, _) = self.lists(&s);
            let Some(who) = s.who.clone().filter(|w| self.is_on(w)) else { return Said::Failed(Error::ReadOnly) };
            let Some(list) = kind.find(&lists) else { return Said::NoList };
            let on = !self.now().has(kind, song);
            s.in_flight.insert(key.clone(), on);
            (who, list.id.clone(), on)
        };
        self.look();
        let outcome = if on {
            self.p.editor.add(&id, &[song.to_owned()]).await
        } else {
            self.p.editor.remove(&id, song, 0).await.0
        };
        if outcome == Outcome::Applied {
            _ = self.p.library.playlist(&id).await;
        }
        self.load_queued();
        {
            let mut s = lock(&self.state);
            if s.who.as_ref() == Some(&who) {
                s.in_flight.remove(&key);
            }
        }
        self.look();
        match outcome {
            Outcome::Applied if on => Said::Reported,
            Outcome::Applied => Said::TakenBack,
            Outcome::Queued => Said::Waits,
            Outcome::Conflict => Said::Conflict,
            Outcome::Failed(e) => Said::Failed(e),
        }
    }
}

/// Before the queue, which comes back without what's reported.
impl Theirs for Reports {
    fn arrive(&self, who: &Who) {
        let client = self.p.clients.of(who);
        let mut new = State { who: Some(who.clone()), ..State::default() };
        if self.is_on(who) {
            let all = client.kept(&Call::playlists()).and_then(|r| r.playlists).map(|l| l.playlist).unwrap_or_default();
            new.kept = all.into_iter().filter(|p| is_bad_list(&p.name)).collect();
            let songs = |p: &Playlist| {
                let whole = client.kept(&Call::playlist(&p.id))?.playlist?;
                Some((p.id.clone(), whole.entry.into_iter().map(|s| s.id).collect()))
            };
            new.kept_songs = new.kept.iter().filter_map(songs).collect();
        }
        {
            let mut s = lock(&self.state);
            new.skipped = s.skipped.clone();
            *s = new;
        }
        self.load_queued();
        self.refresh_soon();
    }

    /// Whoever looks after the server has its lists, and most likely wants to report songs here as well. Only on signing in,
    /// so switching it off lasts.
    fn signed_in<'a>(&'a self, who: &'a Who) -> Boxed<'a, ()> {
        Box::pin(async move {
            if !grown_up(who) || self.is_on(who) {
                return;
            }
            let Ok(all) = self.p.clients.of(who).strict.playlists().await else { return };
            let mine = all.iter().any(|p| is_bad_list(&p.name) && p.owned_by(&who.login.username));
            if mine && self.p.in_use.borrow().account.as_ref() == Some(who) {
                self.set_on(true);
            }
        })
    }

    fn forget(&self, id: &AccountId) -> Boxed<'_, ()> {
        self.p.prefs.set(Store::Portable, &own_by_id(ON, id), None);
        Box::pin(async {})
    }
}

/// Weak, as it has the bus.
struct Follow(Weak<Reports>);

impl Hook for Follow {
    fn after_sync<'a>(&'a self, _client: &'a Arc<Client>, now: bool) -> Boxed<'a, ()> {
        Box::pin(async move {
            if let Some(reports) = self.0.upgrade().filter(|_| now) {
                reports.refresh().await;
            }
        })
    }
}

#[cfg(test)]
mod tests;
