//! Entering a code: dots for how much of it is in, never what, and keys to press or type.

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use adw::prelude::*;
use gtk::{gdk, glib};
use seidr_core::locks::PIN;
use seidr_i18n::tr;

/// The number row's own keys, whatever they type: on a French keyboard, digits need Shift.
const FIRST_DIGIT: u32 = 10;

type Typed = Box<dyn Fn(&Rc<Pad>)>;

pub struct Pad {
    pub dots: gtk::Box,
    /// The keys. It has the keyboard to begin with, so that Return presses none of them.
    pub keys: gtk::Grid,
    code: RefCell<String>,
    /// What's pressed is ignored meanwhile, but nothing loses the keyboard.
    off: Cell<bool>,
    typed: Typed,
}

fn digit(key: gdk::Key, code: u32) -> Option<char> {
    let on_the_row = || char::from_digit((code.checked_sub(FIRST_DIGIT)? + 1) % 10, 10).filter(|_| code < 20);
    key.to_unicode().filter(char::is_ascii_digit).or_else(on_the_row)
}

impl Pad {
    /// `label` is what's asked for. `typed` hears of every key; [`Pad::full`] says whether that was the last.
    pub fn new(label: &str, size: i32, typed: impl Fn(&Rc<Self>) + 'static) -> Rc<Self> {
        let dots = gtk::Box::builder()
            .spacing(14)
            .halign(gtk::Align::Center)
            .css_classes(["code-dots"])
            .accessible_role(gtk::AccessibleRole::Img)
            .build();
        for _ in 0..PIN {
            dots.append(&gtk::Box::builder().css_classes(["code-dot"]).build());
        }
        let keys = gtk::Grid::builder()
            .row_spacing(10)
            .column_spacing(14)
            .halign(gtk::Align::Center)
            .focusable(true)
            .css_classes(["code-pad"])
            .accessible_role(gtk::AccessibleRole::Group)
            .build();
        keys.update_property(&[gtk::accessible::Property::Label(label)]);
        let pad = Rc::new(Self { dots, keys, code: RefCell::default(), off: Cell::default(), typed: Box::new(typed) });
        // Left to right in every language, as on a telephone.
        pad.keys.set_direction(gtk::TextDirection::Ltr);
        let key = |inside: &gtk::Widget, press: fn(&Rc<Self>, char), what: char| {
            let me = Rc::downgrade(&pad);
            let key = gtk::Button::builder()
                .child(inside)
                .width_request(size)
                .height_request(size)
                .css_classes(["circular", "code-key"])
                .build();
            key.connect_clicked(move |_| {
                if let Some(me) = me.upgrade() {
                    press(&me, what);
                }
            });
            key
        };
        for (n, d) in (0..).zip("123456789".chars()) {
            let label = gtk::Label::new(Some(&d.to_string()));
            pad.keys.attach(&key(label.upcast_ref(), Self::press, d), n % 3, n / 3, 1, 1);
        }
        pad.keys.attach(&key(gtk::Label::new(Some("0")).upcast_ref(), Self::press, '0'), 1, 3, 1, 1);
        let erase = key(gtk::Image::from_icon_name("edit-clear-symbolic").upcast_ref(), |me, _| me.erase(), ' ');
        erase.add_css_class("flat");
        erase.set_tooltip_text(Some(tr!(accounts_erase)));
        erase.update_property(&[gtk::accessible::Property::Label(tr!(accounts_erase))]);
        pad.keys.attach(&erase, 2, 3, 1, 1);
        pad.look(false);
        pad
    }

    /// Takes digits and Backspace typed anywhere in `within`.
    pub fn listen(self: &Rc<Self>, within: &impl IsA<gtk::Widget>) {
        let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let me: Weak<Self> = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, code, held| {
            let Some(me) = me.upgrade() else { return glib::Propagation::Proceed };
            if held.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) {
                return glib::Propagation::Proceed;
            }
            if key == gdk::Key::BackSpace {
                me.erase();
            } else if let Some(d) = digit(key, code) {
                me.press(d);
            } else {
                return glib::Propagation::Proceed;
            }
            glib::Propagation::Stop
        });
        within.add_controller(keys);
    }

    fn press(self: &Rc<Self>, digit: char) {
        if self.off.get() || self.full() {
            return;
        }
        self.code.borrow_mut().push(digit);
        self.look(true);
        (self.typed)(self);
    }

    fn erase(self: &Rc<Self>) {
        if !self.off.get() && self.code.borrow_mut().pop().is_some() {
            self.look(true);
            (self.typed)(self);
        }
    }

    pub fn code(&self) -> String {
        self.code.borrow().clone()
    }

    pub fn full(&self) -> bool {
        self.code.borrow().len() == PIN
    }

    pub fn is_empty(&self) -> bool {
        self.code.borrow().is_empty()
    }

    pub fn clear(&self) {
        self.code.borrow_mut().clear();
        self.look(false);
    }

    /// The dots are red.
    pub fn set_wrong(&self, wrong: bool) {
        if wrong {
            self.dots.add_css_class("error");
        } else {
            self.dots.remove_css_class("error");
        }
    }

    pub fn set_off(&self, off: bool) {
        self.off.set(off);
        if off {
            self.keys.add_css_class("off");
        } else {
            self.keys.remove_css_class("off");
        }
        self.keys.update_state(&[gtk::accessible::State::Disabled(off)]);
    }

    fn look(&self, say: bool) {
        let entered = self.code.borrow().len();
        let mut dot = self.dots.first_child();
        for i in 0..PIN {
            let Some(d) = dot else { break };
            if i < entered {
                d.add_css_class("in")
            } else {
                d.remove_css_class("in")
            }
            dot = d.next_sibling();
        }
        let said = tr!(accounts_code_progress, entered = entered, total = PIN);
        self.dots.update_property(&[gtk::accessible::Property::Label(&said)]);
        if say {
            self.dots.announce(&said, gtk::AccessibleAnnouncementPriority::Medium);
        }
    }
}
