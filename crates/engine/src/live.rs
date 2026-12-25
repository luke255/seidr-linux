//! Live news from Navidrome while Seiðr's being looked at, or while anything needs it. What an event means is in
//! `seidr_core::events`; nothing here decides more than that something should look again.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use seidr_core::events::{News, Reader, digest};
use seidr_core::server::{Error, Why};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::bus::{Bus, Change, LOVED, SyncAsk};
use crate::engine::Pace;
use crate::listing::Listing;
use crate::lock;
use crate::server::{Client, Clients};
use crate::session::{InUse, Who};
use crate::status::ServerStatus;
use crate::task::{Task, Worker};

const BACK_OFF: Duration = Duration::from_secs(5);
const BACK_OFF_MOST: Duration = Duration::from_secs(120);
/// A connection that lasted this long was a good one.
const GOOD: Duration = Duration::from_secs(60);
const LOOK_EVERY: Duration = Duration::from_secs(60);
/// Several devices' news often comes together.
const LOOK_SOON: Duration = Duration::from_millis(500);
/// Loves come in bursts: a whole album.
const STARS: Duration = Duration::from_millis(1500);

#[derive(Clone)]
pub struct Live(Arc<Inside>);

struct Inside {
    clients: Arc<Clients>,
    status: Arc<ServerStatus>,
    bus: Arc<Bus>,
    listing: Arc<Listing>,
    work: Worker,
    pace: Pace,
    looked_at: watch::Sender<bool>,
    keepers: watch::Sender<Arc<AtomicUsize>>,
    connected: watch::Sender<bool>,
    /// The last scan seen, and by whom.
    scan: Mutex<Option<(Who, Scan)>>,
    looking: Mutex<Option<Task<()>>>,
    stars: Mutex<Option<Task<()>>>,
}

type Scan = (Option<String>, Option<u64>);

/// Keeps the news coming with nobody looking, until it's dropped.
#[must_use = "dropping it lets go"]
pub struct Keeper(Arc<Inside>, Arc<AtomicUsize>);

impl Drop for Keeper {
    fn drop(&mut self) {
        self.1.fetch_sub(1, Ordering::SeqCst);
        self.0.keepers.send_modify(|_| {});
    }
}

/// Everything [`Live`] is made of.
pub(crate) struct Parts {
    pub clients: Arc<Clients>,
    pub status: Arc<ServerStatus>,
    pub bus: Arc<Bus>,
    pub listing: Arc<Listing>,
    pub work: Worker,
    pub pace: Pace,
}

impl Live {
    pub(crate) fn new(p: Parts) -> Live {
        Live(Arc::new(Inside {
            clients: p.clients,
            status: p.status,
            bus: p.bus,
            listing: p.listing,
            work: p.work,
            pace: p.pace,
            looked_at: watch::Sender::new(false),
            keepers: watch::Sender::default(),
            connected: watch::Sender::new(false),
            scan: Mutex::default(),
            looking: Mutex::default(),
            stars: Mutex::default(),
        }))
    }

    /// Whether the window can be seen: open, and neither minimised nor suspended.
    pub fn look(&self, looked_at: bool) {
        self.0.looked_at.send_if_modified(|l| std::mem::replace(l, looked_at) != looked_at);
    }

    pub(crate) fn seen(&self) -> watch::Receiver<bool> {
        self.0.looked_at.subscribe()
    }

    /// For a queue that's shared or could be, one another device may control, and music with the window closed.
    pub fn keep(&self) -> Keeper {
        let count = self.0.keepers.borrow().clone();
        count.fetch_add(1, Ordering::SeqCst);
        self.0.keepers.send_modify(|_| {});
        Keeper(self.0.clone(), count)
    }

    /// The stream's open, so news arrives at once.
    pub fn connected(&self) -> watch::Receiver<bool> {
        self.0.connected.subscribe()
    }

    /// Whoever's in use is changing: whatever kept it open was theirs, and so was what's still to be done.
    pub(crate) fn reset(&self) {
        self.0.keepers.send_replace(Arc::default());
        *lock(&self.0.stars) = None;
        *lock(&self.0.looking) = None;
    }

    /// Both halves, for as long as the engine lives.
    pub(crate) fn start(&self, in_use: &watch::Receiver<InUse>, wakes: &watch::Receiver<u32>) -> [Task<()>; 2] {
        let work = &self.0.work;
        let stream = self.0.clone().listen_when_wanted(in_use.clone(), wakes.clone());
        [work.spawn(stream), work.spawn(self.0.clone().poll_when_seen(in_use.clone(), wakes.clone()))]
    }
}

impl Inside {
    async fn listen_when_wanted(self: Arc<Self>, mut in_use: watch::Receiver<InUse>, mut wakes: watch::Receiver<u32>) {
        let (mut seen, mut kept) = (self.looked_at.subscribe(), self.keepers.subscribe());
        loop {
            in_use.borrow_and_update();
            wakes.borrow_and_update();
            let wanted = |seen: bool, kept: &AtomicUsize| seen || kept.load(Ordering::SeqCst) > 0;
            let on = wanted(*seen.borrow_and_update(), &kept.borrow_and_update());
            let client = self.clients.now().ok().filter(|_| on);
            let listen = async {
                match &client {
                    Some(client) => self.listen(client).await,
                    None => std::future::pending().await,
                }
            };
            // The same stream goes on from being looked at to being kept.
            let unwanted = async {
                loop {
                    tokio::select! { r = seen.changed() => r, r = kept.changed() => r }.ok();
                    if wanted(*seen.borrow_and_update(), &kept.borrow_and_update()) != on {
                        return;
                    }
                }
            };
            tokio::select! {
                () = listen => {}
                () = unwanted => {}
                gone = in_use.changed() => if gone.is_err() { return },
                // What was open is dead, if it's been long.
                _ = wakes.changed() => {}
            }
            self.set_connected(false);
        }
    }

    fn set_connected(&self, on: bool) {
        self.connected.send_if_modified(|c| std::mem::replace(c, on) != on);
    }

    /// Listens for as long as it's let.
    async fn listen(self: &Arc<Self>, client: &Arc<Client>) {
        let mut wait = BACK_OFF;
        let mut status = self.status.watch();
        loop {
            // No use knocking on a server that isn't there.
            let _ = status.wait_for(|s| s.online()).await;
            let began = Instant::now();
            let ended = self.stream(client).await;
            self.set_connected(false);
            match ended {
                Err(Error::NotNavidrome) => {
                    log::info!("no live events on this server");
                    return std::future::pending().await;
                }
                Err(e) => log::info!("live events stopped: {e}"),
                Ok(()) => log::info!("live events stopped"),
            }
            // It's the first to know when the server goes.
            self.status.doubt();
            if began.elapsed() > self.pace.of(GOOD) {
                wait = BACK_OFF;
            }
            tokio::time::sleep(self.pace.of(wait)).await;
            wait = (wait * 2).min(BACK_OFF_MOST);
        }
    }

    async fn stream(self: &Arc<Self>, client: &Arc<Client>) -> Result<(), Error> {
        // Keep-alives come every 15 s or so, so the client's minute of silence means it's dead.
        let mut stream = client.events().events().await?;
        self.set_connected(true);
        self.work.spawn(self.clone().missed_scan(client.clone())).detach();
        let (mut reader, mut scanning) = (Reader::default(), false);
        while let Some(piece) = stream.chunk().await? {
            let events = reader.feed(&piece).map_err(|_| Error::OutOfReach { why: Why::Garbled, sent: true })?;
            for event in events {
                digest(&event, &mut scanning, |id| self.listing.name(id)).into_iter().for_each(|n| self.act(n));
            }
        }
        Ok(())
    }

    fn act(self: &Arc<Self>, news: News) {
        log::debug!("live: {news:?}");
        match news {
            News::Sync => self.bus.sync(SyncAsk::All),
            News::Music => self.bus.changed(Change::Music),
            News::Listing => self.work.spawn(self.clone().list()).detach(),
            News::Ours => self.ours(),
            News::Playlists(ids) => {
                self.bus.hooks().iter().for_each(|h| h.playlists(&ids));
                ids.iter().for_each(|id| self.bus.edited(id));
            }
            News::Stars => *lock(&self.stars) = Some(self.work.spawn(self.clone().stars_settled())),
            News::NowPlaying => self.bus.hooks().iter().for_each(|h| _ = h.listening()),
        }
    }

    async fn list(self: Arc<Self>) {
        if let Err(e) = self.listing.refresh().await {
            log::info!("listing not fetched: {e}");
        }
    }

    /// One of our own lists has something to say. Any of these fetches the listing, which is all the next would want.
    fn ours(self: &Arc<Self>) {
        let hooks = self.bus.hooks();
        // Each of the first two always hears of it.
        let listening = hooks.iter().fold(false, |any, h| h.listening() | any);
        let sharing = hooks.iter().fold(false, |any, h| h.sharing() | any);
        if listening || sharing || hooks.iter().fold(false, |any, h| h.own_queue() | any) || !*self.looked_at.borrow() {
            return;
        }
        let mut looking = lock(&self.looking);
        if looking.as_ref().is_none_or(Task::is_finished) {
            let this = self.clone();
            *looking = Some(self.work.spawn(async move {
                tokio::time::sleep(this.pace.of(LOOK_SOON)).await;
                // By itself from here, so news that comes while it's fetching gets another look.
                this.work.spawn(this.clone().list()).detach();
            }));
        }
    }

    async fn stars_settled(self: Arc<Self>) {
        tokio::time::sleep(self.pace.of(STARS)).await;
        let mut loved = false;
        for hook in self.bus.hooks() {
            loved |= hook.stars().await;
        }
        // Plays send the same events, so only a love given or taken syncs.
        if loved {
            self.bus.sync_source(LOVED);
        }
        self.bus.changed(Change::Annotations);
    }

    /// The stream doesn't repeat what was missed, so a scan since the last time it was open is found by asking.
    async fn missed_scan(self: Arc<Self>, client: Arc<Client>) {
        let Ok(now) = client.strict.scan_status().await else { return };
        let (who, now) = (client.who().clone(), (now.last_scan.clone(), now.count));
        let before = lock(&self.scan).replace((who.clone(), now.clone()));
        let still = self.clients.now().is_ok_and(|c| *c.who() == who);
        if still && before.is_some_and(|(w, scan)| w == who && scan != now) {
            log::info!("missed a scan");
            self.bus.changed(Change::Music);
        }
    }

    /// On coming back, and every minute: Navidrome says nothing when a playlist is made or deleted.
    async fn poll_when_seen(self: Arc<Self>, mut in_use: watch::Receiver<InUse>, mut wakes: watch::Receiver<u32>) {
        let mut seen = self.looked_at.subscribe();
        loop {
            let on = *seen.borrow_and_update() && in_use.borrow_and_update().now().is_some();
            wakes.borrow_and_update();
            let poll = async {
                if !on {
                    return std::future::pending().await;
                }
                loop {
                    if self.status.online() {
                        self.clone().list().await;
                    }
                    for hook in self.bus.hooks() {
                        hook.every_minute().await;
                    }
                    tokio::time::sleep(self.pace.of(LOOK_EVERY)).await;
                }
            };
            tokio::select! {
                () = poll => {}
                _ = seen.changed() => {}
                gone = in_use.changed() => if gone.is_err() { return },
                _ = wakes.changed() => {}
            }
        }
    }
}
