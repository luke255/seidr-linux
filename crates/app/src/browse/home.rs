//! Home: rows of what the server has, and nothing it would recommend.

use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::{Rc, Weak},
    sync::Arc,
    time::Duration,
};

use gtk::{gio, glib, graphene, prelude::*};
use seidr_core::{
    load::Page as Which,
    route::Tab,
    server::{
        Error,
        model::{Album, Artist},
    },
    sort::{ArtistSort, Listed, PlaylistSort, artist_plays},
    star::Starrable,
    wrapped::Wrapped,
};
use seidr_i18n::{compare_names, tr};

use super::{
    Going, collection, follow,
    line::{self, Line},
    pictures::Size,
};
use crate::{
    backend, listening,
    page::Page,
    screens,
    state::Kind,
    widgets::{item::Item, offline, shelf},
    window::Window,
    wrapped,
};

/// How many a row shows; See all has the rest.
const MANY: usize = 15;
/// Enough albums to rank everybody who's been played.
const PLAYED: u32 = 500;

struct Home {
    page: gtk::glib::WeakRef<Page>,
    window: gtk::glib::WeakRef<Window>,
    rows: Rows,
    /// Says that nothing's been approved, over whatever there is.
    nothing: gtk::Label,
    /// To a year they haven't opened yet, and which.
    invitation: adw::Bin,
    invited: RefCell<Option<Wrapped>>,
    going: Going,
    shown: RefCell<Shown>,
}

struct Rows {
    /// Empty while nobody else is.
    listening: gtk::Box,
    playlists: gio::ListStore,
    starred: gio::ListStore,
    shared: gio::ListStore,
    new: gio::ListStore,
    albums: gio::ListStore,
    artists: gio::ListStore,
    years: gio::ListStore,
}

/// What came last of each: one that fails keeps it.
#[derive(Default)]
struct Shown {
    new: Vec<Album>,
    played: Vec<Album>,
    artists: Arc<Vec<Artist>>,
    loaded: bool,
}

pub fn home(window: &Window) -> Page {
    let page = Page::new(window, screens::title(Tab::Home));
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["home"]).build();
    body.append(&offline::note(&window.state(), tr!(home_offline)));
    let nothing = gtk::Label::builder()
        .label(tr!(home_kid_empty))
        .wrap(true)
        .xalign(0.0)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(18)
        .margin_end(18)
        .visible(false)
        .css_classes(["dimmed"])
        .build();
    body.append(&nothing);
    let invitation = adw::Bin::builder().visible(false).build();
    body.append(&invitation);
    let row = |title: &str, see_all: Option<&str>| {
        let store = gio::ListStore::new::<Item>();
        body.append(&shelf::new(title, &store, see_all, None));
        store
    };
    let playlists = row(tr!(home_playlists), Some("win.library::playlists:recent"));
    let home = Rc::new(OnceCell::<Weak<Home>>::new());
    let (told, kept) = (home.clone(), Rc::new(KeepsStill::default()));
    let listening = listening::row(move |body, done| {
        kept.around(body, done);
        if let Some(home) = told.get().and_then(Weak::upgrade).filter(|_| done) {
            home.look(None);
        }
    });
    body.append(&listening);
    let rows = Rows {
        playlists,
        listening,
        starred: row(tr!(home_starred), None),
        shared: row(tr!(library_shared), Some("win.library::shared:recent")),
        new: row(tr!(home_new), Some("win.library::albums:added")),
        albums: row(tr!(library_tab_albums), Some("win.library::albums:plays")),
        artists: row(tr!(library_tab_artists), Some("win.library::artists:plays")),
        years: row(tr!(wrapped_past), None),
    };
    page.set_body(&body);

    let this = Rc::new(Home {
        page: page.downgrade(),
        window: window.downgrade(),
        rows,
        nothing,
        invitation,
        invited: RefCell::default(),
        going: Going::default(),
        shown: RefCell::default(),
    });
    home.set(Rc::downgrade(&this)).ok();
    let Ok(engine) = backend::engine() else { return page };
    let library = &engine.library;
    let again = |what: fn(&Home)| {
        let this = Rc::downgrade(&this);
        move || {
            if let Some(this) = this.upgrade() {
                what(&this);
            }
        }
    };
    let (a, b, c, d, e, f, g) = (
        again(Home::playlists),
        again(Home::playlists),
        again(Home::playlists),
        again(Home::playlists),
        again(Home::starred),
        again(Home::years),
        again(Home::playlists),
    );
    let going = &this.going;
    going.keep(follow(library.playlists(), move |_| a()));
    going.keep(follow(engine.plays.watch(), move |_| b()));
    going.keep(follow(library.stock(), move |_| c()));
    going.keep(follow(library.loved(), move |_| d()));
    going.keep(follow(library.stars(), move |_| e()));
    going.keep(follow(library.wrapped(), move |_| f()));
    going.keep(follow(library.folders(), move |_| g()));
    let h = again(Home::invite);
    going.keep(follow(engine.synced.news(), move |_| h()));
    collection::keep_fresh(&page, &this, |this| &this.going, Which::Home, None, load);
    page
}

fn load(this: &Rc<Home>, quiet: bool) {
    let (Ok(engine), Some(page)) = (backend::engine(), this.page.upgrade()) else { return };
    page.set_refreshing(!quiet && this.shown.borrow().loaded);
    let library = engine.library.clone();
    // Each shows itself when it's in.
    let lists = engine.spawn(async move {
        let playlists = library.refresh_playlists().await;
        library.refresh_stars().await;
        library.refresh_stock().await;
        playlists.map(drop)
    });
    let ask = |order: &'static str, size: u32| {
        let library = engine.library.clone();
        engine.spawn(async move { library.album_list(order, size).await.map(|seen| seen.into_inner()) })
    };
    let (new, played) = (ask("newest", MANY as u32), ask("frequent", PLAYED));
    let library = engine.library.clone();
    let artists = engine.spawn(async move { library.artists(false).await });
    let weak = Rc::downgrade(this);
    this.going.load(async move {
        let tell = |f: &dyn Fn(&Home)| {
            weak.upgrade().inspect(|this| {
                f(this);
                this.look(None);
            })
        };
        let new = new.await;
        if let Ok(new) = &new {
            tell(&|this| this.shown.borrow_mut().new.clone_from(new));
        }
        tell(&Home::newest);
        if let Ok(played) = played.await {
            tell(&|this| this.shown.borrow_mut().played.clone_from(&played));
        }
        tell(&Home::albums);
        if let Ok(artists) = artists.await {
            tell(&|this| this.shown.borrow_mut().artists = artists.clone());
        }
        tell(&Home::artists);
        let failed = lists.await.err().and(new.err());
        if let Some(this) = weak.upgrade() {
            this.shown.borrow_mut().loaded = true;
            this.look(failed.as_ref());
            if let Some(page) = this.page.upgrade() {
                page.set_refreshing(false);
            }
        }
    });
}

/// A row that comes or goes above what's being looked at leaves that where it is.
#[derive(Default)]
struct KeepsStill {
    /// How long the page was before.
    long: Cell<Option<f64>>,
}

impl KeepsStill {
    fn around(&self, row: &gtk::Box, done: bool) {
        let Some(view) = row.ancestor(gtk::Viewport::static_type()).and_downcast::<gtk::Viewport>() else { return };
        let Some(along) = view.vadjustment() else { return };
        if !done {
            let top = row.compute_point(&view, &graphene::Point::zero()).map(|p| p.y());
            self.long.set(top.filter(|y| *y < 0.0).map(|_| along.upper()));
            return;
        }
        let (Some(long), Some(all)) = (self.long.take(), view.child()) else { return };
        let page = along.page_size();
        let now = f64::from(all.measure(gtk::Orientation::Vertical, view.width()).1).max(page);
        along.configure(along.value() + now - long, 0.0, now, along.step_increment(), along.page_increment(), page);
        // It may turn out a little different once it's laid out.
        let long = Cell::new(now);
        let weak = view.downgrade();
        let handler = along.connect_upper_notify(move |along| {
            let before = long.replace(along.upper());
            along.set_value(along.value() + along.upper() - before);
            // It's being laid out right now, and that wouldn't be noticed.
            let weak = weak.clone();
            glib::idle_add_local_once(move || weak.upgrade().iter().for_each(gtk::Viewport::queue_allocate));
        });
        glib::timeout_add_local_once(Duration::from_millis(300), move || along.disconnect(handler));
    }
}

fn cards(albums: &[Album]) -> Vec<Line> {
    albums.iter().take(MANY).map(|a| line::album(a, a.artist_line().to_owned())).collect()
}

impl Home {
    /// Its rows show as each arrives. With none yet it's loading; with none at all it says why.
    fn look(&self, failed: Option<&Error>) {
        let Some(page) = self.page.upgrade() else { return };
        let r = &self.rows;
        let any = [&r.playlists, &r.starred, &r.shared, &r.new, &r.albums, &r.artists, &r.years]
            .iter()
            .any(|row| row.n_items() > 0)
            || std::iter::successors(r.listening.first_child(), |row| row.next_sibling()).any(|row| row.is_visible());
        let kid = self.window.upgrade().and_then(|w| w.state().kind()).is_some_and(Kind::is_limited);
        self.nothing.set_visible(any && backend::engine().is_ok_and(|e| e.kids.nothing_approved()));
        match failed {
            _ if any => page.loader().ready(),
            Some(why) => page.loader().failed(why),
            None if !self.shown.borrow().loaded => {}
            None => {
                let words = if kid { tr!(home_kid_empty) } else { tr!(library_empty) };
                page.loader().empty("audio-x-generic-symbolic", words, "", None);
            }
        }
    }

    fn newest(&self) {
        line::refresh(&self.rows.new, &cards(&self.shown.borrow().new), Size::Card);
    }

    fn albums(&self) {
        line::refresh(&self.rows.albums, &cards(&self.shown.borrow().played), Size::Card);
    }

    /// By the plays of their albums, as Library's Most played has them.
    fn artists(&self) {
        let shown = self.shown.borrow();
        let plays = artist_plays(&shown.played);
        let mut played: Vec<Artist> =
            shown.artists.iter().filter(|a| plays.get(&a.id).is_some_and(|n| *n > 0)).cloned().collect();
        ArtistSort::Plays.sort(&mut played, &plays, compare_names);
        let lines: Vec<Line> = played.iter().take(MANY).map(|a| line::artist(a, line::albums(a))).collect();
        line::refresh(&self.rows.artists, &lines, Size::Card);
    }

    /// Their own with the built-in ones among them, and everybody else's: always the last played first.
    fn playlists(&self) {
        let Ok(engine) = backend::engine() else { return };
        let library = &engine.library;
        let Some(all) = library.playlists().borrow().clone() else { return };
        let folders = library.folders().borrow().clone();
        // What's in a folder is on its page.
        let top = all.iter().filter(|p| folders.parent(&p.id).is_none()).cloned();
        let (others, own): (Vec<_>, Vec<_>) = top.partition(|p| library.is_others(p));
        // The guest account has none of its own, so theirs are everybody else's.
        let guest = self.window.upgrade().and_then(|w| w.state().kind()) == Some(Kind::Guest);
        let (first, second) = if guest { (others, vec![]) } else { (own, others) };
        let (stock, played) = (line::built_in(library, guest), folders.last_played(&engine.plays.watch().borrow()));
        let loved = library.loved().borrow().newest.clone();
        let built: Vec<_> = stock.keys().copied().collect();
        let lines = |playlists: &[_], built: &[_]| -> Vec<Line> {
            let sorted = PlaylistSort::Recent.sort(playlists, &played, built, loved.as_deref(), compare_names);
            let line = |l: &Listed| match l {
                Listed::Server(p) => line::playlist(p, library.is_others(p), &folders),
                Listed::BuiltIn(s) => line::stock(*s, stock[s]),
            };
            sorted.iter().take(MANY).map(line).collect()
        };
        line::refresh(&self.rows.playlists, &lines(&first, &built), Size::Card);
        line::refresh(&self.rows.shared, &lines(&second, &[]), Size::Card);
        self.starred();
    }

    /// Albums, artists and playlists together, the last starred first.
    fn starred(&self) {
        let Ok(engine) = backend::engine() else { return };
        let library = &engine.library;
        let playlists = library.playlists().borrow().clone().unwrap_or_default();
        let (stock, stars) = (line::built_in(library, false), library.stars().borrow().clone());
        let folders = library.folders().borrow().clone();
        let line = |what: &Starrable| match what {
            Starrable::Album(a) => Some(line::album(a, a.artist_line().to_owned())),
            Starrable::Artist(a) => Some(line::artist(a, tr!(search_kind_artist).to_owned())),
            // One that's hidden, or gone, isn't here either.
            Starrable::Playlist(id) => {
                playlists.iter().find(|p| p.id == *id).map(|p| line::playlist(p, library.is_others(p), &folders))
            }
            Starrable::Stock(s) => stock.get(s).map(|count| line::stock(*s, *count)),
        };
        let lines: Vec<Line> = stars.iter().filter_map(|star| line(&star.what)).collect();
        line::refresh(&self.rows.starred, &lines, Size::Card);
        self.look(None);
    }

    /// Over the rows, until it's been opened here or on another of their devices.
    fn invite(&self) {
        let (Ok(engine), Some(window)) = (backend::engine(), self.window.upgrade()) else { return };
        let all = engine.library.wrapped().borrow().clone();
        let new = all.first().filter(|w| wrapped::is_new(&window, w)).cloned();
        let same = |a: &Wrapped, b: &Wrapped| (a.year, &a.playlist.id) == (b.year, &b.playlist.id);
        let before = self.invited.replace(new.clone());
        if before.is_some() == new.is_some() && before.zip(new.clone()).is_none_or(|(a, b)| same(&a, &b)) {
            return;
        }
        self.invitation.set_visible(new.is_some());
        adw::prelude::BinExt::set_child(
            &self.invitation,
            new.map(|w| wrapped::banner::banner(w.year.into(), &w.playlist.name, &w.playlist.id)).as_ref(),
        );
    }

    fn years(&self) {
        self.invite();
        let Ok(engine) = backend::engine() else { return };
        let (years, folders) = (engine.library.past_years(), engine.library.folders().borrow().clone());
        let lines: Vec<Line> = years.iter().map(|w| line::playlist(&w.playlist, false, &folders)).collect();
        line::refresh(&self.rows.years, &lines, Size::Card);
    }
}
