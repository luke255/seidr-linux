//! Shared queues (several people, one queue) and own queues (one person, several devices): what their devices write to
//! each other, and the rules for reading it. The why is at the top of Android's `share/ShareRules.kt` and `OwnRules.kt`, and
//! in `docs/parity/areas/SHR.notes.md`; the answers proved against are `vectors/sharing/`, `vectors/notes/` and
//! `vectors/connect/bluetooth.json`.
//!
//! | Module | What's in it |
//! | --- | --- |
//! | [`notes`] | [`ShareNote`] ([`Ask`] or [`Room`]), [`OwnNote`] ([`Hold`] or [`OwnAsk`]), [`ShareOp`]; to and from a playlist's comment ([`ShareNote::to_comment`], [`ShareNote::from_comment`], the same on [`OwnNote`]) |
//! | [`rules`] | what's in a listing ([`posts`], [`rooms`]), [`owed`] plays, the [`window`] a guest sees, ops [`by_key`], [`place_after`], kids' limits ([`kid_may_add`], [`kid_place`]) |
//! | [`near`] | Bluetooth: the advert's bytes ([`near::advert`], [`near::read_advert`]) and [`near::places`]. The meeting itself is `connect::Handshake::meet` |
//! | [`own`] | which device has the queue: [`own::decide`], [`own::best`], [`own::until`], [`own::took`] |
//!
//! Everything read here was written by someone else's device, or claims to be: who a note is from is the owner of the list
//! it's in ([`Post::owner`]), never what it says.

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

pub mod near;
pub mod notes;
pub mod own;
pub mod rules;

pub use notes::{
    Ask, Hold, Member, NumberedOp, OwnAsk, OwnNote, Played, Refusal, Room, ShareNote, ShareOp, SharedState,
};
pub use rules::{
    KidAnswer, Post, asks, by_key, kid_may_add, kid_place, kid_refusal, owed, place_after, posts, rooms, window,
};

#[cfg(test)]
mod tests;
