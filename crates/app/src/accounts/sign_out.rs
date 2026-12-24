//! Signing out, said in full first: who else goes, and what does.

use adw::prelude::*;
use gtk::glib;
use seidr_i18n::tr;

use crate::{backend, window::Window};

pub fn ask(window: &Window) {
    let Ok(engine) = backend::engine() else { return };
    let accounts = engine.accounts.clone();
    let now = accounts.watch().borrow().clone();
    let Some(who) = now.account_in_use() else { return };
    let with: Vec<_> = accounts.with(&who.id).iter().map(|a| a.name().to_owned()).collect();
    let mut said = vec![];
    if !with.is_empty() {
        said.push(tr!(accounts_sign_out_with, users = with.join(", ")));
    }
    said.push(tr!(accounts_sign_out_message).to_owned());
    let unsent = accounts.unsent(&who.id);
    if unsent > 0 {
        said.push(tr!(accounts_sign_out_unsent, count = unsent));
    }
    let dialog = adw::AlertDialog::builder()
        .heading(tr!(accounts_sign_out_title, user = who.name()))
        .body(said.join("\n\n"))
        .default_response("cancel")
        .close_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", tr!(common_cancel)), ("out", tr!(settings_sign_out))]);
    dialog.set_response_appearance("out", adw::ResponseAppearance::Destructive);
    let id = who.id.clone();
    dialog.connect_response(Some("out"), move |_, _| {
        // It finishes by itself: the window shows how far it's got.
        let out = accounts.sign_out(&id);
        glib::spawn_future_local(out);
    });
    dialog.present(Some(window));
}
