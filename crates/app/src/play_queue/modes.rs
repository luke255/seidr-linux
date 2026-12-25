//! Shuffle and repeat, in the queue's header. Holding shuffle down deals a new order: a ring fills round it meanwhile.

use std::{
    cell::{Cell, OnceCell, RefCell},
    f32::consts::{FRAC_PI_2, TAU},
};

use adw::{prelude::*, subclass::prelude::*};
use gtk::{gdk, gio, glib, graphene, gsk};
use seidr_engine::sound::Repeat;
use seidr_i18n::tr;

/// How long a press is before it's holding, and until it's done. Microseconds.
const HOLDS: i64 = 250_000;
const FILLS: i64 = 2_000_000;
const SAID_MS: u64 = 900;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Shuffle {
        pub icon: gtk::Image,
        pub bubble: OnceCell<gtk::Popover>,
        pub words: gtk::Label,
        pub on: Cell<bool>,
        /// How much of the ring's filled, to 1.
        pub ring: Cell<f64>,
        /// How far round the icon is, in turns.
        pub turned: Cell<f64>,
        pub holding: RefCell<Option<gtk::TickCallbackId>>,
        /// It's been held, so letting go of it isn't a press.
        pub was_held: Cell<bool>,
        pub spin: RefCell<Option<adw::TimedAnimation>>,
        pub reshuffle: OnceCell<Box<dyn Fn()>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Shuffle {
        const NAME: &'static str = "SeidrShuffle";
        type Type = super::Shuffle;
        type ParentType = gtk::Button;

        fn class_init(class: &mut Self::Class) {
            class.set_accessible_role(gtk::AccessibleRole::ToggleButton);
        }
    }

    impl ObjectImpl for Shuffle {
        fn dispose(&self) {
            if let Some(bubble) = self.bubble.get() {
                bubble.unparent();
            }
        }
    }

    impl WidgetImpl for Shuffle {
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            if let Some(bubble) = self.bubble.get() {
                bubble.present();
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let (w, h) = (obj.width() as f32, obj.height() as f32);
            let turned = self.turned.get() as f32;
            let centre = graphene::Point::new(w / 2.0, h / 2.0);
            if turned > 0.0 {
                snapshot.save();
                snapshot.translate(&centre);
                snapshot.rotate(turned * 360.0);
                snapshot.translate(&graphene::Point::new(-w / 2.0, -h / 2.0));
                self.parent_snapshot(snapshot);
                snapshot.restore();
            } else {
                self.parent_snapshot(snapshot);
            }
            let ring = self.ring.get() as f32;
            if ring > 0.0 {
                let stroke = gsk::Stroke::new(3.0);
                stroke.set_line_cap(gsk::LineCap::Round);
                let r = w.min(h) / 2.0 - 2.0;
                let path = gsk::PathBuilder::new();
                let at = |turn: f32| {
                    let a = turn * TAU - FRAC_PI_2;
                    (centre.x() + r * a.cos(), centre.y() + r * a.sin())
                };
                path.move_to(at(0.0).0, at(0.0).1);
                let steps = (ring * 60.0).ceil().max(1.0);
                for i in 1..=steps as usize {
                    let (x, y) = at(ring * i as f32 / steps);
                    path.line_to(x, y);
                }
                snapshot.append_stroke(&path.to_path(), &stroke, &obj.color());
            }
        }
    }

    impl ButtonImpl for Shuffle {}
}

glib::wrapper! {
    pub struct Shuffle(ObjectSubclass<imp::Shuffle>)
        @extends gtk::Button, gtk::Widget,
        @implements gtk::Accessible, gtk::Actionable, gtk::Buildable, gtk::ConstraintTarget;
}

impl Shuffle {
    pub fn new(toggle: impl Fn() + 'static, reshuffle: impl Fn() + 'static) -> Self {
        let button: Self = glib::Object::new();
        let imp = button.imp();
        imp.icon.set_icon_name(Some("media-playlist-shuffle-symbolic"));
        button.set_child(Some(&imp.icon));
        button.set_tooltip_text(Some(tr!(player_shuffle)));
        button.set_css_classes(&["flat", "circular", "mode"]);
        imp.reshuffle.set(Box::new(reshuffle)).ok();
        let bubble =
            gtk::Popover::builder().child(&imp.words).autohide(false).can_focus(false).can_target(false).build();
        bubble.set_parent(&button);
        imp.bubble.set(bubble).ok();
        button.connect_clicked(move |button| {
            if !button.imp().was_held.replace(false) {
                toggle();
            }
        });
        button.listen();

        // For those who don't think of holding it.
        let actions = gio::SimpleActionGroup::new();
        let deal = gio::SimpleAction::new("reshuffle", None);
        deal.connect_activate(glib::clone!(
            #[weak]
            button,
            move |_, _| button.deal()
        ));
        actions.add_action(&deal);
        button.insert_action_group("shuffle", Some(&actions));
        button
    }

    pub fn set_on(&self, on: bool) {
        self.imp().on.set(on);
        if on {
            self.add_css_class("on")
        } else {
            self.remove_css_class("on")
        }
        self.update_state(&[gtk::accessible::State::Pressed(if on {
            gtk::AccessibleTristate::True
        } else {
            gtk::AccessibleTristate::False
        })]);
    }

    fn menu(&self) {
        let menu = gio::Menu::new();
        menu.append(Some(tr!(player_reshuffle)), Some("shuffle.reshuffle"));
        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        popover.set_parent(self);
        popover.connect_closed(|popover| {
            let popover = popover.clone();
            // The action it chose runs just after.
            glib::idle_add_local_once(move || popover.unparent());
        });
        popover.popup();
    }

    fn listen(&self) {
        let events = gtk::EventControllerLegacy::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        events.connect_event(glib::clone!(
            #[weak(rename_to = button)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, event| button.takes(event)
        ));
        self.add_controller(events);
        let other = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        other.connect_pressed(glib::clone!(
            #[weak(rename_to = button)]
            self,
            move |_, _, _, _| button.menu()
        ));
        self.add_controller(other);
        self.connect_unmap(|button| button.let_go());
    }

    fn takes(&self, event: &gdk::Event) -> glib::Propagation {
        use gdk::EventType::*;
        let key = event.downcast_ref::<gdk::KeyEvent>().map(|e| e.keyval());
        let enters = key.is_some_and(|k| matches!(k, gdk::Key::Return | gdk::Key::KP_Enter));
        let first = event.downcast_ref::<gdk::ButtonEvent>().is_none_or(|b| b.button() == gdk::BUTTON_PRIMARY);
        match event.event_type() {
            ButtonPress | TouchBegin if first => self.hold(),
            ButtonRelease | TouchEnd | TouchCancel if first => self.let_go(),
            KeyPress if key == Some(gdk::Key::Menu) => {
                self.menu();
                return glib::Propagation::Stop;
            }
            // Pressed by the key coming up, as by a finger. It repeats while it's down.
            KeyPress if enters => {
                if self.imp().holding.borrow().is_none() && !self.imp().was_held.get() {
                    self.hold();
                }
                return glib::Propagation::Stop;
            }
            KeyRelease if enters => {
                self.let_go();
                self.emit_clicked();
                return glib::Propagation::Stop;
            }
            _ => {}
        }
        glib::Propagation::Proceed
    }

    fn hold(&self) {
        self.let_go();
        self.imp().was_held.set(false);
        let began = Cell::new(None);
        let holding = self.add_tick_callback(move |button, clock| {
            let now = clock.frame_time();
            let held = now
                - began.get().unwrap_or_else(|| {
                    began.set(Some(now));
                    now
                });
            let imp = button.imp();
            if held < HOLDS {
                return glib::ControlFlow::Continue;
            }
            if !imp.was_held.replace(true) {
                button.bubble(tr!(player_hold_to_reshuffle));
            }
            imp.ring.set(((held - HOLDS) as f64 / FILLS as f64).min(1.0));
            button.queue_draw();
            if held < HOLDS + FILLS {
                return glib::ControlFlow::Continue;
            }
            imp.holding.take();
            imp.ring.set(0.0);
            button.deal();
            glib::ControlFlow::Break
        });
        self.imp().holding.replace(Some(holding));
    }

    fn let_go(&self) {
        let imp = self.imp();
        if let Some(holding) = imp.holding.take() {
            holding.remove();
            imp.ring.set(0.0);
            self.queue_draw();
            if let Some(bubble) = imp.bubble.get() {
                bubble.popdown();
            }
        }
    }

    fn bubble(&self, words: &str) {
        self.imp().words.set_label(words);
        if let Some(bubble) = self.imp().bubble.get() {
            bubble.popup();
        }
    }

    fn deal(&self) {
        let imp = self.imp();
        if let Some(reshuffle) = imp.reshuffle.get() {
            reshuffle();
        }
        self.bubble(tr!(player_reshuffled));
        self.announce(tr!(player_reshuffled), gtk::AccessibleAnnouncementPriority::Medium);
        let target = adw::CallbackAnimationTarget::new(glib::clone!(
            #[weak(rename_to = button)]
            self,
            move |turned| {
                button.imp().turned.set(turned % 1.0);
                button.queue_draw();
            }
        ));
        let spin = adw::TimedAnimation::new(self, 0.0, 1.0, 600, target);
        spin.play();
        imp.spin.replace(Some(spin));
        glib::timeout_add_local_once(
            std::time::Duration::from_millis(SAID_MS),
            glib::clone!(
                #[weak(rename_to = button)]
                self,
                move || {
                    if let Some(bubble) = button.imp().bubble.get().filter(|_| button.imp().holding.borrow().is_none())
                    {
                        bubble.popdown();
                    }
                }
            ),
        );
    }
}

pub fn repeat(cycle: impl Fn() + 'static) -> gtk::Button {
    let button = gtk::Button::builder().css_classes(["flat", "circular", "mode"]).build();
    button.connect_clicked(move |_| cycle());
    show_repeat(&button, Repeat::Off);
    button
}

pub fn show_repeat(button: &gtk::Button, mode: Repeat) {
    let (icon, name) = match mode {
        Repeat::Off => ("media-playlist-consecutive-symbolic", tr!(player_repeat_off)),
        Repeat::All => ("media-playlist-repeat-symbolic", tr!(player_repeat_all)),
        Repeat::One => ("media-playlist-repeat-song-symbolic", tr!(player_repeat_one)),
    };
    button.set_icon_name(icon);
    button.set_tooltip_text(Some(name));
    if mode == Repeat::Off { button.remove_css_class("on") } else { button.add_css_class("on") }
}
