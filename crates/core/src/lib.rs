//! Seiðr's rules: pure functions and models. No GTK (`scripts/check-deps.sh`), no network, no files and no
//! clock of its own; whoever calls passes those in. Android's unit tests are ported beside each rule.

pub mod address;
pub mod art_pages;
pub mod changelog;
pub mod events;
pub mod format;
pub mod listing;
pub mod load;
pub mod lyrics;
pub mod names;
pub mod palette;
pub mod route;
pub mod server;
pub mod status;
pub mod version;
