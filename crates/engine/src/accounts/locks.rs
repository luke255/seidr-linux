//! Codes: setting one, and getting past it. The code is a secret, `lock:<account key>`; that there is one is in the list, so
//! an account is still locked when the keyring isn't there to ask.

use std::sync::Arc;
use std::time::Duration;

use seidr_core::accounts::Account;
use seidr_core::locks::{self, Lock};
use seidr_core::server::model::Playlist;
use seidr_core::server::{AccountId, Error, Login, Secret};

use super::{Accounts, Stage, login_name};
use crate::clock::now_ms;
use crate::db::{Store, own_by_id};
use crate::lock;
use crate::secrets::Unread;
use crate::session::Who;

const WRONG: &str = "lock_wrong";
const UNTIL: &str = "lock_until";
/// Of their password, typed to take a lock off elsewhere: a code that's set here, or taken off, forgives the lock's.
const WRONG_PASSWORD: &str = "password_wrong";
const UNTIL_PASSWORD: &str = "password_until";

/// What wrong tries count under.
#[derive(Clone, Copy)]
struct Tries {
    wrong: &'static str,
    until: &'static str,
}

const AT_THE_LOCK: Tries = Tries { wrong: WRONG, until: UNTIL };
const ELSEWHERE: Tries = Tries { wrong: WRONG_PASSWORD, until: UNTIL_PASSWORD };

/// Somebody's waiting at the other device: what the server last said will do.
const LISTS: Duration = Duration::from_secs(6);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tried {
    /// It's right. At a lock, their account is opening.
    In,
    Wrong,
    /// Too many wrong ones: [`Accounts::must_wait`].
    Wait,
    /// The keyring won't open, so there's nothing to compare it with.
    Shut,
    /// It isn't the password that's saved, and the server couldn't be asked about it. Doesn't count as a try.
    NoAnswer(Error),
}

pub(super) fn lock_name(id: &AccountId) -> String {
    format!("lock:{}", id.key())
}

impl Accounts {
    /// How long until `id` may be tried again. It outlasts a restart.
    pub fn must_wait(&self, id: &AccountId) -> Option<Duration> {
        self.wait_of(id, AT_THE_LOCK)
    }

    /// The same for [`Accounts::is_password`].
    pub fn must_wait_with_password(&self, id: &AccountId) -> Option<Duration> {
        self.wait_of(id, ELSEWHERE)
    }

    fn wait_of(&self, id: &AccountId, tries: Tries) -> Option<Duration> {
        let until = self.prefs.get(Store::Device, &own_by_id(tries.until, id))?;
        locks::left(until.parse().ok()?, now_ms())
    }

    fn wrong(&self, id: &AccountId, tries: Tries) -> Tried {
        let (count, until) = (own_by_id(tries.wrong, id), own_by_id(tries.until, id));
        let n = self.prefs.get(Store::Device, &count).and_then(|n| n.parse().ok()).unwrap_or(0u32).saturating_add(1);
        self.prefs.set(Store::Device, &count, Some(&n.to_string()));
        let Some(wait) = locks::wait_after(n) else { return Tried::Wrong };
        let end = now_ms().saturating_add(wait.as_millis() as i64);
        self.prefs.set(Store::Device, &until, Some(&end.to_string()));
        Tried::Wait
    }

    fn forgive(&self, id: &AccountId, tries: Tries) {
        for name in [tries.wrong, tries.until] {
            self.prefs.set(Store::Device, &own_by_id(name, id), None);
        }
    }

    /// Asks for `code` before `id`'s account opens here, from now on. False: it isn't four digits.
    pub async fn set_lock(self: &Arc<Self>, id: &AccountId, code: String) -> bool {
        let (me, id) = (self.clone(), id.clone());
        let set = async move {
            let _trying = me.trying.lock().await;
            let mut salt = [0; 16];
            getrandom::fill(&mut salt).expect("the system's random numbers");
            let Some(lock) = me.work.blocking(move || Lock::new(&code, salt)).await else { return false };
            me.secrets.put(&lock_name(&id), &Secret::new(lock.write())).await;
            me.change(&id, |a| a.locked = true);
            me.forgive(&id, AT_THE_LOCK);
            // They may have signed out while it was being made.
            if me.account(&id).is_none() {
                me.secrets.remove(&lock_name(&id)).await;
            }
            true
        };
        self.work.to_the_end(set).await.unwrap_or(false)
    }

    pub async fn remove_lock(self: &Arc<Self>, id: &AccountId) {
        let (me, id) = (self.clone(), id.clone());
        self.work.to_the_end(async move { me.take_lock_off(&id).await }).await;
    }

    async fn take_lock_off(&self, id: &AccountId) {
        self.change(id, |a| a.locked = false);
        self.secrets.remove(&lock_name(id)).await;
        self.forgive(id, AT_THE_LOCK);
    }

    /// `id` has a code here, but it went with an old keyring: nothing would ever open it but the password.
    pub(super) async fn drop_a_lost_lock(&self, a: &Account) {
        if a.locked && self.secrets.get(&lock_name(&a.id)).await == Ok(None) {
            self.take_lock_off(&a.id).await;
        }
    }

    /// Opens `id`'s account if `code` is its code.
    pub async fn try_code(self: &Arc<Self>, id: &AccountId, code: String) -> Tried {
        let (me, id) = (self.clone(), id.clone());
        // To the end, or leaving the page in time would make a try cost nothing.
        let tried = async move {
            // One at a time, or tries made at once would count as one.
            let _trying = me.trying.lock().await;
            if me.must_wait(&id).is_some() {
                return Tried::Wait;
            }
            let kept = match me.secrets.get(&lock_name(&id)).await {
                Err(Unread) => {
                    // It may only want its password.
                    me.secrets.clone().try_again().await;
                    me.secrets.get(&lock_name(&id)).await
                }
                kept => kept,
            };
            let Ok(kept) = kept else { return Tried::Shut };
            let kept = kept.and_then(|s| Lock::read(s.expose()));
            let right = me.work.blocking(move || kept.is_some_and(|lock| lock.opens(&code))).await;
            if !right {
                return me.wrong(&id, AT_THE_LOCK);
            }
            me.forgive(&id, AT_THE_LOCK);
            me.unlocked(&id);
            Tried::In
        };
        self.work.to_the_end(tried).await.unwrap_or(Tried::Shut)
    }

    /// For a forgotten code: `id`'s password for the server, which takes the lock off and opens the account. The one that's
    /// saved will do offline; if it's been changed since, the server says.
    pub async fn try_password(self: &Arc<Self>, id: &AccountId, password: Secret) -> Tried {
        let (me, id) = (self.clone(), id.clone());
        // To the end, or leaving the page in time would make a try cost nothing.
        let tried = async move {
            let _trying = me.trying.lock().await;
            if me.must_wait(&id).is_some() {
                return Tried::Wait;
            }
            let Some(who) = me.who(&id) else { return Tried::Shut };
            if who.login.password != password {
                let login = Login { password: password.clone(), ..who.login };
                match me.takes(&login).await {
                    Ok(()) => {}
                    Err(e) if e.login_refused() => return me.wrong(&id, AT_THE_LOCK),
                    Err(e) => return Tried::NoAnswer(e),
                }
                lock(&me.passwords).insert(id.clone(), password.clone());
                me.secrets.put(&login_name(&id), &password).await;
            }
            me.take_lock_off(&id).await;
            me.unlocked(&id);
            Tried::In
        };
        self.work.to_the_end(tried).await.unwrap_or(Tried::Shut)
    }

    /// Whether `password` is `id`'s, for what isn't their lock here: the one that's saved or, if it's been changed since,
    /// what the server says. Wrong ones add up to a wait of their own ([`Accounts::must_wait_with_password`]).
    pub async fn is_password(self: &Arc<Self>, id: &AccountId, password: Secret) -> Tried {
        let (me, id) = (self.clone(), id.clone());
        let tried = async move {
            let _trying = me.trying.lock().await;
            if me.must_wait_with_password(&id).is_some() {
                return Tried::Wait;
            }
            let Some(who) = me.who(&id) else { return Tried::Shut };
            if who.login.password != password {
                match me.takes(&Login { password, ..who.login }).await {
                    Ok(()) => {}
                    Err(e) if e.login_refused() => return me.wrong(&id, ELSEWHERE),
                    Err(e) => return Tried::NoAnswer(e),
                }
            }
            me.forgive(&id, ELSEWHERE);
            Tried::In
        };
        self.work.to_the_end(tried).await.unwrap_or(Tried::Shut)
    }

    /// Another device has taken `id`'s lock off, if that's `still` waited for: their account opens, as with its password.
    pub(crate) async fn take_forgotten_off(
        self: &Arc<Self>,
        id: &AccountId,
        still: impl FnOnce() -> bool + Send + 'static,
    ) -> bool {
        let (me, id) = (self.clone(), id.clone());
        let off = async move {
            let _trying = me.trying.lock().await;
            if !still() {
                return false;
            }
            me.take_lock_off(&id).await;
            me.unlocked(&id);
            true
        };
        self.work.to_the_end(off).await.unwrap_or(false)
    }

    /// The server's playlists as `id` sees them, or as they last did: they say whose each device is. None: they can't be
    /// asked for, and there are none.
    pub(crate) async fn lists_of(&self, id: &AccountId) -> Option<Vec<Playlist>> {
        let who = self.who_quietly(id).await?;
        let client = self.seat.clients.of(&who);
        match tokio::time::timeout(LISTS, client.strict.playlists()).await {
            Ok(Ok(lists)) => Some(lists.into_inner()),
            _ => client.screens.playlists_seen().await,
        }
    }

    /// Opens it, unless they've gone to somebody else meanwhile.
    pub(super) fn unlocked(self: &Arc<Self>, id: &AccountId) {
        if !matches!(self.look().stage, Stage::Code { id: on, .. } if on == *id) {
            return;
        }
        let (me, turn, id) = (self.clone(), self.turn(), id.clone());
        self.work.spawn(async move { me.open(id, turn).await }).detach();
    }

    #[cfg(test)]
    pub(super) fn set_locked(&self, id: &AccountId, locked: bool) {
        self.change(id, |a| a.locked = locked);
    }

    async fn takes(&self, login: &Login) -> Result<(), Error> {
        let trying = Who::trying(login.clone());
        let said = self.seat.clients.of(&trying).strict.ping().await.map(drop);
        self.seat.clients.forget(&trying);
        said
    }
}
