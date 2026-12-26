//! The pieces every screen is made of. `docs/UI.md` says which is for what, and `gallery.rs` shows each in every state.

use adw::prelude::*;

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

/// Lets the words on a button go on to a second line: with large text "Try again" can be wider than a phone.
pub fn let_wrap(button: &gtk::Button) {
    fn words(of: &gtk::Widget) -> Option<gtk::Label> {
        let mut within = std::iter::successors(of.first_child(), |child| child.next_sibling());
        of.downcast_ref().cloned().or_else(|| within.find_map(|child| words(&child)))
    }
    if let Some(words) = words(button.upcast_ref()) {
        words.set_wrap(true);
        words.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        words.set_justify(gtk::Justification::Center);
    }
}

/// A dialog's two big buttons: beside each other and as wide as each other, or one under the other if large text needs it.
pub fn two_buttons(no: &gtk::Button, yes: &gtk::Button) -> adw::WrapBox {
    let both = adw::WrapBox::builder()
        .child_spacing(12)
        .line_spacing(12)
        .justify(adw::JustifyMode::Fill)
        .justify_last_line(true)
        .build();
    let alike = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
    for button in [no, yes] {
        let_wrap(button);
        alike.add_widget(button);
        both.append(button);
    }
    both
}

/// A row with a number in it, from 0 to `most`. libadwaita's own has no role, and nothing without one is read out, nor
/// anything in it.
pub fn number_row(most: f64) -> adw::SpinRow {
    let adjustment = gtk::Adjustment::builder().upper(most).step_increment(1.0).page_increment(10.0).build();
    adw::SpinRow::builder().accessible_role(gtk::AccessibleRole::ListItem).adjustment(&adjustment).build()
}
