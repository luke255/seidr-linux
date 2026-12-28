//! Search: everything on the server as it's typed, and what was looked for before.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use adw::prelude::*;
use gtk::{gio, glib, pango};
use seidr_core::{
    find::{self, Top},
    folders::Tree,
    route::Tab,
    server::{
        Error,
        model::{Playlist, SearchResult},
    },
};
use seidr_i18n::tr;

use super::{
    Held, follow, go,
    line::{self, Line},
    pictures::{self, Size},
    play::From,
    songs::{self, Songs},
};
use crate::{
    backend, nav,
    page::Page,
    screens,
    widgets::{
        cover::Cover,
        item::Item,
        list::{self, ListOptions},
        loader::{self, Loader},
    },
    window::Window,
};

/// As you type, but not a request for every key.
const PAUSE: Duration = Duration::from_millis(250);
/// Of each kind, when they're all there.
const FEW: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    All,
    Songs,
    Artists,
    Albums,
    Playlists,
}

impl Kind {
    const ALL: [Self; 5] = [Self::All, Self::Songs, Self::Artists, Self::Albums, Self::Playlists];

    fn name(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Songs => "songs",
            Self::Artists => "artists",
            Self::Albums => "albums",
            Self::Playlists => "playlists",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::All => tr!(search_filter_all),
            Self::Songs => tr!(search_filter_songs),
            Self::Artists => tr!(search_filter_artists),
            Self::Albums => tr!(search_filter_albums),
            Self::Playlists => tr!(search_filter_playlists),
        }
    }
}

struct Found {
    query: String,
    result: SearchResult,
    playlists: Vec<Playlist>,
}

struct TopCard {
    whole: gtk::Box,
    button: gtk::Button,
    cover: Cover,
    name: gtk::Label,
    kind: gtk::Label,
    picture: RefCell<Option<Held>>,
    /// A page, or a song by its place.
    opens: RefCell<Option<Result<String, usize>>>,
}

struct Search {
    page: glib::WeakRef<Page>,
    entry: gtk::SearchEntry,
    kinds: adw::ToggleGroup,
    stack: gtk::Stack,
    before: gio::ListStore,
    loader: Loader,
    failed: gtk::Label,
    top: TopCard,
    songs: Rc<Songs>,
    artists: gio::ListStore,
    albums: gio::ListStore,
    playlists: gio::ListStore,
    found: RefCell<Option<Found>>,
    asking: RefCell<Option<Held>>,
    held: RefCell<Vec<Held>>,
    /// The query's being put in for them.
    now: Cell<bool>,
}

pub fn search(window: &Window) -> Page {
    let page = Page::new(window, screens::title(Tab::Search));
    let entry = gtk::SearchEntry::builder().hexpand(true).placeholder_text(tr!(search_hint)).build();
    page.set_title_widget(&adw::Clamp::builder().maximum_size(600).child(&entry).build());
    page.set_main(&entry);
    // The box keeps Escape to itself, and it's most of the page.
    entry.connect_stop_search(glib::clone!(
        #[weak]
        window,
        move |_| _ = window.escape()
    ));
    entry.set_key_capture_widget(Some(&page));
    page.on_search(glib::clone!(
        #[weak]
        entry,
        move || {
            entry.grab_focus();
            // Another search takes the place of the last.
            entry.select_region(0, -1);
        }
    ));

    let kinds = adw::ToggleGroup::builder().css_classes(["round", "kinds"]).can_shrink(false).build();
    for kind in Kind::ALL {
        kinds.add(adw::Toggle::builder().name(kind.name()).label(kind.title()).build());
    }
    let pills = gtk::ScrolledWindow::builder()
        .vscrollbar_policy(gtk::PolicyType::Never)
        .hscrollbar_policy(gtk::PolicyType::External)
        .css_classes(["undershoot-start", "undershoot-end", "pills"])
        .child(&kinds)
        .build();
    kinds.set_halign(gtk::Align::Center);

    let songs = Songs::new(window);
    let store = gio::ListStore::new::<Item>;
    let (artists, albums, playlists, before) = (store(), store(), store(), store());
    let parts = gio::ListStore::new::<gio::ListModel>();
    for part in [&songs.first(), &artists, &albums, &playlists] {
        parts.append(part);
    }
    let top = TopCard::new();
    let loader = Loader::new();
    let failed = gtk::Label::builder().wrap(true).css_classes(["error", "search-failed"]).visible(false).build();

    let this = Rc::new(Search {
        page: page.downgrade(),
        entry,
        kinds,
        stack: gtk::Stack::builder().vexpand(true).build(),
        before,
        loader,
        failed,
        top,
        songs,
        artists,
        albums,
        playlists,
        found: RefCell::default(),
        asking: RefCell::default(),
        held: RefCell::default(),
        now: Cell::default(),
    });
    this.build(&page, &pills, &parts);
    page
}

/// To the box somebody's typing in from elsewhere on the page. GTK puts the letters there but leaves the keyboard where it
/// was, and never sends a space, which would pause the music.
pub fn keyboard_to(entry: &gtk::SearchEntry) {
    let text = entry.delegate().and_downcast::<gtk::Text>();
    if let Some(text) = text.filter(|text| entry.is_mapped() && !text.has_focus()) {
        text.grab_focus_without_selecting();
    }
}

fn scrolled(list: &gtk::ListView) -> gtk::ScrolledWindow {
    let clamp = adw::ClampScrollable::builder().maximum_size(1000).tightening_threshold(1000).child(list).build();
    gtk::ScrolledWindow::builder().vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build()
}

impl TopCard {
    fn new() -> Self {
        let whole = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        let heading = gtk::Label::builder()
            .label(tr!(search_top_result))
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(pango::WrapMode::WordChar)
            .css_classes(["title-3", "part-heading"])
            .accessible_role(gtk::AccessibleRole::Heading)
            .build();
        let cover = Cover::new(96);
        let label = |classes: &[&str]| {
            gtk::Label::builder().xalign(0.0).ellipsize(pango::EllipsizeMode::End).css_classes(classes.to_vec()).build()
        };
        let (name, kind) = (label(&["title-2"]), label(&["dimmed"]));
        let words = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();
        words.append(&name);
        words.append(&kind);
        let inside = gtk::Box::builder().spacing(18).build();
        inside.append(&cover);
        inside.append(&words);
        let button = gtk::Button::builder().child(&inside).css_classes(["card", "top-result"]).build();
        whole.append(&heading);
        whole.append(&button);
        Self { whole, button, cover, name, kind, picture: RefCell::default(), opens: RefCell::default() }
    }

    fn show(&self, line: &Line, kind: &str, opens: Result<String, usize>) {
        self.name.set_label(&line.title);
        self.kind.set_label(kind);
        self.cover.set_round(line.round);
        self.cover.set_icon(line.icon);
        if self.opens.replace(Some(opens.clone())) != Some(opens) {
            self.cover.set_paintable(None::<gtk::gdk::Paintable>);
        }
        let held = line.cover.as_ref().map(|id| pictures::fill(&self.cover, std::slice::from_ref(id), Size::Card));
        self.picture.replace(held);
        self.whole.set_visible(true);
    }
}

impl Search {
    fn build(self: &Rc<Self>, page: &Page, pills: &gtk::ScrolledWindow, parts: &gio::ListStore) {
        let weak = Rc::downgrade(self);
        let results = list::rows(
            parts,
            ListOptions {
                dropped: None,
                deleted: None,
                header: Some(self.top.whole.clone().upcast()),
                menu: Some(self.songs.menu(page)),
                swiped: Some(self.songs.swiped()),
                dragged: Some(self.songs.dragged()),
                activate: Some(Box::new(move |item| {
                    if let Some(this) = weak.upgrade() {
                        this.press(item);
                    }
                })),
                headings: true,
            },
        );
        self.loader.set_content(&scrolled(&results));
        let weak = Rc::downgrade(self);
        self.loader.on_retry(move || {
            if let Some(this) = weak.upgrade() {
                this.ask(Duration::ZERO);
            }
        });
        let found = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        found.append(pills);
        found.append(&self.failed);
        found.append(self.loader.widget());

        let again = Rc::downgrade(self);
        let before = list::rows(
            &self.before,
            ListOptions {
                activate: Some(Box::new(move |item| {
                    if let Some(this) = again.upgrade() {
                        this.now.set(true);
                        this.entry.set_text(&item.title());
                        this.entry.set_position(-1);
                        this.remember();
                    }
                })),
                ..ListOptions::default()
            },
        );
        let heading = gtk::Label::builder()
            .label(tr!(search_recent))
            .xalign(0.0)
            .wrap(true)
            .css_classes(["title-3"])
            .accessible_role(gtk::AccessibleRole::Heading)
            .build();
        let clear = gtk::Button::builder().label(tr!(search_clear)).css_classes(["flat"]).build();
        clear.connect_clicked(|_| {
            if let Ok(engine) = backend::engine() {
                engine.choices.forget_searches();
            }
        });
        let title = adw::WrapBox::builder()
            .child_spacing(12)
            .justify(adw::JustifyMode::Spread)
            .justify_last_line(true)
            .css_classes(["part-heading", "outside"])
            .build();
        title.append(&heading);
        title.append(&clear);
        let title = adw::Clamp::builder().maximum_size(1000).tightening_threshold(1000).child(&title).build();
        let recent = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        recent.append(&title);
        let list = scrolled(&before);
        list.set_vexpand(true);
        recent.append(&list);

        self.stack.add_named(&adw::Bin::new(), Some("nothing"));
        self.stack.add_named(&recent, Some("before"));
        self.stack.add_named(&found, Some("found"));
        page.loader().set_content(&self.stack);
        page.loader().ready();

        let weak = Rc::downgrade(self);
        if let Ok(engine) = backend::engine() {
            self.held.borrow_mut().push(follow(engine.choices.watch(), move |chosen| {
                let Some(this) = weak.upgrade() else { return };
                let line = |q: &String| Line {
                    key: q.clone(),
                    title: q.clone(),
                    icon: "document-open-recent-symbolic",
                    ..Line::default()
                };
                let lines: Vec<Line> = chosen.searches.iter().map(line).collect();
                line::refresh(&this.before, &lines, Size::Row);
                this.turn();
            }));
        }
        let on = |f: fn(&Rc<Self>)| {
            let weak = Rc::downgrade(self);
            move || {
                if let Some(this) = weak.upgrade() {
                    f(&this);
                }
            }
        };
        let typed = on(|this| {
            let now = this.now.take();
            if !now {
                keyboard_to(&this.entry);
            }
            this.ask(if now { Duration::ZERO } else { PAUSE });
        });
        self.entry.connect_changed(move |_| typed());
        let entered = on(|this| this.remember());
        self.entry.connect_activate(move |_| entered());
        let picked = on(|this| this.show());
        self.kinds.connect_active_name_notify(move |_| picked());
        // The page holds this, which holds none of the page.
        let this = self.clone();
        page.on_refresh(move || this.ask(Duration::ZERO));
        let pressed = on(|this| this.press_top());
        self.top.button.connect_clicked(move |_| pressed());
        // Down goes from the box to what was found.
        let keys = gtk::EventControllerKey::new();
        let stack = self.stack.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Down
                && stack.upgrade().is_some_and(|stack| stack.child_focus(gtk::DirectionType::TabForward))
            {
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.entry.add_controller(keys);
    }

    fn query(&self) -> String {
        self.entry.text().trim().to_owned()
    }

    /// What's in front: what was found, or while there's nothing in the box, what was looked for before.
    fn turn(&self) {
        let to = match (self.query().is_empty(), self.before.n_items() > 0) {
            (false, _) => "found",
            (true, true) => "before",
            (true, false) => "nothing",
        };
        self.stack.set_visible_child_name(to);
    }

    fn remember(&self) {
        if let Ok(engine) = backend::engine() {
            engine.choices.searched(&self.query());
        }
    }

    /// Asks for what's in the box, in place of anything asked for before.
    fn ask(self: &Rc<Self>, pause: Duration) {
        self.turn();
        let query = self.query();
        if query.is_empty() {
            self.asking.take();
            self.found.take();
            self.failed.set_visible(false);
            return;
        }
        if self.found.borrow().is_none() {
            self.loader.loading();
        }
        let weak = Rc::downgrade(self);
        self.asking.replace(Some(go(async move {
            glib::timeout_future(pause).await;
            let Ok(engine) = backend::engine() else { return };
            let (library, q) = (engine.library.clone(), query.clone());
            // Dropped with this when more is typed, so an older answer never lands.
            let asked = engine.spawn(async move { library.search(&q).await });
            let playlists = engine.library.playlists().borrow().clone().unwrap_or_default();
            let wrapped = engine.library.wrapped().borrow().clone();
            drop(engine);
            let got = asked.await;
            if let Some(this) = weak.upgrade() {
                // Every year's Wrapped! too, though they're in a folder of their own.
                let all = playlists.iter().chain(wrapped.iter().map(|w| &w.playlist));
                let playlists = all.filter(|p| find::matches(&p.name, &query)).cloned().collect();
                this.got(query, playlists, got);
            }
        })));
    }

    fn got(&self, query: String, playlists: Vec<Playlist>, got: Result<SearchResult, Error>) {
        match got {
            Ok(result) => {
                self.failed.set_visible(false);
                self.found.replace(Some(Found { query, result, playlists }));
                self.show();
            }
            Err(why) if self.found.borrow().is_none() => self.loader.failed(&why),
            Err(why) => {
                let words = loader::words(&why);
                self.failed.set_label(if words.is_empty() { tr!(search_failed) } else { &words });
                self.failed.set_visible(true);
            }
        }
    }

    fn kind(&self) -> Kind {
        let name = self.kinds.active_name();
        Kind::ALL.into_iter().find(|k| Some(k.name()) == name.as_deref()).unwrap_or(Kind::All)
    }

    fn show(&self) {
        let found = self.found.borrow();
        let Some(Found { query, result, playlists }) = &*found else { return };
        let kind = self.kind();
        let most = |of: Kind| match kind {
            Kind::All => FEW,
            _ if kind == of => usize::MAX,
            _ => 0,
        };
        // One kind needs no heading.
        let heading = |of: Kind| if kind == Kind::All { of.title().to_owned() } else { String::new() };
        let part = |of: Kind, store: &gio::ListStore, lines: Vec<Line>| {
            let heading = heading(of);
            let put = |line| Line { menuless: true, heading: heading.clone(), ..line };
            let lines: Vec<Line> = lines.into_iter().take(most(of)).map(put).collect();
            line::refresh(store, &lines, Size::Row);
        };
        let keys = songs::keys(&result.song);
        let lines: Vec<Line> =
            result.song.iter().zip(keys).take(most(Kind::Songs)).map(|(s, key)| line::song(key, s, true)).collect();
        let from = From { name: tr!(search_context, query), ..From::default() };
        self.songs.show(result.song.clone(), &lines, &[(0, heading(Kind::Songs))], from);
        part(Kind::Artists, &self.artists, result.artist.iter().map(|a| line::artist(a, line::albums(a))).collect());
        part(Kind::Albums, &self.albums, result.album.iter().map(|a| line::album(a, line::by_and_year(a))).collect());
        let folders = folders();
        let lines = playlists.iter().map(|p| line::playlist(p, false, &folders)).collect();
        part(Kind::Playlists, &self.playlists, lines);

        match find::top(result, playlists, query).filter(|_| kind == Kind::All) {
            Some(top) => self.show_top(top, result, playlists),
            None => self.top.whole.set_visible(false),
        }
        let count = [self.songs.first(), self.artists.clone(), self.albums.clone(), self.playlists.clone()]
            .iter()
            .map(|s| s.n_items())
            .sum::<u32>();
        if count == 0 {
            self.loader.empty("system-search-symbolic", &tr!(search_no_results, query), "", None);
        } else {
            self.loader.ready();
        }
    }

    fn show_top(&self, top: Top, result: &SearchResult, playlists: &[Playlist]) {
        match top {
            Top::Artist(i) => {
                let line = line::artist(&result.artist[i], String::new());
                self.top.show(&line, tr!(search_kind_artist), Ok(line.opens.clone()));
            }
            Top::Album(i) => {
                let a = &result.album[i];
                let line = line::album(a, String::new());
                let kind = match a.artist_line() {
                    "" => tr!(search_kind_album).to_owned(),
                    artist => tr!(search_kind_album_by, artist),
                };
                self.top.show(&line, &kind, Ok(line.opens.clone()));
            }
            Top::Playlist(i) => {
                let (p, folders) = (&playlists[i], folders());
                let line = line::playlist(p, false, &folders);
                let kind = if folders.is_folder(&p.id) {
                    line.subtitle.clone()
                } else {
                    tr!(search_kind_playlist, count = p.song_count)
                };
                self.top.show(&line, &kind, Ok(line.opens.clone()));
            }
            Top::Song(i) => {
                let s = &result.song[i];
                let kind = match s.artist_line() {
                    "" => tr!(search_kind_song).to_owned(),
                    artist => tr!(search_kind_song_by, artist),
                };
                self.top.show(&line::song(String::new(), s, false), &kind, Err(i));
            }
        }
    }

    fn press(self: &Rc<Self>, item: &Item) {
        self.remember();
        if item.opens().is_empty() {
            (self.songs.activate())(item);
        } else if let Some(page) = self.page.upgrade() {
            nav::open(&page, &item.opens());
        }
    }

    fn press_top(self: &Rc<Self>) {
        self.remember();
        match self.top.opens.borrow().clone() {
            Some(Ok(opens)) => {
                if let Some(page) = self.page.upgrade() {
                    nav::open(&page, &opens);
                }
            }
            Some(Err(place)) => self.songs.play_at(place),
            None => {}
        }
    }
}

fn folders() -> Arc<Tree> {
    backend::engine().map(|e| e.library.folders().borrow().clone()).unwrap_or_default()
}
