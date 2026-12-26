//! The top of an album's, playlist's or artist's page: its picture, what it is, and its buttons. Side by side when there's
//! room, one above the other when there isn't. Goes in a list as its `header`, so it scrolls away.

use std::cell::Cell;

use adw::prelude::*;
use gtk::{glib, pango, subclass::prelude::*};

use seidr_i18n::tr;

use super::cover::Cover;

/// Narrower than this (its own pane, not the window; in `sp`), the picture goes on top.
const NARROW: f64 = 460.0;
const GAP: i32 = 24;
/// The picture's size, in pixels.
const SMALLEST: i32 = 120;
const BIGGEST: i32 = 220;

mod imp {
    use super::*;

    /// Two children, beside or above each other by how wide it is. (`AdwBreakpointBin` can't say how tall it wants to be,
    /// which a list needs.)
    #[derive(Default)]
    pub struct Beside {
        pub cover: Cover,
        /// Around the cover. Only a button once there's something for it to do.
        pub place: gtk::Button,
        pub words: gtk::Box,
        pub narrow: Cell<Option<bool>>,
        /// A Wrapped!'s cover, which holds the title: bigger, and straight on the page.
        pub bare: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Beside {
        const NAME: &'static str = "SeidrHero";
        type Type = super::Beside;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("hero");
        }
    }

    impl ObjectImpl for Beside {
        fn constructed(&self) {
            self.parent_constructed();
            self.place.set_child(Some(&self.cover));
            self.place.set_parent(&*self.obj());
            self.words.set_parent(&*self.obj());
        }

        fn dispose(&self) {
            self.place.unparent();
            self.words.unparent();
        }
    }

    impl WidgetImpl for Beside {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            if orientation == gtk::Orientation::Horizontal {
                let (min, nat, ..) = self.words.measure(orientation, -1);
                return (min.max(SMALLEST), nat + BIGGEST + GAP, -1, -1);
            }
            let cover = self.cover_at(if for_size < 0 { i32::MAX } else { for_size });
            let words = |width: i32| self.words.measure(orientation, width).1;
            let height = if for_size < 0 || self.is_narrow(for_size) {
                cover + GAP + words(for_size)
            } else {
                cover.max(words(for_size - cover - GAP))
            };
            (height, height, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let cover = self.cover_at(width);
            let narrow = self.is_narrow(width);
            let at = |widget: &gtk::Widget, x: i32, y: i32, w: i32, h: i32| {
                widget.size_allocate(&gtk::Allocation::new(x, y, w, h), -1);
            };
            if narrow {
                at(self.place.upcast_ref(), (width - cover) / 2, 0, cover, cover);
                at(self.words.upcast_ref(), 0, cover + GAP, width, height - cover - GAP);
            } else {
                let rtl = self.obj().direction() == gtk::TextDirection::Rtl;
                let (x, words) = if rtl { (width - cover, 0) } else { (0, cover + GAP) };
                at(self.place.upcast_ref(), x, (height - cover) / 2, cover, cover);
                at(self.words.upcast_ref(), words, 0, width - cover - GAP, height);
            }
            if self.narrow.replace(Some(narrow)) != Some(narrow) {
                if self.bare.get() {
                    self.spill();
                }
                // Not while it's being laid out.
                let words = self.words.clone();
                glib::idle_add_local_once(move || centre(&words, narrow));
            }
        }
    }

    impl Beside {
        /// How big the picture is when there's `width` for it all: small enough that songs start on the first screen.
        fn cover_at(&self, width: i32) -> i32 {
            let more = if self.bare.get() { (1.2, 50) } else { (1.0, 0) };
            let (part, most) = if self.is_narrow(width) { (0.6, BIGGEST) } else { (0.32, 200) };
            let (part, most) = (part * more.0, most + more.1);
            ((f64::from(width) * part) as i32).clamp(SMALLEST, most)
        }

        /// Further out where there's nothing beside it.
        pub fn spill(&self) {
            let narrow = self.narrow.get().unwrap_or_default();
            self.cover.set_spill(Some(if narrow { 190.0 } else { 40.0 }));
        }

        fn is_narrow(&self, width: i32) -> bool {
            f64::from(width) < adw::LengthUnit::Sp.to_px(NARROW, Some(&self.obj().settings()))
        }
    }

    fn centre(words: &gtk::Box, narrow: bool) {
        let mut child = words.first_child();
        while let Some(widget) = child {
            if let Some(label) = widget.downcast_ref::<gtk::Label>() {
                if label.has_css_class("kind") {
                    label.set_visible(!narrow && !label.label().is_empty());
                }
                label.set_xalign(if narrow { 0.5 } else { 0.0 });
                label.set_justify(if narrow { gtk::Justification::Center } else { gtk::Justification::Left });
            } else if let Some(line) = widget.downcast_ref::<gtk::Box>() {
                line.set_halign(if narrow { gtk::Align::Center } else { gtk::Align::Start });
                if let Some(label) = line.first_child().and_downcast::<gtk::Label>() {
                    label.set_justify(if narrow { gtk::Justification::Center } else { gtk::Justification::Left });
                }
            } else if widget.is::<gtk::Button>() {
                widget.set_halign(if narrow { gtk::Align::Center } else { gtk::Align::Start });
                // Its words in line with the others', not its edge.
                if narrow { widget.remove_css_class("beside") } else { widget.add_css_class("beside") }
            } else if let Some(buttons) = widget.downcast_ref::<adw::WrapBox>() {
                buttons.set_align(if narrow { 0.5 } else { 0.0 });
            }
            child = widget.next_sibling();
        }
    }
}

glib::wrapper! {
    pub struct Beside(ObjectSubclass<imp::Beside>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

pub struct Hero {
    pub widget: Beside,
    pub cover: Cover,
    /// What it is, over its name while there's room: "Artist".
    pub kind: gtk::Label,
    pub title: gtk::Label,
    /// Whose album it is, which opens them.
    pub by: gtk::Button,
    /// Whose it is, how many songs, how long.
    pub about: gtk::Label,
    /// All its songs are here. Hidden until told.
    pub here: gtk::Image,
    /// Add buttons here. The first is what the page is for (Play, Shuffle): `suggested-action`, and the page's `set_main`.
    pub buttons: adw::WrapBox,
}

impl Hero {
    pub fn new() -> Self {
        let widget: Beside = glib::Object::new();
        let cover = widget.imp().cover.clone();
        let place = &widget.imp().place;
        place.set_css_classes(&["flat", "hero-cover"]);
        cover.set_icon("audio-x-generic-symbolic");
        cover.add_css_class("big");
        let text = |class: &str| {
            gtk::Label::builder()
                .wrap(true)
                .wrap_mode(pango::WrapMode::WordChar)
                .xalign(0.0)
                .css_classes([class])
                .build()
        };
        let kind = text("dimmed");
        kind.add_css_class("kind");
        kind.set_visible(false);
        let title = text("title-1");
        title.set_lines(3);
        title.set_ellipsize(pango::EllipsizeMode::End);
        title.set_accessible_role(gtk::AccessibleRole::Heading);
        let about = text("dimmed");
        let here = gtk::Image::builder()
            .icon_name("seidr-downloaded-symbolic")
            .tooltip_text(tr!(common_downloaded))
            .css_classes(["accent"])
            .visible(false)
            .build();
        let line = gtk::Box::builder().spacing(6).halign(gtk::Align::Start).build();
        line.append(&about);
        line.append(&here);
        let by = gtk::Button::builder().css_classes(["flat", "by"]).halign(gtk::Align::Start).visible(false).build();
        let buttons = adw::WrapBox::builder().child_spacing(12).line_spacing(12).margin_top(12).build();
        let words = &widget.imp().words;
        words.set_orientation(gtk::Orientation::Vertical);
        words.set_spacing(6);
        words.set_valign(gtk::Align::Center);
        words.append(&kind);
        words.append(&title);
        words.append(&by);
        words.append(&line);
        words.append(&buttons);
        let this = Self { widget, cover, kind, title, by, about, here, buttons };
        this.cover_does(None);
        this
    }

    /// The cover says what it is, moving straight on the page: a Wrapped!'s, once that's in it. `name` is for whoever can't
    /// see it.
    pub fn set_bare(&self, name: &str) {
        let widget = self.widget.imp();
        widget.bare.set(true);
        widget.spill();
        widget.place.update_property(&[gtk::accessible::Property::Label(name)]);
        self.title.set_visible(false);
        self.widget.queue_resize();
    }

    /// What pressing the picture does, for a tooltip. With None it's only a picture.
    pub fn cover_does(&self, does: Option<&str>) {
        let place = &self.widget.imp().place;
        place.set_can_target(does.is_some());
        place.set_focusable(does.is_some());
        place.set_tooltip_text(does);
        place.update_state(&[gtk::accessible::State::Hidden(does.is_none())]);
    }

    pub fn on_cover(&self, f: impl Fn() + 'static) {
        self.widget.imp().place.connect_clicked(move |_| f());
    }
}
