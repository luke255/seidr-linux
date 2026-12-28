//! Connect's keys. Pure functions of a login, or of two devices' keys and nonces.

use std::fmt;

use hmac::{Hmac, KeyInit, Mac};
use p256::pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePrivateKey, EncodePublicKey};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use super::text::{hex, user_key};

/// 32 secret bytes, wiped when done with.
pub(crate) type Bytes32 = Zeroizing<[u8; 32]>;

/// How slow a guess at a password is: about 0.3 s on a phone.
const ROUNDS: u32 = 600_000;

/// The same on every device signed in as this user. The server's address isn't in it: one device may reach it over the
/// LAN and another over Tailscale. As good as the password to anyone on the network, so it's kept encrypted.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct AccountKey([u8; 32]);

impl fmt::Debug for AccountKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccountKey(…)")
    }
}

impl PartialEq for AccountKey {
    fn eq(&self, other: &AccountKey) -> bool {
        self.0.ct_eq(&other.0).into()
    }
}

impl Eq for AccountKey {}

impl AccountKey {
    /// Takes a good part of a second, on purpose: do it off the main thread, once per login, and keep the result.
    pub fn derive(username: &str, password: &str) -> AccountKey {
        // As hex, so no provider's choice of character encoding can change it.
        let password = Zeroizing::new(hex(&*sha256(&[password.as_bytes()])));
        let salt = [b"seidr-connect/2\0", user_key(username).as_bytes()].concat();
        let mut key = AccountKey([0; 32]);
        pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, ROUNDS, &mut key.0);
        key
    }

    /// One that was kept. Must be 32 bytes.
    pub fn from_bytes(bytes: &[u8]) -> Option<AccountKey> {
        bytes.try_into().ok().map(AccountKey)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// What the advert carried up to protocol 6, only to know such a device by. Anyone near could guess at the password
    /// with it, so it's never said.
    pub fn old_tag(&self) -> String {
        hex(mac(&self.0, &[b"tag"]).get(..6).unwrap_or_default())
    }
}

/// What this person's devices know each other by on the network: from the account's key and the secret their list on the
/// server keeps ([`crate::synced::secret`]), so that nothing seen or recorded there is any use for guessing the password.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct OwnKeys {
    tag: String,
    key: [u8; 32],
}

impl fmt::Debug for OwnKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OwnKeys(…)")
    }
}

impl PartialEq for OwnKeys {
    fn eq(&self, other: &OwnKeys) -> bool {
        self.key.ct_eq(&other.key).into()
    }
}

impl Eq for OwnKeys {}

impl OwnKeys {
    /// `secret`: None only if there's none to be had. While it isn't known yet there are no keys.
    pub fn of(account: &AccountKey, secret: Option<&[u8; 32]>) -> OwnKeys {
        let known = extract(secret.unwrap_or(&[0; 32]), &account.0);
        let tag = expand(&known, b"seidr-connect/3 tag");
        OwnKeys { tag: hex(tag.get(..6).unwrap_or_default()), key: *expand(&known, b"seidr-connect/3 key") }
    }

    /// What the advert carries, so other accounts' devices can be skipped. Anyone near sees it.
    pub fn tag(&self) -> &str {
        &self.tag
    }

    #[cfg(test)]
    pub(crate) fn recorded(tag: &str, key: [u8; 32]) -> OwnKeys {
        OwnKeys { tag: tag.into(), key }
    }

    #[cfg(test)]
    pub(crate) fn key(&self) -> &[u8; 32] {
        &self.key
    }
}

/// Tells logins apart on this device without the cost of [`AccountKey::derive`]. A fast hash of the password: never sent,
/// advertised or logged.
pub fn login_id(username: &str, password: &str) -> Bytes32 {
    sha256(&[b"seidr-login\0", user_key(username).as_bytes(), b"\0", password.as_bytes()])
}

/// A device's long-term key, or a sender's for one connection: P-256.
#[derive(Clone)]
pub struct Identity {
    secret: p256::SecretKey,
    public: Vec<u8>,
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Identity({})", fingerprint(&self.public))
    }
}

impl Identity {
    /// From 32 fresh random bytes. None for the few that aren't a key (about one in four thousand million): draw again.
    pub fn new(random: &[u8; 32]) -> Option<Identity> {
        Identity::of(p256::SecretKey::from_slice(random).ok()?)
    }

    fn of(secret: p256::SecretKey) -> Option<Identity> {
        let public = secret.public_key().to_public_key_der().ok()?.into_vec();
        Some(Identity { secret, public })
    }

    /// As it's stored, encrypted (PKCS#8, as Android's).
    pub fn from_pkcs8(der: &[u8]) -> Option<Identity> {
        Identity::of(p256::SecretKey::from_pkcs8_der(der).ok()?)
    }

    pub fn to_pkcs8(&self) -> Option<Zeroizing<Vec<u8>>> {
        Some(self.secret.to_pkcs8_der().ok()?.to_bytes())
    }

    /// As others are given it: X.509 DER, 91 bytes.
    pub fn public(&self) -> &[u8] {
        &self.public
    }

    /// What only the two devices can work out. None unless `theirs` is a point on the curve.
    pub(crate) fn agree(&self, theirs: &[u8]) -> Option<Bytes32> {
        // Decoding checks it's on the curve and isn't the point at infinity.
        let theirs = p256::PublicKey::from_public_key_der(theirs).ok()?;
        let shared = self.secret.diffie_hellman(&theirs);
        Some(Zeroizing::new(<[u8; 32]>::try_from(shared.raw_secret_bytes().as_slice()).ok()?))
    }
}

/// Short, stable name for a public key, to remember a device by.
pub fn fingerprint(public: &[u8]) -> String {
    hex(sha256(&[public]).get(..16).unwrap_or_default())
}

/// The six digits both screens show, always in 0 to 9 whatever the language. From public values only: a device in the
/// middle has different keys on each side, and the commitment stops it choosing nonces that make the two codes agree.
pub fn code(c_key: &[u8], h_key: &[u8], c_nonce: &[u8], h_nonce: &[u8]) -> String {
    let h = sha256(&[&join(&[b"seidr-guest/code", c_key, h_key, c_nonce, h_nonce])]);
    let n = h.first_chunk::<4>().map_or(0, |b| u32::from_be_bytes(*b));
    format!("{:06}", n.checked_rem(1_000_000).unwrap_or_default())
}

/// The host's promise of its nonce, made before it sees the sender's.
pub(crate) fn commit(h_nonce: &[u8], c_key: &[u8], h_key: &[u8]) -> Bytes32 {
    sha256(&[&join(&[b"seidr-guest/commit", h_nonce, c_key, h_key])])
}

/// `shared`: from a key each side made for this one call.
pub(crate) fn own_session(own: &OwnKeys, shared: &Bytes32, c_key: &[u8], h_key: &[u8]) -> Bytes32 {
    expand(&extract(&own.key, &shared[..]), &join(&[b"seidr-connect/3 session", c_key, h_key]))
}

/// Up to protocol 6.
#[cfg(test)]
pub(crate) fn old_session(account: &AccountKey, c_nonce: &[u8], h_nonce: &[u8]) -> Bytes32 {
    mac(&account.0, &[b"session", c_nonce, h_nonce])
}

pub(crate) fn guest_session(shared: &Bytes32, c_key: &[u8], h_key: &[u8], c_nonce: &[u8], h_nonce: &[u8]) -> Bytes32 {
    mac(shared, &[&join(&[b"seidr-guest/session", c_key, h_key, c_nonce, h_nonce])])
}

pub(crate) fn share_session(shared: &Bytes32, session: &str, c_nonce: &[u8], h_nonce: &[u8]) -> Bytes32 {
    mac(shared, &[&join(&[b"seidr-share/session", session.as_bytes(), c_nonce, h_nonce])])
}

/// Each part with its length before it, so no two different lists of parts join the same.
fn join(parts: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for p in parts {
        // Nothing longer than a handshake's 1024-byte blob, or a session's name, comes here.
        out.extend(u32::try_from(p.len()).unwrap_or(u32::MAX).to_be_bytes());
        out.extend(*p);
    }
    out
}

pub(crate) fn sha256(parts: &[&[u8]]) -> Bytes32 {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p);
    }
    Zeroizing::new(h.finalize().into())
}

/// HKDF (RFC 5869), with SHA-256.
pub(super) fn extract(salt: &[u8; 32], from: &[u8]) -> Bytes32 {
    mac(salt, &[from])
}

/// Its first 32 bytes, which are all that's ever wanted.
pub(super) fn expand(known: &Bytes32, info: &[u8]) -> Bytes32 {
    mac(known, &[info, &[1]])
}

fn mac(key: &[u8; 32], parts: &[&[u8]]) -> Bytes32 {
    // HMAC fills a short key up with noughts to its hash's block, so this is the same key, at a size that can't be wrong.
    let mut block = Zeroizing::new([0; 64]);
    block.iter_mut().zip(key).for_each(|(b, k)| *b = *k);
    let mut m = Hmac::<Sha256>::new((&*block).into());
    for p in parts {
        m.update(p);
    }
    Zeroizing::new(m.finalize().into_bytes().into())
}
