//! The top of an album's, playlist's or artist's page: its picture, what it is, and its buttons. Side by side when there's
//! room, one above the other when there isn't. Goes in a list as its `header`, so it scrolls away.

use std::cell::Cell;

use adw::prelude::*;
use gtk::{glib, pango, subclass::prelude::*};

use super::cover::Cover;

/// Narrower than this (its own pane, not the window; in `sp`), the picture goes on top.
const NARROW: f64 = 460.0;
const GAP: i32 = 24;

mod imp {
    use super::*;

    /// Two children, beside or above each other by how wide it is. (`AdwBreakpointBin` can't say how tall it wants to be,
    /// which a list needs.)
    #[derive(Default)]
    pub struct Beside {
        pub cover: Cover,
        pub words: gtk::Box,
        pub narrow: Cell<Option<bool>>,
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
            self.cover.set_parent(&*self.obj());
            self.words.set_parent(&*self.obj());
        }

        fn dispose(&self) {
            self.cover.unparent();
            self.words.unparent();
        }
    }

    impl WidgetImpl for Beside {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let cover = self.cover.size();
            if orientation == gtk::Orientation::Horizontal {
                let (min, nat, ..) = self.words.measure(orientation, -1);
                return (min.max(cover), nat + cover + GAP, -1, -1);
            }
            let words = |width: i32| self.words.measure(orientation, width).1;
            let height = if for_size < 0 || self.is_narrow(for_size) {
                cover + GAP + words(for_size)
            } else {
                cover.max(words(for_size - cover - GAP))
            };
            (height, height, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let cover = self.cover.size();
            let narrow = self.is_narrow(width);
            let at = |widget: &gtk::Widget, x: i32, y: i32, w: i32, h: i32| {
                widget.size_allocate(&gtk::Allocation::new(x, y, w, h), -1);
            };
            if narrow {
                at(self.cover.upcast_ref(), (width - cover) / 2, 0, cover, cover);
                at(self.words.upcast_ref(), 0, cover + GAP, width, height - cover - GAP);
            } else {
                let rtl = self.obj().direction() == gtk::TextDirection::Rtl;
                let (x, words) = if rtl { (width - cover, 0) } else { (0, cover + GAP) };
                at(self.cover.upcast_ref(), x, (height - cover) / 2, cover, cover);
                at(self.words.upcast_ref(), words, 0, width - cover - GAP, height);
            }
            if self.narrow.replace(Some(narrow)) != Some(narrow) {
                // Not while it's being laid out.
                let words = self.words.clone();
                glib::idle_add_local_once(move || centre(&words, narrow));
            }
        }
    }

    impl Beside {
        fn is_narrow(&self, width: i32) -> bool {
            f64::from(width) < adw::LengthUnit::Sp.to_px(NARROW, Some(&self.obj().settings()))
        }
    }

    fn centre(words: &gtk::Box, narrow: bool) {
        let mut child = words.first_child();
        while let Some(widget) = child {
            if let Some(label) = widget.downcast_ref::<gtk::Label>() {
                label.set_xalign(if narrow { 0.5 } else { 0.0 });
                label.set_justify(if narrow { gtk::Justification::Center } else { gtk::Justification::Left });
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
    pub title: gtk::Label,
    /// Whose it is, how many songs, how long.
    pub about: gtk::Label,
    /// Add buttons here. The first is what the page is for (Play, Shuffle): `suggested-action`, and the page's `set_main`.
    pub buttons: adw::WrapBox,
}

impl Hero {
    pub fn new() -> Self {
        let widget: Beside = glib::Object::new();
        let cover = widget.imp().cover.clone();
        cover.set_size(192);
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
        let title = text("title-1");
        title.set_lines(3);
        title.set_ellipsize(pango::EllipsizeMode::End);
        title.set_accessible_role(gtk::AccessibleRole::Heading);
        let about = text("dimmed");
        let buttons = adw::WrapBox::builder().child_spacing(12).line_spacing(12).margin_top(12).build();
        let words = &widget.imp().words;
        words.set_orientation(gtk::Orientation::Vertical);
        words.set_spacing(6);
        words.set_valign(gtk::Align::Center);
        words.append(&title);
        words.append(&about);
        words.append(&buttons);
        Self { widget, cover, title, about, buttons }
    }
}
