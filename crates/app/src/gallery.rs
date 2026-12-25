//! Made-up music, with every shared piece in every state, so they can be looked at and pressed before there's a server to ask:
//! `cargo run --package seidr --features gallery`. Its own text isn't translated; nobody else ever sees it.

use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Duration};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use seidr_core::{
    art_pages::QueuedArt,
    format::duration,
    palette::Format,
    route::{Route, Tab},
    server::{Error, Why},
    wrapped::{Stats, Top},
};
use seidr_i18n::tr;

use crate::{
    nav,
    page::Page,
    picture_card::{CardView, Drawn},
    preferences::{self, Part, Preferences, Shown},
    screens,
    sheets::Layer,
    state::{Account, Kind},
    theme,
    toasts::Edit,
    widgets::{
        cover::Cover,
        cover_pager::CoverPager,
        fit,
        hero::Hero,
        item::{Item, Picture},
        list::{self, ListOptions, MenuFor},
        offline,
        reorder::Reorder,
        scrubber::Scrubber,
        shelf, switcher, tiles,
    },
    window::Window,
    wrapped,
};

const ALBUMS: [(&str, &str); 16] = [
    ("Långsam gryning", "Älvdans"),
    ("Paper Lanterns", "The Tin Men"),
    ("Collected Works, Including the Lost Sessions and a Good Deal That Was Better Left in the Box", "Juniper Vale"),
    ("夜の散歩", "三日月楽団"),
    ("Greatest Hits", "Juniper Vale"),
    ("Hollow Coast", "Mara Ellwood"),
    ("1999", "1999"),
    ("Seam", "Night Drive"),
    ("Tin Roof", "Harrow & Finch"),
    ("The Quiet Room", "Ossian Reed"),
    ("שלום עולם", "נועה לוי"),
    ("Afterimage", "Lumen"),
    ("Salt Road", "Mara Ellwood"),
    ("Demo Tape", "Unknown"),
    ("Summer Sampler", "Various artists"),
    ("Donaudampfschifffahrtsgesellschaft", "Die Kapitäne"),
];
const SONGS: [&str; 12] = [
    "Dimma",
    "Källan",
    "First Light",
    "Paper Boats",
    "A Song With a Name So Long That No Window Could Ever Be Wide Enough for It",
    "Näcken",
    "Undertow",
    "Slow Train",
    "Ember",
    "Window Seat",
    "Far Harbour",
    "Kvällsljus",
];
const PLAYLISTS: [(&str, u32); 9] = [
    ("Everything", 5000),
    ("Morning Mix", 42),
    ("Dinner With Friends", 118),
    ("Loved", 311),
    ("Focus", 64),
    ("Songs for a Very Long Drive Through the Night", 203),
    ("Hot", 50),
    ("Running", 77),
    ("Empty", 0),
];

/// Two colours and a shape, so covers can be told apart. One in seven has none, as in real life.
fn cover(n: usize) -> Option<gdk::Paintable> {
    thread_local!(static MADE: RefCell<HashMap<usize, gdk::Paintable>> = RefCell::default());
    let n = n % 56;
    (n % 7 != 6).then(|| MADE.with_borrow_mut(|made| made.entry(n).or_insert_with(|| paint(n)).clone()))
}

fn paint(n: usize) -> gdk::Paintable {
    const SIZE: usize = 160;
    let turn = (n as f64 * 137.5) % 360.0;
    let mut data = Vec::with_capacity(SIZE * SIZE * 3);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (u, v) = (x as f64 / SIZE as f64, y as f64 / SIZE as f64);
            let shape = match n % 4 {
                0 => (u - 0.5).hypot(v - 0.5) < 0.3,
                1 => (u + v * 0.6) % 0.4 < 0.15,
                2 => v > 0.55 + 0.1 * (u * 9.0).sin(),
                _ => (u - 0.5).abs() + (v - 0.5).abs() < 0.35,
            };
            let hue = if shape { turn + 150.0 } else { turn + 40.0 * v };
            let light = if shape { 0.8 } else { 0.5 - 0.25 * v };
            let channel = |k: f64| {
                let k = (k + hue / 30.0) % 12.0;
                let c = light - 0.5 * light.min(1.0 - light) * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
                (c * 255.0) as u8
            };
            data.extend([channel(0.0), channel(8.0), channel(4.0)]);
        }
    }
    let bytes = glib::Bytes::from_owned(data);
    gdk::MemoryTexture::new(SIZE as i32, SIZE as i32, gdk::MemoryFormat::R8g8b8, &bytes, SIZE * 3).upcast()
}

fn album(n: usize) -> Item {
    let (title, artist) = ALBUMS[n % ALBUMS.len()];
    let item = Item::opening(&Route::Album(n.to_string()), title, artist);
    item.set_cover(cover(n));
    item
}

fn artist(n: usize) -> Item {
    let item = Item::opening(&Route::Artist(n.to_string()), ALBUMS[n % ALBUMS.len()].1, "");
    item.set_cover(cover(n + 3));
    item.set_icon("avatar-default-symbolic");
    item.set_round(true);
    item
}

fn playlist(n: usize) -> Item {
    let (title, songs) = PLAYLISTS[n];
    let item = Item::opening(&Route::Playlist(n.to_string()), title, &tr!(library_songs, count = songs));
    item.set_cover(cover(n + 20));
    if n.is_multiple_of(3) {
        item.set_badge("seidr-downloaded-symbolic");
        item.set_badge_label(tr!(common_downloaded));
    }
    item
}

fn song(n: usize) -> Item {
    let item = Item::new(&n.to_string(), SONGS[n % SONGS.len()], ALBUMS[n % ALBUMS.len()].1);
    thread_local!(static PICTURE: Picture = Rc::new(|item: &Item| {
        item.set_cover(item.key().parse::<usize>().ok().and_then(|n| cover(n % ALBUMS.len())));
    }));
    PICTURE.with(|picture| item.set_picture(picture));
    item.set_trailing(duration(150 + (n as i64 * 37) % 200));
    item
}

fn store(items: impl IntoIterator<Item = Item>) -> gio::ListStore {
    items.into_iter().collect()
}

fn song_menu() -> MenuFor {
    Rc::new(|_| {
        let (first, second) = (gio::Menu::new(), gio::Menu::new());
        first.append(Some(tr!(menu_add_to_queue)), Some("win.pretend('Added to the queue')"));
        first.append(Some(tr!(menu_love)), Some("win.pretend('Loved')"));
        second.append(Some(tr!(menu_go_to_album)), Some("nav.open::album:3"));
        second.append(Some(tr!(menu_go_to_artist)), Some("nav.open::artist:3"));
        let menu = gio::Menu::new();
        menu.append_section(None, &first);
        menu.append_section(None, &second);
        Some(menu)
    })
}

/// What a real screen does: loading, then ready.
fn after(page: &Page, wait: u64, then: impl FnOnce(&Page) + 'static) {
    let page = page.downgrade();
    glib::timeout_add_local_once(Duration::from_millis(wait), move || {
        if let Some(page) = page.upgrade() {
            then(&page);
        }
    });
}

fn refreshes(page: &Page) {
    let weak = page.downgrade();
    page.on_refresh(move || {
        let Some(page) = weak.upgrade() else { return };
        page.set_refreshing(true);
        after(&page, 1200, |page| page.set_refreshing(false));
    });
}

pub fn first(window: &Window, tab: Tab) -> Page {
    match tab {
        Tab::Home => home(window),
        Tab::Search => pieces(window),
        Tab::Library => library(window),
    }
}

fn home(window: &Window) -> Page {
    let page = Page::new(window, screens::title(Tab::Home));
    let whole = gtk::Box::builder().orientation(gtk::Orientation::Vertical).margin_bottom(18).build();
    let playlists = shelf::new(tr!(home_playlists), &store((0..8).map(playlist)), Some("win.library::playlists"), None);
    whole.append(&offline::note(&window.state(), tr!(home_offline)));
    whole.append(&playlists);
    let albums = store((0..200).map(album));
    whole.append(&shelf::new(tr!(home_new), &albums, Some("win.library::albums"), Some(song_menu())));
    whole.append(&shelf::new(
        tr!(library_tab_artists),
        &store((0..12).map(artist)),
        Some("win.library::artists"),
        None,
    ));
    whole.append(&shelf::new("Two of them", &store((0..2).map(album)), None, None));
    whole.append(&shelf::new("Nothing in it, so it isn't there", &store([]), None, None));
    page.set_body(&whole);
    page.loader().ready();
    refreshes(&page);
    page.set_main(&playlists);
    page
}

fn library(window: &Window) -> Page {
    let page = Page::new(window, screens::title(Tab::Library));
    let parts = adw::ViewStack::new();
    let scrolled = |child: &gtk::Widget| {
        gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(child).build()
    };
    let playlists = list::rows(
        &store((0..PLAYLISTS.len()).map(playlist)),
        ListOptions { menu: Some(song_menu()), swiped: Some(std::rc::Rc::new(|_| {})), ..Default::default() },
    );
    parts.add_titled(&scrolled(playlists.upcast_ref()), Some("playlists"), tr!(library_tab_playlists));
    let artists = list::rows(&store((0..60).map(artist)), ListOptions::default());
    parts.add_titled(&scrolled(artists.upcast_ref()), Some("artists"), tr!(library_tab_artists));
    let albums = list::grid(&store((0..400).map(album)), ListOptions { menu: Some(song_menu()), ..Default::default() });
    parts.add_titled(&scrolled(albums.upcast_ref()), Some("albums"), tr!(library_tab_albums));
    let switcher = switcher::new(&parts);
    let find = gtk::SearchBar::builder().child(&gtk::SearchEntry::builder().hexpand(true).build()).build();
    let whole = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    whole.append(&find);
    whole.append(&switcher);
    whole.append(&parts);
    parts.set_vexpand(true);
    // Its lists scroll by themselves, so not `set_body`.
    page.loader().set_content(&whole);
    after(&page, 600, |page| page.loader().ready());

    page.add_button(
        &gtk::Button::builder().icon_name("list-add-symbolic").tooltip_text(tr!(library_create_playlist)).build(),
    );
    let bar = find.clone();
    page.on_search(move || bar.set_search_mode(true));
    page.on_show(move |part| {
        find.set_search_mode(false);
        parts.set_visible_child_name(part);
        if let Some(scroller) = parts.visible_child().and_downcast::<gtk::ScrolledWindow>() {
            scroller.vadjustment().set_value(0.0);
        }
    });
    refreshes(&page);
    page.set_main(&playlists);
    page
}

pub fn page(window: &Window, route: &Route) -> Page {
    match route {
        Route::Album(n) => {
            let n: usize = n.parse().unwrap_or(0);
            let (title, by) = ALBUMS[n % ALBUMS.len()];
            let songs = (0..12).map(|i| {
                let item = song(i);
                item.set_cover(None::<gdk::Paintable>);
                item.set_number(i as u32 + 1);
                item.set_icon("");
                item.set_subtitle(if i % 5 == 0 { "" } else { by });
                item.set_playing(i == 2);
                item
            });
            collection(window, title, &format!("{by} · 2019 · {}", tr!(library_songs, count = 12)), n, store(songs))
        }
        Route::Playlist(n) => {
            let n = n.parse::<usize>().unwrap_or(0) % PLAYLISTS.len();
            let (title, songs) = PLAYLISTS[n];
            if songs == 0 {
                let page = Page::new(window, title);
                let add = gtk::Button::with_label("Find some music");
                add.set_action_name(Some("win.search"));
                let empty = ("audio-x-generic-symbolic", tr!(library_empty));
                after(&page, 100, move |page| page.loader().empty(empty.0, empty.1, "It's yours to fill.", Some(&add)));
                return page;
            }
            let items = store((0..songs as usize).map(song));
            collection(window, title, &tr!(library_songs, count = songs), n + 20, items)
        }
        Route::Artist(n) => {
            let n: usize = n.parse().unwrap_or(0);
            let title = ALBUMS[n % ALBUMS.len()].1;
            let page = Page::new(window, title);
            let whole = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
            whole.append(&shelf::new(tr!(artist_albums), &store((0..9).map(|i| album(i + n))), None, None));
            whole.append(&shelf::new(tr!(artist_appears_on), &store((0..3).map(album)), None, None));
            page.set_body(&whole);
            page.loader().ready();
            page
        }
        Route::Stock(piece) => piece_page(window, piece),
        other => {
            let page =
                Page::new(window, if *other == Route::Downloads { tr!(downloads_title) } else { "Another page" });
            page.loader().empty("folder-download-symbolic", tr!(downloads_nothing), tr!(downloads_nothing_hint), None);
            page
        }
    }
}

fn collection(window: &Window, title: &str, about: &str, art: usize, items: gio::ListStore) -> Page {
    let page = Page::new(window, title);
    let hero = Hero::new();
    hero.title.set_label(title);
    hero.about.set_label(about);
    hero.cover.set_paintable(cover(art));
    // Albums and playlists with a picture have its colours; those without have the theme's.
    if let Some(texture) = cover(art).and_downcast::<gdk::Texture>() {
        let tinted = page.tinted().clone();
        glib::spawn_future_local(async move {
            if let Ok(look) = theme::read_texture(&art.to_string(), texture, Format::Other).await {
                tinted.show(Some(look));
            }
        });
    }
    let content = adw::ButtonContent::builder()
        .icon_name("media-playlist-shuffle-symbolic")
        .label(tr!(common_shuffle_play))
        .build();
    let shuffle = gtk::Button::builder().child(&content).css_classes(["pill", "suggested-action"]).build();
    shuffle.set_action_target_value(Some(&"Shuffled".to_variant()));
    shuffle.set_action_name(Some("win.pretend"));
    let more = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text(tr!(common_more))
        .css_classes(["circular", "flat"])
        .valign(gtk::Align::Center)
        .build();
    more.set_menu_model(song_menu()(&song(0)).as_ref());
    hero.buttons.append(&shuffle);
    hero.buttons.append(&more);
    page.add_button(&fit::button(tr!(playlist_done), "object-select-symbolic"));
    let window = window.downgrade();
    let inside = gio::ListStore::new::<Item>();
    (0..5).for_each(|i| inside.append(&song(i)));
    let top = gtk::Box::new(gtk::Orientation::Vertical, 0);
    top.append(&hero.widget);
    top.append(&tiles::new(title, &inside));
    let items = list::rows(
        &items,
        ListOptions {
            header: Some(top.upcast()),
            menu: Some(song_menu()),
            activate: Some(Box::new(move |item| {
                if let Some(window) = window.upgrade() {
                    window.toasts().say(&format!("Playing {}", item.title()));
                }
            })),
            ..Default::default()
        },
    );
    page.set_body(&items);
    page.set_main(&shuffle);
    after(&page, 150, |page| page.loader().ready());
    refreshes(&page);
    page
}

/// Every state there is, in the Search tab.
fn pieces(window: &Window) -> Page {
    let page = Page::new(window, screens::title(Tab::Search));
    let entry = gtk::SearchEntry::builder().hexpand(true).placeholder_text(tr!(search_hint)).build();
    page.set_title_widget(&adw::Clamp::builder().maximum_size(400).child(&entry).build());
    let find = entry.clone();
    page.on_search(move || {
        find.grab_focus();
    });
    let whole = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(24).build();
    for edge in ["margin-top", "margin-bottom", "margin-start", "margin-end"] {
        whole.set_property(edge, 18);
    }

    let faces = gtk::Box::builder().spacing(12).build();
    for (n, colour) in seidr_core::palette::Choice::ALL.into_iter().filter(|c| c.hue().is_some()).enumerate() {
        let face = crate::widgets::avatar::new(36);
        crate::widgets::avatar::show(&face, colour.key(), colour, cover(n).filter(|_| n % 4 == 3).as_ref());
        faces.append(&face);
    }
    whole.append(&faces);

    let states = adw::PreferencesGroup::builder().title("States").build();
    for (name, title) in [
        ("loading", "Loading for ever"),
        ("failed", "Failed, and works the second time"),
        ("empty", "Nothing there"),
        ("rows", "Rows in every state"),
        ("wrapped", "Wrapped! in every year's look"),
    ] {
        let row = adw::ActionRow::builder().title(title).activatable(true).build();
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        row.connect_activated(move |row| nav::open(row, &format!("stock:{name}")));
        states.add(&row);
    }
    whole.append(&states);

    let switches = adw::PreferencesGroup::builder().title("The window").build();
    let state = window.state();
    let online = adw::SwitchRow::builder().title("Server in reach").build();
    state.bind_property("online", &online, "active").sync_create().bidirectional().build();
    let queued = adw::SwitchRow::builder().title("Something in the queue").build();
    state.playing().bind_property("queued", &queued, "active").sync_create().bidirectional().build();
    switches.add(&online);
    switches.add(&queued);
    for (label, kind) in [("Somebody else", Kind::GrownUp), ("A kid", Kind::Kid), ("A guest", Kind::Guest)] {
        let row = adw::ButtonRow::builder().title(label).build();
        row.connect_activated(glib::clone!(
            #[weak]
            window,
            move |_| window.state().set_account(Some(person(kind, label)))
        ));
        switches.add(&row);
    }
    whole.append(&switches);

    let messages = adw::PreferencesGroup::builder().title("Messages").build();
    type Say = fn(&Window);
    let says: [(&str, Say); 5] = [
        ("Applied, with Undo", |w| {
            let undone = w.downgrade();
            let undo = move || {
                if let Some(w) = undone.upgrade() {
                    w.toasts().say("Undone");
                }
            };
            w.toasts().edited(
                &Edit::Applied,
                &tr!(playlist_removed_from, playlist = "Morning Mix"),
                Some(Box::new(undo)),
            );
        }),
        ("Applied, for good", |w| w.toasts().edited(&Edit::Applied, tr!(playlist_order_saved), None)),
        ("Queued", |w| w.toasts().edited(&Edit::Queued, "", None)),
        ("Conflict", |w| w.toasts().edited(&Edit::Conflict, "", None)),
        ("Failed", |w| w.toasts().edited(&Edit::Failed("the server said <no> & hung up".into()), "", None)),
    ];
    for (label, say) in says {
        let row = adw::ButtonRow::builder().title(label).build();
        row.connect_activated(glib::clone!(
            #[weak]
            window,
            move |_| say(&window)
        ));
        messages.add(&row);
    }
    whole.append(&messages);
    page.set_body(&adw::Clamp::builder().maximum_size(640).child(&whole).build());
    page.set_main(&entry);
    page.loader().ready();
    page
}

fn numbers() -> Stats {
    let top = |names: &[&str]| -> Vec<Top> {
        let one = |n: &&str| Top { id: None, name: (*n).to_owned(), artist: None, plays: Some(12) };
        names.iter().map(one).collect()
    };
    Stats {
        from: None,
        to: None,
        finished: true,
        minutes: Some(21600),
        genres: Some(11),
        top_songs: top(&SONGS[..5]),
        top_artists: top(&["Åsa Öberg", "The Tin Men", "Nadia Okafor", "王小明", "Neon Harbour"]),
        top_albums: vec![],
        top_genres: top(&["Folk", "Electronic"]),
        months: vec![],
        top_day: None,
    }
}

fn piece_page(window: &Window, piece: &str) -> Page {
    let page = Page::new(window, piece);
    match piece {
        "loading" => {}
        "failed" => {
            let weak = page.downgrade();
            page.loader().on_retry(move || {
                if let Some(page) = weak.upgrade() {
                    page.loader().loading();
                    after(&page, 800, |page| page.loader().ready());
                }
            });
            page.set_body(&gtk::Button::builder().label("There it is.").halign(gtk::Align::Center).build());
            after(&page, 500, |page| page.loader().failed(&Error::OutOfReach { why: Why::Connect, sent: false }));
        }
        "wrapped" => {
            let years = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18).margin_top(18).build();
            for year in 2020..=2031 {
                let row = adw::WrapBox::builder().child_spacing(18).line_spacing(18).align(0.5).build();
                let cover = Cover::new(160);
                cover.set_paintable(Some(wrapped::cover::YearCover::new(year)));
                row.append(&cover);
                let banner = wrapped::banner::banner(year, &format!("Wrapped! {year}"), "0");
                banner.set_size_request(420, -1);
                row.append(&banner);
                let card = CardView::new();
                card.set_size_request(320, 160);
                let node = wrapped::card::summary(year, &numbers(), Rc::new(|| None), true);
                let drawn = |node| Drawn {
                    node,
                    size: wrapped::card::size(true),
                    radius: 16.0,
                    name: format!("Wrapped-{year}"),
                    about: String::new(),
                };
                card.set_card(node.map(drawn));
                row.append(&card);
                years.append(&row);
            }
            page.set_body(&years);
            page.loader().ready();
        }
        "empty" => {
            page.loader().empty("audio-x-generic-symbolic", tr!(downloads_nothing), tr!(downloads_nothing_hint), None)
        }
        _ => {
            let make = |n: usize, title: &str, change: fn(&Item)| {
                let item = song(n);
                item.set_title(title);
                change(&item);
                item
            };
            let items = store([
                make(0, "An ordinary one", |_| {}),
                make(1, "Playing", |i| i.set_playing(true)),
                make(2, "Can't be played", |i| i.set_available(false)),
                make(3, "Downloaded", |i| {
                    i.set_badge("seidr-downloaded-symbolic");
                    i.set_badge_label(tr!(common_downloaded));
                }),
                make(6, "No picture", |_| {}),
                make(4, "No second line", |i| i.set_subtitle("")),
                make(5, "By number", |i| {
                    i.set_number(7);
                    i.set_icon("");
                }),
                make(5, "By number, playing", |i| {
                    i.set_number(8);
                    i.set_icon("");
                    i.set_playing(true);
                }),
                make(7, "An artist", |i| i.set_round(true)),
                make(8, SONGS[4], |i| i.set_subtitle(ALBUMS[2].0)),
                make(6, "A built-in playlist", |i| {
                    i.set_icon("seidr-compass-symbolic");
                    i.set_sign(true);
                }),
            ]);
            let list = list::rows(&items, ListOptions { menu: Some(song_menu()), ..Default::default() });
            // They can all be moved, by the handle or with Alt and the arrows.
            let reorder = Reorder::new(&list, &items);
            reorder.set_on(true);
            list.connect_destroy(move |_| reorder.set_on(false));
            page.set_body(&list);
            page.loader().ready();
        }
    }
    page
}

fn person(kind: Kind, name: &str) -> Account {
    Account {
        id: name.into(),
        name: name.into(),
        server: Some("music.example.org".into()),
        kind,
        picture: (kind == Kind::GrownUp).then(|| cover(9)).flatten(),
        colour: seidr_core::palette::Choice::Violet,
    }
}

/// Fills the window with it.
pub fn dress(window: &Window) {
    window.be_the_gallery();
    let playing = window.state().playing();
    let queue: Vec<usize> = vec![0, 0, 1, 1, 1, 2, 4, 5, 5, 7];
    let at = Rc::new(RefCell::new(0usize));
    let art: Vec<QueuedArt> = queue
        .iter()
        .enumerate()
        .map(|(i, album)| QueuedArt {
            key: i.to_string(),
            album_id: Some(album.to_string()),
            cover: Some(album.to_string()),
        })
        .collect();
    let go = Rc::new(glib::clone!(
        #[strong]
        playing,
        #[strong]
        at,
        #[strong]
        queue,
        move |to: usize| {
            *at.borrow_mut() = to;
            playing.set_title(SONGS[to % SONGS.len()]);
            playing.set_artist(ALBUMS[queue[to]].1);
            playing.set_cover(cover(queue[to]));
            playing.set_duration(200.0 + 17.0 * to as f64);
            playing.set_position(if to == 0 { 73.0 } else { 0.0 });
        }
    ));
    go(0);
    playing.set_queued(true);
    playing.set_playing(true);

    // The covers, moved by a swipe or by the buttons.
    let pager = CoverPager::new(
        |id, to| to.set_paintable(id.and_then(|id| id.parse().ok()).and_then(cover)),
        glib::clone!(
            #[strong]
            go,
            move |key| go(key.parse().unwrap_or(0))
        ),
    );
    pager.show(art.clone(), 0, true);
    let step = glib::clone!(
        #[strong]
        pager,
        #[strong]
        at,
        #[strong]
        go,
        move |by: isize| {
            let to = (*at.borrow()).saturating_add_signed(by).min(art.len() - 1);
            go(to);
            pager.show(art.clone(), to, false);
        }
    );
    let back = step.clone();
    window.add_action_entries([
        gio::ActionEntry::builder("play-pause")
            .activate(|w: &Window, _, _| {
                let playing = w.state().playing();
                playing.set_playing(!playing.playing());
            })
            .build(),
        gio::ActionEntry::builder("next").activate(move |_: &Window, _, _| step(1)).build(),
        gio::ActionEntry::builder("previous").activate(move |_: &Window, _, _| back(-1)).build(),
        gio::ActionEntry::builder("seek")
            .parameter_type(Some(glib::VariantTy::DOUBLE))
            .activate(|w: &Window, _, to| {
                if let Some(to) = to.and_then(|to| to.get::<f64>()) {
                    w.state().playing().set_position(to);
                }
            })
            .build(),
        gio::ActionEntry::builder("pretend")
            .parameter_type(Some(glib::VariantTy::STRING))
            .activate(|w: &Window, _, what| w.toasts().say(what.and_then(|w| w.str()).unwrap_or_default()))
            .build(),
        gio::ActionEntry::builder("who").activate(|w: &Window, _, _| w.toasts().say("Who's listening?")).build(),
        gio::ActionEntry::builder("sign-in-device").activate(|_: &Window, _, _| {}).build(),
        gio::ActionEntry::builder("sign-out")
            .activate(|w: &Window, _, _| w.state().set_account(None::<Account>))
            .build(),
        gio::ActionEntry::builder("new-playlist").activate(|w: &Window, _, _| w.toasts().say("New playlist")).build(),
    ]);
    window.state().set_account(Some(person(Kind::GrownUp, "Ingrid")));

    now_playing(window, &pager);
    let end = window.bar_end();
    for (icon, tooltip, action) in [
        ("emote-love-symbolic", tr!(menu_love), "win.pretend::Loved"),
        ("seidr-queue-symbolic", tr!(queue_title), "win.queue"),
        ("audio-volume-high-symbolic", "Volume", "win.pretend::Volume"),
    ] {
        let button =
            gtk::Button::builder().icon_name(icon).tooltip_text(tooltip).css_classes(["flat", "circular"]).build();
        button.set_detailed_action_name(action);
        if let Some(end) = &end {
            end.append(&button);
        }
    }
}

/// Stand-ins for what job A6 builds, to try the sheets with.
fn now_playing(window: &Window, pager: &CoverPager) {
    let round = |icon: &str, tooltip: &str, action: &str| {
        let button = gtk::Button::builder().icon_name(icon).tooltip_text(tooltip).css_classes(["circular"]).build();
        button.set_detailed_action_name(action);
        button.set_valign(gtk::Align::Center);
        button
    };
    let closing = |title: &str| {
        let header = adw::HeaderBar::builder().title_widget(&adw::WindowTitle::new(title, "")).build();
        let close = gtk::Button::builder()
            .icon_name("go-down-symbolic")
            .tooltip_text(tr!(common_close))
            .action_name("win.back")
            .build();
        header.pack_start(&close);
        header
    };

    let play = round("media-playback-start-symbolic", tr!(shortcuts_play_pause), "win.play-pause");
    play.set_css_classes(&["circular", "suggested-action", "play"]);
    let buttons = gtk::Box::builder().spacing(12).halign(gtk::Align::Center).build();
    buttons.append(&round("media-skip-backward-symbolic", tr!(player_previous), "win.previous"));
    buttons.append(&play);
    buttons.append(&round("media-skip-forward-symbolic", tr!(player_next), "win.next"));
    buttons.append(&round("seidr-queue-symbolic", tr!(queue_title), "win.queue"));
    let link = round("media-optical-cd-audio-symbolic", tr!(menu_go_to_album), "nav.open::album:3");
    buttons.append(&link);
    let hide = round("list-remove-symbolic", "A button that takes itself away", "win.pretend::Gone");
    hide.connect_clicked(|b| b.set_visible(false));
    buttons.append(&hide);
    let whole =
        gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(24).valign(gtk::Align::Center).build();
    whole.append(&adw::Clamp::builder().maximum_size(420).child(pager).build());
    whole.append(&adw::Clamp::builder().maximum_size(420).child(&scrubber(window)).build());
    whole.append(&buttons);
    let view = adw::ToolbarView::builder().content(&whole).build();
    view.add_top_bar(&closing(tr!(nav_now_playing)));
    window.set_sheet(Layer::NowPlaying, &view, &play);

    let queue =
        list::rows(&store((0..30).map(song)), ListOptions { menu: Some(song_menu()), ..ListOptions::default() });
    let scroller = gtk::ScrolledWindow::builder()
        .child(&adw::ClampScrollable::builder().maximum_size(800).child(&queue).build())
        .build();
    let view = adw::ToolbarView::builder().content(&scroller).build();
    view.add_top_bar(&closing(tr!(queue_title)));
    window.set_sheet(Layer::Queue, &view, &queue);

    let big = Cover::new(0);
    big.set_paintable(cover(0));
    big.set_valign(gtk::Align::Center);
    let view =
        adw::ToolbarView::builder().content(&adw::Clamp::builder().maximum_size(700).child(&big).build()).build();
    view.add_top_bar(&closing(""));
    window.set_sheet(Layer::Art, &view, &view);
}

/// Rolls and settles with the play button, and stays where it's put.
fn scrubber(window: &Window) -> Scrubber {
    let bar = Scrubber::new(|_, _| (), |_| ());
    bar.set_length(225.0);
    bar.set_position(80.0, 0.0);
    let playing = window.state().playing();
    bar.add_tick_callback(move |bar, _| {
        bar.set_playing(playing.playing());
        bar.set_position(bar.shown(), 1.0 / 60.0);
        glib::ControlFlow::Continue
    });
    bar
}

/// Something in every part, so their order and Advanced can be seen.
pub fn fill_preferences(to: &Preferences) {
    use Part::*;
    use Shown::*;
    let link = |part, title: &str, hint: &str, icon, shown| to.add(part, &preferences::link(title, hint, icon), shown);
    let switch =
        |part, title: &str, hint: &str, icon, shown| to.add(part, &preferences::switch(title, hint, icon), shown);
    link(Accounts, tr!(accounts_switch), tr!(accounts_switch_hint), "system-switch-user-symbolic", Always);
    switch(Accounts, tr!(accounts_ask), tr!(accounts_ask_hint), "avatar-default-symbolic", Always);
    switch(Appearance, tr!(settings_theme_here), tr!(settings_theme_here_hint), "computer-symbolic", Advanced);
    link(Visualiser, tr!(settings_vis_item), tr!(settings_vis_item_hint), "seidr-playing-symbolic", Advanced);
    switch(Playback, tr!(settings_keep_awake), tr!(settings_keep_awake_hint), "display-brightness-symbolic", Advanced);
    switch(Playback, tr!(settings_one_queue), tr!(settings_one_queue_hint), "seidr-queue-symbolic", Advanced);
    link(
        Playback,
        tr!(settings_downloads_storage),
        tr!(settings_downloads_storage_hint),
        "folder-download-symbolic",
        Always,
    );
    link(Connection, tr!(settings_client_cert), tr!(settings_client_cert_hint), "auth-smartcard-symbolic", Advanced);
    link(KidsAndGuests, tr!(kids_add), "", "contact-new-symbolic", Always);
    link(Library, tr!(deleted_playlists), tr!(deleted_playlists_summary), "user-trash-symbolic", Advanced);
    switch(
        Reporting,
        tr!(settings_report_problems),
        tr!(settings_report_problems_hint),
        "dialog-warning-symbolic",
        Advanced,
    );
}
