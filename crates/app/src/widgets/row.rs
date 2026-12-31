//! One line of a list: a cover or a number, a title over a subtitle, a length, and the ⋮ menu. Made by [`super::list`].

use std::cell::{OnceCell, RefCell};

use gtk::{glib, pango, prelude::*, subclass::prelude::*};
use seidr_i18n::tr;

use super::{
    cover::Cover,
    item::Item,
    list::{self, MenuFor},
    swipe::{self, Dragged, Swipe, Swiped},
};
use crate::listening::{self, People};

/// The cover's size in a row.
const COVER: i32 = 48;
/// A track's number, or the bars in its place while it plays: as wide as each other, so titles line up.
const NUMBER: i32 = 36;
/// The same for a playlist in a folder, whose row is bigger.
const BIG_COVER: i32 = 60;
/// How far in each folder puts what's in it.
const INDENT: i32 = 24;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Row {
        pub item: RefCell<Option<Item>>,
        pub bindings: RefCell<Vec<glib::Binding>>,
        pub handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub parts: OnceCell<Parts>,
    }

    pub struct Parts {
        pub cover: Cover,
        pub number: gtk::Label,
        pub playing: gtk::Image,
        pub title: gtk::Label,
        pub subtitle: gtk::Label,
        pub second: gtk::Box,
        pub badge: gtk::Image,
        pub trailing: gtk::Label,
        /// Made for the first row that has somebody.
        pub people: OnceCell<People>,
        /// Which way a folder opens, made for the first row that is one.
        pub fold: OnceCell<gtk::Image>,
        pub menu: gtk::MenuButton,
        pub locked: gtk::Image,
        pub handle: gtk::Image,
        pub has_menu: bool,
        /// The cover's at the end, and only there if it has one.
        pub in_folder: bool,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Row {
        const NAME: &'static str = "SeidrRow";
        type Type = super::Row;
        type ParentType = gtk::Box;
    }

    impl ObjectImpl for Row {}
    impl WidgetImpl for Row {}
    impl BoxImpl for Row {}
}

glib::wrapper! {
    pub struct Row(ObjectSubclass<imp::Row>)
        @extends gtk::Box, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

impl Row {
    pub fn new(menu_for: Option<MenuFor>, swiped: Option<Swiped>, dragged: Option<Dragged>) -> Self {
        Self::make(menu_for, swiped, dragged, false)
    }

    /// For a playlist on its folder's page: bigger, with its picture at the end. One with no icon has none.
    pub fn in_folder() -> Self {
        Self::make(None, None, None, true)
    }

    fn make(menu_for: Option<MenuFor>, swiped: Option<Swiped>, dragged: Option<Dragged>, in_folder: bool) -> Self {
        let row: Self = glib::Object::builder().property("spacing", 12).build();
        row.add_css_class("item-row");

        let cover = Cover::new(if in_folder { BIG_COVER } else { COVER });
        let number =
            gtk::Label::builder().width_chars(3).width_request(NUMBER).css_classes(["numeric", "dimmed"]).build();
        let playing = gtk::Image::builder()
            .icon_name("seidr-playing-symbolic")
            .css_classes(["accent"])
            .width_request(NUMBER)
            .build();
        // A screen reader has both from the row (`name`), and would say them again.
        let title = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        let subtitle = gtk::Label::builder()
            .accessible_role(gtk::AccessibleRole::Presentation)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(pango::EllipsizeMode::End)
            .css_classes(["caption", "dimmed"])
            .build();
        let badge = gtk::Image::builder().css_classes(["badge", "accent"]).build();
        let second = gtk::Box::builder().spacing(6).build();
        second.append(&badge);
        second.append(&subtitle);
        let words = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(3)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();
        words.append(&title);
        words.append(&second);
        let trailing = gtk::Label::builder().css_classes(["numeric", "dimmed", "caption"]).build();
        let menu = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .valign(gtk::Align::Center)
            .css_classes(["flat", "circular"])
            .tooltip_text(tr!(common_more))
            .visible(menu_for.is_some())
            .build();
        menu.set_focus_on_click(false);
        let locked = gtk::Image::builder()
            .icon_name("system-lock-screen-symbolic")
            .tooltip_text(tr!(common_not_approved_yet))
            .css_classes(["row-lock"])
            .visible(false)
            .build();
        let handle = gtk::Image::builder()
            .icon_name("list-drag-handle-symbolic")
            .tooltip_text(tr!(common_drag_to_reorder))
            .css_classes(["handle", "dimmed"])
            .visible(false)
            .build();
        handle.set_cursor_from_name(Some("grab"));
        let has_menu = menu_for.is_some();

        for part in [cover.upcast_ref::<gtk::Widget>(), number.upcast_ref(), playing.upcast_ref()] {
            row.append(part);
        }
        row.append(&words);
        row.append(&trailing);
        row.append(&menu);
        row.append(&locked);
        row.append(&handle);
        if in_folder {
            row.add_css_class("in-folder");
            title.add_css_class("title");
            row.reorder_child_after(&cover, Some(&trailing));
        }
        if let Some(menu_for) = menu_for {
            super::list::add_menu(&row, &menu, menu_for, |row| row.item());
        }
        let parts = imp::Parts {
            cover,
            number,
            playing,
            title,
            subtitle,
            second,
            badge,
            trailing,
            people: OnceCell::new(),
            fold: OnceCell::new(),
            menu,
            locked,
            handle,
            has_menu,
            in_folder,
        };
        row.imp().parts.set(parts).ok();
        super::list::mark_opened(&row, Self::item);
        if let Some(swiped) = swiped {
            let (icon, can) = ("seidr-queue-symbolic", |item: &Item| !item.locked());
            swipe::add(&row, Swipe { icon, class: "accent", both: false, can: std::rc::Rc::new(can), does: swiped });
        }
        if let Some(dragged) = dragged {
            swipe::can_drag(&row, dragged);
        }
        row
    }

    pub fn item(&self) -> Option<Item> {
        self.imp().item.borrow().clone()
    }

    /// Follows this item until told another, or none.
    pub fn set_item(&self, item: Option<&Item>) {
        let imp = self.imp();
        for binding in imp.bindings.take() {
            binding.unbind();
        }
        if let Some(old) = imp.item.take() {
            for handler in imp.handlers.take() {
                old.disconnect(handler);
            }
            old.hidden();
        }
        let (Some(item), Some(parts)) = (item, imp.parts.get()) else { return };
        imp.item.replace(Some(item.clone()));
        item.shown();

        let bind = |from, to: &gtk::Widget, prop| item.bind_property(from, to, prop).sync_create().build();
        let there = |from, to: &gtk::Widget| {
            item.bind_property(from, to, "visible")
                .transform_to(|_, text: String| Some(!text.is_empty()))
                .sync_create()
                .build()
        };
        imp.bindings.replace(vec![
            bind("title", parts.title.upcast_ref(), "label"),
            bind("subtitle", parts.subtitle.upcast_ref(), "label"),
            there("subtitle", parts.second.upcast_ref()),
            bind("trailing", parts.trailing.upcast_ref(), "label"),
            there("trailing", parts.trailing.upcast_ref()),
            bind("cover", parts.cover.upcast_ref(), "paintable"),
            bind("icon", parts.cover.upcast_ref(), "icon"),
            bind("movable", parts.handle.upcast_ref(), "visible"),
            bind("round", parts.cover.upcast_ref(), "round"),
            bind("sign", parts.cover.upcast_ref(), "sign"),
            bind("badge", parts.badge.upcast_ref(), "icon-name"),
            there("badge", parts.badge.upcast_ref()),
            bind("badge-label", parts.badge.upcast_ref(), "tooltip-text"),
        ]);
        let update = glib::clone!(
            #[weak(rename_to = row)]
            self,
            move |item: &Item| row.update(item)
        );
        update(item);
        imp.handlers.replace(vec![
            item.connect_playing_notify(update.clone()),
            item.connect_number_notify(update.clone()),
            item.connect_available_notify(update.clone()),
            item.connect_locked_notify(update.clone()),
            item.connect_icon_notify(update.clone()),
            item.connect_lifted_notify(update),
            item.connect_unfolded_notify(glib::clone!(
                #[weak(rename_to = row)]
                self,
                move |item| row.fold(item)
            )),
            item.connect_listeners_notify(glib::clone!(
                #[weak(rename_to = row)]
                self,
                move |item| row.show_listeners(item)
            )),
        ]);
        self.show_listeners(item);
        self.fold(item);
    }

    /// Set in by the folders it's in, and with an arrow if it's one that opens in place.
    fn fold(&self, item: &Item) {
        let Some(parts) = self.imp().parts.get() else { return };
        parts.cover.set_margin_start(INDENT * item.depth().min(4) as i32);
        if !item.unfolds() {
            if let Some(arrow) = parts.fold.get() {
                arrow.set_visible(false);
                self.reset_state(gtk::AccessibleState::Expanded);
            }
            return;
        }
        let arrow = parts.fold.get_or_init(|| {
            let arrow = gtk::Image::builder().css_classes(["dimmed"]).build();
            self.insert_child_after(&arrow, Some(&parts.trailing));
            arrow
        });
        arrow.set_visible(true);
        arrow.set_icon_name(Some(if item.unfolded() { "pan-up-symbolic" } else { "pan-down-symbolic" }));
        self.update_state(&[gtk::accessible::State::Expanded(Some(item.unfolded()))]);
    }

    /// Its name to a screen reader, for as long as it shows this item.
    pub fn name(&self, cell: &gtk::ListItem) {
        let Some(item) = self.item() else { return };
        for (from, to) in [("title", "accessible-label"), ("subtitle", "accessible-description")] {
            let binding = item.bind_property(from, cell, to).sync_create().build();
            self.imp().bindings.borrow_mut().push(binding);
        }
    }

    fn show_listeners(&self, item: &Item) {
        let Some(parts) = self.imp().parts.get() else { return };
        let users: Vec<String> = item.listeners().lines().map(str::to_owned).collect();
        if users.is_empty() && parts.people.get().is_none() {
            return;
        }
        let people = parts.people.get_or_init(|| {
            let people = People::new(22, 2);
            people.widget.set_accessible_role(gtk::AccessibleRole::Img);
            self.insert_child_after(&people.widget, Some(&parts.trailing));
            people
        });
        if let Ok(engine) = crate::backend::engine() {
            people.show(&users, &|u| engine.listening.others().borrow().face(u));
        }
        people.widget.set_visible(!users.is_empty());
        let names = listening::names(&users);
        people.widget.set_tooltip_text(Some(&names));
        people.widget.update_property(&[gtk::accessible::Property::Label(&names)]);
    }

    fn update(&self, item: &Item) {
        let Some(parts) = self.imp().parts.get() else { return };
        let (number, playing) = (item.number(), item.playing());
        parts.number.set_label(&number.to_string());
        // A numbered one has a picture only if it says what stands in for one.
        parts.cover.set_visible((number == 0 && !parts.in_folder) || !item.icon().is_empty());
        parts.number.set_visible(number != 0 && !playing);
        parts.playing.set_visible(number != 0 && playing);
        parts.locked.set_visible(item.locked());
        parts.menu.set_visible(parts.has_menu && !item.locked() && !item.menuless());
        list::grey(self, !item.available());
        for (class, on) in [("playing", playing), ("lifted", item.lifted())] {
            if on {
                self.add_css_class(class);
            } else {
                self.remove_css_class(class);
            }
        }
        if playing {
            self.update_property(&[gtk::accessible::Property::Description(tr!(nav_now_playing))]);
        } else {
            self.reset_property(gtk::AccessibleProperty::Description);
        }
    }
}
