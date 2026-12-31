//! Lists and grids of [`Item`]s. GTK makes only the rows on screen, so a playlist of thousands costs the same as one of ten:
//! never build rows by hand for something the server decides the length of.

use std::{cell::RefCell, rc::Rc};

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use super::{
    card::Card,
    item::Item,
    row::Row,
    swipe::{self, Dragged, Dropped, Swiped},
};
use crate::{nav, page::Page};

/// The ⋮ menu for an item, made when it's asked for. `None`, or no entries, for no menu.
pub type MenuFor = Rc<dyn Fn(&Item) -> Option<gio::Menu>>;

pub type Activate = Box<dyn Fn(&Item)>;

#[derive(Default)]
pub struct ListOptions {
    /// Scrolls away with the rows: a playlist's picture and buttons, say.
    pub header: Option<gtk::Widget>,
    pub menu: Option<MenuFor>,
    /// What swiping a row to the right does, or the middle button: a song joins the queue.
    pub swiped: Option<Swiped>,
    /// The song a row is, to drag it onto the queue.
    pub dragged: Option<Dragged>,
    /// What it does with a song dragged onto it: a playlist takes it in.
    pub dropped: Option<Dropped>,
    /// What the Delete key does to a row.
    pub deleted: Option<Swiped>,
    /// What pressing a row does. Without it, opens the page its item names.
    pub activate: Option<Activate>,
    /// The items are lists of their own, each under the `heading` of its first, if it has one: an album's discs.
    pub headings: bool,
}

fn pressed(view: &impl IsA<gtk::Widget>, item: &Item, activate: Option<&dyn Fn(&Item)>) {
    if !item.available() {
        return;
    }
    match activate {
        Some(activate) => activate(item),
        None if !item.opens().is_empty() => nav::open(view, &item.opens()),
        None => {}
    }
}

/// Space plays and pauses wherever it isn't typing or pressing a button; a list would take it to select a row.
/// `here` says whether that's so of what has the keyboard.
pub fn space_plays(view: &impl IsA<gtk::Widget>, here: impl Fn(&gtk::Widget) -> bool + 'static) {
    let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    keys.connect_key_pressed(move |keys, key, _, held| {
        let plain = held.difference(gdk::ModifierType::LOCK_MASK).is_empty();
        let focus = keys.widget().and_then(|view| view.root()).and_then(|root| root.focus());
        if key == gdk::Key::space && plain && focus.is_some_and(|focus| here(&focus)) {
            if let Some(view) = keys.widget() {
                view.activate_action("win.play-pause", None).ok();
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    view.add_controller(keys);
}

/// On a row itself, not a button in one.
pub fn on_a_row(focus: &gtk::Widget) -> bool {
    focus.parent().is_some_and(|parent| parent.is::<gtk::ListView>() || parent.is::<gtk::GridView>())
}

fn parts(cell: &glib::Object) -> Option<(&gtk::ListItem, gtk::Box, Row)> {
    let cell = cell.downcast_ref::<gtk::ListItem>()?;
    let place = cell.child().and_downcast::<gtk::Box>()?;
    let row = place.first_child().and_downcast::<Row>()?;
    Some((cell, place, row))
}

/// Rows, in a list as long as you like. Goes in a page with `set_body`.
pub fn rows(items: &impl IsA<gio::ListModel>, options: ListOptions) -> gtk::ListView {
    let ListOptions { header, menu, swiped, dragged, dropped, deleted, activate, headings } = options;
    let factory = gtk::SignalListItemFactory::new();
    // A cell keeps the same child for good: GTK 4.24 crashes on End if one's swapped while it's being filled. So the header
    // goes into whichever cell shows it, over that cell's row.
    factory.connect_setup(move |_, cell| {
        if let Some(cell) = cell.downcast_ref::<gtk::ListItem>() {
            let place = gtk::Box::new(gtk::Orientation::Vertical, 0);
            let row = Row::new(menu.clone(), swiped.clone(), dragged.clone());
            if let Some(dropped) = &dropped {
                swipe::drop_on(&row, Row::item, dropped.clone());
            }
            place.append(&row);
            cell.set_selectable(false);
            cell.set_child(Some(&place));
        }
    });
    let top = header.clone();
    factory.connect_bind(move |_, cell| {
        let Some((cell, place, row)) = parts(cell) else { return };
        let item = cell.item().and_downcast::<Item>();
        cell.set_activatable(item.is_some());
        cell.set_focusable(item.is_some());
        row.set_visible(item.is_some());
        row.set_item(item.as_ref());
        if item.is_some() {
            row.name(cell);
        } else if let Some(top) = &top {
            if let Some(old) = top.parent().and_downcast::<gtk::Box>() {
                old.remove(top);
            }
            place.append(top);
        }
    });
    let top = header.clone();
    factory.connect_unbind(move |_, cell| {
        let Some((_, place, row)) = parts(cell) else { return };
        row.set_item(None);
        if let Some(top) = top.as_ref().filter(|top| top.parent().as_ref() == Some(place.upcast_ref())) {
            place.remove(top);
        }
    });

    let one = |of: &glib::Object, kind: glib::Type| {
        let list = gio::ListStore::with_type(kind);
        list.append(of);
        list.upcast::<gio::ListModel>()
    };
    let lists = gio::ListModel::static_type();
    let items = items.clone().upcast::<gio::ListModel>();
    let mut parts = if headings { items.clone() } else { one(items.upcast_ref(), lists) };
    if header.is_some() {
        let top = one(glib::Object::new::<gtk::StringObject>().upcast_ref(), glib::Object::static_type());
        let both = gio::ListStore::with_type(lists);
        both.append(&one(top.upcast_ref(), lists));
        both.append(&parts);
        parts = gtk::FlattenListModel::new(Some(both)).upcast();
    }
    // Each list in it is a section, and its heading goes over it.
    let model = gtk::FlattenListModel::new(Some(parts));
    let view = gtk::ListView::builder()
        .model(&gtk::NoSelection::new(Some(model)))
        .factory(&factory)
        .single_click_activate(true)
        .tab_behavior(gtk::ListTabBehavior::Item)
        // A header that wraps has a natural height well over its least.
        .vscroll_policy(gtk::ScrollablePolicy::Natural)
        .css_classes(["items"])
        .build();
    if headings {
        view.set_header_factory(Some(&heading_over_each()));
    }
    view.connect_activate(move |view, position| {
        if let Some(item) = view.model().and_then(|m| m.item(position)).and_downcast::<Item>() {
            pressed(view, &item, activate.as_deref());
        }
    });
    space_plays(&view, on_a_row);
    menu_keys(&view);
    if let Some(deleted) = deleted {
        delete_key(&view, deleted);
    }
    if let Some(header) = header {
        show_all_of(&header, &view);
    }
    view
}

fn delete_key(view: &gtk::ListView, does: Swiped) {
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |keys, key, _, held| {
        let plain = held.difference(gdk::ModifierType::LOCK_MASK).is_empty();
        if !plain || !matches!(key, gdk::Key::Delete | gdk::Key::KP_Delete) {
            return glib::Propagation::Proceed;
        }
        let focus = keys.widget().and_then(|view| view.root()).and_then(|root| root.focus()).filter(on_a_row);
        let row = focus.and_then(|cell| cell.first_child()?.first_child()).and_downcast::<Row>();
        match row.and_then(|row| row.item()) {
            Some(item) => {
                does(&item);
                glib::Propagation::Stop
            }
            None => glib::Propagation::Proceed,
        }
    });
    view.add_controller(keys);
}

fn heading_over_each() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, header| {
        if let Some(header) = header.downcast_ref::<gtk::ListHeader>() {
            let label = gtk::Label::builder()
                .xalign(0.0)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .css_classes(["title-3", "part-heading"])
                .accessible_role(gtk::AccessibleRole::Heading)
                .build();
            header.set_child(Some(&label));
        }
    });
    factory.connect_bind(|_, header| {
        let Some(header) = header.downcast_ref::<gtk::ListHeader>() else { return };
        let words = header.item().and_downcast::<Item>().map(|first| first.heading()).unwrap_or_default();
        if let Some(label) = header.child().and_downcast::<gtk::Label>() {
            label.set_visible(!words.is_empty());
            label.set_label(&words);
        }
    });
    factory
}

/// The keyboard coming back up into a page's header shows the whole of it, not just the button it lands on.
fn show_all_of(header: &gtk::Widget, view: &gtk::ListView) {
    let focus = gtk::EventControllerFocus::new();
    focus.connect_enter(glib::clone!(
        #[weak]
        view,
        move |_| {
            // `tiles` shows its own.
            let focus = view.root().and_then(|root| root.focus());
            let own = [gtk::FlowBox::static_type(), gtk::ListBox::static_type()];
            if focus.is_none_or(|focus| own.iter().all(|kind| focus.ancestor(*kind).is_none())) {
                view.scroll_to(0, gtk::ListScrollFlags::NONE, None);
            }
        }
    ));
    header.add_controller(focus);
}

/// Cards, as many across as fit.
pub fn grid(items: &impl IsA<gio::ListModel>, options: ListOptions) -> gtk::GridView {
    let ListOptions { menu, dropped, activate, .. } = options;
    let view = gtk::GridView::builder()
        .model(&gtk::NoSelection::new(Some(items.clone())))
        .factory(&cards(menu, dropped, false))
        .single_click_activate(true)
        .tab_behavior(gtk::ListTabBehavior::Item)
        .min_columns(1)
        .max_columns(12)
        // A card's least height is without its picture.
        .vscroll_policy(gtk::ScrollablePolicy::Natural)
        .css_classes(["items", "cards"])
        .build();
    view.connect_activate(move |view, position| {
        if let Some(item) = view.model().and_then(|m| m.item(position)).and_downcast::<Item>() {
            pressed(view, &item, activate.as_deref());
        }
    });
    space_plays(&view, on_a_row);
    menu_keys(&view);
    view
}

pub(super) fn cards(menu: Option<MenuFor>, dropped: Option<Dropped>, fixed: bool) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, cell| {
        if let Some(cell) = cell.downcast_ref::<gtk::ListItem>() {
            cell.set_selectable(false);
            let card = Card::new(menu.clone(), fixed);
            if let Some(dropped) = &dropped {
                swipe::drop_on(&card, Card::item, dropped.clone());
            }
            cell.set_child(Some(&card));
        }
    });
    factory.connect_bind(|_, cell| {
        let Some(cell) = cell.downcast_ref::<gtk::ListItem>() else { return };
        if let (Some(card), Some(item)) = (cell.child().and_downcast::<Card>(), cell.item().and_downcast::<Item>()) {
            card.set_item(Some(&item));
            card.name(cell);
        }
    });
    factory.connect_unbind(|_, cell| {
        if let Some(card) = cell.downcast_ref::<gtk::ListItem>().and_then(|c| c.child()).and_downcast::<Card>() {
            card.set_item(None);
        }
    });
    factory
}

pub(crate) fn activate(view: &impl IsA<gtk::Widget>, item: &Item, activate: Option<&dyn Fn(&Item)>) {
    pressed(view, item, activate);
}

/// Shows which row or card is open in the page beside the list. `item` is asked each time: rows are used again.
pub(super) fn mark_opened<W: IsA<gtk::Widget>>(widget: &W, item: fn(&W) -> Option<Item>) {
    let mark = move |widget: &W, page: &Page| {
        let open = item(widget).is_some_and(|item| !item.opens().is_empty() && item.opens() == page.opened());
        if open {
            widget.add_css_class("opened");
        } else {
            widget.remove_css_class("opened");
        }
    };
    let following = Rc::new(RefCell::new(None::<(glib::WeakRef<Page>, glib::SignalHandlerId)>));
    widget.connect_map(glib::clone!(
        #[strong]
        following,
        move |widget| {
            let Some(page) = widget.ancestor(Page::static_type()).and_downcast::<Page>() else { return };
            mark(widget, &page);
            let weak = widget.downgrade();
            let handler = page.connect_opened_notify(move |page| {
                if let Some(widget) = weak.upgrade() {
                    mark(&widget, page);
                }
            });
            following.replace(Some((page.downgrade(), handler)));
        }
    ));
    widget.connect_unmap(move |_| {
        if let Some((page, handler)) = following.take()
            && let Some(page) = page.upgrade()
        {
            page.disconnect(handler);
        }
    });
}

/// The menu on a ⋮ button, and wherever [`add_pointer_menu`] puts it.
pub(super) fn add_menu<W: IsA<gtk::Widget>>(
    widget: &W,
    button: &gtk::MenuButton,
    menu_for: MenuFor,
    item: impl Fn(&W) -> Option<Item> + Clone + 'static,
) {
    let weak = widget.downgrade();
    let (make, which) = (menu_for.clone(), item.clone());
    button.set_create_popup_func(move |button| {
        let menu = weak.upgrade().and_then(|w| which(&w)).and_then(|item| make(&item));
        button.set_menu_model(menu.as_ref());
    });
    add_pointer_menu(widget, menu_for, item);
}

/// The menu wherever [`on_menu_press`] has it.
pub(crate) fn add_pointer_menu<W: IsA<gtk::Widget>>(
    widget: &W,
    menu_for: MenuFor,
    item: impl Fn(&W) -> Option<Item> + 'static,
) {
    let weak = widget.downgrade();
    on_menu_press(widget, move |at| {
        let Some(widget) = weak.upgrade() else { return };
        let Some(menu) = item(&widget).and_then(|item| menu_for(&item)) else { return };
        let popover = gtk::PopoverMenu::builder().menu_model(&menu).has_arrow(false).halign(gtk::Align::Start).build();
        let (x, y) = at.unwrap_or((24.0, f64::from(widget.height()) / 2.0));
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        let cell = cell_of(&widget);
        popover.set_parent(&widget);
        popover.connect_closed(move |popover| {
            // The action it chose runs just after it closes, and needs to find its way up from here.
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
            if let Some(cell) = &cell {
                cell.grab_focus();
            }
        });
        popover.popup();
        // A key let go of at once: the desktop won't have it.
        if !popover.is_mapped() {
            popover.unparent();
        }
    });
}

/// Tells `show` of a right click, a long press by touch, and of the Menu key and Shift+F10, which have no place. The keys
/// need [`menu_keys`] on the list.
pub fn on_menu_press(widget: &impl IsA<gtk::Widget>, show: impl Fn(Option<(f64, f64)>) + 'static) {
    let show = Rc::new(show);
    let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
    let shown = show.clone();
    click.connect_pressed(move |click, _, x, y| {
        click.set_state(gtk::EventSequenceState::Claimed);
        shown(Some((x, y)));
    });
    widget.add_controller(click);
    let hold = gtk::GestureLongPress::builder().touch_only(true).build();
    let shown = show.clone();
    hold.connect_pressed(move |hold, x, y| {
        hold.set_state(gtk::EventSequenceState::Claimed);
        shown(Some((x, y)));
    });
    widget.add_controller(hold);

    let actions = gio::SimpleActionGroup::new();
    let menu = gio::SimpleAction::new("menu", None);
    menu.connect_activate(move |_, _| show(None));
    actions.add_action(&menu);
    widget.insert_action_group("item", Some(&actions));
}

/// Greys a row or card, or not, and has it said on the cell that has its name.
pub fn grey(widget: &impl IsA<gtk::Widget>, off: bool) {
    const CLASS: &str = "unavailable";
    if widget.has_css_class(CLASS) == off {
        return;
    }
    if off {
        widget.add_css_class(CLASS)
    } else {
        widget.remove_css_class(CLASS)
    }
    // Not while it's bound: a new cell is nobody's yet, and looking at it from here would be the end of it.
    let widget = widget.upcast_ref::<gtk::Widget>().downgrade();
    glib::idle_add_local_once(move || {
        let Some(widget) = widget.upgrade() else { return };
        let mut around = std::iter::successors(widget.parent(), WidgetExt::parent);
        if let Some(cell) = around.find(|w| w.type_().name() == "GtkListItemWidget") {
            cell.update_state(&[gtk::accessible::State::Disabled(widget.has_css_class(CLASS))]);
        }
    });
}

/// The cell around a row or card, which is what has the keyboard.
fn cell_of(widget: &impl IsA<gtk::Widget>) -> Option<gtk::Widget> {
    let mut cell = widget.clone().upcast::<gtk::Widget>();
    while !on_a_row(&cell) {
        cell = cell.parent()?;
    }
    Some(cell)
}

/// Menu and Shift+F10, for the row or card with the keyboard.
pub fn menu_keys(view: &impl IsA<gtk::Widget>) {
    let keys = gtk::ShortcutController::new();
    let action = gtk::CallbackAction::new(|view, _| {
        let mut within = view.root().and_then(|root| root.focus()).filter(on_a_row);
        while let Some(widget) = within {
            if widget.activate_action("item.menu", None).is_ok() {
                return glib::Propagation::Stop;
            }
            within = widget.first_child();
        }
        glib::Propagation::Proceed
    });
    keys.add_shortcut(gtk::Shortcut::new(gtk::ShortcutTrigger::parse_string("Menu|<Shift>F10"), Some(action)));
    view.add_controller(keys);
}
