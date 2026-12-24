//! A square (or round) picture: a cover, an artist, a playlist. An icon stands in until there's one, or if there's none.

use std::cell::{Cell, OnceCell, RefCell};

use gtk::{gdk, glib, graphene, prelude::*, subclass::prelude::*};

mod imp {
    use super::*;

    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::Cover)]
    pub struct Cover {
        #[property(get, set = Self::set_paintable, nullable, explicit_notify)]
        pub paintable: RefCell<Option<gdk::Paintable>>,
        /// Pixels across, or 0 to fill the width it's given.
        #[property(get, set)]
        pub size: Cell<i32>,
        #[property(get, set = Self::set_round)]
        pub round: Cell<bool>,
        /// The icon that stands in.
        #[property(get, set = Self::set_icon)]
        pub icon: RefCell<String>,
        pub image: OnceCell<gtk::Image>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Cover {
        const NAME: &'static str = "SeidrCover";
        type Type = super::Cover;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("cover");
            // What it's of is always written beside it.
            class.set_accessible_role(gtk::AccessibleRole::Presentation);
        }
    }

    #[glib::derived_properties]
    impl ObjectImpl for Cover {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_overflow(gtk::Overflow::Hidden);
            let image = gtk::Image::builder().accessible_role(gtk::AccessibleRole::Presentation).build();
            image.set_parent(&*obj);
            self.image.set(image).ok();
        }

        fn dispose(&self) {
            if let Some(image) = self.image.get() {
                image.unparent();
            }
        }
    }

    impl WidgetImpl for Cover {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            if self.size.get() > 0 { gtk::SizeRequestMode::ConstantSize } else { gtk::SizeRequestMode::HeightForWidth }
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            match (self.size.get(), orientation) {
                // Only natural: GTK takes it that wider never needs taller.
                (0, gtk::Orientation::Vertical) => (0, for_size.max(0), -1, -1),
                (size, _) => (size, size, -1, -1),
            }
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let Some(image) = self.image.get() else { return };
            image.set_child_visible(self.paintable.borrow().is_none());
            image.set_pixel_size((width / 3).clamp(16, 96));
            let (_, natural) = image.preferred_size();
            let at =
                graphene::Point::new((width - natural.width()) as f32 / 2.0, (height - natural.height()) as f32 / 2.0);
            let transform = gtk::gsk::Transform::new().translate(&at);
            image.allocate(natural.width(), natural.height(), -1, Some(transform));
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let (width, height) = (f64::from(self.obj().width()), f64::from(self.obj().height()));
            let Some(paintable) = &*self.paintable.borrow() else {
                self.parent_snapshot(snapshot);
                return;
            };
            // Fills the square, losing the ends of a picture that isn't one.
            let ratio = match paintable.intrinsic_aspect_ratio() {
                r if r > 0.0 => r,
                _ => 1.0,
            };
            let (w, h) = if ratio > width / height { (height * ratio, height) } else { (width, width / ratio) };
            snapshot.translate(&graphene::Point::new(((width - w) / 2.0) as f32, ((height - h) / 2.0) as f32));
            paintable.snapshot(snapshot, w, h);
        }
    }

    impl Cover {
        fn set_paintable(&self, paintable: Option<gdk::Paintable>) {
            if *self.paintable.borrow() == paintable {
                return;
            }
            self.paintable.replace(paintable);
            let obj = self.obj();
            obj.queue_allocate();
            obj.queue_draw();
            obj.notify_paintable();
        }

        fn set_round(&self, round: bool) {
            self.round.set(round);
            if round {
                self.obj().add_css_class("round");
            } else {
                self.obj().remove_css_class("round");
            }
        }

        fn set_icon(&self, icon: String) {
            if let Some(image) = self.image.get() {
                image.set_icon_name(Some(&icon));
            }
            self.icon.replace(icon);
        }
    }
}

glib::wrapper! {
    pub struct Cover(ObjectSubclass<imp::Cover>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Cover {
    /// `size` pixels across, or 0 to fill the width it's given.
    pub fn new(size: i32) -> Self {
        let cover: Self =
            glib::Object::builder().property("size", size).property("icon", "audio-x-generic-symbolic").build();
        if size > 0 {
            // Square beside large text too, which makes a row taller.
            cover.set_valign(gtk::Align::Center);
            cover.set_halign(gtk::Align::Center);
        }
        cover
    }
}

impl Default for Cover {
    /// Fills the width it's given.
    fn default() -> Self {
        Self::new(0)
    }
}
