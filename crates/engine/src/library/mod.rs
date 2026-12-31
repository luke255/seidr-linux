//! What pages show: everything the server has to say, through the rules of whoever's looking.
//!
//! **The only way out for a kid's or the guest's login.** [`crate::Engine::client`] refuses those, and here each answer
//! goes through [`KidRules`] first; until somebody has given them ([`Library::set_kid_rules`]) nothing shows at all.
//! Anything new that returns songs, albums, artists, playlists or pictures has to call [`Library::rules`].

mod browse;
mod by_name;
mod pictures;
mod plays;
mod stars;
mod stock;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use seidr_core::connect::json::Value;
use seidr_core::featured::{HIDE, Said, Says};
use seidr_core::folders::Tree;
use seidr_core::kids::KidRules;
use seidr_core::names::is_hidden;
use seidr_core::server::model::{Album, Artist, Playlist, Song};
use seidr_core::server::{Call, Error};
use seidr_core::shelf::{self, Show, shelve};
use seidr_core::star::Star;
use seidr_core::stock::Stock;
use seidr_core::wrapped::Wrapped;
use tokio::sync::watch;

pub use by_name::ToPlay;
pub use pictures::Pictures;
pub(crate) use pictures::facts_moved;
pub use plays::Plays;
pub(crate) use plays::note_play;
pub use stars::Loved;
pub(crate) use stars::STOCK_STARS;
pub use stock::{Making, StockMaker};

use crate::bus::{Bus, Change, Hook};
use crate::choices::word;
use crate::clock::boottime;
use crate::covers::Covers;
use crate::db::{Db, Prefs, Store, own};
use crate::engine::Pace;
use crate::listing::Listing;
use crate::server::{Client, Clients, Seen};
use crate::session::{InUse, Kind, Who};
use crate::status::ServerStatus;
use crate::synced::{FEATURED, entries};
use crate::task::{Task, Worker};
use crate::{Boxed, lock};

/// A plugin that can say which songs sound alike may be put in or taken out at any time.
const SOUNDS_EVERY: Duration = Duration::from_secs(10 * 60);
const WARM_EVERY: Duration = Duration::from_secs(15 * 60);

/// Song ids by playlist, as last seen.
pub type SongIds = HashMap<String, Arc<[String]>>;
/// What Home's Featured section is worked out from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Features {
    pub said: Said,
    /// What whoever's in use has taken out of it.
    pub hidden: HashSet<String>,
}

/// The built-in playlists there's anything in.
pub type StockLists = HashMap<Stock, Arc<Vec<Song>>>;

pub struct Library {
    p: Parts,
    state: Mutex<State>,
    /// Loves and stars go to the server one at a time, in the order they were given.
    writing: tokio::sync::Mutex<()>,
    asks: AtomicU64,
    playlists: watch::Sender<Option<Arc<Vec<Playlist>>>>,
    wrapped: watch::Sender<Arc<Vec<Wrapped>>>,
    folders: watch::Sender<Arc<Tree>>,
    features: watch::Sender<Arc<Features>>,
    loved: watch::Sender<Loved>,
    stars: watch::Sender<Arc<Vec<Star>>>,
    can_star_playlists: watch::Sender<bool>,
    songs: watch::Sender<Arc<SongIds>>,
    stock: watch::Sender<Arc<StockLists>>,
    pictures: watch::Sender<Pictures>,
    maker: Mutex<Option<Arc<dyn StockMaker>>>,
}

/// What it's made of.
pub(crate) struct Parts {
    pub clients: Arc<Clients>,
    pub in_use: watch::Receiver<InUse>,
    pub listing: Arc<Listing>,
    pub covers: Arc<Covers>,
    pub status: Arc<ServerStatus>,
    pub bus: Arc<Bus>,
    pub db: Db,
    pub prefs: Prefs,
    pub work: Worker,
    pub pace: Pace,
}

/// One person's, as the server gave it. What's shown is worked out from it.
#[derive(Default)]
struct State {
    who: Option<Who>,
    /// A kid's. None until they're known, which counts as nothing allowed.
    rules: Option<Arc<KidRules>>,
    show: Show,
    artists: Option<Arc<Vec<Artist>>>,
    albums: Option<Arc<Vec<Album>>>,
    /// Moves when the music changes, so a list fetched across that isn't kept.
    music: u32,
    hearts: stars::Hearts,
    /// Each playlist's `changed` when its songs were last seen.
    seen: HashMap<String, Option<String>>,
    songs: SongIds,
    /// Which ask each of those came of.
    asked: HashMap<String, u64>,
    warmed: Option<Duration>,
    stock: StockLists,
    stocked: Option<Duration>,
    pictures: Pictures,
    /// The server can say which songs sound alike.
    sounds: bool,
    /// When that was last asked.
    sounded: Option<Duration>,
}

impl State {
    fn of(who: Option<&Who>, prefs: &Prefs) -> State {
        let on = |name: &str| who.and_then(|w| prefs.get(Store::Portable, &own(name, w))).as_deref() == Some("true");
        let show = Show { kids: on(KIDS), bad: on(BAD), others_private: on(OTHERS_PRIVATE) };
        let hearts = stars::Hearts::of(who, prefs);
        let pictures = Pictures::kept(who, prefs);
        State { who: who.cloned(), show, hearts, pictures, ..State::default() }
    }
}

pub(crate) const KIDS: &str = "show_kids_playlists";
pub(crate) const BAD: &str = "show_bad_playlists";
pub(crate) const OTHERS_PRIVATE: &str = "others_private_playlists";

/// None: a grown-up's login, which sees everything. A kid's always has some, if only ones that allow nothing.
fn rules_for(who: &Who, state: &State) -> Option<Arc<KidRules>> {
    let theirs = || state.rules.clone().filter(|_| state.who.as_ref() == Some(who));
    who.login.is_limited().then(|| theirs().unwrap_or_default())
}

impl Library {
    pub(crate) fn new(parts: Parts) -> Arc<Library> {
        let library = Arc::new(Library {
            p: parts,
            state: Mutex::default(),
            writing: tokio::sync::Mutex::default(),
            asks: AtomicU64::new(1),
            playlists: watch::Sender::default(),
            wrapped: watch::Sender::default(),
            folders: watch::Sender::default(),
            features: watch::Sender::default(),
            loved: watch::Sender::default(),
            stars: watch::Sender::default(),
            can_star_playlists: watch::Sender::default(),
            songs: watch::Sender::default(),
            stock: watch::Sender::default(),
            pictures: watch::Sender::default(),
            maker: Mutex::default(),
        });
        library.p.bus.hook(Arc::new(Follow(Arc::downgrade(&library))));
        library
    }

    /// The state, always of whoever's in use: the last one's is dropped here, before anybody can see or add to it.
    fn state(&self) -> MutexGuard<'_, State> {
        let mut s = lock(&self.state);
        let now = self.p.in_use.borrow().now().cloned();
        if s.who != now {
            *s = State::of(now.as_ref(), &self.p.prefs);
            self.publish(&s);
        }
        s
    }

    /// Does `f` if `who` is still in use: an answer that lands after a switch is nobody's.
    fn land<T>(&self, who: &Who, f: impl FnOnce(&mut State) -> T) -> Option<T> {
        let mut s = self.state();
        (s.who.as_ref() == Some(who)).then(|| f(&mut s))
    }

    /// What `who` may see: None is everything.
    fn rules(&self, who: &Who) -> Option<Arc<KidRules>> {
        rules_for(who, &self.state())
    }

    /// The same for what goes with a song that's playing: what another device plays here, it has checked.
    fn rules_playing(&self, who: &Who) -> Option<Arc<KidRules>> {
        if who.kind == Kind::Visitor { None } else { self.rules(who) }
    }

    fn client(&self) -> Result<Arc<Client>, Error> {
        self.p.clients.now()
    }

    fn next_ask(&self) -> u64 {
        self.asks.fetch_add(1, Ordering::SeqCst)
    }

    /// Somebody else is in use, or nobody.
    pub(crate) fn switched(&self) {
        drop(self.state());
    }

    fn publish(&self, s: &State) {
        self.publish_playlists(s);
        self.publish_hearts(s);
        self.publish_songs(s);
        self.publish_stock(s);
        self.publish_pictures(s);
    }

    /// The date's changed, and next year's Wrapped! counts from New Year.
    pub fn new_day(&self) {
        self.publish_playlists(&self.state());
        // The same, but it's by the day what shows of them.
        self.features.send_modify(|_| {});
    }

    fn publish_playlists(&self, s: &State) {
        let listed = self.p.listing.now().filter(|l| s.who.as_ref() == Some(&l.who));
        let shelf = listed.map(|l| {
            let today = jiff::ZonedDateTime::now().date();
            let listed = &s.pictures.folders;
            shelve(
                &l.playlists,
                listed,
                &s.pictures.own,
                &l.who.login.username,
                s.show,
                rules_for(&l.who, s).as_deref(),
                today,
            )
        });
        let listed = self.p.listing.now().filter(|l| s.who.as_ref() == Some(&l.who));
        let features = listed.map(|l| {
            let mine = entries(self.p.prefs.get(Store::Portable, &own(FEATURED, &l.who)).as_deref());
            let says = Says::of(mine.iter().map(|(name, value)| (name.as_str(), value)));
            let hides = |(name, value): (&String, &Value<'_>)| {
                name.strip_prefix(HIDE).filter(|_| value.as_word() == Some("true")).map(str::to_owned)
            };
            let said = Said::everyones(&l.playlists, &l.who.login.username, says);
            Features { said, hidden: mine.iter().filter_map(hides).collect() }
        });
        let (playlists, wrapped, folders) = match shelf {
            Some(shelf) => (Some(shelf.playlists), shelf.wrapped, shelf.folders),
            None => (None, vec![], Tree::default()),
        };
        // First, so whoever hears of the playlists finds the folders they're in.
        set(&self.folders, Arc::new(folders));
        set(&self.features, Arc::new(features.unwrap_or_default()));
        set(&self.wrapped, Arc::new(wrapped));
        set(&self.playlists, playlists.map(Arc::new));
    }

    fn publish_songs(&self, s: &State) {
        let rules = s.who.as_ref().and_then(|w| rules_for(w, s));
        let shown = match rules {
            None => s.songs.clone(),
            // Only what a kid may play is ever downloaded, so that's what makes a playlist of theirs whole.
            Some(rules) => {
                let playable = |ids: &Arc<[String]>| ids.iter().filter(|id| rules.playable(id)).cloned().collect();
                s.songs.iter().map(|(p, ids)| (p.clone(), playable(ids))).collect()
            }
        };
        set(&self.songs, Arc::new(shown));
    }

    /// The playlists to show, in the server's order; None until there's been a listing. Ours, Wrapped!s and
    /// whatever Settings hides are left out. One in a folder is among them, by its own name.
    pub fn playlists(&self) -> watch::Receiver<Option<Arc<Vec<Playlist>>>> {
        self.playlists.subscribe()
    }

    /// The id and name of every playlist the server lists for them, hidden ones too, as it has them. For rules.
    pub fn every_name(&self) -> Vec<(String, String)> {
        let who = self.state().who.clone();
        let listed = self.p.listing.now().filter(|l| who.as_ref() == Some(&l.who));
        let names = listed.map(|l| l.playlists.iter().map(|p| (p.id.clone(), p.name.clone())).collect());
        names.unwrap_or_default()
    }

    /// Which of [`Self::playlists`] are folders, and what's in them. **It has the names the server has.**
    pub fn folders(&self) -> watch::Receiver<Arc<Tree>> {
        self.folders.subscribe()
    }

    /// The user's own Wrapped!s, newest year first.
    pub fn wrapped(&self) -> watch::Receiver<Arc<Vec<Wrapped>>> {
        self.wrapped.subscribe()
    }

    /// What everyone says of their playlists' seasons and weeks, and what whoever's in use has hidden.
    pub fn features(&self) -> watch::Receiver<Arc<Features>> {
        self.features.subscribe()
    }

    /// The playlist with that id, by the name it has here: any that shows, or a Wrapped! of theirs.
    pub fn listed(&self, id: &str) -> Option<Playlist> {
        let one = self.playlists.borrow().as_ref().and_then(|all| all.iter().find(|p| p.id == id).cloned());
        one.or_else(|| self.wrapped.borrow().iter().find(|w| w.playlist.id == id).map(|w| w.playlist.clone()))
    }

    /// Which songs each playlist has, so one whose songs are all downloaded some other way counts as downloaded.
    /// To show, and to leave a song out of what an edit's said to have taken; nothing's to be deleted by it.
    pub fn playlist_songs(&self) -> watch::Receiver<Arc<SongIds>> {
        self.songs.subscribe()
    }

    /// Somebody else's playlist, shared or private.
    pub fn is_others(&self, p: &Playlist) -> bool {
        self.state().who.as_ref().is_some_and(|w| shelf::is_others(p, &w.login.username))
    }

    pub fn show(&self) -> Show {
        self.state().show
    }

    /// Settings' switches, for whoever's in use.
    pub fn set_show(&self, show: Show) {
        let mut s = self.state();
        let Some(who) = &s.who else { return };
        let was = s.show;
        let all = [(KIDS, was.kids, show.kids), (BAD, was.bad, show.bad)];
        for (name, was, on) in all.into_iter().chain([(OTHERS_PRIVATE, was.others_private, show.others_private)]) {
            // Only what's been changed: the rest may still be the default, which isn't a choice.
            if was != on {
                self.p.prefs.set(Store::Portable, &own(name, who), Some(word(on)));
            }
        }
        s.show = show;
        self.publish_playlists(&s);
    }

    /// Settings sync has changed what's kept for whoever's in use: the switches, the built-in playlists' stars and what's
    /// featured.
    pub(crate) fn look_again_at_own(&self) {
        let mut s = self.state();
        let State { show, hearts, .. } = State::of(s.who.as_ref(), &self.p.prefs);
        s.hearts.stars_from(hearts);
        s.show = show;
        self.publish_hearts(&s);
        self.publish_playlists(&s);
    }

    /// What `who`, a kid or the guest, may see and play. The same rules again change nothing; new ones apply to what
    /// shows at once, and pages load again. Nothing for anybody else, or once they've gone.
    pub fn set_kid_rules(&self, who: &Who, rules: Arc<KidRules>) {
        let changed = who.login.is_limited().then(|| {
            self.land(who, |s| {
                if s.rules.as_ref().is_some_and(|old| old.same_as(&rules)) {
                    return false;
                }
                s.rules = Some(rules);
                // A kid's built-in lists are filled from further down, so they're made again.
                s.stocked = None;
                self.publish(s);
                true
            })
        });
        if changed.flatten() == Some(true) {
            self.p.bus.changed(Change::Kids);
        }
    }

    /// Fetches the listing and gives what shows of it.
    pub async fn refresh_playlists(&self) -> Result<Arc<Vec<Playlist>>, Error> {
        let who = self.p.listing.refresh().await?.who;
        let shown = self.land(&who, |s| {
            self.publish_playlists(s);
            self.playlists.borrow().clone().unwrap_or_default()
        });
        shown.ok_or(Error::AccountChanged)
    }

    /// A playlist's page. [`Error::gone`] if it isn't there, or not for them.
    pub async fn playlist(&self, id: &str) -> Result<Seen<Playlist>, Error> {
        let client = self.client()?;
        let who = client.who();
        let ask = self.next_ask();
        let mut p = self.p.listing.open_as(&client, id).await?;
        self.land(who, |s| {
            s.remember(&p, ask);
            self.publish_songs(s);
        });
        // A Wrapped! goes by its short name here too.
        let short = self.wrapped.borrow().iter().find(|w| w.playlist.id == id).map(|w| w.playlist.name.clone());
        // So does anything in a folder.
        let name = short.unwrap_or_else(|| self.folders.borrow().short_of(id, &p.name));
        p = p.map(|p| Playlist { name, ..p });
        match self.rules(who) {
            None => Ok(p),
            Some(rules) => p.keep(|p| rules.playlist(p)),
        }
    }

    /// Keeps every playlist's songs, so any of them opens offline. For after a sync: at most every 15 minutes, and never
    /// on a network that's paid for by the byte. Ones that haven't changed are skipped, but smart ones always look new.
    pub async fn warm(&self) {
        let (now, every) = (boottime(), self.p.pace.of(WARM_EVERY));
        let free = || self.p.status.online() && !self.p.status.now().metered;
        let due = free() && {
            let mut s = self.state();
            let due = s.who.is_some() && s.warmed.is_none_or(|at| now.saturating_sub(at) >= every);
            if due {
                s.warmed = Some(now);
            }
            due
        };
        if !due {
            return;
        }
        let Ok(listed) = self.p.listing.refresh().await else { return };
        for p in listed.playlists.iter().filter(|p| !listed.kept && !is_hidden(&p.name)) {
            let old =
                self.land(&listed.who, |s| !p.readonly && p.changed.is_some() && s.seen.get(&p.id) == Some(&p.changed));
            match old {
                Some(true) => continue,
                Some(false) if free() => {}
                _ => return,
            }
            if let Err(e) = self.playlist(&p.id).await {
                log::info!("a playlist not kept: {e}");
            }
        }
    }

    /// Shows what was last seen, until something newer comes. Reads the disk.
    fn load_kept(&self, client: &Client) {
        let who = client.who();
        if let Some(starred) = client.kept(&Call::starred()) {
            self.land(who, |s| {
                s.hearts.start_with(starred.starred2.unwrap_or_default());
                self.publish_hearts(s);
            });
        }
        self.load_kept_stock(client);
        let Some(list) = client.kept(&Call::playlists()).and_then(|r| r.playlists) else { return };
        self.p.listing.start_with(who, list.playlist.clone());
        self.land(who, |s| self.publish_playlists(s));
        for p in list.playlist.iter().filter(|p| !is_hidden(&p.name)) {
            let Some(p) = client.kept(&Call::playlist(&p.id)).and_then(|r| r.playlist) else { continue };
            let still = self.land(who, |s| {
                if !s.seen.contains_key(&p.id) {
                    s.remember(&p, 0);
                }
            });
            if still.is_none() {
                return;
            }
        }
        self.land(who, |s| self.publish_songs(s));
    }

    /// Fills itself for whoever signs in, and follows the listing. For as long as the engine lives.
    pub(crate) async fn run(self: Arc<Self>) {
        let mut in_use = self.p.in_use.clone();
        let (mut listing, mut status) = (self.p.listing.watch(), self.p.status.watch());
        let mut returns = status.borrow().returns;
        let mut who = None;
        // Dropped, and so stopped, when somebody else takes over.
        let (mut _filling, mut _looking): (Option<Task<()>>, Option<Task<()>>) = (None, None);
        // A picture put on or taken off gives its playlist another cover. New rules move when it changed.
        let mut covers = vec![];
        loop {
            let now = in_use.borrow_and_update().now().cloned();
            if now != who {
                who = now;
                let this = self.clone();
                _filling = who.is_some().then(|| self.p.work.spawn(this.fill()));
            }
            tokio::select! {
                gone = in_use.changed() => if gone.is_err() { return },
                _ = listing.changed() => {
                    self.publish_playlists(&self.state());
                    let list = listing.borrow_and_update().as_ref().map(|l| l.playlists.clone()).unwrap_or_default();
                    let now: Vec<_> = list.iter().map(natively).collect();
                    if std::mem::replace(&mut covers, now) != covers {
                        _looking = Some(self.p.work.spawn(self.clone().look_at_pictures()));
                    }
                }
                _ = status.changed() => {
                    let now = status.borrow_and_update().returns;
                    if std::mem::replace(&mut returns, now) != now && who.is_some() {
                        _filling = Some(self.p.work.spawn(self.clone().catch_up()));
                    }
                }
            }
        }
    }

    async fn fill(self: Arc<Self>) {
        let Ok(client) = self.client() else { return };
        let this = self.clone();
        self.p.work.blocking(move || this.load_kept(&client)).await;
        self.catch_up().await;
    }

    async fn look_at_pictures(self: Arc<Self>) {
        if let Err(e) = self.refresh_pictures().await {
            log::info!("playlists' pictures not fetched: {e}");
        }
    }

    async fn catch_up(self: Arc<Self>) {
        tokio::join!(self.refresh_stars(), self.refresh_sounds());
        self.clone().look_at_pictures().await;
        self.refresh_stock().await;
    }
}

fn natively(p: &Playlist) -> impl PartialEq + use<> {
    (p.id.clone(), p.cover_art.clone(), p.readonly, p.name.clone(), p.comment.clone(), p.changed.clone())
}

impl State {
    /// An older reply can arrive after a newer one, which it's not to take the place of.
    fn remember(&mut self, p: &Playlist, ask: u64) {
        if self.asked.get(&p.id).is_some_and(|newest| *newest > ask) {
            return;
        }
        self.asked.insert(p.id.clone(), ask);
        self.seen.insert(p.id.clone(), p.changed.clone());
        self.songs.insert(p.id.clone(), p.entry.iter().map(|s| s.id.clone()).collect());
    }
}

/// Tells nobody when it's the same.
fn set<T: PartialEq>(to: &watch::Sender<T>, new: T) {
    to.send_if_modified(|now| {
        let changed = *now != new;
        *now = new;
        changed
    });
}

/// The ids of `T`s seen, for lists that may repeat.
fn ids<'a, T>(all: &'a [T], id: fn(&'a T) -> &'a str) -> HashSet<&'a str> {
    all.iter().map(id).collect()
}

/// The library's ear on the news. Weak, as the library has the bus.
struct Follow(Weak<Library>);

impl Hook for Follow {
    fn music(&self) {
        if let Some(l) = self.0.upgrade() {
            let mut s = l.state();
            (s.artists, s.albums, s.stocked) = (None, None, None);
            s.music = s.music.wrapping_add(1);
        }
    }

    fn stars(&self) -> Boxed<'_, bool> {
        Box::pin(async {
            let Some(l) = self.0.upgrade() else { return false };
            l.refresh_stars().await
        })
    }

    fn every_minute(&self) -> Boxed<'_, ()> {
        Box::pin(async {
            if let Some(l) = self.0.upgrade() {
                l.refresh_stock().await;
                l.look_for_sounds().await;
            }
        })
    }
}
