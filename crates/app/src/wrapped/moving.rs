//! The one clock for whatever goes on moving: it runs only while somebody can see it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::{glib, graphene, prelude::*};

/// 60 a second, on a faster screen too.
const APART: i64 = 15_000;
/// How soon something scrolled out of sight finds it's back.
const LOOK_AGAIN: Duration = Duration::from_millis(300);

type Step = Box<dyn Fn(f32)>;

pub struct Moving {
    widget: glib::WeakRef<gtk::Widget>,
    step: Step,
    on: Cell<bool>,
    last: Cell<i64>,
    ticks: Cell<u32>,
    tick: RefCell<Option<gtk::TickCallbackId>>,
    later: Cell<Option<glib::SourceId>>,
    window: RefCell<Option<(gtk::Window, glib::SignalHandlerId)>>,
}

impl Moving {
    /// `step` is told how many seconds have gone by since the last time, at most a tenth: nothing jumps after a pause. Not
    /// at all with the desktop's animations off, or while the widget's covered, scrolled away or in a window that can't be
    /// seen. Whether the window has the keyboard doesn't matter.
    pub fn new(widget: &impl IsA<gtk::Widget>, step: impl Fn(f32) + 'static) -> Rc<Self> {
        let this = Rc::new(Self {
            widget: widget.upcast_ref().downgrade(),
            step: Box::new(step),
            on: Cell::new(true),
            last: Cell::default(),
            ticks: Cell::default(),
            tick: RefCell::default(),
            later: Cell::default(),
            window: RefCell::default(),
        });
        let widget = widget.upcast_ref::<gtk::Widget>();
        let weak = Rc::downgrade(&this);
        let look = move || {
            if let Some(this) = weak.upgrade() {
                this.look();
            }
        };
        let (mapped, setting) = (look.clone(), look.clone());
        let weak = Rc::downgrade(&this);
        let begin = move |widget: &gtk::Widget| {
            if let (Some(this), Some(window)) = (weak.upgrade(), widget.root().and_downcast::<gtk::Window>()) {
                let look = look.clone();
                let handler = window.connect_suspended_notify(move |_| look());
                this.window.replace(Some((window, handler)));
            }
            mapped();
        };
        // It may be on screen already.
        if widget.is_mapped() {
            begin(widget);
        }
        widget.connect_map(begin);
        let weak = Rc::downgrade(&this);
        widget.connect_unmap(move |_| {
            if let Some(this) = weak.upgrade() {
                this.stop();
                if let Some((window, handler)) = this.window.take() {
                    window.disconnect(handler);
                }
            }
        });
        widget.settings().connect_gtk_enable_animations_notify(move |_| setting());
        this
    }

    /// Whether there's anything to move.
    pub fn set_on(self: &Rc<Self>, on: bool) {
        if self.on.replace(on) != on {
            self.look();
        }
    }

    fn stop(&self) {
        if let Some(tick) = self.tick.take() {
            tick.remove();
        }
        if let Some(later) = self.later.take() {
            later.remove();
        }
    }

    fn look(self: &Rc<Self>) {
        let Some(widget) = self.widget.upgrade() else { return };
        let awake = widget.root().and_downcast::<gtk::Window>().is_some_and(|w| !w.is_suspended());
        if !(self.on.get() && awake && widget.is_mapped() && adw::is_animations_enabled(&widget)) {
            return self.stop();
        }
        if !in_sight(&widget) {
            self.stop();
            let weak = Rc::downgrade(self);
            self.later.set(Some(glib::timeout_add_local_once(LOOK_AGAIN, move || {
                if let Some(this) = weak.upgrade() {
                    this.later.take();
                    this.look();
                }
            })));
            return;
        }
        if self.tick.borrow().is_some() {
            return;
        }
        self.last.set(0);
        let weak = Rc::downgrade(self);
        let tick = widget.add_tick_callback(move |widget, clock| {
            let Some(this) = weak.upgrade() else { return glib::ControlFlow::Break };
            let (now, last) = (clock.frame_time(), this.last.get());
            if last != 0 && now - last < APART {
                return glib::ControlFlow::Continue;
            }
            this.last.set(now);
            if last != 0 {
                (this.step)(((now - last) as f32 / 1e6).min(0.1));
            }
            this.ticks.set(this.ticks.get().wrapping_add(1));
            if this.ticks.get() % 16 == 0 && !in_sight(widget) {
                // Not from inside its own callback.
                let this = this.clone();
                glib::idle_add_local_once(move || this.look());
            }
            glib::ControlFlow::Continue
        });
        self.tick.replace(Some(tick));
    }
}

impl Drop for Moving {
    fn drop(&mut self) {
        self.stop();
        if let Some((window, handler)) = self.window.take() {
            window.disconnect(handler);
        }
    }
}

/// Whether any of it is within everything it scrolls in.
fn in_sight(widget: &gtk::Widget) -> bool {
    let mut around = widget.ancestor(gtk::ScrolledWindow::static_type());
    while let Some(view) = around {
        let all = graphene::Rect::new(0.0, 0.0, view.width() as f32, view.height() as f32);
        if widget.compute_bounds(&view).is_none_or(|place| place.intersection(&all).is_none()) {
            return false;
        }
        around = view.parent().and_then(|p| p.ancestor(gtk::ScrolledWindow::static_type()));
    }
    true
}
