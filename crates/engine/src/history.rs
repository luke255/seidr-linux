//! A safety net for people's playlists, on this computer. Each state one of theirs is seen in is kept, whoever changed it,
//! so an earlier one can be saved as a copy, a smart one's rules put back, and a deleted playlist made again. **Nothing here
//! writes to the server.**
//!
//! Fed only by what the server itself just said: each playlist fetched whole ([`crate::library::Library::warm`] fetches
//! them all), and each listing.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use seidr_core::history::{KEEP, MAX_AGE_MS, keeps, keeps_rules};
use seidr_core::server::model::Playlist;
use seidr_core::server::{AccountId, native};
use seidr_core::smart::Object;
use seidr_core::sync::StoreError;
use serde_json::Value;
use tokio::sync::watch;

use crate::accounts::Theirs;
use crate::bus::Hook;
use crate::db::Db;
use crate::session::Who;
use crate::sync_store::{Version, Versions};
use crate::{Boxed, lock};

pub struct History {
    db: Db,
    now: Box<dyn Fn() -> i64 + Send + Sync>,
    /// One at a time: each compares with the newest there is.
    turn: Mutex<()>,
    moved: watch::Sender<u32>,
}

/// A version's rules, or None if it has none, or they no longer read.
pub fn rules_of(v: &Version) -> Option<Object> {
    serde_json::from_str(v.rules.as_deref()?).ok()
}

impl History {
    pub(crate) fn new(db: Db, now: impl Fn() -> i64 + Send + Sync + 'static) -> History {
        History { db, now: Box::new(now), turn: Mutex::default(), moved: watch::Sender::default() }
    }

    /// Moves when anything's added or goes, anybody's.
    pub fn watch(&self) -> watch::Receiver<u32> {
        self.moved.subscribe()
    }

    /// Newest first: that's how the playlist is now.
    pub fn versions(&self, who: &Who, playlist: &str) -> Vec<Version> {
        self.read(who, |v| v.of(playlist))
    }

    /// Each deleted playlist as it last was, the latest to go first.
    pub fn deleted(&self, who: &Who) -> Vec<Version> {
        self.read(who, Versions::deleted)
    }

    fn read(&self, who: &Who, what: impl FnOnce(&Versions) -> Result<Vec<Version>, StoreError>) -> Vec<Version> {
        let Some(id) = who.id() else { return vec![] };
        what(&Versions::new(self.db.clone(), &id.id())).unwrap_or_else(|e| {
            log::warn!("earlier versions can't be read: {e}");
            vec![]
        })
    }

    /// A visitor's is their own devices' to keep. `work` says whether it changed anything.
    fn write(&self, who: &Who, work: impl FnOnce(&Versions, i64) -> Result<bool, StoreError>) {
        let Some(id) = who.id() else { return };
        let _one = lock(&self.turn);
        match work(&Versions::new(self.db.clone(), &id.id()), (self.now)()) {
            Ok(false) => {}
            Ok(true) => self.moved.send_modify(|n| *n = n.wrapping_add(1)),
            Err(e) => log::warn!("an earlier version isn't kept: {e}"),
        }
    }

    fn note(&self, who: &Who, new: Version, same: impl FnOnce(&Version) -> bool) {
        self.write(who, |all, now| {
            if let Some(last) = all.newest(&new.playlist)?.filter(|last| last.name == new.name && same(last)) {
                if last.deleted_at.is_some() {
                    all.set_deleted(last.id, None)?;
                }
                return Ok(last.deleted_at.is_some());
            }
            all.add(&Version { saved_at: now, ..new.clone() })?;
            all.keep_newest(&new.playlist, KEEP)?;
            all.drop_older_than(now - MAX_AGE_MS)?;
            Ok(true)
        });
    }

    /// One of `who`'s own smart playlists has these rules on the server.
    pub(crate) fn seen_rules(&self, who: &Who, playlist: &str, name: &str, rules: &Object) {
        if !keeps_rules(name) {
            return;
        }
        let text = Some(Value::Object(rules.clone()).to_string());
        self.note(who, version(playlist, name, vec![], text), |last| rules_of(last).as_ref() == Some(rules));
    }

    /// It was just deleted from here.
    pub(crate) fn gone(&self, who: &Who, playlist: &str) {
        self.write(who, |all, now| match all.newest(playlist)?.filter(|v| v.deleted_at.is_none()) {
            Some(v) => all.set_deleted(v.id, Some(now)).map(|()| true),
            None => Ok(false),
        });
    }

    /// A deleted one was made again as `to`, and its history goes with it.
    pub(crate) fn restored(&self, who: &Who, from: &str, to: &str) {
        self.write(who, |all, _| all.move_to(from, to).map(|()| true));
    }
}

fn version(playlist: &str, name: &str, songs: Vec<String>, rules: Option<String>) -> Version {
    Version { id: 0, playlist: playlist.into(), name: name.into(), songs, saved_at: 0, deleted_at: None, rules }
}

/// `who`'s own, or the server doesn't say whose.
pub(crate) fn is_own(who: &Who, p: &native::Playlist) -> bool {
    Playlist { owner: p.owner.clone(), ..Playlist::default() }.owned_by(&who.login.username)
}

impl Hook for History {
    fn seen(&self, who: &Who, p: &Playlist) {
        if keeps(p, jiff::ZonedDateTime::now().date()) {
            let songs: Vec<_> = p.entry.iter().map(|s| s.id.clone()).collect();
            self.note(who, version(&p.id, &p.name, songs.clone(), None), |last| last.songs == songs);
        }
    }

    /// One with history that isn't there has been deleted, and one that's back hasn't.
    fn listed(&self, who: &Who, all: &[Playlist]) {
        let there: HashSet<&str> = all.iter().map(|p| p.id.as_str()).collect();
        self.write(who, |kept, now| {
            let mut changed = false;
            for (id, playlist, deleted) in kept.newest_of_each()? {
                if there.contains(playlist.as_str()) == deleted {
                    kept.set_deleted(id, (!deleted).then_some(now))?;
                    changed = true;
                }
            }
            kept.drop_deleted_before(now - MAX_AGE_MS)?;
            Ok(changed)
        });
    }

    fn rules(&self, who: &Who, all: &[native::Playlist]) {
        for p in all.iter().filter(|p| is_own(who, p)) {
            if let Some(rules) = &p.rules {
                self.seen_rules(who, &p.id, &p.name, rules);
            }
        }
    }
}

impl Theirs for History {
    fn forget(&self, id: &AccountId) -> Boxed<'_, ()> {
        let id = id.id();
        Box::pin(async move {
            let _one = lock(&self.turn);
            if let Err(e) = Versions::new(self.db.clone(), &id).clear() {
                log::error!("a signed-out person's earlier versions are still here: {e}");
            }
        })
    }
}

impl History {
    /// Hears what the server says, from here on.
    pub(crate) fn listen(self: &Arc<Self>, bus: &crate::bus::Bus) {
        bus.hook(self.clone());
    }
}

#[cfg(test)]
mod tests {
    //! Android's PlaylistHistoryTest.
    use std::sync::atomic::{AtomicI64, Ordering};

    use seidr_core::server::Login;
    use seidr_core::server::model::Song;
    use serde_json::json;

    use super::*;

    struct Rig {
        h: History,
        clock: Arc<AtomicI64>,
        luke: Who,
        sam: Who,
    }

    fn rig() -> Rig {
        let clock = Arc::new(AtomicI64::new(1_000));
        let now = clock.clone();
        let h = History::new(Db::in_memory().expect("opens"), move || now.load(Ordering::SeqCst));
        let who = |name: &str| Who::account(AccountId::new("main", name), Login::new("http://s", name, "p"));
        Rig { h, clock, luke: who("luke"), sam: who("sam") }
    }

    fn songs(ids: &str) -> Playlist {
        let entry = ids.chars().map(|c| Song { id: c.into(), ..Song::default() }).collect();
        Playlist { id: "p".into(), name: "Mix".into(), entry, ..Playlist::default() }
    }

    fn named(p: Playlist, name: &str) -> Playlist {
        Playlist { name: name.into(), ..p }
    }

    fn rules(year: i32) -> Object {
        json!({"all": [{"is": {"year": year}}], "sort": "+title"}).as_object().cloned().expect("an object")
    }

    impl Rig {
        /// The songs of each version, the oldest first.
        fn kept(&self, who: &Who, id: &str) -> Vec<String> {
            self.h.versions(who, id).iter().rev().map(|v| v.songs.concat()).collect()
        }

        fn is_deleted(&self) -> bool {
            self.h.versions(&self.luke, "p")[0].deleted_at.is_some()
        }

        fn later(&self) {
            self.clock.fetch_add(MAX_AGE_MS + 1, Ordering::SeqCst);
        }
    }

    #[test]
    fn keeps_each_change_once() {
        let r = rig();
        for p in [songs("ab"), songs("ab"), songs("a"), named(songs("a"), "Renamed")] {
            r.h.seen(&r.luke, &p);
        }
        assert_eq!(r.kept(&r.luke, "p"), ["ab", "a", "a"]);
        assert_eq!(*r.h.watch().borrow(), 3);
    }

    #[tokio::test]
    async fn each_account_has_its_own_history() {
        let r = rig();
        r.h.seen(&r.luke, &songs("a"));
        r.h.seen(&r.sam, &songs("a"));
        r.h.seen(&r.sam, &songs("b"));
        r.h.forget(r.sam.id().expect("an account")).await;
        r.h.seen(&r.luke, &songs("a"));
        assert_eq!((r.kept(&r.luke, "p"), r.kept(&r.sam, "p").len()), (vec!["a".to_owned()], 0));
    }

    #[test]
    fn keeps_each_change_of_a_smart_playlists_rules() {
        let r = rig();
        r.h.seen_rules(&r.luke, "s", "Smart", &rules(2000));
        // In another order they're the same.
        let turned = json!({"sort": "+title", "all": [{"is": {"year": 2000}}]});
        r.h.seen_rules(&r.luke, "s", "Smart", turned.as_object().expect("an object"));
        r.h.seen_rules(&r.luke, "s", "Smart", &rules(2001));
        r.h.seen_rules(&r.luke, "s", "Renamed", &rules(2001));
        // Its songs never go in, nor do the rules of the app's own lists.
        r.h.seen(&r.luke, &Playlist { id: "s".into(), readonly: true, ..songs("a") });
        r.h.seen_rules(&r.luke, "b", "Bad: Songs", &rules(1));
        let all = r.h.versions(&r.luke, "s");
        assert_eq!((all.len(), rules_of(&all[2])), (3, Some(rules(2000))));
        assert!(all.iter().all(|v| v.songs.is_empty()) && r.h.versions(&r.luke, "b").is_empty());
    }

    #[test]
    fn only_ones_own_rules_from_a_listing() {
        let r = rig();
        let of = |id: &str, owner: Option<&str>| native::Playlist {
            id: id.into(),
            name: id.into(),
            owner: owner.map(str::to_owned),
            rules: Some(rules(1)),
            ..native::Playlist::default()
        };
        r.h.rules(&r.luke, &[of("mine", Some("Luke")), of("sams", Some("sam"))]);
        assert_eq!((r.h.versions(&r.luke, "mine").len(), r.h.versions(&r.luke, "sams").len()), (1, 0));
    }

    #[test]
    fn leaves_out_smart_and_app_lists() {
        let r = rig();
        r.h.seen(&r.luke, &Playlist { readonly: true, ..songs("a") });
        r.h.seen(&r.luke, &named(songs("a"), "Bad: Songs"));
        assert!(r.h.versions(&r.luke, "p").is_empty());
    }

    #[test]
    fn missing_from_a_listing_is_deleted_and_back_is_not() {
        let r = rig();
        r.h.seen(&r.luke, &songs("a"));
        r.h.listed(&r.luke, &[]);
        assert_eq!(r.h.deleted(&r.luke)[0].deleted_at, Some(1_000));
        r.h.listed(&r.luke, &[songs("")]);
        assert!(!r.is_deleted() && r.h.deleted(&r.luke).is_empty());
        // Theirs to keep, when it's only played here for them.
        r.h.listed(&Who::visitor(r.luke.login.clone()), &[]);
        assert!(!r.is_deleted());
    }

    #[test]
    fn seen_again_undeletes() {
        let r = rig();
        r.h.seen(&r.luke, &songs("a"));
        r.h.gone(&r.luke, "p");
        assert!(r.is_deleted());
        r.h.seen(&r.luke, &songs("a"));
        assert!(!r.is_deleted());
    }

    #[test]
    fn old_versions_go_but_the_newest_stays() {
        let r = rig();
        r.h.seen(&r.luke, &songs("a"));
        r.later();
        r.h.seen(&r.luke, &songs("ab"));
        assert_eq!(r.kept(&r.luke, "p"), ["ab"]);
        r.later();
        r.h.seen(&r.luke, &songs("ab"));
        assert_eq!(r.kept(&r.luke, "p"), ["ab"]);
    }

    #[test]
    fn deleted_playlists_go_after_their_time() {
        let r = rig();
        r.h.seen(&r.luke, &songs("a"));
        r.h.seen(&r.luke, &songs("ab"));
        r.h.gone(&r.luke, "p");
        r.later();
        r.h.listed(&r.luke, &[]);
        assert!(r.h.versions(&r.luke, "p").is_empty());
    }

    #[test]
    fn restored_takes_its_history_and_is_no_longer_deleted() {
        let r = rig();
        r.h.seen(&r.luke, &songs("a"));
        r.h.seen(&r.luke, &songs("ab"));
        r.h.gone(&r.luke, "p");
        r.h.restored(&r.luke, "p", "q");
        assert_eq!((r.kept(&r.luke, "q").len(), r.kept(&r.luke, "p").len()), (2, 0));
        assert!(r.h.deleted(&r.luke).is_empty());
    }
}
