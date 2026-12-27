//! The pieces every screen is made of. `docs/UI.md` says which is for what, and `gallery.rs` shows each in every state.

use adw::prelude::*;
use gtk::glib;

use crate::window::Window;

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
    set_wraps(button, true);
}

fn set_wraps(button: &gtk::Button, wraps: bool) {
    fn words(of: &gtk::Widget) -> Option<gtk::Label> {
        let mut within = std::iter::successors(of.first_child(), |child| child.next_sibling());
        of.downcast_ref().cloned().or_else(|| within.find_map(|child| words(&child)))
    }
    if let Some(words) = words(button.upcast_ref()) {
        words.set_wrap(wraps);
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

/// Puts `row`'s buttons at its end, or in a row of their own under it while the window's cramped. Call it with `row` just
/// added to `group`.
pub fn end_buttons(window: &Window, group: &adw::PreferencesGroup, row: &adw::ActionRow, buttons: &[&gtk::Button]) {
    let own = adw::WrapBox::builder()
        .child_spacing(6)
        .line_spacing(6)
        .margin_top(6)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    let under = adw::PreferencesRow::builder().activatable(false).focusable(false).child(&own).build();
    group.add(&under);
    let buttons: Vec<_> = buttons.iter().map(|b| (*b).clone()).collect();
    for button in &buttons {
        row.add_suffix(button);
    }
    let put = glib::clone!(
        #[weak]
        window,
        #[weak]
        row,
        #[weak]
        under,
        move || {
            let cramped = window.cramped();
            under.set_visible(cramped && row.get_visible());
            if buttons.iter().all(|b| b.is_ancestor(&own) == cramped) {
                return;
            }
            for button in &buttons {
                // At the row's end they'd wrap to make room for its title.
                set_wraps(button, cramped);
                if cramped {
                    row.remove(button);
                    own.append(button);
                } else {
                    own.remove(button);
                    row.add_suffix(button);
                }
            }
        }
    );
    put();
    let again = put.clone();
    row.connect_visible_notify(move |_| again());
    // For as long as the row's there.
    let held = std::cell::RefCell::new(Some(window.connect_cramped_notify(move |_| put())));
    let weak = window.downgrade();
    row.connect_destroy(move |_| {
        if let (Some(window), Some(held)) = (weak.upgrade(), held.take()) {
            window.disconnect(held);
        }
    });
}

/// A row with a number in it, from 0 to `most`. libadwaita's own has no role, and nothing without one is read out, nor
/// anything in it.
pub fn number_row(most: f64) -> adw::SpinRow {
    let adjustment = gtk::Adjustment::builder().upper(most).step_increment(1.0).page_increment(10.0).build();
    let row = adw::SpinRow::builder().accessible_role(gtk::AccessibleRole::ListItem).adjustment(&adjustment).build();
    // Otherwise there's room for the biggest there could be, which with large text is wider than a phone.
    row.set_width_chars(5);
    row
}
