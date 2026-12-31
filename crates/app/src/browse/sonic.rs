//! Song radio, and journeys from one song to another. Which songs, and in what order, is the server's to say.

use std::{cell::RefCell, rc::Rc, time::Duration};

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::server::{Error, model::Song};
use seidr_i18n::tr;

use super::{
    Held, go,
    line::{self, Line},
    pictures::Size,
    play::{self, From},
    songs,
};
use crate::{
    backend,
    widgets::{
        item::Item,
        list::{self, ListOptions},
    },
    window::Window,
};

thread_local! {
    /// What's being asked for. A second one takes the first's place.
    static FINDING: RefCell<Option<Held>> = const { RefCell::new(None) };
}

/// The song, then the ones the server says sound like it.
pub fn radio(window: &Window, song: &Song) {
    let Ok(engine) = backend::engine() else { return };
    let (library, from) = (engine.library.clone(), song.clone());
    let asked = engine.spawn(async move { library.song_radio(&from).await });
    start(window, tr!(menu_radio_of, title = &song.title), tr!(menu_radio_none), asked);
}

fn journey(window: &Window, from: &Song, to: &Song) {
    let Ok(engine) = backend::engine() else { return };
    let (library, ends) = (engine.library.clone(), (from.id.clone(), to.id.clone()));
    let asked = engine.spawn(async move { library.journey(&ends.0, &ends.1).await });
    start(window, format!("{} → {}", from.title, to.title), tr!(menu_journey_none), asked);
}

/// In the server's own order, so with shuffle off.
fn start(
    window: &Window,
    name: String,
    none: &'static str,
    asked: impl Future<Output = Result<Vec<Song>, Error>> + 'static,
) {
    let window = window.downgrade();
    let held = go(async move {
        let found = asked.await;
        let Some(window) = window.upgrade() else { return };
        match found {
            Ok(songs) if songs.is_empty() => window.toasts().say(none),
            Ok(songs) => play::in_order(&songs, From { name, ..From::default() }),
            Err(_) => window.toasts().say(tr!(common_cant_reach_server)),
        }
    });
    FINDING.with(|f| f.replace(Some(held)));
}

/// Asks which song a journey from this one should end with.
pub fn choose(window: &Window, from: &Song) {
    let store = gio::ListStore::new::<Item>();
    let entry = gtk::SearchEntry::builder().placeholder_text(tr!(menu_journey_hint)).hexpand(true).build();
    let dialog = adw::Dialog::builder()
        .title(tr!(menu_journey_title))
        .content_width(420)
        .content_height(560)
        .focus_widget(&entry)
        .build();
    let found: Rc<RefCell<Vec<Song>>> = Rc::default();
    let (weak, start, songs) = (window.downgrade(), from.clone(), found.clone());
    let chosen = Rc::new(glib::clone!(
        #[weak]
        dialog,
        move |item: &Item| {
            let to = songs.borrow().iter().find(|s| s.id == item.key()).cloned();
            if let Some((window, to)) = weak.upgrade().zip(to) {
                dialog.close();
                journey(&window, &start, &to);
            }
        }
    ));
    let press = chosen.clone();
    let rows =
        list::rows(&store, ListOptions { activate: Some(Box::new(move |item| press(item))), ..ListOptions::default() });
    let about = gtk::Label::builder()
        .label(tr!(menu_journey_about, title = &from.title))
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .xalign(0.0)
        .build();
    // What came of looking, if that's nothing.
    let nothing = gtk::Label::builder()
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .visible(false)
        .margin_top(24)
        .margin_start(12)
        .margin_end(12)
        .css_classes(["dim-label"])
        .build();
    let looking: Rc<RefCell<Option<Held>>> = Rc::default();
    let own = from.id.clone();
    entry.connect_search_changed(glib::clone!(
        #[strong]
        looking,
        #[weak]
        store,
        #[weak]
        nothing,
        #[strong]
        found,
        move |entry| {
            let (query, own, found) = (entry.text().trim().to_owned(), own.clone(), found.clone());
            let show = move |songs: Vec<Song>, says: &str| {
                let lines: Vec<Line> =
                    songs.iter().zip(songs::keys(&songs)).map(|(s, key)| line::song(key, s, true)).collect();
                found.replace(songs);
                line::refresh(&store, &lines, Size::Row);
                nothing.set_label(says);
                nothing.set_visible(!says.is_empty());
            };
            // Dropping the last one stops it.
            looking.replace(None);
            let Ok(engine) = backend::engine() else { return };
            if query.is_empty() {
                show(vec![], "");
                return;
            }
            let (library, asks) = (engine.library.clone(), query.clone());
            looking.replace(Some(go(async move {
                glib::timeout_future(Duration::from_millis(150)).await;
                let asked = engine.spawn(async move { library.search(&asks).await }).await;
                match asked {
                    Err(_) => show(vec![], tr!(search_failed)),
                    Ok(result) => {
                        let mut songs = songs_once(result.song);
                        songs.retain(|s| s.id != own && !s.locked);
                        let says = if songs.is_empty() { tr!(search_no_results, query) } else { String::new() };
                        show(songs, &says);
                    }
                }
            })));
        }
    ));
    // Enter takes the first that was found.
    entry.connect_activate(glib::clone!(
        #[weak]
        store,
        move |_| {
            if let Some(item) = store.item(0).and_downcast::<Item>() {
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
    dialog.connect_closed(move |_| _ = looking.replace(None));

    let top = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_start(12)
        .margin_end(12)
        .margin_bottom(6)
        .build();
    top.append(&about);
    top.append(&entry);
    let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    list.append(&nothing);
    list.append(&rows);
    let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&list).build();
    let whole = adw::ToolbarView::builder().content(&scroller).build();
    whole.add_top_bar(&adw::HeaderBar::new());
    whole.add_top_bar(&adw::Clamp::builder().child(&top).build());
    dialog.set_child(Some(&whole));
    dialog.present(Some(window));
}

/// Each once, so a row's key is its song's id.
fn songs_once(songs: Vec<Song>) -> Vec<Song> {
    let mut seen = std::collections::HashSet::new();
    songs.into_iter().filter(|s| seen.insert(s.id.clone())).collect()
}
