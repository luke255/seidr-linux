//! Cards in rows under a page's `Hero`, in the same list's `header`: a folder's playlists. For a few dozen: every one of them
//! is there all the time.

use adw::prelude::*;
use gtk::{gio, glib, graphene};

use super::{card::Card, item::Item, list};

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
        child.connect_has_focus_notify(|child| {
            if child.has_focus() {
                show(child.upcast_ref());
            }
        });
        child.upcast()
    });
    tiles.connect_child_activated(|tiles, child| {
        if let Some(item) = child.child().and_downcast::<Card>().and_then(|card| card.item()) {
            list::activate(tiles, &item, None);
        }
    });
    tiles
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
