//! Moving a list's rows: by the handle each has while it's on, or with Alt and the arrow keys. The rows really move, one
//! neighbour at a time; whoever turned it on reads the new order from the store.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gtk::{gdk, gio, glib, graphene, prelude::*};
use seidr_i18n::tr;

use super::{item::Item, list, row::Row};

/// How near the top or bottom a dragged row scrolls the list, and how fast at the very edge (pixels a second).
const EDGE: f64 = 64.0;
const FASTEST: f64 = 900.0;

pub struct Reorder {
    view: glib::WeakRef<gtk::ListView>,
    store: gio::ListStore,
    on: Cell<bool>,
    /// What's held, and where the pointer is in the list.
    held: RefCell<Option<(Item, f64)>>,
    scrolling: RefCell<Option<gtk::TickCallbackId>>,
}

impl Reorder {
    /// `store` is the part of `view` whose rows can move. Off at first.
    pub fn new(view: &gtk::ListView, store: &gio::ListStore) -> Rc<Self> {
        let this = Rc::new(Self {
            view: view.downgrade(),
            store: store.clone(),
            on: Cell::default(),
            held: RefCell::default(),
            scrolling: RefCell::default(),
        });
        this.listen(view);
        this
    }

    /// The items in it now can be moved, or not any more.
    pub fn set_on(&self, on: bool) {
        self.on.set(on);
        if !on {
            self.let_go();
        }
        for item in self.store.iter::<Item>().flatten().filter(|item| item.movable() != on) {
            item.set_movable(on);
        }
    }

    pub fn is_held(&self) -> bool {
        self.held.borrow().is_some()
    }

    fn listen(self: &Rc<Self>, view: &gtk::ListView) {
        let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, held| {
            let by = match key {
                gdk::Key::Up | gdk::Key::KP_Up => -1,
                gdk::Key::Down | gdk::Key::KP_Down => 1,
                _ => return glib::Propagation::Proceed,
            };
            let alt = held.difference(gdk::ModifierType::LOCK_MASK) == gdk::ModifierType::ALT_MASK;
            match weak.upgrade().filter(|this| alt && this.on.get()) {
                Some(this) => {
                    this.step(by);
                    glib::Propagation::Stop
                }
                None => glib::Propagation::Proceed,
            }
        });
        view.add_controller(keys);

        let drag = gtk::GestureDrag::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let weak = Rc::downgrade(self);
        drag.connect_drag_begin(move |drag, x, y| {
            let lifted = weak.upgrade().is_some_and(|this| this.lift(x, y));
            drag.set_state(if lifted { gtk::EventSequenceState::Claimed } else { gtk::EventSequenceState::Denied });
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_update(move |drag, _, dy| {
            if let Some((this, (_, y))) = weak.upgrade().zip(drag.start_point()) {
                this.carry(y + dy);
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_end(move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.let_go();
            }
        });
        view.add_controller(drag);
    }

    fn place(&self, item: &Item) -> Option<u32> {
        self.store.find(item)
    }

    /// The row with the keyboard goes one place up or down, and keeps it.
    fn step(&self, by: i64) {
        let Some(view) = self.view.upgrade() else { return };
        let focus = view.root().and_then(|root| root.focus()).filter(|focus| focus.is_ancestor(&view));
        let cell = std::iter::successors(focus, |w| w.parent()).find(list::on_a_row);
        let Some(item) = cell.and_then(|cell| row_in(&cell)?.item()) else { return };
        let Some(from) = self.place(&item) else { return };
        let to = i64::from(from) + by;
        if to < 0 || to >= i64::from(self.store.n_items()) {
            return;
        }
        self.shift(&item, from, to as u32);
        let count = self.store.n_items();
        let model = view.model();
        let at = model
            .and_then(|m| m.iter::<glib::Object>().flatten().position(|o| o == *item.upcast_ref::<glib::Object>()));
        if let Some(at) = at {
            view.scroll_to(at as u32, gtk::ListScrollFlags::FOCUS, None);
        }
        let said = tr!(edit_moved_to, title = item.title(), place = to + 1, count = count);
        view.announce(&said, gtk::AccessibleAnnouncementPriority::Medium);
    }

    fn shift(&self, item: &Item, from: u32, to: u32) {
        self.store.remove(from);
        self.store.insert(to, item);
    }

    /// Picks up the row whose handle is there.
    fn lift(&self, x: f64, y: f64) -> bool {
        let Some(view) = self.view.upgrade().filter(|_| self.on.get()) else { return false };
        let on = view.pick(x, y, gtk::PickFlags::DEFAULT).filter(|w| w.has_css_class("handle"));
        let Some(item) = on.and_then(|w| w.ancestor(Row::static_type())).and_downcast::<Row>().and_then(|r| r.item())
        else {
            return false;
        };
        item.set_lifted(true);
        self.held.replace(Some((item, y)));
        true
    }

    fn carry(self: &Rc<Self>, y: f64) {
        let Some(view) = self.view.upgrade() else { return };
        match &mut *self.held.borrow_mut() {
            Some(held) => held.1 = y,
            None => return,
        }
        self.settle(&view);
        let near = y < EDGE || y > f64::from(view.height()) - EDGE;
        if !near || self.scrolling.borrow().is_some() {
            return;
        }
        let (weak, before) = (Rc::downgrade(self), Cell::new(None));
        let id = view.add_tick_callback(move |view, clock| {
            let Some(this) = weak.upgrade() else { return glib::ControlFlow::Break };
            let now = clock.frame_time();
            let since = before.replace(Some(now)).map_or(0.0, |b: i64| (now - b) as f64 / 1e6);
            let Some(y) = this.held.borrow().as_ref().map(|h| h.1) else { return glib::ControlFlow::Break };
            let over = if y < EDGE { y - EDGE } else { (y - f64::from(view.height()) + EDGE).max(0.0) };
            if let Some(down) = view.vadjustment().filter(|_| over != 0.0) {
                down.set_value(down.value() + (over / EDGE).clamp(-1.0, 1.0) * FASTEST * since);
                this.settle(view);
            }
            glib::ControlFlow::Continue
        });
        self.scrolling.replace(Some(id));
    }

    /// Puts the row that's held where the pointer is.
    fn settle(&self, view: &gtk::ListView) {
        let Some((item, y)) = self.held.borrow().clone() else { return };
        let under =
            view.pick(f64::from(view.width()) / 2.0, y, gtk::PickFlags::INSENSITIVE | gtk::PickFlags::NON_TARGETABLE);
        let row =
            under.and_then(|w| std::iter::successors(Some(w), |w| w.parent()).find_map(|w| w.downcast::<Row>().ok()));
        let Some((row, over)) = row.and_then(|row| Some((row.clone(), row.item()?))) else { return };
        let (Some(from), Some(to)) = (self.place(&item), self.place(&over)) else { return };
        let Some(top) = row.compute_point(view, &graphene::Point::zero()).map(|p| f64::from(p.y())) else { return };
        // Past its middle, or a tall one would swap back and forth.
        let middle = top + f64::from(row.height()) / 2.0;
        if (to > from && y >= middle) || (to < from && y <= middle) {
            self.shift(&item, from, to);
        }
    }

    fn let_go(&self) {
        if let Some((item, _)) = self.held.take() {
            item.set_lifted(false);
        }
        if let Some(scrolling) = self.scrolling.take() {
            scrolling.remove();
        }
    }
}

fn row_in(cell: &gtk::Widget) -> Option<Row> {
    cell.first_child()?.first_child().and_downcast()
}
