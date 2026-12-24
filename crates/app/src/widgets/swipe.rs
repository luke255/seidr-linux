//! A row swiped to the right by touch, or pressed with the middle button, does one quick thing: a song joins the queue.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use adw::prelude::*;
use gtk::{gdk, glib};

use super::{item::Item, row::Row};

pub type Swiped = Rc<dyn Fn(&Item)>;

/// This far does it.
const FAR: f64 = 72.0;
/// And no further than this.
const MOST: f64 = 96.0;

/// From the very edge a swipe still goes back a page.
const EDGE: f64 = 24.0;

/// The page's own swipe, back to the one before, sees a finger first and would take it a moment later.
fn take_from_those_around(row: &Row) {
    let mut around = row.parent();
    while let Some(widget) = around {
        if widget.is::<adw::NavigationView>() || widget.is::<adw::NavigationSplitView>() {
            for controller in widget.observe_controllers().iter::<glib::Object>().flatten() {
                if let Ok(drag) = controller.downcast::<gtk::GestureDrag>() {
                    drag.set_state(gtk::EventSequenceState::Denied);
                }
            }
        }
        around = widget.parent();
    }
}

/// `row` moves over to show `icon`, only while it's swiped, and springs back.
pub fn add(row: &Row, icon: &str, does: Swiped) {
    let shown = gtk::Image::builder().icon_name(icon).visible(false).css_classes(["swiped"]).build();
    row.prepend(&shown);
    let act = Rc::new(glib::clone!(
        #[weak]
        row,
        move || {
            if let Some(item) = row.item().filter(|item| !item.locked()) {
                does(&item);
            }
        }
    ));

    let put = glib::clone!(
        #[weak]
        shown,
        move |x: f64| {
            shown.set_visible(x >= 1.0);
            shown.set_width_request(x as i32);
            if x >= FAR { shown.add_css_class("accent") } else { shown.remove_css_class("accent") }
        }
    );
    let back: Rc<RefCell<Option<adw::TimedAnimation>>> = Rc::default();
    let ours = Rc::new(Cell::new(false));
    let drag = gtk::GestureDrag::builder().touch_only(true).propagation_phase(gtk::PropagationPhase::Capture).build();
    drag.connect_drag_begin(glib::clone!(
        #[weak]
        row,
        move |drag, x, _| {
            let rtl = row.direction() == gtk::TextDirection::Rtl;
            let edge = if rtl { x > f64::from(row.width()) - EDGE } else { x < EDGE };
            if edge || row.item().is_none_or(|item| item.locked()) {
                drag.set_state(gtk::EventSequenceState::Denied);
            } else {
                take_from_those_around(&row);
            }
        }
    ));
    drag.connect_drag_update(glib::clone!(
        #[weak]
        row,
        #[strong]
        ours,
        #[strong]
        put,
        move |drag, x, y| {
            let x = if row.direction() == gtk::TextDirection::Rtl { -x } else { x };
            if !ours.get() {
                // Those that see it after this one had nothing to let go of when it began.
                take_from_those_around(&row);
                if y.abs() > x.abs().max(12.0) || x < -12.0 {
                    // Scrolling, or something else's swipe.
                    drag.set_state(gtk::EventSequenceState::Denied);
                    return;
                }
                if x < 12.0 {
                    return;
                }
                drag.set_state(gtk::EventSequenceState::Claimed);
                ours.set(true);
            }
            put(x.clamp(0.0, MOST));
        }
    ));
    let end = glib::clone!(
        #[weak]
        shown,
        #[strong]
        ours,
        move |act: Option<&dyn Fn()>| {
            if !ours.replace(false) {
                return;
            }
            let from = f64::from(shown.width_request());
            if let Some(act) = act.filter(|_| from >= FAR) {
                act();
            }
            let target = adw::CallbackAnimationTarget::new(put.clone());
            let spring = adw::TimedAnimation::new(&shown, from, 0.0, 200, target);
            spring.play();
            back.replace(Some(spring));
        }
    );
    drag.connect_drag_end(glib::clone!(
        #[strong]
        act,
        #[strong]
        end,
        move |_, _, _| end(Some(&*act))
    ));
    drag.connect_cancel(move |_, _| end(None));
    row.add_controller(drag);

    let middle = gtk::GestureClick::builder().button(gdk::BUTTON_MIDDLE).build();
    middle.connect_released(move |_, _, _, _| act());
    row.add_controller(middle);
}
