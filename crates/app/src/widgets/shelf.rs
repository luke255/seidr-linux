//! A row of cards that scrolls sideways, under a title: Home's and an artist's. Hidden while it's empty.

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_i18n::tr;

use super::{
    item::Item,
    list::{self, MenuFor},
};

/// `see_all` is an action to run (`win.library::albums`) and gives the title a "See all" beside it.
pub fn new(title: &str, items: &impl IsA<gio::ListModel>, see_all: Option<&str>, menu: Option<MenuFor>) -> gtk::Box {
    let view = view(items, &list::cards(menu, None, true));
    view.connect_activate(|view, position| {
        if let Some(item) = view.model().and_then(|m| m.item(position)).and_downcast::<Item>() {
            list::activate(view, &item, None);
        }
    });
    around(title, &view, items, see_all)
}

/// The cards alone, for a row of another kind.
pub fn view(items: &impl IsA<gio::ListModel>, cards: &gtk::SignalListItemFactory) -> gtk::ListView {
    let view = gtk::ListView::builder()
        .orientation(gtk::Orientation::Horizontal)
        .model(&gtk::NoSelection::new(Some(items.clone())))
        .factory(cards)
        .single_click_activate(true)
        .tab_behavior(gtk::ListTabBehavior::Item)
        .css_classes(["items", "cards", "shelf"])
        .build();
    list::menu_keys(&view);
    view
}

/// Puts one more at the end of a shelf's title.
pub fn beside(shelf: &gtk::Box, button: &gtk::Button) {
    let top = shelf.first_child().and_then(|top| top.last_child());
    if let Some(end) = top.and_downcast::<gtk::Box>() {
        end.prepend(button);
    }
}

/// The title over `view`, and what goes with them.
pub fn around(title: &str, view: &gtk::ListView, items: &impl IsA<gio::ListModel>, see_all: Option<&str>) -> gtk::Box {
    view.update_property(&[gtk::accessible::Property::Label(title)]);
    let scroller = gtk::ScrolledWindow::builder()
        .vscrollbar_policy(gtk::PolicyType::Never)
        .hscrollbar_policy(gtk::PolicyType::External)
        .child(view)
        .build();

    let heading = gtk::Label::builder()
        .label(title)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["title-3"])
        .accessible_role(gtk::AccessibleRole::Heading)
        .build();
    // Large text in a small window puts the buttons on a line of their own, rather than cutting the title to nothing.
    let top = adw::WrapBox::builder()
        .child_spacing(6)
        .justify(adw::JustifyMode::Spread)
        .justify_last_line(true)
        .css_classes(["shelf-top"])
        .build();
    top.append(&heading);
    let end = gtk::Box::builder().spacing(6).build();
    if let Some(action) = see_all {
        let all = gtk::Button::builder().label(tr!(home_see_all)).css_classes(["flat"]).build();
        all.set_detailed_action_name(action);
        // Its own word would win over a label given to it.
        all.reset_relation(gtk::AccessibleRelation::LabelledBy);
        all.update_property(&[gtk::accessible::Property::Label(&format!("{title}: {}", tr!(home_see_all)))]);
        end.append(&all);
    }
    let adjustment = scroller.hadjustment();
    let arrows = gtk::Box::builder().spacing(6).valign(gtk::Align::Center).build();
    for (icon, tooltip, way) in
        [("go-previous-symbolic", tr!(shelf_previous), -1.0), ("go-next-symbolic", tr!(shelf_next), 1.0)]
    {
        // For a mouse without a sideways wheel. The keyboard has the arrow keys, so Tab passes these by.
        let arrow = gtk::Button::builder()
            .icon_name(icon)
            .tooltip_text(tooltip)
            .css_classes(["circular", "flat"])
            .focusable(false)
            .build();
        arrow.connect_clicked(glib::clone!(
            #[weak]
            adjustment,
            #[weak]
            scroller,
            move |_| slide(&scroller, &adjustment, way)
        ));
        let update = glib::clone!(
            #[weak]
            arrow,
            move |a: &gtk::Adjustment| {
                let end = a.upper() - a.page_size();
                arrow.set_sensitive(if way < 0.0 { a.value() > 0.5 } else { a.value() < end - 0.5 });
            }
        );
        update(&adjustment);
        adjustment.connect_value_changed(update.clone());
        adjustment.connect_changed(update);
        arrows.append(&arrow);
    }
    // Nothing to scroll, no arrows.
    adjustment.connect_changed(glib::clone!(
        #[weak]
        arrows,
        move |a| arrows.set_visible(a.upper() > a.page_size() + 0.5)
    ));
    end.append(&arrows);
    top.append(&end);

    let shelf = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["shelf-whole"]).build();
    shelf.append(&top);
    shelf.append(&scroller);

    // At its start, it stays there when something new comes first; further along, what's being looked at stays put.
    items.connect_items_changed(glib::clone!(
        #[weak]
        view,
        #[weak]
        adjustment,
        move |_, at, _, came| {
            let from = if view.direction() == gtk::TextDirection::Rtl {
                adjustment.upper() - adjustment.page_size() - adjustment.value()
            } else {
                adjustment.value()
            };
            if at == 0 && came > 0 && from < 1.0 {
                view.scroll_to(0, gtk::ListScrollFlags::NONE, None);
            }
        }
    ));

    let hide = glib::clone!(
        #[weak]
        shelf,
        move |items: &gio::ListModel| shelf.set_visible(items.n_items() > 0)
    );
    let items = items.clone().upcast::<gio::ListModel>();
    hide(&items);
    items.connect_items_changed(move |items, _, _, _| hide(items));

    // The keyboard coming to a card brings the title into view with it.
    let focus = gtk::EventControllerFocus::new();
    focus.connect_enter(glib::clone!(
        #[weak]
        shelf,
        move |_| {
            if let Some(page) = shelf.ancestor(gtk::Viewport::static_type()).and_downcast::<gtk::Viewport>() {
                page.scroll_to(&shelf, None);
            }
        }
    ));
    scroller.add_controller(focus);
    shelf
}

/// Most of a screenful along, so the last card in sight is still there to go on from.
fn slide(scroller: &gtk::ScrolledWindow, adjustment: &gtk::Adjustment, way: f64) {
    let to = (adjustment.value() + way * (adjustment.page_size() * 0.8)).clamp(0.0, adjustment.upper());
    let target = adw::PropertyAnimationTarget::new(adjustment, "value");
    adw::TimedAnimation::builder()
        .widget(scroller)
        .value_from(adjustment.value())
        .value_to(to)
        .duration(300)
        .easing(adw::Easing::EaseOutCubic)
        .target(&target)
        .build()
        .play();
}
