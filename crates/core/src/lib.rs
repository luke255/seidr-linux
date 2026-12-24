//! Seiðr's rules: pure functions and models. No GTK (`scripts/check-deps.sh`), no network, no files and no
//! clock of its own; whoever calls passes those in. Android's unit tests are ported beside each rule.

pub mod cast;
pub mod changelog;
pub mod connect;
pub mod format;
pub mod listening;
pub mod palette;
pub mod share;
pub mod synced;
pub mod version;
