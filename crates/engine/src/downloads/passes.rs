//! What starts a pass, and what one's made of. Android's `SyncCoordinator`.

use std::collections::{BTreeSet, HashSet};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Duration;

use seidr_core::server::{AccountId, Error, model::Song};
use seidr_core::stock::Stock;
use seidr_core::sync::{Around, SyncEngine, SyncReport, SyncStore};

use super::{Downloads, Syncing};
use crate::bus::Bus;
use crate::bus::{Heard, SyncAsk};
use crate::clock::{self, boottime, now_ms};
use crate::kids::Kids;
use crate::queue::Queue;
use crate::server::{Client, Fresh};
use crate::session::Who;
use crate::stock_source;
use crate::sync_server::{AccountServer, Lists};
use crate::sync_store::{self, Account};

/// Everybody signed in here is synced this often, the window closed or not.
const EVERY: Duration = Duration::from_secs(45 * 60);
/// After a pass that couldn't check something.
const AGAIN: Duration = Duration::from_secs(60);

type Login = Box<dyn Fn() -> Option<Who> + Send + Sync>;
pub(super) type Pass = SyncEngine<AccountServer<Login, Built>, Account, Here>;

/// What's playing, and the time.
pub(super) struct Here {
    pub queue: Weak<Queue>,
    pub guest: bool,
}

impl Around for Here {
    fn playing(&self) -> HashSet<String> {
        self.queue.upgrade().and_then(|q| q.current_song()).into_iter().collect()
    }

    fn now(&self) -> i64 {
        now_ms()
    }

    fn nobody_to_ask(&self) -> bool {
        self.guest
    }
}

/// The lists that aren't Subsonic's. **An error keeps every download as it is.**
pub(super) struct Built(pub Arc<Kids>, pub Arc<Bus>);

impl Lists for Built {
    async fn before_judging(&self, client: &Arc<Client>) {
        for hook in self.1.hooks() {
            hook.before_judging(client).await;
        }
    }

    async fn stock(
        &self,
        client: &Client,
        key: &str,
        allowed: Option<&HashSet<String>>,
    ) -> Result<Fresh<Vec<Song>>, Error> {
        stock_source::fresh(client, Stock::of(key).ok_or(Error::NotNavidrome)?, allowed).await
    }

    async fn approved(&self, client: &Client) -> Result<Option<Fresh<HashSet<String>>>, Error> {
        if !client.who().login.is_limited() {
            return Ok(None);
        }
        let rules = self.0.refresh_of(client).await?;
        Ok(Some(rules.map(|r| r.lists().approved.iter().map(|s| s.id.clone()).collect())))
    }
}

impl Downloads {
    /// Gathers what's asked for, whoever by.
    pub(super) async fn listen(self: Arc<Self>, mut syncs: Heard<SyncAsk>) {
        while let Some(ask) = syncs.next().await {
            if let SyncAsk::These(sources) = &ask
                && !sources.is_empty()
                && !self.any_on(sources)
            {
                continue;
            }
            {
                let mut asked = crate::lock(&self.asked);
                let asked = asked.get_or_insert_default();
                if let SyncAsk::These(sources) = ask {
                    asked.extend(sources);
                }
            }
            self.ask.notify_one();
        }
    }

    fn any_on(&self, sources: &BTreeSet<String>) -> bool {
        let who = self.p.in_use.borrow().account.clone();
        let Some(id) = who.as_ref().and_then(Who::id) else { return false };
        let on = Account::new(self.p.db.clone(), &id.id(), id.pool()).sources();
        on.is_ok_and(|on| on.iter().any(|s| sources.contains(&s.id)))
    }

    pub(super) async fn keep_passing(self: Arc<Self>) {
        loop {
            self.ask.notified().await;
            let Some(force) = crate::lock(&self.asked).take() else { continue };
            let force = force.into_iter().collect();
            let me = self.clone();
            self.guarded(async move { me.pass_now(&force).await }).await;
        }
    }

    pub(super) async fn every_so_often(self: Arc<Self>) {
        loop {
            // By a clock that goes on while the computer sleeps.
            clock::until(boottime() + self.p.pace.of(EVERY)).await;
            self.clone().pass_everybody().await;
        }
    }

    /// A pass that goes wrong in a way nobody thought of ends there, and nothing with it.
    async fn guarded(&self, pass: impl Future<Output = ()> + Send + 'static) {
        if let Err(e) = tokio::spawn(pass).await {
            log::error!("a sync stopped short: {e}");
        }
        self.syncing.send_if_modified(|s| std::mem::take(&mut s.running));
    }

    pub(super) async fn pass_everybody(self: Arc<Self>) {
        if !self.p.status.now().network {
            return;
        }
        let me = self.clone();
        self.guarded(async move {
            me.pass_now(&HashSet::new()).await;
            me.pass_the_others().await;
        })
        .await;
    }

    /// Only for an account that's positively signed out. One whose password can't be read is still here.
    async fn let_go_of_the_gone(&self) {
        let gone = sync_store::signed_out(&self.p.db).unwrap_or_default();
        for owner in gone {
            // An account's id begins with its server.
            let Some((pool, name)) = owner.split_once('|') else { continue };
            log::info!("finishing with an account that has signed out");
            self.let_go(&AccountId::new(pool, name)).await;
        }
    }

    /// The account in use's.
    async fn pass_now(self: &Arc<Self>, force: &HashSet<String>) {
        let mut engines = self.engines.lock().await;
        self.let_go_of_the_gone().await;
        let Some(who) = self.p.in_use.borrow().account.clone() else { return };
        self.syncing.send_modify(|s| s.running = true);
        let done = self.pass(&mut engines, &who, force, true).await;
        let failed = match &done {
            Done::Cut => {
                self.p.bus.sync(SyncAsk::These(force.iter().cloned().collect()));
                self.syncing.send_modify(|s| s.running = false);
                return;
            }
            Done::Broken => {
                self.syncing.send_modify(|s| s.running = false);
                return;
            }
            Done::Unreached(n) => *n,
            Done::Report(r) => r.failed.len(),
        };
        drop(engines);
        self.syncing.send_replace(Syncing { running: false, last: Some(now_ms()), failed });
        if let Done::Report(_) = done {
            self.fetch.notify_one();
            let (me, client) = (self.clone(), self.p.clients.of(&who));
            let after = async move {
                for hook in me.p.bus.hooks() {
                    hook.after_sync(&client, true).await;
                }
                me.p.library.warm().await;
                if let Some(a) = me.p.accounts.upgrade() {
                    a.refresh(&who).await;
                }
            };
            self.p.work.spawn(after).detach();
        }
        if failed > 0 {
            self.try_again();
        }
    }

    /// Everybody else's, each as themselves: what's waited is sent, and their downloads follow their playlists.
    async fn pass_the_others(self: &Arc<Self>) {
        let mut engines = self.engines.lock().await;
        let Some(accounts) = self.p.accounts.upgrade() else { return };
        let all = accounts.watch().borrow().accounts.clone();
        for a in all.iter() {
            let is_now = || self.p.in_use.borrow().account.as_ref().and_then(Who::id) == Some(&a.id);
            if is_now() {
                continue;
            }
            let Some(who) = accounts.who_quietly(&a.id).await else { continue };
            if let Done::Report(_) = self.pass(&mut engines, &who, &HashSet::new(), false).await {
                let client = self.p.clients.of(&who);
                for hook in self.p.bus.hooks() {
                    hook.after_sync(&client, false).await;
                }
                accounts.refresh(&who).await;
            }
        }
        self.fetch.notify_one();
    }

    /// One account's. Everything's asked as them, whoever's in use by then.
    async fn pass(
        &self,
        engines: &mut std::collections::HashMap<AccountId, Pass>,
        who: &Who,
        force: &HashSet<String>,
        now: bool,
    ) -> Done {
        let Some(id) = who.id() else { return Done::Broken };
        let client = self.p.clients.of(who);
        let store = Account::new(self.p.db.clone(), &id.id(), id.pool());
        let sources = store.sources().unwrap_or_default().iter().filter(|s| s.enabled).count();
        let mut cut = self.cut.subscribe();
        // One question, rather than a time limit for each playlist.
        let there = tokio::select! {
            r = client.strict.ping() => r,
            _ = cut.changed() => return Done::Cut,
        };
        if let Err(e) = there {
            log::info!("nobody to sync with: {e}");
            return Done::Unreached(sources);
        }
        let work = async {
            for hook in self.p.bus.hooks() {
                hook.before_sync(&client).await;
            }
            self.p.scrobbles.catch_up(&client).await;
            self.p.offsets.sync_for(who).await;
            if sources == 0 && !now {
                return Ok(None);
            }
            let engine = engines.entry(id.clone()).or_insert_with(|| self.engine(who, id, store));
            let mut files = self.files.lock().await;
            engine.sync(&mut files, force).await.map(Some)
        };
        let mut status = self.p.status.watch();
        let lost = async {
            // It'd only be a time limit for each of the rest.
            while !now || status.borrow_and_update().online() {
                if status.changed().await.is_err() {
                    return std::future::pending().await;
                }
            }
        };
        // Dropping it anywhere is safe: what it fetched is fetched again.
        let report = tokio::select! {
            r = work => r,
            _ = cut.changed() => return Done::Cut,
            () = lost => return Done::Unreached(sources),
        };
        let report = match report {
            Ok(None) => return Done::Report(SyncReport::default()),
            Ok(Some(r)) => Ok(r),
            Err(e) => Err(e),
        };
        if let Ok(r) = &report {
            log::info!(
                "synced{}: {} whole, {} unchanged, {} gone, {} failed; {} to download, {} again, {} deleted, {} playing, {} held",
                if now { "" } else { " another account" },
                r.ok.len(),
                r.unchanged.len(),
                r.gone.len(),
                r.failed.len(),
                r.queued,
                r.redownload,
                r.deleted.len(),
                r.deferred.len(),
                r.held
            );
            for (source, why) in &r.failed {
                log::warn!("{source} not checked: {why}");
            }
        }
        self.swept(id.pool(), report.clone());
        report.map_or(Done::Broken, Done::Report)
    }

    fn engine(&self, who: &Who, id: &AccountId, store: Account) -> Pass {
        let (accounts, me) = (self.p.accounts.clone(), id.clone());
        let login: Login = Box::new(move || accounts.upgrade()?.who(&me));
        let server = AccountServer::new(self.p.clients.clone(), login, Built(self.p.kids.clone(), self.p.bus.clone()));
        SyncEngine::new(server, store, self.around(who.login.guest))
    }

    /// Once more, for everybody, in a minute at least and once there's a network. One at a time.
    fn try_again(self: &Arc<Self>) {
        if self.retrying.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.clone();
        let again = async move {
            clock::until(boottime() + me.p.pace.of(AGAIN)).await;
            let mut status = me.p.status.watch();
            let there = status.wait_for(|s| s.network).await.is_ok();
            me.retrying.store(false, Ordering::SeqCst);
            if there && me.p.in_use.borrow().account.is_some() {
                me.pass_everybody().await;
            }
        };
        self.p.work.spawn(again).detach();
    }
}

enum Done {
    Report(SyncReport),
    /// So many sources couldn't be checked: there was nobody to ask.
    Unreached(usize),
    /// Somebody's signing out: it's asked for again.
    Cut,
    /// The database won't have it.
    Broken,
}
