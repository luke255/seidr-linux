//! A row swiped by touch does one quick thing: to the right, or with the middle button, a song joins the queue; in the
//! queue itself, either way takes it out. A song's row can be dragged onto the queue too.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use adw::prelude::*;
use gtk::{gdk, glib};

use seidr_core::server::model::Song;

use super::{item::Item, row::Row};

pub type Swiped = Rc<dyn Fn(&Item)>;
/// The song a row stands for, if it may be dragged.
pub type Dragged = Rc<dyn Fn(&Item) -> Option<Song>>;

/// What a swipe does, and what shows behind the row meanwhile.
pub struct Swipe {
    pub icon: &'static str,
    /// The icon's colour once it's gone far enough.
    pub class: &'static str,
    /// To the left as well.
    pub both: bool,
    pub can: Rc<dyn Fn(&Item) -> bool>,
    pub does: Swiped,
}

/// Picks a row's song up with the mouse, for [`drop_songs`]. A finger scrolls, and swipes.
pub fn can_drag(row: &Row, song: Dragged) {
    let source = gtk::DragSource::builder().actions(gdk::DragAction::COPY).build();
    source.connect_prepare(glib::clone!(
        #[weak]
        row,
        #[upgrade_or]
        None,
        move |source, x, y| {
            if source.device().is_some_and(|d| d.source() == gdk::InputSource::Touchscreen) {
                return None;
            }
            let song = row.item().and_then(|item| song(&item))?;
            source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&row))), x as i32, y as i32);
            Some(gdk::ContentProvider::for_value(&glib::BoxedAnyObject::new(song).to_value()))
        }
    ));
    row.add_controller(source);
}

/// What a row does with a song dragged onto it, and whether it takes any.
#[derive(Clone)]
pub struct Dropped {
    pub can: Rc<dyn Fn(&Item) -> bool>,
    pub take: Rc<Takes>,
}

type Takes = dyn Fn(&Item, &Song);

/// A row or card takes songs, when what it's showing can.
pub fn drop_on<W: IsA<gtk::Widget>>(row: &W, item_of: fn(&W) -> Option<Item>, Dropped { can, take }: Dropped) {
    let item = move |row: &glib::WeakRef<W>| row.upgrade().and_then(|row| item_of(&row));
    let (here, there) = (row.downgrade(), row.downgrade());
    let target = drop_songs(row, move |song| {
        if let Some(item) = item(&here) {
            take(&item, song);
        }
    });
    target.connect_accept(move |target, drop| {
        drop.formats().contains_type(glib::BoxedAnyObject::static_type())
            && target.actions().intersects(drop.actions())
            && item(&there).is_some_and(|item| can(&item))
    });
}

/// `on` takes a song dragged there.
pub fn drop_songs(on: &impl IsA<gtk::Widget>, take: impl Fn(&Song) + 'static) -> gtk::DropTarget {
    let target = gtk::DropTarget::new(glib::BoxedAnyObject::static_type(), gdk::DragAction::COPY);
    target.connect_drop(move |_, value, _, _| {
        let Ok(song) = value.get::<glib::BoxedAnyObject>() else { return false };
        song.try_borrow::<Song>().inspect(|song| take(song)).is_ok()
    });
    on.add_controller(target.clone());
    target
}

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

/// `row` moves over to show the icon, only while it's swiped, and springs back.
pub fn add(row: &Row, swipe: Swipe) {
    let Swipe { icon, class, both, can, does } = swipe;
    let image = || gtk::Image::builder().icon_name(icon).visible(false).css_classes(["swiped"]).build();
    let (shown, other) = (image(), image());
    row.prepend(&shown);
    if both {
        row.append(&other);
    }
    let may = can.clone();
    let act = Rc::new(glib::clone!(
        #[weak]
        row,
        move || {
            if let Some(item) = row.item().filter(|item| may(item)) {
                does(&item);
            }
        }
    ));

    let now = Rc::new(Cell::new(0.0));
    let put = glib::clone!(
        #[weak]
        shown,
        // Nobody else keeps it when the row only goes one way.
        #[strong]
        other,
        #[strong]
        now,
        move |x: f64| {
            now.set(x);
            for (icon, x) in [(&shown, x), (&other, -x)] {
                icon.set_visible(x >= 1.0);
                icon.set_width_request(x.max(0.0) as i32);
                if x >= FAR { icon.add_css_class(class) } else { icon.remove_css_class(class) }
            }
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
            if edge || row.item().is_none_or(|item| !can(&item)) {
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
                if y.abs() > x.abs().max(12.0) || (x < -12.0 && !both) {
                    // Scrolling, or something else's swipe.
                    drag.set_state(gtk::EventSequenceState::Denied);
                    return;
                }
                if x.abs() < 12.0 {
                    return;
                }
                drag.set_state(gtk::EventSequenceState::Claimed);
                ours.set(true);
            }
            put(x.clamp(if both { -MOST } else { 0.0 }, MOST));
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
            let from = now.get();
            if let Some(act) = act.filter(|_| from.abs() >= FAR) {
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

    if both {
        return;
    }
    let middle = gtk::GestureClick::builder().button(gdk::BUTTON_MIDDLE).build();
    middle.connect_released(move |_, _, _, _| act());
    row.add_controller(middle);
}
