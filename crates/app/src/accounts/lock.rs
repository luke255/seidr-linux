//! Settings, Lock: choosing a code for your own account on this computer, another one, or none.

use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

use adw::prelude::*;
use gtk::glib;
use seidr_core::{accounts::Account, server::AccountId};
use seidr_engine::accounts::Now;
use seidr_i18n::tr;

use super::{centred, pad::Pad};
use crate::{
    backend,
    preferences::{Part, Preferences, Shown, link},
};

fn hint(now: &Now, who: &Account) -> &'static str {
    match (who.locked, now.accounts.len() > 1) {
        (true, _) => tr!(accounts_lock_on_pin),
        // Say why it matters.
        (false, true) => tr!(accounts_lock_off_shared),
        (false, false) => tr!(accounts_lock_off),
    }
}

pub fn fill(preferences: &Preferences) {
    let Ok(engine) = backend::engine() else { return };
    let mut now = engine.accounts.watch();
    let (id, row) = {
        let now = now.borrow_and_update();
        let Some(who) = now.account_in_use() else { return };
        (who.id.clone(), link(tr!(accounts_lock), hint(&now, who), "system-lock-screen-symbolic"))
    };
    row.connect_activated({
        let id = id.clone();
        move |row| pressed(row, &id)
    });
    preferences.add(Part::Accounts, &row, Shown::Advanced);
    let row = row.downgrade();
    glib::spawn_future_local(async move {
        while now.changed().await.is_ok() {
            let Some(row) = row.upgrade() else { return };
            let now = now.borrow_and_update();
            if let Some(who) = now.account(&id) {
                row.set_subtitle(hint(&now, who));
            }
        }
    });
}

fn pressed(row: &adw::ActionRow, id: &AccountId) {
    let Ok(engine) = backend::engine() else { return };
    let Some(who) = engine.accounts.watch().borrow().account(id).cloned() else { return };
    if !who.locked {
        return choose(row, &who);
    }
    let ask = adw::AlertDialog::builder()
        .heading(tr!(accounts_lock))
        .body(tr!(accounts_lock_change))
        .default_response("change")
        .close_response("cancel")
        .build();
    ask.add_responses(&[
        ("cancel", tr!(common_cancel)),
        ("remove", tr!(accounts_remove_lock)),
        ("change", tr!(accounts_change)),
    ]);
    ask.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
    ask.connect_response(
        Some("change"),
        glib::clone!(
            #[weak]
            row,
            #[strong]
            who,
            move |_, _| choose(&row, &who)
        ),
    );
    ask.connect_response(Some("remove"), move |_, _| {
        let (accounts, id) = (engine.accounts.clone(), who.id.clone());
        glib::spawn_future_local(async move { accounts.remove_lock(&id).await });
    });
    ask.present(Some(row));
}

struct Choosing {
    id: AccountId,
    dialog: glib::WeakRef<adw::Dialog>,
    says: gtk::Label,
    over: gtk::Button,
    first: RefCell<Option<String>>,
}

impl Choosing {
    fn say(&self, what: &str, wrong: bool) {
        self.says.set_label(what);
        self.says.set_css_classes(&[if wrong { "error" } else { "dimmed" }]);
        self.says.announce(what, gtk::AccessibleAnnouncementPriority::Medium);
    }

    fn typed(&self, pad: &Rc<Pad>) {
        if !pad.full() {
            if self.says.has_css_class("error") && !pad.is_empty() {
                self.say(tr!(accounts_lock_choose_pin), false);
            }
            self.over.set_sensitive(!pad.is_empty());
            return;
        }
        let code = pad.code();
        pad.clear();
        self.over.set_sensitive(false);
        let first = self.first.take();
        match first {
            None => {
                self.first.replace(Some(code));
                self.say(tr!(accounts_lock_again), false);
            }
            Some(first) if first == code => {
                pad.set_off(true);
                if let Ok(engine) = backend::engine() {
                    let (accounts, id, dialog) = (engine.accounts.clone(), self.id.clone(), self.dialog.clone());
                    glib::spawn_future_local(async move {
                        accounts.set_lock(&id, code).await;
                        if let Some(dialog) = dialog.upgrade() {
                            dialog.close();
                        }
                    });
                }
            }
            Some(_) => self.say(tr!(accounts_lock_mismatch), true),
        }
    }
}

fn choose(over: &impl IsA<gtk::Widget>, who: &Account) {
    let title = tr!(accounts_lock_title, user = who.name());
    let says = centred(tr!(accounts_lock_choose_pin), &["dimmed"]);
    let cancel = gtk::Button::builder().label(tr!(common_cancel)).build();
    // Under the keys, as the ways out of a code are: beside Cancel there's no room for it with large text.
    let again = gtk::Button::builder().label(tr!(accounts_start_over)).css_classes(["flat"]).sensitive(false).build();
    crate::widgets::let_wrap(&again);
    again.set_halign(gtk::Align::Center);
    let bar = adw::HeaderBar::builder().show_start_title_buttons(false).show_end_title_buttons(false).build();
    bar.pack_start(&cancel);
    let dialog = adw::Dialog::builder().title(&title).content_width(360).build();
    let choosing = Rc::new(Choosing {
        id: who.id.clone(),
        dialog: dialog.downgrade(),
        says: says.clone(),
        over: again.clone(),
        first: RefCell::default(),
    });
    let pad = Pad::new(tr!(accounts_lock_choose_pin), 56, move |pad| choosing.typed(pad));
    let all = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .valign(gtk::Align::Center)
        .css_classes(["asking"])
        .build();
    all.append(&says);
    all.append(&pad.dots);
    all.append(&pad.keys);
    all.append(&again);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .child(&all)
        .build();
    let view = adw::ToolbarView::builder().content(&scroller).build();
    view.add_top_bar(&bar);
    pad.listen(&view);
    dialog.set_child(Some(&view));
    dialog.set_focus(Some(&pad.keys));
    let weak: Weak<Pad> = Rc::downgrade(&pad);
    again.connect_clicked(move |again| {
        if let Some(pad) = weak.upgrade() {
            pad.clear();
            pad.keys.grab_focus();
        }
        again.set_sensitive(false);
    });
    cancel.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        move |_| {
            dialog.close();
        }
    ));
    // The dialog holds the pad.
    let held = RefCell::new(Some(pad));
    dialog.connect_closed(move |_| drop(held.take()));
    dialog.present(Some(over));
}
