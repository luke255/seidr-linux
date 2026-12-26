//! Listening together: who's in this device's queue, or whose could be joined, and being in somebody else's. The engine's
//! `sharing` does the work.

mod ask;
mod dialog;
mod nearby;
mod requests;

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::faces::Face;
use seidr_engine::{connect::Share, sharing::Joined, watch};
use seidr_i18n::tr;

pub use ask::Ask;
pub use dialog::open;
pub use nearby::{alone, look_while_offline};

use crate::{
    backend,
    browse::follow,
    listening::{self, People},
    outside,
    sheets::Layer,
    window::Window,
};

/// What's said of it. `user` is whose queue it is, or who's come or gone.
pub fn words(what: &Share, user: &str) -> String {
    match what {
        Share::Joined => tr!(share_joined, user = user),
        Share::Left => tr!(share_left, user = user),
        Share::YouJoined => tr!(share_you_joined, user = user),
        Share::Ended => tr!(share_ended, user = user),
        Share::Removed => tr!(share_removed, user = user),
        Share::Lost => tr!(connect_lost_connection, device = user),
        Share::Declined => tr!(share_declined, user = user),
        Share::NoAnswer => tr!(share_no_answer, user = user),
        Share::CantReach => tr!(common_cant_reach_server).into(),
        Share::NoSignal => tr!(share_no_signal, user = user),
        Share::NoSignalComputer => tr!(share_no_signal_computer, user = user),
        Share::NotApproved => tr!(common_not_approved_yet).into(),
        Share::CleanModeOn => tr!(clean_on_title).into(),
        Share::OnlyAdd => tr!(share_kid_only).into(),
        Share::AlreadyThere => tr!(share_kid_already).into(),
        Share::TooMany => tr!(share_kid_too_many).into(),
    }
}

/// The queue this device is in, if that's somebody else's.
fn joined() -> Option<Joined> {
    backend::engine().ok()?.sharing.joined().borrow().clone()
}

/// A kid in somebody else's queue may add songs to it, take out their own, and nothing else.
pub fn only_adds() -> bool {
    joined().is_some_and(|j| j.limited)
}

/// Everyone in the queue but whoever's here, each once: in somebody's queue it's them, then the others.
fn company() -> Vec<String> {
    let Ok(engine) = backend::engine() else { return vec![] };
    let all: Vec<String> = match &*engine.sharing.joined().borrow() {
        Some(j) => std::iter::once(&j.user).chain(&j.others).cloned().collect(),
        None => engine.sharing.members().borrow().iter().map(|m| m.user.clone()).collect(),
    };
    listening::each_once(all.iter())
}

/// Anybody's picture and colour.
pub fn face(user: &str) -> Face {
    let faces = backend::engine().map(|e| e.avatars.faces()).unwrap_or_default();
    faces.get(&seidr_core::faces::key(user)).cloned().unwrap_or_default()
}

/// For as long as the engine runs, window or none.
pub fn start(app: &adw::Application) {
    requests::start(app);
}

/// Once the window has its pages.
pub fn add(window: &Window) {
    let Ok(engine) = backend::engine() else { return };
    let open = |window: &Window, _: &gio::SimpleAction, _: Option<&glib::Variant>| dialog::open(window);
    window.add_action_entries([gio::ActionEntry::builder("together").activate(open).build()]);
    let (weak, was) = (window.downgrade(), Cell::new(false));
    follow(engine.sharing.joined(), move |joined| {
        let Some(window) = weak.upgrade() else { return };
        let state = window.state();
        state.set_in_anothers(joined.is_some());
        state.set_only_adds(joined.as_ref().is_some_and(|j| j.limited));
        outside::refresh();
        if joined.is_some() && !was.replace(joined.is_some()) && window.is_open() {
            for layer in [Layer::Art, Layer::Story, Layer::Queue] {
                window.close_sheet(layer);
            }
            window.open_sheet(Layer::NowPlaying);
        }
        was.set(joined.is_some());
    })
    .for_good();
    requests::attend(window);
    nearby::ask(window);
}

/// Has `look` run now, and whenever who's here, or could be, changes.
fn watching<W: IsA<gtk::Widget>>(widget: &W, look: impl Fn(&W) + 'static) {
    let Ok(engine) = backend::engine() else { return };
    let look = Rc::new(look);
    fn each<T: Clone + 'static, W: IsA<gtk::Widget>>(
        widget: &W,
        on: watch::Receiver<T>,
        look: &Rc<impl Fn(&W) + 'static>,
    ) {
        let (weak, look) = (widget.downgrade(), look.clone());
        let held = follow(on, move |_| {
            if let Some(widget) = weak.upgrade() {
                look(&widget);
            }
        });
        let held = Cell::new(Some(held));
        widget.connect_destroy(move |_| drop(held.take()));
    }
    each(widget, engine.sharing.joined(), &look);
    each(widget, engine.sharing.members(), &look);
    each(widget, engine.listing.watch(), &look);
    each(widget, engine.sharing.found(), &look);
}

/// It opens [`dialog`]. With words, it says what it is.
fn opens(says: bool) -> gtk::Button {
    let button = gtk::Button::builder().action_name("win.together").valign(gtk::Align::Center).build();
    if says {
        let face = adw::ButtonContent::builder().icon_name("system-users-symbolic").label(tr!(share_title)).build();
        button.set_child(Some(&face));
        button.set_css_classes(&["pill"]);
        crate::widgets::let_wrap(&button);
    } else {
        button.set_icon_name("system-users-symbolic");
        button.set_tooltip_text(Some(tr!(share_title)));
        button.set_css_classes(&["flat", "circular"]);
    }
    button
}

/// There while there's anybody to listen with, and lit in company.
pub fn button(says: bool) -> gtk::Button {
    let button = opens(says);
    watching(&button, |button| {
        let together = !company().is_empty();
        let others = backend::engine().is_ok_and(|e| e.sharing.others_here());
        button.set_visible(together || others);
        if together { button.add_css_class("on") } else { button.remove_css_class("on") }
    });
    button
}

/// Who they're listening with, in company.
pub fn line() -> gtk::Button {
    let people = People::new(24, 3);
    let words = gtk::Label::builder().ellipsize(gtk::pango::EllipsizeMode::End).build();
    let all = gtk::Box::builder().spacing(8).build();
    all.append(&people.widget);
    all.append(&words);
    let line = gtk::Button::builder()
        .child(&all)
        .action_name("win.together")
        .halign(gtk::Align::Center)
        .css_classes(["flat", "company"])
        .build();
    watching(&line, move |line| {
        let them = company();
        line.set_visible(!them.is_empty());
        people.show(&them, &face);
        if !them.is_empty() {
            words.set_label(&tr!(share_with, user = listening::names(&them)));
        }
    });
    line
}

/// Beside Listening now's title: there while somebody near could be joined.
pub fn near_button() -> gtk::Button {
    let button = opens(false);
    let look = |button: &gtk::Button| {
        button.set_visible(backend::engine().is_ok_and(|e| !e.sharing.near().is_empty()));
    };
    watching(&button, look);
    if let Ok(engine) = backend::engine() {
        let weak = button.downgrade();
        let held = follow(engine.connect.around(), move |_| {
            if let Some(button) = weak.upgrade() {
                look(&button);
            }
        });
        let held = Cell::new(Some(held));
        button.connect_destroy(move |_| drop(held.take()));
    }
    button
}
