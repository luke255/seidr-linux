//! An artist's page: their best known songs, then their albums.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::{
    load::{Load, Page as Which},
    server::{
        Error,
        model::{Album, Artist, Song},
    },
    star::Starrable,
    sync::DownloadState,
};
use seidr_i18n::tr;

use super::{
    Going, Held,
    collection::{self, play_button_like},
    follow, go,
    line::{self, Line},
    pictures::{self, Size},
    play::{self, From},
    songs::{self, Songs},
    star,
};
use crate::{
    backend,
    page::Page,
    state::Kind,
    widgets::{
        hero::Hero,
        item::Item,
        list::{self, ListOptions},
        shelf,
    },
    window::Window,
};

/// How many of the best known show until asked for more.
const FEW: usize = 5;

#[derive(Clone, Debug, PartialEq)]
struct Shown {
    artist: Artist,
    top: Vec<Song>,
}

struct ArtistPage {
    id: String,
    page: glib::WeakRef<Page>,
    window: glib::WeakRef<Window>,
    hero: Hero,
    popular: Rc<Songs>,
    all: Cell<bool>,
    more: gtk::Button,
    menu: gtk::MenuButton,
    around: gtk::Box,
    albums: [gio::ListStore; 3],
    similar: gio::ListStore,
    looking: RefCell<Option<Held>>,
    going: Going,
    shown: RefCell<Load<Shown>>,
    picture: RefCell<Option<(String, Held)>>,
    starred: RefCell<Option<Held>>,
    shuffling: RefCell<Option<Held>>,
}

pub fn artist(window: &Window, id: &str) -> Page {
    let page = Page::new(window, tr!(search_kind_artist));
    let hero = Hero::new();
    hero.cover.set_round(true);
    hero.kind.set_label(tr!(search_kind_artist));
    hero.cover.set_icon("avatar-default-symbolic");
    let popular = Songs::new(window);
    let menu = popular.menu(&page);
    let options = ListOptions {
        menu: Some(menu),
        swiped: Some(popular.swiped()),
        dragged: Some(popular.dragged()),
        activate: Some(popular.activate()),
        ..ListOptions::default()
    };
    let list = list::rows(&popular.first(), options);
    let title = gtk::Label::builder()
        .label(tr!(artist_popular))
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .css_classes(["title-3", "part-heading", "outside"])
        .accessible_role(gtk::AccessibleRole::Heading)
        .build();
    let more = gtk::Button::builder().css_classes(["flat", "more"]).halign(gtk::Align::Start).build();
    let around = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    around.append(&title);
    around.append(&list);
    around.append(&more);
    let top = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["items"]).build();
    top.append(&hero.widget);
    top.append(&around);
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    body.append(&adw::Clamp::builder().maximum_size(1000).tightening_threshold(1000).child(&top).build());
    let albums = [tr!(artist_albums), tr!(artist_singles), tr!(artist_appears_on)].map(|title| {
        let store = gio::ListStore::new::<Item>();
        body.append(&shelf::new(title, &store, None, None));
        store
    });
    let similar = gio::ListStore::new::<Item>();
    body.append(&shelf::new(tr!(artist_similar), &similar, None, None));
    let menu = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text(tr!(common_more))
        .visible(false)
        .build();
    page.add_button(&menu);
    page.set_body(&body);
    page.title_is(&hero.title);

    let this = Rc::new(ArtistPage {
        id: id.to_owned(),
        page: page.downgrade(),
        window: window.downgrade(),
        hero,
        popular,
        all: Cell::new(false),
        more,
        menu,
        around,
        albums,
        similar,
        looking: RefCell::default(),
        going: Going::default(),
        shown: RefCell::new(Load::Loading),
        picture: RefCell::default(),
        starred: RefCell::default(),
        shuffling: RefCell::default(),
    });
    // Their own: with no best known songs, everything they made has to be fetched first.
    let shuffle = play_button_like(true, true);
    let weak = Rc::downgrade(&this);
    shuffle.connect_clicked(move |_| {
        if let Some(this) = weak.upgrade() {
            this.shuffle();
        }
    });
    this.hero.buttons.append(&shuffle);
    page.set_main(&shuffle);
    let weak = Rc::downgrade(&this);
    this.more.connect_clicked(move |_| {
        if let Some(this) = weak.upgrade() {
            this.all.set(!this.all.get());
            this.list();
        }
    });
    if let Ok(engine) = backend::engine() {
        let weak = Rc::downgrade(&this);
        this.going.keep(follow(engine.downloads.watch(), move |_| {
            if let Some(this) = weak.upgrade() {
                this.mark();
            }
        }));
    }
    this.look_for_similar();
    collection::keep_fresh(&page, &this, |this| &this.going, Which::Other, None, load);
    page
}

fn load(this: &Rc<ArtistPage>, quiet: bool) {
    let (Ok(engine), Some(page)) = (backend::engine(), this.page.upgrade()) else { return };
    page.set_refreshing(!quiet && this.shown.borrow().ready().is_some());
    let (library, id) = (engine.library.clone(), this.id.clone());
    let asked = engine.spawn(async move {
        let artist = library.artist(&id).await?.into_inner();
        let top = library.top_songs(&artist.name).await;
        Ok(Shown { artist, top })
    });
    let weak = Rc::downgrade(this);
    this.going.load(async move {
        let got = asked.await;
        if let Some(this) = weak.upgrade() {
            this.show(got, quiet);
        }
    });
}

/// Albums, singles and EPs, and what they're only on, each the newest first.
fn parts(albums: &[Album]) -> [Vec<Album>; 3] {
    let is = |a: &Album, kind: &str| a.release_types.iter().any(|t| t.eq_ignore_ascii_case(kind));
    let mut sorted = albums.to_vec();
    sorted.sort_by_key(|a| std::cmp::Reverse(a.year.unwrap_or(0)));
    let mut parts = [vec![], vec![], vec![]];
    for a in sorted {
        let which = if is(&a, "single") || is(&a, "ep") {
            1
        } else if a.is_compilation || is(&a, "compilation") {
            2
        } else {
            0
        };
        parts[which].push(a);
    }
    parts
}

impl ArtistPage {
    /// They come after the page, as the server may have to ask elsewhere.
    fn look_for_similar(self: &Rc<Self>) {
        let Ok(engine) = backend::engine() else { return };
        let (library, id) = (engine.library.clone(), self.id.clone());
        let asked = engine.spawn(async move { library.similar_artists(&id).await });
        let weak = Rc::downgrade(self);
        self.looking.replace(Some(go(async move {
            let found = asked.await;
            if let Some(this) = weak.upgrade() {
                let lines: Vec<Line> = found.iter().map(|a| line::artist(a, String::new())).collect();
                line::refresh(&this.similar, &lines, Size::Card);
            }
        })));
    }

    fn show(&self, got: Result<Shown, Error>, quiet: bool) {
        let Some(page) = self.page.upgrade() else { return };
        page.set_refreshing(false);
        let before = self.shown.replace(Load::Loading);
        let now = before.clone().reloaded(got, quiet);
        let (changed, failed) = (now.ready() != before.ready(), matches!(now, Load::Failed(_)));
        if let Load::Failed(why) = &now {
            page.loader().failed(why);
        }
        self.shown.replace(now);
        if !failed {
            if changed {
                self.fill();
            }
            page.loader().ready();
        }
    }

    /// Whether every album's songs are all here, whoever asked for them.
    fn mark(&self) {
        let (shown, Ok(engine)) = (self.shown.borrow(), backend::engine()) else { return };
        let Some(Shown { artist, .. }) = shown.ready() else { return };
        let here = engine.downloads.shown();
        let mut done = std::collections::HashMap::<&str, u32>::new();
        for song in here.songs.values().filter(|h| h.state == DownloadState::Done) {
            *done.entry(song.album.as_deref().unwrap_or_default()).or_default() += 1;
        }
        let whole = |a: &Album| a.song_count > 0 && done.get(a.id.as_str()).is_some_and(|n| *n >= a.song_count);
        self.hero.here.set_visible(!artist.album.is_empty() && artist.album.iter().all(whole));
    }

    fn fill(&self) {
        let shown = self.shown.borrow();
        let (Some(Shown { artist, .. }), Some(page)) = (shown.ready(), self.page.upgrade()) else { return };
        page.set_title(&artist.name);
        self.hero.title.set_label(&artist.name);
        let songs: u32 = artist.album.iter().map(|a| a.song_count).sum();
        let albums = tr!(library_albums, count = artist.album.len());
        let songs = if songs > 0 { line::songs(songs as usize) } else { String::new() };
        self.hero.about.set_label(&line::dotted([albums.as_str(), &songs]));
        let window = self.window.upgrade();
        let entry = window.and_then(|w| crate::accounts::picture::entry(&w, artist.cover_art.as_deref()));
        self.menu.set_visible(entry.is_some());
        if let Some(entry) = entry {
            let menu = gio::Menu::new();
            menu.append_item(&entry);
            self.menu.set_menu_model(Some(&menu));
        }
        if let Some(id) = &artist.cover_art
            && self.picture.borrow().as_ref().is_none_or(|p| p.0 != *id)
        {
            let held = pictures::fill(&self.hero.cover, std::slice::from_ref(id), Size::Page);
            self.picture.replace(Some((id.clone(), held)));
        }
        let window = self.window.upgrade();
        if let Some(window) =
            window.filter(|w| self.starred.borrow().is_none() && w.state().kind() != Some(Kind::Guest))
        {
            let bare = Artist { album: vec![], ..artist.clone() };
            if let Some((button, held)) = star::button(&window, Starrable::Artist(bare)) {
                page.add_button(&button);
                self.starred.replace(Some(held));
            }
        }
        for (store, albums) in self.albums.iter().zip(parts(&artist.album)) {
            let lines: Vec<Line> = albums.iter().map(|a| line::album(a, line::year(a))).collect();
            line::refresh(store, &lines, Size::Card);
        }
        drop(shown);
        self.list();
        self.mark();
    }

    fn list(&self) {
        let shown = self.shown.borrow();
        let Some(Shown { artist, top }) = shown.ready() else { return };
        self.around.set_visible(!top.is_empty());
        self.more.set_visible(top.len() > FEW);
        self.more.set_label(if self.all.get() { tr!(artist_show_less) } else { tr!(artist_show_all) });
        let keys = songs::keys(top);
        let line = |(i, (s, key)): (usize, (&Song, String))| {
            // Whose they are goes without saying.
            let subtitle = s.album.clone().unwrap_or_default();
            Line { subtitle, number: i as u32 + 1, ..line::song(key, s, true) }
        };
        let many = if self.all.get() { top.len() } else { FEW };
        let lines: Vec<Line> = top.iter().zip(keys).enumerate().take(many).map(line).collect();
        let from = From { name: artist.name.clone(), ..From::default() };
        self.popular.show(top.clone(), &lines, &[], from);
    }

    fn shuffle(self: &Rc<Self>) {
        if !self.popular.is_empty() {
            self.popular.play_all(true);
            return;
        }
        let (shown, Ok(engine)) = (self.shown.borrow(), backend::engine()) else { return };
        let Some(Shown { artist, .. }) = shown.ready() else { return };
        let library = engine.library.clone();
        let albums: Vec<String> = parts(&artist.album).concat().into_iter().map(|a| a.id).collect();
        let asked = engine.spawn(async move {
            let mut songs = vec![];
            for id in albums {
                // One that can't be had is done without.
                if let Ok(album) = library.album(&id).await {
                    songs.extend(album.into_inner().song);
                }
            }
            songs
        });
        let (weak, from) = (Rc::downgrade(self), From { name: artist.name.clone(), ..From::default() });
        self.shuffling.replace(Some(go(async move {
            let songs = asked.await;
            let Some(window) = weak.upgrade().and_then(|this| this.window.upgrade()) else { return };
            if songs.is_empty() {
                window.toasts().say(tr!(artist_load_failed));
            } else {
                play::all(&window, &songs, true, from);
            }
        })));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn albums_go_by_kind_and_the_newest_is_first() {
        let album = |id: &str, year, kind: &str, compilation| Album {
            id: id.into(),
            year: Some(year),
            release_types: vec![kind.into()],
            is_compilation: compilation,
            ..Album::default()
        };
        let all = [
            album("old", 1990, "Album", false),
            album("ep", 2001, "EP", false),
            album("best", 2002, "Compilation", false),
            album("new", 2020, "", false),
            album("both", 2003, "single", true),
            album("various", 1999, "", true),
        ];
        let ids = parts(&all).map(|p| p.iter().map(|a| a.id.clone()).collect::<Vec<_>>().join(" "));
        assert_eq!(ids, ["new old", "both ep", "best various"]);
    }
}
