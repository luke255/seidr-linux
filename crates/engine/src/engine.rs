use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustls::ClientConfig;
use seidr_core::load::Page;
use seidr_core::server::{Error, Login};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use crate::accounts::Accounts;
use crate::avatars::{self, Avatars};
use crate::bluetooth::{self, Bluetooth};
use crate::bus::{Bus, Edited, SyncAsk};
use crate::choices::Choices;
use crate::client_cert::ClientCert;
use crate::connect::{self, Connect, Words};
use crate::cover_files::CoverFiles;
use crate::covers::Covers;
use crate::db::{Db, DbError, Prefs};
use crate::downloads::{self, Downloads};
use crate::editor::{self, Editor};
use crate::history::History;
use crate::http::{Http, Limits, system_tls};
use crate::kids::{self, Kids};
use crate::library::{self, Library, Plays, ToPlay};
use crate::listening::{self, Listening, Others};
use crate::listing::Listing;
use crate::live::{Live, Parts};
use crate::lock;
use crate::offsets::Offsets;
use crate::online_lyrics::OnlineLyrics;
use crate::own::{self, Own};
use crate::queue::Queue;
use crate::reach::Reach;
use crate::reports::{self, Reports};
use crate::scrobbles::Scrobbles;
use crate::secrets::{Keys, Secrets};
use crate::server::{Client, Clients, private_dir};
use crate::session::{InUse, Kind, Who};
use crate::sharing::{self, Sharing};
use crate::sleep::SleepTimer;
use crate::sound::evenly::Evenly;
use crate::sound::quality::Quality;
use crate::sound::{Output, Sound};
use crate::status::ServerStatus;
use crate::stock_source::StockSource;
use crate::story::{self, StoryMusic};
use crate::synced::{self, Synced};
use crate::task::{Task, Worker};
use crate::vis::Visualiser;
use crate::vis::pack::Source;
use crate::wrapped;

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

    /// For how long something that has to be done may take, or somebody else may say nothing before they're given up on: any
    /// wait that, once it's over, changes what happens. A test's computer isn't that much faster too, so it's never cut to
    /// less than 5 s, and the longer of two is still the longer. [`Pace::of`] is for the rest: how long until it looks
    /// again, or gathers what comes together.
    pub(crate) fn limit(self, most: Duration) -> Duration {
        most.min(Duration::from_secs(5) + self.of(most))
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
    /// The same for a story's own music. A test that has only `output` hears none.
    pub story_output: Option<story::MakeOutput>,
    /// Draws a year's cover, for the picture other apps show of a Wrapped!.
    pub draw_wrapped: Option<wrapped::Draw>,
    /// The desktop's keyring: `secrets::Portal`. A test brings its own, or it would ask this computer's.
    pub keys: Arc<dyn Keys>,
    /// Which computer this is. None if it can't be told.
    pub machine: Option<String>,
    /// Where lyrics are looked up, when somebody asks for that.
    pub lyrics_site: url::Url,
    /// The visualiser's.
    pub presets: Source,
    /// What's said to people through other devices, and about them.
    pub words: Words,
    /// Whether other devices on the network can find this one and play on it. A test's must never be: real ones would
    /// list it.
    pub nearby: bool,
    /// People near, and being found by them. None: as on a computer without it, and a test must never have the real one.
    pub bluetooth: Option<bluetooth::Ways>,
}

impl Setup {
    pub fn new(dirs: Dirs, version: &str, keys: Arc<dyn Keys>) -> Setup {
        let agent = format!("Seidr/{version}");
        let machine = std::fs::read_to_string("/etc/machine-id").ok();
        Setup {
            dirs,
            agent,
            tls: system_tls(),
            limits: Limits::default(),
            pace: Pace(1),
            app_id: "eu.bradshaw.Seidr".into(),
            output: None,
            story_output: None,
            draw_wrapped: None,
            keys,
            machine,
            lyrics_site: url::Url::parse(crate::online_lyrics::SITE).expect("an address"),
            presets: Source::default(),
            words: Arc::new(|say| format!("{say:?}")),
            nearby: false,
            bluetooth: None,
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

/// Whoever's in use, and everything that has to hear of it at once. Only [`Accounts`] changes it.
pub(crate) struct Seat {
    pub in_use: watch::Sender<InUse>,
    pub clients: Arc<Clients>,
    listing: Arc<Listing>,
    library: Arc<Library>,
    others: Arc<watch::Sender<Arc<Others>>>,
    live: Live,
    plays: Arc<Plays>,
    choices: Arc<Choices>,
    status: Arc<ServerStatus>,
    http: Arc<Http>,
    turn: Mutex<()>,
}

impl Seat {
    /// `who` is in use from now on, or nobody.
    pub fn sit(&self, who: Option<Who>) {
        self.change(|now| now.account = who);
    }

    /// Someone's music is arriving from another device, or has ended. Counts only while nobody's signed in.
    pub fn visitor(&self, login: Option<Login>) {
        let before = self.in_use.borrow().visitor.clone();
        self.change(|now| now.visitor = login.map(Who::visitor));
        if let Some(before) = before.filter(|b| self.in_use.borrow().visitor.as_ref() != Some(b)) {
            self.clients.forget(&before);
        }
    }

    /// One at a time: two at once would each put back what the other took away.
    fn change(&self, f: impl FnOnce(&mut InUse)) {
        let _turn = lock(&self.turn);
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
            self.others.send_replace(Arc::default());
            self.plays.look();
            self.choices.look();
            if self.in_use.borrow().now().is_none() {
                // Hangs up.
                self.http.renew();
            }
        }
    }
}

/// Everything that isn't the window. One per process; dropping it stops it all.
pub struct Engine {
    pub accounts: Arc<Accounts>,
    /// People's pictures.
    pub avatars: Arc<Avatars>,
    pub bus: Arc<Bus>,
    /// For a server that asks for one.
    pub client_cert: Arc<ClientCert>,
    /// Not for a kid's login: see [`Engine::client`].
    pub(crate) clients: Arc<Clients>,
    /// Seiðr on other devices.
    pub connect: Arc<Connect>,
    pub covers: Arc<Covers>,
    /// Covers for other programs.
    pub cover_files: Arc<CoverFiles>,
    pub db: Db,
    /// Offline sync, and the songs that are here.
    pub downloads: Arc<Downloads>,
    /// Changes playlists.
    pub editor: Arc<Editor>,
    pub reports: Arc<Reports>,
    /// Even out volume.
    pub evenly: Arc<Evenly>,
    /// Playlists' earlier versions, and those that were deleted.
    pub history: Arc<History>,
    pub http: Arc<Http>,
    /// Kids' rules, and clean mode.
    pub kids: Arc<Kids>,
    pub library: Arc<Library>,
    /// Who else is listening to what, and what this computer tells them.
    pub listening: Arc<Listening>,
    /// Everything, unfiltered: never to show somebody. Pages have `library`.
    pub listing: Arc<Listing>,
    pub live: Live,
    /// How far lyrics are nudged.
    pub offsets: Arc<Offsets>,
    pub online_lyrics: Arc<OnlineLyrics>,
    pub plays: Arc<Plays>,
    pub choices: Arc<Choices>,
    pub prefs: Prefs,
    /// What's playing and what comes next. Everything that plays music goes through it.
    pub queue: Arc<Queue>,
    /// Plays, counted and sent.
    pub scrobbles: Arc<Scrobbles>,
    pub own: Arc<Own>,
    /// Queues that several people are in.
    pub sharing: Arc<Sharing>,
    pub sleep: Arc<SleepTimer>,
    /// Plays music on this computer.
    pub sound: Arc<Sound>,
    pub status: Arc<ServerStatus>,
    /// A Wrapped! story's own music.
    pub story: Arc<StoryMusic>,
    /// Settings that follow a person to their other devices.
    pub synced: Arc<Synced>,
    /// The visualiser's presets, and what's chosen and learned for it.
    pub vis: Arc<Visualiser>,
    seat: Arc<Seat>,
    networks: watch::Sender<u32>,
    wakes: watch::Sender<u32>,
    pace: Pace,
    work: Worker,
    /// Going as long as the engine does.
    _going: Vec<Task<()>>,
    runtime: Option<tokio::runtime::Runtime>,
}

impl Engine {
    /// Done once the system asks for Seiðr to stop, as when logging out: closing properly tells the others on the server
    /// that the music has too.
    pub fn told_to_stop(&self) -> impl Future<Output = ()> + 'static {
        use tokio::signal::unix::{SignalKind, signal};
        let (tell, told) = tokio::sync::oneshot::channel();
        if let Some(runtime) = &self.runtime {
            runtime.spawn(async move {
                let kinds = [SignalKind::terminate(), SignalKind::interrupt(), SignalKind::hangup()];
                let [Ok(mut stop), Ok(mut interrupt), Ok(mut hang_up)] = kinds.map(signal) else { return };
                tokio::select! {
                    _ = stop.recv() => {}
                    _ = interrupt.recv() => {}
                    _ = hang_up.recv() => {}
                }
                tell.send(()).ok();
            });
        }
        async move {
            if told.await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // First, so the queue's kept as far as it had got there.
        if let Some(r) = &self.runtime {
            self.connect.finish(r);
        }
        self.sharing.goodbye();
        self.own.goodbye();
        self.queue.finish();
        // Much of the engine holds on to it, so it would play on.
        self.sound.quit();
        if let Some(r) = self.runtime.take() {
            self.listening.finish(&r);
            self.accounts.secrets().finish(&r);
            r.shutdown_background();
        }
        self.connect.vanish();
    }
}

impl Engine {
    pub fn start(setup: Setup) -> Result<Engine, StartError> {
        let Setup {
            dirs,
            agent,
            tls,
            limits,
            pace,
            app_id,
            output,
            story_output,
            draw_wrapped,
            keys,
            machine,
            lyrics_site,
            words,
            nearby,
            bluetooth,
            presets,
        } = setup;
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
        prefs.note_first_version(agent.trim_start_matches("Seidr/"));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("seidr-engine")
            .enable_all()
            .build()?;
        let work = Worker::new(runtime.handle().clone());
        let in_use = watch::Sender::new(InUse::default());
        let (networks, wakes) = (watch::Sender::new(0), watch::Sender::new(0));
        let http = Arc::new(Http::new(agent, limits, tls.clone()));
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
            db: db.clone(),
            prefs: prefs.clone(),
            work: work.clone(),
            pace,
        });
        let stock = Arc::new(StockSource::default());
        bus.hook(stock.clone());
        library.set_stock_maker(stock);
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
        let muted = output.is_some() && story_output.is_none();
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
        let queue = Queue::new(crate::queue::Parts {
            sound: sound.clone(),
            status: status.clone(),
            clients: clients.clone(),
            prefs: prefs.clone(),
            folder: dirs.data.join("queues"),
            work: work.clone(),
        });
        let mut going = vec![
            queue.follow(pace),
            evenly.start(&work, &bus, pace),
            work.spawn(reach.run()),
            work.spawn(crate::clock::watch_wakes(wakes.clone(), http.clone())),
            work.spawn(sync_edits(bus.edits(), bus.clone(), pace)),
            work.spawn(library.clone().run()),
        ];
        going.extend(live.start(&in_use.subscribe(), &wakes.subscribe()));
        let plays = Arc::new(Plays::new(db.clone(), in_use.subscribe()));
        let choices = Arc::new(Choices::new(prefs.clone(), in_use.subscribe()));
        let others = Arc::new(watch::Sender::default());
        let seat = Arc::new(Seat {
            others: others.clone(),
            in_use,
            clients: clients.clone(),
            listing: listing.clone(),
            library: library.clone(),
            live: live.clone(),
            plays: plays.clone(),
            choices: choices.clone(),
            status: status.clone(),
            http: http.clone(),
            turn: Mutex::default(),
        });
        let secrets = |wanted| Secrets::new(&dirs.data, keys, pace, &work, wanted);
        let accounts = Accounts::start(&db, machine.as_deref(), secrets, seat.clone(), work.clone())
            .map_err(|e| StartError::Db(e.into()))?;
        let client_cert = {
            let (networks, bus) = (networks.clone(), bus.clone());
            let again = move || {
                networks.send_modify(|n| *n = n.wrapping_add(1));
                bus.sync(SyncAsk::All);
            };
            ClientCert::start(http.clone(), tls, prefs.clone(), accounts.secrets().clone(), work.clone(), again)
        };
        let kids = Kids::new(kids::Parts {
            clients: clients.clone(),
            in_use: seat.in_use.subscribe(),
            library: library.clone(),
            prefs: prefs.clone(),
            bus: bus.clone(),
            work: work.clone(),
            dir: dirs.data.join("kids"),
        });
        kids.follow(&queue, &accounts);
        accounts.join(kids.clone());
        // Before the queue, which goes by what they may play. It has nothing to put away.
        accounts.join(queue.clone());
        let pictures = dirs.data.join("avatars");
        let synced = Synced::new(synced::Parts {
            db: db.clone(),
            prefs: prefs.clone(),
            clients: clients.clone(),
            in_use: seat.in_use.subscribe(),
            choices: choices.clone(),
            library: library.clone(),
            plays: plays.clone(),
            status: status.clone(),
            bus: bus.clone(),
            work: work.clone(),
            pace,
        });
        going.extend(synced.start(&accounts));
        let avatars = Avatars::new(avatars::Parts {
            dir: pictures,
            clients: clients.clone(),
            listing: listing.clone(),
            prefs: prefs.clone(),
            synced: synced.clone(),
            work: work.clone(),
        })?;
        accounts.join(avatars.clone());
        going.push(work.spawn(avatars.clone().run()));
        let offsets = Offsets::new(prefs.clone(), clients.clone(), work.clone());
        accounts.join(offsets.clone());
        let history = Arc::new(History::new(db.clone(), crate::clock::now_ms));
        history.listen(&bus);
        accounts.join(history.clone());
        let lyrics = dirs.cache.join("lyrics");
        let online_lyrics = Arc::new(OnlineLyrics::new(http.clone(), lyrics, lyrics_site, work.clone()));
        let scrobbles = Scrobbles::new(db.clone(), prefs.clone(), clients.clone(), work.clone(), pace);
        going.extend(scrobbles.start(&accounts, &sound, &queue, &bus));
        let downloads = Downloads::new(
            downloads::Parts {
                db: db.clone(),
                prefs: prefs.clone(),
                clients: clients.clone(),
                accounts: Arc::downgrade(&accounts),
                queue: Arc::downgrade(&queue),
                scrobbles: scrobbles.clone(),
                offsets: offsets.clone(),
                library: library.clone(),
                kids: kids.clone(),
                status: status.clone(),
                bus: bus.clone(),
                in_use: seat.in_use.subscribe(),
                work: work.clone(),
                pace,
            },
            &dirs.data,
        );
        sound.set_songs(downloads.clone());
        covers.set_saved(downloads.clone());
        // Listening before anybody arrives, whose first pass is asked for then.
        going.extend(downloads.start());
        let editor = Editor::new(editor::Parts {
            db: db.clone(),
            clients: clients.clone(),
            listing: listing.clone(),
            library: library.clone(),
            plays: plays.clone(),
            history: history.clone(),
            downloads: downloads.clone(),
            status: status.clone(),
            bus: bus.clone(),
            work: work.clone(),
            pace,
        });
        let reports = Reports::new(reports::Parts {
            clients: clients.clone(),
            in_use: seat.in_use.subscribe(),
            listing: listing.clone(),
            library: library.clone(),
            editor: editor.clone(),
            queue: queue.clone(),
            db: db.clone(),
            prefs: prefs.clone(),
            bus: bus.clone(),
            work: work.clone(),
        });
        going.extend(reports.follow());
        accounts.join(reports.clone());
        // Before the downloads, which ask for the first pass and clear out what's kept.
        accounts.join(editor.clone());
        accounts.join(downloads.clone());
        let connect = Connect::new(connect::Parts {
            accounts: Arc::downgrade(&accounts),
            in_use: seat.in_use.subscribe(),
            prefs: prefs.clone(),
            clients: clients.clone(),
            queue: queue.clone(),
            sound: sound.clone(),
            library: library.clone(),
            kids: kids.clone(),
            synced: synced.clone(),
            scrobbles: scrobbles.clone(),
            networks: networks.subscribe(),
            wakes: wakes.subscribe(),
            words,
            nearby,
            work: work.clone(),
            pace,
        });
        // Before the queue: another device is told why its music stops, not that the queue's empty.
        accounts.join_first(connect.clone());
        going.extend(connect.start());
        let listening = Listening::new(listening::Parts {
            others,
            clients: clients.clone(),
            in_use: seat.in_use.subscribe(),
            library: library.clone(),
            listing: listing.clone(),
            queue: queue.clone(),
            sound: sound.clone(),
            scrobbles: scrobbles.clone(),
            synced: synced.clone(),
            connect: connect.clone(),
            live: live.clone(),
            status: status.clone(),
            prefs: prefs.clone(),
            bus: bus.clone(),
            work: work.clone(),
            pace,
        });
        going.extend(listening.start());
        let sleep = SleepTimer::new(pace);
        let own = Own::new(own::Parts {
            in_use: seat.in_use.subscribe(),
            prefs: prefs.clone(),
            clients: clients.clone(),
            status: status.clone(),
            listing: listing.clone(),
            live: live.clone(),
            queue: queue.clone(),
            connect: connect.clone(),
            sleep: sleep.clone(),
            work: work.clone(),
            pace,
        });
        let (bluetooth, calls) = Bluetooth::new(bluetooth, work.clone(), pace);
        going.extend(bluetooth.start());
        let sharing = Sharing::new(sharing::Parts {
            accounts: Arc::downgrade(&accounts),
            in_use: seat.in_use.subscribe(),
            clients: clients.clone(),
            status: status.clone(),
            listing: listing.clone(),
            listening: listening.clone(),
            live: live.clone(),
            queue: queue.clone(),
            sound: sound.clone(),
            connect: connect.clone(),
            own: own.clone(),
            kids: kids.clone(),
            scrobbles: scrobbles.clone(),
            bluetooth,
            prefs: prefs.clone(),
            work: work.clone(),
            pace,
        });
        // Its last word is about what's playing now, wherever that is.
        accounts.join_first(own.clone());
        // First of all: back from somebody else's queue, theirs is what's put away.
        accounts.join_first(sharing.clone());
        bus.hook(sharing.clone());
        going.extend(sharing.start(calls));
        accounts.join(Arc::new(own::Arrives(own.clone())));
        bus.hook(own.clone());
        going.extend(own.start());
        going.push(sleep.start(&queue, &work));
        let sits = seat.in_use.subscribe();
        let (vis, follows) =
            Visualiser::start(&dirs.data, prefs.clone(), http.clone(), status.clone(), sits, &work, pace, presets);
        going.push(follows);
        bus.hook(Arc::new(wrapped::AfterSync {
            maker: wrapped::Maker::new(prefs.clone(), draw_wrapped),
            accounts: Arc::downgrade(&accounts),
            library: Arc::downgrade(&library),
            status: status.clone(),
        }));
        let story = StoryMusic::new(story::Parts {
            sound: sound.clone(),
            queue: queue.clone(),
            clients: clients.clone(),
            status: status.clone(),
            work: work.clone(),
            pace,
            output: story_output,
            muted,
        });
        let cover_files = Arc::new(CoverFiles::new(dirs.cache.join("outside"), library.clone()));
        Ok(Engine {
            accounts,
            avatars,
            bus,
            client_cert,
            clients,
            connect,
            cover_files,
            covers,
            offsets,
            online_lyrics,
            own,
            plays,
            choices,
            db,
            downloads,
            editor,
            evenly,
            history,
            http,
            kids,
            library,
            listening,
            listing,
            live,
            prefs,
            queue,
            reports,
            scrobbles,
            sharing,
            sleep,
            sound,
            status,
            story,
            synced,
            vis,
            seat,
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

    /// Asks the server whether it can send songs made smaller: a kid's may be too, so not through [`Self::client`].
    pub fn ask_for_smaller(&self) {
        if let Ok(client) = self.clients.now() {
            self.sound.quality.check(&client);
        }
    }

    /// What it said, if it has.
    pub fn has_smaller(&self) -> Option<bool> {
        let client = self.clients.now().ok()?;
        self.sound.quality.can(&client)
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

    /// In use at once, with nothing asked of the server or the keyring.
    #[cfg(feature = "testing")]
    pub fn sit(&self, who: Who) {
        self.seat.sit(Some(who));
    }

    pub fn in_use(&self) -> watch::Receiver<InUse> {
        self.seat.in_use.subscribe()
    }

    /// Past [`Accounts`], for tests that need nothing it does.
    #[cfg(test)]
    pub(crate) fn sign_in_as(&self, who: Option<Who>) -> Result<(), Error> {
        if let Some(who) = &who {
            self.accounts.note(who);
        }
        self.seat.sit(who);
        Ok(())
    }

    /// What signing out does with what they last saw.
    #[cfg(test)]
    pub(crate) fn forget(&self, who: &Who) {
        self.clients.forget(who);
    }

    #[cfg(test)]
    pub(crate) fn sign_in_a_kid(&self, who: Who) {
        self.seat.sit(Some(who));
    }

    #[cfg(test)]
    pub(crate) fn visitor(&self, login: Option<Login>) -> Result<(), Error> {
        self.seat.visitor(login);
        Ok(())
    }

    /// What the system says of the network, each time it says anything: the same answer can be another network.
    pub fn set_network(&self, there: bool, metered: bool) {
        self.status.set_network(there, metered);
        self.http.renew();
        self.networks.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Moves each time the computer wakes.
    /// Starts what [`Library::by_name`] and the like found. Not over what another device is playing here.
    pub fn play(&self, it: &ToPlay) -> bool {
        let visited = self.in_use().borrow().visitor.is_some();
        let started = !visited && self.queue.start(&it.songs, None, &it.from, Some(it.shuffle));
        if let Some(counts) = it.counts.as_ref().filter(|_| started) {
            self.plays.record(counts);
        }
        started
    }

    pub fn wakes(&self) -> watch::Receiver<u32> {
        self.wakes.subscribe()
    }

    /// The computer has woken, if something knows before the clock does.
    pub fn woke(&self) {
        self.http.renew();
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
async fn sync_edits(mut edits: crate::bus::Heard<Edited>, bus: Arc<Bus>, pace: Pace) {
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
