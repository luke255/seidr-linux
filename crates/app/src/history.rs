//! Playlists as they were: the earlier versions of one, and those that have been deleted.

use std::{cell::RefCell, rc::Rc};

use adw::prelude::*;
use gtk::glib;
use seidr_core::{history, smart::Criteria};
use seidr_engine::{history::rules_of, sync_store::Version};
use seidr_i18n::tr;

use crate::{
    backend,
    browse::{Going, follow, line},
    clock, edit,
    page::Page,
    smart::words::{self, Names},
    window::Window,
};

/// One version, as it's shown.
#[derive(Clone, PartialEq)]
struct Shown {
    version: Version,
    title: String,
    about: String,
    /// All its rules, for a tooltip.
    whole: Option<String>,
    does: Does,
}

#[derive(Clone, PartialEq)]
enum Does {
    Restore,
    /// Makes one called this.
    Copy(String),
    /// The same, for one that's gone: its history goes along.
    BringBack(String),
}

/// What a page of them says, over them or when there are none.
struct Words {
    icon: &'static str,
    title: &'static str,
    hint: &'static str,
    none: &'static str,
}

struct Versions {
    page: glib::WeakRef<Page>,
    window: glib::WeakRef<Window>,
    hint: gtk::Label,
    list: gtk::ListBox,
    shown: RefCell<Option<Vec<Shown>>>,
    going: Going,
}

fn at(ms: i64) -> String {
    let date = glib::DateTime::from_unix_local(ms / 1000).and_then(|t| t.format("%x"));
    format!("{} {}", date.unwrap_or_default(), clock::time(ms))
}

fn page(window: &Window, title: &str, what: impl Fn() -> Option<(Words, Vec<Shown>)> + 'static) -> Page {
    let page = Page::new(window, title);
    let Ok(engine) = backend::engine() else { return page };
    let hint = gtk::Label::builder().wrap(true).xalign(0.0).css_classes(["dimmed"]).build();
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18).build();
    body.append(&hint);
    body.append(&list);
    let clamp = adw::Clamp::builder().maximum_size(720).tightening_threshold(600).child(&body).build();
    clamp.add_css_class("form");
    page.set_body(&clamp);
    page.set_main(&list);
    let this = Rc::new(Versions {
        page: page.downgrade(),
        window: window.downgrade(),
        hint,
        list,
        shown: RefCell::default(),
        going: Going::default(),
    });
    // The page holds `this`, which holds none of the page.
    let show = Rc::new({
        let this = this.clone();
        move || {
            if let Some((words, shown)) = what() {
                this.show(&words, shown);
            }
        }
    });
    let weak = Rc::downgrade(&show);
    let again = move || {
        if let Some(show) = weak.upgrade() {
            show();
        }
    };
    let renamed = again.clone();
    this.going.keep(follow(engine.history.watch(), move |_| again()));
    this.going.keep(follow(engine.library.folders(), move |_| renamed()));
    page.on_refresh(move || show());
    page
}

/// How a playlist was before, each time it changed.
pub fn versions(window: &Window, playlist: &str) -> Page {
    let id = playlist.to_owned();
    page(window, tr!(playlist_history), move || {
        let engine = backend::engine().ok()?;
        let who = engine.in_use().borrow().now().cloned()?;
        let (all, tree) = (engine.history.versions(&who, &id), engine.library.folders().borrow().clone());
        let smart = match all.first() {
            Some(newest) => newest.rules.is_some(),
            None => engine.library.pictures().borrow().smart.contains(&id),
        };
        let names: Names = if smart { engine.library.every_name() } else { vec![] };
        let words = if smart {
            Words {
                icon: "document-open-recent-symbolic",
                title: tr!(playlist_history),
                hint: tr!(smart_history_hint),
                none: tr!(smart_history_none),
            }
        } else {
            Words {
                icon: "document-open-recent-symbolic",
                title: tr!(playlist_history),
                hint: tr!(playlist_history_hint),
                none: tr!(playlist_history_none),
            }
        };
        let Some((newest, earlier)) = all.split_first() else { return Some((words, vec![])) };
        let called = |v: &Version| tree.former(&id, &v.name);
        let now = called(newest);
        let same = |v: &Version| called(v) == now && v.songs == newest.songs && rules_of(v) == rules_of(newest);
        let shown = |v: &Version| {
            let name = called(v);
            let old = if name == now { "" } else { name.as_str() };
            let (mut about, mut whole) = (String::new(), None);
            if v.rules.is_some() {
                let said = rules_of(v).as_ref().and_then(Criteria::parse).map(|c| words::summary(&c.root, &names));
                let said = said.unwrap_or_else(|| tr!(smart_rules_count, count = 0));
                about.push_str(&line::dotted([old, &said]));
                whole = Some(about.clone());
            } else {
                let (gone, came) = history::diff(&v.songs, &newest.songs);
                let gone = if gone > 0 { tr!(history_removed_since, count = gone) } else { String::new() };
                let came = if came > 0 { tr!(history_added_since, count = came) } else { String::new() };
                about.push_str(&line::dotted([old, &line::songs(v.songs.len()), &gone, &came]));
            }
            let does = if v.rules.is_some() { Does::Restore } else { Does::Copy(tr!(history_copy_name, name = &name)) };
            Shown { title: at(v.saved_at), about, whole, does, version: Version { name, ..v.clone() } }
        };
        Some((words, earlier.iter().filter(|v| !same(v)).map(shown).collect()))
    })
}

/// Those that have gone from the server lately, whoever deleted them.
pub fn deleted(window: &Window) -> Page {
    page(window, tr!(deleted_playlists), || {
        let engine = backend::engine().ok()?;
        let who = engine.in_use().borrow().now().cloned()?;
        let shown = |v: &Version| {
            let many = if v.rules.is_some() {
                let rules = rules_of(v).as_ref().and_then(Criteria::parse);
                tr!(smart_rules_count, count = rules.map_or(0, |c| c.root.count()))
            } else {
                line::songs(v.songs.len())
            };
            let when = tr!(deleted_playlists_on, date = at(v.deleted_at.unwrap_or_default()));
            Shown {
                title: v.name.clone(),
                about: line::dotted([many.as_str(), &when]),
                whole: None,
                does: Does::BringBack(tr!(history_copy_name, name = &v.name)),
                version: v.clone(),
            }
        };
        let words = Words {
            icon: "user-trash-symbolic",
            title: tr!(deleted_playlists),
            hint: tr!(deleted_playlists_hint),
            none: tr!(deleted_playlists_none),
        };
        Some((words, engine.history.deleted(&who).iter().map(shown).collect()))
    })
}

impl Versions {
    fn show(self: &Rc<Self>, words: &Words, now: Vec<Shown>) {
        let Some(page) = self.page.upgrade() else { return };
        self.hint.set_label(words.hint);
        if self.shown.borrow().as_ref() != Some(&now) {
            // One's come or gone while the keyboard was in the list: it stays about where it was.
            let focus = page.root().and_then(|root| root.focus());
            let mut rows = (0..).map_while(|i| self.list.row_at_index(i));
            let was = focus.and_then(|focus| rows.position(|row| focus.is_ancestor(&row)));
            self.list.remove_all();
            now.iter().for_each(|shown| self.list.append(&self.row(shown)));
            let row = was.and_then(|i| (0..=i).rev().find_map(|i| self.list.row_at_index(i as i32)));
            self.shown.replace(Some(now));
            if let Some(row) = row {
                row.child_focus(gtk::DirectionType::TabForward);
            }
        }
        if self.list.row_at_index(0).is_some() {
            page.loader().ready();
        } else {
            page.loader().empty(words.icon, words.title, words.none, None);
        }
    }

    fn row(self: &Rc<Self>, shown: &Shown) -> gtk::ListBoxRow {
        let label = |text: &str| gtk::Label::builder().label(text).wrap(true).xalign(0.0).max_width_chars(42).build();
        let (title, about) = (label(&shown.title), label(&shown.about));
        about.set_css_classes(&["dimmed", "caption"]);
        about.set_lines(3);
        about.set_ellipsize(gtk::pango::EllipsizeMode::End);
        about.set_tooltip_text(shown.whole.as_deref());
        let said = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(3).build();
        said.append(&title);
        said.append(&about);
        said.set_valign(gtk::Align::Center);
        let words = if shown.does == Does::Restore { tr!(smart_restore) } else { tr!(playlist_save_copy) };
        let button = gtk::Button::builder().label(words).valign(gtk::Align::Center).build();
        // Which of them it's for, to a screen reader.
        button.update_relation(&[gtk::accessible::Relation::DescribedBy(&[title.upcast_ref()])]);
        button.set_sensitive(shown.version.rules.is_some() || !shown.version.songs.is_empty());
        let (weak, shown) = (Rc::downgrade(self), shown.clone());
        button.connect_clicked(move |button| {
            if let Some(this) = weak.upgrade() {
                this.press(button, &shown);
            }
        });
        // The button goes under the words when they're beside each other no longer.
        let line = adw::WrapBox::builder()
            .child_spacing(12)
            .line_spacing(6)
            .justify(adw::JustifyMode::Spread)
            .justify_last_line(true)
            .css_classes(["version"])
            .build();
        line.append(&said);
        line.append(&button);
        gtk::ListBoxRow::builder().activatable(false).focusable(false).child(&line).build()
    }

    fn press(&self, button: &gtk::Button, shown: &Shown) {
        let Some(window) = self.window.upgrade() else { return };
        // Until it's done, or can't be.
        button.set_sensitive(false);
        let weak = button.downgrade();
        let failed = move || weak.upgrade().iter().for_each(|button| button.set_sensitive(true));
        let v = shown.version.clone();
        match &shown.does {
            Does::Restore => edit::restore_rules(&window, v, failed),
            Does::Copy(name) => edit::copy_version(&window, v, name.clone(), false, failed),
            Does::BringBack(name) => edit::copy_version(&window, v, name.clone(), true, failed),
        }
    }
}
