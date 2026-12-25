//! Moving a song's lyrics to when they're sung: a finger along the right edge, up for sooner, with a ruler that goes with
//! it; or the button in the corner, for a mouse.

use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::{Rc, Weak},
    time::Duration,
};

use adw::{prelude::*, subclass::prelude::*};
use gtk::{glib, graphene, gsk};
use seidr_core::lyrics_offset::{MOST, STEP, stepped};
use seidr_i18n::tr;

use crate::browse::{Held, go};

/// How wide the strip at the edge is.
const EDGE: f64 = 48.0;
/// For each 100 ms.
const TICK: f64 = 12.0;
const HIDES: Duration = Duration::from_millis(2500);

mod imp {
    use super::*;

    /// Ticks, a tenth of a second apart, that move with the finger.
    #[derive(Default)]
    pub struct Ruler {
        pub ms: Cell<i64>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Ruler {
        const NAME: &'static str = "SeidrRuler";
        type Type = super::Ruler;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Ruler {}

    impl WidgetImpl for Ruler {
        fn measure(&self, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            if orientation == gtk::Orientation::Horizontal {
                (EDGE as i32, EDGE as i32, -1, -1)
            } else {
                (0, 0, -1, -1)
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let (width, height) = (f64::from(self.obj().width()), f64::from(self.obj().height()));
            let (colour, middle) = (self.obj().color(), height / 2.0);
            let line = |long: f64, y: f64, thick: f64, strength: f32| {
                let at =
                    graphene::Rect::new((width - long) as f32, (y - thick / 2.0) as f32, long as f32, thick as f32);
                snapshot.append_color(&colour.with_alpha(strength), &at);
            };
            let at = self.ms.get() as f64 / 100.0;
            let (first, last) = ((at - middle / TICK).ceil() as i64, (at + middle / TICK).floor() as i64);
            let most = MOST / 100;
            for tick in first.max(-most)..=last.min(most) {
                // More, so sooner, is below: it comes up with the finger.
                let y = middle + (tick as f64 - at) * TICK;
                let faded = (1.0 - ((y - middle).abs() / middle)).max(0.0) as f32;
                let long = if tick == 0 {
                    30.0
                } else if tick % 5 == 0 {
                    22.0
                } else {
                    12.0
                };
                line(long, y, 2.0, 0.7 * faded);
            }
            line(38.0, middle, gsk::Stroke::new(3.0).line_width().into(), 1.0);
        }
    }
}

glib::wrapper! {
    pub struct Ruler(ObjectSubclass<imp::Ruler>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// "+0.65s".
fn seconds(ms: i64) -> String {
    format!("{:+.2}s", ms as f64 / 1000.0)
}

pub struct Timing {
    /// Over the lyrics.
    ruler: Ruler,
    said: gtk::Box,
    label: gtk::Label,
    reset: gtk::Button,
    /// In the corner.
    pub button: gtk::MenuButton,
    now: gtk::Label,
    popover_reset: gtk::Button,
    ms: Cell<i64>,
    began: Cell<Option<i64>>,
    hiding: RefCell<Option<Held>>,
    /// Told as it moves, and whether it's done moving.
    changed: OnceCell<Box<dyn Fn(i64, bool)>>,
}

fn what(ms: i64) -> &'static str {
    match ms {
        0 => tr!(lyrics_original_timing),
        1.. => tr!(lyrics_earlier),
        _ => tr!(lyrics_later),
    }
}

impl Timing {
    /// `over` is what the lyrics are in.
    pub fn new(over: &gtk::Overlay, changed: impl Fn(i64, bool) + 'static) -> Rc<Self> {
        let ruler: Ruler = glib::Object::new();
        ruler.set_halign(gtk::Align::End);
        ruler.set_can_target(false);
        ruler.set_visible(false);
        let label = gtk::Label::builder().css_classes(["numeric"]).build();
        let reset = |visible: bool| gtk::Button::builder().label(tr!(lyrics_reset)).visible(visible).build();
        let (over_reset, popover_reset) = (reset(false), reset(true));
        over_reset.add_css_class("flat");
        let said = gtk::Box::builder()
            .spacing(6)
            .halign(gtk::Align::End)
            .valign(gtk::Align::Center)
            .margin_end(EDGE as i32 + 6)
            .visible(false)
            .css_classes(["osd", "timing"])
            .build();
        said.append(&label);
        said.append(&over_reset);
        over.add_overlay(&ruler);
        over.add_overlay(&said);

        let step = |icon: &str, name: &str| {
            let b = gtk::Button::builder().icon_name(icon).tooltip_text(name).valign(gtk::Align::Center).build();
            b.add_css_class("circular");
            b
        };
        let less = step("list-remove-symbolic", tr!(lyrics_later));
        let more = step("list-add-symbolic", tr!(lyrics_earlier));
        let now =
            gtk::Label::builder().width_chars(14).css_classes(["numeric"]).justify(gtk::Justification::Center).build();
        let line = gtk::Box::builder().spacing(6).build();
        line.append(&less);
        line.append(&now);
        line.append(&more);
        let inside = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
        inside.append(&line);
        inside.append(&popover_reset);
        let button = gtk::MenuButton::builder()
            .icon_name("document-open-recent-symbolic")
            .popover(&gtk::Popover::builder().child(&inside).build())
            .halign(gtk::Align::End)
            .valign(gtk::Align::End)
            .margin_end(6)
            .margin_bottom(6)
            .css_classes(["circular", "timing"])
            .build();
        over.add_overlay(&button);

        let timing = Rc::new(Self {
            ruler,
            said,
            label,
            reset: over_reset,
            button,
            now,
            popover_reset,
            ms: Cell::default(),
            began: Cell::default(),
            hiding: RefCell::default(),
            changed: OnceCell::new(),
        });
        timing.changed.set(Box::new(changed)).ok();
        let press = |b: &gtk::Button, f: fn(&Rc<Self>)| {
            let weak = Rc::downgrade(&timing);
            b.connect_clicked(move |_| {
                if let Some(timing) = weak.upgrade() {
                    f(&timing);
                }
            });
        };
        press(&less, |t| t.nudge(-1));
        press(&more, |t| t.nudge(1));
        press(&timing.popover_reset, |t| t.choose(0, true));
        press(&timing.reset, |t| {
            t.choose(0, true);
            t.hide_soon();
        });
        timing.drag(over);
        timing.say();
        timing
    }

    pub fn set(&self, ms: i64) {
        self.ms.set(ms);
        self.say();
    }

    /// Whether these lyrics can be moved at all.
    pub fn set_there(&self, there: bool) {
        self.button.set_visible(there);
        if !there {
            self.hide();
        }
    }

    pub fn nudge(&self, steps: i64) {
        self.choose(self.ms.get() + steps * STEP, true);
    }

    fn choose(&self, ms: i64, done: bool) {
        let ms = stepped(ms as f64);
        self.ms.set(ms);
        self.say();
        if let Some(changed) = self.changed.get() {
            changed(ms, done);
        }
    }

    fn say(&self) {
        let ms = self.ms.get();
        let text = if ms == 0 { what(0).to_owned() } else { format!("{}\n{}", seconds(ms), what(ms)) };
        self.label.set_label(&text);
        self.now.set_label(&text);
        self.reset.set_visible(ms != 0);
        self.popover_reset.set_sensitive(ms != 0);
        self.button.set_tooltip_text(Some(&text.replace('\n', " · ")));
        self.ruler.imp().ms.set(ms);
        self.ruler.queue_draw();
    }

    fn hide(&self) {
        self.hiding.take();
        self.ruler.set_visible(false);
        self.said.set_visible(false);
    }

    fn hide_soon(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.hiding.replace(Some(go(async move {
            glib::timeout_future(HIDES).await;
            if let Some(timing) = weak.upgrade() {
                timing.ruler.set_visible(false);
                timing.said.set_visible(false);
            }
        })));
    }

    fn drag(self: &Rc<Self>, over: &gtk::Overlay) {
        let drag =
            gtk::GestureDrag::builder().touch_only(true).propagation_phase(gtk::PropagationPhase::Capture).build();
        let weak: Weak<Self> = Rc::downgrade(self);
        let at = weak.clone();
        drag.connect_drag_begin(move |drag, x, _| {
            let Some((timing, over)) = at.upgrade().zip(drag.widget()) else { return };
            if !timing.button.is_visible() || x < f64::from(over.width()) - EDGE {
                drag.set_state(gtk::EventSequenceState::Denied);
                return;
            }
            drag.set_state(gtk::EventSequenceState::Claimed);
            timing.began.set(Some(timing.ms.get()));
            timing.hiding.take();
            timing.ruler.set_visible(true);
            timing.said.set_visible(true);
        });
        let at = weak.clone();
        drag.connect_drag_update(move |_, _, dy| {
            let Some(timing) = at.upgrade() else { return };
            if let Some(began) = timing.began.get() {
                timing.choose(began - (dy / TICK * 100.0) as i64, false);
            }
        });
        let end = move || {
            let Some(timing) = weak.upgrade() else { return };
            if timing.began.take().is_some() {
                timing.choose(timing.ms.get(), true);
                timing.hide_soon();
            }
        };
        let cancel = end.clone();
        drag.connect_drag_end(move |_, _, _| end());
        drag.connect_cancel(move |_, _| cancel());
        over.add_controller(drag);
    }
}
