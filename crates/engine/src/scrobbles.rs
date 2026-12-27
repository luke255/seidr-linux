//! Plays: counting them, telling the server, and never losing one.
//!
//! An account's play is written down before the server's told, and crossed out once the server has it. So whatever goes
//! wrong in between, quitting included, it's still there for the next sync. They're sent oldest first, each as the
//! account it was for, whoever's in use by then. One request at a time: two at once could count a play twice.

use std::sync::{Arc, Weak};
use std::time::Duration;

use rusqlite::params;
use seidr_core::plays::counts_after;
use seidr_core::server::{AccountId, Error};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, watch};

use crate::accounts::{Accounts, Theirs};
use crate::bus::Bus;
use crate::clock::now_ms;
use crate::db::{Db, Prefs, Store, own_by_id};
use crate::library::facts_moved;
use crate::queue::Queue;
use crate::server::{Client, Clients};
use crate::session::{Kind, Who};
use crate::sound::{News, Player, Sound};
use crate::{Boxed, Pace, Task, Worker};

/// `false` is private listening. One person's, and synced: [`crate::listening`] has the switch.
pub const SHARES: &str = "share_listening";
/// Plays that still wait are tried this often, besides at every sync.
const AGAIN: Duration = Duration::from_secs(15 * 60);

/// A song has just counted as played on this computer. Whoever shares its queue logs it too, each for themselves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Counted {
    pub key: String,
    pub song: String,
    /// When it began, in ms.
    pub at: i64,
}

type Heard = (broadcast::Receiver<News>, watch::Receiver<crate::sound::Now>);

struct Waiting {
    row: i64,
    song: String,
    at: i64,
}

pub struct Scrobbles {
    db: Db,
    prefs: Prefs,
    clients: Arc<Clients>,
    /// Set once: it's what knows everybody's passwords, and it has this among its [`Theirs`].
    accounts: std::sync::OnceLock<Weak<Accounts>>,
    counted: broadcast::Sender<Counted>,
    /// Somebody's just signed in.
    arrived: watch::Sender<u32>,
    sending: tokio::sync::Mutex<()>,
    /// Whether whoever another device plays for here lets others see it.
    visitor_shares: watch::Sender<bool>,
    work: Worker,
    pace: Pace,
}

/// The song that's playing.
struct Now {
    key: String,
    song: String,
    /// When it was first heard: for a queue left paused, not when Seiðr opened.
    began: i64,
    client: Arc<Client>,
    /// Seconds heard, when last looked at.
    heard: f64,
    done: bool,
}

impl Scrobbles {
    pub(crate) fn new(db: Db, prefs: Prefs, clients: Arc<Clients>, work: Worker, pace: Pace) -> Arc<Scrobbles> {
        Arc::new(Scrobbles {
            db,
            prefs,
            clients,
            accounts: std::sync::OnceLock::new(),
            counted: broadcast::Sender::new(64),
            arrived: watch::Sender::new(0),
            sending: tokio::sync::Mutex::default(),
            visitor_shares: watch::Sender::new(false),
            work,
            pace,
        })
    }

    pub fn counted(&self) -> broadcast::Receiver<Counted> {
        self.counted.subscribe()
    }

    /// Whether `who` lets others see what they play. A kid always does, and the guest never.
    pub fn shares(&self, who: &Who) -> bool {
        let Some(id) = who.id() else {
            return who.kind == Kind::Visitor && *self.visitor_shares.borrow();
        };
        // The guest first: it goes by a grown-up's lists as a kid does, so it looks like one.
        if who.login.is_limited() {
            return !who.login.guest;
        }
        self.prefs.get(Store::Portable, &own_by_id(SHARES, id)).as_deref() != Some("false")
    }

    /// What the device that sent the music said: private or not.
    pub(crate) fn let_visitor_share(&self, on: bool) {
        self.visitor_shares.send_if_modified(|s| std::mem::replace(s, on) != on);
    }

    pub(crate) fn visitor_shares(&self) -> watch::Receiver<bool> {
        self.visitor_shares.subscribe()
    }

    // -- counting

    pub(crate) fn start(
        self: &Arc<Self>,
        accounts: &Arc<Accounts>,
        sound: &Arc<Sound>,
        queue: &Arc<Queue>,
        bus: &Bus,
    ) -> [Task<()>; 2] {
        let _ = self.accounts.set(Arc::downgrade(accounts));
        let count = self.count_for(sound, queue);
        let catch_up = self.catch_up_always(bus);
        // Now there's somebody to hear who's here.
        accounts.join(self.clone());
        [count, catch_up]
    }

    /// Counts what `player` plays of the queue: this computer's own, and a Cast device, which can't. Another Seiðr counts
    /// its own.
    pub(crate) fn count_for<P: Player + 'static>(self: &Arc<Self>, player: &Arc<P>, queue: &Arc<Queue>) -> Task<()> {
        // From now on: what's said before the task has begun counts too.
        let heard = (player.news(), player.now());
        self.work.spawn(self.clone().count(Arc::downgrade(player), heard, Arc::downgrade(queue)))
    }

    async fn count<P: Player>(self: Arc<Self>, sound: Weak<P>, heard: Heard, queue: Weak<Queue>) {
        let (mut news, mut state) = heard;
        let mut now: Option<Now> = None;
        loop {
            // How long until it counts, if it goes on playing.
            let wait = {
                let Some(sound) = sound.upgrade() else { return };
                let is = state.borrow_and_update().clone();
                let spot = sound.spot();
                match (&mut now, spot) {
                    (Some(n), Some(spot)) if !n.done && n.key == spot.key => {
                        n.heard = n.heard.max(spot.played);
                        let left = counts_after(is.length).map(|after| after - spot.played);
                        if left.is_some_and(|l| l <= 0.0) {
                            n.done = true;
                            self.it_counts(n);
                        }
                        left.filter(|l| *l > 0.0 && is.playing)
                    }
                    _ => None,
                }
            };
            tokio::select! {
                n = news.recv() => match n {
                    Ok(News::Started { key, song }) => {
                        let (Some(sound), Some(queue)) = (sound.upgrade(), queue.upgrade()) else { return };
                        let played = sound.spot().filter(|s| s.key == key).map_or(0.0, |s| s.played);
                        // A seek in a stream that's made as it goes starts another one. It's the same play.
                        if now.as_ref().is_some_and(|n| n.key == key && played > 1.0 && played >= n.heard) {
                            continue;
                        }
                        now = queue.client().map(|client| {
                            self.report(&client, &song);
                            Now { key, song, began: now_ms(), client, heard: 0.0, done: false }
                        });
                    }
                    Err(RecvError::Closed) => return,
                    _ => {}
                },
                r = state.changed() => if r.is_err() { return },
                () = tokio::time::sleep(Duration::from_secs_f64(wait.unwrap_or(0.0) + 0.01)), if wait.is_some() => {}
            }
        }
    }

    /// Tells the server what's playing now. It doesn't matter if that fails.
    fn report(&self, client: &Arc<Client>, song: &str) {
        if !self.shares(client.who()) {
            return;
        }
        let (client, song) = (client.clone(), song.to_owned());
        self.work.spawn(async move { client.strict.scrobble(&song, now_ms(), false).await }).detach();
    }

    fn it_counts(self: &Arc<Self>, n: &Now) {
        let _ = self.counted.send(Counted { key: n.key.clone(), song: n.song.clone(), at: n.began });
        self.log(&n.client, &n.song, n.began);
    }

    /// `client`'s owner has played `song`, which began at `at` (ms). For an account it's kept until the server has it;
    /// a guest's login is only here while they are, so theirs isn't.
    pub fn log(self: &Arc<Self>, client: &Arc<Client>, song: &str, at: i64) {
        let row = client.who().id().and_then(|id| self.keep(id, song, at));
        let (me, client, song) = (self.clone(), client.clone(), song.to_owned());
        let send = async move {
            let _one = me.sending.lock().await;
            // A sync may have sent it already.
            if row.is_some_and(|row| !me.is_kept(row)) {
                return;
            }
            // Their password may have changed since the queue was started.
            let client = client.who().id().and_then(|id| me.client_of(id)).unwrap_or(client);
            match me.send(&client, &song, at).await {
                Ok(()) => row.into_iter().for_each(|row| me.cross_out(row)),
                // Even if the server refused it: it's asked once more, at the next sync.
                Err(e) => log::info!("a play not sent{}: {e}", if row.is_some() { ", so it waits" } else { "" }),
            }
        };
        self.work.spawn(send).detach();
    }

    /// Rules can go by plays, so what's played may be in a smart playlist again.
    async fn send(&self, client: &Client, song: &str, at: i64) -> Result<(), Error> {
        let moved = || facts_moved(&self.db, &self.prefs, client.who(), Some(&[song.to_owned()]));
        moved();
        let sent = client.strict.scrobble(song, at, true).await;
        moved();
        sent
    }

    // -- the ones that wait

    fn keep(&self, id: &AccountId, song: &str, at: i64) -> Option<i64> {
        let sql = "INSERT INTO pending_scrobble (owner, song_id, time) VALUES (?, ?, ?)";
        let kept = self.db.with(|c| {
            c.execute(sql, params![id.id(), song, at])?;
            Ok(c.last_insert_rowid())
        });
        kept.inspect_err(|e| log::error!("a play can't be written down: {e}")).ok()
    }

    /// If that can't be read it's taken to be there: twice is better than not at all.
    fn is_kept(&self, row: i64) -> bool {
        let sql = "SELECT EXISTS (SELECT 1 FROM pending_scrobble WHERE id = ?)";
        self.db.with(|c| c.query_row(sql, [row], |r| r.get(0))).unwrap_or(true)
    }

    fn cross_out(&self, row: i64) {
        if let Err(e) = self.db.with(|c| c.execute("DELETE FROM pending_scrobble WHERE id = ?", [row])) {
            log::error!("a play that was sent can't be crossed out: {e}");
        }
    }

    fn waiting(&self, id: &AccountId) -> Vec<Waiting> {
        let read = self.db.with(|c| {
            let mut all =
                c.prepare_cached("SELECT id, song_id, time FROM pending_scrobble WHERE owner = ? ORDER BY time, id")?;
            all.query_map([id.id()], |r| Ok(Waiting { row: r.get(0)?, song: r.get(1)?, at: r.get(2)? }))?.collect()
        });
        read.unwrap_or_else(|e| {
            log::error!("the plays that wait can't be read: {e}");
            vec![]
        })
    }

    /// None while they're signed out, or their password can't be read.
    fn client_of(&self, id: &AccountId) -> Option<Arc<Client>> {
        let who = self.accounts.get()?.upgrade()?.who(id)?;
        Some(self.clients.of(&who))
    }

    /// Sends what waits for `client`'s owner, as them. For a sync, too. One the server itself turns down goes: it was
    /// asked when it was played. Anything about the login waits until that's put right.
    pub async fn catch_up(&self, client: &Client) {
        let Some(id) = client.who().id() else { return };
        let _one = self.sending.lock().await;
        for w in self.waiting(id) {
            match self.send(client, &w.song, w.at).await {
                Ok(()) => self.cross_out(w.row),
                Err(e) if e.refused_for_good() => {
                    log::warn!("the server won't have a play: {e}");
                    self.cross_out(w.row);
                }
                // Something's wrong with this one, or with the server: the others may still do.
                Err(e @ (Error::Http(_) | Error::Incomplete(_))) => log::info!("a play still waits: {e}"),
                Err(e) => {
                    log::info!("plays still wait: {e}");
                    return;
                }
            }
        }
    }

    /// At every sync, which is also whenever the server's back within reach, as somebody signs in, and now and then.
    fn catch_up_always(self: &Arc<Self>, bus: &Bus) -> Task<()> {
        let (me, mut syncs, mut arrived) = (self.clone(), bus.syncs(), self.arrived.subscribe());
        self.work.spawn(async move {
            loop {
                tokio::select! {
                    s = syncs.next() => if s.is_none() { return },
                    r = arrived.changed() => if r.is_err() { return },
                    () = tokio::time::sleep(me.pace.of(AGAIN)) => {}
                }
                let Some(accounts) = me.accounts.get().and_then(Weak::upgrade) else { return };
                let all = accounts.watch().borrow().accounts.clone();
                for a in all.iter().filter(|a| !me.waiting(&a.id).is_empty()) {
                    if let Some(client) = me.client_of(&a.id) {
                        me.catch_up(&client).await;
                    }
                }
            }
        })
    }
}

impl Theirs for Scrobbles {
    fn arrive(&self, _who: &Who) {
        self.arrived.send_modify(|n| *n = n.wrapping_add(1));
    }

    fn forget(&self, id: &AccountId) -> Boxed<'_, ()> {
        let id = id.id();
        Box::pin(async move {
            if let Err(e) = self.db.with(|c| c.execute("DELETE FROM pending_scrobble WHERE owner = ?", [id])) {
                log::error!("their plays can't be forgotten: {e}");
            }
        })
    }

    fn unsent(&self, id: &AccountId) -> usize {
        self.waiting(id).len()
    }
}
