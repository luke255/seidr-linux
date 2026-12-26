//! A square (or round) picture: a cover, an artist, a playlist. An icon stands in until there's one, or if there's none.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib, graphene, subclass::prelude::*};

use crate::wrapped::{Moving, cover::YearCover};

/// How long a picture takes to come in, in ms.
const FADE: u32 = 200;

mod imp {
    use super::*;

    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::Cover)]
    pub struct Cover {
        #[property(get, set = Self::set_paintable, nullable, explicit_notify)]
        pub paintable: RefCell<Option<gdk::Paintable>>,
        /// Pixels across, or 0 to fill the width it's given.
        #[property(get, set = Self::set_size)]
        pub size: Cell<i32>,
        #[property(get, set = Self::set_round)]
        pub round: Cell<bool>,
        /// The icon isn't standing in: it's a built-in playlist's sign, on its own colours.
        #[property(get, set = Self::set_sign)]
        pub sign: Cell<bool>,
        /// The icon that stands in.
        #[property(get, set = Self::set_icon)]
        pub icon: RefCell<String>,
        pub image: OnceCell<gtk::Image>,
        /// Fading in, and how far that's got.
        pub fade: RefCell<Option<adw::TimedAnimation>>,
        pub seen: Cell<f64>,
        /// Keeps a picture that moves moving: a Wrapped!'s.
        pub moving: OnceCell<Rc<Moving>>,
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
            image.set_pixel_size(if self.sign.get() { width * 2 / 5 } else { (width / 3).clamp(16, 96) });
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
            let fading = self.seen.get() < 1.0;
            if fading {
                snapshot.push_opacity(self.seen.get());
            }
            paintable.snapshot(snapshot, w, h);
            if fading {
                snapshot.pop();
            }
        }
    }

    fn moving(cover: &super::Cover) -> Rc<Moving> {
        let weak = cover.downgrade();
        Moving::new(cover, move |seconds| {
            let Some(cover) = weak.upgrade() else { return };
            if let Some(year) = cover.paintable().and_downcast::<YearCover>() {
                year.advance(seconds);
                cover.queue_draw();
            }
        })
    }

    impl Cover {
        fn set_paintable(&self, paintable: Option<gdk::Paintable>) {
            if *self.paintable.borrow() == paintable {
                return;
            }
            let obj = self.obj();
            let came = paintable.is_some();
            let moves = paintable.as_ref().is_some_and(|p| p.is::<YearCover>());
            if moves || self.moving.get().is_some() {
                self.moving.get_or_init(|| moving(&obj)).set_on(moves);
            }
            // One that took a while fades in. One that was here already, or takes another's place, is just there.
            let late = self.paintable.replace(paintable).is_none() && came && obj.is_mapped();
            if let Some(fade) = self.fade.take() {
                fade.pause();
            }
            self.seen.set(1.0);
            if late {
                let target = adw::CallbackAnimationTarget::new(glib::clone!(
                    #[weak]
                    obj,
                    move |seen| {
                        obj.imp().seen.set(seen);
                        obj.queue_draw();
                    }
                ));
                let fade = adw::TimedAnimation::new(&*obj, 0.0, 1.0, FADE, target);
                fade.play();
                self.fade.replace(Some(fade));
            }
            obj.queue_allocate();
            obj.queue_draw();
            obj.notify_paintable();
        }

        fn set_size(&self, size: i32) {
            if self.size.replace(size) != size {
                self.obj().queue_resize();
            }
        }

        fn set_round(&self, round: bool) {
            self.round.set(round);
            if round {
                self.obj().add_css_class("round");
            } else {
                self.obj().remove_css_class("round");
            }
        }

        fn set_sign(&self, sign: bool) {
            self.sign.set(sign);
            if sign {
                self.obj().add_css_class("sign")
            } else {
                self.obj().remove_css_class("sign")
            }
            self.obj().queue_allocate();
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

    /// A Wrapped!'s straight on the page, with no edge: what runs off it fades out this far beyond the square, in 600ths.
    pub fn set_spill(&self, spill: Option<f32>) {
        if let Some(year) = self.paintable().and_downcast::<YearCover>() {
            year.set_spill(spill);
            self.set_overflow(if spill.is_some() { gtk::Overflow::Visible } else { gtk::Overflow::Hidden });
            if spill.is_some() {
                self.add_css_class("bare")
            } else {
                self.remove_css_class("bare")
            }
            self.queue_draw();
        }
    }
}

impl Default for Cover {
    /// Fills the width it's given.
    fn default() -> Self {
        Self::new(0)
    }
}
