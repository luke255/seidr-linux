//! Listen together: whoever's near enough to join, or who's in this device's queue. In somebody else's there's only who's
//! there, and the way out.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use adw::prelude::*;
use gtk::glib;
use seidr_core::share::Member;
use seidr_engine::bluetooth::Radio;
use seidr_engine::sharing::{Joined, Sharing, Someone};
use seidr_i18n::tr;

use super::{face, nearby};
use crate::{
    backend,
    browse::{Held, follow},
    connect::named,
    listening::People,
    preferences::allowed,
    widgets,
    window::Window,
};

/// All it shows, to compare with what it showed before.
#[derive(Clone, PartialEq)]
enum Shows {
    Theirs(Joined),
    Ours(Vec<Member>),
    /// `asked`, and why the last ones said no.
    Near {
        all: Vec<Someone>,
        asked: Option<Someone>,
        refused: Option<(String, String)>,
        help: Option<Help>,
    },
}

/// What's in the way of being near each other over Bluetooth, on a computer that has it.
#[derive(Clone, Copy, PartialEq)]
enum Help {
    Off,
    NotLet,
}

impl Help {
    fn now(sharing: &Sharing) -> Option<Self> {
        match *sharing.bluetooth().borrow() {
            Radio::None => None,
            Radio::Off => Some(Self::Off),
            Radio::On => (*sharing.lets_near().borrow() != Some(true)).then_some(Self::NotLet),
        }
    }
}

impl Shows {
    fn now() -> Option<Self> {
        let sharing = &backend::engine().ok()?.sharing;
        if let Some(j) = sharing.joined().borrow().clone() {
            return Some(Self::Theirs(j));
        }
        let members = sharing.members().borrow().to_vec();
        if !members.is_empty() {
            return Some(Self::Ours(members));
        }
        let (mut all, asked) = (sharing.near(), sharing.asking().borrow().clone());
        // Whoever's being asked stays, even out of reach.
        all.extend(asked.clone().filter(|a| all.iter().all(|s| s.device_id != a.device_id)));
        Some(Self::Near { all, asked, refused: sharing.refused().borrow().clone(), help: Help::now(sharing) })
    }
}

struct Page {
    dialog: glib::WeakRef<adw::Dialog>,
    body: gtk::Box,
    fit: Rc<dyn Fn()>,
    shown: RefCell<Option<Shows>>,
    rows: RefCell<Vec<(String, adw::ActionRow)>>,
    faces: RefCell<Vec<People>>,
    /// Whose row is about to get the keyboard back, and which it was from the top.
    focus: RefCell<Option<(usize, String)>>,
    /// Opened to ask: once let in it's done, rather than turning into a way out under their finger.
    asks: bool,
    following: RefCell<Vec<Held>>,
}

pub fn open(window: &Window) {
    let Ok(engine) = backend::engine() else { return window.toasts().say(tr!(connect_playback_not_ready)) };
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18).build();
    body.set_margin_top(6);
    body.set_margin_bottom(18);
    body.set_margin_start(12);
    body.set_margin_end(12);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .child(&body)
        .build();
    let whole = adw::ToolbarView::builder().content(&scroller).build();
    whole.add_top_bar(&adw::HeaderBar::new());
    let dialog = adw::Dialog::builder().title(tr!(share_title)).content_width(400).child(&whole).build();
    let fit = widgets::tall::fits(&dialog, &scroller, &body);
    // Not to somebody who's here to see who's in, or to leave.
    let joining = matches!(Shows::now(), Some(Shows::Near { .. }));
    let page = Rc::new(Page {
        dialog: dialog.downgrade(),
        body,
        fit,
        shown: RefCell::default(),
        rows: RefCell::default(),
        faces: RefCell::default(),
        focus: RefCell::default(),
        asks: engine.sharing.joined().borrow().is_none(),
        following: RefCell::default(),
    });
    page.look();
    let again = || {
        let weak = Rc::downgrade(&page);
        move || {
            if let Some(page) = weak.upgrade() {
                page.look();
            }
        }
    };
    let [joined, members, asking, refused, listed, around, found, radio, lets] = std::array::from_fn(|_| again());
    page.following.replace(vec![
        follow(engine.sharing.joined(), move |_| joined()),
        follow(engine.sharing.members(), move |_| members()),
        follow(engine.sharing.asking(), move |_| asking()),
        follow(engine.sharing.refused(), move |_| refused()),
        follow(engine.listing.watch(), move |_| listed()),
        follow(engine.connect.around(), move |_| around()),
        follow(engine.sharing.found(), move |_| found()),
        follow(engine.sharing.bluetooth(), move |_| radio()),
        follow(engine.sharing.lets_near(), move |_| lets()),
    ]);
    // Kept up to date while it's open, and it says why nobody was joined.
    engine.sharing.look_again();
    let kept = Cell::new(Some((page, engine.listening.look(), engine.sharing.show(), engine.sharing.look_near(true))));
    dialog.connect_closed(move |_| drop(kept.take()));
    dialog.present(Some(window));
    if joining {
        nearby::ask_over(&dialog);
    }
}

impl Page {
    fn look(self: &Rc<Self>) {
        let (Some(now), Some(dialog)) = (Shows::now(), self.dialog.upgrade()) else { return };
        if self.asks && matches!(now, Shows::Theirs(_)) {
            dialog.close();
            return;
        }
        // Left, or put out: there's nothing here to leave any more.
        if !self.asks && !matches!(now, Shows::Theirs(_)) {
            dialog.close();
            return;
        }
        if self.shown.borrow().as_ref() == Some(&now) {
            return;
        }
        let has = |(_, (_, row)): &(usize, &(String, adw::ActionRow))| row.focus_child().is_some() || row.has_focus();
        let had = self.rows.borrow().iter().enumerate().find(has).map(|(at, (key, _))| (at, key.clone()));
        if had.is_some()
            && let Some(root) = dialog.root()
        {
            // Let go of before the row goes: otherwise the window looks for somewhere to put it, and may do that last.
            root.set_focus(None::<&gtk::Widget>);
        }
        let had = had.or_else(|| self.focus.take());
        while let Some(old) = self.body.first_child() {
            self.body.remove(&old);
        }
        self.rows.take();
        self.faces.take();
        match &now {
            Shows::Theirs(j) => {
                dialog.set_title(&tr!(share_with, user = j.user.as_str()));
                self.people(None, j.others.iter().map(|u| self.person(u, u)).collect());
                self.way_out(tr!(share_leave), "destructive-action");
            }
            Shows::Ours(members) => {
                let rows = members.iter().map(|m| self.member(m)).collect();
                self.people(Some(tr!(share_yours)), rows);
                self.way_out(tr!(share_stop), "destructive-action");
            }
            Shows::Near { all, asked, refused, help } => {
                if all.is_empty() {
                    self.words(tr!(share_nobody), &["dimmed"]);
                }
                let rows = all.iter().map(|s| self.someone(s, asked.as_ref(), refused.as_ref())).collect();
                self.people(None, rows);
                if let Some(help) = help {
                    self.help(*help);
                }
            }
        }
        self.shown.replace(Some(now));
        (self.fit)();
        // The window doesn't take it for a row that's only just been put there.
        if had.is_some() {
            self.focus.replace(had);
            let page = Rc::downgrade(self);
            glib::idle_add_local_once(move || {
                let Some(page) = page.upgrade() else { return };
                let Some((at, key)) = page.focus.take() else { return };
                let rows = page.rows.borrow();
                // Gone, it's the one in its place, or else what else there is in the dialog, or Escape would do nothing.
                let row = rows.iter().find(|(k, _)| *k == key).or(rows.get(at)).or(rows.last());
                match (row, page.dialog.upgrade()) {
                    (Some((_, row)), _) => row.grab_focus(),
                    (None, Some(dialog)) => dialog.child_focus(gtk::DirectionType::TabForward),
                    (None, None) => false,
                };
            });
        }
    }

    fn words(&self, words: &str, classes: &[&str]) {
        let label = gtk::Label::builder().label(words).wrap(true).xalign(0.0).css_classes(classes.to_vec()).build();
        self.body.append(&label);
    }

    fn help(&self, help: Help) {
        let (words, does) = match help {
            Help::Off => (tr!(share_near_off), tr!(settings_open_gnome)),
            Help::NotLet => (tr!(share_near_ask), tr!(login_allow)),
        };
        self.words(words, &["dimmed", "caption"]);
        if help == Help::Off && !allowed::is_there() {
            return;
        }
        let button = gtk::Button::builder().label(does).halign(gtk::Align::Start).build();
        button.connect_clicked(move |_| match help {
            Help::Off => allowed::bluetooth(),
            Help::NotLet => {
                if let Ok(engine) = backend::engine() {
                    engine.sharing.let_near(true);
                }
            }
        });
        self.body.append(&button);
    }

    fn people(&self, title: Option<&str>, rows: Vec<adw::ActionRow>) {
        if rows.is_empty() {
            return;
        }
        let group = adw::PreferencesGroup::new();
        if let Some(title) = title {
            group.set_title(title);
        }
        rows.iter().for_each(|row| group.add(row));
        self.body.append(&group);
    }

    fn person(&self, key: &str, user: &str) -> adw::ActionRow {
        let row = adw::ActionRow::builder().use_markup(false).title(user).build();
        let picture = People::new(32, 1);
        picture.show(&[user.to_owned()], &face);
        row.add_prefix(&picture.widget);
        self.faces.borrow_mut().push(picture);
        self.rows.borrow_mut().push((key.to_owned(), row.clone()));
        row
    }

    fn member(&self, m: &Member) -> adw::ActionRow {
        let row = self.person(&m.session, &m.user);
        let out = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text(tr!(kids_remove_description, user = m.user.as_str()))
            .valign(gtk::Align::Center)
            .css_classes(["flat", "circular"])
            .build();
        let session = m.session.clone();
        out.connect_clicked(move |_| {
            if let Ok(engine) = backend::engine() {
                engine.sharing.remove(&session);
            }
        });
        row.add_suffix(&out);
        row
    }

    /// Pressed, it asks, and pressed again it doesn't any more.
    fn someone(&self, s: &Someone, asked: Option<&Someone>, refused: Option<&(String, String)>) -> adw::ActionRow {
        let row = self.person(&s.device_id, &s.user);
        row.set_activatable(true);
        let waits = asked.is_some_and(|a| a.device_id == s.device_id);
        let why = refused.filter(|(id, _)| *id == s.device_id && !waits).map(|(_, why)| why.as_str());
        let asking = waits.then(|| tr!(share_asking, user = s.user.as_str()));
        row.set_subtitle(asking.as_deref().or(why).unwrap_or(named(&s.device)));
        if why.is_some() {
            row.add_css_class("failed");
        }
        if waits {
            row.add_suffix(&adw::Spinner::new());
        }
        let does = if waits { tr!(common_cancel) } else { tr!(share_ask) };
        let words = gtk::Label::builder().label(does).css_classes(["heading"]).build();
        words.add_css_class(if asked.is_some() && !waits { "dimmed" } else { "accent" });
        row.add_suffix(&words);
        let s = s.clone();
        row.connect_activated(move |_| {
            let Ok(engine) = backend::engine() else { return };
            if waits { engine.sharing.stop_asking() } else { engine.sharing.ask(s.clone()) }
        });
        row
    }

    fn way_out(&self, words: &str, class: &str) {
        let out = gtk::Button::builder().label(words).halign(gtk::Align::Center).css_classes(["pill", class]).build();
        crate::widgets::let_wrap(&out);
        let dialog = self.dialog.clone();
        out.connect_clicked(move |_| {
            if let Ok(engine) = backend::engine() {
                engine.sharing.leave();
            }
            if let Some(dialog) = dialog.upgrade() {
                dialog.close();
            }
        });
        self.body.append(&out);
    }
}
