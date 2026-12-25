//! Asking what a playlist's to be called.

use adw::prelude::*;
use gtk::glib;
use seidr_i18n::tr;

use crate::window::Window;

/// `then` gets the name with nothing round it, never blank. Enter does as `confirm` does.
pub fn ask(window: &Window, title: &str, now: &str, confirm: &str, then: impl Fn(&Window, String) + 'static) {
    ask_with(window, title, now, confirm, &[], then);
}

/// With `more` to choose under the name.
pub fn ask_with(
    window: &Window,
    title: &str,
    now: &str,
    confirm: &str,
    more: &[gtk::Widget],
    then: impl Fn(&Window, String) + 'static,
) {
    let entry = adw::EntryRow::builder().title(tr!(menu_playlist_name)).text(now).activates_default(true).build();
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    list.append(&entry);
    more.iter().for_each(|row| list.append(row));
    let dialog = adw::AlertDialog::builder()
        .heading(title)
        .extra_child(&list)
        .default_response("ok")
        .close_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", tr!(common_cancel)), ("ok", confirm)]);
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    let can = |entry: &adw::EntryRow| !entry.text().trim().is_empty();
    dialog.set_response_enabled("ok", can(&entry));
    entry.connect_changed(glib::clone!(
        #[weak]
        dialog,
        move |entry| dialog.set_response_enabled("ok", can(entry))
    ));
    dialog.connect_response(
        Some("ok"),
        glib::clone!(
            #[weak]
            window,
            #[weak]
            entry,
            move |_, _| then(&window, entry.text().trim().to_owned())
        ),
    );
    dialog.set_focus(Some(&entry));
    dialog.present(Some(window));
    entry.select_region(0, -1);
}
