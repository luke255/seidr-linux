//! What covers the whole window: a Wrapped! story, Now Playing, the queue, art, the visualiser. Each slides up over what's below and down
//! again, with a finger if you like (a story, art and the visualiser fade instead).
//!
//! `AdwBottomSheet` leaves a strip of the window showing above it and swallows the window's own buttons, which suits a short
//! visit, not a view people leave open for hours. This one covers everything and has its own header bar. Whatever's fully
//! covered is unmapped, so it isn't drawn and its animations stop, but it keeps its state.

use std::cell::{Cell, OnceCell, RefCell};

use adw::{prelude::*, subclass::prelude::*};
use gtk::{glib, graphene, gsk};

/// From the bottom up. Back closes the top one first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)]
pub enum Layer {
    Story,
    NowPlaying,
    Queue,
    Art,
    Visualiser,
}

impl Layer {
    const ALL: [Self; 5] = [Self::Story, Self::NowPlaying, Self::Queue, Self::Art, Self::Visualiser];

    /// Not from below, nor back there with a finger.
    fn fades(self) -> bool {
        matches!(self, Self::Story | Self::Art | Self::Visualiser)
    }

    /// Made anew each time it's opened: nothing it needs stays while it isn't looked at.
    fn goes(self) -> bool {
        matches!(self, Self::Story | Self::Visualiser)
    }
}

/// How far a finger pulls one down to close it, and how fast a flick does (pixels a second).
const FAR: f64 = 120.0;
const FAST: f64 = 1000.0;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Slot {
        pub bin: adw::Bin,
        /// What gets the keyboard when it opens.
        pub main: RefCell<Option<gtk::Widget>>,
        /// What had it before, below.
        pub before: glib::WeakRef<gtk::Widget>,
        pub open: Cell<bool>,
        /// 1 is fully open.
        pub progress: Cell<f64>,
        pub animation: OnceCell<adw::TimedAnimation>,
    }

    #[derive(Default)]
    pub struct Sheets {
        pub content: RefCell<Option<gtk::Widget>>,
        pub slots: [Slot; 5],
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Sheets {
        const NAME: &'static str = "SeidrSheets";
        type Type = super::Sheets;
        type ParentType = gtk::Widget;
        type Interfaces = ();

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("sheets");
        }
    }

    impl ObjectImpl for Sheets {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: std::sync::OnceLock<Vec<glib::subclass::Signal>> = std::sync::OnceLock::new();
            // Something opened or closed.
            SIGNALS.get_or_init(|| vec![glib::subclass::Signal::builder("changed").build()])
        }

        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_overflow(gtk::Overflow::Hidden);
            for layer in Layer::ALL {
                let slot = &self.slots[layer as usize];
                slot.bin.add_css_class("cover-all");
                slot.bin.set_child_visible(false);
                slot.bin.set_parent(&*obj);

                let target = adw::CallbackAnimationTarget::new(glib::clone!(
                    #[weak]
                    obj,
                    move |value| obj.imp().set_progress(layer, value)
                ));
                let animation = adw::TimedAnimation::builder()
                    .widget(&*obj)
                    .duration(300)
                    .easing(adw::Easing::EaseOutCubic)
                    .target(&target)
                    .build();
                slot.animation.set(animation).ok();
                if !layer.fades() {
                    slot.bin.add_controller(self.pull_down(layer));
                }
            }
        }

        fn dispose(&self) {
            if let Some(content) = self.content.take() {
                content.unparent();
            }
            for slot in &self.slots {
                slot.bin.unparent();
            }
        }
    }

    impl WidgetImpl for Sheets {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::ConstantSize
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            // Only the content and what's open: an empty bin, or a hidden page, mustn't hold the window wide.
            let (mut min, mut nat) = (0, 0);
            let content = self.content.borrow().clone().filter(|c| c.is_child_visible());
            let open = self.slots.iter().filter(|s| s.progress.get() > 0.0).map(|s| s.bin.clone().upcast());
            for child in content.into_iter().chain(open) {
                let (m, n, ..) = child.measure(orientation, for_size);
                min = min.max(m);
                nat = nat.max(n);
            }
            (min, nat, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(content) = &*self.content.borrow()
                && content.is_child_visible()
            {
                content.allocate(width, height, baseline, None);
            }
            for layer in Layer::ALL {
                let slot = &self.slots[layer as usize];
                if !slot.bin.is_child_visible() {
                    continue;
                }
                let p = slot.progress.get();
                let transform = if layer.goes() {
                    gsk::Transform::new()
                } else if layer == Layer::Art {
                    // It grows the last tenth of its size as it fades in.
                    let (w, h, scale) = (width as f32, height as f32, 0.9 + 0.1 * p as f32);
                    gsk::Transform::new()
                        .translate(&graphene::Point::new(w * (1.0 - scale) / 2.0, h * (1.0 - scale) / 2.0))
                        .scale(scale, scale)
                } else {
                    let y = (f64::from(height) * (1.0 - p)).round() as f32;
                    gsk::Transform::new().translate(&graphene::Point::new(0.0, y))
                };
                slot.bin.allocate(width, height, baseline, Some(transform));
            }
        }
    }

    impl Sheets {
        pub fn set_progress(&self, layer: Layer, progress: f64) {
            let slot = &self.slots[layer as usize];
            slot.progress.set(progress);
            if layer.fades() {
                slot.bin.set_opacity(progress);
            }
            // Whatever the top fully open one covers isn't there at all.
            let top = Layer::ALL.into_iter().rev().find(|&l| self.slots[l as usize].progress.get() >= 1.0);
            for l in Layer::ALL {
                let slot = &self.slots[l as usize];
                slot.bin.set_child_visible(slot.progress.get() > 0.0 && top.is_none_or(|top| l as u8 >= top as u8));
            }
            if let Some(content) = &*self.content.borrow() {
                content.set_child_visible(top.is_none());
            }
            if layer.goes() && progress <= 0.0 && !slot.open.get() {
                let bin = slot.bin.downgrade();
                glib::idle_add_local_once(move || {
                    if let Some(bin) = bin.upgrade().filter(|bin| !bin.is_child_visible()) {
                        bin.set_child(gtk::Widget::NONE);
                    }
                });
            }
            self.obj().queue_resize();
        }

        /// Only what's on top can be pressed or reached with Tab.
        pub fn only_the_top_answers(&self) {
            let top = self.obj().top();
            if let Some(content) = &*self.content.borrow() {
                content.set_can_target(top.is_none());
                content.set_can_focus(top.is_none());
            }
            for layer in Layer::ALL {
                let bin = &self.slots[layer as usize].bin;
                bin.set_can_target(top == Some(layer));
                bin.set_can_focus(top == Some(layer));
            }
        }

        /// Follows a finger down. A drag that starts sideways, or that a scrubber or a list inside has taken, isn't ours.
        fn pull_down(&self, layer: Layer) -> gtk::GestureDrag {
            let obj = self.obj();
            let drag = gtk::GestureDrag::builder().touch_only(true).build();
            let ours = std::rc::Rc::new(Cell::new(false));
            let last = std::rc::Rc::new(Cell::new((0u32, 0.0f64, 0.0f64)));
            drag.connect_drag_begin(glib::clone!(
                #[strong]
                ours,
                move |_, _, _| ours.set(false)
            ));
            drag.connect_drag_update(glib::clone!(
                #[weak]
                obj,
                #[strong]
                ours,
                #[strong]
                last,
                move |drag, dx, dy| {
                    // The bin moves with the finger, so its own coordinates fall behind by as much.
                    let imp = obj.imp();
                    let slot = &imp.slots[layer as usize];
                    let height = f64::from(obj.height().max(1));
                    let dy = dy + (1.0 - slot.progress.get()) * height;
                    if !ours.get() {
                        if dy.hypot(dx) < 8.0 {
                            return;
                        }
                        if dy < dx.abs() || !slot.open.get() {
                            drag.set_state(gtk::EventSequenceState::Denied);
                            return;
                        }
                        drag.set_state(gtk::EventSequenceState::Claimed);
                        if let Some(animation) = slot.animation.get() {
                            animation.pause();
                        }
                        ours.set(true);
                        last.set((drag.current_event_time(), dy, 0.0));
                    }
                    let (then, before, _) = last.get();
                    let now = drag.current_event_time();
                    if now > then {
                        last.set((now, dy, (dy - before) * 1000.0 / f64::from(now - then)));
                    }
                    imp.set_progress(layer, 1.0 - (dy / height).clamp(0.0, 0.999));
                }
            ));
            let end = glib::clone!(
                #[weak]
                obj,
                #[strong]
                ours,
                move |close: bool| {
                    if !ours.replace(false) {
                        return;
                    }
                    if close {
                        obj.close(layer);
                    } else {
                        obj.imp().animate(layer, 1.0);
                    }
                }
            );
            drag.connect_drag_end(glib::clone!(
                #[strong]
                end,
                #[strong]
                last,
                move |_, _, _| {
                    let (_, pulled, speed) = last.get();
                    end(pulled > FAR || speed > FAST);
                }
            ));
            drag.connect_cancel(move |_, _| end(false));
            drag
        }

        pub fn animate(&self, layer: Layer, to: f64) {
            let slot = &self.slots[layer as usize];
            let Some(animation) = slot.animation.get() else { return };
            animation.pause();
            animation.set_value_from(slot.progress.get());
            animation.set_value_to(to);
            animation.play();
        }
    }
}

glib::wrapper! {
    pub struct Sheets(ObjectSubclass<imp::Sheets>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Sheets {
    pub fn new(content: &impl IsA<gtk::Widget>) -> Self {
        let sheets: Self = glib::Object::new();
        content.insert_before(&sheets, sheets.first_child().as_ref());
        sheets.imp().content.replace(Some(content.clone().upcast()));
        sheets
    }

    /// Puts a view in a layer. `main` gets the keyboard when it opens, and again if whatever has it goes away.
    pub fn set(&self, layer: Layer, view: &impl IsA<gtk::Widget>, main: &impl IsA<gtk::Widget>) {
        let slot = &self.imp().slots[layer as usize];
        slot.bin.set_child(Some(view));
        slot.main.replace(Some(main.clone().upcast()));
    }

    pub fn is_open(&self, layer: Layer) -> bool {
        self.imp().slots[layer as usize].open.get()
    }

    pub fn top(&self) -> Option<Layer> {
        Layer::ALL.into_iter().rev().find(|&layer| self.is_open(layer))
    }

    /// Nothing happens if the layer is empty.
    pub fn open(&self, layer: Layer) {
        let slot = &self.imp().slots[layer as usize];
        if slot.bin.child().is_none() || slot.open.replace(true) {
            return;
        }
        slot.before.set(self.root().and_then(|root| root.focus()).as_ref());
        // On screen from here, just out of sight: what's hidden can't take the keyboard.
        self.imp().set_progress(layer, slot.progress.get().max(0.001));
        self.imp().animate(layer, 1.0);
        self.imp().only_the_top_answers();
        self.focus_main();
        self.emit_by_name::<()>("changed", &[]);
    }

    pub fn close(&self, layer: Layer) {
        let slot = &self.imp().slots[layer as usize];
        if !slot.open.replace(false) {
            return;
        }
        self.imp().animate(layer, 0.0);
        self.imp().only_the_top_answers();
        if self.top().is_none_or(|top| (top as u8) < layer as u8) {
            // The same for what's below.
            self.imp().set_progress(layer, slot.progress.get().min(0.999));
            match slot.before.upgrade().filter(|before| before.is_mapped() && before.grab_focus()) {
                Some(_) => {}
                None if self.top().is_some() => self.focus_main(),
                None => {
                    if let Some(content) = &*self.imp().content.borrow() {
                        content.child_focus(gtk::DirectionType::TabForward);
                    }
                }
            }
        }
        self.emit_by_name::<()>("changed", &[]);
    }

    /// Whether there was one to close.
    pub fn close_top(&self) -> bool {
        self.top().map(|layer| self.close(layer)).is_some()
    }

    pub fn close_all(&self) {
        while self.close_top() {}
    }

    /// The keyboard to the top one's main control.
    pub fn focus_main(&self) {
        let Some(layer) = self.top() else { return };
        let slot = &self.imp().slots[layer as usize];
        let main = slot.main.borrow().clone();
        if !main.is_some_and(|main| main.is_sensitive() && main.grab_focus()) {
            slot.bin.child_focus(gtk::DirectionType::TabForward);
        }
    }

    pub fn connect_changed(&self, f: impl Fn(&Self) + 'static) {
        self.connect_closure("changed", false, glib::closure_local!(move |sheets: &Self| f(sheets)));
    }
}
