//! Who's signed in here, who's using it, and what the window shows because of that. Android's `Accounts.kt`.
//!
//! [`Accounts::watch`] is all the window goes by: [`Now::stage`] says which of the picker, the login form, a code, the
//! keyring's page or the app is up, and nothing of anybody's shows but on [`Stage::App`].
//!
//! **There's one way to change who's in use** (`switch`). It puts one person's things away before the next one's are
//! touched, by telling everything that joined ([`Theirs`]) in the order it joined. Anything that keeps something of a
//! person's joins, or it'd show it to the next one.

mod list;
mod locks;
#[cfg(test)]
mod tests;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use seidr_core::accounts::{self, Account, Coming, Opens, SAMPLE, opens};
use seidr_core::names;
use seidr_core::server::{AccountId, Call, Error, Login, Secret, same_user};
use tokio::sync::watch;

use crate::clock::{boottime, now_ms};
use crate::db::{Db, Prefs, Store};
use crate::engine::Seat;
use crate::secrets::{Keyring, Secrets, Unread, Wanted};
use crate::server::Client;
use crate::session::Who;
use crate::task::Worker;
use crate::{Boxed, http, lock};

use list::List;
pub use locks::Tried;
use locks::lock_name;

/// Ask who's listening (`true`): about this computer.
const ASK_WHO: &str = "ask_who";
/// Where the login form starts. They outlast the passwords, and move to a new computer with the folder.
const LAST_SERVER: &str = "server_url";
const LAST_NAME: &str = "username";

/// Something that keeps or does a person's things.
pub trait Theirs: Send + Sync {
    /// Music's playing here.
    fn playing(&self) -> bool {
        false
    }

    /// Somebody else is about to be in use: save what's `who`'s, stop, and forget it. The next one waits for this.
    fn leave(&self, _who: &Who) -> Boxed<'_, ()> {
        Box::pin(async {})
    }

    /// `who` is in use now. Bring back what's kept of theirs, and start the rest in the background: the window's waiting.
    fn arrive(&self, _who: &Who) {}

    /// They've signed in, with a password, rather than been chosen.
    fn signed_in<'a>(&'a self, _who: &'a Who) -> Boxed<'a, ()> {
        Box::pin(async {})
    }

    /// Bring up to date what's shown of `who` even when they're not in use: they've arrived, or the picker's open.
    fn refresh(&self, _who: &Who) -> Boxed<'_, ()> {
        Box::pin(async {})
    }

    /// They've signed out: nothing of theirs stays.
    fn forget(&self, _id: &AccountId) -> Boxed<'_, ()> {
        Box::pin(async {})
    }

    /// After [`Theirs::forget`], with the login it was, for a last word to their server. Nothing waits for it.
    fn signed_out(&self, _who: &Who) {}

    /// Changes the server hasn't had yet, which go with them (docs/DECISIONS.md #20).
    fn unsent(&self, _id: &AccountId) -> usize {
        0
    }

    /// Up to `most` finished downloads from one server, picked at random: song ids and sizes.
    fn downloads(&self, _pool: &str, _most: usize) -> Vec<(String, u64)> {
        vec![]
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    LogIn(Form),
    /// Who's listening. `can_cancel`: it was opened from Switch account, so things can go back to how they were.
    Picker {
        can_cancel: bool,
    },
    /// Their code first: [`Accounts::try_code`].
    Code {
        id: AccountId,
        can_cancel: bool,
    },
    /// Their password is in the keyring, which hasn't answered yet (`shut` is false: its own box may be up) or won't open.
    /// **They're still signed in.**
    Keyring {
        id: AccountId,
        shut: bool,
    },
    /// Another device is playing here, and nobody's in use.
    Visitor,
    App,
}

/// What the login form starts with.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Form {
    pub url: String,
    pub username: String,
    /// Back leads to the picker.
    pub back: bool,
    /// They're signed in, but their password is gone with an old keyring.
    pub lost: bool,
}

/// An address and a name.
impl std::fmt::Debug for Form {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Form {{ back: {}, lost: {} }}", self.back, self.lost)
    }
}

/// All of it at one moment, so a page never has one person's name with another's things.
#[derive(Clone, Debug)]
pub struct Now {
    pub stage: Stage,
    /// In the order they were added. `core::accounts::shown` is the picker's.
    pub accounts: Arc<[Account]>,
    pub in_use: Option<AccountId>,
}

impl Now {
    pub fn account(&self, id: &AccountId) -> Option<&Account> {
        self.accounts.iter().find(|a| a.id == *id)
    }

    pub fn account_in_use(&self) -> Option<&Account> {
        self.account(self.in_use.as_ref()?)
    }
}

/// Why somebody isn't signed in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotIn {
    /// Anybody along the way could read the login. Nothing's been sent: ask, then try again with `anyway`.
    Exposed,
    Failed {
        url: String,
        error: Error,
        /// The server takes API keys, so perhaps not this password.
        api_key: bool,
    },
    /// Seiðr would put its first playlists on the server for them, which every other app shows. Nothing's been kept: say so,
    /// then try again with [`Told::lists`].
    Lists,
    /// The form has been left since.
    Left,
}

/// What whoever's logging in has been told, and went on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Told {
    /// [`NotIn::Exposed`].
    pub exposed: bool,
    /// [`NotIn::Lists`].
    pub lists: bool,
}

pub struct Accounts {
    list: List,
    prefs: Prefs,
    secrets: Arc<Secrets>,
    seat: Arc<Seat>,
    work: Worker,
    now: watch::Sender<Now>,
    theirs: Mutex<Vec<Arc<dyn Theirs>>>,
    passwords: Mutex<HashMap<AccountId, Secret>>,
    /// One switch or signing out at a time, from start to finish.
    moving: tokio::sync::Mutex<()>,
    /// One code or password at a time.
    trying: tokio::sync::Mutex<()>,
    /// Moves with everything somebody asks for, so an answer to the last thing they asked can't undo it.
    turn: AtomicU64,
    /// When the window went away.
    away: Mutex<Option<Duration>>,
    /// See [`Accounts::done`].
    done: AtomicBool,
}

impl Accounts {
    /// Reads the list, and brings back whoever was in use.
    pub(crate) fn start(
        db: &Db,
        machine: Option<&str>,
        secrets: impl FnOnce(Wanted) -> Arc<Secrets>,
        seat: Arc<Seat>,
        work: Worker,
    ) -> rusqlite::Result<Arc<Accounts>> {
        let list = List(db.clone());
        if let Some(machine) = machine {
            // Hashed: it isn't ours to write down.
            list.is_elsewhere(&seidr_core::server::md5(&format!("seidr {}", machine.trim())))?;
        }
        let all: Arc<[Account]> = list.all()?.into();
        let last = list.in_use()?.and_then(|id| all.iter().find(|a| a.id.id() == id).cloned());
        let here: HashSet<_> = all.iter().map(|a| a.id.key()).collect();
        seat.clients.sweep(&here);
        // `login:<key>` and anything else that ends in an account's key.
        let secrets = secrets(Box::new(move |name| name.split_once(':').is_none_or(|(_, key)| here.contains(key))));
        let prefs = Prefs::new(db.clone());
        let now = Now { stage: Stage::Picker { can_cancel: false }, accounts: all, in_use: None };
        let accounts = Arc::new(Accounts {
            list,
            prefs,
            secrets,
            seat,
            work,
            now: watch::Sender::new(now),
            theirs: Mutex::default(),
            passwords: Mutex::default(),
            moving: tokio::sync::Mutex::default(),
            trying: tokio::sync::Mutex::default(),
            turn: AtomicU64::new(0),
            away: Mutex::default(),
            done: AtomicBool::default(),
        });
        let first = accounts.opening(last.as_ref(), None);
        accounts.show(match (&first, &last) {
            // Until their password's here.
            (Opens::App | Opens::Code, Some(a)) => Stage::Keyring { id: a.id.clone(), shut: false },
            (Opens::SignedOut, _) => Stage::LogIn(accounts.form(None)),
            _ => Stage::Picker { can_cancel: false },
        });
        if let Some(last) = last {
            let (me, turn) = (accounts.clone(), accounts.turn());
            // Theirs come back behind the picker too, as they'd been left.
            accounts.work.spawn(async move { me.resume(last.id, first, turn).await }).detach();
        }
        Ok(accounts)
    }

    pub fn watch(&self) -> watch::Receiver<Now> {
        self.now.subscribe()
    }

    /// Hears of every change of person from now on. Playback joins first, so the music stops before anything else goes.
    pub fn join(&self, theirs: Arc<dyn Theirs>) {
        self.join_at(None, theirs);
    }

    /// The same, but it hears before everything that has joined yet.
    pub(crate) fn join_first(&self, theirs: Arc<dyn Theirs>) {
        self.join_at(Some(0), theirs);
    }

    fn join_at(&self, at: Option<usize>, theirs: Arc<dyn Theirs>) {
        // As one, or somebody sitting down meanwhile is never heard of (`sit` below).
        let who = {
            let mut all = lock(&self.theirs);
            let at = at.unwrap_or(all.len());
            all.insert(at, theirs.clone());
            self.seat.in_use.borrow().account.clone()
        };
        if let Some(who) = who {
            theirs.arrive(&who);
        }
    }

    pub fn secrets(&self) -> &Arc<Secrets> {
        &self.secrets
    }

    /// A copy: holding on to a borrowed one while changing it would never end.
    fn look(&self) -> Now {
        self.now.borrow().clone()
    }

    fn theirs(&self) -> Vec<Arc<dyn Theirs>> {
        lock(&self.theirs).clone()
    }

    fn turn(&self) -> u64 {
        self.turn.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn is_still(&self, turn: u64) -> bool {
        self.turn.load(Ordering::SeqCst) == turn
    }

    fn show(&self, stage: Stage) {
        self.now.send_if_modified(|now| std::mem::replace(&mut now.stage, stage.clone()) != stage);
    }

    pub(crate) fn account(&self, id: &AccountId) -> Option<Account> {
        self.look().account(id).cloned()
    }

    fn form(&self, back: Option<bool>) -> Form {
        let get = |key| self.prefs.get(Store::Portable, key).unwrap_or_default();
        let anyone = !self.look().accounts.is_empty();
        // Most likely the same server for somebody else, but not the same name.
        let username = if anyone { String::new() } else { get(LAST_NAME) };
        Form { url: get(LAST_SERVER), username, back: back.unwrap_or(anyone), lost: false }
    }

    /// Changes the list, here and on disk.
    fn edit<T>(&self, f: impl FnOnce(&mut Vec<Account>) -> T) -> T {
        let mut out = None;
        self.now.send_modify(|now| {
            let mut all = now.accounts.to_vec();
            out = Some(f(&mut all));
            now.accounts = all.into();
        });
        out.expect("it ran")
    }

    fn change(&self, id: &AccountId, f: impl FnOnce(&mut Account)) {
        let changed = self.edit(|all| {
            let a = all.iter_mut().find(|a| a.id == *id)?;
            f(a);
            Some(a.clone())
        });
        if let Some(a) = changed {
            saved(self.list.save(&a));
        }
    }

    /// Listed, so what they've seen isn't swept away at the next start.
    #[cfg(test)]
    pub(crate) fn note(&self, who: &Who) {
        if let Some(id) = who.id() {
            saved(self.list.save(&Account::new(id.pool(), &who.login)));
        }
    }

    // -- coming and going

    pub fn asks_who(&self) -> bool {
        self.asks_choice() == Some(true)
    }

    /// The same as it was chosen here, if it ever was.
    pub(crate) fn asks_choice(&self) -> Option<bool> {
        self.prefs.get(Store::Device, ASK_WHO).map(|on| on == "true")
    }

    /// None: as it is until somebody says.
    pub fn set_asks_who(&self, on: Option<bool>) {
        self.prefs.set(Store::Device, ASK_WHO, on.map(|on| if on { "true" } else { "false" }));
    }

    fn opening(&self, in_use: Option<&Account>, away: Option<Duration>) -> Opens {
        let now = self.look();
        opens(Coming {
            // One that was opened by hand could be put away, code or no code, so it doesn't count.
            asking: away.is_some()
                && !matches!(
                    now.stage,
                    Stage::App | Stage::Picker { can_cancel: true } | Stage::Code { can_cancel: true, .. }
                ),
            visitor: now.stage == Stage::Visitor,
            away,
            accounts: now.accounts.len(),
            in_use: in_use.map(|a| a.locked),
            playing: self.theirs().iter().any(|t| t.playing()),
            ask_who: self.asks_who(),
        })
    }

    /// The window has been closed or minimised.
    pub fn went(&self) {
        lock(&self.away).get_or_insert_with(boottime);
    }

    /// The window's closed, and nothing's to play without it: whoever was here is done, so coming back asks however soon it is.
    pub fn done(&self) {
        self.went();
        self.done.store(true, Ordering::SeqCst);
    }

    /// Opening the window, or going on in it, would ask for a code or who it is. Out of sight it's as if the five minutes
    /// were up: what's started from outside mustn't get past a lock.
    pub fn would_ask(&self) -> bool {
        let now = self.look();
        let away = lock(&self.away).is_some();
        let locked = now.account_in_use().is_some_and(|a| a.locked);
        now.stage != Stage::App || (away && (locked || (self.asks_who() && now.accounts.len() > 1)))
    }

    /// It's back. After five minutes a locked account asks for its code, and the picker asks if it's to.
    pub fn came(&self) {
        let Some(went) = lock(&self.away).take() else { return };
        let done = self.done.swap(false, Ordering::SeqCst);
        self.back_after(if done { Duration::MAX } else { boottime().saturating_sub(went) });
    }

    fn back_after(&self, away: Duration) {
        let in_use = self.look().account_in_use().cloned();
        let stage = match (self.opening(in_use.as_ref(), Some(away)), in_use) {
            (Opens::Code, Some(a)) => Stage::Code { id: a.id, can_cancel: false },
            (Opens::Picker | Opens::Code, _) => Stage::Picker { can_cancel: false },
            (Opens::SignedOut, _) => Stage::LogIn(self.form(None)),
            (Opens::AsItWas | Opens::App, _) => return,
        };
        self.turn();
        self.show(stage);
    }

    // -- choosing

    /// Switch account.
    pub fn ask(self: &Arc<Self>) {
        self.turn();
        self.show(Stage::Picker { can_cancel: self.look().stage == Stage::App });
        self.refresh_all();
    }

    /// Back, where the picker lets it.
    pub fn cancel_asking(&self) {
        if self.look().stage == (Stage::Picker { can_cancel: true }) {
            self.turn();
            self.show(Stage::App);
        }
    }

    /// From a code, the keyring's page or the login form: somebody else.
    pub fn someone_else(&self) {
        let can_cancel = matches!(self.look().stage, Stage::Code { can_cancel: true, .. });
        self.turn();
        self.show(Stage::Picker { can_cancel });
    }

    /// Somebody's face, or their keyring being tried again.
    pub fn pick(self: &Arc<Self>, id: &AccountId) {
        let (me, turn, id) = (self.clone(), self.turn(), id.clone());
        let can_cancel = matches!(self.look().stage, Stage::Picker { can_cancel: true });
        let mine = can_cancel && self.look().in_use.as_ref() == Some(&id);
        self.work
            .spawn(async move {
                if !me.has_password(&id, turn).await {
                    return;
                }
                if me.account(&id).is_some_and(|a| a.locked) && !mine {
                    me.show_if(turn, Stage::Code { id, can_cancel });
                } else {
                    me.open(id, turn).await;
                }
            })
            .detach();
    }

    /// Asks the keyring again.
    pub fn try_keyring(self: &Arc<Self>) {
        let Stage::Keyring { id, .. } = self.look().stage.clone() else { return };
        let (me, turn) = (self.clone(), self.turn());
        self.show(Stage::Keyring { id: id.clone(), shut: false });
        self.work
            .spawn(async move {
                me.secrets.clone().try_again().await;
                if me.is_still(turn) {
                    me.pick(&id);
                }
            })
            .detach();
    }

    /// The way in without the keyring: their password, typed again.
    pub fn type_password(&self, id: &AccountId) {
        let Some(a) = self.account(id) else { return };
        self.turn();
        self.show(Stage::LogIn(Form { url: a.url, username: a.username, back: true, lost: false }));
    }

    /// Log in, with nobody in use and everybody still signed in.
    pub fn add(self: &Arc<Self>) {
        let (me, turn) = (self.clone(), self.turn());
        self.work
            .spawn(async move {
                me.switch(None, turn).await;
                me.show_if(turn, Stage::LogIn(me.form(None)));
            })
            .detach();
    }

    fn show_if(&self, turn: u64, stage: Stage) {
        if self.is_still(turn) {
            self.show(stage);
        }
    }

    /// Whoever was in use when Seiðr was closed.
    async fn resume(self: Arc<Self>, id: AccountId, first: Opens, turn: u64) {
        if first == Opens::Picker {
            // Behind it, and only if that asks nothing of anybody.
            if let Ok(Some(password)) = self.secrets.get(&login_name(&id)).await {
                lock(&self.passwords).insert(id.clone(), password);
                self.switch(Some(&id), turn).await;
            }
            return;
        }
        if !self.has_password(&id, turn).await || !self.switch(Some(&id), turn).await {
            return;
        }
        let code = first == Opens::Code;
        self.show_if(turn, if code { Stage::Code { id, can_cancel: false } } else { Stage::App });
    }

    async fn open(self: &Arc<Self>, id: AccountId, turn: u64) {
        if self.switch(Some(&id), turn).await {
            self.show_if(turn, Stage::App);
        }
    }

    /// Fetches `id`'s password if it isn't here yet. Without one, the page that says why is up.
    async fn has_password(&self, id: &AccountId, turn: u64) -> bool {
        if lock(&self.passwords).contains_key(id) {
            return true;
        }
        if *self.secrets.keyring().borrow() == Keyring::Asking {
            self.show_if(turn, Stage::Keyring { id: id.clone(), shut: false });
        }
        let got = self.secrets.get(&login_name(id)).await;
        if !self.is_still(turn) {
            return false;
        }
        match (got, self.account(id)) {
            (Ok(Some(password)), Some(_)) => {
                lock(&self.passwords).insert(id.clone(), password);
                return true;
            }
            (Err(Unread), _) => self.show(Stage::Keyring { id: id.clone(), shut: true }),
            // Gone for good. Everything else of theirs is still here.
            (Ok(None), Some(a)) => {
                let back = self.look().accounts.len() > 1;
                self.show(Stage::LogIn(Form { url: a.url, username: a.username, back, lost: true }));
            }
            (_, None) => self.show(Stage::Picker { can_cancel: false }),
        }
        false
    }

    /// `id`'s login. None while its password can't be read.
    pub fn who(&self, id: &AccountId) -> Option<Who> {
        let password = lock(&self.passwords).get(id).cloned()?;
        Some(Who::account(id.clone(), self.account(id)?.login(password)))
    }

    /// The same, with the password fetched if the keyring's open already, or there's none and it's in the plain file. It never asks for anything.
    pub(crate) async fn who_quietly(&self, id: &AccountId) -> Option<Who> {
        if !lock(&self.passwords).contains_key(id)
            && let Some(password) = self.secrets.at_hand(&login_name(id)).await
            && self.account(id).is_some()
        {
            lock(&self.passwords).insert(id.clone(), password);
        }
        self.who(id)
    }

    // -- the one way who's in use changes

    /// False: somebody has asked for something else since, or it can't be.
    async fn switch(self: &Arc<Self>, to: Option<&AccountId>, turn: u64) -> bool {
        let _moving = self.moving.lock().await;
        self.is_still(turn) && self.move_to(to).await
    }

    /// With `moving` held.
    async fn move_to(self: &Arc<Self>, to: Option<&AccountId>) -> bool {
        let who = to.and_then(|id| self.who(id));
        if to.is_some() && who.is_none() {
            return false;
        }
        let was = self.seat.in_use.borrow().account.clone();
        if was == who && self.look().in_use.as_ref() == to {
            return true;
        }
        if let Some(was) = &was {
            for t in &self.theirs() {
                t.leave(was).await;
            }
        }
        if who.is_some() {
            self.put_visitor_away().await;
        }
        let theirs = {
            let all = lock(&self.theirs);
            self.seat.sit(who.clone());
            all.clone()
        };
        saved(self.list.set_in_use(to));
        self.now.send_modify(|now| now.in_use = to.cloned());
        let (Some(who), Some(id)) = (who, to) else { return true };
        self.prefs.set(Store::Portable, LAST_SERVER, Some(&who.login.url));
        self.prefs.set(Store::Portable, LAST_NAME, Some(&who.login.username));
        self.change(id, |a| a.last_used = now_ms());
        for t in &theirs {
            t.arrive(&who);
        }
        let me = self.clone();
        self.work.spawn(async move { me.refresh(&who).await }).detach();
        true
    }

    // -- names

    /// Asks the server how it spells `who`'s name. Nothing's said if it can't tell.
    async fn refresh_name(&self, who: &Who) {
        let Some(id) = who.id() else { return };
        let Ok(user) = self.seat.clients.of(who).strict.user(&who.login.username).await else { return };
        let Some(spelling) = self.account(id).and_then(|a| a.spelled(&user.username)) else { return };
        if self.account(id).is_some_and(|a| a.spelling.as_ref() != Some(&spelling)) {
            self.change(id, |a| a.spelling = Some(spelling));
        }
    }

    /// Their name, and what others keep of them.
    pub async fn refresh(&self, who: &Who) {
        self.refresh_name(who).await;
        for t in self.theirs() {
            t.refresh(who).await;
        }
    }

    /// For the picker: everybody whose password can be had without asking for it.
    fn refresh_all(self: &Arc<Self>) {
        let me = self.clone();
        let all = async move {
            for a in me.look().accounts.iter() {
                if let Some(who) = me.who_quietly(&a.id).await {
                    me.refresh(&who).await;
                }
            }
        };
        self.work.spawn(all).detach();
    }

    // -- signing in

    /// Tries the login, and if the server takes it keeps it and switches to it. `anyway`: [`NotIn::Exposed`] has been
    /// asked about. Dropping this stops it, until it has begun to change things.
    pub async fn sign_in(self: &Arc<Self>, login: Login, anyway: bool) -> Result<(), NotIn> {
        self.sign_in_told(login, Told { exposed: anyway, lists: true }).await
    }

    /// The login form's [`sign_in`](Self::sign_in), which also says when it'd put playlists on the server.
    pub async fn sign_in_told(self: &Arc<Self>, login: Login, told: Told) -> Result<(), NotIn> {
        let turn = self.turn();
        let url = accounts::normalise_url(&login.url);
        let mut login = Login { url: url.clone(), username: login.username.trim().to_owned(), ..login };
        let me = self.clone();
        let tried = self.work.spawn(async move {
            // Before anything that carries the login.
            if !told.exposed && http::exposed(&login.url).await {
                return Err(NotIn::Exposed);
            }
            let trying = Who::trying(login.clone());
            let client = me.seat.clients.of(&trying);
            let found = me.try_out(&client, &mut login).await;
            let news = !told.lists && found.as_ref().is_ok_and(|pool| !me.is_limited_here(pool, &login));
            let news = news && has_no_lists(&client, &login.username).await;
            me.seat.clients.forget(&trying);
            let pool = found?;
            if news { Err(NotIn::Lists) } else { Ok((login, pool)) }
        });
        let (login, pool) = tried.await?;
        let me = self.clone();
        // From here on it finishes, whatever becomes of the form.
        let done = self.work.spawn(async move { me.keep(login, pool, turn).await }).await;
        done.map_err(|e| e.unwrap_or_failed(url))
    }

    /// Which server it is, once it has let us in.
    async fn try_out(&self, client: &Client, login: &mut Login) -> Result<String, NotIn> {
        let failed = |error, api_key| NotIn::Failed { url: login.url.clone(), error, api_key };
        if let Err(e) = client.strict.ping().await {
            let api_key = e.login_refused() && takes_api_keys(client).await;
            return Err(failed(e, api_key));
        }
        match self.pool_for(client, login).await {
            Ok((pool, under)) => {
                if let Some(under) = under {
                    (login.kid_of, login.guest) = (under.kid_of, under.guest);
                }
                Ok(pool)
            }
            Err(e) => Err(failed(e, false)),
        }
    }

    /// A kid's or the guest's: whoever added them was told.
    fn is_limited_here(&self, pool: &str, login: &Login) -> bool {
        login.is_limited() || self.account(&AccountId::new(pool, &login.username)).is_some_and(|a| a.is_limited())
    }

    /// The pool of the server `client` talks to. The same one by another address has to be told, or its files would be
    /// kept twice, and **a kid's or the guest's login typed with another address would be a new account with no rules**.
    /// So when it's one of theirs and the server can't be told, it's taken for theirs, or it fails.
    async fn pool_for(&self, client: &Client, login: &Login) -> Result<(String, Option<Account>), Error> {
        if let Some(pool) = accounts::pool_by_url(&self.list.addresses().unwrap_or_default(), &login.url) {
            return Ok((pool.to_owned(), None));
        }
        let all = self.look().accounts.clone();
        let limited = |pool: &str| {
            all.iter()
                .find(|a| a.is_limited() && a.id.pool() == pool && same_user(&a.username, &login.username))
                .cloned()
        };
        let pools = self.list.pools().unwrap_or_default();
        let mut maybe = None;
        for pool in &pools {
            match self.is_same_server(client, pool, &all).await {
                Ok(Some(true)) => return Ok((pool.clone(), None)),
                Ok(Some(false)) => {}
                Ok(None) => maybe = maybe.or_else(|| limited(pool)),
                Err(e) if limited(pool).is_some() => return Err(e),
                Err(_) => {}
            }
        }
        if let Some(theirs) = maybe {
            return Ok((theirs.id.pool().to_owned(), Some(theirs)));
        }
        Ok((accounts::new_pool(&pools), None))
    }

    /// Ids and sizes of downloads, or else ids and names of playlists: servers number their songs in all sorts of ways,
    /// some from 1. None: there's nothing here to tell by.
    async fn is_same_server(&self, client: &Client, pool: &str, all: &[Account]) -> Result<Option<bool>, Error> {
        let sample: Vec<_> = self.theirs().iter().flat_map(|t| t.downloads(pool, SAMPLE)).take(SAMPLE).collect();
        if !sample.is_empty() {
            let (mut found, mut trouble) = (0, None);
            for (id, size) in &sample {
                match client.strict.song(id).await {
                    Ok(song) => found += usize::from(song.size == *size),
                    Err(e) if e.not_found() => {}
                    Err(e) => trouble = Some(e),
                }
            }
            return match trouble {
                Some(e) if !accounts::same_server(sample.len(), found) => Err(e),
                _ => Ok(Some(accounts::same_server(sample.len(), found))),
            };
        }
        let seen: BTreeSet<_> = all
            .iter()
            .filter(|a| a.id.pool() == pool)
            .filter_map(|a| self.seat.clients.last_seen(&a.id, &Call::playlists())?.playlists)
            .flat_map(|p| p.playlist.into_iter().map(|p| (p.id, p.name)))
            .collect();
        if seen.is_empty() {
            return Ok(None);
        }
        let there = client.strict.playlists().await?.into_inner();
        Ok(Some(there.into_iter().any(|p| seen.contains(&(p.id, p.name)))))
    }

    async fn keep(self: Arc<Self>, login: Login, pool: String, turn: u64) -> Result<(), Kept> {
        let _moving = self.moving.lock().await;
        if !self.is_still(turn) {
            return Err(Kept::Left);
        }
        let account = self.edit(|all| accounts::put(all, Account::new(&pool, &login)).clone());
        let id = account.id.clone();
        saved(self.list.save(&account));
        saved(self.list.know(&accounts::url_key(&login.url), &pool));
        lock(&self.passwords).insert(id.clone(), login.password.clone());
        self.secrets.put(&login_name(&id), &login.password).await;
        if !self.move_to(Some(&id)).await {
            return Err(Kept::Not(Error::NotSignedIn));
        }
        self.show(Stage::App);
        if let Some(who) = self.who(&id) {
            let me = self.clone();
            let after = async move {
                me.drop_a_lost_lock(&account).await;
                for theirs in me.theirs() {
                    theirs.signed_in(&who).await;
                }
            };
            self.work.spawn(after).detach();
        }
        Ok(())
    }

    // -- kids and the guest

    /// Keeps `login`, which has been tried, as a kid of whoever's in use, or their guest account. One that's here already
    /// becomes theirs, with everything of its own; nobody's asked. False once somebody else is in use.
    pub(crate) async fn save_kid(self: &Arc<Self>, of: &AccountId, login: Login) -> bool {
        let _moving = self.moving.lock().await;
        if self.look().in_use.as_ref() != Some(of) {
            return false;
        }
        let account = self.edit(|all| {
            let id = accounts::put(all, Account::new(of.pool(), &login)).id.clone();
            let kept = all.iter_mut().find(|a| a.id == id).expect("just put there");
            // Which of the two is chosen here, whatever it was.
            kept.guest = login.guest;
            kept.clone()
        });
        saved(self.list.save(&account));
        lock(&self.passwords).insert(account.id.clone(), login.password.clone());
        self.secrets.put(&login_name(&account.id), &login.password).await;
        let me = self.clone();
        // How the server spells them, and their picture.
        let look = async move {
            if let Some(who) = me.who(&account.id) {
                me.refresh(&who).await;
            }
        };
        self.work.spawn(look).detach();
        true
    }

    // -- signing out

    /// Who goes with `id`: a grown-up's kids and guest.
    pub fn with(&self, id: &AccountId) -> Vec<Account> {
        let all = self.look().accounts.clone();
        all.iter()
            .find(|a| a.id == *id)
            .map(|a| accounts::under(&all, a).into_iter().cloned().collect())
            .unwrap_or_default()
    }

    /// How many of their changes haven't reached the server, and never will.
    pub fn unsent(&self, id: &AccountId) -> usize {
        let going = self.with(id).into_iter().map(|a| a.id).chain([id.clone()]);
        let theirs = self.theirs();
        going.map(|id| theirs.iter().map(|t| t.unsent(&id)).sum::<usize>()).sum()
    }

    /// Signs `id` out, with whoever is under them. If anybody's left the picker comes up: **the next person's account
    /// never opens by itself.** It finishes even if nobody waits for it.
    pub fn sign_out(self: &Arc<Self>, id: &AccountId) -> crate::Task<()> {
        let (me, id) = (self.clone(), id.clone());
        self.turn();
        let out = self.work.to_the_end(async move { me.let_go(&id).await });
        self.work.spawn(async move { _ = out.await })
    }

    async fn let_go(self: Arc<Self>, id: &AccountId) {
        let _moving = self.moving.lock().await;
        let Some(who) = self.account(id) else { return };
        let going: Vec<_> = self.with(id).into_iter().chain([who]).collect();
        let is_going = |id: &AccountId| going.iter().any(|a| a.id == *id);
        let in_use = self.look().in_use.clone();
        if in_use.as_ref().is_some_and(is_going) {
            self.move_to(None).await;
        }
        let mut logins = vec![];
        for a in &going {
            logins.extend(self.who_quietly(&a.id).await);
        }
        saved(self.list.remove(&going));
        let left = self.edit(|all| {
            all.retain(|a| !is_going(&a.id));
            all.len()
        });
        if left == 0 {
            self.prefs.set(Store::Portable, LAST_SERVER, None);
            self.prefs.set(Store::Portable, LAST_NAME, None);
        }
        match accounts::after_signing_out(left, self.look().in_use.is_some()) {
            Opens::SignedOut => self.show(Stage::LogIn(Form::default())),
            Opens::Picker => self.show(Stage::Picker { can_cancel: false }),
            _ => {}
        }
        for a in &going {
            lock(&self.passwords).remove(&a.id);
            for name in [login_name(&a.id), lock_name(&a.id)] {
                self.secrets.remove(&name).await;
            }
            for t in self.theirs() {
                t.forget(&a.id).await;
            }
            self.seat.clients.forget(&Who::account(a.id.clone(), a.login(Secret::new(""))));
        }
        for who in &logins {
            self.theirs().iter().for_each(|t| t.signed_out(who));
        }
    }

    // -- another device's music (`connect::host`)

    /// Somebody's music is arriving from another device: whoever's in use is put away, and so is any page that asks.
    pub async fn make_way(self: &Arc<Self>, visitor: Login) {
        self.turn();
        let _moving = self.moving.lock().await;
        self.move_to(None).await;
        self.put_visitor_away().await;
        self.seat.visitor(Some(visitor));
        self.show(Stage::Visitor);
    }

    /// The same for one of these as for somebody who's signed in: their music stops, and nothing of theirs stays.
    async fn put_visitor_away(&self) {
        let was = self.seat.in_use.borrow().visitor.clone();
        if let Some(was) = was {
            for t in &self.theirs() {
                t.leave(&was).await;
            }
            self.seat.visitor(None);
        }
    }

    /// It has ended. Whoever uses this next says who they are, unless somebody's already typing their login.
    pub async fn visitor_left(self: &Arc<Self>) {
        let _moving = self.moving.lock().await;
        self.put_visitor_away().await;
        if self.look().stage == Stage::Visitor {
            let anyone = !self.look().accounts.is_empty();
            self.show(if anyone { Stage::Picker { can_cancel: false } } else { Stage::LogIn(self.form(None)) });
        }
    }
}

enum Kept {
    Left,
    Not(Error),
}

impl Kept {
    fn unwrap_or_failed(self, url: String) -> NotIn {
        match self {
            Kept::Left => NotIn::Left,
            Kept::Not(error) => NotIn::Failed { url, error, api_key: false },
        }
    }
}

/// None of Seiðr's own playlists are `user`'s yet. Also if the server can't say.
async fn has_no_lists(client: &Client, user: &str) -> bool {
    match client.strict.playlists().await {
        Ok(all) => !all.into_inner().iter().any(|p| names::is_hidden(&p.name) && p.owned_by(user)),
        Err(_) => true,
    }
}

fn login_name(id: &AccountId) -> String {
    format!("login:{}", id.key())
}

async fn takes_api_keys(client: &Client) -> bool {
    let found = client.strict.extensions().await;
    found.is_ok_and(|all| all.iter().any(|e| e.name == "apiKeyAuthentication"))
}

fn saved(done: rusqlite::Result<()>) {
    if let Err(e) = done {
        log::error!("the accounts can't be saved: {e}");
    }
}
