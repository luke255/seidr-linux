//! Taking a forgotten code's lock off from another device. Android's `LockCall.kt`. What the two say, once each has shown
//! the other its long-term key ([`With::Met`]):
//!
//! ```text
//! other → locked   Vouch    who's using it
//! locked → other   Locked   whose lock, on which device; or Ended
//! other → locked   Unlock   once its user has said yes
//! locked → other   SignedIn
//! ```
//!
//! Neither takes the other's word for whose it is: the server's lists say ([`lock_reset`]), and by which id they know the
//! key. **The question names the device as it names itself on the line**: anything near can advertise another name, and pass
//! the call on. No password goes over, and there's nothing to guess, so nothing here counts as a wrong try.

use std::time::Duration;

use seidr_core::accounts::Account;
use seidr_core::connect::text::{is_blank, same_user};
use seidr_core::lock_reset::{self, May};

use super::door::Caller;
use super::*;

/// For what the locked one has to say: it may have to ask the server first.
const ANSWER: Duration = Duration::from_secs(20);
/// To say a lock may come off, a password typed and all.
const ASK: Duration = Duration::from_secs(300);
const VOUCH: Duration = Duration::from_secs(10);

/// "Forgot your code?" is open for an account.
pub(super) struct Forgotten {
    account: Account,
    /// One caller at a time, of those who may.
    line: tokio::sync::Mutex<()>,
    off: watch::Sender<bool>,
}

/// While this is kept, another device may take the lock off.
pub struct Forgot {
    connect: Weak<Connect>,
    which: Arc<Forgotten>,
}

impl Forgot {
    /// Returns once somebody has.
    pub async fn taken_off(&self) {
        // The sender's in `which`, so it can't have gone.
        _ = self.which.off.subscribe().wait_for(|off| *off).await;
    }
}

impl Drop for Forgot {
    fn drop(&mut self) {
        let Some(connect) = self.connect.upgrade() else { return };
        lock(&connect.forgotten).take_if(|f| Arc::ptr_eq(f, &self.which));
        connect.again.notify_one();
    }
}

/// Whether whoever's here wants a lock taken off elsewhere. With `password`, only once they've typed the one of whoever's in
/// use ([`Accounts::is_password`]): it may be anyone.
#[derive(Debug)]
pub struct LockAsk {
    pub account: String,
    pub device: String,
    pub password: Option<AccountId>,
    pub answer: Answer,
}

/// How that went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockOff {
    Off { account: String, device: String },
    Cancelled,
    Failed(String),
}

enum Asked {
    Off(String, String),
    Cancelled,
    /// The server doesn't say whose the other device is, or not that it's who it says.
    Unknown,
    Refused(String),
}

impl Connect {
    // -- the locked one

    /// `id`'s "Forgot your code?" has opened.
    pub fn forgot(self: &Arc<Self>, id: &AccountId) -> Option<Forgot> {
        let account = self.p.accounts.upgrade()?.account(id)?;
        let which =
            Arc::new(Forgotten { account, line: tokio::sync::Mutex::default(), off: watch::Sender::new(false) });
        *lock(&self.forgotten) = Some(which.clone());
        self.again.notify_one();
        Some(Forgot { connect: self.me.clone(), which })
    }

    /// Who can take `id`'s lock off from another device, as they're called here, themselves first. Nobody, if others can't
    /// find this one.
    pub fn who_can_help(&self, id: &AccountId) -> Vec<String> {
        let Some(accounts) = self.p.accounts.upgrade().filter(|_| self.welcomes.borrow().is_some()) else {
            return vec![];
        };
        let here = accounts.watch().borrow().accounts.clone();
        let Some(locked) = here.iter().find(|a| a.id == *id) else { return vec![] };
        let is = |a: &&Account, user: &str| a.id.pool() == id.pool() && same_user(&a.username, user);
        let named = |user: String| here.iter().find(|a| is(a, &user)).map_or(user.clone(), |a| a.name().to_owned());
        lock_reset::who(locked, &here).into_iter().map(named).collect()
    }

    pub(super) fn is_forgotten(&self) -> bool {
        lock(&self.forgotten).is_some()
    }

    /// Whoever's called has shown they have `key`.
    pub(super) async fn answer_for_a_lock(
        self: &Arc<Self>,
        key: &[u8],
        (mut mouth, mut ear): (Mouth, Ear),
        caller: &Caller,
    ) -> Result<(), Trouble> {
        let which = lock(&self.forgotten).clone().ok_or(Trouble::Unexpected)?;
        let accounts = self.p.accounts.upgrade().ok_or(Trouble::Unexpected)?;
        let Message::Vouch { user } = ear.next_within(VOUCH).await? else { return Err(Trouble::Unexpected) };
        // Not known is not the same as not theirs.
        let lists = accounts.lists_of(&which.account.id).await.ok_or(Trouble::NotKnownYet)?;
        let device = self.named();
        if !lock_reset::may_open(&which.account, &user, key, &lists, clock::now_ms()) {
            log::info!("a forgotten code: not theirs to take off");
            return mouth.say(&Message::Ended { reason: self.words(&Say::LockNotTheirs { device }) }).await;
        }
        // Not before it's known they may: whoever may not would keep the others waiting.
        let Ok(_line) = which.line.try_lock() else { return Err(Trouble::Busy) };
        let account = which.account.name().to_owned();
        mouth.say(&Message::Locked { account, id: self.id.clone(), name: device.clone() }).await?;
        let wait = self.p.pace.limit(ASK + Duration::from_secs(10));
        caller.within(wait);
        let Message::Unlock = ear.next_within(wait).await? else { return Err(Trouble::Unexpected) };
        let (me, its) = (self.clone(), which.clone());
        // Forgot may have been closed, or opened again, since.
        let still = move || lock(&me.forgotten).take_if(|f| Arc::ptr_eq(f, &its)).is_some();
        let off = accounts.take_forgotten_off(&which.account.id, still).await;
        if off {
            which.off.send_replace(true);
            self.again.notify_one();
        }
        log::info!("a forgotten code: {}", if off { "the lock's off" } else { "nobody's asking any more" });
        mouth.say(&Message::SignedIn { error: (!off).then(|| self.words(&Say::LockClosed { device })) }).await
    }

    // -- the other one

    /// Whether whoever's using this device may take locks off elsewhere.
    pub fn may_take_locks_off(&self) -> May {
        let Some(accounts) = self.p.accounts.upgrade() else { return May::No };
        let now = accounts.watch().borrow().clone();
        lock_reset::may_allow(
            now.account_in_use(),
            self.is_asking(),
            lock_reset::anyones(false, accounts.asks_choice()),
        )
    }

    /// A lock to be taken off, waiting for someone here to say so.
    pub fn lock_ask(&self) -> watch::Receiver<Option<Arc<LockAsk>>> {
        self.lock_ask.subscribe()
    }

    /// Takes the lock off on `peer`, where a code's been forgotten, as whoever's in use. They're asked first, once it's
    /// known whose it is and where ([`Connect::lock_ask`]).
    pub async fn take_lock_off(self: &Arc<Self>, peer: Peer) -> LockOff {
        let me = self.clone();
        self.p.work.spawn(async move { me.take_it_off(&peer).await }).await
    }

    async fn take_it_off(&self, peer: &Peer) -> LockOff {
        let failed = |say: Say| LockOff::Failed(self.words(&say));
        let device = || peer.name.clone();
        let may = self.may_take_locks_off();
        let who = self.p.in_use.borrow().account.clone();
        let (Some(who), Some(accounts)) = (who, self.p.accounts.upgrade()) else { return LockOff::Cancelled };
        let Some(id) = who.id().filter(|_| may != May::No) else { return LockOff::Cancelled };
        // Without any, nobody's known, and it says so.
        let lists = accounts.lists_of(id).await.unwrap_or_default();
        let stream = match self.reach(peer).await {
            Ok(stream) => stream,
            Err(e) => {
                log::info!("couldn't reach a device whose code's forgotten: {e}");
                return failed(Say::Unreachable { device: device() });
            }
        };
        let password = (may == May::Password).then(|| id.clone());
        let line = async {
            let handshake = Handshake::meet(self.identity().await.clone(), random());
            tokio::time::timeout(READ, shake(stream, handshake)).await.unwrap_or(Err(Trouble::Late))
        };
        let asked = match line.await {
            Ok((mouth, ear, With::Met { key, .. })) => {
                let user = who.login.username.trim();
                self.ask_for_a_lock((mouth, ear), &key, peer, user, &lists, password).await
            }
            Ok(_) => Err(Trouble::Unexpected),
            Err(e) => Err(e),
        };
        match asked {
            Ok(Asked::Off(account, device)) => LockOff::Off { account, device },
            Ok(Asked::Cancelled) => LockOff::Cancelled,
            Ok(Asked::Unknown) => failed(Say::LockUnknown { device: device() }),
            Ok(Asked::Refused(why)) => LockOff::Failed(why),
            Err(e) => {
                log::info!("couldn't take a lock off: {e}");
                failed(Say::LostConnection { device: device() })
            }
        }
    }

    async fn ask_for_a_lock(
        &self,
        (mut mouth, mut ear): (Mouth, Ear),
        key: &[u8],
        peer: &Peer,
        me: &str,
        lists: &[Playlist],
        password: Option<AccountId>,
    ) -> Result<Asked, Trouble> {
        if !lock_reset::is_known(lists, key, clock::now_ms()) {
            return Ok(Asked::Unknown);
        }
        mouth.say(&Message::Vouch { user: me.into() }).await?;
        let (account, id, name) = match ear.next_within(ANSWER).await? {
            Message::Locked { account, id, name } => (account, id, name),
            Message::Ended { reason } => return Ok(Asked::Refused(reason)),
            _ => return Err(Trouble::Unexpected),
        };
        if id != peer.id || !lock_reset::is_where(lists, &account, me, &id, key, clock::now_ms()) {
            return Ok(Asked::Unknown);
        }
        let device = if is_blank(&name) { peer.name.clone() } else { name };
        let (answer, answered) = Answer::new();
        let ask = Arc::new(LockAsk { account: account.clone(), device: device.clone(), password, answer });
        {
            let _up = Up::new(&self.lock_ask, ask);
            tokio::select! {
                yes = answered => if !yes.unwrap_or(false) { return Ok(Asked::Cancelled) },
                // Nothing's due from them, so they've hung up.
                said = ear.next() => return Err(said.err().unwrap_or(Trouble::Unexpected)),
                () = tokio::time::sleep(self.p.pace.limit(ASK)) => return Ok(Asked::Cancelled),
            }
        }
        mouth.say(&Message::Unlock).await?;
        match ear.next_within(ANSWER).await? {
            Message::SignedIn { error: None } => Ok(Asked::Off(account, device)),
            Message::SignedIn { error: Some(why) } => Ok(Asked::Refused(why)),
            _ => Err(Trouble::Unexpected),
        }
    }
}

#[cfg(test)]
mod tests;
