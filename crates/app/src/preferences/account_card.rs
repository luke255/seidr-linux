//! Who's signed in, to which server and whether it can be reached, with the two things to do about it.

use adw::prelude::*;
use gtk::{glib, pango};
use seidr_core::palette::Choice;
use seidr_i18n::tr;

use crate::{
    state::{Account, Kind, State},
    widgets::avatar,
    window::Window,
};

fn server(account: &Account) -> String {
    let host = account.server.as_deref().unwrap_or(tr!(settings_not_connected));
    match account.kind {
        Kind::GrownUp => host.to_owned(),
        Kind::Kid => tr!(settings_server_kid, server = host),
        Kind::Guest => tr!(accounts_server_guest, server = host),
    }
}

pub fn new(window: &Window) -> gtk::Box {
    let state = window.state();
    let line = |classes: &[&str]| {
        gtk::Label::builder().xalign(0.0).ellipsize(pango::EllipsizeMode::End).css_classes(classes.to_vec()).build()
    };
    let picture = avatar::new(52);
    let (name, host) = (line(&["title-3"]), line(&["dimmed"]));
    let dot = gtk::Box::builder()
        .css_classes(["dot"])
        .valign(gtk::Align::Center)
        .accessible_role(gtk::AccessibleRole::Img)
        .build();
    let where_ = gtk::Box::builder().spacing(6).build();
    where_.append(&dot);
    where_.append(&host);
    let words =
        gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(3).valign(gtk::Align::Center).build();
    words.append(&name);
    words.append(&where_);
    let top = gtk::Box::builder().spacing(12).build();
    top.append(&picture);
    top.append(&words);

    // In large text it doesn't fit beside the other, or on one line.
    let words =
        gtk::Label::builder().label(tr!(settings_sign_in_device)).wrap(true).justify(gtk::Justification::Center);
    let sign_in = gtk::Button::builder()
        .child(&words.build())
        .css_classes(["text-button"])
        .action_name("win.sign-in-device")
        .hexpand(true)
        .build();
    let sign_out = gtk::Button::builder().label(tr!(settings_sign_out)).action_name("win.sign-out").build();
    let buttons = adw::WrapBox::builder()
        .child_spacing(6)
        .line_spacing(6)
        .justify(adw::JustifyMode::Fill)
        .justify_last_line(true)
        .build();
    buttons.append(&sign_in);
    buttons.append(&sign_out);

    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .css_classes(["card", "account-card"])
        .build();
    card.append(&top);
    let unprotected = gtk::Label::builder()
        .label(tr!(settings_secrets_unprotected))
        .xalign(0.0)
        .wrap(true)
        .css_classes(["error"])
        .build();
    state.bind_property("unprotected", &unprotected, "visible").sync_create().build();
    card.append(&unprotected);
    card.append(&buttons);

    let show = glib::clone!(
        #[weak]
        card,
        move |state: &State| {
            let _shown = card;
            let account = state.account();
            let who = account.as_ref().map_or(tr!(settings_not_signed_in), |a| a.name.as_str());
            name.set_label(who);
            avatar::show(
                &picture,
                account.as_ref().map_or("", |a| a.name.as_str()),
                account.as_ref().map_or(Choice::FALLBACK, |a| a.colour),
                account.as_ref().and_then(|a| a.picture.as_ref()),
            );
            host.set_label(&account.as_ref().map_or_else(|| tr!(settings_not_connected).to_owned(), server));
            // A guest only listens here; letting devices in is for whoever's account this is under.
            sign_in.set_visible(account.as_ref().is_some_and(|a| a.kind != Kind::Guest));
            sign_out.set_hexpand(!sign_in.is_visible());
            sign_out.set_visible(account.is_some());
            buttons.set_visible(account.is_some());
            let on = state.online() && account.is_some();
            dot.set_css_classes(&["dot", if on { "online" } else { "offline" }]);
            let said = if on { tr!(devices_connected) } else { tr!(settings_not_connected) };
            dot.set_tooltip_text(Some(said));
            dot.update_property(&[gtk::accessible::Property::Label(said)]);
        }
    );
    show(&state);
    let handlers = [state.connect_account_notify(show.clone()), state.connect_online_notify(show)];
    let handlers = std::cell::RefCell::new(Some(handlers));
    card.connect_destroy(move |_| {
        for handler in handlers.take().into_iter().flatten() {
            state.disconnect(handler);
        }
    });
    card
}
