//! 32 random bytes in someone's private `Seidr: Settings`, made by whichever of their devices finds none. With the password
//! it makes Connect's keys (`connect::OwnKeys`), so what those show the network is no use for guessing the password. An
//! admin can read it, but it's worth nothing without the password.

use zeroize::{Zeroize, Zeroizing};

use super::{Set, Setting};
use crate::connect::json::Value;
use crate::share::notes::{key_bytes, key_text};

/// In [`super::List::Settings`].
pub const NAME: &str = "connect";

/// What a person's devices know each other by, over and above the password.
#[derive(Clone, PartialEq, Eq)]
pub enum OwnSecret {
    /// The server hasn't been asked yet. Never treated as [`OwnSecret::None`]: anything that keeps the server from being
    /// reached would then do for a weaker key.
    Unknown,
    /// There's none to be had: the guest account writes nothing, and this server can't keep one. The password alone, then.
    None,
    Kept(Zeroizing<[u8; 32]>),
}

/// Never the secret.
impl std::fmt::Debug for OwnSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            OwnSecret::Unknown => "Unknown",
            OwnSecret::None => "None",
            OwnSecret::Kept(_) => "Kept(…)",
        })
    }
}

impl OwnSecret {
    /// `cant`: the server has said it can't keep one. That never undoes one there has been.
    pub fn of(guest: bool, known: &Set, cant: bool) -> OwnSecret {
        match read(known) {
            _ if guest => OwnSecret::None,
            Some(secret) => OwnSecret::Kept(secret),
            None if cant => OwnSecret::None,
            None => OwnSecret::Unknown,
        }
    }
}

pub fn read(set: &Set) -> Option<Zeroizing<[u8; 32]>> {
    let mut bytes = key_bytes(set.get(NAME)?.value.as_word()?)?;
    let secret = <[u8; 32]>::try_from(bytes.as_slice()).ok().map(Zeroizing::new);
    bytes.zeroize();
    secret
}

/// `set` with a new one, `random`. If two devices each make one, the newer is everybody's, as with any setting.
pub fn make(set: &Set, random: &[u8; 32], now: i64) -> Set {
    let past = set.get(NAME).map_or(0, |was| was.at).saturating_add(1);
    let mut out = set.clone();
    out.insert(NAME.into(), Setting::new(Value::text(key_text(random)), now.max(past)));
    out
}
