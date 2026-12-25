//! Clean mode, a grown-up's: only songs approved for kids play here. It's switched in the queue and shown on Now Playing, so
//! nobody leaves it on without noticing.

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_engine::kids::Clean;
use seidr_i18n::tr;

use crate::{
    backend,
    browse::follow,
    state::{Kind, State},
    window::Window,
};

/// Calls `show` with clean mode as it is, or none for a kid, the guest or nobody, for as long as `of` is there.
fn watch<W: IsA<gtk::Widget>>(window: &Window, of: &W, show: impl Fn(&W, Option<Clean>) + 'static) {
    let Ok(engine) = backend::engine() else { return };
    let state = window.state();
    let look = {
        let (clean, of) = (engine.kids.clean(), of.downgrade());
        move |state: &State| {
            if let Some(of) = of.upgrade() {
                show(&of, (state.kind() == Some(Kind::GrownUp)).then(|| *clean.borrow()));
            }
        }
    };
    let look = std::rc::Rc::new(look);
    look(&state);
    state.connect_account_notify({
        let look = look.clone();
        move |state| look(state)
    });
    let state = state.downgrade();
    follow(engine.kids.clean(), move |_| {
        if let Some(state) = state.upgrade() {
            look(&state);
        }
    })
    .for_good();
}

/// Its keyboard shortcut, there only for whoever can use it.
pub fn add(window: &Window) {
    watch(window, window, |window, clean| {
        if clean.is_none() {
            return window.drop_action("clean-mode");
        }
        if window.own_action("clean-mode").is_some() {
            return;
        }
        let toggle = gio::ActionEntry::builder("clean-mode");
        window.add_action_entries([toggle
            .activate(|window: &Window, _, _| {
                let Ok(engine) = backend::engine() else { return };
                if engine.kids.clean().borrow().on {
                    engine.kids.clean_off();
                    return window.toasts().say(tr!(clean_off_said));
                }
                let kids = engine.kids.clone();
                let turned = engine.spawn(async move { kids.clean_on(false).await });
                let window = window.downgrade();
                glib::spawn_future_local(async move {
                    let turned = turned.await;
                    if let Some(window) = window.upgrade() {
                        window.toasts().say(if turned { tr!(clean_on_title) } else { tr!(clean_lists_failed) });
                    }
                });
            })
            .build()]);
    });
}

/// The first time, it waits for the lists.
fn set(window: &Window, on: bool, button: &gtk::Button) {
    let Ok(engine) = backend::engine() else { return };
    if !on {
        return engine.kids.clean_off();
    }
    let kids = engine.kids.clone();
    let turned = engine.spawn(async move { kids.clean_on(false).await });
    // Still in reach of the keyboard while it's at it.
    button.add_css_class("busy");
    let face = button.child();
    button.set_child(Some(&adw::Spinner::new()));
    let (window, button) = (window.downgrade(), button.downgrade());
    glib::spawn_future_local(async move {
        let turned = turned.await;
        if let Some(button) = button.upgrade() {
            button.set_child(face.as_ref());
            button.remove_css_class("busy");
        }
        if let Some(window) = window.upgrade().filter(|_| !turned) {
            window.toasts().say(tr!(clean_lists_failed));
        }
    });
}

/// The shield in the queue's header, ticked while it's on.
pub fn button(window: &Window) -> gtk::Button {
    let face = gtk::Image::new();
    let button = gtk::Button::builder().child(&face).css_classes(["flat", "circular", "clean"]).build();
    button.set_visible(false);
    watch(window, &button, move |button, clean| {
        let on = clean.is_some_and(|c| c.on);
        button.set_visible(clean.is_some());
        face.set_icon_name(Some(if on { "seidr-shield-on-symbolic" } else { "seidr-shield-symbolic" }));
        button.set_tooltip_text(Some(if on { tr!(clean_turn_off) } else { tr!(clean_turn_on) }));
        if on {
            button.add_css_class("on");
        } else {
            button.remove_css_class("on");
        }
    });
    let weak = window.downgrade();
    button.connect_clicked(move |button| {
        if let (Some(window), Ok(engine)) = (weak.upgrade(), backend::engine())
            && !button.has_css_class("busy")
        {
            let on = engine.kids.clean().borrow().on;
            set(&window, !on, button);
        }
    });
    button
}

/// A line under the queue's header that says something's on, with what it means, and switches it off.
pub fn sign(icon: &str, name: &str, class: &str, off: impl Fn() + 'static) -> (gtk::Revealer, gtk::Label) {
    let icon = gtk::Image::from_icon_name(icon);
    let line = |classes: &[&str]| {
        gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .css_classes(classes.to_vec())
            .build()
    };
    let (title, body) = (line(&["heading"]), line(&["caption"]));
    title.set_label(name);
    let words = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(3).hexpand(true).build();
    words.append(&title);
    words.append(&body);
    let button =
        gtk::Button::builder().label(tr!(clean_off_button)).valign(gtk::Align::Center).css_classes(["flat"]).build();
    button.connect_clicked(move |_| off());
    let said = gtk::Box::builder().spacing(12).hexpand(true).build();
    said.append(&icon);
    said.append(&words);
    // The button goes underneath where there's no room beside.
    let all = adw::WrapBox::builder()
        .child_spacing(12)
        .line_spacing(6)
        .align(1.0)
        .css_classes(["sign-banner", class])
        .build();
    all.append(&said);
    all.append(&button);
    let clamp = adw::Clamp::builder().maximum_size(860).child(&all).build();
    (gtk::Revealer::builder().child(&clamp).build(), body)
}

/// Under the queue's header while it's on.
pub fn banner(window: &Window) -> gtk::Revealer {
    let (banner, body) = sign("seidr-shield-on-symbolic", tr!(clean_on_title), "clean", || {
        if let Ok(engine) = backend::engine() {
            engine.kids.clean_off();
        }
    });
    watch(window, &banner, move |banner, clean| {
        let clean = clean.filter(|c| c.on);
        banner.set_reveal_child(clean.is_some());
        // Otherwise the keyboard still finds its button.
        banner.set_visible(clean.is_some());
        let none = clean.is_some_and(|c| c.approved == 0);
        body.set_label(if none { tr!(clean_none_approved) } else { tr!(clean_on_body) });
    });
    banner
}

/// The same, small, on Now Playing. It opens the queue, where it's switched.
pub fn sign_pill(icon: &str, name: &str, class: &str) -> gtk::Button {
    let face = gtk::Box::builder().spacing(4).build();
    face.append(&gtk::Image::from_icon_name(icon));
    face.append(&gtk::Label::builder().label(name).ellipsize(gtk::pango::EllipsizeMode::End).build());
    gtk::Button::builder()
        .child(&face)
        .action_name("win.queue")
        .halign(gtk::Align::Center)
        .css_classes(["sign-pill", class])
        .visible(false)
        .build()
}

/// On Now Playing while it's on.
pub fn pill(window: &Window) -> gtk::Button {
    let pill = sign_pill("seidr-shield-on-symbolic", tr!(clean_pill), "clean");
    watch(window, &pill, |pill, clean| pill.set_visible(clean.is_some_and(|c| c.on)));
    pill
}
