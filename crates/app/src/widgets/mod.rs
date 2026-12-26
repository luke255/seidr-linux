//! The pieces every screen is made of. `docs/UI.md` says which is for what, and `gallery.rs` shows each in every state.

pub mod avatar;
pub mod card;
pub mod cover;
pub mod cover_pager;
pub mod fit;
pub mod hero;
pub mod item;
pub mod list;
pub mod loader;
pub mod offline;
pub mod reorder;
pub mod row;
pub mod scrubber;
pub mod shelf;
pub mod swipe;
pub mod switcher;
pub mod tall;
pub mod tiles;

/// A row with a number in it, from 0 to `most`. libadwaita's own has no role, and nothing without one is read out, nor
/// anything in it.
pub fn number_row(most: f64) -> adw::SpinRow {
    let adjustment = gtk::Adjustment::builder().upper(most).step_increment(1.0).page_increment(10.0).build();
    adw::SpinRow::builder().accessible_role(gtk::AccessibleRole::ListItem).adjustment(&adjustment).build()
}
