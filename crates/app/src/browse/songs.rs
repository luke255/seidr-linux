//! The songs of a page: their rows, the one that's playing, what pressing one does, and their menu.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
};

use gtk::{gio, glib, prelude::*};
use seidr_core::{picture_card::Card, route::Route, server::model::Song, sync::DownloadState};
use seidr_engine::listening::Listener;
use seidr_i18n::tr;

use super::{
    Held, follow,
    line::{self, Line},
    pictures::Size,
    play, sonic,
};
use crate::{
    accounts::picture,
    backend, downloads, edit, listening, picture_card, reports,
    state::Kind,
    together,
    widgets::{
        item::Item,
        list::{Activate, MenuFor},
        swipe::{Dragged, Swiped},
    },
    window::Window,
};

pub struct Songs {
    /// Lists of [`Item`]s, one for each heading.
    pub parts: gio::ListStore,
    window: glib::WeakRef<Window>,
    songs: RefCell<Vec<Song>>,
    /// Where each row's song is, by its key.
    places: RefCell<HashMap<String, usize>>,
    from: RefCell<play::From>,
    going: RefCell<Vec<(glib::Object, glib::SignalHandlerId)>>,
    downloads: RefCell<Option<Held>>,
    /// Whoever else is playing one of them.
    listeners: RefCell<Vec<Listener>>,
    /// Takes the row with this key out of the playlist, if that can be done.
    removes: RefCell<Option<Removes>>,
    /// They're being put in another order: pressing, swiping and dragging one does nothing.
    pub moving: Cell<bool>,
}

type Removes = Rc<dyn Fn(&str)>;

impl Drop for Songs {
    fn drop(&mut self) {
        for (of, handler) in self.going.take() {
            of.disconnect(handler);
        }
    }
}

/// The songs' keys: the id, and which time it is for one that's there more than once. Taking one out leaves the others'.
pub fn keys(songs: &[Song]) -> Vec<String> {
    let mut times = HashMap::<&str, usize>::new();
    let key = |id| {
        let n = times.entry(id).or_default();
        *n += 1;
        if *n == 1 { id.to_owned() } else { format!("{id}#{n}") }
    };
    songs.iter().map(|s| s.id.as_str()).map(key).collect()
}

impl Songs {
    pub fn new(window: &Window) -> Rc<Self> {
        let songs = Rc::new(Self {
            parts: gio::ListStore::new::<gio::ListModel>(),
            window: window.downgrade(),
            songs: RefCell::default(),
            places: RefCell::default(),
            from: RefCell::default(),
            going: RefCell::default(),
            downloads: RefCell::default(),
            listeners: RefCell::default(),
            removes: RefCell::default(),
            moving: Cell::default(),
        });
        songs.parts.append(&gio::ListStore::new::<Item>());
        let state = window.state();
        let playing = state.playing();
        let mark = |this: Weak<Self>| {
            move || {
                if let Some(this) = this.upgrade() {
                    this.mark();
                }
            }
        };
        let [song, online, joined] = [0; 3].map(|_| mark(Rc::downgrade(&songs)));
        let song = playing.connect_song_notify(move |_| song());
        let online = state.connect_online_notify(move |_| online());
        let joined = state.connect_in_anothers_notify(move |_| joined());
        songs.going.replace(vec![(playing.upcast(), song), (state.clone().upcast(), online), (state.upcast(), joined)]);
        if let Ok(engine) = backend::engine() {
            let changed = mark(Rc::downgrade(&songs));
            songs.downloads.replace(Some(follow(engine.downloads.watch(), move |_| changed())));
        }
        songs
    }

    /// The list with no headings, or the first of them.
    pub fn first(&self) -> gio::ListStore {
        self.parts.item(0).and_downcast().expect("there from the start")
    }

    pub fn is_empty(&self) -> bool {
        self.songs.borrow().is_empty()
    }

    /// Whether there are any, and all are so.
    pub fn all(&self, is: impl Fn(&Song) -> bool) -> bool {
        let songs = self.songs.borrow();
        !songs.is_empty() && songs.iter().all(is)
    }

    /// `songs` in the order they show, what each row says, and the headings with the place each starts at.
    pub fn show(&self, songs: Vec<Song>, lines: &[Line], headings: &[(usize, String)], from: play::From) {
        self.places.replace(lines.iter().enumerate().map(|(i, l)| (l.key.clone(), i)).collect());
        self.songs.replace(songs);
        self.from.replace(from);
        let parts = headings.len().max(1);
        while (self.parts.n_items() as usize) < parts {
            self.parts.append(&gio::ListStore::new::<Item>());
        }
        for i in 0..self.parts.n_items() as usize {
            let Some(store) = self.parts.item(i as u32).and_downcast::<gio::ListStore>() else { continue };
            let start = headings.get(i).map_or(if i == 0 { 0 } else { lines.len() }, |h| h.0);
            let end = headings.get(i + 1).map_or(lines.len(), |h| h.0);
            let mut part = lines[start.min(end)..end].to_vec();
            if let Some((_, heading)) = headings.get(i) {
                part.iter_mut().for_each(|line| line.heading.clone_from(heading));
            }
            line::refresh(&store, &part, Size::Row);
        }
        self.mark();
    }

    pub fn set_listeners(&self, listeners: &[Listener]) {
        if *self.listeners.borrow() != listeners {
            self.listeners.replace(listeners.to_vec());
            self.mark();
        }
    }

    /// Which one's playing, here or by somebody else, which are here, and which can be played.
    fn mark(&self) {
        let Some(state) = self.window.upgrade().map(|w| w.state()) else { return };
        // In somebody else's queue it isn't this computer that plays them.
        let (now, online) = (state.playing().song(), state.online() || state.in_anothers());
        let here = backend::engine().map(|e| e.downloads.shown()).unwrap_or_default();
        let (songs, places) = (self.songs.borrow(), self.places.borrow());
        let mut listeners = HashMap::<&str, Vec<Listener>>::new();
        let all = self.listeners.borrow();
        for l in all.iter() {
            listeners.entry(&l.song_id).or_default().push(l.clone());
        }
        for part in self.parts.iter::<glib::Object>().flatten().filter_map(|p| p.downcast::<gio::ListStore>().ok()) {
            for item in part.iter::<Item>().flatten() {
                let Some(song) = places.get(&item.key()).and_then(|i| songs.get(*i)) else { continue };
                let playing = !now.is_empty() && song.id == now;
                if item.playing() != playing {
                    item.set_playing(playing);
                }
                let others =
                    listeners.get(song.id.as_str()).map(|l| listening::users(l).join("\n")).unwrap_or_default();
                if item.listeners() != others {
                    item.set_listeners(others);
                }
                let state = here.songs.get(&song.id).map(|h| h.state);
                item.put_badge(state.map(downloads::badge));
                let available = !song.locked && (online || state == Some(DownloadState::Done));
                if item.available() != available {
                    item.set_available(available);
                }
            }
        }
    }

    /// For a row that's swiped.
    pub fn swiped(self: &Rc<Self>) -> Swiped {
        let this = Rc::downgrade(self);
        Rc::new(move |item| {
            let Some(this) = this.upgrade().filter(|this| !this.moving.get()) else { return };
            if let Some((song, window)) = this.song(item).zip(this.window.upgrade()) {
                play::queue(&window, &song);
            }
        })
    }

    pub fn song(&self, item: &Item) -> Option<Song> {
        let place = self.places.borrow().get(&item.key()).copied()?;
        self.songs.borrow().get(place).cloned()
    }

    pub fn activate(self: &Rc<Self>) -> Activate {
        let this = Rc::downgrade(self);
        Box::new(move |item| {
            let Some(this) = this.upgrade().filter(|this| !this.moving.get()) else { return };
            let place = this.places.borrow().get(&item.key()).copied();
            if let Some(place) = place {
                this.play_at(place);
            }
        })
    }

    /// All of them, from the one there.
    pub fn play_at(&self, place: usize) {
        if let Some(window) = self.window.upgrade() {
            play::from_here(&window, &self.songs.borrow(), place, self.from.borrow().clone());
        }
    }

    pub fn play_all(&self, shuffle: bool) {
        if let Some(window) = self.window.upgrade() {
            play::all(&window, &self.songs.borrow(), shuffle, self.from.borrow().clone());
        }
    }

    /// The menu, and what its entries do, which `within` (the list, or what's around it) answers to.
    pub fn menu(self: &Rc<Self>, within: &impl IsA<gtk::Widget>) -> MenuFor {
        let this = Rc::downgrade(self);
        let find = move |key: &str| {
            let this = this.upgrade()?;
            let place = this.places.borrow().get(key).copied()?;
            this.songs.borrow().get(place).cloned()
        };
        if let Some(window) = self.window.upgrade() {
            answer_menu(within, &window, find);
        }
        let (actions, this) = (gio::SimpleActionGroup::new(), Rc::downgrade(self));
        let remove = gio::SimpleAction::new("remove", Some(glib::VariantTy::STRING));
        remove.connect_activate(move |_, key| {
            if let Some((this, key)) = this.upgrade().zip(key.and_then(|k| k.str())) {
                this.remove(key);
            }
        });
        actions.add_action(&remove);
        within.insert_action_group("row", Some(&actions));
        let this = Rc::downgrade(self);
        Rc::new(move |item| {
            let this = this.upgrade()?;
            let song = this.song(item).filter(|s| !s.locked)?;
            let menu = gio::Menu::new();
            menu.append_section(Some(&song.title), &entries(&this.window.upgrade()?, &song, &item.key()));
            if this.removes.borrow().is_some() && !this.moving.get() {
                let part = gio::Menu::new();
                let entry = gio::MenuItem::new(Some(tr!(playlist_remove_from_this)), None);
                entry.set_action_and_target_value(Some("row.remove"), Some(&item.key().to_variant()));
                part.append_item(&entry);
                menu.append_section(None, &part);
            }
            reports::end(&menu, &song.id, &item.key());
            Some(menu)
        })
    }

    /// `f` takes a row out, or None: it isn't theirs to take from.
    pub fn on_remove(&self, f: Option<Removes>) {
        self.removes.replace(f);
    }

    fn remove(&self, key: &str) {
        let removes = self.removes.borrow().clone().filter(|_| !self.moving.get());
        if let Some(removes) = removes {
            removes(key);
        }
    }

    /// For the Delete key.
    pub fn deleted(self: &Rc<Self>) -> Swiped {
        let this = Rc::downgrade(self);
        Rc::new(move |item| {
            if let Some(this) = this.upgrade() {
                this.remove(&item.key());
            }
        })
    }

    /// For a row that's dragged.
    pub fn dragged(self: &Rc<Self>) -> Dragged {
        let this = Rc::downgrade(self);
        Rc::new(move |item| {
            let this = this.upgrade().filter(|this| !this.moving.get())?;
            this.song(item).filter(|s| !s.locked)
        })
    }
}

type Does = Box<dyn Fn(&Window, &Song)>;

/// `within` does what [`entries`] asks. `find` gives a song by the key it was made with.
pub fn answer_menu(within: &impl IsA<gtk::Widget>, window: &Window, find: impl Fn(&str) -> Option<Song> + 'static) {
    let actions = gio::SimpleActionGroup::new();
    let find = Rc::new(find);
    let on = |name: &str, f: Does| {
        let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
        let (window, find) = (window.downgrade(), find.clone());
        action.connect_activate(move |_, key| {
            let song = key.and_then(|k| find(k.str()?));
            if let Some((song, window)) = song.zip(window.upgrade()) {
                f(&window, &song);
            }
        });
        actions.add_action(&action);
    };
    on("love", Box::new(love));
    on("add", Box::new(edit::add_to_playlist));
    on("queue", Box::new(play::queue));
    on("radio", Box::new(sonic::radio));
    on("journey", Box::new(sonic::choose));
    on("picture", Box::new(|window, song| picture_card::share(window, Card::song(song))));
    for (name, kind) in reports::actions() {
        on(&name, Box::new(move |window, song| reports::toggle(window, kind, &song.id)));
    }
    within.insert_action_group("song", Some(&actions));
}

/// What can be done with a song, wherever it is.
pub fn entries(window: &Window, song: &Song, key: &str) -> gio::Menu {
    let part = gio::Menu::new();
    let add = |label: &str, action: &str, target: &str| {
        let entry = gio::MenuItem::new(Some(label), None);
        entry.set_action_and_target_value(Some(action), Some(&target.to_variant()));
        part.append_item(&entry);
    };
    if window.state().kind() != Some(Kind::Guest) {
        add(if is_loved(&song.id) { tr!(menu_unlove) } else { tr!(menu_love) }, "song.love", key);
        add(tr!(menu_add_to_playlist), "song.add", key);
    }
    add(tr!(menu_add_to_queue), "song.queue", key);
    // A kid in somebody's queue can only add songs to it.
    if window.state().online() && !together::only_adds() && backend::engine().is_ok_and(|e| e.library.can_sound()) {
        add(tr!(menu_song_radio), "song.radio", key);
        add(tr!(menu_journey), "song.journey", key);
    }
    if let Some(id) = &song.album_id {
        add(tr!(menu_go_to_album), "nav.open", &Route::Album(id.clone()).to_string());
    }
    if let Some(id) = &song.artist_id {
        add(tr!(menu_go_to_artist), "nav.open", &Route::Artist(id.clone()).to_string());
    }
    add(tr!(menu_share_picture), "song.picture", key);
    if let Some(entry) = picture::entry(window, song.cover_art.as_deref()) {
        part.append_item(&entry);
    }
    part
}

pub fn is_loved(song: &str) -> bool {
    backend::engine().is_ok_and(|e| e.library.loved().borrow().songs.contains(song))
}

fn love(window: &Window, song: &Song) {
    toggle_love(window, &song.id);
}

/// Loves it, or not any more, and says how that went. It goes back by itself if the server says no.
pub fn toggle_love(window: &Window, song: &str) {
    let Ok(engine) = backend::engine() else { return };
    let (library, id, on) = (engine.library.clone(), song.to_owned(), !is_loved(song));
    let done = engine.spawn(async move { library.set_loved(&id, on).await });
    let window = window.downgrade();
    glib::spawn_future_local(async move {
        let done = done.await;
        if let Some(window) = window.upgrade() {
            window.toasts().say(match done {
                Ok(()) if on => tr!(common_loved),
                Ok(()) => tr!(common_unloved),
                Err(_) => tr!(common_cant_reach_server),
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_songs_key_is_its_own_though_its_there_twice() {
        let songs = |ids: &str| ids.chars().map(|c| Song { id: c.into(), ..Song::default() }).collect::<Vec<_>>();
        assert_eq!(keys(&songs("abab")), ["a", "b", "a#2", "b#2"]);
        assert_eq!(keys(&songs("bab")), ["b", "a", "b#2"]);
    }
}
