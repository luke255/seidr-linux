//! The downloader: one song at a time, the one that's waited longest first, each as somebody signed in here who wants it.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use seidr_core::server::AccountId;
use seidr_core::sync::{Download, DownloadState, PoolStore, sweep};

use super::fetch::{Broke, fetch};
use super::folders::note;
use super::{Downloads, Stuck};
use crate::clock::{self, boottime, now_ms};
use crate::lock;
use crate::session::Who;
use crate::sync_store::{self, Pool};

/// Always left free for the system and everything else.
pub(super) const RESERVE: u64 = 300 * 1024 * 1024;
/// After the server's gone in the middle of it: this, then twice as long each time.
const FIRST_WAIT: Duration = Duration::from_secs(30);
const LONGEST_WAIT: Duration = Duration::from_secs(60 * 60);

enum Ended {
    /// Nothing's left that can be fetched.
    Done,
    /// The network's gone, or may no longer be used for this.
    Stopped,
    /// There's no room, or no folder.
    Stuck(Stuck),
    /// Nobody answers.
    Away,
}

impl Downloads {
    pub(super) async fn keep_fetching(self: Arc<Self>) {
        // Nothing can be half-way through yet.
        if let Err(e) = sync_store::reset_interrupted(&self.p.db) {
            log::error!("interrupted downloads can't be started again: {e}");
        }
        let mut wait = FIRST_WAIT;
        loop {
            // One asked for while it runs is one more after it.
            self.fetch.notified().await;
            // A disk that was away or full, last time.
            let full = if self.folders.is_moving() { self.move_music().await } else { None };
            loop {
                self.until_it_may().await;
                let ended = self.run().await;
                *lock(&self.stuck) = if let Ended::Stuck(why) = ended { Some(why) } else { full };
                self.changed();
                match ended {
                    Ended::Stopped => {}
                    Ended::Away => {
                        let mut status = self.p.status.watch();
                        let returns = status.borrow_and_update().returns;
                        tokio::select! {
                            () = clock::until(boottime() + self.p.pace.of(wait)) => {}
                            _ = status.wait_for(|s| s.returns != returns) => {}
                        }
                        wait = (wait * 2).min(LONGEST_WAIT);
                    }
                    Ended::Done => {
                        wait = FIRST_WAIT;
                        self.fill().await;
                        break;
                    }
                    Ended::Stuck(_) => break,
                }
            }
        }
    }

    /// There's a network, and it's one to download on.
    pub(super) fn may(&self) -> bool {
        let s = self.p.status.now();
        s.network && !(s.metered && self.only_unmetered())
    }

    async fn until_it_may(&self) {
        let (mut status, mut halt) = (self.p.status.watch(), self.halt.subscribe());
        while !self.may() {
            // The page says why they're waiting.
            self.changed();
            tokio::select! {
                _ = status.changed() => {}
                _ = halt.changed() => {}
            }
        }
        self.changed();
    }

    /// Until it may no longer, or something's changed about how. Cut short like this, a song goes on from there next time.
    async fn until_halted(&self, mut halt: tokio::sync::watch::Receiver<u32>) {
        let mut status = self.p.status.watch();
        while self.may() {
            tokio::select! {
                _ = status.changed() => {}
                _ = halt.changed() => return,
            }
        }
    }

    /// Whoever's signed in here of those who want it: the one in use first. Their login, if its password can be had.
    async fn one_of(&self, claimants: &[String]) -> Option<Who> {
        let accounts = self.p.accounts.upgrade()?;
        let all: Vec<AccountId> = accounts.watch().borrow().accounts.iter().map(|a| a.id.clone()).collect();
        let now = self.p.in_use.borrow().account.as_ref().and_then(Who::id).cloned();
        let mut here: Vec<_> = all.into_iter().filter(|id| claimants.contains(&id.id())).collect();
        here.sort_by_key(|id| Some(id) != now.as_ref());
        for id in here {
            if let Some(who) = accounts.who_quietly(&id).await {
                return Some(who);
            }
        }
        None
    }

    async fn run(self: &Arc<Self>) -> Ended {
        let mut tried: HashSet<(String, String)> = HashSet::new();
        let mut away: HashSet<String> = HashSet::new();
        loop {
            // From before anything's looked at: what's halted while it's got ready is halted too.
            let halt = self.halt.subscribe();
            if !self.may() {
                return Ended::Stopped;
            }
            // Read again after each, so songs that have come since are among them.
            let waiting = match sync_store::pending_downloads(&self.p.db) {
                Ok(all) => all,
                Err(e) => {
                    log::error!("what to download can't be read: {e}");
                    return Ended::Done;
                }
            };
            let next = waiting.into_iter().find(|(pool, d)| {
                d.state != DownloadState::Failed
                    && !away.contains(pool)
                    && !tried.contains(&(pool.clone(), d.track.id.clone()))
            });
            let Some((pool, row)) = next else { return Ended::Done };
            tried.insert((pool.clone(), row.track.id.clone()));
            let store = Pool::new(self.p.db.clone(), &pool);
            let claimants = store.claimants(&row.track.id).unwrap_or_default();
            if claimants.is_empty() {
                // Looked at again with the files locked.
                self.sweep(&pool).await;
                continue;
            }
            // Wanted only by somebody who isn't here, or whose password can't be read: it waits for them.
            let Some(who) = self.one_of(&claimants).await else { continue };
            let is_now = self.p.in_use.borrow().account.as_ref() == Some(&who);

            if !self.folders.ready() {
                log::warn!("the folder for music isn't there");
                return Ended::Stuck(Stuck::NoFolder);
            }
            let Ok(part) = self.folders.part(&pool, &row.track.id) else { return Ended::Stuck(Stuck::NoFolder) };
            let have = std::fs::metadata(&part).map_or(0, |m| m.len());
            let need = u64::try_from(row.track.size).unwrap_or(0).saturating_sub(have) + RESERVE;
            if self.folders.free().is_some_and(|free| free < need) {
                log::warn!("downloads wait: {} MB needed", need / 1_000_000);
                return Ended::Stuck(Stuck::Full(need));
            }
            *lock(&self.stuck) = None;

            let set = |state, why: Option<&str>| {
                if let Err(e) = store.set_state(&row.track.id, state, why, row.updated_at) {
                    log::error!("{}: {e}", row.track.id);
                }
                self.changed();
            };
            set(DownloadState::Downloading, None);
            let client = self.p.clients.of(&who);
            let odd = lock(&self.odd).get(&(pool.clone(), row.track.id.clone())).copied();
            let tell = |bytes: u64| {
                let _ = store.set_progress(&row.track.id, i64::try_from(bytes).unwrap_or(i64::MAX));
                self.changed();
            };
            match fetch(&client, &row, part.clone(), odd, self.until_halted(halt), tell).await {
                Ok(length) => match self.keep(&store, &row, &part, length).await {
                    Ok(kept) => {
                        if kept && is_now {
                            self.fill_for(&client, &row).await;
                        }
                    }
                    Err(e) if super::folders::is_full(&e) => {
                        set(DownloadState::Failed, Some("Storage full"));
                        return Ended::Stuck(Stuck::Full(need));
                    }
                    Err(e) => set(DownloadState::Failed, Some(&e.to_string())),
                },
                Err(Broke::Stopped) => {
                    set(DownloadState::Queued, None);
                    return Ended::Stopped;
                }
                Err(Broke::Full) => {
                    log::warn!("no room for {}", row.track.id);
                    set(DownloadState::Failed, Some("Storage full"));
                    return Ended::Stuck(Stuck::Full(need));
                }
                Err(Broke::Size(length, why)) => {
                    log::warn!("{} not kept: {why}", row.track.id);
                    lock(&self.odd).insert((pool.clone(), row.track.id.clone()), length);
                    set(DownloadState::Failed, Some(&why));
                }
                Err(Broke::Failed(why)) => {
                    log::warn!("{} not downloaded: {why}", row.track.id);
                    set(DownloadState::Failed, Some(&why));
                }
                Err(Broke::Away(e)) => {
                    log::info!("{} broke off: {e}", row.track.id);
                    // This song, or the server? It says so itself, and that tells the rest of Seiðr too.
                    if client.strict.ping().await.is_ok() {
                        set(DownloadState::Failed, Some(&e.to_string()));
                        continue;
                    }
                    set(DownloadState::Queued, None);
                    if is_now {
                        return Ended::Away;
                    }
                    away.insert(pool);
                }
            }
        }
    }

    /// The commit: with the files locked, and only if somebody still wants this very version. True if it's kept.
    async fn keep(&self, store: &Pool, row: &Download, part: &std::path::Path, length: u64) -> std::io::Result<bool> {
        let id = &row.track.id;
        let broken = |e: seidr_core::sync::StoreError| std::io::Error::other(e.to_string());
        let mut files = self.files.lock().await;
        let now = store.download(id).map_err(broken)?;
        let wanted = !store.claimants(id).map_err(broken)?.is_empty();
        let Some(now) = now.filter(|_| wanted) else {
            // The sweep has the version it was replacing, too, and leaves one that's playing.
            for file in [part.to_owned(), note(part)] {
                let _ = std::fs::remove_file(file);
            }
            let report = sweep(&mut files, store, &self.around(false));
            self.swept(store.pool(), report);
            return Ok(false);
        };
        if (now.track.size, &now.track.suffix) != (row.track.size, &row.track.suffix) {
            // The server's has changed meanwhile: that one's waiting to be fetched.
            return Ok(false);
        }
        if self.folders.part(store.pool(), id)? != part || !part.exists() {
            // The music's going elsewhere, and this was begun in the old folder. Or it was switched off and on again while
            // it came, and the sweep in between had the part.
            store.set_state(id, DownloadState::Queued, None, row.updated_at).map_err(broken)?;
            self.fetch.notify_one();
            return Ok(false);
        }
        let (folders, at) = (self.folders.clone(), part.to_owned());
        let (pool, song, suffix) = (store.pool().to_owned(), id.clone(), row.track.suffix.clone());
        let rel = self.p.work.blocking(move || folders.keep(&pool, &song, &suffix, &at)).await?;
        let done = Download {
            state: DownloadState::Done,
            path: Some(rel.clone()),
            bytes_done: i64::try_from(length).unwrap_or(i64::MAX),
            error: None,
            updated_at: now_ms(),
            track: now.track,
        };
        store.save_downloads(&[done]).map_err(broken)?;
        {
            let mut paths = self.paths.write().unwrap_or_else(std::sync::PoisonError::into_inner);
            paths.entry(store.pool().to_owned()).or_default().insert(id.clone(), rel.clone());
        }
        if let Some(older) = now.path.filter(|p| *p != rel)
            && let Err(e) = self.folders.drop_older(&older)
        {
            log::warn!("an older version of {id} is still here: {e}");
        }
        lock(&self.odd).remove(&(store.pool().to_owned(), id.clone()));
        self.changed();
        Ok(true)
    }
}
