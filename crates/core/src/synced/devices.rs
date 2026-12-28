//! Whose each device is, as the server vouches for it. Every device puts its long-term key's fingerprint in the public list
//! of everyone signed in on it ([`List::Profile`]), under its Connect id, and only they can write there. So a device that
//! shows it holds the key (its handshake) is one of theirs, however it was reached: nothing here rests on the network, or on
//! what anything says of itself.
//!
//! An entry is written again each month, and counts for three: a device that's lost, or has an old password, can't renew its
//! own. Signing out takes it back.

use std::collections::BTreeMap;

use super::{List, Set, Setting};
use crate::connect::json::Value;
use crate::connect::keys::fingerprint;
use crate::connect::text::same_user;
use crate::server::model::Playlist;

const PREFIX: &str = "device:";
const DAY_MS: i64 = 24 * 60 * 60_000;
pub const RENEW_MS: i64 = 30 * DAY_MS;
pub const COUNTS_MS: i64 = 90 * DAY_MS;

pub fn is_one(name: &str) -> bool {
    name.starts_with(PREFIX)
}

/// `set` with the device `id` in it by `fingerprint`; as it was, unless that's new or due again.
pub fn put(set: &Set, id: &str, fingerprint: &str, now: i64) -> Set {
    let (name, value) = (format!("{PREFIX}{id}"), Value::text(fingerprint));
    let was = set.get(&name);
    if was.is_some_and(|w| w.value.same(&value) && now.saturating_sub(w.at) < RENEW_MS) {
        return set.clone();
    }
    with(set, name, value, now)
}

/// `set` with the device `id` taken back, for the others to hear of. None if it isn't there.
pub fn take_back(set: &Set, id: &str, now: i64) -> Option<Set> {
    let name = format!("{PREFIX}{id}");
    set.get(&name).filter(|w| !w.value.is_null())?;
    Some(with(set, name, Value::NULL, now))
}

fn with(set: &Set, name: String, value: Value<'static>, now: i64) -> Set {
    let past = set.get(&name).map_or(0, |w| w.at).saturating_add(1);
    let mut out = set.clone();
    out.insert(name, Setting::new(value, now.max(past)));
    out
}

/// The fingerprints `set` has that still count, by device.
pub fn read(set: &Set, now: i64) -> BTreeMap<String, String> {
    let counts = |s: &&Setting| now.saturating_sub(s.at) < COUNTS_MS;
    set.iter()
        .filter_map(|(name, s)| {
            Some((name.strip_prefix(PREFIX)?.into(), counts(&s).then_some(s)?.value.as_text()?.into()))
        })
        .collect()
}

/// Whether `key` is any device's at all that somebody's signed in on, going by the server's `lists`.
pub fn is_anyones(lists: &[Playlist], key: &[u8], now: i64) -> bool {
    let fingerprint = fingerprint(key);
    let profiles = lists.iter().filter(|l| List::of(&l.name) == Some(List::Profile) && l.owner.is_some());
    profiles.flat_map(|l| read(&super::read(List::Profile, l.comment.as_deref()), now)).any(|(_, f)| f == fingerprint)
}

/// Whether `key` is one of `user`'s devices', going by the server's `lists`: the one called `device`, if it's said which.
pub fn is_theirs(lists: &[Playlist], user: &str, device: Option<&str>, key: &[u8], now: i64) -> bool {
    let fingerprint = fingerprint(key);
    lists
        .iter()
        .filter(|l| List::of(&l.name) == Some(List::Profile) && l.owner.as_deref().is_some_and(|o| same_user(o, user)))
        .flat_map(|l| read(&super::read(List::Profile, l.comment.as_deref()), now))
        .any(|(id, f)| f == fingerprint && device.is_none_or(|d| d == id))
}
