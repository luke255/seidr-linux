//! What an album's, a playlist's and a built-in playlist's page have in common: the picture, the facts, Play and Shuffle,
//! and the songs. Also what keeps any page up to date.

use std::{
    cell::{OnceCell, RefCell},
    rc::Rc,
};

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::{load, picture_card::Card, route::Route, server::model::Song, sync::Source};
use seidr_engine::bus::Edited;
use seidr_i18n::tr;

use super::{Going, Held, follow, full_art, go, line, pictures, songs::Songs, star};
use crate::{
    backend,
    downloads::DownloadSwitch,
    listening::{self, Strip, Which},
    page::Page,
    picture_card,
    state::Kind,
    theme,
    widgets::{
        hero::Hero,
        list::{self, ListOptions},
        reorder::Reorder,
    },
    window::Window,
    wrapped,
};

pub struct Collection {
    pub page: glib::WeakRef<Page>,
    pub window: glib::WeakRef<Window>,
    pub hero: Hero,
    /// Under the hero, over the songs, and scrolls away with them.
    pub under: gtk::Box,
    pub songs: Rc<Songs>,
    list: glib::WeakRef<gtk::ListView>,
    pub going: Going,
    /// Play and Shuffle, if there's anything to play with.
    buttons: Vec<gtk::Button>,
    /// What the picture shows, and what's bringing it.
    covers: RefCell<(Vec<String>, Option<Held>)>,
    colour: RefCell<(Option<String>, Option<Held>)>,
    starred: RefCell<Option<(gtk::Button, Held)>>,
    more: OnceCell<(gtk::MenuButton, gio::Menu)>,
    /// Moves the songs about, for a playlist they can be moved in.
    pub reorder: Rc<Reorder>,
    download: RefCell<Option<Rc<DownloadSwitch>>>,
    /// What it is as a picture, for Share as picture.
    card: Rc<RefCell<Option<Card>>>,
    /// The part of the menu it's in.
    share: OnceCell<gio::Menu>,
}

impl Collection {
    /// `shuffle` first, or Play. `headings`: the songs come in parts.
    pub fn new(window: &Window, kind: &str, shuffle: bool, headings: bool) -> (Page, Rc<Self>) {
        let page = Page::new(window, kind);
        let hero = Hero::new();
        let songs = Songs::new(window);
        let mut buttons = vec![];
        for (shuffles, first) in [(shuffle, true), (!shuffle, false)] {
            buttons.push(play_button(&songs, shuffles, first));
        }
        for button in &buttons {
            hero.buttons.append(button);
        }
        let items: gio::ListModel = if headings { songs.parts.clone().upcast() } else { songs.first().upcast() };
        let menu = songs.menu(&page);
        let (whole, under) = (
            gtk::Box::new(gtk::Orientation::Vertical, 0),
            gtk::Box::builder().orientation(gtk::Orientation::Vertical).visible(false).build(),
        );
        whole.append(&hero.widget);
        whole.append(&under);
        let list = list::rows(
            &items,
            ListOptions {
                header: Some(whole.upcast()),
                menu: Some(menu),
                swiped: Some(songs.swiped()),
                dragged: Some(songs.dragged()),
                dropped: None,
                deleted: Some(songs.deleted()),
                activate: Some(songs.activate()),
                headings,
            },
        );
        let reorder = Reorder::new(&list, &songs.first());
        page.set_body(&list);
        page.title_is(&hero.title);
        match buttons.first() {
            Some(first) => page.set_main(first),
            None => page.set_main(&list),
        }
        let this = Rc::new(Self {
            page: page.downgrade(),
            window: window.downgrade(),
            hero,
            under,
            songs,
            list: list.downgrade(),
            going: Going::default(),
            buttons,
            covers: RefCell::default(),
            colour: RefCell::default(),
            starred: RefCell::default(),
            more: OnceCell::new(),
            reorder,
            download: RefCell::default(),
            card: Rc::default(),
            share: OnceCell::new(),
        });
        if let Ok(engine) = backend::engine() {
            let weak = Rc::downgrade(&this);
            this.going.keep(follow(engine.downloads.watch(), move |_| {
                if let Some(this) = weak.upgrade() {
                    this.mark();
                }
            }));
        }
        let weak = Rc::downgrade(&this);
        this.hero.on_cover(move || {
            let Some(this) = weak.upgrade() else { return };
            let ids = this.covers.borrow().0.clone();
            if let Some(window) = this.window.upgrade().filter(|_| !ids.is_empty()) {
                let year = ids.first().and_then(|id| wrapped::cover::year(id)).map(theme::ArtLook::wrapped);
                let look = year.or_else(|| this.colour.borrow().0.as_deref().and_then(theme::cached));
                full_art::open(&window, &ids, look);
            }
        });
        (page, this)
    }

    /// Says who else is playing from here, under the facts and on their songs.
    pub fn show_listeners(&self, which: Which) {
        let strip = Strip::new(which.clone());
        let Some(whole) = self.under.parent().and_downcast::<gtk::Box>() else { return };
        whole.insert_child_after(&strip.widget, Some(&self.hero.widget));
        let songs = Rc::downgrade(&self.songs);
        let strip = Rc::new(strip);
        // The header isn't mapped while it's scrolled out of sight, and the rows still show who's on them.
        if let Some(page) = self.page.upgrade() {
            listening::watch(&page, move |_, others| {
                let here = which(others);
                strip.show(&here, others);
                if let Some(songs) = songs.upgrade() {
                    songs.set_listeners(&here);
                }
            });
        }
    }

    /// The title and the facts, and whether anything here can be played.
    pub fn say(&self, title: &str, facts: &str) {
        if let Some(page) = self.page.upgrade() {
            page.set_title(title);
        }
        self.hero.title.set_label(title);
        self.hero.about.set_label(facts);
        self.hero.about.set_visible(!facts.is_empty());
    }

    pub fn to_top(&self) {
        if let Some(list) = self.list.upgrade() {
            list.scroll_to(0, gtk::ListScrollFlags::NONE, None);
        }
    }

    /// The keyboard on the first song.
    pub fn to_first_song(&self) {
        if let Some(list) = self.list.upgrade() {
            list.scroll_to(1, gtk::ListScrollFlags::FOCUS, None);
        }
    }

    /// Whether a kid's looking, or the guest.
    pub fn kid(&self) -> bool {
        self.window.upgrade().and_then(|w| w.state().kind()).is_some_and(Kind::is_limited)
    }

    /// Whether all of it's here, whoever asked for it.
    fn mark(&self) {
        let Ok(engine) = backend::engine() else { return };
        let here = engine.downloads.shown();
        self.hero.here.set_visible(self.songs.all(|s| here.is_here(&s.id)));
    }

    /// Puts Download in the page's menu, or follows a new name. Not for the guest account.
    /// `cover`: one of its own, which can be used as your picture.
    pub fn offer(&self, source: Source, cover: Option<&str>) {
        let Some(window) = self.window.upgrade().filter(|w| w.state().kind() != Some(Kind::Guest)) else { return };
        if let Some(there) = &*self.download.borrow() {
            there.has_cover(&window, cover);
            return there.is_now(source);
        }
        if let Some((button, menu)) = self.more()
            && let Some(switch) = DownloadSwitch::new(&window, button, source)
        {
            switch.has_cover(&window, cover);
            menu.append_section(None, &switch.own);
            self.download.replace(Some(switch));
        }
    }

    /// Puts Share as picture in the page's menu, or what it's to show now, or takes it out again. Anybody can.
    pub fn offer_picture(&self, card: Option<Card>) {
        let on = card.is_some();
        if self.card.replace(card).is_some() == on {
            return;
        }
        let put = |part: &gio::Menu| part.append(Some(tr!(menu_share_picture)), Some("card.share"));
        if let Some(part) = self.share.get() {
            return if on { put(part) } else { part.remove_all() };
        }
        let (Some(page), Some((_, menu))) = (self.page.upgrade(), self.more()) else { return };
        let part = gio::Menu::new();
        put(&part);
        // First, however late it comes.
        menu.insert_section(0, None, &part);
        let (actions, action) = (gio::SimpleActionGroup::new(), gio::SimpleAction::new("share", None));
        let (window, card) = (self.window.clone(), self.card.clone());
        action.connect_activate(move |_, _| {
            let card = card.borrow().clone();
            if let Some((window, card)) = window.upgrade().zip(card) {
                picture_card::share(&window, card);
            }
        });
        actions.add_action(&action);
        page.insert_action_group("card", Some(&actions));
        self.share.set(part).ok();
    }

    /// The page's ⋮ and its menu, there once something wants a part of it.
    pub fn more(&self) -> Option<&(gtk::MenuButton, gio::Menu)> {
        if self.more.get().is_none() {
            let (page, menu) = (self.page.upgrade()?, gio::Menu::new());
            let button = gtk::MenuButton::builder()
                .icon_name("view-more-symbolic")
                .tooltip_text(tr!(common_more))
                .menu_model(&menu)
                .build();
            page.add_button(&button);
            self.more.set((button, menu)).ok();
        }
        self.more.get()
    }

    /// Whether it plays at all: a folder that only keeps its playlists together doesn't.
    pub fn set_plays(&self, plays: bool) {
        for button in &self.buttons {
            button.set_visible(plays);
        }
    }

    /// The songs are being moved about: nothing else can be done meanwhile.
    pub fn set_moving(&self, on: bool) {
        self.songs.moving.set(on);
        if let Some((star, _)) = &*self.starred.borrow() {
            star.set_visible(!on);
        }
        if let Some((more, _)) = self.more.get() {
            more.set_visible(!on);
        }
        for button in &self.buttons {
            button.set_sensitive(!on && !self.songs.is_empty());
        }
        self.reorder.set_on(on);
    }

    /// After the songs have been put in.
    pub fn can_play(&self, songs: &[Song]) {
        self.mark();
        for button in &self.buttons {
            button.set_sensitive(!self.songs.moving.get() && songs.iter().any(|s| !s.locked));
        }
    }

    /// One picture, or a mosaic. The page takes the colours of `own`, a cover, and keeps the theme's without one.
    pub fn picture(&self, ids: Vec<String>, own: Option<&str>) {
        if self.covers.borrow().0 != ids {
            // What's drawn here, for want of any, is no art to show.
            self.hero.cover_does(Some(tr!(collection_show_art)).filter(|_| !ids.is_empty()));
            let held = pictures::fill(&self.hero.cover, &ids, pictures::Size::Page);
            self.covers.replace((ids, Some(held)));
        }
        if self.colour.borrow().0.as_deref() != own {
            let Some(page) = self.page.upgrade() else { return };
            let held = own.and_then(|id| pictures::colour(&page, id));
            if own.is_none() {
                page.tinted().show(None);
            }
            self.colour.replace((own.map(str::to_owned), held));
        }
    }

    /// Puts the star in the header, once. Not for the guest account, which changes nothing.
    pub fn star(&self, what: seidr_core::star::Starrable) {
        let (Some(window), Some(page)) = (self.window.upgrade(), self.page.upgrade()) else { return };
        if self.starred.borrow().is_some() || window.state().kind() == Some(Kind::Guest) {
            return;
        }
        if let Some((button, held)) = star::button(&window, what) {
            // What's put in first is at the very end, and that's the ⋮.
            self.more();
            page.add_button(&button);
            self.starred.replace(Some((button, held)));
        }
    }
}

/// Play or Shuffle for all of `songs`: the page's main button says what it does, the other's just its picture.
pub fn play_button_like(shuffles: bool, first: bool) -> gtk::Button {
    let (icon, words) = if shuffles {
        ("media-playlist-shuffle-symbolic", tr!(common_shuffle_play))
    } else {
        ("media-playback-start-symbolic", if first { tr!(common_play) } else { tr!(common_play_in_order) })
    };
    let button = if first {
        let content = adw::ButtonContent::builder().icon_name(icon).label(words).can_shrink(true).build();
        gtk::Button::builder().child(&content).css_classes(["pill", "suggested-action"]).build()
    } else {
        gtk::Button::builder().icon_name(icon).tooltip_text(words).css_classes(["circular", "play-other"]).build()
    };
    button.set_valign(gtk::Align::Center);
    button
}

fn play_button(songs: &Rc<Songs>, shuffles: bool, first: bool) -> gtk::Button {
    let button = play_button_like(shuffles, first);
    let songs = Rc::downgrade(songs);
    button.connect_clicked(move |_| {
        if let Some(songs) = songs.upgrade() {
            songs.play_all(shuffles);
        }
    });
    button
}

/// `load(quiet)` when asked for (F5, Try again) and, quietly, whenever what's shown may have changed: the music, `edits`
/// to a playlist, and the server coming back.
pub fn keep_fresh<T: 'static>(
    page: &Page,
    this: &Rc<T>,
    going: fn(&T) -> &Going,
    which: load::Page,
    edits: Option<String>,
    load: fn(&Rc<T>, bool),
) {
    let Ok(engine) = backend::engine() else { return };
    // The page holds `this`, which holds none of the page.
    let ask = this.clone();
    page.on_refresh(move || load(&ask, false));
    let ask = Rc::downgrade(this);
    page.loader().on_retry(move || {
        if let Some(this) = ask.upgrade() {
            load(&this, false);
        }
    });

    let (weak, mut reloads) = (Rc::downgrade(this), engine.reloads(which));
    going(this).keep(go(async move {
        while reloads.next().await.is_some() {
            let Some(this) = weak.upgrade() else { return };
            load(&this, true);
        }
    }));
    let (weak, mut status) = (Rc::downgrade(this), engine.status.watch());
    going(this).keep(go(async move {
        let mut returns = status.borrow_and_update().returns;
        while status.changed().await.is_ok() {
            let now = status.borrow_and_update().returns;
            if std::mem::replace(&mut returns, now) != now {
                let Some(this) = weak.upgrade() else { return };
                load(&this, true);
            }
        }
    }));
    if let Some(id) = edits {
        let (weak, mut edits) = (Rc::downgrade(this), engine.bus.edits());
        going(this).keep(go(async move {
            while let Some(edit) = edits.next().await {
                if edit == Edited::Any || edit == Edited::One(id.clone()) {
                    let Some(this) = weak.upgrade() else { return };
                    load(&this, true);
                }
            }
        }));
    }
    load(this, false);
}

/// "1 hr 5 min", "48 min".
pub fn length(seconds: u32) -> String {
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    if hours > 0 { tr!(common_duration_hr_min, hours, minutes) } else { tr!(common_duration_min, minutes) }
}

/// How many songs, for a kid how many of them are approved, and how long.
pub fn facts(count: u32, songs: &[Song], seconds: u32, kid: bool) -> [String; 3] {
    let approved = songs.iter().filter(|s| !s.locked).count();
    let approved = if kid { tr!(common_approved_count, count = approved) } else { String::new() };
    [line::songs(count as usize), approved, length(seconds)]
}

/// Makes the title a link to whoever's it is.
pub fn by(hero: &Hero, name: &str, artist: Option<&str>) {
    hero.by.set_visible(!name.is_empty());
    let label = gtk::Label::builder().label(name).ellipsize(gtk::pango::EllipsizeMode::End).build();
    hero.by.set_child(Some(&label));
    hero.by.set_sensitive(artist.is_some());
    if let Some(id) = artist {
        hero.by.set_action_target_value(Some(&Route::Artist(id.to_owned()).to_string().to_variant()));
        hero.by.set_action_name(Some("nav.open"));
    }
}
