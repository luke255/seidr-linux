//! Asking for one password, and staying up while it's wrong, which an `AdwAlertDialog` can't.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use adw::prelude::*;
use gtk::glib;
use seidr_i18n::tr;

type Go = Box<dyn Fn(&Rc<Password>, String)>;

pub struct Password {
    pub dialog: adw::Dialog,
    all: gtk::Box,
    entry: adw::PasswordEntryRow,
    error: gtk::Label,
    go: gtk::Button,
    face: gtk::Stack,
    empty_will_do: bool,
    /// Too many wrong ones: nothing can be typed.
    waiting: Cell<bool>,
    on_go: Go,
    /// Under way. Closing the dialog drops it.
    trying: RefCell<Option<glib::JoinHandle<()>>>,
}

const WIDTH: i32 = 400;
const TICK: Duration = Duration::from_millis(500);

pub fn left(wait: Duration) -> String {
    let secs = wait.as_millis().div_ceil(1000);
    format!("{}:{:02}", secs / 60, secs % 60)
}

pub struct Words<'a> {
    pub title: &'a str,
    pub body: &'a str,
    /// Under what's typed.
    pub after: Option<&'a str>,
    pub label: &'a str,
    pub go: &'a str,
}

impl Password {
    /// `on_go` has what's typed; it answers with [`Password::wrong`], or by closing the dialog.
    pub fn new(words: &Words, empty_will_do: bool, on_go: impl Fn(&Rc<Self>, String) + 'static) -> Rc<Self> {
        let title = super::centred(words.title, &["title-2"]);
        let body = super::centred(words.body, &[]);
        let entry = adw::PasswordEntryRow::builder().title(words.label).build();
        let group = adw::PreferencesGroup::new();
        group.add(&entry);
        let error = gtk::Label::builder().wrap(true).xalign(0.0).visible(false).css_classes(["error"]).build();
        let face = gtk::Stack::new();
        face.add_named(&gtk::Label::new(Some(words.go)), Some("label"));
        face.add_named(&adw::Spinner::new(), Some("busy"));
        let go = gtk::Button::builder().child(&face).css_classes(["suggested-action", "pill"]).build();
        go.update_property(&[gtk::accessible::Property::Label(words.go)]);
        let cancel = gtk::Button::builder().label(tr!(common_cancel)).css_classes(["pill"]).build();
        let all = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .css_classes(["asking"])
            .valign(gtk::Align::Center)
            .build();
        for part in [title.upcast_ref::<gtk::Widget>(), body.upcast_ref(), group.upcast_ref(), error.upcast_ref()] {
            all.append(part);
        }
        if let Some(after) = words.after {
            all.append(&super::centred(after, &["dimmed"]));
        }
        all.append(&crate::widgets::two_buttons(&cancel, &go));
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .child(&all)
            .build();
        let dialog = adw::Dialog::builder()
            .title(words.title)
            .content_width(WIDTH)
            .child(&scroller)
            .focus_widget(&entry)
            .build();
        let me = Rc::new(Self {
            dialog,
            all,
            entry,
            error,
            go,
            face,
            empty_will_do,
            waiting: Cell::default(),
            on_go: Box::new(on_go),
            trying: RefCell::default(),
        });
        let with = |f: fn(&Rc<Self>)| {
            let me = Rc::downgrade(&me);
            move || {
                if let Some(me) = me.upgrade() {
                    f(&me);
                }
            }
        };
        let (typed, press, enter, close) =
            (with(|me| me.say("")), with(Self::press), with(Self::press), with(|me| _ = me.dialog.close()));
        me.entry.connect_changed(move |_| typed());
        me.go.connect_clicked(move |_| press());
        me.entry.connect_entry_activated(move |_| enter());
        cancel.connect_clicked(move |_| close());
        // The dialog holds it, until it's closed.
        let held = RefCell::new(Some(me.clone()));
        me.dialog.connect_closed(move |_| {
            if let Some(me) = held.take()
                && let Some(trying) = me.trying.take()
            {
                trying.abort();
            }
        });
        let fit = with(Self::fit);
        me.all.connect_map(move |_| fit());
        me.look();
        me
    }

    fn press(self: &Rc<Self>) {
        if self.go.is_sensitive() && self.trying.borrow().is_none() {
            self.say("");
            (self.on_go)(self, self.entry.text().into());
        }
    }

    /// Busy until `work` is done.
    pub fn busy(self: &Rc<Self>, work: impl Future<Output = ()> + 'static) {
        let me = Rc::downgrade(self);
        let trying = glib::spawn_future_local(async move {
            work.await;
            if let Some(me) = me.upgrade() {
                me.trying.take();
                me.look();
            }
        });
        self.trying.replace(Some(trying));
        self.look();
    }

    /// Counts down for as long as `wait` says there's some left. There's still another way in, or it can be closed.
    pub fn waits(self: &Rc<Self>, wait: impl Fn() -> Option<Duration> + 'static) {
        if self.waiting.get() {
            return;
        }
        let tick = move |me: &Rc<Self>| {
            let more = wait();
            let was = me.waiting.replace(more.is_some());
            match more {
                Some(wait) => {
                    let says = tr!(accounts_wait, time = left(wait));
                    if was {
                        // Said once, not at every tick.
                        me.error.set_label(&says);
                    } else {
                        me.entry.set_text("");
                        me.say(&says);
                    }
                }
                None if was => {
                    me.say("");
                    me.entry.grab_focus();
                }
                None => {}
            }
            me.look();
            more.is_some()
        };
        if tick(self) {
            let me = Rc::downgrade(self);
            glib::timeout_add_local(TICK, move || {
                if me.upgrade().is_some_and(|me| tick(&me)) {
                    glib::ControlFlow::Continue
                } else {
                    glib::ControlFlow::Break
                }
            });
        }
    }

    pub fn wrong(self: &Rc<Self>, why: &str) {
        self.say(why);
        self.entry.grab_focus();
    }

    fn say(self: &Rc<Self>, why: &str) {
        self.error.set_visible(!why.is_empty());
        self.error.set_label(why);
        if !why.is_empty() {
            self.error.announce(why, gtk::AccessibleAnnouncementPriority::High);
        }
        self.fit();
        self.look();
    }

    /// As tall as it needs to be: what scrolls doesn't count its lines as they wrap.
    fn fit(self: &Rc<Self>) {
        self.dialog.set_content_height(self.all.measure(gtk::Orientation::Vertical, WIDTH).1);
    }

    fn look(&self) {
        let busy = self.trying.borrow().is_some();
        self.entry.set_sensitive(!self.waiting.get());
        self.go.set_sensitive(!busy && !self.waiting.get() && (self.empty_will_do || !self.entry.text().is_empty()));
        self.face.set_visible_child_name(if busy { "busy" } else { "label" });
    }
}
