//! A row of cards that scrolls sideways, under a title: Home's and an artist's. Hidden while it's empty.

use adw::prelude::*;
use gtk::{gdk, gio, glib, graphene};
use seidr_i18n::tr;

use super::{
    item::Item,
    list::{self, MenuFor},
};
use crate::page::Page;

/// A shelf with its title.
const WHOLE: &str = "shelf-whole";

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
        super::let_wrap(&all);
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

    let shelf = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes([WHOLE]).build();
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
            // After the page has seen to the card. By where it is on the page, as that isn't laid out again yet: a second
            // step from where it was would go too far.
            let shelf = shelf.downgrade();
            glib::idle_add_local_full(glib::Priority::DEFAULT, move || {
                shelf.upgrade().iter().for_each(show_all);
                glib::ControlFlow::Break
            });
        }
    ));
    scroller.add_controller(focus);
    up_and_down(&shelf, view);
    shelf
}

fn show_all(shelf: &gtk::Box) {
    let page = shelf.ancestor(gtk::Viewport::static_type()).and_downcast::<gtk::Viewport>();
    let Some((along, all)) = page.and_then(|page| page.vadjustment().zip(page.child())) else { return };
    if let Some(top) = shelf.compute_point(&all, &graphene::Point::zero()).map(|p| f64::from(p.y())) {
        along.clamp_page(top, top + f64::from(shelf.height()));
    }
}

/// The list would take these as well, and stay where it is.
fn up_and_down(shelf: &gtk::Box, view: &gtk::ListView) {
    let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        shelf,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, _, held| {
            let to = match key {
                gdk::Key::Up | gdk::Key::KP_Up => gtk::DirectionType::Up,
                gdk::Key::Down | gdk::Key::KP_Down => gtk::DirectionType::Down,
                _ => return glib::Propagation::Proceed,
            };
            if !held.difference(gdk::ModifierType::LOCK_MASK).is_empty() {
                return glib::Propagation::Proceed;
            }
            leave(shelf.upcast_ref(), to);
            glib::Propagation::Stop
        }
    ));
    view.add_controller(keys);
}

/// On to whatever's next above or below `from` on its page. With nothing there it stays.
fn leave(from: &gtk::Widget, to: gtk::DirectionType) {
    let mut from = from.clone();
    while !from.is::<Page>() {
        let mut beside = next(&from, to);
        while let Some(widget) = beside {
            if enter(&widget, to) {
                return;
            }
            beside = next(&widget, to);
        }
        let Some(parent) = from.parent() else { return };
        from = parent;
    }
}

fn next(from: &gtk::Widget, to: gtk::DirectionType) -> Option<gtk::Widget> {
    if to == gtk::DirectionType::Up { from.prev_sibling() } else { from.next_sibling() }
}

/// Gives it the keyboard: a shelf's cards, rather than what's beside its title.
fn enter(widget: &gtk::Widget, to: gtk::DirectionType) -> bool {
    if !widget.is_visible() {
        return false;
    }
    let cards = widget.last_child().filter(|last| widget.has_css_class(WHOLE) && last.is::<gtk::ScrolledWindow>());
    if let Some(cards) = cards {
        return cards.child_focus(to);
    }
    if !widget.is::<gtk::Box>() {
        return widget.child_focus(to);
    }
    let first = if to == gtk::DirectionType::Up { widget.last_child() } else { widget.first_child() };
    std::iter::successors(first, |w| next(w, to)).any(|w| enter(&w, to))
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
