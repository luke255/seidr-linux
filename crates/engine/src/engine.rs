use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rustls::ClientConfig;
use seidr_core::load::Page;
use seidr_core::server::{Error, Login};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use crate::bus::{Bus, Edited, SyncAsk};
use crate::covers::Covers;
use crate::db::{Db, DbError, Prefs};
use crate::http::{Http, Limits, system_tls};
use crate::library::{self, Library, Plays};
use crate::listing::Listing;
use crate::live::{Live, Parts};
use crate::reach::Reach;
use crate::server::{Client, Clients, private_dir};
use crate::session::{InUse, Kind, Who};
use crate::sound::evenly::Evenly;
use crate::sound::quality::Quality;
use crate::sound::{Output, Sound};
use crate::status::ServerStatus;
use crate::task::{Task, Worker};

/// Changes come in bursts: an event, then the listing.
const EDITS: Duration = Duration::from_secs(1);

/// Where files go: the XDG folders, with the app's id.
pub struct Dirs {
    /// What must last.
    pub data: PathBuf,
    pub cache: PathBuf,
}

/// How long the engine's own waits are: as written, or that much shorter, for tests.
#[derive(Clone, Copy, Debug)]
pub struct Pace(pub u32);

impl Pace {
    pub(crate) fn of(self, wait: Duration) -> Duration {
        wait / self.0.max(1)
    }
}

pub struct Setup {
    pub dirs: Dirs,
    /// `Seidr/<version>`.
    pub agent: String,
    /// What the user's server is trusted by, and shown.
    pub tls: ClientConfig,
    pub limits: Limits,
    pub pace: Pace,
    /// What the system calls the app, for its sound settings.
    pub app_id: String,
    /// What music's played into instead of the system, in tests.
    pub output: Option<Box<dyn Output>>,
}

impl Setup {
    pub fn new(dirs: Dirs, version: &str) -> Setup {
        let agent = format!("Seidr/{version}");
        Setup {
            dirs,
            agent,
            tls: system_tls(),
            limits: Limits::default(),
            pace: Pace(1),
            app_id: "eu.bradshaw.Seidr".into(),
            output: None,
        }
    }
}

#[derive(Debug)]
pub enum StartError {
    Files(std::io::Error),
    Db(DbError),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StartError::Files(e) => write!(f, "can't use its folder: {e}"),
            StartError::Db(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for StartError {}

impl From<std::io::Error> for StartError {
    fn from(e: std::io::Error) -> StartError {
        StartError::Files(e)
    }
}

/// Everything that isn't the window. One per process; dropping it stops it all.
pub struct Engine {
    pub bus: Arc<Bus>,
    /// Not for a kid's login: see [`Engine::client`].
    pub(crate) clients: Arc<Clients>,
    pub covers: Arc<Covers>,
    pub db: Db,
    /// Even out volume.
    pub evenly: Arc<Evenly>,
    pub http: Arc<Http>,
    pub library: Arc<Library>,
    /// Everything, unfiltered. Pages have `library`.
    pub(crate) listing: Arc<Listing>,
    pub live: Live,
    pub plays: Plays,
    pub prefs: Prefs,
    /// Plays music on this computer.
    pub sound: Arc<Sound>,
    pub status: Arc<ServerStatus>,
    in_use: watch::Sender<InUse>,
    networks: watch::Sender<u32>,
    wakes: watch::Sender<u32>,
    pace: Pace,
    work: Worker,
    /// Going as long as the engine does.
    _going: Vec<Task<()>>,
    runtime: Option<tokio::runtime::Runtime>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        if let Some(r) = self.runtime.take() {
            r.shutdown_background();
        }
    }
}

impl Engine {
    pub fn start(setup: Setup) -> Result<Engine, StartError> {
        let Setup { dirs, agent, tls, limits, pace, app_id, output } = setup;
        private_dir(&dirs.data)?;
        private_dir(&dirs.cache)?;
        // Left by a visitor when Seiðr was killed.
        let visitors = dirs.cache.join("visitors");
        if let Err(e) = std::fs::remove_dir_all(&visitors)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(e.into());
        }
        let db = Db::open(&dirs.data.join("seidr.db")).map_err(StartError::Db)?;
        let prefs = Prefs::new(db.clone());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("seidr-engine")
            .enable_all()
            .build()?;
        let work = Worker::new(runtime.handle().clone());
        let in_use = watch::Sender::new(InUse::default());
        let (networks, wakes) = (watch::Sender::new(0), watch::Sender::new(0));
        let http = Arc::new(Http::new(agent, limits, tls));
        let status = Arc::new(ServerStatus::default());
        let bus = Arc::new(Bus::default());
        let responses = (dirs.data.join("responses"), visitors);
        let clients =
            Arc::new(Clients::new(http.clone(), status.clone(), in_use.subscribe(), responses, prefs.cover_salt()));
        let listing = Arc::new(Listing::new(clients.clone(), in_use.subscribe(), bus.clone(), work.clone()));
        let live = Live::new(Parts {
            clients: clients.clone(),
            status: status.clone(),
            bus: bus.clone(),
            listing: listing.clone(),
            work: work.clone(),
            pace,
        });
        let covers = Arc::new(Covers::new(dirs.cache.join("covers")));
        // First to hear of anything, so what it had is forgotten before a page asks again.
        let library = Library::new(library::Parts {
            clients: clients.clone(),
            in_use: in_use.subscribe(),
            listing: listing.clone(),
            covers: covers.clone(),
            status: status.clone(),
            bus: bus.clone(),
            prefs: prefs.clone(),
            work: work.clone(),
            pace,
        });
        let reach = Reach {
            clients: clients.clone(),
            status: status.clone(),
            http: http.clone(),
            bus: bus.clone(),
            pace,
            in_use: in_use.subscribe(),
            wakes: wakes.subscribe(),
            networks: networks.subscribe(),
        };
        let speed = Arc::default();
        let quality = Quality::new(prefs.clone(), status.clone(), work.clone(), Arc::clone(&speed));
        let sound = Sound::start(crate::sound::Start {
            worker: work.clone(),
            status: status.clone(),
            quality,
            prefs: prefs.clone(),
            speed,
            streams: dirs.cache.join("streams"),
            pace,
            app_id,
            output,
        });
        let evenly = Evenly::new(prefs.clone(), clients.clone(), in_use.subscribe(), &sound);
        let mut going = vec![
            evenly.start(&work, &bus, pace),
            work.spawn(reach.run()),
            work.spawn(crate::clock::watch_wakes(wakes.clone())),
            work.spawn(sync_edits(bus.clone(), pace)),
            work.spawn(library.clone().run()),
        ];
        going.extend(live.start(&in_use.subscribe(), &wakes.subscribe()));
        Ok(Engine {
            bus,
            clients,
            covers,
            plays: Plays::new(db.clone(), in_use.subscribe()),
            db,
            evenly,
            http,
            library,
            listing,
            live,
            prefs,
            sound,
            status,
            in_use,
            networks,
            wakes,
            pace,
            work,
            _going: going,
            runtime: Some(runtime),
        })
    }

    /// Does `work` on the engine's threads. Dropping the [`Task`] cancels it.
    pub fn spawn<T: Send + 'static>(&self, work: impl Future<Output = T> + Send + 'static) -> Task<T> {
        self.work.spawn(work)
    }

    /// For parts that start work of their own.
    pub fn worker(&self) -> &Worker {
        &self.work
    }

    /// The client of whoever's in use. Take one and keep it for something made of several requests. A kid's or the
    /// guest's is refused ([`Error::Limited`]): theirs is the library, which goes by their rules.
    pub fn client(&self) -> Result<Arc<Client>, Error> {
        self.clients.now().and_then(unlimited)
    }

    /// `who`'s, whoever's in use: a login being tried, or work that must finish as the login it began with. Refused in
    /// the same way.
    pub fn client_of(&self, who: &Who) -> Result<Arc<Client>, Error> {
        unlimited(self.clients.of(who))
    }

    pub fn in_use(&self) -> watch::Receiver<InUse> {
        self.in_use.subscribe()
    }

    /// `who` is in use from now on, or nobody. For Accounts, which puts the last one's things away first.
    ///
    /// For now a kid's or the guest's login is refused ([`Error::Limited`]), and nothing changes: job B6, which has their
    /// rules, lifts that once playback, sync and sharing are known to keep to them.
    pub fn sign_in_as(&self, who: Option<Who>) -> Result<(), Error> {
        if who.as_ref().is_some_and(|w| w.login.is_limited()) {
            return Err(Error::Limited);
        }
        self.change(|now| now.account = who);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn sign_in_a_kid(&self, who: Who) {
        self.change(|now| now.account = Some(who));
    }

    /// Someone's music is arriving from another device, or has ended. Counts only while nobody's signed in.
    /// A kid's or guest's is refused, as [`Engine::sign_in_as`] does.
    pub fn visitor(&self, login: Option<Login>) -> Result<(), Error> {
        if login.as_ref().is_some_and(Login::is_limited) {
            return Err(Error::Limited);
        }
        let before = self.in_use.borrow().visitor.clone();
        self.change(|now| now.visitor = login.map(Who::visitor));
        if let Some(before) = before.filter(|b| self.in_use.borrow().visitor.as_ref() != Some(b)) {
            self.clients.forget(&before);
        }
        Ok(())
    }

    fn change(&self, f: impl FnOnce(&mut InUse)) {
        let before = self.in_use.borrow().clone();
        let mut after = before.clone();
        f(&mut after);
        if before.now() != after.now() {
            if let Some(who) = before.now() {
                self.clients.of(who).events().sign_out();
            }
            self.live.reset();
            self.status.set_here(after.now().is_some_and(Who::is_here));
        }
        self.in_use.send_replace(after);
        // After, so a listing that's just landing finds they've gone.
        if self.in_use.borrow().now() != before.now() {
            self.listing.clear();
            self.library.switched();
            self.plays.look();
        }
    }

    /// `who` signed out, or was only being tried: what's kept of what they saw goes.
    pub fn forget(&self, who: &Who) {
        self.clients.forget(who);
    }

    /// What the system says of the network, each time it says anything: the same answer can be another network.
    pub fn set_network(&self, there: bool, metered: bool) {
        self.status.set_network(there, metered);
        self.networks.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Moves each time the computer wakes.
    pub fn wakes(&self) -> watch::Receiver<u32> {
        self.wakes.subscribe()
    }

    /// The computer has woken, if something knows before the clock does.
    pub fn woke(&self) {
        self.wakes.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// When `page` should load again, quietly, because of something elsewhere.
    pub fn reloads(&self, page: Page) -> Reloads {
        let (tx, rx) = mpsc::channel(1);
        let mut changes = self.bus.changes();
        let pace = self.pace;
        let wait = async move {
            let mut due: Vec<(_, Instant)> = vec![];
            loop {
                let next = due.iter().map(|(_, at)| *at).min();
                tokio::select! {
                    change = changes.next() => {
                        let Some(change) = change else { return };
                        let Some(wait) = page.waits(change) else { continue };
                        // The last of a burst counts, each kind by itself.
                        due.retain(|(c, _)| *c != change);
                        due.push((change, Instant::now() + pace.of(wait)));
                    }
                    () = tokio::time::sleep_until(next.unwrap_or_else(Instant::now)), if next.is_some() => {
                        due.retain(|(_, at)| Some(*at) > next);
                        // One that's waiting to be taken will do for this as well.
                        if let Err(mpsc::error::TrySendError::Closed(())) = tx.try_send(()) { return }
                    }
                }
            }
        };
        Reloads { now: rx, _wait: self.work.spawn(wait) }
    }
}

pub struct Reloads {
    now: mpsc::Receiver<()>,
    _wait: Task<()>,
}

impl Reloads {
    /// Load again now. None when the engine's gone.
    pub async fn next(&mut self) -> Option<()> {
        self.now.recv().await
    }
}

fn unlimited(client: Arc<Client>) -> Result<Arc<Client>, Error> {
    if client.who().login.is_limited() { Err(Error::Limited) } else { Ok(client) }
}

/// Whatever changed a playlist, one that's downloaded follows.
async fn sync_edits(bus: Arc<Bus>, pace: Pace) {
    let mut edits = bus.edits();
    while let Some(first) = edits.next().await {
        let until = Instant::now() + pace.of(EDITS);
        let mut next = Some(first);
        let mut due = Some(std::collections::BTreeSet::new());
        while let Some(edit) = next {
            match edit {
                Edited::One(id) => {
                    if let Some(due) = &mut due {
                        due.insert(format!("playlist:{id}"));
                    }
                }
                Edited::Any => due = None,
            }
            next = tokio::time::timeout_at(until, edits.next()).await.ok().flatten();
        }
        bus.sync(due.map_or(SyncAsk::All, SyncAsk::These));
    }
}

impl Who {
    /// A visitor's or a login being tried.
    pub fn is_passing(&self) -> bool {
        !matches!(self.kind, Kind::Account(_))
    }
}
