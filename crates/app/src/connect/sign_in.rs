//! Signs another device in from here, as this person or one of their kids: `win.sign-in-device`. One where somebody has
//! forgotten their code is in the list too, to have the lock taken off.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

use adw::prelude::*;
use gtk::glib;
use seidr_core::{accounts::Account, connect::Peer, server::Secret};
use seidr_engine::{
    accounts::Tried,
    connect::{LockAsk, LockOff, SignedIn},
};
use seidr_i18n::tr;

use super::{named, question};
use crate::{
    accounts::password::{Password, Words},
    backend,
    browse::{Held, follow, go},
    preferences,
    window::Window,
};

struct Page {
    stack: gtk::Stack,
    /// Themselves first, then whoever's theirs.
    who: Vec<Account>,
    chosen: Cell<usize>,
    /// Leaving the page drops it, and the other device is hung up on.
    trying: RefCell<Option<Held>>,
    waits: gtk::Label,
    came: adw::StatusPage,
    again: gtk::Button,
    last: RefCell<Option<Peer>>,
}

/// Over Settings, which has the button, or opening it first.
pub fn open(window: &Window) {
    let open = window.visible_dialog().and_downcast::<adw::PreferencesDialog>();
    let dialog = open.clone().unwrap_or_else(|| preferences::dialog(window));
    if let Some(page) = page(&dialog) {
        if open.is_none() {
            dialog.present(Some(window));
        }
        dialog.push_subpage(&page);
    }
}

/// The icon for a kind of device. One that's not known is a phone.
pub fn icon(kind: &str) -> &'static str {
    match kind {
        "tv" => "tv-symbolic",
        "computer" => "computer-symbolic",
        "headset" => "audio-headset-symbolic",
        "speaker" | "group" => "audio-speakers-symbolic",
        _ => "phone-symbolic",
    }
}

/// How, and who it'll be signed in as.
fn explained(who: &Account) -> String {
    if who.guest || who.kid_of.is_some() {
        tr!(pair_intro_kid, user = who.name())
    } else {
        tr!(pair_intro, user = who.name())
    }
}

fn page(dialog: &adw::PreferencesDialog) -> Option<adw::NavigationPage> {
    let engine = backend::engine().ok()?;
    let now = engine.accounts.watch().borrow().clone();
    let me = now.account_in_use()?.clone();
    let limited = me.guest || me.kid_of.is_some();
    // A kid's device is only ever theirs.
    let theirs = if limited { vec![] } else { engine.accounts.with(&me.id) };
    let mine = theirs.is_empty();
    let who: Vec<Account> = std::iter::once(me).chain(theirs).collect();

    let list = adw::PreferencesPage::new();
    let about = adw::PreferencesGroup::new();
    let intro = gtk::Label::builder().label(explained(&who[0])).wrap(true).xalign(0.0).build();
    about.add(&intro);
    list.add(&about);

    let waits = gtk::Label::builder().wrap(true).justify(gtk::Justification::Center).css_classes(["title-4"]).build();
    let waiting = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(24).build();
    waiting.set_valign(gtk::Align::Center);
    waiting.append(&adw::Spinner::builder().width_request(48).height_request(48).build());
    waiting.append(&waits);
    let close = gtk::Button::builder().css_classes(["pill"]).build();
    let again = gtk::Button::builder().label(tr!(common_try_again)).css_classes(["pill", "suggested-action"]).build();
    let buttons = crate::widgets::two_buttons(&close, &again);
    buttons.set_halign(gtk::Align::Center);
    let came = adw::StatusPage::builder().child(&buttons).build();
    let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).build();
    stack.add_named(&list, Some("list"));
    stack.add_named(&waiting, Some("waiting"));
    stack.add_named(&came, Some("came"));

    let page = Rc::new(Page {
        stack,
        who,
        chosen: Cell::default(),
        trying: RefCell::default(),
        waits,
        came,
        again: again.clone(),
        last: RefCell::default(),
    });

    if !mine {
        let group = adw::PreferencesGroup::new();
        let mut first = None::<gtk::CheckButton>;
        for (i, account) in page.who.iter().enumerate() {
            let row = adw::ActionRow::builder().use_markup(false).title(account.name()).build();
            row.set_subtitle(match (i, account.guest) {
                (0, _) => tr!(pair_you),
                (_, true) => tr!(accounts_guest_summary),
                _ => tr!(pair_kid_approved_only),
            });
            let check = gtk::CheckButton::builder().valign(gtk::Align::Center).active(i == 0).build();
            check.set_group(first.as_ref());
            first.get_or_insert_with(|| check.clone());
            row.add_prefix(&check);
            row.set_activatable_widget(Some(&check));
            let (weak, intro) = (Rc::downgrade(&page), intro.clone());
            check.connect_toggled(move |check| {
                if let Some(page) = weak.upgrade().filter(|_| check.is_active()) {
                    page.chosen.set(i);
                    intro.set_label(&explained(&page.who[i]));
                }
            });
            group.add(&row);
        }
        list.add(&group);
    }

    let group = adw::PreferencesGroup::new();
    let looking = adw::ActionRow::builder().title(tr!(pair_looking)).build();
    looking.add_prefix(&adw::Spinner::new());
    group.add(&looking);
    let weak = looking.downgrade();
    let deaf = follow(engine.connect.cant_look(), move |deaf| {
        if let Some(looking) = weak.upgrade() {
            looking.set_title(if deaf { tr!(devices_cant_look) } else { tr!(pair_looking) });
        }
    });
    list.add(&group);
    let lost = adw::PreferencesGroup::new();
    lost.add(&super::firewall::nobody_found(&looking));
    list.add(&lost);
    let rows = RefCell::new(Vec::<(Peer, adw::ActionRow)>::new());
    let weak = Rc::downgrade(&page);
    let held = follow(engine.connect.devices(), move |devices| {
        let Some(page) = weak.upgrade() else { return };
        // A speaker has nobody to sign in, and one that's in use is somebody's.
        let forgot = devices.iter().filter(|p| p.forgot && !p.old);
        let signed_out = devices.iter().filter(|p| p.guest && !p.in_use && !p.cast && !p.forgot);
        let can: Vec<&Peer> = forgot.chain(signed_out).collect();
        looking.set_visible(can.is_empty());
        let mut rows = rows.borrow_mut();
        if rows.iter().map(|(p, _)| p).eq(can.iter().copied()) {
            return;
        }
        rows.drain(..).for_each(|(_, row)| group.remove(&row));
        for peer in can {
            let row = adw::ActionRow::builder().use_markup(false).title(named(&peer.name)).activatable(true).build();
            row.set_subtitle(if peer.forgot { tr!(pair_forgot_code) } else { tr!(devices_not_signed_in) });
            row.add_prefix(&gtk::Image::from_icon_name(icon(&peer.kind)));
            let (weak, chosen) = (Rc::downgrade(&page), peer.clone());
            row.connect_activated(move |_| {
                if let Some(page) = weak.upgrade() {
                    page.go(chosen.clone());
                }
            });
            group.add(&row);
            rows.push((peer.clone(), row));
        }
    });

    let up = RefCell::new(None::<adw::Dialog>);
    let over = page.stack.downgrade();
    let asks = follow(engine.connect.lock_ask(), move |ask| {
        if let Some(up) = up.take() {
            up.force_close();
        }
        if let (Some(ask), Some(over)) = (ask, over.upgrade()) {
            let dialog = lock_dialog(&ask);
            dialog.present(Some(&over));
            up.replace(Some(dialog));
        }
    });

    let weak = Rc::downgrade(&page);
    again.connect_clicked(move |_| {
        if let Some(page) = weak.upgrade()
            && let Some(peer) = page.last.take()
        {
            page.go(peer);
        }
    });
    close.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        move |_| {
            dialog.pop_subpage();
        }
    ));
    let view = adw::ToolbarView::builder().content(&page.stack).build();
    view.add_top_bar(&adw::HeaderBar::new());
    let shown = adw::NavigationPage::new(&view, tr!(pair_title));
    page.came.connect_title_notify(move |came| {
        close.set_label(if came.widget_name() == "done" { tr!(common_done) } else { tr!(common_close) });
    });
    let kept = RefCell::new(Some((page, held, deaf, asks)));
    shown.connect_hidden(move |_| drop(kept.take()));
    Some(shown)
}

impl Page {
    fn take_lock_off(self: &Rc<Self>, peer: Peer) {
        let Ok(engine) = backend::engine() else { return };
        self.last.replace(Some(peer.clone()));
        self.waits.set_label(&tr!(share_asking, user = named(&peer.name)));
        self.stack.set_visible_child_name("waiting");
        let (connect, weak) = (engine.connect.clone(), Rc::downgrade(self));
        self.trying.replace(Some(go(async move {
            let done = connect.take_lock_off(peer).await;
            let Some(page) = weak.upgrade() else { return };
            match done {
                LockOff::Cancelled => page.stack.set_visible_child_name("list"),
                LockOff::Off { account, device } => {
                    let words = tr!(pair_lock_off, user = account, device = named(&device));
                    page.say(true, "object-select-symbolic", &words);
                }
                LockOff::Failed(why) => page.say(false, "dialog-warning-symbolic", &why),
            }
        })));
    }

    fn go(self: &Rc<Self>, peer: Peer) {
        if peer.forgot {
            return self.take_lock_off(peer);
        }
        let Ok(engine) = backend::engine() else { return };
        let who = self.who[self.chosen.get()].clone();
        let device = named(&peer.name).to_owned();
        self.last.replace(Some(peer.clone()));
        self.waits.set_label(&tr!(pair_signing_in, device = device.as_str()));
        self.stack.set_visible_child_name("waiting");
        let kid = (self.chosen.get() > 0).then(|| who.id.clone());
        let (connect, weak) = (engine.connect.clone(), Rc::downgrade(self));
        self.trying.replace(Some(go(async move {
            let done = connect.sign_in(peer, kid).await;
            let Some(page) = weak.upgrade() else { return };
            match done {
                SignedIn::Cancelled => page.stack.set_visible_child_name("list"),
                SignedIn::Done => {
                    page.say(
                        true,
                        "object-select-symbolic",
                        &tr!(pair_signed_in_as, device = device, user = who.name()),
                    );
                }
                SignedIn::Failed(why) => page.say(false, "dialog-warning-symbolic", &why),
            }
        })));
    }

    fn say(&self, done: bool, icon: &str, words: &str) {
        self.came.set_widget_name(if done { "done" } else { "failed" });
        self.again.set_visible(!done);
        self.came.set_icon_name(Some(icon));
        self.came.set_title("");
        self.came.set_title(words);
        self.stack.set_visible_child_name("came");
        self.came.child_focus(gtk::DirectionType::TabForward);
    }
}

/// Asks whoever's here, and for the password of whoever's in use if it may be anyone.
fn lock_dialog(ask: &Arc<LockAsk>) -> adw::Dialog {
    let title = tr!(pair_lock_ask, user = ask.account.as_str(), device = named(&ask.device));
    let Some(id) = ask.password.clone() else {
        let dialog = question(&title, "", tr!(common_cancel), tr!(accounts_remove_lock));
        let ask = ask.clone();
        dialog.connect_response(None, move |_, said| ask.answer.give(said == "yes"));
        return dialog.upcast();
    };
    let accounts = backend::engine().map(|e| Arc::downgrade(&e.accounts)).unwrap_or_default();
    let me = accounts.upgrade().and_then(|a| a.watch().borrow().account(&id).map(|a| a.name().to_owned()));
    let words = Words {
        title: &title,
        body: &tr!(accounts_forgot_message, user = me.unwrap_or_default()),
        after: None,
        label: tr!(login_password),
        go: tr!(accounts_remove_lock),
    };
    let left = {
        let (accounts, id) = (accounts.clone(), id.clone());
        move || accounts.upgrade()?.must_wait_with_password(&id)
    };
    let (answered, waits) = (ask.clone(), left.clone());
    let asking = Password::new(&words, false, move |asking, typed| {
        let Some(accounts) = accounts.upgrade() else { return };
        let (weak, id, ask, waits) = (Rc::downgrade(asking), id.clone(), answered.clone(), waits.clone());
        asking.busy(async move {
            let tried = accounts.is_password(&id, Secret::new(typed)).await;
            let Some(asking) = weak.upgrade() else { return };
            match tried {
                Tried::In => ask.answer.give(true),
                Tried::Wait => asking.waits(waits),
                Tried::Wrong => asking.wrong(tr!(accounts_wrong_password)),
                Tried::Shut => asking.wrong(tr!(keyring_shut)),
                Tried::NoAnswer(_) => asking.wrong(tr!(sync_cant_reach)),
            }
        });
    });
    asking.waits(left);
    let ask = ask.clone();
    asking.dialog.connect_closed(move |_| ask.answer.give(false));
    asking.dialog.clone()
}
