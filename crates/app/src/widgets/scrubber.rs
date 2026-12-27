//! The bar for how far a song's got: a wavy line up to now and a flat one after. The wave rolls while music plays and
//! settles flat when it stops. It's all drawn, so it glides with the song rather than stepping. Give it colour with `color`.

use std::{
    cell::{Cell, OnceCell, RefCell},
    f32::consts::TAU,
};

use adw::prelude::*;
use gtk::{gdk, glib, graphene, gsk, subclass::prelude::*};
use seidr_core::format::duration;
use seidr_i18n::tr;

const HEIGHT: i32 = 44;
const STROKE: f32 = 4.0;
const INSET: f32 = 2.0;
const GAP: f32 = 4.0;
const THUMB: (f32, f32) = (4.0, 20.0);
const WAVE: (f32, f32) = (32.0, 3.0);
/// Pixels a second.
const SPEED: f64 = 12.0;
const SETTLE_MS: u32 = 600;
/// What an arrow key moves by, in seconds.
const STEP: f64 = 10.0;

type Moved = Box<dyn Fn(f64, f64)>;
type Sought = Box<dyn Fn(f64)>;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Scrubber {
        /// Seconds.
        pub at: Cell<f64>,
        pub length: Cell<f64>,
        /// Where it's being dragged to.
        pub dragged: Cell<Option<f64>>,
        /// The finger's gone another way.
        pub left: Cell<bool>,
        pub playing: Cell<bool>,
        /// How high the wave is, to 1.
        pub height: Cell<f64>,
        /// How far it's rolled.
        pub phase: Cell<f64>,
        pub settling: OnceCell<adw::TimedAnimation>,
        /// Told where it shows, as it's dragged too.
        pub moved: RefCell<Option<Moved>>,
        pub sought: RefCell<Option<Sought>>,
        pub said: Cell<(i64, i64)>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Scrubber {
        const NAME: &'static str = "SeidrScrubber";
        type Type = super::Scrubber;
        type ParentType = gtk::Widget;
        type Interfaces = (gtk::AccessibleRange,);

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("scrubber");
            class.set_accessible_role(gtk::AccessibleRole::Slider);
        }
    }

    impl ObjectImpl for Scrubber {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_focusable(true);
            obj.set_hexpand(true);
            obj.update_property(&[
                gtk::accessible::Property::Label(tr!(nav_now_playing)),
                gtk::accessible::Property::ValueMin(0.0),
                gtk::accessible::Property::ValueMax(100.0),
            ]);
            let target = adw::CallbackAnimationTarget::new(glib::clone!(
                #[weak]
                obj,
                move |height| {
                    obj.imp().height.set(height);
                    obj.queue_draw();
                }
            ));
            let settling = adw::TimedAnimation::new(&*obj, 0.0, 1.0, SETTLE_MS, target);
            self.settling.set(settling).ok();
            obj.listen();
        }
    }

    impl WidgetImpl for Scrubber {
        fn measure(&self, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            match orientation {
                gtk::Orientation::Horizontal => (80, 240, -1, -1),
                _ => (HEIGHT, HEIGHT, -1, -1),
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let (width, middle) = (obj.width() as f32, obj.height() as f32 / 2.0);
            if obj.direction() == gtk::TextDirection::Rtl {
                snapshot.translate(&graphene::Point::new(width, 0.0));
                snapshot.scale(-1.0, 1.0);
            }
            let colour = obj.color();
            let rest = colour.with_alpha(colour.alpha() * 0.25);
            let (left, right) = (INSET, width - INSET);
            let x = left + (right - left) * obj.part() as f32;
            // Where the lines stop either side of the thumb, with their round ends.
            let reach = THUMB.0 / 2.0 + GAP + STROKE / 2.0;
            let stroke = gsk::Stroke::new(STROKE);
            stroke.set_line_cap(gsk::LineCap::Round);
            stroke.set_line_join(gsk::LineJoin::Round);
            let line = |points: &mut dyn Iterator<Item = (f32, f32)>, colour: &gdk::RGBA| {
                let path = gsk::PathBuilder::new();
                if let Some((x, y)) = points.next() {
                    path.move_to(x, y);
                }
                points.for_each(|(x, y)| path.line_to(x, y));
                snapshot.append_stroke(&path.to_path(), &stroke, colour);
            };
            if x + reach < right {
                line(&mut [(x + reach, middle), (right, middle)].into_iter(), &rest);
            }
            let to = x - reach;
            if to > left {
                let (long, high) = (WAVE.0, WAVE.1 * self.height.get() as f32);
                let shift = self.phase.get() as f32;
                let wave = |at: f32| {
                    // It grows from flat at each end.
                    let t = ((at - left).min(to - at) / (long / 2.0)).clamp(0.0, 1.0);
                    let ease = t * t * (3.0 - 2.0 * t);
                    (at, middle + high * ease * (TAU * (at - shift) / long).sin())
                };
                if high < 0.1 {
                    line(&mut [(left, middle), (to, middle)].into_iter(), &colour);
                } else {
                    let steps = ((to - left) / 2.0).ceil() as usize;
                    line(&mut (0..=steps).map(|i| wave((left + i as f32 * 2.0).min(to))), &colour);
                }
            }
            let (w, h) = THUMB;
            let thumb = graphene::Rect::new(x - w / 2.0, middle - h / 2.0, w, h);
            snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(thumb, w / 2.0));
            snapshot.append_color(&colour, &thumb);
            snapshot.pop();
        }
    }

    impl AccessibleImpl for Scrubber {}

    impl AccessibleRangeImpl for Scrubber {
        fn set_current_value(&self, value: f64) -> bool {
            self.obj().seek(value / 100.0 * self.length.get());
            true
        }
    }
}

glib::wrapper! {
    pub struct Scrubber(ObjectSubclass<imp::Scrubber>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::AccessibleRange, gtk::Buildable, gtk::ConstraintTarget;
}

impl Scrubber {
    /// `moved` is told what it shows and the length, in seconds, whenever they change; `sought` where to go, once it's let go of.
    pub fn new(moved: impl Fn(f64, f64) + 'static, sought: impl Fn(f64) + 'static) -> Self {
        let scrubber: Self = glib::Object::new();
        scrubber.imp().moved.replace(Some(Box::new(moved)));
        scrubber.imp().sought.replace(Some(Box::new(sought)));
        scrubber
    }

    pub fn set_length(&self, seconds: f64) {
        self.imp().length.set(seconds.max(0.0));
        self.changed();
    }

    pub fn set_playing(&self, playing: bool) {
        let imp = self.imp();
        if imp.playing.replace(playing) == playing {
            return;
        }
        if let Some(settling) = imp.settling.get() {
            settling.pause();
            settling.set_value_from(imp.height.get());
            settling.set_value_to(if playing { 1.0 } else { 0.0 });
            settling.play();
        }
    }

    /// Where the song is now. `since`: seconds since the last time, for the wave to roll by.
    pub fn set_position(&self, at: f64, since: f64) {
        let imp = self.imp();
        #[cfg(feature = "demo")]
        let rolls = crate::demo::plays();
        #[cfg(not(feature = "demo"))]
        let rolls = true;
        if rolls && imp.playing.get() && gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations()) {
            imp.phase.set((imp.phase.get() + since * SPEED) % f64::from(WAVE.0));
        }
        imp.at.set(at);
        self.changed();
    }

    /// Where it shows: with the song, or with the finger.
    pub fn shown(&self) -> f64 {
        let imp = self.imp();
        imp.dragged.get().unwrap_or(imp.at.get()).clamp(0.0, imp.length.get())
    }

    fn part(&self) -> f64 {
        self.shown() / self.imp().length.get().max(1.0)
    }

    fn changed(&self) {
        let imp = self.imp();
        if let Some(moved) = &*imp.moved.borrow() {
            moved(self.shown(), imp.length.get());
        }
        self.queue_draw();
        // Whole percent, so a screen reader isn't told at every frame.
        let now = ((self.part() * 100.0).round() as i64, imp.length.get() as i64);
        if imp.said.replace(now) != now {
            let text = format!("{} / {}", duration(self.shown() as i64), duration(now.1));
            self.update_property(&[
                gtk::accessible::Property::ValueNow(now.0 as f64),
                gtk::accessible::Property::ValueText(&text),
            ]);
        }
    }

    fn seek(&self, to: f64) {
        let imp = self.imp();
        let to = to.clamp(0.0, imp.length.get());
        imp.at.set(to);
        self.changed();
        if let Some(sought) = &*imp.sought.borrow() {
            sought(to);
        }
    }

    fn at_x(&self, x: f64) -> f64 {
        let x = if self.direction() == gtk::TextDirection::Rtl { f64::from(self.width()) - x } else { x };
        let inset = f64::from(INSET);
        ((x - inset) / (f64::from(self.width()) - 2.0 * inset).max(1.0)).clamp(0.0, 1.0) * self.imp().length.get()
    }

    fn listen(&self) {
        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin(glib::clone!(
            #[weak(rename_to = bar)]
            self,
            move |drag, x, _| {
                bar.imp().left.set(false);
                bar.grab_focus();
                // A finger may be on its way down, to close what this is in.
                if drag.device().is_none_or(|d| d.source() != gdk::InputSource::Touchscreen) {
                    drag.set_state(gtk::EventSequenceState::Claimed);
                    bar.imp().dragged.set(Some(bar.at_x(x)));
                    bar.changed();
                }
            }
        ));
        drag.connect_drag_update(glib::clone!(
            #[weak(rename_to = bar)]
            self,
            move |drag, dx, dy| {
                let Some((x, _)) = drag.start_point() else { return };
                if bar.imp().dragged.get().is_none() {
                    if dx.hypot(dy) < 8.0 {
                        return;
                    }
                    let ours = dx.abs() > dy.abs();
                    bar.imp().left.set(!ours);
                    if !ours {
                        drag.set_state(gtk::EventSequenceState::Denied);
                        return;
                    }
                    drag.set_state(gtk::EventSequenceState::Claimed);
                }
                bar.imp().dragged.set(Some(bar.at_x(x + dx)));
                bar.changed();
            }
        ));
        drag.connect_drag_end(glib::clone!(
            #[weak(rename_to = bar)]
            self,
            move |drag, dx, _| {
                let Some((x, _)) = drag.start_point() else { return };
                bar.imp().dragged.take();
                if !bar.imp().left.get() {
                    bar.seek(bar.at_x(x + dx));
                }
            }
        ));
        drag.connect_cancel(glib::clone!(
            #[weak(rename_to = bar)]
            self,
            move |_, _| {
                bar.imp().dragged.take();
                bar.changed();
            }
        ));
        self.add_controller(drag);

        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = bar)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, held| {
                let held = held.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK);
                let on = if bar.direction() == gtk::TextDirection::Rtl { -STEP } else { STEP };
                let by = match key {
                    gdk::Key::Right | gdk::Key::KP_Right if !held => on,
                    gdk::Key::Left | gdk::Key::KP_Left if !held => -on,
                    _ => return glib::Propagation::Proceed,
                };
                bar.seek(bar.shown() + by);
                glib::Propagation::Stop
            }
        ));
        self.add_controller(keys);
    }
}
