//! Everything that does work but shows nothing: server client, database, sync, playback, Connect, sharing.
//! Never GTK or libadwaita (`scripts/check-deps.sh`), so all of it can be tested without a window.
//! How it fits together: `docs/ENGINE.md`.

pub mod accounts;
mod asks;
pub mod avatars;
pub mod background;
pub mod backup;
pub mod bluetooth;
pub mod bus;
pub mod cast;
#[cfg(test)]
mod check_a1;
#[cfg(test)]
mod check_a1_nd;
pub mod choices;
pub mod client_cert;
pub mod clock;
pub mod connect;
pub mod cover_files;
pub mod covers;
pub mod db;
pub mod downloads;
pub mod editor;
mod engine;
pub mod firewall;
pub mod history;
pub mod http;
pub mod kids;
pub mod library;
pub mod limits;
pub mod listening;
pub(crate) mod listing;
pub mod live;
pub mod logbook;
pub mod offsets;
pub mod online_lyrics;
pub mod own;
pub mod queue;
mod reach;
mod remote;
pub mod reports;
pub mod scrobbles;
pub mod secrets;
pub mod server;
pub mod session;
mod share_box;
pub mod sharing;
pub mod sleep;
pub mod sound;
pub mod status;
mod stock_source;
pub mod story;
pub mod sync_server;
pub mod sync_store;
pub mod synced;
mod task;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod vis;
pub mod wrapped;

#[cfg(test)]
mod tests;

pub use engine::{Dirs, Engine, Pace, Setup, StartError};
pub use task::{Task, Worker};
pub use tokio::sync::{broadcast, watch};

use std::pin::Pin;

/// A future behind a trait's method.
pub type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Locks, even if somebody panicked while holding it: nothing here leaves what it guards half-changed.
pub(crate) fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// `n` bytes nobody can guess, as hex.
pub(crate) fn random_hex(n: usize) -> String {
    let mut bytes = vec![0; n];
    // The kernel's own generator: it fails only on a system too broken to run a desktop.
    getrandom::fill(&mut bytes).expect("the system's random numbers");
    seidr_core::server::hex(bytes)
}
