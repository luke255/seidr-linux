//! Seiðr's rules: pure functions and models. No GTK (`scripts/check-deps.sh`), no network, no files and no
//! clock of its own; whoever calls passes those in. Android's unit tests are ported beside each rule.

pub mod address;
pub mod changelog;
pub mod events;
pub mod format;
pub mod kids;
pub mod listing;
pub mod load;
pub mod lyrics;
pub mod names;
pub mod palette;
pub mod server;
pub mod shelf;
pub mod star;
pub mod status;
pub mod stock;
pub mod version;
pub mod wrapped;
