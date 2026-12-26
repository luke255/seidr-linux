//! Now Playing's four parts, placed by the window's shape: side by side when it's clearly wider than it's tall, else
//! stacked. Resting (`rest.rs`), it draws in, dims and moves about, all from here.

use std::cell::{Cell, OnceCell};

use adw::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk, prelude::*};

/// Wider than this many times its height, it's side by side.
const WIDE: f32 = 1.25;
const PADDING: f32 = 24.0;
/// The most of the width the cover has beside the controls.
const ART_MOST: f32 = 0.55;
const CONTROLS_MOST: f32 = 480.0;
const STACK_MOST: f32 = 640.0;
const COVER_MOST: f32 = 520.0;
/// Below this tall there's no room to spare.
const SHORT: i32 = 420;

/// How much smaller it gets at rest.
const SHRINK: f32 = 0.14;
const SIDE_SHRINK: f32 = 0.08;
const DIM: f32 = 0.35;

mod imp {
    use super::*;

    pub struct Parts {
        pub header: gtk::Widget,
        /// The covers, or the lyrics.
        pub art: gtk::Widget,
        /// The song's name and how far it's got.
        pub song: gtk::Widget,
        pub controls: gtk::Widget,
    }

    impl Parts {
        pub fn all(&self) -> [&gtk::Widget; 4] {
            [&self.header, &self.art, &self.song, &self.controls]
        }
    }

    #[derive(Default)]
    pub struct Stage {
        pub parts: OnceCell<Parts>,
        pub button: OnceCell<gtk::Widget>,
        /// How far into resting it is, to 1.
        pub depth: Cell<f32>,
        /// The song's on the other side.
        pub swapped: Cell<bool>,
        /// Where a stacked one has moved to, from -1 to 1 each way.
        pub place: Cell<(f32, f32)>,
        pub short: Cell<bool>,
        pub wide: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Stage {
        const NAME: &'static str = "SeidrStage";
        type Type = super::Stage;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("stage");
        }
    }

    impl ObjectImpl for Stage {
        fn dispose(&self) {
            if let Some(parts) = self.parts.get() {
                parts.all().into_iter().for_each(|part| part.unparent());
            }
        }
    }

    impl WidgetImpl for Stage {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::ConstantSize
        }

        fn measure(&self, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            let Some(p) = self.parts.get() else { return (0, 0, -1, -1) };
            let least = |part: &gtk::Widget| part.measure(orientation, -1).0;
            let min = match orientation {
                gtk::Orientation::Horizontal => {
                    least(&p.header).max(least(&p.song).max(least(&p.controls)) + 2 * PADDING as i32)
                }
                _ => least(&p.header) + least(&p.song) + least(&p.controls),
            };
            (min, min, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _: i32) {
            let Some(p) = self.parts.get() else { return };
            let (w, h) = (width as f32, height as f32);
            let across = |part: &gtk::Widget| part.measure(gtk::Orientation::Horizontal, -1).0 as f32;
            let tall = |part: &gtk::Widget, width: f32| part.measure(gtk::Orientation::Vertical, width as i32).1 as f32;
            let depth = self.depth.get();
            let head = tall(&p.header, w);
            let short = height < SHORT;
            let foot = if short { 0.0 } else { 12.0 };
            let wide = w > h * WIDE;
            let body = (h - head - foot).max(0.0);
            // Where each goes: x, y, width, height, and how it's changed by resting.
            let around = |x: f32, y: f32, scale: f32, dx: f32, dy: f32| {
                gsk::Transform::new()
                    .translate(&graphene::Point::new(x + dx, y + dy))
                    .scale(scale, scale)
                    .translate(&graphene::Point::new(-x, -y))
            };
            let put_at = |part: &gtk::Widget, (x, y, w, h): (f32, f32, f32, f32), rest: gsk::Transform| {
                let to = rest.translate(&graphene::Point::new(x.round(), y.round()));
                part.allocate(w.round().max(0.0) as i32, h.round().max(0.0) as i32, -1, Some(to));
            };
            // A sliver of a cover isn't worth it.
            let put_art = |to: (f32, f32, f32, f32), rest: gsk::Transform| {
                p.art.set_child_visible(to.2.min(to.3) >= 48.0);
                if p.art.is_child_visible() {
                    put_at(&p.art, to, rest);
                }
            };
            if wide {
                let least = across(&p.song).max(across(&p.controls));
                let art = body.min(w * ART_MOST).min(w - 3.0 * PADDING - least).max(0.0);
                let beside = (w - 3.0 * PADDING - art).min(CONTROLS_MOST);
                let left = (w - art - PADDING - beside) / 2.0;
                let rtl = self.obj().direction() == gtk::TextDirection::Rtl;
                let (art_x, song_x) = if self.swapped.get() == rtl {
                    (left, left + art + PADDING)
                } else {
                    (left + beside + PADDING, left)
                };
                let (song, controls) = (tall(&p.song, beside), tall(&p.controls, beside));
                let top = head + ((body - song - controls) / 2.0).max(0.0);
                let art_y = head + (body - art) / 2.0;
                let scale = 1.0 - SIDE_SHRINK * depth;
                put_art((art_x, art_y, art, art), around(art_x + art / 2.0, art_y + art / 2.0, scale, 0.0, 0.0));
                // With the controls gone, it's in the middle of the height.
                let middle = top + song / 2.0;
                let down = (h / 2.0 - middle) * depth;
                put_at(&p.song, (song_x, top, beside, song), around(song_x + beside / 2.0, middle, scale, 0.0, down));
                put_at(&p.controls, (song_x, top + song, beside, controls), gsk::Transform::new());
                put_at(&p.header, (0.0, 0.0, w, head), gsk::Transform::new());
            } else {
                let column = STACK_MOST.min(w - 2.0 * PADDING);
                let x = (w - column) / 2.0;
                let (song, controls) = (tall(&p.song, column), tall(&p.controls, column));
                let art = (body - song - controls).max(0.0);
                let art_w = column.min(COVER_MOST);
                let (px, py) = self.place.get();
                let room = |size: f32| size * SHRINK / 2.0 * depth;
                let rest = || around(w / 2.0, h / 2.0, 1.0 - SHRINK * depth, px * room(w), py * room(h));
                put_at(&p.header, (0.0, 0.0, w, head), rest());
                put_art(((w - art_w) / 2.0, head, art_w, art), rest());
                put_at(&p.song, (x, head + art, column, song), rest());
                put_at(&p.controls, (x, head + art + song, column, controls), rest());
            }
            if self.short.replace(short) != short || self.wide.replace(wide) != wide {
                // Not while it's being placed.
                glib::idle_add_local_once(glib::clone!(
                    #[weak(rename_to = stage)]
                    self.obj(),
                    move || stage.dress()
                ));
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.parent_snapshot(snapshot);
            let depth = self.depth.get();
            if depth > 0.0 {
                let all = graphene::Rect::new(0.0, 0.0, self.obj().width() as f32, self.obj().height() as f32);
                snapshot.append_color(&gdk::RGBA::new(0.0, 0.0, 0.0, DIM * depth), &all);
            }
        }
    }
}

glib::wrapper! {
    pub struct Stage(ObjectSubclass<imp::Stage>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Stage {
    pub fn new(
        header: &impl IsA<gtk::Widget>,
        art: &impl IsA<gtk::Widget>,
        song: &impl IsA<gtk::Widget>,
        controls: &impl IsA<gtk::Widget>,
    ) -> Self {
        let stage: Self = glib::Object::new();
        let parts = imp::Parts {
            header: header.clone().upcast(),
            art: art.clone().upcast(),
            song: song.clone().upcast(),
            controls: controls.clone().upcast(),
        };
        parts.all().into_iter().for_each(|part| part.set_parent(&stage));
        stage.imp().parts.set(parts).ok();
        stage
    }

    fn dress(&self) {
        for (class, on) in [("short", self.imp().short.get()), ("beside", self.imp().wide.get())] {
            if on { self.add_css_class(class) } else { self.remove_css_class(class) }
        }
    }

    /// One among the art that goes with the controls.
    pub fn set_button(&self, button: &impl IsA<gtk::Widget>) {
        self.imp().button.set(button.clone().upcast()).ok();
    }

    pub fn is_wide(&self) -> bool {
        self.imp().wide.get()
    }

    pub fn depth(&self) -> f64 {
        self.imp().depth.get().into()
    }

    /// How far into resting: the header and controls go, and the rest draws in.
    pub fn set_depth(&self, depth: f64) {
        self.imp().depth.set(depth as f32);
        if let Some(parts) = self.imp().parts.get() {
            parts.header.set_opacity(1.0 - depth);
            parts.controls.set_opacity(1.0 - depth);
        }
        if let Some(button) = self.imp().button.get() {
            button.set_opacity(1.0 - depth);
        }
        self.queue_allocate();
        self.queue_draw();
    }

    /// While it rests nothing under the pointer answers, so a button's tooltip goes with the button.
    pub fn set_resting(&self, resting: bool) {
        if let Some(parts) = self.imp().parts.get() {
            parts.header.set_can_target(!resting);
            parts.controls.set_can_target(!resting);
        }
        if let Some(button) = self.imp().button.get() {
            button.set_can_target(!resting);
        }
        self.trigger_tooltip_query();
    }

    pub fn place(&self) -> (f32, f32) {
        self.imp().place.get()
    }

    pub fn set_place(&self, place: (f32, f32)) {
        self.imp().place.set(place);
        self.queue_allocate();
    }

    /// The song and the cover on each other's side.
    pub fn swap(&self) {
        self.imp().swapped.set(!self.imp().swapped.get());
        self.queue_allocate();
    }

    /// Both fade out to swap, as they'd cross over each other.
    pub fn set_shown(&self, shown: f64) {
        if let Some(parts) = self.imp().parts.get() {
            parts.art.set_opacity(shown);
            parts.song.set_opacity(shown);
        }
    }
}
