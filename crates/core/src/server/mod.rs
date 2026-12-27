//! Talking to the server, without doing it: who as ([`Login`]), what's asked ([`Call`]), what comes back
//! ([`model`], [`native`]) and what can go wrong ([`Error`]). `seidr-engine`'s `server` does the asking.

mod call;
mod de;
mod error;
mod login;
pub mod model;
pub mod native;

pub use call::{
    Call, PlaylistChange, Signed, Starred, UNAVAILABLE, address, form, is_address, kept_key, native_address,
};
pub use error::{Error, Tls, Why};
pub use login::{AccountId, Login, Secret, same_user};

/// Lowercase hex, as every hash and salt here is written.
pub fn hex(bytes: impl AsRef<[u8]>) -> String {
    bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

pub fn md5(s: &str) -> String {
    use md5::{Digest, Md5};
    hex(Md5::digest(s.as_bytes()))
}
