//! A cover with its title below, for shelves and grids. Made by [`super::list`] and [`super::shelf`].

use std::cell::{OnceCell, RefCell};

use gtk::{glib, pango, prelude::*, subclass::prelude::*};

use super::{
    cover::Cover,
    item::Item,
    list::{self, MenuFor},
};

/// How wide a cover is on a shelf, in `sp`, and at most in pixels.
const SHELF: f64 = 156.0;
const LARGEST: f64 = 240.0;

/// Makes `widget`, which isn't a cover, as high as one on a shelf and two of them wide.
pub fn fit_two(widget: &impl IsA<gtk::Widget>) {
    let size = |widget: &gtk::Widget| {
        let side = side(&widget.settings());
        widget.set_size_request(side * 2 + 24, side);
    };
    size(widget.upcast_ref());
    widget.settings().connect_gtk_xft_dpi_notify(glib::clone!(
        #[weak(rename_to = widget)]
        widget.upcast_ref::<gtk::Widget>(),
        move |_| size(&widget)
    ));
}

fn side(settings: &gtk::Settings) -> i32 {
    adw::LengthUnit::Sp.to_px(SHELF, Some(settings)).min(LARGEST) as i32
}

/// Makes `cover` the size of a shelf's: bigger with larger text, rather than cutting every title short.
pub fn fit_shelf(card: &impl IsA<gtk::Widget>, cover: &Cover) {
    let settings = card.settings();
    cover.set_size(side(&settings));
    settings.connect_gtk_xft_dpi_notify(glib::clone!(
        #[weak]
        cover,
        move |settings| cover.set_size(side(settings))
    ));
}

/// `words`, a title with a line under it, at the top of the height of a title of two lines, however short it is, so a shelf
/// doesn't change height as cards come and go. The spare line is below both: they belong together.
fn two_lines(words: &gtk::Box) -> gtk::Overlay {
    let height = gtk::Box::builder().orientation(words.orientation()).spacing(words.spacing()).build();
    for (lines, class) in [("\n", None), ("", Some("caption"))] {
        let line = gtk::Label::builder().label(lines).accessible_role(gtk::AccessibleRole::Presentation).build();
        line.set_css_classes(class.as_slice());
        height.append(&line);
    }
    words.set_valign(gtk::Align::Start);
    let both = gtk::Overlay::builder().child(&height).build();
    both.add_overlay(words);
    // Some scripts' lines are taller.
    both.set_measure_overlay(words, true);
    both
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Card {
        pub item: RefCell<Option<Item>>,
        pub bindings: RefCell<Vec<glib::Binding>>,
        pub handler: RefCell<Option<glib::SignalHandlerId>>,
        pub parts: OnceCell<(Cover, gtk::Label, gtk::Label, gtk::Image)>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Card {
        const NAME: &'static str = "SeidrCard";
        type Type = super::Card;
        type ParentType = gtk::Box;
    }

    impl ObjectImpl for Card {}
    impl WidgetImpl for Card {}
    impl BoxImpl for Card {}
}

glib::wrapper! {
    pub struct Card(ObjectSubclass<imp::Card>)
        @extends gtk::Box, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

impl Card {
    /// `fixed` for a shelf, whose height comes from its cards; otherwise as wide as its column.
    pub fn new(menu_for: Option<MenuFor>, fixed: bool) -> Self {
        let card: Self = glib::Object::builder()
            .property("orientation", gtk::Orientation::Vertical)
            .property("spacing", 6)
            .property("valign", gtk::Align::Start)
            .build();
        card.add_css_class("item-card");
        let cover = Cover::new(0);
        // A screen reader has both from what the card's in (`name`), and would say them again.
        let title = gtk::Label::builder()
            .accessible_role(gtk::AccessibleRole::Presentation)
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(pango::WrapMode::WordChar)
            .lines(2)
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(1)
            .hexpand(true)
            .halign(gtk::Align::Fill)
            .valign(gtk::Align::Start)
            .build();
        let subtitle = gtk::Label::builder()
            .accessible_role(gtk::AccessibleRole::Presentation)
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(1)
            .css_classes(["caption", "dimmed"])
            .build();
        let words = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(3).build();
        words.append(&title);
        subtitle.set_hexpand(true);
        let badge = gtk::Image::builder().css_classes(["badge", "accent"]).build();
        let second = gtk::Box::builder().spacing(6).build();
        second.append(&badge);
        second.append(&subtitle);
        words.append(&second);
        let clamp = adw::Clamp::builder().child(&two_lines(&words)).build();
        if fixed {
            // However long the title, no wider than the cover.
            cover.bind_property("size", &clamp, "maximum-size").build();
            cover.bind_property("size", &clamp, "tightening-threshold").build();
            fit_shelf(&card, &cover);
        }
        card.append(&cover);
        card.append(&clamp);
        if let Some(menu_for) = menu_for {
            super::list::add_pointer_menu(&card, menu_for, |card| card.item());
        }
        card.imp().parts.set((cover, title, subtitle, badge)).ok();
        super::list::mark_opened(&card, Self::item);
        card
    }

    pub fn item(&self) -> Option<Item> {
        self.imp().item.borrow().clone()
    }

    /// Its name to a screen reader, for as long as it shows this item.
    pub fn name(&self, cell: &gtk::ListItem) {
        let Some(item) = self.item() else { return };
        for (from, to) in [("title", "accessible-label"), ("subtitle", "accessible-description")] {
            let binding = item.bind_property(from, cell, to).sync_create().build();
            self.imp().bindings.borrow_mut().push(binding);
        }
    }

    pub fn set_item(&self, item: Option<&Item>) {
        let imp = self.imp();
        for binding in imp.bindings.take() {
            binding.unbind();
        }
        if let (Some(old), Some(handler)) = (imp.item.take(), imp.handler.take()) {
            old.disconnect(handler);
            old.hidden();
        }
        let (Some(item), Some((cover, title, subtitle, badge))) = (item, imp.parts.get()) else { return };
        imp.item.replace(Some(item.clone()));
        item.shown();
        let bind = |from, to: &gtk::Widget, prop| item.bind_property(from, to, prop).sync_create().build();
        imp.bindings.replace(vec![
            bind("title", title.upcast_ref(), "label"),
            bind("subtitle", subtitle.upcast_ref(), "label"),
            bind("cover", cover.upcast_ref(), "paintable"),
            bind("icon", cover.upcast_ref(), "icon"),
            bind("round", cover.upcast_ref(), "round"),
            bind("sign", cover.upcast_ref(), "sign"),
            bind("badge", badge.upcast_ref(), "icon-name"),
            bind("badge-label", badge.upcast_ref(), "tooltip-text"),
            item.bind_property("badge", badge, "visible")
                .transform_to(|_, icon: String| Some(!icon.is_empty()))
                .sync_create()
                .build(),
        ]);
        // An artist's name goes under the middle of a round picture.
        let align = if item.round() { (0.5, gtk::Justification::Center) } else { (0.0, gtk::Justification::Left) };
        for label in [title, subtitle] {
            label.set_xalign(align.0);
            label.set_justify(align.1);
        }
        let dim = glib::clone!(
            #[weak(rename_to = card)]
            self,
            move |item: &Item| {
                list::grey(&card, !item.available());
            }
        );
        dim(item);
        imp.handler.replace(Some(item.connect_available_notify(dim)));
    }
}
