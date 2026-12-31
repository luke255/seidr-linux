//! What's in a folder, under its page's `Hero` in the same list's `header`: cards ([`new`]) or rows ([`rows`]). For a few dozen:
//! every one of them is there all the time.

use adw::prelude::*;
use gtk::{gdk, gio, glib, graphene};

use super::{card::Card, item::Item, list, row::Row};

/// Two across on a phone and more where there's room, one if the text's large.
pub fn new(title: &str, items: &gio::ListStore) -> gtk::FlowBox {
    let tiles = gtk::FlowBox::builder()
        .homogeneous(true)
        .min_children_per_line(1)
        .max_children_per_line(6)
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["tiles"])
        .build();
    tiles.update_property(&[gtk::accessible::Property::Label(title)]);
    tiles.bind_model(Some(items), |item| {
        // A flow box gives a card its least height, which leaves out a cover that's as wide as there's room.
        let card = Card::new(None, true);
        let item = item.downcast_ref::<Item>();
        card.set_item(item);
        let child = gtk::FlowBoxChild::builder().child(&card).halign(gtk::Align::Start).build();
        if let Some(item) = item {
            let name = glib::clone!(
                #[weak]
                child,
                move |item: &Item| child.update_property(&[
                    gtk::accessible::Property::Label(&item.title()),
                    gtk::accessible::Property::Description(&item.subtitle()),
                ])
            );
            name(item);
            item.connect_title_notify(name.clone());
            item.connect_subtitle_notify(name);
        }
        reachable(child.upcast_ref());
        child.upcast()
    });
    tiles.connect_keynav_failed(leave);
    tiles.connect_child_activated(|tiles, child| {
        if let Some(item) = child.child().and_downcast::<Card>().and_then(|card| card.item()) {
            list::activate(tiles, &item, None);
        }
    });
    tiles
}

/// Playlists, a line each.
pub fn rows(title: &str, items: &gio::ListStore) -> gtk::ListBox {
    let rows =
        gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["items", "in-folder"]).build();
    rows.update_property(&[gtk::accessible::Property::Label(title)]);
    rows.bind_model(Some(items), |item| {
        let row = Row::in_folder();
        let item = item.downcast_ref::<Item>();
        row.set_item(item);
        let child = gtk::ListBoxRow::builder().child(&row).build();
        if let Some(item) = item {
            let name = glib::clone!(
                #[weak]
                child,
                move |item: &Item| child.update_property(&[
                    gtk::accessible::Property::Label(&item.title()),
                    gtk::accessible::Property::Description(&item.subtitle()),
                ])
            );
            name(item);
            item.connect_title_notify(name.clone());
            item.connect_subtitle_notify(name);
        }
        reachable(child.upcast_ref());
        child.upcast()
    });
    rows.connect_keynav_failed(leave);
    rows.connect_row_activated(|rows, child| {
        if let Some(item) = child.child().and_downcast::<Row>().and_then(|row| row.item()) {
            list::activate(rows, &item, None);
        }
    });
    rows
}

/// In sight while it has the keyboard, and Enter opens it: the list all of this is in would keep the key.
fn reachable(child: &gtk::Widget) {
    child.connect_has_focus_notify(|child| {
        if child.has_focus() {
            show(child);
        }
    });
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(|keys, key, _, _| {
        let enter = matches!(key, gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter);
        if enter && keys.widget().is_some_and(|child| child.activate()) {
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    child.add_controller(keys);
}

/// An arrow past the last goes on to the songs, and past the first back up to the buttons.
fn leave(from: &impl IsA<gtk::Widget>, way: gtk::DirectionType) -> glib::Propagation {
    let list = from.ancestor(gtk::ListView::static_type()).and_downcast::<gtk::ListView>();
    let Some(list) = list else { return glib::Propagation::Proceed };
    let left = match way {
        gtk::DirectionType::Down if list.model().is_some_and(|all| all.n_items() > 1) => {
            list.scroll_to(1, gtk::ListScrollFlags::FOCUS, None);
            true
        }
        gtk::DirectionType::Up => {
            let up = std::iter::successors(Some(from.clone().upcast::<gtk::Widget>()), |w| w.parent());
            let mut before = up.take_while(|w| w != &list).filter_map(|w| w.prev_sibling());
            before.any(|w| w.child_focus(gtk::DirectionType::TabBackward))
        }
        _ => false,
    };
    if left { glib::Propagation::Stop } else { glib::Propagation::Proceed }
}

/// The list scrolls to whole rows of its own, and all of this is one.
fn show(child: &gtk::Widget) {
    let Some(view) = child.ancestor(gtk::ListView::static_type()).and_downcast::<gtk::ListView>() else { return };
    let (Some(top), Some(by)) = (child.compute_point(&view, &graphene::Point::zero()), view.vadjustment()) else {
        return;
    };
    let (top, foot) = (f64::from(top.y()), f64::from(top.y()) + f64::from(child.height()));
    let past = foot - f64::from(view.height());
    let to = by.value() + if top < 0.0 { top } else { past.clamp(0.0, top) };
    // Not while the keyboard's still moving.
    glib::idle_add_local_once(move || by.set_value(to));
}
