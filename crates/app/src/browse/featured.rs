//! Home's Featured section, and what a playlist's page offers about it: the part of the year it's for, featuring it for a
//! week, and hiding it. What's in it, and why, is `core::featured`'s.

use std::{cell::RefCell, rc::Rc};

use adw::prelude::*;
use gtk::{gio, glib};
use jiff::{ToSpan, ZonedDateTime, civil::Date};
use seidr_core::{
    featured::{All, Featured, Reader, Season, items},
    route::Route,
    server::model::Playlist,
};
use seidr_i18n::tr;

use super::{
    line::{self, Line},
    news,
    pictures::Size,
};
use crate::{
    backend,
    state::Kind,
    widgets::{
        card::Card,
        item::Item,
        list::{self, MenuFor},
        shelf,
    },
    window::Window,
    wrapped,
};

/// The playlist whose story hasn't played: its card's the invitation to it.
const BANNER: &str = "banner:";
const NEWS: &str = "news";

/// What there is for whoever's in use, now. `admin`: they look after the server.
pub fn now(window: &Window, admin: bool) -> Vec<Featured> {
    let Ok(engine) = backend::engine() else { return vec![] };
    let library = &engine.library;
    let kind = window.state().kind();
    let guest = kind.is_none_or(|k| k == Kind::Guest);
    let (now, today) = (ZonedDateTime::now().timestamp().as_millisecond(), ZonedDateTime::now().date());
    let reader = Reader { admin, kid: kind == Some(Kind::Kid), guest, since: engine.prefs.first_version() };
    let news: Vec<&str> = news::ALL.iter().filter(|a| a.audience.includes(&reader, today)).map(|a| a.id).collect();
    let (features, watched) = (library.features().borrow().clone(), engine.synced.watched());
    let wrapped = if guest { Default::default() } else { library.wrapped().borrow().clone() };
    let playlists = library.playlists().borrow().clone().unwrap_or_default();
    let all = All {
        playlists: &playlists,
        said: &features.said,
        hidden: &features.hidden,
        wrapped: &wrapped,
        played: &|year| watched.contains(&year.into()),
        news: &news,
    };
    items(&all, today, now)
}

/// Whether the server's been asked if they're its admin, for the news only they get. Not without any.
pub fn asks_admin(window: &Window) -> bool {
    window.state().kind() == Some(Kind::GrownUp) && news::ALL.iter().any(|a| a.audience.admins)
}

/// The section's row.
pub struct Row {
    pub widget: gtk::Box,
    pub store: gio::ListStore,
    /// What's in it, by the keys of its cards.
    shown: RefCell<Vec<(String, Featured)>>,
}

impl Row {
    pub fn new(window: &Window) -> Rc<Self> {
        let store = gio::ListStore::new::<Item>();
        Rc::new_cyclic(|weak: &std::rc::Weak<Self>| {
            let of = {
                let weak = weak.clone();
                move |key: &str| {
                    let this = weak.upgrade()?;
                    let shown = this.shown.borrow();
                    shown.iter().find(|(k, _)| k == key).map(|(_, f)| f.clone())
                }
            };
            // The guest account keeps nothing.
            let on = window.downgrade();
            let menu: MenuFor = Rc::new(move |item| {
                on.upgrade().filter(|w| w.state().kind() != Some(Kind::Guest))?;
                let menu = gio::Menu::new();
                let hide = gio::MenuItem::new(Some(tr!(featured_hide)), None);
                hide.set_action_and_target_value(Some("featured.hide"), Some(&item.key().to_variant()));
                menu.append_item(&hide);
                Some(menu)
            });
            let view = shelf::view(&store, &cards(&menu));
            let (on, news) = (window.downgrade(), of.clone());
            view.connect_activate(move |view, position| {
                let Some(item) = view.model().and_then(|m| m.item(position)).and_downcast::<Item>() else { return };
                match (news(&item.key()), on.upgrade()) {
                    (Some(f @ Featured::News(_)), Some(window)) => read(&window, &f),
                    _ => list::activate(view, &item, None),
                }
            });
            let widget = shelf::around(tr!(home_featured), &view, &store, None);
            let actions = gio::SimpleActionGroup::new();
            let action = gio::SimpleAction::new("hide", Some(glib::VariantTy::STRING));
            let on = window.downgrade();
            action.connect_activate(move |_, key| {
                let f = key.and_then(|k| k.str()).and_then(&of);
                if let (Some(f), Some(window)) = (f, on.upgrade()) {
                    hide(&window, f.hides());
                }
            });
            actions.add_action(&action);
            widget.insert_action_group("featured", Some(&actions));
            Self { widget, store: store.clone(), shown: RefCell::default() }
        })
    }

    pub fn show(&self, all: Vec<Featured>) {
        let Ok(engine) = backend::engine() else { return };
        let library = &engine.library;
        let folders = library.folders().borrow().clone();
        let line = |f: &Featured| match f {
            Featured::Year { wrapped, banner: true } => Line {
                key: format!("{BANNER}{}", wrapped.playlist.id),
                title: wrapped.playlist.name.clone(),
                opens: Route::Playlist(wrapped.playlist.id.clone()).to_string(),
                ..Line::default()
            },
            Featured::Year { wrapped, .. } => line::playlist(&wrapped.playlist, false, &folders),
            Featured::News(ids) => {
                let subtitle = match news::of(ids)[..] {
                    [one] => (one.title)().to_owned(),
                    _ => ids.len().to_string(),
                };
                let (key, title) = (NEWS.to_owned(), tr!(news_title).to_owned());
                Line { key, title, subtitle, icon: "seidr-megaphone-symbolic", sign: true, ..Line::default() }
            }
            Featured::Playlist { playlist: p, .. } => line::playlist(p, library.is_others(p), &folders),
        };
        let lines: Vec<Line> = all.iter().map(line).collect();
        self.shown.replace(lines.iter().map(|l| l.key.clone()).zip(all).collect());
        line::refresh(&self.store, &lines, Size::Card);
    }
}

/// Cards, and the invitation, which is two wide.
fn cards(menu: &MenuFor) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    let menu = menu.clone();
    factory.connect_bind(move |_, cell| {
        let Some(cell) = cell.downcast_ref::<gtk::ListItem>() else { return };
        let Some(item) = cell.item().and_downcast::<Item>() else { return };
        cell.set_selectable(false);
        let year = item.key().strip_prefix(BANNER).and_then(wrapped::year_of);
        let Some(year) = year else {
            let card = Card::new(Some(menu.clone()), true);
            card.set_item(Some(&item));
            cell.set_child(Some(&card));
            return card.name(cell);
        };
        let banner = wrapped::banner::banner(year, &item.title());
        list::add_pointer_menu(&banner, menu.clone(), {
            let item = item.clone();
            move |_| Some(item.clone())
        });
        cell.set_accessible_label(&item.title());
        cell.set_accessible_description(tr!(wrapped_year_in_music));
        cell.set_child(Some(&banner));
    });
    factory.connect_unbind(|_, cell| {
        let Some(cell) = cell.downcast_ref::<gtk::ListItem>() else { return };
        if let Some(card) = cell.child().and_downcast::<Card>() {
            card.set_item(None);
        }
        cell.set_child(gtk::Widget::NONE);
    });
    factory
}

fn read(window: &Window, f: &Featured) {
    let Featured::News(ids) = f else { return };
    let hides = f.hides();
    news::show(window, &news::of(ids), move || {
        if let Ok(engine) = backend::engine() {
            engine.synced.hide(&hides, true);
        }
    });
}

/// Takes `hides` out of Featured, with a way back.
pub fn hide(window: &Window, hides: Vec<String>) {
    let Ok(engine) = backend::engine() else { return };
    engine.synced.hide(&hides, true);
    window.toasts().say_with_undo(tr!(featured_hidden), move || {
        if let Ok(engine) = backend::engine() {
            engine.synced.hide(&hides, false);
        }
    });
}

/// The season `p`'s owner gave it.
pub fn season(p: &Playlist) -> Option<Season> {
    backend::engine().ok()?.library.features().borrow().said.season(p)
}

/// Whether `p`'s owner has it in everyone's Featured now.
pub fn in_week(p: &Playlist) -> bool {
    let now = ZonedDateTime::now().timestamp().as_millisecond();
    backend::engine().is_ok_and(|e| e.library.features().borrow().said.until(p, now).is_some())
}

/// The last day of a week from now, "4 January".
pub fn week_ends() -> String {
    let today = ZonedDateTime::now().date();
    wrapped::dates::day(today.checked_add(7.days()).unwrap_or(today))
}

/// In a year with a 29 February.
fn day_of((month, day): (i8, i8)) -> Date {
    Date::new(2024, month, day).unwrap_or_default()
}

/// "25 November – 25 December".
pub fn season_text(s: Season) -> String {
    let day = |d| wrapped::dates::day(day_of(d));
    if s.from == s.to { day(s.from) } else { format!("{} – {}", day(s.from), day(s.to)) }
}

/// Asks which part of the year a playlist is for.
pub fn ask_season(window: &Window, playlist: &str) {
    let Ok(engine) = backend::engine() else { return };
    let Some(p) = engine.library.listed(playlist) else { return };
    let (was, today) = (season(&p), ZonedDateTime::now().date());
    let today = (today.month(), today.day());
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let (from, from_day) = day_row(tr!(season_from), was.map_or(today, |s| s.from));
    let (to, to_day) = day_row(tr!(season_to), was.map_or(today, |s| s.to));
    list.append(&from);
    list.append(&to);
    let dialog = adw::AlertDialog::builder()
        .heading(tr!(season_title))
        .body(tr!(season_about))
        .extra_child(&list)
        .default_response("save")
        .close_response("cancel")
        .build();
    dialog.add_response("cancel", tr!(common_cancel));
    if was.is_some() {
        dialog.add_response("none", tr!(season_none));
    }
    dialog.add_response("save", tr!(playlist_save));
    dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    let id = p.id.clone();
    dialog.connect_response(None, move |_, answer| {
        let season = match answer {
            "save" => Some(Season { from: from_day(), to: to_day() }),
            "none" => None,
            _ => return,
        };
        if let Ok(engine) = backend::engine() {
            engine.synced.set_season(&id, season);
        }
    });
    dialog.present(Some(window));
}

/// A day of the year, and what it says now. Pressed, it has a calendar, whose year doesn't matter.
fn day_row(title: &str, now: (i8, i8)) -> (adw::ActionRow, impl Fn() -> (i8, i8) + 'static) {
    let chosen = Rc::new(std::cell::Cell::new(now));
    let row = adw::ActionRow::builder().title(title).subtitle(wrapped::dates::day(day_of(now))).build();
    row.add_css_class("property");
    let calendar = gtk::Calendar::new();
    let year = ZonedDateTime::now().date().year();
    // This year may not have its 29 February.
    let at = Date::new(year, now.0, now.1).unwrap_or(day_of(now));
    if let Ok(at) = glib::DateTime::from_local(at.year().into(), at.month().into(), at.day().into(), 12, 0, 0.0) {
        calendar.set_date(&at);
    }
    let popover = gtk::Popover::builder().child(&calendar).build();
    let picked = chosen.clone();
    calendar.connect_day_selected(glib::clone!(
        #[weak]
        row,
        move |calendar| {
            let (_, month, day) = calendar.date().ymd();
            let day = (month as i8, day as i8);
            picked.set(day);
            row.set_subtitle(&wrapped::dates::day(day_of(day)));
        }
    ));
    let button = gtk::MenuButton::builder()
        .icon_name("x-office-calendar-symbolic")
        .tooltip_text(title)
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .popover(&popover)
        .build();
    row.add_suffix(&button);
    row.set_activatable_widget(Some(&button));
    (row, move || chosen.get())
}
