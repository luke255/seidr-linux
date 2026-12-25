//! What moves with the song asks for every frame while it does, and looks four times a second while it doesn't: a seek from
//! somewhere else shows then too. Nothing's asked while it's out of sight.

use std::{cell::RefCell, rc::Rc, time::Duration};

use gtk::{glib, prelude::*};

const SLOW: Duration = Duration::from_millis(250);

enum Going {
    Frames(gtk::TickCallbackId),
    Slow(glib::SourceId),
}

/// Given the frame's time in microseconds; whether it needs the next frame too.
type Beat = Box<dyn Fn(i64) -> bool>;

pub struct Pulse {
    widget: glib::WeakRef<gtk::Widget>,
    beat: Beat,
    going: RefCell<Option<Going>>,
}

impl Pulse {
    pub fn new(widget: &impl IsA<gtk::Widget>, beat: impl Fn(i64) -> bool + 'static) -> Rc<Self> {
        let pulse =
            Rc::new(Self { widget: widget.upcast_ref().downgrade(), beat: Box::new(beat), going: RefCell::default() });
        let (on, off) = (Rc::downgrade(&pulse), Rc::downgrade(&pulse));
        widget.connect_map(move |_| {
            if let Some(pulse) = on.upgrade() {
                pulse.wake();
            }
        });
        widget.connect_unmap(move |_| {
            if let Some(pulse) = off.upgrade() {
                pulse.stop();
            }
        });
        pulse
    }

    fn stop(&self) {
        match self.going.take() {
            Some(Going::Frames(id)) => id.remove(),
            Some(Going::Slow(id)) => id.remove(),
            None => {}
        }
    }

    /// Something's changed: looks now.
    pub fn wake(self: &Rc<Self>) {
        self.stop();
        if self.widget.upgrade().is_some_and(|w| w.is_mapped()) {
            self.go_on((self.beat)(glib::monotonic_time()));
        }
    }

    fn go_on(self: &Rc<Self>, frames: bool) {
        let Some(widget) = self.widget.upgrade() else { return };
        let weak = Rc::downgrade(self);
        let going = if frames {
            Going::Frames(widget.add_tick_callback(move |_, clock| {
                let Some(pulse) = weak.upgrade() else { return glib::ControlFlow::Break };
                if (pulse.beat)(clock.frame_time()) {
                    return glib::ControlFlow::Continue;
                }
                pulse.go_on(false);
                glib::ControlFlow::Break
            }))
        } else {
            Going::Slow(glib::timeout_add_local(SLOW, move || {
                let Some(pulse) = weak.upgrade() else { return glib::ControlFlow::Break };
                if !(pulse.beat)(glib::monotonic_time()) {
                    return glib::ControlFlow::Continue;
                }
                pulse.go_on(true);
                glib::ControlFlow::Break
            }))
        };
        // The one before has just ended by itself.
        self.going.replace(Some(going));
    }
}
