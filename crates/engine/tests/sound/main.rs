//! What comes out of the player, sample by sample. It has no clock, so it's quick. What needs a
//! real one is still in `prototypes/audio`.

#![allow(clippy::unwrap_used, reason = "a test: where it stops is what's wrong")]

mod analyse;
mod bench;
mod listening;
mod plays;
mod queue;
mod quick;
mod server;
mod signal;
mod sleep;
