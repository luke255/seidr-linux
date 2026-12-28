//! Somebody's code, before their account opens.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{Arc, Weak},
    time::Duration,
};

use adw::prelude::*;
use gtk::glib;
use seidr_core::{
    accounts::Account,
    server::{AccountId, Secret},
};
use seidr_engine::{
    Engine,
    accounts::{Accounts, Tried},
};
use seidr_i18n::tr;

use super::{
    Start, avatar_of, centred, login,
    pad::Pad,
    page as bare,
    password::{Password, Words, left},
};
use crate::{backend, browse::go, window::Window};

/// How long wrong dots stay.
const RED: Duration = Duration::from_millis(350);
const TICK: Duration = Duration::from_millis(500);

struct Code {
    accounts: Weak<Accounts>,
    id: AccountId,
    name: String,
    kid: bool,
    pad: Rc<Pad>,
    says: gtk::Label,
    checking: Cell<bool>,
    ticking: Cell<bool>,
}

impl Code {
    fn say(&self, what: &str, wrong: bool) {
        if self.says.label() != what {
            self.says.set_label(what);
        }
        self.says.set_css_classes(&[if wrong { "error" } else { "dimmed" }]);
        self.pad.set_wrong(wrong);
    }

    /// Whether it has to wait, which it then counts down.
    fn waits(self: &Rc<Self>) -> bool {
        let wait = self.accounts.upgrade().and_then(|a| a.must_wait(&self.id));
        self.pad.set_off(self.checking.get() || wait.is_some());
        let Some(wait) = wait else { return false };
        self.pad.clear();
        self.say(&tr!(accounts_wait, time = left(wait)), true);
        if !self.ticking.replace(true) {
            // Said once, not at every tick.
            self.says.announce(&self.says.label(), gtk::AccessibleAnnouncementPriority::High);
            let me = Rc::downgrade(self);
            glib::timeout_add_local(TICK, move || {
                let Some(me) = me.upgrade() else { return glib::ControlFlow::Break };
                if me.waits() {
                    return glib::ControlFlow::Continue;
                }
                me.ticking.set(false);
                me.say(tr!(accounts_enter_pin), false);
                glib::ControlFlow::Break
            });
        }
        true
    }

    fn typed(self: &Rc<Self>) {
        self.say(tr!(accounts_enter_pin), false);
        let Some(accounts) = self.accounts.upgrade().filter(|_| self.pad.full()) else { return };
        self.checking.set(true);
        self.pad.set_off(true);
        let me = Rc::downgrade(self);
        let (id, code) = (self.id.clone(), self.pad.code());
        glib::spawn_future_local(async move {
            let tried = accounts.try_code(&id, code).await;
            let Some(me) = me.upgrade() else { return };
            let why = match tried {
                Tried::In => return,
                Tried::Shut => tr!(keyring_shut),
                Tried::Wrong | Tried::Wait | Tried::NoAnswer(_) => tr!(accounts_wrong_code),
            };
            me.say(why, true);
            me.says.announce(why, gtk::AccessibleAnnouncementPriority::High);
            glib::timeout_future(RED).await;
            me.checking.set(false);
            me.pad.clear();
            me.waits();
        });
    }

    /// The ways past it: the account's own password and, while this is open, another device of theirs or of the grown-up who
    /// added them, wrong tries or not. A kid's password is often a made-up one nobody knows, so for them the device is first.
    fn ask_password(self: &Rc<Self>, window: &Window) {
        let me = Rc::downgrade(self);
        let Ok(engine) = backend::engine() else { return };
        let forgot = engine.connect.forgot(&self.id);
        let who = if forgot.is_some() { engine.connect.who_can_help(&self.id) } else { vec![] };
        let here = engine.connect.name().borrow().clone();
        let password = tr!(accounts_forgot_message, user = self.name.as_str());
        let (body, after) = match &who[..] {
            [] => (password, None),
            [user, more @ ..] if self.kid => {
                let device = match more.first() {
                    Some(other) => tr!(accounts_forgot_device_two, user = user, other = other, device = here),
                    None => tr!(accounts_forgot_device, user = user, device = here),
                };
                (format!("{device}\n\n{}", tr!(accounts_forgot_or_password, user = self.name.as_str())), None)
            }
            [user, ..] => (password, Some(tr!(accounts_forgot_or_device, user = user, device = here))),
        };
        let words = Words {
            title: tr!(accounts_forgot),
            body: &body,
            after: after.as_deref(),
            label: tr!(login_password),
            go: tr!(accounts_remove_lock),
        };
        let asking = Password::new(&words, false, move |asking, typed| {
            let Some((me, accounts)) = me.upgrade().and_then(|me| Some((me.clone(), me.accounts.upgrade()?))) else {
                return;
            };
            let weak = Rc::downgrade(asking);
            asking.busy(async move {
                let tried = accounts.try_password(&me.id, Secret::new(typed)).await;
                let Some(asking) = weak.upgrade() else { return };
                match tried {
                    Tried::In => {
                        asking.dialog.close();
                    }
                    Tried::Wait => me.both_wait(&asking),
                    Tried::Wrong => asking.wrong(tr!(accounts_wrong_password)),
                    Tried::Shut => asking.wrong(tr!(keyring_shut)),
                    Tried::NoAnswer(e) => {
                        let server = accounts.watch().borrow().account(&me.id).map(|a| a.url.clone());
                        let said =
                            tr!(account_connect_failed, server = server.unwrap_or_default(), error = login::words(&e));
                        asking.wrong(&said);
                    }
                }
            });
        });
        self.both_wait(&asking);
        if let Some(forgot) = forgot {
            let dialog = asking.dialog.downgrade();
            let held = go(async move {
                forgot.taken_off().await;
                // Their account's opening.
                if let Some(dialog) = dialog.upgrade() {
                    dialog.close();
                }
            });
            // Closed, nobody else can.
            let held = RefCell::new(Some(held));
            asking.dialog.connect_closed(move |_| drop(held.take()));
        }
        asking.dialog.present(Some(window));
    }

    fn both_wait(self: &Rc<Self>, asking: &Rc<Password>) {
        self.waits();
        let (accounts, id) = (self.accounts.clone(), self.id.clone());
        asking.waits(move || accounts.upgrade()?.must_wait(&id));
    }
}

pub fn page(window: &Window, engine: &Engine, who: &Account) -> Start {
    let says = centred(tr!(accounts_enter_pin), &["dimmed"]);
    says.set_max_width_chars(32);
    let someone_else = gtk::Button::builder().label(tr!(accounts_someone_else)).css_classes(["flat"]).build();
    let forgot = gtk::Button::builder().label(tr!(accounts_forgot)).css_classes(["flat"]).build();
    // The pad tells the page, which has the pad.
    let told: Rc<std::cell::RefCell<std::rc::Weak<Code>>> = Rc::default();
    let pad = Pad::new(tr!(accounts_enter_pin), 68, {
        let told = told.clone();
        move |_| {
            let code = told.borrow().upgrade();
            if let Some(code) = code {
                code.typed();
            }
        }
    });
    let code = Rc::new(Code {
        accounts: Arc::downgrade(&engine.accounts),
        id: who.id.clone(),
        name: who.name().to_owned(),
        kid: who.kid_of.is_some(),
        pad: pad.clone(),
        says: says.clone(),
        checking: Cell::default(),
        ticking: Cell::default(),
    });
    told.replace(Rc::downgrade(&code));

    let upright = |spacing| {
        gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(spacing).valign(gtk::Align::Center).build()
    };
    let top = upright(14);
    let avatar = avatar_of(engine, who, 96);
    avatar.set_halign(gtk::Align::Center);
    top.append(&avatar);
    let name = gtk::Label::builder()
        .label(who.name())
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(20)
        .css_classes(["title-2"])
        .build();
    top.append(&name);
    top.append(&pad.dots);
    top.append(&says);
    let bottom = upright(12);
    bottom.append(&pad.keys);
    let others = adw::WrapBox::builder().align(0.5).child_spacing(8).line_spacing(4).build();
    [&someone_else, &forgot].into_iter().for_each(crate::widgets::let_wrap);
    others.append(&someone_else);
    others.append(&forgot);
    bottom.append(&others);
    let all = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(24)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .css_classes(["start-page"])
        .build();
    all.append(&top);
    all.append(&bottom);

    let accounts = Arc::downgrade(&engine.accounts);
    let back: Rc<dyn Fn()> = Rc::new(move || {
        if let Some(accounts) = accounts.upgrade() {
            accounts.someone_else();
        }
    });
    let go_back = back.clone();
    someone_else.connect_clicked(move |_| go_back());
    // The page holds it, so it goes when the page does.
    forgot.connect_clicked(glib::clone!(
        #[strong]
        code,
        #[weak]
        window,
        move |_| code.ask_password(&window)
    ));
    let view = bare(window, &all, Some(&back));
    view.add_css_class("start-ground");
    pad.listen(&view);
    let bin = adw::BreakpointBin::builder().child(&view).width_request(300).height_request(200).build();
    if let Ok(wider) = adw::BreakpointCondition::parse("min-width: 560sp and min-aspect-ratio: 1/1") {
        let wide = adw::Breakpoint::new(wider);
        wide.add_setter(&all, "orientation", Some(&gtk::Orientation::Horizontal.to_value()));
        wide.add_setter(&all, "spacing", Some(&56.to_value()));
        bin.add_breakpoint(wide);
    }
    code.waits();
    Start { page: bin.upcast(), focus: Some(pad.keys.clone().upcast()), back: Some(super::always(back)) }
}
