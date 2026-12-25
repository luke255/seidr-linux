//! Three bars that bounce while somebody plays, and stand still while they've paused.

use std::cell::{Cell, RefCell};

use gtk::{glib, graphene, gsk, prelude::*, subclass::prelude::*};

const WIDE: f32 = 3.0;
const STEP: f32 = 5.0;
const STILL: [f32; 3] = [0.5, 0.8, 0.35];

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Bars {
        pub height: Cell<i32>,
        pub playing: Cell<bool>,
        /// Seconds.
        pub clock: Cell<f32>,
        pub tick: RefCell<Option<gtk::TickCallbackId>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Bars {
        const NAME: &'static str = "SeidrListeningBars";
        type Type = super::Bars;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_accessible_role(gtk::AccessibleRole::Presentation);
        }
    }

    impl ObjectImpl for Bars {
        fn constructed(&self) {
            self.parent_constructed();
            // The setting's there while it's on screen, and may change.
            self.obj().settings().connect_gtk_enable_animations_notify(glib::clone!(
                #[weak(rename_to = bars)]
                self.obj(),
                move |_| bars.move_or_rest()
            ));
        }
    }

    impl WidgetImpl for Bars {
        fn measure(&self, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            let size = if orientation == gtk::Orientation::Horizontal { 13 } else { self.height.get() };
            (size, size, -1, -1)
        }

        fn map(&self) {
            self.parent_map();
            self.obj().move_or_rest();
        }

        fn unmap(&self) {
            self.stop();
            self.parent_unmap();
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let (bars, tall) = (self.obj(), self.height.get() as f32);
            let clock = self.tick.borrow().is_some().then(|| self.clock.get());
            for (i, still) in STILL.into_iter().enumerate() {
                let n = i as f32;
                // Each at its own pace.
                let bounce = |t: f32| 0.65 - 0.35 * ((t / (0.42 + n * 0.07) + n * 0.4) * std::f32::consts::PI).cos();
                let high = tall * clock.map_or(still, bounce);
                let top = (bars.height() as f32 + tall) / 2.0 - high;
                let bar = gsk::RoundedRect::from_rect(graphene::Rect::new(n * STEP, top, WIDE, high), 1.0);
                snapshot.push_rounded_clip(&bar);
                snapshot.append_color(&bars.color(), bar.bounds());
                snapshot.pop();
            }
        }
    }

    impl Bars {
        pub fn stop(&self) {
            if let Some(tick) = self.tick.take() {
                tick.remove();
            }
        }
    }
}

glib::wrapper! {
    pub struct Bars(ObjectSubclass<imp::Bars>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Bars {
    pub fn new(height: i32) -> Self {
        let bars: Self = glib::Object::builder().property("valign", gtk::Align::Center).build();
        bars.imp().height.set(height);
        bars.add_css_class("accent");
        bars
    }

    pub fn set_playing(&self, on: bool) {
        if self.imp().playing.replace(on) != on {
            self.move_or_rest();
        }
    }

    fn move_or_rest(&self) {
        let imp = self.imp();
        if !(imp.playing.get() && self.is_mapped() && adw::is_animations_enabled(self)) {
            imp.stop();
        } else if imp.tick.borrow().is_none() {
            let began = Cell::new(None);
            let tick = self.add_tick_callback(move |bars, clock| {
                let now = clock.frame_time();
                let from = began.get().unwrap_or(now);
                began.set(Some(from));
                bars.imp().clock.set((now - from) as f32 / 1e6);
                bars.queue_draw();
                glib::ControlFlow::Continue
            });
            imp.tick.replace(Some(tick));
        }
        self.queue_draw();
    }
}
