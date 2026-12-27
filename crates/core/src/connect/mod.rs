//! Connect: music sent from one device to play on another on the same Wi-Fi, and the lines that shared queues and
//! settings also go over. The rules are at the top of Android's `connect/ConnectProtocol.kt` and in
//! `docs/parity/areas/CON.notes.md`; the answers proved against are `vectors/connect/` and `vectors/media/volume.json`.
//!
//! No sockets, clock or randomness here: bytes, times and random bytes come in as arguments. **Every nonce and key has to
//! be fresh from the system's own source of randomness, each time**: a repeated one gives a line's key away.
//!
//! | Module | What's in it |
//! | --- | --- |
//! | [`keys`] | [`AccountKey`] (slow: derive once, keep it, give it back with `from_bytes`), [`OwnKeys`] (from it and the account's secret: the advertised `tag`, and what own lines open with), [`Identity`] (this device's long-term key), `fingerprint`, the six-digit `code` |
//! | [`line`] | [`Handshake`] (dial or answer, fed with bytes) and the [`Line`] it ends in: [`Sealer::seal`] and [`Opener::next`] |
//! | [`message`] | [`Message`], [`RemoteOp`], [`State`], [`Peer`], [`QueueEntry`] and the versions |
//! | [`discovery`] | the mDNS service and TXT record, and what one that's found counts as |
//! | [`volume`] | [`VolumeRules`] and [`StepPacer`], for a host that can only nudge its volume |
//! | [`json`], [`text`] | JSON and text as Android treats them; `share`, `listening` and `synced` use them too |
//!
//! Dialling, in full (a host does the same with [`Handshake::answer`]):
//!
//! ```text
//! let mut h = Handshake::dial_account(&own, fresh);
//! let line = loop {
//!     write(h.outgoing());                        // also after an error: the other side may be owed an answer
//!     if let Some(line) = h.feed(&read())? { break line }
//! };
//! write(h.outgoing());
//! write(line.send.seal(&Message::Hello(…), nonce)?);
//! line.receive.feed(&read());                     // then until it says None:
//! while let Some(message) = line.receive.next()? { … }
//! ```
//!
//! Everything that comes in is hostile until shown otherwise. Nothing here panics on any input (fuzzed in `fuzz.rs`
//! and held to by the lints below), and nothing secret is in a `Debug` or an error.

#![cfg_attr(
    not(test),
    deny(
        clippy::arithmetic_side_effects,
        clippy::as_conversions,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic,
        clippy::string_slice,
        clippy::unreachable,
        clippy::unwrap_used
    )
)]

pub mod discovery;
pub mod json;
pub mod keys;
pub mod line;
pub mod message;
pub mod text;
pub mod volume;

pub use keys::{AccountKey, Identity, OwnKeys};
pub use line::{Handshake, Line, LineError, Opener, Sealer, Takes, With};
pub use message::{Message, Peer, QueueEntry, RemoteOp, Secret, State};
pub use volume::{StepPacer, VolumeRules};

#[cfg(test)]
mod fuzz;
#[cfg(test)]
pub(crate) mod proof;
#[cfg(test)]
mod tests;
