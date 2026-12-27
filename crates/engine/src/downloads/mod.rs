//! Offline sync at work: what starts a pass, the downloader, and what the window shows of them. The rules are core's
//! (`seidr_core::sync` and `seidr_core::downloads`).
//!
//! **Files are deleted, and a finished one put in its place, only with [`Downloads::files`] locked.** A pass holds it from
//! start to finish; whatever else touches the files waits for it, or cuts it short first, which is always safe.
//!
//! Everything that wants a pass asks [`Bus::sync`]. Asks that come while one's going are one more after it.

mod companions;
mod fetch;
mod folders;
mod passes;
mod run;
mod shown;
#[cfg(test)]
mod tests;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::Duration;

use seidr_core::server::AccountId;
use seidr_core::sync::{Answer, Files, Held, PoolStore, Source, SourceType, SyncStore, sweep};
use tokio::sync::{Notify, watch};

pub use shown::{Here, Line, Other, Shown, Stuck};

use crate::accounts::{Accounts, Theirs};
use crate::bus::{Bus, Change, Heard, SyncAsk};
use crate::clock::{self, boottime};
use crate::covers::SavedCovers;
use crate::db::{Db, Prefs, Store};
use crate::engine::Pace;
use crate::kids::Kids;
use crate::library::Library;
use crate::offsets::Offsets;
use crate::queue::Queue;
use crate::scrobbles::Scrobbles;
use crate::server::Clients;
use crate::session::{InUse, Who};
use crate::sound::Songs;
use crate::status::ServerStatus;
use crate::sync_store::{self, Account, Edits, Pool, Versions};
use crate::task::{Task, Worker};
use crate::{Boxed, lock};
use folders::{Folders, Remover};

/// On unless it's switched off: this computer's, for everybody on it.
const UNMETERED_ONLY: &str = "wifi_only";
/// Reading the tables again for the window can wait this long for more to change.
const GATHER: Duration = Duration::from_millis(250);
/// A window coming into sight starts a pass at most this often.
const COMES: Duration = Duration::from_secs(60);

/// How syncing's going, for the account in use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Syncing {
    pub running: bool,
    /// When the last pass ended, in ms, since Seiðr started.
    pub last: Option<i64>,
    /// Playlists and albums that pass couldn't check.
    pub failed: usize,
}

pub(crate) struct Parts {
    pub db: Db,
    pub prefs: Prefs,
    pub clients: Arc<Clients>,
    pub accounts: Weak<Accounts>,
    pub queue: Weak<Queue>,
    pub scrobbles: Arc<Scrobbles>,
    pub offsets: Arc<Offsets>,
    pub library: Arc<Library>,
    pub kids: Arc<Kids>,
    pub status: Arc<ServerStatus>,
    pub bus: Arc<Bus>,
    pub in_use: watch::Receiver<InUse>,
    pub work: Worker,
    pub pace: Pace,
}

/// By server, then song: the file's name in the folder.
type Paths = HashMap<String, HashMap<String, String>>;

pub struct Downloads {
    p: Parts,
    folders: Arc<Folders>,
    files: tokio::sync::Mutex<Files<Remover>>,
    /// Kept between passes, and held for each: one pass at a time.
    engines: tokio::sync::Mutex<HashMap<AccountId, passes::Pass>>,
    /// Sources to fetch whole in the next pass. None: nobody's asked for one.
    asked: Mutex<Option<BTreeSet<String>>>,
    ask: Notify,
    /// Moves to cut a pass short; it's asked for again.
    cut: watch::Sender<u32>,
    /// Something's waiting to be downloaded, or how it may be has changed.
    fetch: Notify,
    /// Moves to stop the song that's coming; what's here of it is kept.
    halt: watch::Sender<u32>,
    retrying: AtomicBool,
    /// Servers with a song nobody wants that was playing.
    playing: Mutex<HashSet<String>>,
    stuck: Mutex<Option<Stuck>>,
    /// Asked for by the player's thread.
    paths: RwLock<Paths>,
    companions: companions::Asked,
    /// When a window last came into sight, by [`boottime`].
    seen: Mutex<Duration>,
    /// By server and song: how long a whole file was that wasn't as long as its list said.
    odd: Mutex<HashMap<(String, String), u64>>,
    stale: Notify,
    shown: watch::Sender<Arc<Shown>>,
    syncing: watch::Sender<Syncing>,
}

impl Downloads {
    pub(crate) fn new(parts: Parts, data: &Path) -> Arc<Downloads> {
        let folders = Arc::new(Folders::new(data, parts.prefs.clone()));
        let it = Arc::new(Downloads {
            files: tokio::sync::Mutex::new(Files::new(Remover(folders.clone()))),
            folders,
            p: parts,
            engines: tokio::sync::Mutex::default(),
            asked: Mutex::default(),
            ask: Notify::new(),
            cut: watch::Sender::new(0),
            fetch: Notify::new(),
            halt: watch::Sender::new(0),
            retrying: AtomicBool::new(false),
            playing: Mutex::default(),
            stuck: Mutex::default(),
            paths: RwLock::default(),
            companions: companions::Asked::default(),
            seen: Mutex::new(boottime()),
            odd: Mutex::default(),
            stale: Notify::new(),
            shown: watch::Sender::default(),
            syncing: watch::Sender::default(),
        });
        // Before anything plays.
        it.look_for_paths();
        it
    }

    /// For as long as the engine lives.
    pub(crate) fn start(self: &Arc<Self>) -> Vec<Task<()>> {
        let w = &self.p.work;
        self.fetch.notify_one();
        vec![
            w.spawn(self.clone().keep_shown()),
            // Listening from now, not from when it first gets a turn: whoever's in use arrives any moment.
            w.spawn(self.clone().listen(self.p.bus.syncs())),
            w.spawn(self.clone().keep_passing()),
            w.spawn(self.clone().every_so_often()),
            w.spawn(self.clone().keep_fetching()),
            w.spawn(self.clone().follow_the_song()),
            w.spawn(self.clone().finish_what_was_begun()),
        ]
    }

    // -- for the window

    /// Somebody's looking again. Windows come and go far more often than there's anything new.
    pub fn came(&self) {
        let now = boottime();
        let before = std::mem::replace(&mut *lock(&self.seen), now);
        if now.saturating_sub(before) >= self.p.pace.of(COMES) {
            self.p.bus.sync(SyncAsk::All);
        } else {
            *lock(&self.seen) = before;
        }
    }

    pub fn watch(&self) -> watch::Receiver<Arc<Shown>> {
        self.shown.subscribe()
    }

    pub fn shown(&self) -> Arc<Shown> {
        self.shown.borrow().clone()
    }

    pub fn syncing(&self) -> watch::Receiver<Syncing> {
        self.syncing.subscribe()
    }

    /// Bytes there's room for. None: the folder isn't there.
    pub async fn look_for_room(&self) -> Option<u64> {
        let folders = self.folders.clone();
        self.p.work.blocking(move || folders.free()).await
    }

    pub fn only_unmetered(&self) -> bool {
        self.p.prefs.get(Store::Device, UNMETERED_ONLY).as_deref() != Some("false")
    }

    /// Takes effect at once, on the song that's coming too.
    pub fn set_only_unmetered(&self, on: bool) {
        self.p.prefs.set(Store::Device, UNMETERED_ONLY, Some(if on { "true" } else { "false" }));
        self.halt();
        self.changed();
    }

    /// Where the user has put the music, if not in the app's own folder.
    pub fn folder(&self) -> Option<PathBuf> {
        self.folders.chosen()
    }

    /// Puts the music in a folder of its own inside `to` (None: back in the app's own), and moves what's here, which plays
    /// all the while.
    pub async fn choose_folder(self: &Arc<Self>, to: Option<PathBuf>) -> std::io::Result<()> {
        self.halt();
        {
            let _engines = self.engines_now().await;
            let _files = self.files.lock().await;
            let folders = self.folders.clone();
            self.p.work.blocking(move || folders.choose(to.as_deref())).await?;
        }
        self.halt();
        let me = self.clone();
        self.p.work.spawn(async move { me.finish_what_was_begun().await }).detach();
        self.changed();
        Ok(())
    }

    /// The Download switch, for whoever's in use. On, it's fetched straight away, or once the server can be reached. Off,
    /// what nobody else wants goes. False: it can't be (a guest, or nobody).
    pub fn switch(self: &Arc<Self>, source: &Source, on: bool) -> bool {
        let who = self.p.in_use.borrow().account.clone().filter(|w| !w.login.guest);
        let Some(id) = who.as_ref().and_then(Who::id) else { return false };
        let account = Account::new(self.p.db.clone(), &id.id(), id.pool());
        if on {
            if let Err(e) = account.switch_on(source) {
                log::error!("{} can't be switched on: {e}", source.id);
                return false;
            }
            self.changed();
            self.p.bus.sync_source(&source.id);
            return true;
        }
        self.switch_off(account, &source.id)
    }

    fn switch_off(self: &Arc<Self>, account: Account, source: &str) -> bool {
        // At once, whatever a pass is waiting for: it finds the source gone, and adds nothing to it.
        if let Err(e) = account.remove_source(source) {
            log::error!("{source} can't be switched off: {e}");
            return false;
        }
        self.changed();
        let me = self.clone();
        let tidy = async move {
            // The source stays as it is by now: it may be on again.
            me.sweep(account.pool()).await;
            if account.held().ok().flatten().is_some() {
                // It may have been about this one.
                me.p.bus.sync(SyncAsk::These(BTreeSet::new()));
            }
        };
        self.p.work.spawn(tidy).detach();
        true
    }

    /// `who` has deleted it from the server, here.
    pub(crate) fn deleted(self: &Arc<Self>, who: &Who, source: &str) {
        if let Some(account) = self.having(who, source) {
            self.switch_off(account, source);
        }
    }

    /// `who`'s account, if they have `source` switched on.
    fn having(&self, who: &Who, source: &str) -> Option<Account> {
        let id = who.id()?;
        let account = Account::new(self.p.db.clone(), &id.id(), id.pool());
        account.sources().is_ok_and(|all| all.iter().any(|s| s.id == source)).then_some(account)
    }

    /// Sync now: everything that's switched on, whole.
    pub fn sync_now(&self) {
        let all = self.shown().sources.iter().map(|l| l.source.id.clone()).collect();
        self.p.bus.sync(SyncAsk::These(all));
    }

    /// Every song that failed, whoever it's for.
    pub fn retry_failed(&self) {
        if let Err(e) = sync_store::retry_all_failed(&self.p.db) {
            log::error!("failed downloads can't be tried again: {e}");
        }
        self.changed();
        self.fetch.notify_one();
    }

    /// What to do with songs the server no longer has, asked about by [`Shown::held`]. **Only for those in `about`**: more
    /// may have gone since the question came up. Deleting waits for the server to say so once more.
    pub fn answer(&self, about: &Held, answer: Answer) {
        let who = self.p.in_use.borrow().account.clone();
        let Some(id) = who.as_ref().and_then(Who::id) else { return };
        let account = Account::new(self.p.db.clone(), &id.id(), id.pool());
        let held = account.held().ok().flatten().filter(|h| h.songs == about.songs);
        let Some(held) = held else { return };
        let answered = Held { answer: Some((answer, clock::now_ms())), ..held };
        if let Err(e) = account.set_held(Some(&answered)) {
            log::error!("the answer can't be kept: {e}");
            return;
        }
        self.changed();
        if answer == Answer::Delete {
            self.p.bus.sync(SyncAsk::These(BTreeSet::new()));
        }
    }

    /// `who`'s account and the playlists they have switched on, by the server's ids.
    pub(crate) fn playlists_of(&self, who: &Who) -> Option<(Account, Vec<String>)> {
        let id = who.id()?;
        let account = Account::new(self.p.db.clone(), &id.id(), id.pool());
        let all = account.sources().inspect_err(|e| log::warn!("what's downloaded can't be read: {e}")).ok()?;
        Some((account, all.into_iter().filter(|s| s.kind == SourceType::Playlist).map(|s| s.server_id).collect()))
    }

    /// How many edits wait has changed.
    pub(crate) fn edits_changed(&self) {
        self.changed();
    }

    // -- the lookups

    fn look_for_paths(&self) {
        let all = match sync_store::paths(&self.p.db) {
            Ok(all) => all,
            Err(e) => return log::error!("where songs are can't be read: {e}"),
        };
        let mut paths = Paths::new();
        for (pool, song, path) in all {
            paths.entry(pool).or_default().insert(song, path);
        }
        *self.paths.write().unwrap_or_else(std::sync::PoisonError::into_inner) = paths;
    }

    fn pool_now(&self) -> Option<String> {
        self.p.in_use.borrow().account.as_ref()?.id().map(|id| id.pool().to_owned())
    }

    /// The tables have changed: the window hears of it in a moment.
    fn changed(&self) {
        self.stale.notify_one();
    }

    async fn keep_shown(self: Arc<Self>) {
        let mut in_use = self.p.in_use.clone();
        let mut changes = self.p.bus.changes();
        let mut reader = shown::Reader::default();
        loop {
            in_use.borrow_and_update();
            let who = in_use.borrow().account.as_ref().and_then(Who::id).cloned();
            let me = self.clone();
            let metered = self.only_unmetered() && self.p.status.now().metered;
            let stuck = (*lock(&self.stuck)).or(metered.then_some(Stuck::Metered));
            let read = self.p.work.blocking(move || {
                me.look_for_paths();
                let shown = reader.read(&me.p.db, who.as_ref(), |song| me.p.kids.may_have(song), stuck);
                let moving = me.folders.is_moving();
                // With nothing to download too.
                let full = stuck.filter(|s| moving && matches!(s, Stuck::Full(_)));
                let shown = Shown { moving, stuck: shown.stuck.or(full), ..shown };
                (reader, shown)
            });
            let now;
            (reader, now) = read.await;
            self.shown.send_if_modified(|was| {
                let new = **was != now;
                if new {
                    *was = Arc::new(now);
                }
                new
            });
            tokio::select! {
                () = self.stale.notified() => tokio::time::sleep(self.p.pace.of(GATHER)).await,
                () = kids_changed(&mut changes) => {}
                r = in_use.changed() => if r.is_err() { return },
            }
        }
    }

    // -- the files

    fn around(&self, guest: bool) -> passes::Here {
        passes::Here { queue: self.p.queue.clone(), guest }
    }

    /// After anything that may have deleted songs.
    fn swept(&self, pool: &str, report: Result<seidr_core::sync::SyncReport, seidr_core::sync::StoreError>) {
        match report {
            Ok(r) => {
                if !r.stuck.is_empty() {
                    log::warn!("{} songs can't be deleted yet: {:?}", r.stuck.len(), r.stuck.values().next());
                }
                let mut playing = lock(&self.playing);
                if r.deferred.is_empty() {
                    playing.remove(pool)
                } else {
                    playing.insert(pool.into())
                };
            }
            Err(e) => log::error!("nothing deleted: {e}"),
        }
        self.changed();
    }

    /// No pass takes anything, or uses up what's noted, while this is held.
    #[cfg(test)]
    pub(crate) async fn hold(&self) -> impl Sized {
        self.files.lock().await
    }

    /// Deletes what nobody wants of `pool`'s.
    async fn sweep(&self, pool: &str) {
        let mut files = self.files.lock().await;
        let report = sweep(&mut files, &Pool::new(self.p.db.clone(), pool), &self.around(false));
        self.swept(pool, report);
    }

    /// A song that had to stay while it played goes once it's over.
    async fn follow_the_song(self: Arc<Self>) {
        let Some(mut shown) = self.p.queue.upgrade().map(|q| q.watch()) else { return };
        let mut song = None;
        while shown.changed().await.is_ok() {
            let now = shown.borrow_and_update().queue.current().map(|e| e.song_id.clone());
            if std::mem::replace(&mut song, now.clone()) != now {
                let pools: Vec<_> = lock(&self.playing).iter().cloned().collect();
                for pool in pools {
                    self.sweep(&pool).await;
                }
            }
        }
    }

    /// What a quit, a crash or a disk that was away has left half-done: songs on their way to another folder, and files
    /// nobody has wanted since.
    async fn finish_what_was_begun(self: Arc<Self>) {
        self.move_music().await;
        for pool in sync_store::pools(&self.p.db).unwrap_or_default() {
            self.sweep(&pool).await;
        }
        self.fetch.notify_one();
    }

    /// Song by song, each with the files locked, so playing and syncing go on in between. Some: why
    /// it's stuck.
    async fn move_music(self: &Arc<Self>) -> Option<Stuck> {
        let songs = || sync_store::paths(&self.p.db).unwrap_or_default().into_iter().map(|(_, _, rel)| rel);
        let _files = loop {
            for rel in songs().filter(|_| self.folders.is_moving()) {
                let _files = self.files.lock().await;
                let folders = self.folders.clone();
                match self.p.work.blocking(move || folders.move_one(&rel)).await {
                    Ok(_) => {}
                    Err(e) if folders::is_full(&e) => {
                        log::warn!("no room to move the music");
                        let full = Some(Stuck::Full(run::RESERVE));
                        *lock(&self.stuck) = full;
                        self.changed();
                        return full;
                    }
                    // Next time. It plays from where it is.
                    Err(e) => {
                        log::warn!("the music can't be moved yet: {e}");
                        return None;
                    }
                }
            }
            let files = self.files.lock().await;
            // They may have gone back meanwhile, for songs that were passed already.
            if !songs().any(|rel| self.folders.is_left(&rel)) {
                break files;
            }
        };
        self.folders.moved();
        // Some may not have come along: the old folder's disk is gone, or Seiðr's own was copied from another computer.
        if self.folders.ready() {
            let missing: Vec<_> = sync_store::paths(&self.p.db).unwrap_or_default();
            let missing = missing.into_iter().filter(|(_, _, rel)| self.folders.find(rel).is_none());
            for (pool, song, _) in missing {
                if let Err(e) = Pool::new(self.p.db.clone(), &pool).fetch_again(&song) {
                    log::error!("{song} isn't here, and can't be fetched: {e}");
                }
            }
        }
        self.changed();
        None
    }

    /// Neither anybody's pass nor the server has to finish first: one that's going is cut short, and asked for again.
    async fn engines_now(&self) -> tokio::sync::MutexGuard<'_, HashMap<AccountId, passes::Pass>> {
        let mut engines = std::pin::pin!(self.engines.lock());
        loop {
            self.cut.send_modify(|n| *n = n.wrapping_add(1));
            tokio::select! {
                e = &mut engines => return e,
                () = tokio::time::sleep(Duration::from_millis(100)) => {}
            }
        }
    }

    fn halt(&self) {
        self.halt.send_modify(|n| *n = n.wrapping_add(1));
        self.fetch.notify_one();
    }

    /// Takes away everything of `owner`'s, who's signed out.
    async fn let_go(&self, id: &AccountId) {
        let (owner, db) = (id.id(), &self.p.db);
        let mut files = self.files.lock().await;
        // Their edits first: without the mark that they've gone, nothing would come back for them.
        let done = Edits::new(db.clone(), &owner)
            .clear()
            .and_then(|()| Versions::new(db.clone(), &owner).clear())
            .and_then(|()| sync_store::forget_owner(db, &owner));
        if let Err(e) = done {
            log::error!("a signed-out account's downloads can't be let go of: {e}");
            return;
        }
        let report = sweep(&mut files, &Pool::new(db.clone(), id.pool()), &self.around(false));
        self.swept(id.pool(), report);
    }
}

impl Theirs for Downloads {
    fn arrive(&self, _who: &Who) {
        self.p.bus.sync(SyncAsk::All);
        self.fetch.notify_one();
    }

    fn forget(&self, id: &AccountId) -> Boxed<'_, ()> {
        let id = id.clone();
        Box::pin(async move {
            self.engines_now().await.remove(&id);
            self.let_go(&id).await;
            self.halt();
            self.prune_covers(id.pool());
        })
    }

    fn unsent(&self, id: &AccountId) -> usize {
        Edits::new(self.p.db.clone(), &id.id()).count().unwrap_or(0)
    }

    fn downloads(&self, pool: &str, most: usize) -> Vec<(String, u64)> {
        sync_store::sample(&self.p.db, pool, most).unwrap_or_default()
    }
}

impl Songs for Downloads {
    fn file(&self, song: &str) -> Option<PathBuf> {
        let pool = self.pool_now()?;
        let rel = self.paths.read().unwrap_or_else(std::sync::PoisonError::into_inner).get(&pool)?.get(song)?.clone();
        self.folders.find(&rel)
    }

    fn allowed(&self, song: &str) -> bool {
        self.p.kids.may_play(song)
    }

    fn may_have(&self, song: &str) -> bool {
        self.p.kids.may_have(song)
    }
}

impl SavedCovers for Downloads {
    fn find(&self, pool: &str, id: &str) -> Option<PathBuf> {
        self.folders.cover(pool, id)
    }
}

/// Until what a kid may see has changed.
async fn kids_changed(changes: &mut Heard<Change>) {
    loop {
        match changes.next().await {
            Some(Change::Kids | Change::Music) => return,
            Some(_) => {}
            None => std::future::pending().await,
        }
    }
}
