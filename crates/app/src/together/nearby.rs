//! People near over Bluetooth, on Home, and whether they may be looked for and find this computer's queue.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use adw::prelude::*;
use seidr_engine::{
    bluetooth::Radio,
    sharing::{Looks, Sharing},
};
use seidr_i18n::tr;

use super::{opens, watching};
use crate::{
    backend,
    browse::{Held, follow},
    window::Window,
};

/// Asks once whether people near may be looked for, and find this computer's queue, when there's somebody on the server to
/// share it with. Bluetooth isn't used before. No is remembered as well, and Listen together and Settings have the way back.
pub fn ask(window: &Window) {
    let Ok(engine) = backend::engine() else { return };
    let weak = window.downgrade();
    let look = Rc::new(move || {
        let (Some(window), Ok(engine)) = (weak.upgrade(), backend::engine()) else { return };
        let wanted = is_open(&engine.sharing) && engine.sharing.others_here();
        // Never over something else: there'll be another time.
        if wanted && window.is_mapped() && window.visible_dialog().is_none() {
            put(&window);
        }
    });
    let again = || {
        let look = look.clone();
        move || look()
    };
    let (radio, listed, mapped) = (again(), again(), again());
    follow(engine.sharing.bluetooth(), move |_| radio()).for_good();
    follow(engine.listing.watch(), move |_| listed()).for_good();
    window.connect_map(move |_| mapped());
}

/// Nobody's said yet, and there's Bluetooth to say it about.
fn is_open(sharing: &Sharing) -> bool {
    sharing.lets_near().borrow().is_none() && *sharing.bluetooth().borrow() == Radio::On
}

/// The same over Listen together, which somebody has just opened to find people.
pub fn ask_over(dialog: &adw::Dialog) {
    if backend::engine().is_ok_and(|e| is_open(&e.sharing)) {
        put(dialog);
    }
}

fn put(over: &impl IsA<gtk::Widget>) {
    let dialog = adw::AlertDialog::builder()
        .heading(tr!(permission_together_title))
        .body(tr!(share_near_ask))
        .default_response("yes")
        .close_response("no")
        .build();
    dialog.add_responses(&[("no", tr!(share_not_now)), ("yes", tr!(login_allow))]);
    dialog.set_response_appearance("yes", adw::ResponseAppearance::Suggested);
    dialog.connect_response(None, |_, said| {
        if let Ok(engine) = backend::engine() {
            engine.sharing.let_near(said == "yes");
        }
    });
    dialog.present(Some(over));
}

/// Has people near looked for while `widget` is on screen and the server can't be reached: with it, Listening now has them.
pub fn look_while_offline<W: IsA<gtk::Widget>>(widget: &W) {
    let going: Rc<RefCell<Option<Held>>> = Rc::default();
    let start = {
        let going = going.clone();
        move |_: &W| {
            let Ok(engine) = backend::engine() else { return };
            let looks: Cell<Option<Looks>> = Cell::default();
            let held = follow(engine.status.watch(), move |status| {
                let had = looks.take();
                let look = || backend::engine().ok().map(|e| e.sharing.look_near(false));
                looks.set(if status.online() { None } else { had.or_else(look) });
            });
            going.replace(Some(held));
        }
    };
    if widget.is_mapped() {
        start(widget);
    }
    widget.connect_map(start);
    widget.connect_unmap(move |_| drop(going.take()));
}

/// `title` and a way into Listen together, for when `shelf` has nobody in it and Bluetooth has found someone. `changed` is
/// told before it comes or goes, and (true) after.
pub fn alone(title: &str, shelf: &gtk::Box, changed: impl Fn(&gtk::Box, bool) + 'static) -> gtk::Box {
    let heading = gtk::Label::builder()
        .label(title)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["title-3"])
        .accessible_role(gtk::AccessibleRole::Heading)
        .build();
    let top = gtk::Box::builder().css_classes(["shelf-top"]).build();
    top.append(&heading);
    let button = opens(true);
    button.set_halign(gtk::Align::Start);
    button.set_css_classes(&["flat"]);
    let under = gtk::Box::builder().margin_start(12).margin_end(12).margin_bottom(12).build();
    under.append(&button);
    let alone =
        gtk::Box::builder().orientation(gtk::Orientation::Vertical).visible(false).css_classes(["shelf-whole"]).build();
    alone.append(&top);
    alone.append(&under);
    let of = shelf.downgrade();
    watching(&alone, move |alone| {
        let empty = of.upgrade().is_some_and(|s| !s.is_visible());
        let there = empty && backend::engine().is_ok_and(|e| !e.sharing.found().borrow().is_empty());
        if there == alone.is_visible() {
            return;
        }
        let place = alone.parent().and_downcast::<gtk::Box>();
        place.iter().for_each(|p| changed(p, false));
        alone.set_visible(there);
        place.iter().for_each(|p| changed(p, true));
    });
    // Whoever's in it comes and goes by itself.
    let weak = alone.downgrade();
    shelf.connect_visible_notify(move |shelf| {
        let found = backend::engine().is_ok_and(|e| !e.sharing.found().borrow().is_empty());
        weak.upgrade().iter().for_each(|a| a.set_visible(!shelf.is_visible() && found));
    });
    alone
}
