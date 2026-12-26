//! "Offline", while the server's out of reach.

use std::{cell::RefCell, rc::Rc, time::Duration};

use adw::prelude::*;
use gtk::glib;
use seidr_i18n::tr;

use crate::state::State;

/// A blip isn't news: in a Flatpak the system says there's no network for a moment at every start.
const SETTLE: Duration = Duration::from_millis(1000);

/// Calls `show` now and whenever being offline has lasted, or ended.
fn follow(state: &State, widget: &impl IsA<gtk::Widget>, show: impl Fn(bool) + 'static) {
    let pending = Rc::new(RefCell::new(None::<glib::SourceId>));
    let show = Rc::new(show);
    let update = move |state: &State| {
        if let Some(source) = pending.take() {
            source.remove();
        }
        if state.online() {
            show(false);
            return;
        }
        let source = glib::timeout_add_local_once(
            SETTLE,
            glib::clone!(
                #[strong]
                pending,
                #[strong]
                show,
                move || {
                    pending.take();
                    show(true);
                }
            ),
        );
        pending.replace(Some(source));
    };
    update(state);
    let handler = state.connect_online_notify(update);
    // The state outlives the pages.
    let state = state.clone();
    let handler = RefCell::new(Some(handler));
    widget.connect_destroy(move |_| {
        if let Some(handler) = handler.take() {
            state.disconnect(handler);
        }
    });
}

fn label() -> gtk::Box {
    let words = gtk::Box::builder().spacing(6).halign(gtk::Align::Center).build();
    words.append(&gtk::Image::from_icon_name("seidr-cloud-off-symbolic"));
    words.append(&gtk::Label::new(Some(tr!(common_offline))));
    words.set_tooltip_text(Some(tr!(common_cant_reach_server)));
    words
}

/// The pill at the foot of the side bar.
pub fn pill(state: &State) -> gtk::Revealer {
    let pill = label();
    pill.add_css_class("offline-pill");
    let revealer = gtk::Revealer::builder().child(&pill).build();
    follow(
        state,
        &revealer,
        glib::clone!(
            #[weak]
            revealer,
            move |offline| revealer.set_reveal_child(offline)
        ),
    );
    revealer
}

/// What there still is, at the top of a page.
pub fn note(state: &State, words: &str) -> gtk::Revealer {
    let label = gtk::Label::builder()
        .label(words)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .xalign(0.0)
        .hexpand(true)
        .build();
    let card = gtk::Box::builder().spacing(12).css_classes(["card", "note"]).build();
    card.append(&gtk::Image::from_icon_name("seidr-cloud-off-symbolic"));
    card.append(&label);
    let note = gtk::Revealer::builder().child(&card).build();
    follow(
        state,
        &note,
        glib::clone!(
            #[weak]
            note,
            move |offline| note.set_reveal_child(offline)
        ),
    );
    note
}

/// A page's title, with "Offline" under it while `narrow` (there's no side bar to say so).
pub fn title(state: &State, title: &gtk::Label, narrow: &gtk::Widget) -> gtk::Box {
    let words = label();
    words.add_css_class("caption");
    words.add_css_class("dimmed");
    words.set_visible(false);
    let whole = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).build();
    whole.append(title);
    whole.append(&words);
    let offline = Rc::new(std::cell::Cell::new(false));
    let show = {
        let (words, offline, window) = (words.downgrade(), offline.clone(), narrow.downgrade());
        Rc::new(move || {
            if let (Some(words), Some(window)) = (words.upgrade(), window.upgrade()) {
                words.set_visible(offline.get() && window.property::<bool>("narrow"));
            }
        })
    };
    let changed = show.clone();
    let handler = RefCell::new(Some(narrow.connect_notify_local(Some("narrow"), move |_, _| changed())));
    let window = narrow.downgrade();
    whole.connect_destroy(move |_| {
        if let (Some(window), Some(handler)) = (window.upgrade(), handler.take()) {
            window.disconnect(handler);
        }
    });
    follow(state, &whole, move |now| {
        offline.set(now);
        show();
    });
    whole
}
