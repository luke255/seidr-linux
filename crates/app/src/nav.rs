//! Getting to a page. What a link does depends on where it is, so links run the action `nav.open` with the page's name and
//! the nearest `nav` group above them decides: from a tab's first page the new one replaces whatever is beside it, from a page
//! beside it the new one goes on top, and from Now Playing and the like those close first. Menus use the same action.

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::route::Route;

/// Opens the page called this (`album:123`) from `from`. The same as a menu entry's or button's
/// `nav.open::album:123`.
pub fn open(from: &impl IsA<gtk::Widget>, name: &str) {
    if let Err(e) = from.activate_action("nav.open", Some(&name.to_variant())) {
        glib::g_warning!("seidr", "nothing here can open {name}: {e}");
    }
}

/// The group `nav` for everything inside a widget.
pub fn handle(widget: &impl IsA<gtk::Widget>, open: impl Fn(Route) + 'static) {
    let group = gio::SimpleActionGroup::new();
    group.add_action_entries([gio::ActionEntry::builder("open")
        .parameter_type(Some(glib::VariantTy::STRING))
        .activate(move |_: &gio::SimpleActionGroup, _, name| {
            if let Some(route) = name.and_then(|name| name.str()).and_then(Route::parse) {
                open(route);
            }
        })
        .build()]);
    widget.insert_action_group("nav", Some(&group));
}
