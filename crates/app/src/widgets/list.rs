//! Lists and grids of [`Item`]s. GTK makes only the rows on screen, so a playlist of thousands costs the same as one of ten:
//! never build rows by hand for something the server decides the length of.

use std::{cell::RefCell, rc::Rc};

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use super::{card::Card, item::Item, row::Row};
use crate::{nav, page::Page};

/// The ⋮ menu for an item, made when it's asked for. `None`, or no entries, for no menu.
pub type MenuFor = Rc<dyn Fn(&Item) -> Option<gio::Menu>>;

pub struct ListOptions {
    /// Scrolls away with the rows: a playlist's picture and buttons, say.
    pub header: Option<gtk::Widget>,
    pub menu: Option<MenuFor>,
    /// What pressing a row does. Without it, opens the page its item names.
    pub activate: Option<Box<dyn Fn(&Item)>>,
}

impl Default for ListOptions {
    fn default() -> Self {
        Self { header: None, menu: None, activate: None }
    }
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
fn on_a_row(focus: &gtk::Widget) -> bool {
    focus.parent().is_some_and(|parent| parent.is::<gtk::ListView>() || parent.is::<gtk::GridView>())
}

/// Rows, in a list as long as you like. Goes in a page with `set_body`.
pub fn rows(items: &impl IsA<gio::ListModel>, options: ListOptions) -> gtk::ListView {
    let ListOptions { header, menu, activate } = options;
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, cell| {
        // Rows are made in bind: until then nobody knows if it's the header.
        if let Some(cell) = cell.downcast_ref::<gtk::ListItem>() {
            cell.set_selectable(false);
        }
    });
    let top = header.clone();
    factory.connect_bind(move |_, cell| {
        let Some(cell) = cell.downcast_ref::<gtk::ListItem>() else { return };
        let Some(item) = cell.item().and_downcast::<Item>() else {
            cell.set_activatable(false);
            cell.set_focusable(false);
            cell.set_child(top.as_ref());
            return;
        };
        let row = match cell.child().and_downcast::<Row>() {
            Some(row) => row,
            None => {
                let row = Row::new(menu.clone());
                cell.set_child(Some(&row));
                row
            }
        };
        cell.set_activatable(true);
        cell.set_focusable(true);
        cell.set_accessible_label(&item.title());
        cell.set_accessible_description(&item.subtitle());
        row.set_item(Some(&item));
    });
    factory.connect_unbind(|_, cell| {
        let Some(cell) = cell.downcast_ref::<gtk::ListItem>() else { return };
        match cell.child().and_downcast::<Row>() {
            Some(row) => row.set_item(None),
            // The header goes back on its shelf, for whichever cell shows it next.
            None => cell.set_child(None::<&gtk::Widget>),
        }
    });

    let model: gio::ListModel = if header.is_some() {
        let top = gio::ListStore::new::<glib::Object>();
        top.append(&glib::Object::new::<gtk::StringObject>());
        let both = gio::ListStore::new::<gio::ListModel>();
        both.append(&top);
        both.append(items.upcast_ref::<gio::ListModel>());
        gtk::FlattenListModel::new(Some(both)).upcast()
    } else {
        items.clone().upcast()
    };
    let view = gtk::ListView::builder()
        .model(&gtk::NoSelection::new(Some(model)))
        .factory(&factory)
        .single_click_activate(true)
        .tab_behavior(gtk::ListTabBehavior::Item)
        // A header that wraps has a natural height well over its least.
        .vscroll_policy(gtk::ScrollablePolicy::Natural)
        .css_classes(["items"])
        .build();
    view.connect_activate(move |view, position| {
        if let Some(item) = view.model().and_then(|m| m.item(position)).and_downcast::<Item>() {
            pressed(view, &item, activate.as_deref());
        }
    });
    space_plays(&view, on_a_row);
    if let Some(header) = header {
        show_all_of(&header, &view);
    }
    view
}

/// The keyboard coming back up into a page's header shows the whole of it, not just the button it lands on.
fn show_all_of(header: &gtk::Widget, view: &gtk::ListView) {
    let focus = gtk::EventControllerFocus::new();
    focus.connect_enter(glib::clone!(
        #[weak]
        view,
        move |_| view.scroll_to(0, gtk::ListScrollFlags::NONE, None)
    ));
    header.add_controller(focus);
}

/// Cards, as many across as fit.
pub fn grid(items: &impl IsA<gio::ListModel>, options: ListOptions) -> gtk::GridView {
    let ListOptions { menu, activate, .. } = options;
    let view = gtk::GridView::builder()
        .model(&gtk::NoSelection::new(Some(items.clone())))
        .factory(&cards(menu, false))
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
    view
}

pub(super) fn cards(menu: Option<MenuFor>, fixed: bool) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, cell| {
        if let Some(cell) = cell.downcast_ref::<gtk::ListItem>() {
            cell.set_selectable(false);
            cell.set_child(Some(&Card::new(menu.clone(), fixed)));
        }
    });
    factory.connect_bind(|_, cell| {
        let Some(cell) = cell.downcast_ref::<gtk::ListItem>() else { return };
        if let (Some(card), Some(item)) = (cell.child().and_downcast::<Card>(), cell.item().and_downcast::<Item>()) {
            cell.set_accessible_label(&item.title());
            cell.set_accessible_description(&item.subtitle());
            card.set_item(Some(&item));
        }
    });
    factory.connect_unbind(|_, cell| {
        if let Some(card) = cell.downcast_ref::<gtk::ListItem>().and_then(|c| c.child()).and_downcast::<Card>() {
            card.set_item(None);
        }
    });
    factory
}

pub(super) fn activate(view: &impl IsA<gtk::Widget>, item: &Item, activate: Option<&dyn Fn(&Item)>) {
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

/// The menu on a right click, a long press by touch, the Menu key and Shift+F10.
pub(super) fn add_pointer_menu<W: IsA<gtk::Widget>>(
    widget: &W,
    menu_for: MenuFor,
    item: impl Fn(&W) -> Option<Item> + 'static,
) {
    let weak = widget.downgrade();
    let show = Rc::new(move |at: Option<(f64, f64)>| {
        let Some(widget) = weak.upgrade() else { return };
        let Some(menu) = item(&widget).and_then(|item| menu_for(&item)) else { return };
        let popover = gtk::PopoverMenu::builder().menu_model(&menu).has_arrow(false).halign(gtk::Align::Start).build();
        let (x, y) = at.unwrap_or((24.0, f64::from(widget.height()) / 2.0));
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        let Some(cell) = widget.parent() else { return };
        popover.set_parent(&widget);
        popover.connect_closed(move |popover| {
            // The action it chose runs just after it closes, and needs to find its way up from here.
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
            cell.grab_focus();
        });
        popover.popup();
        // A key let go of at once: the desktop won't have it.
        if !popover.is_mapped() {
            popover.unparent();
        }
    });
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

    // The keys go to the cell around the row, which has the focus.
    let shown = show;
    widget.connect_parent_notify(move |widget| {
        let Some(cell) = widget.parent() else { return };
        let keys = gtk::ShortcutController::new();
        let trigger = gtk::ShortcutTrigger::parse_string("Menu|<Shift>F10");
        let show = shown.clone();
        let action = gtk::CallbackAction::new(move |_, _| {
            show(None);
            glib::Propagation::Stop
        });
        keys.add_shortcut(gtk::Shortcut::new(trigger, Some(action)));
        cell.add_controller(keys);
    });
}
