//! A picture being placed in a square: dragged, zoomed with the wheel, two fingers or the keys, and settling where it's near
//! enough to filling, fitting or the middle. The rules are core's.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use adw::{prelude::*, subclass::prelude::*};
use gtk::{gdk, glib, graphene, gsk};
use seidr_core::picture_frame::PictureFrame;

use crate::theme::Argb;

/// The square's side, in what frames count in: the pixels of what's sent.
pub const SIDE: f64 = 1200.0;
/// One press of an arrow, and of + or a step of the wheel.
const STEP: f64 = SIDE / 50.0;
const ZOOM: f64 = 1.1;
/// The wheel has stopped.
const STOPPED: Duration = Duration::from_millis(250);
const MIDDLE: (f64, f64) = (0.0, 0.0);

type Told = Box<dyn Fn(&PictureFrame)>;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Framer {
        pub texture: RefCell<Option<gdk::Texture>>,
        pub behind: Cell<Option<[Argb; 3]>>,
        pub round: Cell<bool>,
        pub frame: Cell<Option<PictureFrame>>,
        /// When the finger, or both, went down, and where.
        pub from: Cell<Option<(PictureFrame, (f64, f64))>>,
        pub pointer: Cell<(f64, f64)>,
        pub gliding: RefCell<Option<adw::SpringAnimation>>,
        pub stopping: RefCell<Option<glib::SourceId>>,
        pub told: RefCell<Vec<Told>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Framer {
        const NAME: &'static str = "SeidrFramer";
        type Type = super::Framer;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("framer");
            class.set_accessible_role(gtk::AccessibleRole::Img);
        }
    }

    impl ObjectImpl for Framer {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().listen();
        }

        fn dispose(&self) {
            if let Some(stopping) = self.stopping.take() {
                stopping.remove();
            }
        }
    }

    impl WidgetImpl for Framer {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            match orientation {
                gtk::Orientation::Vertical if for_size > 0 => (for_size.min(160), for_size, -1, -1),
                _ => (160, 360, -1, -1),
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let (Some(frame), Some(texture)) = (self.frame.get(), &*self.texture.borrow()) else { return };
            let (at, side) = self.obj().square();
            let square = graphene::Rect::new(at.0 as f32, at.1 as f32, side as f32, side as f32);
            snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(square, 12.0));
            let stops: Vec<_> =
                self.behind.get().iter().flatten().zip([0.0, 0.5, 1.0]).map(|(c, at)| stop(at, *c)).collect();
            snapshot.append_linear_gradient(&square, &square.top_left(), &square.bottom_left(), &stops);
            let k = side / SIDE;
            let (w, h) = (f64::from(frame.width) * frame.scale * k, f64::from(frame.height) * frame.scale * k);
            let (x, y) = (at.0 + side / 2.0 + frame.x * k - w / 2.0, at.1 + side / 2.0 + frame.y * k - h / 2.0);
            let place = graphene::Rect::new(x as f32, y as f32, w as f32, h as f32);
            snapshot.append_scaled_texture(texture, gsk::ScalingFilter::Trilinear, &place);
            if self.round.get() {
                let path = gsk::PathBuilder::new();
                path.add_rect(&square);
                path.add_circle(&square.center(), (side / 2.0) as f32);
                snapshot.append_fill(&path.to_path(), gsk::FillRule::EvenOdd, &gdk::RGBA::new(0.0, 0.0, 0.0, 0.6));
            }
            snapshot.pop();
        }
    }

    fn stop(at: f32, c: Argb) -> gsk::ColorStop {
        let [_, r, g, b] = c.channels().map(|c| f32::from(c) / 255.0);
        gsk::ColorStop::new(at, gdk::RGBA::new(r, g, b, 1.0))
    }
}

glib::wrapper! {
    pub struct Framer(ObjectSubclass<imp::Framer>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Framer {
    /// `behind` shows where the picture doesn't reach, from the top to the bottom. `round`: it'll be shown in a circle, so
    /// what's outside that is dimmed.
    pub fn new(texture: &gdk::Texture, behind: [Argb; 3], round: bool) -> Self {
        let framer: Self = glib::Object::builder().property("focusable", true).build();
        let imp = framer.imp();
        imp.frame.set(Some(PictureFrame::new(texture.width() as u32, texture.height() as u32, SIDE)));
        imp.texture.replace(Some(texture.clone()));
        imp.behind.set(Some(behind));
        imp.round.set(round);
        framer
    }

    pub fn frame(&self) -> PictureFrame {
        // What it settles at, if it's on its way.
        self.imp().frame.get().unwrap_or_else(|| PictureFrame::new(1, 1, SIDE))
    }

    /// Now, and whenever it moves.
    pub fn connect_moved(&self, f: impl Fn(&PictureFrame) + 'static) {
        f(&self.frame());
        self.imp().told.borrow_mut().push(Box::new(f));
    }

    /// Where the square is, and how big.
    fn square(&self) -> ((f64, f64), f64) {
        let (w, h) = (f64::from(self.width()), f64::from(self.height()));
        let side = w.min(h).max(1.0);
        (((w - side) / 2.0, (h - side) / 2.0), side)
    }

    /// From the widget's corner to the square's middle, in the frame's own units.
    fn point(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let ((left, top), side) = self.square();
        let k = SIDE / side;
        ((x - left - side / 2.0) * k, (y - top - side / 2.0) * k)
    }

    fn put(&self, frame: PictureFrame) {
        let imp = self.imp();
        if imp.frame.replace(Some(frame)) != Some(frame) {
            imp.told.borrow().iter().for_each(|f| f(&frame));
            self.queue_draw();
        }
    }

    fn halt(&self) {
        if let Some(gliding) = self.imp().gliding.take() {
            gliding.pause();
        }
        if let Some(stopping) = self.imp().stopping.take() {
            stopping.remove();
        }
    }

    pub fn glide(&self, to: PictureFrame) {
        self.halt();
        let from = self.frame();
        if from == to {
            return;
        }
        let target = adw::CallbackAnimationTarget::new(glib::clone!(
            #[weak(rename_to = framer)]
            self,
            move |t| framer.put(from.towards(to, t))
        ));
        let spring = adw::SpringAnimation::new(self, 0.0, 1.0, adw::SpringParams::new(0.9, 1.0, 500.0), target);
        // Exactly there: that's what Fill and Fit go by.
        spring.connect_done(glib::clone!(
            #[weak(rename_to = framer)]
            self,
            move |_| framer.put(to)
        ));
        spring.play();
        self.imp().gliding.replace(Some(spring));
    }

    fn let_go(&self) {
        self.imp().from.set(None);
        self.glide(self.frame().snapped());
    }

    fn begin(&self, at: (f64, f64)) {
        self.halt();
        self.imp().from.set(Some((self.frame(), at)));
    }

    fn listen(&self) {
        let on = |f: fn(&Self, (f64, f64))| {
            glib::clone!(
                #[weak(rename_to = framer)]
                self,
                move |x: f64, y: f64| f(&framer, (x, y))
            )
        };
        let drag = gtk::GestureDrag::new();
        let (began, moved) = (
            on(|framer, _| {
                framer.grab_focus();
                framer.begin(MIDDLE);
            }),
            on(|framer, (dx, dy)| {
                let k = SIDE / framer.square().1;
                if let Some((from, _)) = framer.imp().from.get() {
                    framer.put(from.moved((dx * k, dy * k), 1.0, MIDDLE));
                }
            }),
        );
        drag.connect_drag_begin(move |_, x, y| began(x, y));
        drag.connect_drag_update(move |_, x, y| moved(x, y));
        let end = on(|framer, _| framer.let_go());
        drag.connect_drag_end(move |_, x, y| end(x, y));
        self.add_controller(drag);

        let pinch = gtk::GestureZoom::new();
        let began = on(|framer, at| framer.begin(framer.point(at)));
        pinch.connect_begin(move |pinch, _| {
            if let Some((x, y)) = pinch.bounding_box_center() {
                began(x, y);
            }
        });
        pinch.connect_scale_changed(glib::clone!(
            #[weak(rename_to = framer)]
            self,
            move |pinch, scale| {
                let (Some((from, start)), Some(at)) = (framer.imp().from.get(), pinch.bounding_box_center()) else {
                    return;
                };
                let now = framer.point(at);
                framer.put(from.moved((now.0 - start.0, now.1 - start.1), scale, start));
            }
        ));
        let end = on(|framer, _| framer.let_go());
        pinch.connect_end(move |_, _| end(0.0, 0.0));
        self.add_controller(pinch);

        let motion = gtk::EventControllerMotion::new();
        let moved = on(|framer, at| framer.imp().pointer.set(at));
        motion.connect_motion(move |_, x, y| moved(x, y));
        self.add_controller(motion);
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        wheel.connect_scroll(glib::clone!(
            #[weak(rename_to = framer)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |wheel, _, dy| {
                framer.halt();
                let steps = if wheel.unit() == gdk::ScrollUnit::Surface { dy / 30.0 } else { dy };
                let at = framer.point(framer.imp().pointer.get());
                framer.put(framer.frame().moved(MIDDLE, ZOOM.powf(-steps), at));
                let settle = glib::timeout_add_local_once(
                    STOPPED,
                    glib::clone!(
                        #[weak]
                        framer,
                        move || {
                            framer.imp().stopping.take();
                            framer.let_go();
                        }
                    ),
                );
                framer.imp().stopping.replace(Some(settle));
                glib::Propagation::Stop
            }
        ));
        self.add_controller(wheel);

        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = framer)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, held| {
                if held.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) {
                    return glib::Propagation::Proceed;
                }
                let (by, zoom) = match key {
                    gdk::Key::Left | gdk::Key::KP_Left => ((-STEP, 0.0), 1.0),
                    gdk::Key::Right | gdk::Key::KP_Right => ((STEP, 0.0), 1.0),
                    gdk::Key::Up | gdk::Key::KP_Up => ((0.0, -STEP), 1.0),
                    gdk::Key::Down | gdk::Key::KP_Down => ((0.0, STEP), 1.0),
                    gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => (MIDDLE, ZOOM),
                    gdk::Key::minus | gdk::Key::KP_Subtract => (MIDDLE, 1.0 / ZOOM),
                    _ => return glib::Propagation::Proceed,
                };
                framer.halt();
                framer.put(framer.frame().moved(by, zoom, MIDDLE));
                glib::Propagation::Stop
            }
        ));
        self.add_controller(keys);
    }
}
