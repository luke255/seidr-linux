//! Offline sync: which songs are kept on this computer, and which files go.
//!
//! Three records. A [`Source`] is something one person switched Download on for. A claim is that source wanting a song. A
//! [`Download`] is the song's file, one per server however many people want it. A file stays while anyone on its server
//! claims it, and goes when nobody does.
//!
//! **This decides what's deleted from somebody's disk**, so the compiler holds the worst mistakes off:
//!
//! - What the server says comes in as a [`StrictReply`], which a screen's reply (it may be a kept copy) isn't.
//! - A claim goes only by a [`ClaimChange`] or [`Gone`], made only from replies that passed the rules in `trust.rs`, and
//!   only once `ask.rs` has seen that it isn't most of what somebody has.
//! - A file goes only by a [`Doomed`], made only by the planner for a song nobody claims that isn't playing.
//! - Deleting takes [`Files`], which lives inside the one lock everybody shares.
//!
//! Android's tests are ported in `tests.rs`, and `histories.rs` makes up thousands more. `scripts/sync-mutants.py` breaks the
//! engine on purpose and checks they notice.

mod ask;
pub mod edits;
mod engine;
mod model;
mod planner;
mod trust;

#[cfg(any(test, feature = "testing"))]
pub mod histories;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
#[cfg(test)]
mod tests;

pub use ask::{Answer, ClaimChange, Gone, Held};
pub use engine::{
    Around, FULL_RECHECK_MS, FileRemover, Files, PoolStore, SyncEngine, SyncReport, SyncServer, SyncStore, sweep,
    switch_off,
};
pub use model::*;
pub use planner::Doomed;
pub use trust::{FetchRecord, StrictReply};
