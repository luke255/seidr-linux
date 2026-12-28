//! Library: every playlist, artist and album, in the order chosen, as a list or a grid.

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    rc::Rc,
    sync::Arc,
};

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::{
    find,
    load::{Load, Page as Which},
    route::{Route, Tab},
    server::{
        Error,
        model::{Album, Artist, Playlist},
    },
    sort::{AlbumSort, ArtistSort, Listed, PlaylistSort, artist_plays},
    stock::Stock,
    sync::SourceType,
    wrapped::{FOLDER, folder, last_played},
};
use seidr_engine::{bus::SyncAsk, choices::Chosen};
use seidr_i18n::tr;

use super::{
    Going, a_to_z, collection, follow,
    line::{self, Line},
    orders::Orders,
    pictures::Size,
};
use crate::{
    backend, downloads, edit,
    page::Page,
    screens,
    state::Kind,
    widgets::{
        item::Item,
        list::{self, ListOptions},
        loader::Loader,
        swipe::Dropped,
        switcher,
    },
    window::Window,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Playlists,
    Artists,
    Albums,
}

impl Part {
    const ALL: [Self; 3] = [Self::Playlists, Self::Artists, Self::Albums];

    fn name(self) -> &'static str {
        match self {
            Self::Playlists => "playlists",
            Self::Artists => "artists",
            Self::Albums => "albums",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Playlists => tr!(library_tab_playlists),
            Self::Artists => tr!(library_tab_artists),
            Self::Albums => tr!(library_tab_albums),
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Playlists => tr!(library_search_playlists),
            Self::Artists => tr!(library_search_artists),
            Self::Albums => tr!(library_search_albums),
        }
    }
}

/// One of the three.
struct Shelf {
    store: gio::ListStore,
    loader: Loader,
    scroller: gtk::ScrolledWindow,
    orders: Orders,
}

impl Shelf {
    fn to_top(&self) {
        let Some(view) = self.scroller.child().and_then(|clamp| clamp.first_child()) else { return };
        if self.store.n_items() == 0 {
            return;
        }
        if let Some(list) = view.downcast_ref::<gtk::ListView>() {
            list.scroll_to(0, gtk::ListScrollFlags::NONE, None);
        } else if let Some(grid) = view.downcast_ref::<gtk::GridView>() {
            grid.scroll_to(0, gtk::ListScrollFlags::NONE, None);
        }
    }
}

struct Library {
    page: glib::WeakRef<Page>,
    window: glib::WeakRef<Window>,
    stack: adw::ViewStack,
    shelves: [Shelf; 3],
    /// Only what's downloaded, in all three.
    here: gtk::ToggleButton,
    /// Only those for a part of the year, there while there are any.
    seasonal: gtk::ToggleButton,
    shared: gtk::ToggleButton,
    grid: gtk::Button,
    new: gtk::Button,
    /// The same, beside the controls: a phone's header has no room for it and the title.
    new_below: gtk::Button,
    /// Around the controls: as wide as what's under them.
    across: adw::Clamp,
    search: gtk::SearchBar,
    entry: gtk::SearchEntry,
    going: Going,
    chosen: RefCell<Arc<Chosen>>,
    playlists: RefCell<Load<Arc<Vec<Playlist>>>>,
    /// As they came, and in the order they show.
    artists: RefCell<Load<Arc<Vec<Artist>>>>,
    sorted_artists: RefCell<Vec<Artist>>,
    albums: RefCell<Load<Arc<Vec<Album>>>>,
    sorted_albums: RefCell<Vec<Album>>,
    as_grid: Cell<Option<bool>>,
    telling: Cell<bool>,
}

pub fn library(window: &Window) -> Page {
    let page = Page::new(window, screens::title(Tab::Library));
    let this = Rc::new_cyclic(|weak: &std::rc::Weak<Library>| {
        let shelf = |part: Part| {
            let weak = weak.clone();
            let orders = Orders::new(move |key| {
                if let Some(this) = weak.upgrade() {
                    this.choose(part, key);
                }
            });
            orders.button.set_visible(false);
            let loader = Loader::new();
            let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).build();
            loader.set_content(&scroller);
            loader.loading();
            Shelf { store: gio::ListStore::new::<Item>(), loader, scroller, orders }
        };
        let entry = gtk::SearchEntry::builder().hexpand(true).build();
        let new = || {
            gtk::Button::builder()
                .icon_name("list-add-symbolic")
                .tooltip_text(tr!(library_create_playlist))
                .action_name("win.new-playlist")
                .build()
        };
        Library {
            page: page.downgrade(),
            window: window.downgrade(),
            stack: adw::ViewStack::builder().vexpand(true).enable_transitions(false).build(),
            shelves: Part::ALL.map(shelf),
            here: gtk::ToggleButton::builder()
                .label(tr!(library_downloaded))
                .css_classes(["filter"])
                .valign(gtk::Align::Center)
                .build(),
            seasonal: gtk::ToggleButton::builder()
                .label(tr!(library_seasonal))
                .css_classes(["filter"])
                .valign(gtk::Align::Center)
                .visible(false)
                .build(),
            shared: gtk::ToggleButton::builder()
                .label(tr!(library_shared))
                .css_classes(["filter"])
                .valign(gtk::Align::Center)
                .visible(false)
                .build(),
            grid: gtk::Button::new(),
            new: new(),
            new_below: new(),
            across: adw::Clamp::new(),
            search: gtk::SearchBar::builder()
                .child(&adw::Clamp::builder().maximum_size(500).child(&entry).build())
                .build(),
            entry,
            going: Going::default(),
            chosen: RefCell::default(),
            playlists: RefCell::new(Load::Loading),
            artists: RefCell::new(Load::Loading),
            sorted_artists: RefCell::default(),
            albums: RefCell::new(Load::Loading),
            sorted_albums: RefCell::default(),
            as_grid: Cell::default(),
            telling: Cell::default(),
        }
    });
    this.build(&page);
    let Ok(engine) = backend::engine() else { return page };
    let library = &engine.library;
    let again = |what: fn(&Library)| {
        let this = Rc::downgrade(&this);
        move || {
            if let Some(this) = this.upgrade() {
                what(&this);
            }
        }
    };
    let weak = Rc::downgrade(&this);
    this.going.keep(follow(engine.choices.watch(), move |chosen| {
        if let Some(this) = weak.upgrade() {
            this.chose(chosen);
        }
    }));
    let weak = Rc::downgrade(&this);
    this.going.keep(follow(library.playlists(), move |all| {
        if let (Some(this), Some(all)) = (weak.upgrade(), all) {
            this.playlists.replace(Load::Ready(all));
            this.show_playlists();
        }
    }));
    let (a, b, c) = (again(Library::show_playlists), again(Library::show_playlists), again(Library::show_playlists));
    this.going.keep(follow(engine.plays.watch(), move |_| a()));
    this.going.keep(follow(library.stock(), move |_| b()));
    this.going.keep(follow(library.loved(), move |_| c()));
    let (d, e) = (again(Library::show_downloaded), again(Library::show_playlists));
    this.going.keep(follow(engine.downloads.watch(), move |_| d()));
    this.going.keep(follow(library.playlist_songs(), move |_| e()));
    let f = again(Library::show_playlists);
    this.going.keep(follow(library.folders(), move |_| f()));
    let (g, h) = (again(Library::show_playlists), again(Library::show_playlists));
    this.going.keep(follow(library.features(), move |_| g()));
    this.going.keep(follow(library.wrapped(), move |_| h()));
    collection::keep_fresh(&page, &this, |this| &this.going, Which::Other, None, load);
    page
}

fn load(this: &Rc<Library>, quiet: bool) {
    let (Ok(engine), Some(page)) = (backend::engine(), this.page.upgrade()) else { return };
    // Asked for by hand once it's all there: everything again. The first time, and by itself, what's remembered will do,
    // which is nothing once the music has changed.
    let again = !quiet && this.albums.borrow().ready().is_some();
    page.set_refreshing(again);
    if again {
        engine.bus.sync(SyncAsk::All);
    }
    for (shelf, failed) in this.shelves.iter().zip([
        matches!(*this.playlists.borrow(), Load::Failed(_)),
        matches!(*this.artists.borrow(), Load::Failed(_)),
        matches!(*this.albums.borrow(), Load::Failed(_)),
    ]) {
        if failed && !quiet {
            shelf.loader.loading();
        }
    }
    let of = || engine.library.clone();
    let (library, playlists) = (of(), of());
    let playlists = engine.spawn(async move { playlists.refresh_playlists().await });
    let artists = engine.spawn(async move { library.artists(again).await });
    let library = of();
    let albums = engine.spawn(async move { library.albums(again).await });
    let weak = Rc::downgrade(this);
    this.going.load(async move {
        let got = playlists.await;
        if let Some(this) = weak.upgrade() {
            this.playlists.replace_with(|now| std::mem::replace(now, Load::Loading).reloaded(got, quiet));
            this.show_playlists();
        }
        let got = artists.await;
        if let Some(this) = weak.upgrade() {
            this.got_artists(got, quiet);
        }
        let got = albums.await;
        if let Some(this) = weak.upgrade() {
            this.got_albums(got, quiet);
            if let Some(page) = this.page.upgrade() {
                page.set_refreshing(false);
            }
        }
    });
}

impl Library {
    fn build(self: &Rc<Self>, page: &Page) {
        // On two lines if large text needs it. It asks for no more than its widest, so the buttons stay beside it if they can.
        let left =
            adw::WrapBox::builder().child_spacing(12).line_spacing(6).natural_line_length(1).hexpand(true).build();
        for (part, shelf) in Part::ALL.into_iter().zip(&self.shelves) {
            self.stack.add_titled(shelf.loader.widget(), Some(part.name()), part.title());
            left.append(&shelf.orders.button);
            shelf.loader.on_retry({
                let weak = Rc::downgrade(self);
                move || {
                    if let Some(this) = weak.upgrade() {
                        load(&this, false);
                    }
                }
            });
        }
        left.append(&self.here);
        left.append(&self.seasonal);
        left.append(&self.shared);
        let buttons = gtk::Box::builder().spacing(12).valign(gtk::Align::Start).build();
        for button in [&self.new_below, &self.grid] {
            button.add_css_class("flat");
            buttons.append(button);
        }
        let controls = adw::WrapBox::builder().child_spacing(12).align(1.0).css_classes(["controls"]).build();
        controls.append(&left);
        controls.append(&buttons);
        self.across.set_child(Some(&controls));
        self.search.connect_entry(&self.entry);
        self.search.set_key_capture_widget(Some(page));
        let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        body.append(&self.search);
        body.append(&switcher::new(&self.stack));
        body.append(&self.across);
        if let Ok(engine) = backend::engine() {
            let (strip, held) = downloads::strip(&engine);
            body.append(&strip);
            self.going.keep(held);
        }
        body.append(&self.stack);
        page.loader().set_content(&body);
        page.loader().ready();
        page.set_main(&self.stack);

        let find = gtk::ToggleButton::builder()
            .icon_name("system-search-symbolic")
            .tooltip_text(tr!(library_search_library))
            .build();
        page.add_button(&find);
        page.add_button(&self.new);
        page.title_gives_way();
        find.bind_property("active", &self.search, "search-mode-enabled").sync_create().bidirectional().build();

        let on = |f: fn(&Rc<Self>)| {
            let weak = Rc::downgrade(self);
            move || {
                if let Some(this) = weak.upgrade() {
                    f(&this);
                }
            }
        };
        if let Some(window) = self.window.upgrade() {
            let look = on(|this| this.show_new());
            window.connect_narrow_notify(move |_| look());
        }
        let turned = on(|this| this.turned());
        self.stack.connect_visible_child_notify(move |_| turned());
        self.entry.connect_changed(super::search::keyboard_to);
        let typed = on(|this| this.show_all());
        self.entry.connect_search_changed(move |_| typed());
        page.on_search(on(|this| {
            this.search.set_search_mode(true);
            this.entry.grab_focus();
        }));
        let toggled = on(|this| {
            if let (Ok(engine), false) = (backend::engine(), this.telling.get()) {
                engine.choices.set_shared(this.shared.is_active());
            }
        });
        self.shared.connect_toggled(move |_| toggled());
        let filtered = on(|this| {
            this.show_all();
            this.shelves.iter().for_each(Shelf::to_top);
        });
        let seasonal = filtered.clone();
        self.here.connect_toggled(move |_| filtered());
        self.seasonal.connect_toggled(move |_| seasonal());
        if let Some(window) = self.window.upgrade() {
            // A folder's page goes by it as well.
            window.state().set_only_downloaded(false);
            window.state().bind_property("only-downloaded", &self.here, "active").bidirectional().build();
        }
        let pressed = on(|this| {
            if let Ok(engine) = backend::engine() {
                engine.choices.set_grid(!this.chosen.borrow().grid);
            }
        });
        self.grid.connect_clicked(move |_| pressed());
        let weak = Rc::downgrade(self);
        page.on_show(move |what| {
            if let Some(this) = weak.upgrade() {
                this.open_at(what);
            }
        });
        self.turned();
    }

    fn part(&self) -> Part {
        let name = self.stack.visible_child_name();
        Part::ALL.into_iter().find(|p| Some(p.name()) == name.as_deref()).unwrap_or(Part::Playlists)
    }

    fn shelf(&self, part: Part) -> &Shelf {
        &self.shelves[part as usize]
    }

    /// Another of the three is in front.
    fn turned(&self) {
        let part = self.part();
        for p in Part::ALL {
            self.shelf(p).orders.button.set_visible(p == part);
        }
        self.entry.set_placeholder_text(Some(part.hint()));
        self.show_shared();
    }

    /// "albums:added": that part in that order, from the top with nothing filtered. "shared" is other people's playlists.
    fn open_at(&self, what: &str) {
        let (part, order) = what.split_once(':').unwrap_or((what, ""));
        let shared = part == "shared";
        let part = if shared {
            Part::Playlists
        } else {
            Part::ALL.into_iter().find(|p| p.name() == part).unwrap_or(Part::Playlists)
        };
        self.search.set_search_mode(false);
        self.entry.set_text("");
        self.here.set_active(false);
        self.seasonal.set_active(false);
        self.stack.set_visible_child_name(part.name());
        if !order.is_empty() {
            self.choose(part, order);
        }
        if let (Ok(engine), true) = (backend::engine(), part == Part::Playlists) {
            engine.choices.set_shared(shared);
        }
        self.shelf(part).to_top();
    }

    fn choose(&self, part: Part, key: &str) {
        let Ok(engine) = backend::engine() else { return };
        match part {
            Part::Playlists => {
                PlaylistSort::of(key).into_iter().for_each(|sort| engine.choices.set_playlists(sort));
            }
            Part::Artists => ArtistSort::of(key).into_iter().for_each(|sort| engine.choices.set_artists(sort)),
            Part::Albums => AlbumSort::of(key).into_iter().for_each(|sort| engine.choices.set_albums(sort)),
        }
    }

    /// Here, on another of their devices, or somebody else came.
    fn chose(&self, now: Arc<Chosen>) {
        let before = self.chosen.replace(now.clone());
        let [playlists, artists, albums] = &self.shelves;
        playlists.orders.show_playlists(now.playlists);
        artists.orders.show_artists(now.artists);
        albums.orders.show_albums(now.albums);
        let regrid = self.as_grid.replace(Some(now.grid)) != Some(now.grid);
        if regrid {
            self.lay_out(now.grid);
        }
        self.show_shared();
        if before.artists != now.artists {
            self.sort_artists();
        }
        if before.albums != now.albums {
            self.sort_albums();
        }
        if regrid {
            self.show_all();
        }
        if regrid || before.playlists != now.playlists || before.shared != now.shared {
            self.show_playlists();
            playlists.to_top();
        }
        if before.artists != now.artists {
            self.show_artists();
            artists.to_top();
        }
        if before.albums != now.albums {
            self.show_albums();
            albums.to_top();
        }
    }

    fn show_new(&self) {
        let (makes, narrow) = (!self.guest(), self.window.upgrade().is_some_and(|window| window.narrow()));
        self.new.set_visible(makes && !narrow);
        self.new_below.set_visible(makes && narrow);
    }

    fn lay_out(&self, grid: bool) {
        self.grid.set_icon_name(if grid { "view-list-symbolic" } else { "view-grid-symbolic" });
        self.grid.set_tooltip_text(Some(if grid { tr!(library_show_list) } else { tr!(library_show_grid) }));
        let wide = if grid { 1600 } else { 1000 };
        self.across.set_maximum_size(wide);
        self.across.set_tightening_threshold(wide);
        for shelf in &self.shelves {
            shelf.store.remove_all();
            let clamp = adw::ClampScrollable::new();
            if grid {
                // It gives its child its own: see `list::grid`.
                clamp.set_vscroll_policy(gtk::ScrollablePolicy::Natural);
            }
            clamp.set_maximum_size(wide);
            clamp.set_tightening_threshold(wide);
            let options = ListOptions { dropped: Some(self.takes_songs()), ..ListOptions::default() };
            if grid {
                clamp.set_child(Some(&list::grid(&shelf.store, options)));
            } else {
                clamp.set_child(Some(&list::rows(&shelf.store, options)));
            }
            shelf.scroller.set_child(Some(&clamp));
        }
    }

    /// A song dragged from the page beside goes in a playlist of their own.
    fn takes_songs(&self) -> Dropped {
        let playlist = |item: &Item| match Route::parse(&item.opens()) {
            Some(Route::Playlist(id)) => Some(id),
            _ => None,
        };
        let (window, there) = (self.window.clone(), self.window.clone());
        Dropped {
            can: Rc::new(move |item| {
                let own = window.upgrade().map(|w| edit::own_playlists(&w)).unwrap_or_default();
                playlist(item).is_some_and(|id| own.iter().any(|p| p.id == id))
            }),
            take: Rc::new(move |item, song| {
                if let Some((window, id)) = there.upgrade().zip(playlist(item)) {
                    edit::add(&window, &id, &item.title(), &song.id);
                }
            }),
        }
    }

    fn guest(&self) -> bool {
        self.window.upgrade().and_then(|w| w.state().kind()) == Some(Kind::Guest)
    }

    /// Whether anybody else has a playlist to show.
    fn has_shared(&self) -> bool {
        let playlists = self.playlists.borrow();
        backend::engine().is_ok_and(|e| playlists.ready().is_some_and(|all| all.iter().any(|p| e.library.is_others(p))))
    }

    /// Whether any of those that show are for a part of the year.
    fn has_seasonal(&self) -> bool {
        let playlists = self.playlists.borrow();
        let others = self.guest() || (self.chosen.borrow().shared && self.has_shared());
        backend::engine().is_ok_and(|e| {
            let features = e.library.features().borrow().clone();
            let seasonal = |p: &Playlist| e.library.is_others(p) == others && features.said.season(p).is_some();
            playlists.ready().is_some_and(|all| all.iter().any(seasonal))
        })
    }

    fn show_shared(&self) {
        self.telling.set(true);
        self.show_new();
        self.shared.set_active(self.chosen.borrow().shared);
        self.telling.set(false);
        self.seasonal.set_visible(self.part() == Part::Playlists && self.has_seasonal());
        self.shared.set_visible(self.part() == Part::Playlists && !self.guest() && self.has_shared());
    }

    fn got_artists(&self, got: Result<Arc<Vec<Artist>>, Error>, quiet: bool) {
        self.artists.replace_with(|now| std::mem::replace(now, Load::Loading).reloaded(got, quiet));
        self.sort_artists();
        self.show_artists();
    }

    fn got_albums(&self, got: Result<Arc<Vec<Album>>, Error>, quiet: bool) {
        self.albums.replace_with(|now| std::mem::replace(now, Load::Loading).reloaded(got, quiet));
        self.sort_albums();
        self.show_albums();
        if self.chosen.borrow().artists == ArtistSort::Plays {
            self.sort_artists();
            self.show_artists();
        }
    }

    fn sort_artists(&self) {
        let mut artists = self.artists.borrow().ready().map(|all| all.to_vec()).unwrap_or_default();
        let plays = self.albums.borrow().ready().map(|all| artist_plays(all)).unwrap_or_default();
        self.chosen.borrow().artists.sort(&mut artists, &plays, a_to_z::titles);
        self.sorted_artists.replace(artists);
    }

    fn sort_albums(&self) {
        let mut albums = self.albums.borrow().ready().map(|all| all.to_vec()).unwrap_or_default();
        self.chosen.borrow().albums.sort(&mut albums, a_to_z::titles);
        self.sorted_albums.replace(albums);
    }

    fn show_all(&self) {
        self.show_playlists();
        self.show_artists();
        self.show_albums();
    }

    /// What's downloaded has changed. Artists have no mark of it.
    fn show_downloaded(&self) {
        self.show_playlists();
        self.show_albums();
        if self.here.is_active() {
            self.show_artists();
        }
    }

    fn show_playlists(&self) {
        self.show_shared();
        let only = self.here.is_active();
        let (playlists, Ok(engine)) = (self.playlists.borrow(), backend::engine()) else { return };
        let library = &engine.library;
        let (query, grid) = (self.entry.text(), self.chosen.borrow().grid);
        let lines = playlists.ready().map(|all| {
            // The guest account has none of its own.
            let others = self.guest() || (self.chosen.borrow().shared && self.has_shared());
            let folders = library.folders().borrow().clone();
            let theirs = |p: &&Playlist| library.is_others(p) == others;
            let features = library.features().borrow().clone();
            let is_seasonal = |p: &Playlist| features.said.season(p).is_some();
            let seasonal = self.has_seasonal() && self.seasonal.is_active();
            let searching = !query.trim().is_empty();
            // What's in a folder is on its page, but a search finds it from here, and so does Seasonal.
            let top = |p: &Playlist| {
                if seasonal { is_seasonal(p) } else { searching || folders.parent(&p.id).is_none() }
            };
            let mut wanted: Vec<Playlist> = all.iter().filter(theirs).filter(|p| top(p)).cloned().collect();
            let wrapped = library.wrapped().borrow().clone();
            if !others && !seasonal {
                wanted.extend(folder(&wrapped));
                wanted.extend(wrapped.iter().filter(|_| searching).map(|w| w.playlist.clone()));
            }
            let stock = library.stock().borrow().clone();
            let counts = line::built_in(library, others);
            let built: Vec<Stock> = counts.keys().copied().filter(|_| !seasonal).collect();
            let (played, loved) = (
                last_played(folders.last_played(&engine.plays.watch().borrow()), &wrapped),
                library.loved().borrow().newest.clone(),
            );
            let sort = self.chosen.borrow().playlists;
            let (here, songs) = (engine.downloads.shown(), library.playlist_songs().borrow().clone());
            let line = |l: Listed| match l {
                Listed::Server(p) => {
                    let on = here.source(&SourceType::Playlist.source_id(&p.id)).is_some();
                    // Every song of it may be here for some other reason.
                    let whole = on || songs.get(&p.id).is_some_and(|ids| here.has_all(ids.iter()));
                    // A card has room for only one of the two.
                    let subtitle = p.owner.clone().filter(|_| others).or_else(|| folders.path(&p.id)).filter(|_| grid);
                    let line = line::playlist(&p, others, &folders);
                    let line = Line { subtitle: subtitle.unwrap_or(line.subtitle), here: whole, ..line };
                    // Something in a folder may be here, though not all of it.
                    (whole || folders.is_folder(&p.id) || p.id == FOLDER, line)
                }
                Listed::BuiltIn(s) => {
                    let loved = (s == Stock::Loved).then(|| library.loved().borrow().songs.clone());
                    let count = counts[&s];
                    let whole = here.source(s.source_id()).is_some()
                        || stock.get(&s).is_some_and(|songs| here.has_all(songs.iter().map(|s| &s.id)))
                        || loved.is_some_and(|ids| count > 0 && here.has_all(ids.iter()));
                    let line = line::stock(s, count);
                    // Loved is where it is, whether or not there's anything in it.
                    let subtitle = if count > 0 { line.subtitle } else { tr!(library_playlist).into() };
                    (whole, Line { here: whole, subtitle, ..line })
                }
            };
            let sorted = sort.sort(&wanted, &played, &built, loved.as_deref(), a_to_z::playlists);
            sorted
                .into_iter()
                .map(line)
                .filter(|(shows, line)| (!only || *shows) && find::matches(&line.title, &query))
                .map(|(_, line)| line)
                .collect()
        });
        self.fill(Part::Playlists, state_of(&playlists), lines);
    }

    fn show_artists(&self) {
        let query = self.entry.text();
        // By plays, they'd first show A to Z and then jump.
        let waits = self.chosen.borrow().artists == ArtistSort::Plays;
        let state = match (&*self.artists.borrow(), &*self.albums.borrow()) {
            (Load::Failed(why), _) => State::Failed(why.clone()),
            (Load::Ready(_), Load::Failed(why)) if waits => State::Failed(why.clone()),
            (Load::Ready(_), Load::Loading) if waits => State::Loading,
            (Load::Ready(_), _) => State::Ready,
            (Load::Loading, _) => State::Loading,
        };
        let artists = self.sorted_artists.borrow();
        let here = backend::engine().ok().filter(|_| self.here.is_active()).map(|e| e.downloads.shown());
        let theirs: Option<HashSet<&str>> =
            here.as_ref().map(|here| here.songs.values().filter_map(|h| h.artist.as_deref()).collect());
        let lines = artists.iter().filter(|a| find::matches(&a.name, &query));
        let lines = lines.filter(|a| theirs.as_ref().is_none_or(|t| t.contains(a.id.as_str())));
        let lines = lines.map(|a| line::artist(a, line::albums(a))).collect();
        self.fill(Part::Artists, state, Some(lines));
    }

    fn show_albums(&self) {
        let (query, grid) = (self.entry.text(), self.chosen.borrow().grid);
        let state = state_of(&self.albums.borrow());
        let albums = self.sorted_albums.borrow();
        let found = albums.iter().filter(|a| find::matches(&a.name, &query) || find::matches(a.artist_line(), &query));
        let here = backend::engine().map(|e| e.downloads.shown()).unwrap_or_default();
        let only = self.here.is_active();
        let line = |a: &Album| Line {
            here: here.source(&SourceType::Album.source_id(&a.id)).is_some(),
            ..line::album(a, if grid { a.artist_line().to_owned() } else { line::by_and_year(a) })
        };
        self.fill(Part::Albums, state, Some(found.map(line).filter(|l| !only || l.here).collect()));
    }

    fn fill(&self, part: Part, state: State, lines: Option<Vec<Line>>) {
        let shelf = self.shelf(part);
        match (state, lines) {
            (State::Failed(why), _) => shelf.loader.failed(&why),
            (State::Ready, Some(lines)) => {
                let size = if self.chosen.borrow().grid { Size::Card } else { Size::Row };
                line::refresh(&shelf.store, &lines, size);
                if lines.is_empty() {
                    let query = self.entry.text();
                    let title = if query.trim().is_empty() {
                        if self.here.is_active() { tr!(library_none_downloaded) } else { tr!(library_empty) }.into()
                    } else {
                        tr!(library_no_match, query = query.trim())
                    };
                    shelf.loader.empty(screens::icon(Tab::Library), &title, "", None);
                } else {
                    shelf.loader.ready();
                }
            }
            _ => {}
        }
    }
}

enum State {
    Loading,
    Failed(Error),
    Ready,
}

fn state_of<T>(load: &Load<T>) -> State {
    match load {
        Load::Loading => State::Loading,
        Load::Failed(why) => State::Failed(why.clone()),
        Load::Ready(_) => State::Ready,
    }
}
