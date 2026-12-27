//! Choosing which playlist a song goes in.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::{find, route::Route, server::model::Song};
use seidr_i18n::tr;

use super::{add, new_with, own_playlists};
use crate::{
    backend,
    browse::{
        follow,
        line::{self, Line},
        pictures::Size,
    },
    widgets::{
        item::Item,
        list::{self, ListOptions},
    },
    window::Window,
};

const NEW: &str = "new";

pub fn choose(window: &Window, song: &Song) {
    let Ok(engine) = backend::engine() else { return };
    let store = gio::ListStore::new::<Item>();
    let entry = gtk::SearchEntry::builder().placeholder_text(tr!(library_search_playlists)).hexpand(true).build();
    let dialog = adw::Dialog::builder()
        .title(tr!(menu_add_to_playlist))
        .content_width(420)
        .content_height(560)
        .focus_widget(&entry)
        .build();
    let (weak, song) = (window.downgrade(), song.id.clone());
    let chosen = glib::clone!(
        #[weak]
        dialog,
        move |item: &Item| {
            dialog.close();
            let Some(window) = weak.upgrade() else { return };
            match Route::parse(&item.key()) {
                Some(Route::Playlist(id)) => add(&window, &id, &item.title(), &song),
                _ => new_with(&window, song.clone()),
            }
        }
    );
    let chosen = Rc::new(chosen);
    let press = chosen.clone();
    let rows =
        list::rows(&store, ListOptions { activate: Some(Box::new(move |item| press(item))), ..ListOptions::default() });
    let show = Rc::new(glib::clone!(
        #[weak]
        window,
        #[weak]
        entry,
        #[weak]
        store,
        move || {
            let query = entry.text();
            let new = Line {
                key: NEW.into(),
                title: tr!(menu_new_playlist).into(),
                icon: "list-add-symbolic",
                ..Line::default()
            };
            let folders = backend::engine().map(|e| e.library.folders().borrow().clone()).unwrap_or_default();
            let own = own_playlists(&window);
            let own = own.iter().filter(|p| find::matches(&p.name, &query));
            // What's typed is for the names: New playlist stays, for when there's no such one.
            let lines: Vec<Line> = std::iter::once(new)
                .chain(own.map(|p| Line { opens: String::new(), ..line::playlist(p, false, &folders) }))
                .collect();
            line::refresh(&store, &lines, Size::Row);
        }
    ));
    let typed = show.clone();
    entry.connect_search_changed(move |_| typed());
    // Enter takes the first that matches.
    entry.connect_activate(glib::clone!(
        #[weak]
        store,
        move |entry| {
            let first = u32::from(!entry.text().trim().is_empty() && store.n_items() > 1);
            if let Some(item) = store.item(first).and_downcast::<Item>() {
                chosen(&item);
            }
        }
    ));
    // The box keeps Escape to itself.
    entry.connect_stop_search(glib::clone!(
        #[weak]
        dialog,
        move |_| _ = dialog.close()
    ));
    let held = follow(engine.library.playlists(), move |_| show());
    dialog.connect_closed(move |_| {
        let _ = &held;
    });
    let library = engine.library.clone();
    engine.spawn(async move { library.refresh_playlists().await }).detach();

    let search = adw::Clamp::builder().child(&entry).margin_start(12).margin_end(12).margin_bottom(6).build();
    let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&rows).build();
    let whole = adw::ToolbarView::builder().content(&scroller).build();
    whole.add_top_bar(&adw::HeaderBar::new());
    whole.add_top_bar(&search);
    dialog.set_child(Some(&whole));
    dialog.present(Some(window));
}
