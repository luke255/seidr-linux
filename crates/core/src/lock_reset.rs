//! Who may take a forgotten code's lock off from another device: one in use as the same account, or as the grown-up who
//! added it. Android's `LockReset.kt`. Whose a device is, only the server's lists say ([`devices`]).

use crate::accounts::Account;
use crate::connect::text::{same_user, trim};
use crate::server::model::Playlist;
use crate::synced::devices;

/// Who can take `locked`'s lock off from elsewhere, by username, the account itself first. `here`: everyone signed in on the
/// device it's locked on.
pub fn who(locked: &Account, here: &[Account]) -> Vec<String> {
    let grown_up = locked.kid_of.as_deref().map(trim).filter(|g| !g.is_empty());
    if locked.guest {
        // It keeps no list, so the only one that can vouch for a device it's on is the grown-up's, if they're on it too.
        let is_here = |g: &&str| here.iter().any(|a| a.id.pool() == locked.id.pool() && same_user(&a.username, g));
        return grown_up.filter(is_here).map(str::to_owned).into_iter().collect();
    }
    std::iter::once(trim(&locked.username)).chain(grown_up).map(str::to_owned).collect()
}

/// The locked device: whether somebody in use as `user`, on the device whose key is `key`, may take `locked`'s lock off.
pub fn may_open(locked: &Account, user: &str, key: &[u8], lists: &[Playlist], now: i64) -> bool {
    let theirs = !locked.guest && same_user(user, &locked.username);
    let grown_ups = locked.kid_of.as_deref().is_some_and(|g| same_user(user, g));
    (theirs || grown_ups) && devices::is_theirs(lists, user, None, key, now)
}

/// The other device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum May {
    Yes,
    /// Nobody's in use, or the picker or a lock is up, or it's the guest account.
    No,
    /// Once they've typed the account's password, there and then: it may be anyone ([`anyones`]).
    Password,
}

/// Whether this device may take locks off elsewhere for `me`, who's using it.
pub fn may_allow(me: Option<&Account>, asking: bool, anyones: bool) -> May {
    match me {
        Some(me) if !me.guest && !asking => {
            if anyones {
                May::Password
            } else {
                May::Yes
            }
        }
        _ => May::No,
    }
}

/// Whether whoever's using this device only says who they are, a kid as their parent, say. So it is where it asks who's
/// listening (`by_itself`, as a TV does), or has ever been told whether to (`choice`): turning that off takes no more than
/// picking somebody, and so does putting a lock on them, so neither makes any difference. A device several people share
/// that has never asked isn't one (Luke, 27 December 2026).
pub fn anyones(by_itself: bool, choice: Option<bool>) -> bool {
    by_itself || choice.is_some()
}

/// The other device: whether `key` is one the server knows at all. If not, it isn't told who's asking.
pub fn is_known(lists: &[Playlist], key: &[u8], now: i64) -> bool {
    devices::is_anyones(lists, key, now)
}

/// The other device, in use as `me`: whether the one with `key` can be the one `account` is locked on, called `device`. The
/// guest account keeps no list, so being one of `me`'s own does as well.
pub fn is_where(lists: &[Playlist], account: &str, me: &str, device: &str, key: &[u8], now: i64) -> bool {
    [account, me].into_iter().any(|user| devices::is_theirs(lists, user, Some(device), key, now))
}

#[cfg(test)]
mod tests;
