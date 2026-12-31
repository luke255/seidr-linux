//! Settings that follow a person to their other devices, in the comments of their two hidden playlists: what's in them and
//! who wins is `seidr_core::synced`. Android's `SettingsSync.kt`.
//!
//! The settings stay where they are ([`local`] reads them, [`take`] writes them). This compares them with the copy of the
//! lists it last saw, kept beside them with changes not sent yet, so nothing that sets one has to know about it, and what's
//! set offline goes up later. The server's side arrives with every playlist listing.
//!
//! **To sync something more**, add it to [`SWITCHES`] or [`WORDS`], or to [`local`], [`take`] and [`is_ours`]. What's about this
//! computer doesn't belong here, and nothing secret does: an admin can read everybody's playlists. (What an account's
//! devices know each other by, [`OwnSecret`], is worth nothing without the password.)
//!
//! **What's kept, compared and taken is one transaction** ([`Synced::bring`]). Half of it done would look like something
//! chosen here just now, and be sent to every device.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use rusqlite::{OptionalExtension, Transaction, params};
use seidr_core::connect::json::Value;
use seidr_core::faces::key as same_name;
use seidr_core::featured::{self, Season};
use seidr_core::server::model::Playlist;
use seidr_core::server::{AccountId, Error, PlaylistChange};
use seidr_core::synced::devices;
use seidr_core::synced::secret::{self, OwnSecret};
use seidr_core::synced::{
    Comment, Doc, List, PICTURE, PLAYED, Set, Setting, THEME, VERSION, changes, from_newer, merge, note, plays,
    plays_value, read,
};
use tokio::sync::watch;
use tokio::time::timeout;

use crate::accounts::{Accounts, Theirs};
use crate::bus::{Bus, Hook};
use crate::choices::{self, Choices};
use crate::clock::now_ms;
use crate::connect::random;
use crate::db::{Db, Prefs, Store, own_by_id};
use crate::engine::Pace;
use crate::library::{self, Library, Plays};
use crate::server::{Client, Clients};
use crate::session::{InUse, Who};
use crate::status::ServerStatus;
use crate::{Boxed, Task, Worker, lock};

/// `theme`, as `theme_here`: this computer keeps a colour of its own for them.
const THEME_HERE: &str = "theme_here";
const ADVANCED: &str = "advanced_settings";
/// The years of the Wrapped!s they've watched, as JSON.
const WATCHED: &str = "wrapped_seen";

/// True or false: the synced name, the one here, and whether that says the opposite.
const SWITCHES: [(&str, &str, bool); 7] = [
    ("library_grid", choices::GRID, false),
    ("share_listening", crate::scrobbles::SHARES, false),
    ("others_private_playlists", library::OTHERS_PRIVATE, false),
    ("hide_kids_playlists", library::KIDS, true),
    ("hide_bad_playlists", library::BAD, true),
    ("lyrics_lookup", choices::LYRICS, false),
    (ADVANCED, ADVANCED, false),
];
/// Text, by the same name here.
const WORDS: [&str; 5] = [THEME, choices::PLAYLISTS, choices::ALBUMS, choices::ARTISTS, choices::SONGS];
/// Then a playlist's id: how it shows its songs.
const SORT: &str = "sort.";
/// Then a built-in playlist's key.
const STAR: &str = "star.";
/// Then a year.
const WRAPPED: &str = "wrapped.";
/// What they say of `core::featured`'s things, by their synced names, as JSON. Not there: nothing's been kept yet, not even that there's
/// nothing.
pub(crate) const FEATURED: &str = "featured";

/// How long signing out waits for the server to have what they chose last.
const LAST: Duration = Duration::from_secs(2);
/// Someone trying out colours has finished.
const SETTLE: Duration = Duration::from_millis(1500);
/// For their devices on the same Wi-Fi.
const SOON: Duration = Duration::from_millis(300);

/// When a server that loses the lists it's given lost the one with [`OwnSecret`] in it, or 1 if it wouldn't have it.
const CANT: &str = "connect_cant";
/// Then it's asked again.
const CANT_MS: i64 = 24 * 60 * 60_000;
/// When the server first wouldn't have it without saying why.
const VAGUE: &str = "connect_vague";
/// Long enough for whatever kept the server busy to be over.
const VAGUE_MS: i64 = 10 * 60_000;

const LISTS: [List; 2] = [List::Profile, List::Settings];

/// Each list's title, and its comment with just the current version (`connect::Message::Synced`).
pub type Said = BTreeMap<String, String>;

pub(crate) struct Parts {
    pub db: Db,
    pub prefs: Prefs,
    pub clients: Arc<Clients>,
    pub in_use: watch::Receiver<InUse>,
    pub choices: Arc<Choices>,
    pub library: Arc<Library>,
    pub plays: Arc<Plays>,
    pub status: Arc<ServerStatus>,
    pub bus: Arc<Bus>,
    pub work: Worker,
    pub pace: Pace,
}

pub struct Synced {
    p: Parts,
    accounts: OnceLock<Weak<Accounts>>,
    /// Who's changing an account's lists. A picture does too, so it takes this as well.
    turns: Mutex<HashMap<AccountId, Arc<tokio::sync::Mutex<()>>>>,
    /// Something here may not be on the server.
    touched: watch::Sender<u32>,
    /// Something was taken from another device.
    news: watch::Sender<u32>,
    /// For the devices nearby, and what they last heard from here or said.
    say: watch::Sender<Option<(AccountId, Said)>>,
    told: Mutex<Option<(AccountId, [Set; 2])>>,
    /// This device, by its Connect id and its key's fingerprint, once that's known.
    device: Mutex<Option<(String, String)>>,
    /// What [`Synced::secret`] says may have changed.
    secrets: watch::Sender<u32>,
    /// The lists written since the start. One that then has nothing to read is on a server that keeps no comments (LMS).
    wrote: Mutex<HashSet<String>>,
    /// What each list said when it was last found without something from here. Once for each: a server that keeps less than
    /// it's given isn't asked forever.
    short: Mutex<HashMap<String, Set>>,
    me: Weak<Synced>,
}

/// An account's turn, for as long as it's held.
pub(crate) type Turn = tokio::sync::OwnedMutexGuard<()>;

/// A list's settings, here and elsewhere put together.
struct Both {
    set: Set,
    /// Something here was changed to match.
    took: bool,
}

impl Synced {
    pub(crate) fn new(p: Parts) -> Arc<Synced> {
        Arc::new_cyclic(|me| Synced {
            p,
            accounts: OnceLock::new(),
            turns: Mutex::default(),
            touched: watch::Sender::default(),
            news: watch::Sender::default(),
            say: watch::Sender::default(),
            told: Mutex::default(),
            device: Mutex::default(),
            secrets: watch::Sender::default(),
            wrote: Mutex::default(),
            short: Mutex::default(),
            me: me.clone(),
        })
    }

    pub(crate) fn start(self: &Arc<Self>, accounts: &Arc<Accounts>) -> [Task<()>; 2] {
        let _ = self.accounts.set(Arc::downgrade(accounts));
        accounts.join(self.clone());
        self.p.bus.hook(self.clone());
        let (me, mut status) = (self.clone(), self.p.status.watch());
        let back = async move {
            let mut returns = status.borrow_and_update().returns;
            while status.changed().await.is_ok() {
                let now = status.borrow_and_update().returns;
                if std::mem::replace(&mut returns, now) != now {
                    me.touch();
                }
            }
        };
        [self.p.work.spawn(self.clone().send()), self.p.work.spawn(back)]
    }

    /// Something of somebody's was changed by another device: their colour, say, or Advanced settings. Or here, a Wrapped!
    /// they've watched now.
    pub fn news(&self) -> watch::Receiver<u32> {
        self.news.subscribe()
    }

    /// What this person's other devices nearby should hear at once, over Connect: each change, and only changes. The
    /// server's copy is for the rest, and for later.
    pub fn to_say(&self) -> watch::Receiver<Option<(AccountId, Said)>> {
        self.say.subscribe()
    }

    /// What this device is known by, for everyone who's signed in on it to vouch for.
    pub(crate) fn is_on(&self, device: &str, fingerprint: String) {
        let now = Some((device.to_owned(), fingerprint));
        if std::mem::replace(&mut *lock(&self.device), now.clone()) != now {
            self.touch();
        }
    }

    /// The key of one of an account's own devices, by its Connect id, as their list has it: only they can write there.
    pub(crate) fn device_key(&self, id: &AccountId, device: &str) -> Option<String> {
        devices::read(&self.known(id, List::Profile), now_ms()).remove(device)
    }

    fn known(&self, id: &AccountId, list: List) -> Set {
        let kept = self.p.prefs.get(Store::Portable, &own_by_id(copy_name(list), id));
        kept.as_deref().and_then(Comment::parse).map(|c| c.now.set).unwrap_or_default()
    }

    /// `who` has signed out here: this is no longer one of their devices. If the server can't be told, that lapses by itself.
    async fn take_back(&self, who: &Who) -> Result<(), Error> {
        let (Some(id), Some((device, _))) = (who.id(), lock(&self.device).clone()) else { return Ok(()) };
        // Signed in again meanwhile, it's back with the next sync.
        let _turn = self.turn_of(id).lock_owned().await;
        let client = self.p.clients.of(who);
        let all = client.strict.playlists().await?.into_inner();
        for there in mine(&all, &client, List::Profile) {
            let was = there.comment.as_deref().filter(|c| !from_newer(c)).and_then(Comment::parse);
            let Some(was) = was else { continue };
            if let Some(set) = devices::take_back(&was.now.set, &device, now_ms()) {
                self.send_comment(&client, List::Profile, Some(there), Some(&was), set).await?;
            }
        }
        Ok(())
    }

    /// What an account's devices know each other by, over and above the password.
    pub(crate) fn secret(&self, id: &AccountId, guest: bool) -> OwnSecret {
        OwnSecret::of(guest, &self.known(id, List::Settings), self.cant_since(id) > 0)
    }

    /// Changes when somebody's [`Synced::secret`] may have.
    pub(crate) fn secrets(&self) -> watch::Receiver<u32> {
        self.secrets.subscribe()
    }

    fn cant_since(&self, id: &AccountId) -> i64 {
        self.p.prefs.get(Store::Device, &own_by_id(CANT, id)).and_then(|at| at.parse().ok()).unwrap_or(0)
    }

    /// The server can't keep a secret, as it has shown (`at`) or said (1).
    fn cant_keep(&self, id: &AccountId, at: i64) {
        log::info!("this server can't keep what an account's devices know each other by");
        self.p.prefs.set_quietly(Store::Device, &own_by_id(CANT, id), Some(&at.to_string()));
        self.secrets.send_modify(|n| *n = n.wrapping_add(1));
    }

    fn touch(&self) {
        self.touched.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Whoever's in use, if theirs are synced. The guest account is whoever's visiting.
    fn now(&self) -> Option<Who> {
        self.p.in_use.borrow().now().filter(|w| w.id().is_some() && !w.login.guest).cloned()
    }

    fn turn_of(&self, id: &AccountId) -> Arc<tokio::sync::Mutex<()>> {
        lock(&self.turns).entry(id.clone()).or_default().clone()
    }

    /// None once they've signed out: it's nobody's then, and must stay gone.
    pub(crate) async fn turn(&self, id: &AccountId) -> Option<Turn> {
        let turn = self.turn_of(id).lock_owned().await;
        let accounts = self.accounts.get().and_then(Weak::upgrade)?;
        accounts.account(id).map(|_| turn)
    }

    /// Once `id` has signed out. Signing out waits for whatever has its [`Turn`], and a server that doesn't answer isn't to
    /// keep them: what's asked as them ends then, if need be.
    pub(crate) async fn gone(&self, id: &AccountId) {
        let now = self.accounts.get().and_then(Weak::upgrade).map(|a| a.watch());
        if let Some(mut now) = now {
            _ = now.wait_for(|n| n.account(id).is_none()).await;
        }
    }

    /// Follows what's chosen here: tells the devices nearby soon, and the server once it's settled.
    async fn send(self: Arc<Self>) {
        let (mut prefs, mut plays, mut touched) =
            (self.p.prefs.touched(), self.p.plays.watch(), self.touched.subscribe());
        let mut in_use = self.p.in_use.clone();
        // Never fails: this holds what sends all four.
        let mut change = async || {
            tokio::select! {
                _ = prefs.changed() => {}
                _ = plays.changed() => {}
                _ = touched.changed() => {}
                _ = in_use.changed() => {}
            }
        };
        loop {
            change().await;
            loop {
                if timeout(self.p.pace.of(SOON), change()).await.is_ok() {
                    continue;
                }
                self.tell().await;
                if timeout(self.p.pace.of(SETTLE - SOON), change()).await.is_err() {
                    break;
                }
            }
            if let Some(who) = self.now() {
                self.sync_if_unsent(&who).await;
            }
        }
    }

    async fn tell(&self) {
        let Some(id) = self.now().and_then(|w| w.id().cloned()) else { return };
        let Some(_turn) = self.turn(&id).await else { return };
        let now = match (self.bring(&id, List::Profile, None), self.bring(&id, List::Settings, None)) {
            (Ok(profile), Ok(settings)) => [profile.set, settings.set],
            (Err(e), _) | (_, Err(e)) => return log::warn!("the settings can't be read: {e}"),
        };
        let was = lock(&self.told).replace((id.clone(), now.clone()));
        // Nothing new to say on starting, or on somebody else arriving.
        if was.is_some_and(|(who, was)| who == id && was != now) {
            let said = LISTS.into_iter().zip(now).filter(|(_, set)| !set.is_empty());
            let said = said.map(|(list, set)| (list.title().to_owned(), written(set))).collect();
            self.say.send_replace(Some((id, said)));
        }
    }

    /// From another device of whoever's in use, over the Wi-Fi.
    pub async fn heard(&self, said: &Said) {
        let Some(id) = self.now().and_then(|w| w.id().cloned()) else { return };
        let Some(_turn) = self.turn(&id).await else { return };
        let mut now: [Set; 2] = Default::default();
        let mut took = false;
        for (now, list) in now.iter_mut().zip(LISTS) {
            let comment = said.get(list.title()).filter(|c| !from_newer(c));
            let theirs = comment.map(|c| read(list, Some(c)));
            let both = match self.bring(&id, list, theirs.as_ref()) {
                Ok(both) => both,
                Err(e) => return log::warn!("settings heard nearby aren't kept: {e}"),
            };
            took |= both.took;
            // The other one is telling the server, unless there's more to say than it knows.
            if theirs.as_ref() == Some(&both.set) {
                self.sent(&id, list, &both.set);
            }
            *now = both.set;
        }
        // They needn't be told that again.
        lock(&self.told).replace((id, now));
        self.show(took);
        self.touch();
    }

    // -- this device's copy

    /// The copy of `list` with what's been chosen here since, those with their time from now, so a later one elsewhere still
    /// wins; and with `theirs`, whose newer ones are taken. Only during the account's turn.
    fn bring(&self, id: &AccountId, list: List, theirs: Option<&Set>) -> rusqlite::Result<Both> {
        let (mut another, mut seeded) = (false, false);
        let device = lock(&self.device).clone().filter(|_| list == List::Profile);
        let both = self.p.db.with(|c| {
            let tx = c.transaction()?;
            let kept = pref(&tx, Store::Portable, &own_by_id(copy_name(list), id))?;
            let known = kept.as_deref().and_then(Comment::parse).map(|c| c.now.set);
            seeded = seed(&tx, id)?;
            let have = local(&tx, id)?;
            let here = pref(&tx, Store::Device, &own_by_id(THEME_HERE, id))?.as_deref() == Some("true");
            let ours = |name: &str| is_ours(list, name) && !(here && name == THEME);
            let first = known.is_none();
            let secret = known.as_ref().and_then(secret::read);
            let mut now = note(&known.unwrap_or_default(), &have, ours, now_ms(), first);
            if let Some((device, fingerprint)) = &device {
                now = devices::put(&now, device, fingerprint, now_ms());
            }
            let (set, took) = match theirs {
                None => (now, false),
                Some(theirs) => {
                    let both = merge(theirs, &now);
                    let changes = changes(&have, &both, ours);
                    if !changes.is_empty() {
                        log::info!("from another device: {}", changes.keys().cloned().collect::<Vec<_>>().join(", "));
                    }
                    let took = take(&tx, id, &changes)?;
                    (both, took)
                }
            };
            let copy = written(set.clone());
            if kept.as_ref() != Some(&copy) {
                put(&tx, Store::Portable, &own_by_id(copy_name(list), id), Some(&copy))?;
            }
            tx.commit()?;
            another = list == List::Settings && secret::read(&set) != secret;
            Ok(Both { set, took })
        });
        if another {
            self.secrets.send_modify(|n| *n = n.wrapping_add(1));
        }
        self.show(seeded);
        both
    }

    /// Whoever's in use sees what was taken.
    fn show(&self, took: bool) {
        if took {
            self.p.choices.look();
            self.p.library.look_again_at_own();
            self.p.plays.look();
            self.news.send_modify(|n| *n = n.wrapping_add(1));
        }
    }

    fn sent(&self, id: &AccountId, list: List, set: &Set) {
        self.p.prefs.set_quietly(Store::Portable, &own_by_id(sent_name(list), id), Some(&written(set.clone())));
    }

    async fn sync_if_unsent(&self, who: &Who) {
        let Some(id) = who.id().filter(|_| !who.login.guest) else { return };
        let Some(turn) = self.turn(id).await else { return };
        let unsent = LISTS.into_iter().any(|list| {
            let now = self.bring(id, list, None).map(|b| b.set);
            let sent = self.p.prefs.get(Store::Portable, &own_by_id(sent_name(list), id));
            now.is_ok_and(|set| !set.is_empty() && sent != Some(written(set)))
        });
        let unsent = unsent || self.secret(id, false) == OwnSecret::Unknown;
        drop(turn);
        if unsent {
            self.sync(who).await;
        }
    }

    // -- the server's

    /// Brings `who`'s, here and on the server, together. What couldn't be sent waits for the next time.
    pub async fn sync(&self, who: &Who) {
        let Some(id) = who.id().filter(|_| !who.login.guest) else { return };
        let Some(_turn) = self.turn(id).await else { return };
        let client = self.p.clients.of(who);
        let late = async {
            self.gone(id).await;
            // What they chose last may be on its way.
            tokio::time::sleep(LAST).await;
        };
        tokio::select! {
            done = self.exchange(&client, id) => if let Err(e) = done {
                log::info!("settings not synced: {e}");
            },
            () = late => log::info!("settings not synced: they've signed out"),
        }
    }

    async fn exchange(&self, client: &Client, id: &AccountId) -> Result<(), Error> {
        let all = client.strict.playlists().await?.into_inner();
        let [profile, settings] = LISTS.map(|list| self.exchange_one(client, id, list, mine(&all, client, list)));
        // One that fails doesn't keep the other.
        let (profile, settings) = (profile.await, settings.await);
        profile.and(settings)
    }

    async fn exchange_one(
        &self,
        client: &Client,
        id: &AccountId,
        list: List,
        found: Vec<&Playlist>,
    ) -> Result<(), Error> {
        if found.iter().any(|p| p.comment.as_deref().is_some_and(from_newer)) {
            log::info!("{} is from a newer version", list.title());
            return Ok(());
        }
        // Two devices may each have made one: they're put together in the oldest.
        for extra in found.iter().skip(1) {
            let theirs = read(list, extra.comment.as_deref());
            let both = self.bring(id, list, Some(&theirs)).map_err(cant)?;
            self.show(both.took);
        }
        self.write(client, id, list, found.first().copied()).await?;
        // A profile can be the one with the picture, so those stay. So does one that couldn't be read.
        let taken =
            |p: &Playlist| p.comment.as_deref().is_none_or(|c| c.trim().is_empty() || Comment::parse(c).is_some());
        for extra in found.iter().skip(1).filter(|p| list == List::Settings && taken(p)) {
            client.strict.delete_playlist(&extra.id).await?;
        }
        Ok(())
    }

    async fn write(&self, client: &Client, id: &AccountId, list: List, there: Option<&Playlist>) -> Result<(), Error> {
        let theirs = there.map(|p| read(list, p.comment.as_deref()));
        let both = self.bring(id, list, theirs.as_ref()).map_err(cant)?;
        self.show(both.took);
        let was = there.and_then(|p| p.comment.as_deref()).and_then(Comment::parse);
        let now = now_ms();
        // Only here, where the server has just shown there's none: made with no signal, each device would have its own.
        // (One that loses the lists it's given isn't asked to make another every time.)
        let making = list == List::Settings
            && secret::read(&both.set).is_none()
            && (there.is_some() || !(0..CANT_MS).contains(&now.saturating_sub(self.cant_since(id))));
        let set = if making { secret::make(&both.set, &random(), now) } else { both.set.clone() };
        let same = was.as_ref().is_some_and(|w| w.now.set == set);
        // Never chose anything: no list is made for that.
        if set.is_empty() {
            return Ok(());
        }
        // A profile from before there were settings may not be public.
        let done = same && there.is_some_and(|p| p.public == list.public());
        there.into_iter().for_each(|p| self.seen(p));
        let lost = there.is_some_and(|p| lock(&self.wrote).contains(&p.id));
        if done || lost {
            // Written, and it has nothing to show for it.
            if making {
                self.cant_keep(id, now);
            }
            self.sent(id, list, &both.set);
            return Ok(());
        }
        let to = match self.send_comment(client, list, there, was.as_ref(), set.clone()).await {
            Ok(to) => to,
            Err(e) => {
                if making && self.refuses(id, &e, now) {
                    self.cant_keep(id, 1);
                }
                return Err(e);
            }
        };
        if !making {
            self.sent(id, list, &set);
            return Ok(());
        }
        self.p.prefs.set_quietly(Store::Device, &own_by_id(VAGUE, id), None);
        // Used only once it's been seen there: another device may have made one in the same moment, or the server dropped it.
        let there = client.strict.playlist(&to).await?.into_inner();
        let kept = there.comment.as_deref().filter(|c| !from_newer(c));
        let both = self.bring(id, list, Some(&read(list, kept))).map_err(cant)?;
        self.show(both.took);
        if secret::read(&both.set).is_none() {
            self.cant_keep(id, now);
        }
        self.sent(id, list, &both.set);
        Ok(())
    }

    /// Whether `e` is the server's own answer that it can't keep a secret. One that only says something went wrong may be a
    /// busy moment, and counts once it's been the same for a while.
    fn refuses(&self, id: &AccountId, e: &Error, now: i64) -> bool {
        if !matches!(e, Error::Refused { code: 0, .. }) {
            return refuses(e);
        }
        let first = own_by_id(VAGUE, id);
        let before = self.p.prefs.get(Store::Device, &first).and_then(|at| at.parse().ok()).filter(|at| *at <= now);
        if before.is_none() {
            self.p.prefs.set_quietly(Store::Device, &first, Some(&now.to_string()));
        }
        before.is_some_and(|at: i64| now.saturating_sub(at) >= VAGUE_MS)
    }

    /// A server that keeps comments shows what was written; one emptied after that is written again.
    fn seen(&self, p: &Playlist) {
        if p.comment.as_deref().is_some_and(|c| !c.trim().is_empty()) {
            lock(&self.wrote).remove(&p.id);
        }
    }

    /// Whether a list without something from here should be written again: another device wrote over it, or emptied it.
    fn misses(&self, p: &Playlist, theirs: Set) -> bool {
        !lock(&self.wrote).contains(&p.id) && lock(&self.short).insert(p.id.clone(), theirs.clone()) != Some(theirs)
    }

    async fn send_comment(
        &self,
        client: &Client,
        list: List,
        there: Option<&Playlist>,
        was: Option<&Comment>,
        set: Set,
    ) -> Result<String, Error> {
        let to = match there {
            Some(p) => p.id.clone(),
            None => {
                let made = client.strict.create_playlist(list.title(), &[]).await?;
                made.ok_or(Error::Incomplete("no id"))?.id
            }
        };
        let comment = Some(Comment::next(was, set, now_ms()).write());
        let change = PlaylistChange { comment, public: Some(list.public()), ..PlaylistChange::default() };
        if let Err(e) = client.strict.update_playlist(&to, &change).await {
            // An empty profile stands for a picture.
            if there.is_none()
                && let Err(e) = client.strict.delete_playlist(&to).await
            {
                log::info!("an empty {} is left: {e}", list.title());
            }
            return Err(e);
        }
        lock(&self.wrote).insert(to.clone());
        client.strict.ring(&to).await;
        Ok(to)
    }

    /// Writes in `profile`, the list of whoever `client` is, whether it has a picture, leaving the rest as it is. During
    /// their turn.
    pub(crate) async fn say_picture(
        &self,
        client: &Client,
        _turn: &Turn,
        profile: &str,
        has: bool,
    ) -> Result<(), Error> {
        let Some(id) = client.who().id() else { return Ok(()) };
        // As it is now: sending the picture may have taken a while.
        let all = client.strict.playlists().await?.into_inner();
        let there = all.iter().find(|p| p.id == profile).ok_or(Error::Incomplete("the profile"))?;
        let comment = there.comment.as_deref();
        if comment.is_some_and(from_newer) {
            log::info!("the profile is from a newer version");
            return Ok(());
        }
        let both = self.bring(id, List::Profile, Some(&read(List::Profile, comment))).map_err(cant)?;
        self.show(both.took);
        let mut set = both.set;
        let past = set.get(PICTURE).map_or(0, |p| p.at).saturating_add(1);
        set.insert(PICTURE.into(), Setting::new(Value::bool(has), now_ms().max(past)));
        let was = comment.and_then(Comment::parse);
        self.send_comment(client, List::Profile, Some(there), was.as_ref(), set.clone()).await?;
        // Only now: one that failed mustn't be said later.
        self.bring(id, List::Profile, Some(&set)).map_err(cant)?;
        self.sent(id, List::Profile, &set);
        Ok(())
    }

    /// Another device's change comes in with the listing, whatever asked for that.
    async fn listed(&self, who: &Who, all: &[Playlist]) {
        let Some(id) = who.id().filter(|_| !who.login.guest) else { return };
        let client = self.p.clients.of(who);
        let lists = LISTS.map(|list| (list, mine(all, &client, list)));
        if lists.iter().all(|(_, found)| found.is_empty()) {
            return;
        }
        let Some(_turn) = self.turn(id).await else { return };
        for (list, found) in lists {
            found.iter().for_each(|p| self.seen(p));
            let readable = found.iter().filter(|p| !p.comment.as_deref().is_some_and(from_newer));
            for p in readable {
                let theirs = read(list, p.comment.as_deref());
                match self.bring(id, list, Some(&theirs)) {
                    Ok(both) => {
                        self.show(both.took);
                        if found.len() == 1 && both.set == theirs {
                            self.sent(id, list, &both.set);
                            lock(&self.short).remove(&p.id);
                        } else if found.len() == 1 && self.misses(p, theirs) {
                            self.p.prefs.set_quietly(Store::Portable, &own_by_id(sent_name(list), id), None);
                        }
                    }
                    Err(e) => log::warn!("settings from another device aren't kept: {e}"),
                }
            }
        }
        // There may be more here than it had.
        self.touch();
    }

    // -- only on this device

    /// Whether this computer keeps a colour of its own for them, rather than the one they have everywhere.
    pub fn theme_here(&self, id: &AccountId) -> bool {
        self.p.prefs.get(Store::Device, &own_by_id(THEME_HERE, id)).as_deref() == Some("true")
    }

    /// Off again, they get back the one they have everywhere, if there is one.
    pub async fn set_theme_here(&self, id: &AccountId, here: bool) {
        let Some(_turn) = self.turn(id).await else { return };
        // While it still counts.
        let all = self.bring(id, List::Profile, None);
        let everywhere = all.as_ref().ok().and_then(|b| b.set.get(THEME)).map(|t| t.value.clone());
        let done = self.p.db.with(|c| {
            let tx = c.transaction()?;
            if let Some(theme) = everywhere.filter(|_| !here) {
                take(&tx, id, &[(THEME.to_owned(), Some(theme).filter(|t| !t.is_null()))].into())?;
            }
            put(&tx, Store::Device, &own_by_id(THEME_HERE, id), here.then_some("true"))?;
            tx.commit()
        });
        if let Err(e) = done {
            log::warn!("can't save where the colour's for: {e}");
        }
        self.show(true);
        self.touch();
    }

    /// It, if they have one.
    pub(crate) fn colour_here(&self, id: &AccountId) -> Option<String> {
        let theme = self.p.prefs.get(Store::Portable, &own_by_id(THEME, id));
        self.theme_here(id).then(|| theme.unwrap_or_else(|| "system".into()))
    }

    // -- in a file

    /// Theirs. What's still the default is in it too, so that restoring goes back to that.
    pub(crate) async fn to_keep(&self, id: &AccountId) -> Option<Set> {
        let _turn = self.turn(id).await?;
        let names = SWITCHES.iter().map(|(name, ..)| *name).chain(WORDS);
        let mut all: Set = names.map(|name| (name.to_owned(), Setting::new(Value::NULL, 0))).collect();
        for list in LISTS {
            all.extend(self.bring(id, list, None).inspect_err(|e| log::warn!("can't be kept: {e}")).ok()?.set);
        }
        Some(all)
    }

    /// `changes`, from a file, are their choices now: they go to their other devices as any would. `colour` is one only for this
    /// computer; null: it had none of its own. None: that isn't said.
    pub(crate) async fn restore(
        &self,
        id: &AccountId,
        mut changes: BTreeMap<String, Option<Value<'static>>>,
        colour: Option<&Value<'static>>,
    ) -> bool {
        let Some(_turn) = self.turn(id).await else { return false };
        // So what an older version kept isn't written over.
        let mut done = self.bring(id, List::Profile, None).map(|_| ());
        if colour.is_some_and(Value::is_null) {
            self.p.prefs.set_quietly(Store::Device, &own_by_id(THEME_HERE, id), None);
        } else if self.theme_here(id) {
            changes.remove(THEME);
        }
        done = done.and_then(|()| {
            self.p.db.with(|c| {
                let tx = c.transaction()?;
                take(&tx, id, &changes)?;
                tx.commit()
            })
        });
        // The one for everywhere counts first.
        done = done.and_then(|()| self.bring(id, List::Profile, None).map(|_| ()));
        if let Err(e) = done {
            log::warn!("the settings can't be restored: {e}");
            return false;
        }
        if let Some(colour) = colour.and_then(Value::as_text) {
            self.p.prefs.set_quietly(Store::Device, &own_by_id(THEME_HERE, id), Some("true"));
            self.p.prefs.set_quietly(Store::Portable, &own_by_id(THEME, id), Some(colour));
        }
        self.show(true);
        self.touch();
        true
    }

    // -- Home's Featured section

    /// `changes`: None takes one back.
    fn say_featured(&self, changes: Vec<(String, Option<Value<'static>>)>) {
        let Some(id) = self.now().and_then(|w| w.id().cloned()) else { return };
        // First, or what an older version kept without using would look taken back.
        if self.p.prefs.get(Store::Portable, &own_by_id(FEATURED, &id)).is_none()
            && let Err(e) = self.p.db.with(|c| {
                let tx = c.transaction()?;
                seed(&tx, &id)?;
                tx.commit()
            })
        {
            return log::warn!("what's featured can't be kept: {e}");
        }
        self.p.prefs.edit(Store::Portable, &own_by_id(FEATURED, &id), |now| {
            let mut all = entries(now);
            for (name, value) in changes {
                match value {
                    Some(value) => _ = all.insert(name, value),
                    None => _ = all.remove(&name),
                }
            }
            Some(as_json(all))
        });
        self.p.library.look_again_at_own();
    }

    /// Takes these out of Featured for whoever's in use, on every device, or puts them back.
    pub fn hide(&self, what: &[String], on: bool) {
        let each = |w: &String| (format!("{}{w}", featured::HIDE), on.then(|| Value::bool(true)));
        self.say_featured(what.iter().map(each).collect());
    }

    /// The part of every year one of their playlists is for, or none.
    pub fn set_season(&self, playlist: &str, season: Option<Season>) {
        let name = format!("{}{playlist}", featured::SEASON);
        self.say_featured(vec![(name, season.map(|s| Value::text(s.to_string())))]);
    }

    /// Has one of their playlists in everyone's Featured for a week from now, or no longer. It has to be shared as well.
    pub fn feature(&self, playlist: &str, on: bool) {
        let until = on.then(|| Value::number(now_ms().saturating_add(featured::WEEK_MS)));
        self.say_featured(vec![(format!("{}{playlist}", featured::FEATURE), until)]);
    }

    /// The deleted playlist `old` is back as `new`.
    pub fn restored(&self, old: &str, new: &str) {
        let Some(id) = self.now().and_then(|w| w.id().cloned()) else { return };
        let all = entries(self.p.prefs.get(Store::Portable, &own_by_id(FEATURED, &id)).as_deref());
        let changes: Vec<_> = [featured::SEASON, featured::FEATURE]
            .into_iter()
            .filter_map(|kind| Some((kind, all.get(&format!("{kind}{old}"))?.clone())))
            .flat_map(|(kind, was)| [(format!("{kind}{old}"), None), (format!("{kind}{new}"), Some(was))])
            .collect();
        if !changes.is_empty() {
            self.say_featured(changes);
        }
    }

    // -- Wrapped!

    /// The years whoever's in use has watched, here or on another device.
    pub fn watched(&self) -> BTreeSet<i32> {
        let Some(who) = self.p.in_use.borrow().now().cloned() else { return BTreeSet::new() };
        let years = who.id().and_then(|id| self.p.prefs.get(Store::Portable, &own_by_id(WATCHED, id)));
        years.and_then(|y| serde_json::from_str(&y).ok()).unwrap_or_default()
    }

    pub fn watch_wrapped(&self, year: i32) {
        let who = self.p.in_use.borrow().now().cloned();
        if let Some(id) = who.as_ref().and_then(Who::id) {
            self.p.prefs.edit(Store::Portable, &own_by_id(WATCHED, id), |now| Some(with_years(now, &[year])));
            // Home's invitation goes.
            self.news.send_modify(|n| *n = n.wrapping_add(1));
        }
    }
}

fn with_years(now: Option<&str>, more: &[i32]) -> String {
    let mut years: BTreeSet<i32> = now.and_then(|y| serde_json::from_str(y).ok()).unwrap_or_default();
    years.extend(more);
    serde_json::to_string(&years).expect("numbers only")
}

/// `list`s of whoever `client` is, the oldest first: that's the one that counts. One without an owner isn't known to be theirs.
fn mine<'a>(all: &'a [Playlist], client: &Client, list: List) -> Vec<&'a Playlist> {
    let me = same_name(&client.who().login.username);
    let is_mine = |p: &&Playlist| {
        List::of(&p.name) == Some(list) && p.owner.as_deref().is_some_and(|owner| same_name(owner) == me)
    };
    let mut mine: Vec<_> = all.iter().filter(is_mine).collect();
    mine.sort_by(|a, b| (&a.created, &a.id).cmp(&(&b.created, &b.id)));
    mine
}

fn copy_name(list: List) -> &'static str {
    if list == List::Profile { "synced_profile" } else { "synced_settings" }
}

fn sent_name(list: List) -> &'static str {
    if list == List::Profile { "synced_profile_sent" } else { "synced_settings_sent" }
}

/// Just this version, as its comment would be.
fn written(set: Set) -> String {
    Comment { now: Doc { v: VERSION, at: 0, set }, before: vec![] }.write()
}

/// The server's own answer that it won't have a list, not a line that failed or a login it won't have.
fn refuses(e: &Error) -> bool {
    match e {
        Error::Refused { code, .. } => !(40..=44).contains(code),
        Error::Http(code) => matches!(code, 404 | 405 | 410 | 501),
        _ => false,
    }
}

fn cant(e: rusqlite::Error) -> Error {
    log::warn!("the settings can't be read or kept: {e}");
    Error::Incomplete("the settings here")
}

// -- the settings themselves

/// Whether this version speaks for `name`, in that list. Not for the picture (`Avatars` says), or what a newer one added.
fn is_ours(list: List, name: &str) -> bool {
    let known = SWITCHES.iter().any(|(synced, ..)| *synced == name)
        || WORDS.contains(&name)
        || name == PLAYED
        || name.starts_with(SORT)
        || name.starts_with(STAR)
        || year(name).is_some()
        || featured::is_one(name);
    known && (list == List::Profile) == (name == THEME || featured::is_public(name))
}

fn year(name: &str) -> Option<i32> {
    name.strip_prefix(WRAPPED)?.parse().ok()
}

fn pref(tx: &Transaction<'_>, store: Store, key: &str) -> rusqlite::Result<Option<String>> {
    tx.prepare_cached("SELECT value FROM pref WHERE store = ? AND key = ?")?
        .query_row(params![store.name(), key], |r| r.get(0))
        .optional()
}

fn put(tx: &Transaction<'_>, store: Store, key: &str, value: Option<&str>) -> rusqlite::Result<()> {
    match value {
        Some(v) => tx.execute("INSERT OR REPLACE INTO pref VALUES (?, ?, ?)", params![store.name(), key, v])?,
        None => tx.execute("DELETE FROM pref WHERE store = ? AND key = ?", params![store.name(), key])?,
    };
    Ok(())
}

type Named = BTreeMap<String, String>;

/// A setting that's many: names to words, as JSON. One that can't be read is made again from what was last `known`: gone, it
/// would look like all of it had been taken back.
fn named(tx: &Transaction<'_>, id: &AccountId, name: &str, prefix: &str) -> rusqlite::Result<Named> {
    let key = &own_by_id(name, id);
    let Some(json) = pref(tx, Store::Portable, key)? else { return Ok(Named::new()) };
    if let Ok(all) = serde_json::from_str(&json) {
        return Ok(all);
    }
    let copy = pref(tx, Store::Portable, &own_by_id(copy_name(List::Settings), id))?;
    let known = copy.as_deref().and_then(Comment::parse).map(|c| c.now.set);
    let words = known
        .iter()
        .flatten()
        .filter_map(|(name, s)| Some((name.strip_prefix(prefix)?.to_owned(), s.value.as_word()?.to_owned())));
    let all: Named = words.collect();
    log::warn!("{name} was damaged");
    put(tx, Store::Portable, key, Some(&serde_json::to_string(&all).expect("words only")))?;
    Ok(all)
}

/// [`FEATURED`], read. A value that isn't one is left out.
pub(crate) fn entries(json: Option<&str>) -> BTreeMap<String, Value<'static>> {
    let all = json.and_then(|j| Value::parse(j).ok());
    let all = all.as_ref().and_then(Value::as_map).unwrap_or_default();
    all.iter().map(|(name, value)| (name.to_string(), value.clone().into_owned())).collect()
}

fn as_json(all: BTreeMap<String, Value<'static>>) -> String {
    Value::Map(all.into_iter().map(|(name, value)| (name.into(), value)).collect()).to_string()
}

/// The first time, or if it's damaged, [`FEATURED`] starts with what's been `known`: a version that didn't use these kept them all
/// the same, and without them here they'd look taken back, on every device. Whether there were any.
fn seed(tx: &Transaction<'_>, id: &AccountId) -> rusqlite::Result<bool> {
    let key = &own_by_id(FEATURED, id);
    if pref(tx, Store::Portable, key)?.is_some_and(|j| Value::parse(&j).is_ok_and(|v| v.as_map().is_some())) {
        return Ok(false);
    }
    let mut all = BTreeMap::new();
    for list in LISTS {
        let copy = pref(tx, Store::Portable, &own_by_id(copy_name(list), id))?;
        let known = copy.as_deref().and_then(Comment::parse).map(|c| c.now.set).unwrap_or_default();
        let ours = known.into_iter().filter(|(name, s)| featured::is_one(name) && !s.value.is_null());
        all.extend(ours.map(|(name, s)| (name, s.value)));
    }
    let any = !all.is_empty();
    put(tx, Store::Portable, key, Some(&as_json(all)))?;
    Ok(any)
}

/// What they've chosen, as it is here, by its synced name. Only choices: what's still the default isn't there.
fn local(tx: &Transaction<'_>, id: &AccountId) -> rusqlite::Result<BTreeMap<String, Value<'static>>> {
    let mut out = BTreeMap::new();
    for (name, here, opposite) in SWITCHES {
        let on = match pref(tx, Store::Portable, &own_by_id(here, id))?.as_deref() {
            Some("true") => true,
            Some("false") => false,
            _ => continue,
        };
        out.insert(name.to_owned(), Value::bool(on != opposite));
    }
    for name in WORDS {
        if let Some(word) = pref(tx, Store::Portable, &own_by_id(name, id))? {
            out.insert(name.to_owned(), Value::text(word));
        }
    }
    for (here, prefix) in [(choices::EACH, SORT), (library::STOCK_STARS, STAR)] {
        let all = named(tx, id, here, prefix)?;
        out.extend(all.into_iter().map(|(name, word)| (format!("{prefix}{name}"), Value::text(word))));
    }
    let years = pref(tx, Store::Portable, &own_by_id(WATCHED, id))?;
    let years: BTreeSet<i32> = years.and_then(|y| serde_json::from_str(&y).ok()).unwrap_or_default();
    out.extend(years.into_iter().map(|year| (format!("{WRAPPED}{year}"), Value::bool(true))));
    out.extend(entries(pref(tx, Store::Portable, &own_by_id(FEATURED, id))?.as_deref()));
    let mut found = tx.prepare_cached("SELECT playlist, at FROM playlist_play WHERE user = ?")?;
    let played = found.query_map([id.id()], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<BTreeMap<_, _>, _>>()?;
    if !played.is_empty() {
        out.insert(PLAYED.into(), plays_value(&played));
    }
    Ok(out)
}

/// Makes `changes` theirs here: None is back to the default. A value of the wrong kind is ignored. Whether anything was.
fn take(
    tx: &Transaction<'_>,
    id: &AccountId,
    changes: &BTreeMap<String, Option<Value<'static>>>,
) -> rusqlite::Result<bool> {
    let before = tx.query_row("SELECT total_changes()", [], |r| r.get::<_, i64>(0))?;
    for (name, value) in changes {
        if let Some((_, here, opposite)) = SWITCHES.iter().find(|(synced, ..)| synced == name) {
            let on = match value {
                None => None,
                Some(Value::Bare(b)) if b == "true" => Some(true),
                Some(Value::Bare(b)) if b == "false" => Some(false),
                Some(_) => continue,
            };
            let word = on.map(|on| if on != *opposite { "true" } else { "false" });
            put(tx, Store::Portable, &own_by_id(here, id), word)?;
        } else if WORDS.contains(&name.as_str()) {
            match value {
                None => put(tx, Store::Portable, &own_by_id(name, id), None)?,
                Some(Value::Text(word)) => put(tx, Store::Portable, &own_by_id(name, id), Some(word))?,
                Some(_) => {}
            }
        }
    }
    for (here, prefix) in [(choices::EACH, SORT), (library::STOCK_STARS, STAR)] {
        let key = own_by_id(here, id);
        let mut all = named(tx, id, here, prefix)?;
        let before = all.clone();
        for (name, value) in changes {
            let Some(name) = name.strip_prefix(prefix) else { continue };
            match value {
                None => _ = all.remove(name),
                Some(Value::Text(word)) => _ = all.insert(name.to_owned(), word.to_string()),
                Some(_) => {}
            }
        }
        if all != before {
            put(tx, Store::Portable, &key, Some(&serde_json::to_string(&all).expect("words only")))?;
        }
    }
    if changes.keys().any(|name| featured::is_one(name)) {
        let key = own_by_id(FEATURED, id);
        let mut all = entries(pref(tx, Store::Portable, &key)?.as_deref());
        for (name, value) in changes.iter().filter(|(name, _)| featured::is_one(name)) {
            match value {
                None => _ = all.remove(name),
                Some(value) => _ = all.insert(name.clone(), value.clone()),
            }
        }
        put(tx, Store::Portable, &key, Some(&as_json(all)))?;
    }
    // It only ever adds.
    let years: Vec<i32> = changes.iter().filter(|(_, v)| v.is_some()).filter_map(|(name, _)| year(name)).collect();
    if !years.is_empty() {
        let key = own_by_id(WATCHED, id);
        let now = pref(tx, Store::Portable, &key)?;
        put(tx, Store::Portable, &key, Some(&with_years(now.as_deref(), &years)))?;
    }
    if let Some(Some(played)) = changes.get(PLAYED) {
        for (playlist, at) in plays(played) {
            library::note_play(tx, &id.id(), &playlist, at)?;
        }
    }
    Ok(tx.query_row("SELECT total_changes()", [], |r| r.get::<_, i64>(0))? != before)
}

impl Hook for Synced {
    fn listed(&self, who: &Who, all: &[Playlist]) {
        let hidden = |p: &&Playlist| List::of(&p.name).is_some();
        let (me, who, all) = (self.me.clone(), who.clone(), all.iter().filter(hidden).cloned().collect::<Vec<_>>());
        if !all.is_empty() {
            self.p
                .work
                .spawn(async move {
                    if let Some(me) = me.upgrade() {
                        me.listed(&who, &all).await;
                    }
                })
                .detach();
        }
    }

    /// Their name, settings and picture.
    fn after_sync<'a>(&'a self, client: &'a Arc<Client>, _now: bool) -> Boxed<'a, ()> {
        Box::pin(async move {
            if let Some(accounts) = self.accounts.get().and_then(Weak::upgrade) {
                accounts.refresh(client.who()).await;
            }
        })
    }
}

impl Theirs for Synced {
    /// What they chose a moment ago needn't wait until they're back.
    fn leave(&self, who: &Who) -> Boxed<'_, ()> {
        let (me, who) = (self.me.clone(), who.clone());
        let last = async move {
            if let Some(me) = me.upgrade() {
                me.sync_if_unsent(&who).await;
            }
        };
        self.p.work.spawn(last).detach();
        Box::pin(async {})
    }

    fn refresh(&self, who: &Who) -> Boxed<'_, ()> {
        let who = who.clone();
        Box::pin(async move { self.sync(&who).await })
    }

    fn signed_out(&self, who: &Who) {
        let (me, who) = (self.me.clone(), who.clone());
        let Some(id) = who.id().cloned().filter(|_| !who.login.guest) else { return };
        let last = async move {
            let Some(me) = me.upgrade() else { return };
            if let Err(e) = me.take_back(&who).await {
                log::info!("the server can't be told that this isn't one of their devices any more: {e}");
            }
            // What it answered isn't kept, unless they're back.
            if me.accounts.get().and_then(Weak::upgrade).is_some_and(|a| a.account(&id).is_none()) {
                me.p.clients.forget(&who);
            }
        };
        self.p.work.spawn(last).detach();
    }

    /// The server's lists stay, and their choices give way to those when they sign in again.
    fn forget(&self, id: &AccountId) -> Boxed<'_, ()> {
        let id = id.clone();
        Box::pin(async move {
            let _turn = self.turn_of(&id).lock_owned().await;
            for list in LISTS {
                for name in [copy_name(list), sent_name(list)] {
                    self.p.prefs.set_quietly(Store::Portable, &own_by_id(name, &id), None);
                }
            }
            self.p.prefs.set_quietly(Store::Portable, &own_by_id(FEATURED, &id), None);
            for name in [CANT, VAGUE] {
                self.p.prefs.set_quietly(Store::Device, &own_by_id(name, &id), None);
            }
        })
    }
}

#[cfg(test)]
mod tests;
