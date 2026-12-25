//! Private listening: nobody else on the server sees what plays. It's switched in Now Playing's menu, and shown there and in
//! the queue, so nobody leaves it on without noticing. Not for a kid, who always shares, or the guest, who never does.

use adw::prelude::*;
use gtk::gio;
use seidr_i18n::tr;

use crate::{backend, browse::follow, window::Window};

/// Calls `show` with whether it's on, or none for whoever has no say, for as long as `of` is there.
fn watch<W: IsA<gtk::Widget>>(of: &W, show: impl Fn(&W, Option<bool>) + 'static) {
    let Ok(engine) = backend::engine() else { return };
    let of = of.downgrade();
    follow(engine.listening.private(), move |on| {
        if let Some(of) = of.upgrade() {
            show(&of, on);
        }
    })
    .for_good();
}

/// `win.private-listening`, there only for whoever can use it.
pub fn add(window: &Window) {
    watch(window, |window, on| {
        if on.is_none() {
            return window.drop_action("private-listening");
        }
        if window.own_action("private-listening").is_some() {
            return;
        }
        let toggle = gio::ActionEntry::builder("private-listening");
        window.add_action_entries([toggle
            .activate(|_: &Window, _, _| {
                if let Ok(engine) = backend::engine() {
                    let on = *engine.listening.private().borrow();
                    engine.listening.set_private(on != Some(true));
                }
            })
            .build()]);
    });
}

/// What Now Playing's menu says for it.
pub fn entry() -> Option<&'static str> {
    let on = (*backend::engine().ok()?.listening.private().borrow())?;
    Some(if on { tr!(private_turn_off) } else { tr!(private_turn_on) })
}

/// Under the queue's header while it's on.
pub fn banner() -> gtk::Revealer {
    let line = |text: &str, class: &str| {
        gtk::Label::builder()
            .label(text)
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .css_classes([class])
            .build()
    };
    let words = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(3).hexpand(true).build();
    words.append(&line(tr!(private_on_title), "heading"));
    words.append(&line(tr!(private_on_body), "caption"));
    let off =
        gtk::Button::builder().label(tr!(clean_off_button)).valign(gtk::Align::Center).css_classes(["flat"]).build();
    off.set_action_name(Some("win.private-listening"));
    let said = gtk::Box::builder().spacing(12).hexpand(true).build();
    said.append(&gtk::Image::from_icon_name("view-conceal-symbolic"));
    said.append(&words);
    // The button goes underneath where there's no room beside.
    let all =
        adw::WrapBox::builder().child_spacing(12).line_spacing(6).align(1.0).css_classes(["private-banner"]).build();
    all.append(&said);
    all.append(&off);
    let clamp = adw::Clamp::builder().maximum_size(860).child(&all).build();
    let banner = gtk::Revealer::builder().child(&clamp).visible(false).build();
    watch(&banner, |banner, on| {
        banner.set_reveal_child(on == Some(true));
        // Otherwise the keyboard still finds its button.
        banner.set_visible(on == Some(true));
    });
    banner
}

/// On Now Playing while it's on. It opens the queue, where it can be switched off.
pub fn pill() -> gtk::Button {
    let face = gtk::Box::builder().spacing(4).build();
    face.append(&gtk::Image::from_icon_name("view-conceal-symbolic"));
    face.append(&gtk::Label::builder().label(tr!(private_pill)).ellipsize(gtk::pango::EllipsizeMode::End).build());
    let pill = gtk::Button::builder()
        .child(&face)
        .action_name("win.queue")
        .halign(gtk::Align::Center)
        .visible(false)
        .css_classes(["private-pill"])
        .build();
    watch(&pill, |pill, on| pill.set_visible(on == Some(true)));
    pill
}
