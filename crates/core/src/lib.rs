//! Seiðr's rules: pure functions and models. No GTK (`scripts/check-deps.sh`), no network, no files and no
//! clock of its own; whoever calls passes those in. Android's unit tests are ported beside each rule.

pub mod accounts;
pub mod address;
pub mod art_pages;
pub mod cast;
pub mod changelog;
pub mod connect;
pub mod cover_id;
pub mod events;
pub mod find;
pub mod format;
pub mod kids;
pub mod listening;
pub mod listing;
pub mod load;
pub mod lyrics;
pub mod lyrics_offset;
pub mod lyrics_path;
pub mod names;
pub mod online_lyrics;
pub mod palette;
pub mod queue;
pub mod route;
pub mod server;
pub mod share;
pub mod shelf;
pub mod song_clock;
pub mod sort;
pub mod sound;
pub mod star;
pub mod status;
pub mod stock;
pub mod sync;
pub mod synced;
pub mod version;
pub mod wrapped;
