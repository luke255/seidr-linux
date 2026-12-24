//! What the window shows before the app itself: who's listening, logging in, and what's in the way of either.
//!
//! `engine.accounts` decides, and [`follow`] draws it: one [`Stage`] at a time, in place of the app and never over it, so
//! nothing of anybody's is behind. A person's own colour and Advanced settings are put up before their name is, so
//! nothing shows in the last one's.

mod keyring;
mod login;
mod picker;
mod sign_out;
#[cfg(devel)]
pub mod stdin;
mod trouble;

use std::{cell::RefCell, rc::Rc};

use adw::prelude::*;
use gtk::glib;
use seidr_core::{
    accounts::{self, NOBODYS_THEME},
    server::AccountId,
};
use seidr_engine::{
    Engine,
    accounts::{Now, Stage},
    db::{Store, own_by_id},
};
use seidr_i18n::tr;

use crate::{
    backend, banner,
    preferences::{Part, Preferences, Shown, link, switch},
    state::{self, Kind, State},
    theme::Theme,
    window::{self, Window},
};

const THEME: &str = "theme";
const ADVANCED: &str = "advanced_settings";

/// Something on the way to the app: what's drawn, what gets the keyboard, and where Back goes.
pub struct Start {
    pub page: gtk::Widget,
    pub focus: Option<gtk::Widget>,
    pub back: Option<Rc<dyn Fn()>>,
}

/// Draws whatever stage it's at, for as long as there's this engine.
pub fn follow(window: &Window) {
    let engine = match backend::engine() {
        Ok(engine) => engine,
        Err(why) => {
            Theme::get().set_key(NOBODYS_THEME);
            window.show_start(&trouble::page(window, &why));
            return;
        }
    };
    let (mut now, mut unprotected) = (engine.accounts.watch(), engine.accounts.secrets().unprotected());
    let show = Rc::new(Drawn::default());
    let engine = Rc::downgrade(&engine);
    let state = window.state().downgrade();
    glib::spawn_future_local(async move {
        loop {
            let said = *unprotected.borrow_and_update();
            let Some(state) = state.upgrade() else { return };
            state.set_unprotected(said);
            drop(state);
            if unprotected.changed().await.is_err() {
                return;
            }
        }
    });
    let window = window.downgrade();
    glib::spawn_future_local(async move {
        loop {
            let latest = now.borrow_and_update().clone();
            let (Some(window), Some(engine)) = (window.upgrade(), engine.upgrade()) else { return };
            show.apply(&window, &engine, latest);
            drop((window, engine));
            if now.changed().await.is_err() {
                return;
            }
        }
    });
}

/// What's up now, so the same page isn't made twice.
#[derive(Default)]
struct Drawn {
    stage: RefCell<Option<Stage>>,
    keyring: RefCell<Option<keyring::Page>>,
    faces: RefCell<Option<picker::Faces>>,
}

impl Drawn {
    fn apply(&self, window: &Window, engine: &Engine, now: Now) {
        let state = window.state();
        // What's theirs before who they are.
        wear(&state, engine, now.in_use.as_ref());
        let same = self.stage.replace(Some(now.stage.clone())).as_ref() == Some(&now.stage);
        match &now.stage {
            Stage::App => {
                // Somebody's being switched: the next thing said is who, or that nobody is.
                let Some(account) = now.account_in_use() else { return };
                state.set_account(Some(shown(account)));
                window.show_app();
            }
            _ if now.in_use.is_none() && state.account().is_some() => state.set_account(None::<state::Account>),
            _ => {}
        }
        if !matches!(now.stage, Stage::Keyring { .. }) {
            self.keyring.take();
        }
        match now.stage.clone() {
            Stage::App => {}
            Stage::LogIn(form) if !same => window.show_start(&login::page(window, engine, form)),
            Stage::LogIn(_) => {}
            Stage::Keyring { id, shut } => {
                let mut page = self.keyring.borrow_mut();
                if page.as_ref().is_none_or(|p| *p.id() != id) {
                    let made = keyring::Page::new(engine, &id, now.accounts.len() > 1);
                    window.show_start(&made.start());
                    *page = Some(made);
                }
                if let Some(page) = &*page {
                    page.set_shut(shut);
                }
            }
            Stage::Visitor if !same => window.show_start(&visitor()),
            Stage::Visitor => {}
            // The code's own page is still to be built (with locks): until then there's no lock to ask for.
            Stage::Picker { .. } | Stage::Code { .. } => {
                let can_cancel = matches!(now.stage, Stage::Picker { can_cancel: true });
                let faces = picker::Faces::of(&now, can_cancel);
                if !same || self.faces.borrow().as_ref() != Some(&faces) {
                    // New names and pictures arrive while somebody's choosing.
                    let on = same.then(|| picker::focused(window)).flatten();
                    window.show_start(&picker::page(window, engine, &faces, on));
                    self.faces.replace(Some(faces));
                }
            }
        }
    }
}

/// The page for somebody else's music, which job C1 fills.
fn visitor() -> Start {
    let banner = banner::new();
    banner.set_valign(gtk::Align::Center);
    Start { page: page(&banner, None).upcast(), focus: None, back: None }
}

fn shown(a: &accounts::Account) -> state::Account {
    let kind = match (a.guest, &a.kid_of) {
        (true, _) => Kind::Guest,
        (false, Some(_)) => Kind::Kid,
        _ => Kind::GrownUp,
    };
    state::Account {
        id: a.id.id(),
        name: a.name().to_owned(),
        server: Some(a.server().to_owned()),
        kind,
        picture: picture(a),
    }
}

/// `a`'s own picture, once there are any (the pictures job).
fn picture(_: &accounts::Account) -> Option<gtk::gdk::Paintable> {
    None
}

// -- what's one person's own

/// Everything the window itself shows that's a person's own, before their name goes up.
fn wear(state: &State, engine: &Engine, who: Option<&AccountId>) {
    let get = |name| engine.prefs.get(Store::Portable, &own_by_id(name, who?));
    Theme::get().set_key(&match who {
        Some(_) => get(THEME).unwrap_or_else(|| "system".into()),
        None => NOBODYS_THEME.into(),
    });
    let advanced = get(ADVANCED).as_deref() == Some("true");
    if state.advanced() != advanced {
        state.set_advanced(advanced);
    }
}

/// Keeps a setting for whoever's in use. With nobody, there's nobody to keep it for.
fn keep(name: &str, value: &str) {
    if let Ok(engine) = backend::engine()
        && let Some(id) = engine.accounts.watch().borrow().in_use.clone()
        && engine.prefs.get(Store::Portable, &own_by_id(name, &id)).as_deref() != Some(value)
    {
        engine.prefs.set(Store::Portable, &own_by_id(name, &id), Some(value));
    }
}

pub fn keep_theme(key: &str) {
    keep(THEME, key);
}

pub fn keep_advanced(on: bool) {
    // Off is what it is anyway.
    let set = backend::engine().is_ok_and(|e| {
        let who = e.accounts.watch().borrow().in_use.clone();
        who.is_some_and(|id| e.prefs.get(Store::Portable, &own_by_id(ADVANCED, &id)).is_some())
    });
    if on || set {
        keep(ADVANCED, if on { "true" } else { "false" });
    }
}

// -- in the app

/// Switch account.
pub fn ask_who() {
    if let Ok(engine) = backend::engine() {
        engine.accounts.ask();
    }
}

pub use sign_out::ask as ask_to_sign_out;

/// The Accounts part of Settings.
pub fn fill(preferences: &Rc<Preferences>, kind: Option<Kind>) {
    let who = link(tr!(accounts_switch), tr!(accounts_switch_hint), "system-users-symbolic");
    who.set_action_name(Some("win.who"));
    preferences.add(Part::Accounts, &who, Shown::Always);
    let Ok(engine) = backend::engine() else { return };
    // With one account there's nobody to choose between, and it isn't a kid's to say.
    let several = engine.accounts.watch().borrow().accounts.len() > 1;
    if several && kind == Some(Kind::GrownUp) {
        let ask = switch(tr!(accounts_ask), tr!(accounts_ask_hint), "dialog-question-symbolic");
        ask.set_active(engine.accounts.asks_who());
        let engine = Rc::downgrade(&engine);
        ask.connect_active_notify(move |ask| {
            if let Some(engine) = engine.upgrade() {
                engine.accounts.set_asks_who(ask.is_active());
            }
        });
        preferences.add(Part::Accounts, &ask, Shown::Always);
    }
}

// -- shared by the pages

/// `content` in the window by itself, scrolling if it doesn't fit, under a bar with Back where there's a way back.
fn page(content: &impl IsA<gtk::Widget>, back: Option<&Rc<dyn Fn()>>) -> adw::ToolbarView {
    let header = adw::HeaderBar::builder().show_title(false).build();
    if let Some(back) = back.cloned() {
        let button = gtk::Button::builder().icon_name("go-previous-symbolic").tooltip_text(tr!(common_back)).build();
        button.connect_clicked(move |_| back());
        header.pack_start(&button);
    }
    header.pack_end(&window::menu_button());
    let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(content).build();
    let view = adw::ToolbarView::builder().content(&scroller).build();
    view.add_top_bar(&header);
    view
}

/// "Ready to play", what this computer's called, and how: while another device can play here.
fn ready(state: &State) -> gtk::Box {
    let dot = gtk::Box::builder().css_classes(["ready-dot"]).valign(gtk::Align::Center).build();
    let pill = gtk::Box::builder().spacing(8).halign(gtk::Align::Center).css_classes(["ready-pill"]).build();
    pill.append(&dot);
    pill.append(&gtk::Label::new(Some(tr!(login_idle_ready))));
    let name = centred("", &["heading"]);
    let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
    all.append(&pill);
    all.append(&name);
    all.append(&centred(tr!(login_idle_hint), &["dimmed"]));
    state
        .bind_property("welcomes-as", &name, "label")
        .transform_to(|_, name: Option<String>| Some(name.unwrap_or_default()))
        .sync_create()
        .build();
    state
        .bind_property("welcomes-as", &all, "visible")
        .transform_to(|_, name: Option<String>| Some(name.is_some()))
        .sync_create()
        .build();
    all
}

fn centred(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .justify(gtk::Justification::Center)
        .css_classes(classes.to_vec())
        .build()
}
