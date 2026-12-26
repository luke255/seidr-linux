//! A kid's lists: fetched from the server, kept, and what playback goes by. The rules themselves are `core::kids`; pages get
//! them through [`Library::set_kid_rules`]. Clean mode is the same lists, a grown-up's own, for what plays on this computer
//! alone.
//!
//! **Everything fails closed.** The lists come from one strict listing and are whole or an error, and until there are any, or
//! while the last login's are still here, nothing's approved.

use std::collections::HashSet;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock, Weak};

use base64::Engine as _;
use seidr_core::kids::{APPROVED, KidLists, KidRules, KidSong, SAFE_ART, SAFE_TITLES, trusted};
use seidr_core::server::model::Playlist;
use seidr_core::server::{AccountId, Error, Login, PlaylistChange, Secret, same_user};
use tokio::sync::watch;

use crate::accounts::{Accounts, Theirs};
use crate::bus::{Bus, Hook, SyncAsk};
use crate::db::{Prefs, Store, own, own_by_id};
use crate::library::Library;
use crate::queue::Queue;
use crate::server::{Client, Clients, Fresh, private_dir};
use crate::session::{InUse, Who};
use crate::task::Worker;
use crate::{Boxed, lock};

const CLEAN: &str = "clean_mode";
/// It went on because a kid joined, so it goes off again when they've gone.
const FOR_KIDS: &str = "clean_mode_for_kids";
const NAMES: [&str; 3] = [APPROVED, SAFE_TITLES, SAFE_ART];

pub(crate) struct Parts {
    pub clients: Arc<Clients>,
    pub in_use: watch::Receiver<InUse>,
    pub library: Arc<Library>,
    pub prefs: Prefs,
    pub bus: Arc<Bus>,
    pub work: Worker,
    pub dir: PathBuf,
}

/// Whether only what's approved for kids plays here, for whoever's in use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Clean {
    pub on: bool,
    /// How many songs are.
    pub approved: usize,
}

/// Whose password a new kid has.
#[derive(Clone, Debug)]
pub enum How {
    /// Theirs, typed in; or one made here just before, when what came after failed.
    Has(Secret),
    /// A new one, for a new user on the server. `take_over`: or for the one that's there already.
    Make { take_over: bool },
}

#[derive(Debug)]
pub struct Added {
    /// Whether the three lists are there for the grown-up to fill.
    pub lists: Result<(), Error>,
    /// The grown-up's own account has no code, and the kid can get at it here.
    pub unlocked: bool,
}

/// Nothing's been kept.
#[derive(Debug)]
pub enum NotAdded {
    /// It's the grown-up's own name.
    Yourself,
    /// Somebody on the server has that name. To give them a new password, say so.
    Exists,
    /// With the name as the server has it.
    Admin(String),
    NotMade(Error),
    /// They can't sign in. `made`: with the password they've just been given.
    Refused {
        error: Error,
        made: Option<Secret>,
    },
    /// Whether they're an admin can't be found out.
    Unchecked {
        error: Error,
        made: Option<Secret>,
    },
    /// Somebody else is in use by now.
    Left,
}

/// One login's, as last fetched.
#[derive(Clone)]
struct Loaded {
    who: Who,
    rules: Arc<KidRules>,
}

/// What plays here goes by, for whoever it was worked out for. None: anything goes.
#[derive(Default)]
struct Playing {
    who: Option<Who>,
    rules: Option<Arc<KidRules>>,
}

pub struct Kids {
    p: Parts,
    me: Weak<Kids>,
    /// A kid's or the guest's, or a grown-up's own. None: never fetched.
    loaded: Mutex<Option<Loaded>>,
    /// Of whoever this computer plays for, in memory only.
    visiting: Mutex<Option<Loaded>>,
    playing: RwLock<Playing>,
    clean: watch::Sender<Clean>,
    /// One at a time, so an older answer never lands on a newer one.
    fetching: tokio::sync::Mutex<()>,
    /// Whose files have been deleted: a fetch that was under way mustn't write them again. Held while either is done.
    gone: Arc<Mutex<HashSet<String>>>,
    queue: Mutex<Weak<Queue>>,
    accounts: Mutex<Weak<Accounts>>,
}

/// Whose lists `who` goes by: a grown-up's are their own.
fn owner(who: &Who) -> Option<&str> {
    // The guest account always has one. Without, nobody's lists count.
    if who.login.is_limited() { who.login.kid_of.as_deref() } else { Some(&who.login.username) }
}

/// The folder's files of one account's, whoever's list and whichever address they're for.
fn prefix(who: &Who) -> String {
    who.id().map_or_else(|| "visitor".into(), AccountId::key)
}

impl Kids {
    pub(crate) fn new(p: Parts) -> Arc<Kids> {
        let kids = Arc::new_cyclic(|me| Kids {
            p,
            me: me.clone(),
            loaded: Mutex::default(),
            visiting: Mutex::default(),
            playing: RwLock::default(),
            clean: watch::Sender::default(),
            fetching: tokio::sync::Mutex::default(),
            gone: Arc::default(),
            queue: Mutex::default(),
            accounts: Mutex::default(),
        });
        kids.p.bus.hook(Arc::new(Follow(Arc::downgrade(&kids))));
        kids
    }

    pub(crate) fn follow(&self, queue: &Arc<Queue>, accounts: &Arc<Accounts>) {
        *lock(&self.queue) = Arc::downgrade(queue);
        *lock(&self.accounts) = Arc::downgrade(accounts);
        // A kid's own playlist may have a new picture, and it only shows once their rules know it's a chosen one.
        let (me, mut edits) = (self.me.clone(), self.p.bus.edits());
        self.p
            .work
            .spawn(async move {
                while edits.next().await.is_some() {
                    let Some(me) = me.upgrade() else { return };
                    if me.p.in_use.borrow().account.as_ref().is_some_and(|w| w.login.is_limited()) {
                        me.refresh_soon();
                    }
                }
            })
            .detach();
    }

    // -- what plays

    /// Whether `song` may sound here now, by a kid's rules or by clean mode. From memory: it's asked for every song in the
    /// queue, and each time one's opened. What another device plays here, it has checked.
    pub fn may_play(&self, song: &str) -> bool {
        // In this order everywhere, or a switch in between could leave each waiting for the other.
        let playing = self.playing.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = self.p.in_use.borrow();
        let Some(who) = &now.account else { return true };
        if playing.who.as_ref() == Some(who) {
            return playing.rules.as_ref().is_none_or(|r| r.playable(song));
        }
        // They've only just sat down.
        !who.login.is_limited() && !self.is_clean(who)
    }

    /// The same by a kid's rules alone: what may be in the queue at all. Clean mode only hides.
    pub fn may_have(&self, song: &str) -> bool {
        let limited = self.p.in_use.borrow().account.as_ref().is_some_and(|w| w.login.is_limited());
        !limited || self.may_play(song)
    }

    fn is_clean(&self, who: &Who) -> bool {
        !who.login.is_limited() && self.p.prefs.get(Store::Device, &own(CLEAN, who)).as_deref() == Some("true")
    }

    fn rules_of(&self, who: &Who) -> Option<Arc<KidRules>> {
        lock(&self.loaded).as_ref().filter(|l| l.who == *who).map(|l| l.rules.clone())
    }

    /// Puts what plays, and what shows, in step with what's loaded for `who`. Nothing once somebody else is in use.
    fn apply(&self, who: &Who) {
        let limited = who.login.is_limited();
        let (rules, changed) = {
            let mut playing = self.playing.write().unwrap_or_else(std::sync::PoisonError::into_inner);
            // In here, so that whoever sits down next comes after.
            if self.p.in_use.borrow().account.as_ref() != Some(who) {
                return;
            }
            let (rules, clean) = (self.rules_of(who).unwrap_or_default(), self.is_clean(who));
            let was = playing.who.as_ref() == Some(who);
            let new = (limited || clean).then(|| rules.clone());
            let same = match (&playing.rules, &new) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            };
            if !was || !same {
                *playing = Playing { who: Some(who.clone()), rules: new };
            }
            let now = Clean { on: clean, approved: if clean { rules.lists().approved.len() } else { 0 } };
            self.clean.send_if_modified(|c| std::mem::replace(c, now) != now);
            (rules, !was || !same)
        };
        // Also when it's the same kid again after nobody: the library has forgotten theirs meanwhile.
        if limited {
            self.p.library.set_kid_rules(who, rules);
        }
        if !changed {
            return;
        }
        let queue = lock(&self.queue).upgrade();
        if let Some(queue) = queue {
            queue.rules_changed();
        }
    }

    // -- the lists

    fn file(&self, who: &Who) -> PathBuf {
        let of = format!("{}|{}", who.login.url, owner(who).unwrap_or_default().trim().to_lowercase());
        self.p.dir.join(format!("{}.{}.json", prefix(who), seidr_core::server::md5(&of)))
    }

    /// One that's missing or damaged is as if there were none.
    fn read(&self, who: &Who) -> Option<KidLists> {
        serde_json::from_slice(&std::fs::read(self.file(who)).ok()?).ok()
    }

    fn write(&self, who: &Who, lists: &KidLists) {
        let gone = lock(&self.gone);
        // Nothing of a visitor's stays.
        if who.is_passing() || gone.contains(&prefix(who)) {
            return;
        }
        let file = self.file(who);
        let put = || -> io::Result<()> {
            private_dir(&self.p.dir)?;
            let beside = file.with_extension("tmp");
            std::fs::write(&beside, serde_json::to_vec(lists)?)?;
            std::fs::rename(&beside, &file)
        };
        if let Err(e) = put() {
            log::warn!("kids' lists can't be kept: {e}");
        }
    }

    /// `client`'s lists, strictly: whole and from now, or an error and those before stand. The same rules again if nothing
    /// has changed. If they're in use these are what counts from here on.
    pub(crate) async fn refresh_of(&self, client: &Client) -> Result<Fresh<Arc<KidRules>>, Error> {
        let _one = self.fetching.lock().await;
        let who = client.who();
        let saved = self.rules_of(who).or_else(|| self.read(who).map(|l| Arc::new(KidRules::new(l))));
        let listing = client.strict.playlists().await?;
        let mut lists = fetch(client, &listing, saved.as_ref().map(|r| r.lists())).await?;
        if who.login.is_limited() {
            // One small call. What people choose for a playlist is trusted, whoever they are.
            let found = match client.native() {
                Ok(native) => native.playlists().await,
                Err(e) => Err(e),
            };
            lists.pictures = match found {
                Ok(all) => {
                    let mut ids: Vec<_> = all.list.into_iter().filter(|p| p.has_picture).map(|p| p.id).collect();
                    ids.sort_unstable();
                    ids
                }
                Err(Error::NotNavidrome) => vec![],
                Err(e) => {
                    log::info!("which playlists have pictures isn't known: {e}");
                    saved.as_ref().map(|r| r.lists().pictures.clone()).unwrap_or_default()
                }
            };
        }
        let rules = match saved {
            Some(saved) if *saved.lists() == lists => saved,
            _ => {
                self.write(who, &lists);
                log::info!(
                    "kids' lists: {} approved, {} titles, {} covers",
                    lists.approved.len(),
                    lists.titles.len(),
                    lists.art.len()
                );
                Arc::new(KidRules::new(lists))
            }
        };
        if self.p.in_use.borrow().account.as_ref() == Some(who) {
            *lock(&self.loaded) = Some(Loaded { who: who.clone(), rules: rules.clone() });
            self.apply(who);
        } else if self.p.in_use.borrow().visitor.as_ref() == Some(who) {
            *lock(&self.visiting) = Some(Loaded { who: who.clone(), rules: rules.clone() });
        }
        Ok(listing.map(|_| rules))
    }

    /// Fetches again whatever counts for whoever's in use: a kid's rules, or a grown-up's own while clean mode's on. True if
    /// they aren't what they were.
    async fn refresh(&self) -> Result<bool, Error> {
        let Some(who) = self.p.in_use.borrow().account.clone() else { return Ok(false) };
        if !who.login.is_limited() && !self.is_clean(&who) {
            return Ok(false);
        }
        let was = self.rules_of(&who);
        let now = self.refresh_of(&self.p.clients.of(&who)).await?;
        Ok(was.is_none_or(|w| !Arc::ptr_eq(&w, &now)))
    }

    fn refresh_soon(&self) {
        if let Some(me) = self.me.upgrade() {
            self.p.work.spawn(async move { me.look().await }).detach();
        }
    }

    async fn look(&self) {
        match self.refresh().await {
            // What's approved downloads, and what isn't any more goes.
            Ok(true) if self.p.in_use.borrow().account.as_ref().is_some_and(|w| w.login.is_limited()) => {
                self.p.bus.sync(SyncAsk::All)
            }
            Ok(_) => {}
            Err(e) => log::info!("kids' lists not fetched: {e}"),
        }
    }

    // -- clean mode

    pub fn clean(&self) -> watch::Receiver<Clean> {
        self.clean.subscribe()
    }

    /// Turns clean mode on. Never seen the lists before, it fetches them first, as with none the whole queue would vanish. If
    /// that fails it stays off: false. `for_kids`: nobody pressed anything, a kid has joined.
    pub async fn clean_on(&self, for_kids: bool) -> bool {
        let Some(who) = self.p.in_use.borrow().account.clone().filter(|w| !w.login.is_limited()) else { return false };
        if self.is_clean(&who) {
            return true;
        }
        let known = self.for_their_kids().is_some();
        if !known && let Err(e) = self.refresh_of(&self.p.clients.of(&who)).await {
            log::info!("clean mode stays off: {e}");
            return false;
        }
        // Theirs, whoever's in use by now.
        self.p.prefs.set(Store::Device, &own(CLEAN, &who), Some("true"));
        self.p.prefs.set(Store::Device, &own(FOR_KIDS, &who), for_kids.then_some("true"));
        self.apply(&who);
        if known {
            self.refresh_soon();
        }
        true
    }

    pub fn clean_off(&self) {
        let Some(who) = self.p.in_use.borrow().account.clone() else { return };
        self.p.prefs.set(Store::Device, &own(CLEAN, &who), None);
        self.p.prefs.set(Store::Device, &own(FOR_KIDS, &who), None);
        self.apply(&who);
    }

    /// It's on because a kid joined, so it goes off when none are left.
    pub fn is_clean_for_kids(&self) -> bool {
        self.p.in_use.borrow().account.as_ref().is_some_and(|w| {
            self.is_clean(w) && self.p.prefs.get(Store::Device, &own(FOR_KIDS, w)).as_deref() == Some("true")
        })
    }

    /// A kid, or the guest, is in use, and there's nothing for them to play.
    pub fn nothing_approved(&self) -> bool {
        let playing = self.playing.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = self.p.in_use.borrow();
        now.account.as_ref().is_some_and(|who| {
            let rules = playing.rules.as_ref().filter(|_| playing.who.as_ref() == Some(who));
            who.login.is_limited() && rules.is_none_or(|r| r.lists().approved.is_empty())
        })
    }

    /// Not what may show here, which is [`Self::current`]: a grown-up's own lists as last fetched, clean mode or not, for what
    /// their kids may add to a queue here. None: never fetched, or it's a kid's login. The app never needs it.
    pub(crate) fn for_their_kids(&self) -> Option<Arc<KidRules>> {
        let who = self.p.in_use.borrow().now().cloned().filter(|w| !w.login.is_limited())?;
        if who.id().is_none() { self.of_visitor(&who) } else { self.load(&who) }
    }

    fn of_visitor(&self, who: &Who) -> Option<Arc<KidRules>> {
        lock(&self.visiting).as_ref().filter(|l| l.who == *who).map(|l| l.rules.clone())
    }

    /// Playing for a kid's login, or Home Assistant's, which is like one: what whoever joins may add, which is nothing till
    /// its lists have been fetched. The music it sent was checked before it came. None: anything goes.
    pub(crate) fn visiting(&self) -> Option<Arc<KidRules>> {
        let now = self.p.in_use.borrow().clone();
        let who = now.now().filter(|w| w.id().is_none() && w.login.is_limited())?;
        Some(self.of_visitor(who).unwrap_or_default())
    }

    /// What may show and be named here: the rules of whoever's in use, if they're a kid. None: a grown-up, who sees everything.
    pub fn current(&self) -> Option<Arc<KidRules>> {
        let who = self.p.in_use.borrow().account.clone().filter(|w| w.login.is_limited())?;
        Some(self.rules_of(&who).unwrap_or_default())
    }

    /// Brings [`Self::own`] up to date: a kid may join where there's no signal to fetch it.
    pub async fn keep_own(&self) -> Result<(), Error> {
        let who = self.p.in_use.borrow().now().cloned().filter(|w| !w.login.is_limited()).ok_or(Error::Limited)?;
        self.refresh_of(&self.p.clients.of(&who)).await.map(drop)
    }

    /// From memory, or the disk the first time.
    fn load(&self, who: &Who) -> Option<Arc<KidRules>> {
        if let Some(rules) = self.rules_of(who) {
            return Some(rules);
        }
        let rules = Arc::new(KidRules::new(self.read(who)?));
        let mut loaded = lock(&self.loaded);
        if self.p.in_use.borrow().account.as_ref() == Some(who) && loaded.as_ref().is_none_or(|l| l.who != *who) {
            *loaded = Some(Loaded { who: who.clone(), rules: rules.clone() });
        }
        Some(rules)
    }

    // -- a grown-up setting up

    /// Whether whoever's in use looks after the server, and so can have accounts made. None if it can't say.
    pub async fn is_admin(&self) -> Option<bool> {
        let who = self.p.in_use.borrow().account.clone()?;
        let user = self.p.clients.of(&who).strict.user(&who.login.username).await.ok()?;
        Some(user.admin_role)
    }

    /// Adds `name` under whoever's in use, a grown-up, as their kid or their guest account. Nothing's kept unless the login
    /// works and isn't an admin's.
    pub async fn add(&self, name: &str, guest: bool, how: How) -> Result<Added, NotAdded> {
        let me = self.p.in_use.borrow().account.clone().filter(|w| !w.login.is_limited());
        let (Some(me), Some(accounts)) = (me, lock(&self.accounts).upgrade()) else { return Err(NotAdded::Left) };
        let (Some(id), name) = (me.id(), name.trim()) else { return Err(NotAdded::Left) };
        if same_user(name, &me.login.username) {
            return Err(NotAdded::Yourself);
        }
        let mine = self.p.clients.of(&me);
        let (username, password, made) = match how {
            How::Has(password) => (name.to_owned(), password, None),
            How::Make { take_over } => {
                let password = new_password();
                let username = make_login(&mine, name, &password, take_over).await?;
                (username, password.clone(), Some(password))
            }
        };
        let kid_of = Some(me.login.username.clone());
        let login = Login { url: me.login.url.clone(), username, password, kid_of, guest };
        let trying = Who::trying(login.clone());
        let tried = self.p.clients.of(&trying);
        let checked = async {
            tried.strict.ping().await.map_err(|error| NotAdded::Refused { error, made: made.clone() })?;
            match tried.strict.user(&login.username).await {
                Ok(user) if user.admin_role => Err(NotAdded::Admin(login.username.clone())),
                Ok(_) => Ok(()),
                Err(error) => Err(NotAdded::Unchecked { error, made }),
            }
        }
        .await;
        self.p.clients.forget(&trying);
        checked?;
        if !accounts.save_kid(id, login).await {
            return Err(NotAdded::Left);
        }
        // Without them there's nothing to approve songs with. The kid stays, all the same.
        let lists = self.ensure_lists(&mine).await;
        if let Err(e) = self.p.library.refresh_playlists().await {
            log::info!("listing not fetched: {e}");
        }
        Ok(Added { lists, unlocked: !accounts.watch().borrow().account(id).is_some_and(|a| a.locked) })
    }

    /// Makes sure the three lists are there under `client`'s own login, and public, or no kid could read them. Only what two
    /// listings in a row haven't got is made.
    pub(crate) async fn ensure_lists(&self, client: &Client) -> Result<(), Error> {
        let me = &client.who().login.username;
        let mine = async || -> Result<Vec<Playlist>, Error> {
            let all = client.strict.playlists().await?.into_inner();
            Ok(all.into_iter().filter(|p| NAMES.iter().any(|n| trusted(p, n, me))).collect())
        };
        let lacks = |all: &[Playlist], name: &str| !all.iter().any(|p| p.name.trim() == name);
        let first = mine().await?;
        let public = PlaylistChange { public: Some(true), ..PlaylistChange::default() };
        if NAMES.iter().any(|n| lacks(&first, n)) {
            let again = mine().await?;
            for name in NAMES.iter().filter(|n| lacks(&first, n) && lacks(&again, n)) {
                let made = client.strict.create_playlist(name, &[]).await?;
                let id = made.ok_or(Error::Incomplete("no id for a new playlist"))?.id;
                client.strict.update_playlist(&id, &public).await?;
            }
        }
        for p in first.iter().filter(|p| !p.public) {
            client.strict.update_playlist(&p.id, &public).await?;
        }
        Ok(())
    }
}

/// Makes an ordinary user, or gives the one there is a new password. How the server spells the name.
async fn make_login(client: &Client, name: &str, password: &Secret, take_over: bool) -> Result<String, NotAdded> {
    let made = async {
        let native = client.native()?;
        let there = native.user(name).await?;
        match &there {
            None => native.create_user(name, password).await?,
            Some(user) if user.is_admin => return Ok(Err(NotAdded::Admin(user.username.clone()))),
            Some(_) if !take_over => return Ok(Err(NotAdded::Exists)),
            Some(user) => native.set_password(user, password).await?,
        }
        Ok(Ok(there.map_or_else(|| name.to_owned(), |u| u.username)))
    };
    made.await.unwrap_or_else(|e| Err(NotAdded::NotMade(e)))
}

/// One nobody needs to know: it's kept here, and signs their other devices in.
fn new_password() -> Secret {
    let mut bytes = [0; 24];
    getrandom::fill(&mut bytes).expect("the system's random numbers");
    Secret::new(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

/// `who`'s lists, or the same as `saved` when the listing says they haven't changed: they can be megabytes.
async fn fetch(client: &Client, listing: &[Playlist], saved: Option<&KidLists>) -> Result<KidLists, Error> {
    let owner = owner(client.who());
    let theirs = |name: &str| -> Vec<&Playlist> {
        listing.iter().filter(|p| owner.is_some_and(|o| trusted(p, name, o))).collect()
    };
    let all = NAMES.map(theirs);
    let version =
        |p: &&Playlist| (p.id.clone(), format!("{}|{}", p.changed.as_deref().unwrap_or("null"), p.song_count));
    let versions: std::collections::BTreeMap<_, _> = all.iter().flatten().map(version).collect();
    if let Some(saved) = saved.filter(|s| s.versions == versions) {
        return Ok(saved.clone());
    }
    let mut lists = KidLists { playlist_ids: versions.keys().cloned().collect(), versions, ..KidLists::default() };
    let [approved, titles, art] = &all;
    for (from, to) in [(approved, &mut lists.approved), (titles, &mut lists.titles), (art, &mut lists.art)] {
        let mut seen = std::collections::HashSet::new();
        for p in from {
            let whole = client.strict.playlist(&p.id).await?;
            if whole.entry.len() != whole.song_count as usize {
                return Err(Error::Incomplete("kids' list cut short"));
            }
            to.extend(whole.entry.iter().map(KidSong::from).filter(|s| seen.insert(s.id.clone())));
        }
    }
    Ok(lists)
}

impl Theirs for Kids {
    /// Before the queue's back, and before a page can ask: what was last seen counts at once.
    fn arrive(&self, who: &Who) {
        lock(&self.gone).remove(&prefix(who));
        self.load(who);
        self.apply(who);
        // Whatever's come of it since.
        self.refresh_soon();
    }

    fn forget(&self, id: &AccountId) -> Boxed<'_, ()> {
        self.p.prefs.set(Store::Device, &own_by_id(CLEAN, id), None);
        self.p.prefs.set(Store::Device, &own_by_id(FOR_KIDS, id), None);
        lock(&self.loaded).take_if(|l| l.who.id() == Some(id));
        let (dir, key, gone) = (self.p.dir.clone(), id.key(), self.gone.clone());
        Box::pin(self.p.work.blocking(move || {
            let mut gone = lock(&gone);
            gone.insert(key.clone());
            for file in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                if file.file_name().to_string_lossy().starts_with(&key) {
                    _ = std::fs::remove_file(file.path());
                }
            }
        }))
    }
}

/// Weak, as it has the bus.
struct Follow(Weak<Kids>);

impl Hook for Follow {
    /// Theirs are announced only to whoever's list it is, so a kid's stream may never hear.
    fn playlists(&self, ids: &[String]) {
        let Some(kids) = self.0.upgrade() else { return };
        let mine =
            lock(&kids.loaded).as_ref().is_some_and(|l| l.rules.lists().playlist_ids.iter().any(|p| ids.contains(p)));
        if mine {
            kids.refresh_soon();
        }
    }

    /// Which is why they're asked for as well.
    fn every_minute(&self) -> Boxed<'_, ()> {
        Box::pin(async {
            if let Some(kids) = self.0.upgrade() {
                kids.look().await;
            }
        })
    }

    fn after_sync<'a>(&'a self, client: &'a Arc<Client>, now: bool) -> Boxed<'a, ()> {
        Box::pin(async move {
            let Some(kids) = self.0.upgrade().filter(|_| now) else { return };
            let accounts = lock(&kids.accounts).upgrade();
            let Some((id, accounts)) = client.who().id().zip(accounts) else { return };
            if accounts.with(id).iter().any(|a| !a.guest)
                && let Err(e) = kids.keep_own().await
            {
                log::info!("the songs approved for kids not fetched: {e}");
            }
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;
