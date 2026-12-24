//! Google Cast, as far as it needs no connection. The answers proved against are `vectors/media/cast-*.json`.
//!
//! | Module | What's in it |
//! | --- | --- |
//! | [`wire`] | [`CastMessage`] to and from bytes ([`CastMessage::frame`], [`wire::Deframer`]) |
//! | [`protocol`] | every message sent to a speaker, and its replies read |
//! | [`queue`] | what should follow the current song on the speaker ([`queue::upcoming`]), and what to send for it ([`queue::plan`]) |
//! | [`relay`] | the rules of the little server speakers fetch songs from: requests, secret paths, ranges |
//!
//! Speakers and whoever calls the relay are strangers: nothing here panics on what they send.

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

pub mod protocol;
pub mod queue;
pub mod relay;
pub mod wire;

pub use wire::CastMessage;

#[cfg(test)]
mod tests;
