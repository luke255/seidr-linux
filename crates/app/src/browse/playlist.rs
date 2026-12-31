//! A playlist's page, and a built-in one's.

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    rc::Rc,
};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use seidr_core::{
    cover_id,
    load::{Load, Page as Which},
    picture_card::Card,
    rights::{Kind, Rights},
    route::Route,
    server::{
        Error,
        model::{Playlist, Song},
    },
    sort::{Listed, SongOrder, SongSort},
    star::Starrable,
    stock::Stock,
    sync::{Source, SourceType},
};
use seidr_engine::{editor::Outcome, library::Pictures};
use seidr_i18n::tr;

use super::{
    a_to_z,
    collection::{self, Collection},
    featured, follow,
    line::{self, Line},
    orders::Orders,
    pictures,
    play::From,
    songs,
};
use crate::{
    backend, edit,
    page::Page,
    picture_card, state,
    theme::ArtLook,
    widgets::{fit, item::Item, tiles},
    window::Window,
    wrapped::{self, backdrop::SceneView},
};

struct PlaylistPage {
    id: String,
    base: Rc<Collection>,
    orders: Orders,
    ordered: Cell<Option<SongOrder>>,
    shown: RefCell<Load<Playlist>>,
    rights: Cell<Rights>,
    /// Its parts of the page's menu (its earlier versions and deleting it are the last), and what they say.
    menu: gio::Menu,
    last: gio::Menu,
    entries: RefCell<Vec<(&'static str, &'static str)>>,
    shared: gio::SimpleAction,
    combined: gio::SimpleAction,
    /// It's featured for everyone.
    week: gio::SimpleAction,
    /// Whether they look after the server, once it's said.
    admin: Cell<bool>,
    /// A folder's playlists.
    inside: gio::ListStore,
    /// Library's Downloaded filter, there while it's on.
    only: gtk::ToggleButton,
    moving: RefCell<Option<Moving>>,
    cancel: gtk::Button,
    done: gtk::Button,
    /// A Wrapped!'s: the page has the year's look, and the story's had its chance to start by itself.
    dressed: Cell<bool>,
    offered: Cell<bool>,
}

/// Its songs are being put in another order.
struct Moving {
    /// Their ids, as the server has them.
    seen: Vec<String>,
    /// It's been said that they changed elsewhere, so what comes next takes the place of what's here.
    lost: bool,
}

pub fn playlist(window: &Window, id: &str) -> Page {
    let (page, base) = Collection::new(window, tr!(library_playlist), true, false);
    let Ok(engine) = backend::engine() else { return page };
    engine.bus.sync_source(&format!("playlist:{id}"));
    let this = Rc::new_cyclic(|weak: &std::rc::Weak<PlaylistPage>| {
        let weak = weak.clone();
        let orders = Orders::new(move |key| {
            if let (Some(this), Some(sort)) = (weak.upgrade(), SongSort::of(key)) {
                this.choose(sort);
            }
        });
        PlaylistPage {
            id: id.to_owned(),
            base,
            orders,
            ordered: Cell::default(),
            shown: RefCell::new(Load::Loading),
            rights: Cell::default(),
            menu: gio::Menu::new(),
            last: gio::Menu::new(),
            entries: RefCell::default(),
            shared: gio::SimpleAction::new_stateful("share", None, &false.to_variant()),
            combined: gio::SimpleAction::new_stateful("combine", None, &false.to_variant()),
            week: gio::SimpleAction::new_stateful("week", None, &false.to_variant()),
            admin: Cell::default(),
            inside: gio::ListStore::new::<Item>(),
            only: gtk::ToggleButton::builder()
                .label(tr!(library_downloaded))
                .css_classes(["filter"])
                .halign(gtk::Align::Start)
                .margin_start(8)
                .build(),
            moving: RefCell::default(),
            cancel: fit::button(tr!(common_cancel), "window-close-symbolic"),
            done: fit::button(tr!(playlist_done), "object-select-symbolic"),
            dressed: Cell::default(),
            offered: Cell::default(),
        }
    });
    this.done.add_css_class("suggested-action");
    this.show_ways_out(false);
    this.listen(&page);
    this.orders.button.set_visible(false);
    this.base.hero.buttons.append(&this.orders.button);
    let again = |what: fn(&PlaylistPage)| {
        let this = Rc::downgrade(&this);
        move || {
            if let Some(this) = this.upgrade() {
                what(&this);
            }
        }
    };
    let (order, look) = (again(PlaylistPage::list), again(PlaylistPage::say));
    this.base.going.keep(follow(engine.choices.watch(), move |_| order()));
    let season = look.clone();
    this.base.going.keep(follow(engine.library.pictures(), move |_| look()));
    this.base.going.keep(follow(engine.library.features(), move |_| season()));
    if window.state().kind() == Some(state::Kind::GrownUp) {
        let (kids, weak) = (engine.kids.clone(), Rc::downgrade(&this));
        let asked = engine.spawn(async move { kids.is_admin().await });
        this.base.going.keep(super::go(async move {
            let admin = asked.await == Some(true);
            if let Some(this) = weak.upgrade().filter(|_| admin) {
                this.admin.set(true);
                this.say();
            }
        }));
    }
    this.base.under.append(&this.only);
    this.base.under.append(&tiles::rows(tr!(library_tab_playlists), &this.inside));
    window.state().bind_property("only-downloaded", &this.only, "active").sync_create().bidirectional().build();
    window.state().bind_property("only-downloaded", &this.only, "visible").sync_create().build();
    let (inside, whole) = (again(PlaylistPage::show_inside), again(PlaylistPage::all));
    let (filtered, here, ordered) = (inside.clone(), inside.clone(), inside.clone());
    this.only.connect_active_notify(move |_| filtered());
    this.base.going.keep(follow(engine.library.folders(), move |_| whole()));
    this.base.going.keep(follow(engine.library.playlists(), move |_| inside()));
    this.base.going.keep(follow(engine.downloads.watch(), move |_| here()));
    this.base.going.keep(follow(engine.choices.watch(), move |_| ordered()));
    let here = id.to_owned();
    this.base.show_listeners(Rc::new(move |others| others.from_playlist(&here)));
    collection::keep_fresh(&page, &this, |this| &this.base.going, Which::Other, Some(id.to_owned()), load);
    page
}

fn load(this: &Rc<PlaylistPage>, quiet: bool) {
    let (Ok(engine), Some(page)) = (backend::engine(), this.base.page.upgrade()) else { return };
    page.set_refreshing(!quiet && this.shown.borrow().ready().is_some());
    let (library, id) = (engine.library.clone(), this.id.clone());
    let asked = engine.spawn(async move { library.playlist(&id).await });
    let weak = Rc::downgrade(this);
    this.base.going.load(async move {
        let got = asked.await.map(|seen| seen.into_inner());
        if let Some(this) = weak.upgrade() {
            this.show(got, quiet);
        }
    });
}

impl PlaylistPage {
    fn show(&self, got: Result<Playlist, Error>, quiet: bool) {
        let Some(page) = self.base.page.upgrade() else { return };
        page.set_refreshing(false);
        let before = self.shown.replace(Load::Loading);
        let now = before.clone().reloaded(got, quiet);
        let changed = now.ready() != before.ready();
        let ready = match &now {
            Load::Failed(why) => {
                page.loader().failed(why);
                false
            }
            _ => now.ready().is_some(),
        };
        self.shown.replace(now);
        if ready {
            if changed {
                self.say();
                self.list();
            }
            page.loader().ready();
            self.play_if_new();
        }
    }

    /// Its maker's order is the point of a Wrapped!, whatever the usual one is.
    fn usual(&self) -> SongOrder {
        let Ok(engine) = backend::engine() else { return SongOrder::CUSTOM };
        if self.is_wrapped() { SongOrder::CUSTOM } else { engine.choices.now().songs }
    }

    fn is_wrapped(&self) -> bool {
        backend::engine().is_ok_and(|e| e.library.wrapped().borrow().iter().any(|w| w.playlist.id == self.id))
    }

    fn order(&self) -> SongOrder {
        let chosen = backend::engine().ok().and_then(|e| e.choices.now().of(&self.id));
        chosen.unwrap_or_else(|| self.usual())
    }

    fn choose(&self, sort: SongSort) {
        if let Ok(engine) = backend::engine() {
            engine.choices.set_of(&self.id, self.order().pick(sort), self.usual());
        }
    }

    fn all(&self) {
        self.say();
        self.list();
    }

    fn is_plain(&self) -> bool {
        backend::engine().is_ok_and(|e| e.library.folders().borrow().is_plain(&self.id))
    }

    /// A folder's playlists, in Library's order.
    fn show_inside(&self) {
        let Ok(engine) = backend::engine() else { return };
        let library = &engine.library;
        let folders = library.folders().borrow().clone();
        self.base.under.set_visible(folders.is_folder(&self.id));
        let all = library.playlists().borrow().clone().unwrap_or_default();
        let inside: Vec<Playlist> =
            all.iter().filter(|p| folders.parent(&p.id) == Some(self.id.as_str())).cloned().collect();
        let (here, songs) = (engine.downloads.shown(), library.playlist_songs().borrow().clone());
        let pictures = library.pictures().borrow().clone();
        let only = self.only.is_active();
        let played = folders.last_played(&engine.plays.watch().borrow());
        let sorted = engine.choices.now().playlists.sort(&inside, &played, &[], None, a_to_z::playlists);
        let lines: Vec<Line> = sorted
            .into_iter()
            .filter_map(|l| match l {
                Listed::Server(p) => Some(p),
                Listed::BuiltIn(_) => None,
            })
            .map(|p| {
                let on = here.source(&SourceType::Playlist.source_id(&p.id)).is_some();
                let whole = on || songs.get(&p.id).is_some_and(|ids| here.has_all(ids.iter()));
                let subtitle = line::contents(&p, &folders);
                let line = line::playlist(&p, false, &folders);
                // Only its own: the folder's is at the top already, and would be on every row.
                let own = pictures.own.contains(&p.id);
                let (cover, icon) = if own { (line.cover.clone(), line.icon) } else { (None, "") };
                Line { subtitle, here: whole, cover, icon, ..line }
            })
            .filter(|line| !only || line.here || folders.is_folder(line.opens.trim_start_matches("playlist:")))
            .collect();
        line::refresh(&self.inside, &lines, pictures::Size::Card);
    }

    /// Everything but the songs.
    fn say(&self) {
        let (shown, Ok(engine)) = (self.shown.borrow(), backend::engine()) else { return };
        let Some(p) = shown.ready() else { return };
        let base = &self.base;
        let Kind { others, smart, wrapped, folder } = edit::kind(p);
        let folders = engine.library.folders().borrow().clone();
        let plain = folders.is_plain(&p.id);
        let pictures = engine.library.pictures().borrow().clone();
        let by = p.owner.as_deref().filter(|_| others).map(|owner| tr!(playlist_by_owner, owner)).unwrap_or_default();
        let [songs, approved, length] = collection::facts(p.song_count, &p.entry, p.duration, base.kid());
        let [songs, approved, length] = if plain { <[String; 3]>::default() } else { [songs, approved, length] };
        let path = folders.path(&p.id).unwrap_or_default();
        let inside = line::playlists(folders.children(&p.id).len());
        let season = featured::season(p).map(featured::season_text).unwrap_or_default();
        let facts = [
            by.as_str(),
            &path,
            if folder {
                &inside
            } else if smart {
                tr!(smart_badge)
            } else {
                ""
            },
            if !others && p.public { tr!(playlist_shared) } else { "" },
            &season,
            &songs,
            &approved,
            &length,
        ];
        base.say(&p.name, &line::dotted(facts));
        // Its own picture, or its folder's.
        let own = p.cover_art.clone().filter(|_| pictures.own.contains(&p.id)).or_else(|| folders.picture(&p.id));
        let own = own.as_deref();
        let covers = match own {
            Some(own) => vec![own.to_owned()],
            None => cover_id::mosaic(&p.entry, folders.cover(&p.id).or_else(|| p.cover_art.clone()).as_deref()),
        };
        let year = wrapped::year_of(&p.id);
        match (year, wrapped::cover::id(&p.id)) {
            (Some(year), Some(cover)) => {
                base.picture(vec![cover], None);
                base.hero.set_bare(&p.name);
                self.be_the_year(year);
            }
            _ => {
                let user = || self.base.window.upgrade()?.state().account().map(|a| a.name);
                let by = p.owner.clone().or_else(user).filter(|o| !o.is_empty());
                let card = Card {
                    title: p.name.clone(),
                    line: by.map(|owner| tr!(playlist_by_owner, owner)),
                    facts: Some(line::dotted([songs.as_str(), &length])).filter(|f| !f.is_empty()),
                    covers: covers.clone(),
                    name: p.name.clone(),
                    top: picture_card::top(&p.entry, None),
                    ..Card::default()
                };
                // A folder that plays nothing has nothing to show off.
                base.offer_picture((!plain).then_some(card));
                base.picture(covers, own);
            }
        }
        let own = own.filter(|_| year.is_none());
        let source = Source::new(SourceType::Playlist, &p.id, &p.name);
        base.offer(Source { cover_art: p.cover_art.clone(), ..source }, own);
        if !wrapped && *engine.library.can_star_playlists().borrow() {
            base.star(Starrable::Playlist(p.id.clone()));
        }
        base.set_plays(!plain);
        self.combined.set_state(&(!plain).to_variant());
        self.offer(p, &pictures, folder);
    }

    /// A Wrapped!'s page: that year's colours, with its ribbons behind the songs, and a way to its story.
    fn be_the_year(&self, year: i32) {
        let Some(page) = self.base.page.upgrade().filter(|_| !self.dressed.replace(true)) else { return };
        page.tinted().snap(Some(ArtLook::wrapped(year)));
        page.tinted().set_behind(&SceneView::for_page(year));
        page.title_is(&self.base.hero.cover);
        let content =
            adw::ButtonContent::builder().icon_name("seidr-sparkle-symbolic").label(tr!(wrapped_play_story)).build();
        let story = gtk::Button::builder()
            .child(&content)
            .css_classes(["pill", "play-story"])
            .valign(gtk::Align::Center)
            .action_name("playlist.story")
            .build();
        crate::widgets::let_wrap(&story);
        self.base.hero.buttons.append(&story);
    }

    fn play_story(&self) {
        if let Some(w) = wrapped::of(&self.id) {
            self.with(|window, p| wrapped::open(window, &w, p));
        }
    }

    /// A new one plays by itself the first time its page is opened, on any of their devices, even if it's closed at once.
    fn play_if_new(&self) {
        let (Some(window), Some(w)) = (self.base.window.upgrade(), wrapped::of(&self.id)) else { return };
        if self.offered.replace(true) || !wrapped::is_new(&window, &w) {
            return;
        }
        if let Ok(engine) = backend::engine() {
            engine.synced.watch_wrapped(w.year.into());
        }
        self.play_story();
    }

    /// What can be done with it, in the page's menu.
    fn offer(&self, p: &Playlist, pictures: &Pictures, folder: bool) {
        let Some(window) = self.base.window.upgrade() else { return };
        let can = edit::rights(&window, p);
        self.rights.set(can);
        self.shared.set_state(&p.public.to_variant());
        self.week.set_state(&featured::in_week(p).to_variant());
        let guest = window.state().kind() == Some(state::Kind::Guest);
        let featured = !guest && featured::now(&window, self.admin.get()).iter().any(|f| f.is(&p.id));
        // Some are hidden from a kid. Without those the order would be another playlist's.
        let whole = p.entry.len() == p.song_count as usize;
        let own = pictures.own.contains(&p.id);
        let entries: Vec<_> = [
            (can.share, if folder { tr!(folder_share) } else { tr!(playlist_share) }, "share"),
            (can.share && self.admin.get(), tr!(featured_switch), "week"),
            (can.share, tr!(season_menu), "season"),
            (can.shelve && folder, tr!(folder_combine), "combine"),
            (can.shelve && folder, tr!(folder_add), "add"),
            (can.shelve && pictures.native, tr!(folder_move), "move"),
            (can.rules, tr!(smart_edit_rules), "rules"),
            (can.rename, tr!(playlist_rename), "rename"),
            (can.songs && whole && p.entry.len() > 1, tr!(playlist_reorder), "reorder"),
            (can.picture && pictures.taken, tr!(playlist_picture_change), "picture"),
            (can.picture && pictures.taken && own, tr!(playlist_picture_remove), "no-picture"),
            (featured, tr!(featured_hide), "hide"),
            (can.copy, tr!(playlist_save_copy), "copy"),
            (can.history, tr!(playlist_history), "history"),
            (can.delete, if folder { tr!(folder_delete) } else { tr!(playlist_delete) }, "delete"),
        ]
        .into_iter()
        .filter(|(can, ..)| *can)
        .map(|(_, label, action)| (label, action))
        .collect();
        if *self.entries.borrow() != entries {
            self.menu.remove_all();
            self.last.remove_all();
            for (label, action) in &entries {
                let part = if ["history", "delete"].contains(action) { &self.last } else { &self.menu };
                part.append(Some(label), Some(&format!("playlist.{action}")));
            }
            if self.entries.borrow().is_empty()
                && let Some((_, menu)) = self.base.more()
            {
                menu.append_section(None, &self.menu);
                menu.append_section(None, &self.last);
            }
            self.entries.replace(entries);
        }
    }

    /// Whether the menu has it: keys and the pointer go by the same rules.
    fn offers(&self, action: &str) -> bool {
        self.moving.borrow().is_none() && self.entries.borrow().iter().any(|(_, a)| *a == action)
    }

    /// `f` with the window and the playlist as it's shown.
    fn with(&self, f: impl FnOnce(&Window, &Playlist)) {
        let shown = self.shown.borrow().ready().cloned();
        if let (Some(window), Some(p)) = (self.base.window.upgrade(), shown) {
            f(&window, &p);
        }
    }

    fn listen(self: &Rc<Self>, page: &Page) {
        let actions = gio::SimpleActionGroup::new();
        let does = |action: &gio::SimpleAction, f: fn(&Rc<Self>)| {
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, _| {
                if let Some(this) = weak.upgrade() {
                    f(&this);
                }
            });
            actions.add_action(action);
        };
        let action = |name: &str, f: fn(&Rc<Self>)| does(&gio::SimpleAction::new(name, None), f);
        does(&self.shared, |this| this.with(|window, p| edit::share(window, &p.id, !p.public)));
        does(&self.week, |this| this.with(edit::feature));
        does(&self.combined, |this| {
            let plain = this.is_plain();
            this.with(|window, p| edit::folders::combine(window, &p.id, plain));
        });
        action("story", |this| this.play_story());
        action("season", |this| this.with(|window, p| featured::ask_season(window, &p.id)));
        action("hide", |this| {
            this.with(|window, p| {
                let all = featured::now(window, this.admin.get());
                if let Some(f) = all.iter().find(|f| f.is(&p.id)) {
                    featured::hide(window, f.hides());
                }
            });
        });
        action("add", |this| this.with(|window, p| edit::folders::add(window, &p.id, &p.name)));
        action("move", |this| this.with(|window, p| edit::folders::choose(window, &p.id)));
        action("rules", |this| this.with(|window, p| window.open(&Route::SmartRules(p.id.clone()))));
        action("history", |this| this.with(|window, p| window.open(&Route::PlaylistHistory(p.id.clone()))));
        action("rename", |this| this.with(|window, p| edit::rename(window, &p.id, &p.name)));
        action("reorder", Self::start_moving);
        action("picture", |this| this.with(|window, p| edit::pick(window, &p.id)));
        action("no-picture", |this| this.with(|window, p| edit::remove_picture(window, &p.id)));
        action("copy", |this| this.with(|window, p| edit::copy(window, &p.id, &p.name)));
        action("delete", |this| {
            this.with(|window, p| {
                if edit::kind(p).folder {
                    return edit::folders::delete(window, &p.id, &p.name);
                }
                let (weak, route) = (window.downgrade(), Route::Playlist(p.id.clone()));
                edit::delete(window, &p.id, &p.name, move || {
                    if let Some(window) = weak.upgrade() {
                        window.close_page(&route);
                    }
                });
            });
        });
        page.insert_action_group("playlist", Some(&actions));

        let keys = gtk::ShortcutController::new();
        let on = |key: &str, name: &'static str, f: fn(&Rc<Self>)| {
            let weak = Rc::downgrade(self);
            let does = gtk::CallbackAction::new(move |_, _| match weak.upgrade().filter(|this| this.offers(name)) {
                Some(this) => {
                    f(&this);
                    glib::Propagation::Stop
                }
                None => glib::Propagation::Proceed,
            });
            keys.add_shortcut(gtk::Shortcut::new(gtk::ShortcutTrigger::parse_string(key), Some(does)));
        };
        on("F2", "rename", |this| this.with(|window, p| edit::rename(window, &p.id, &p.name)));
        on("<Control>v", "picture", |this| this.with(|window, p| edit::from_clipboard(window, &p.id)));
        page.add_controller(keys);

        // A picture's file, onto the picture.
        let target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        let weak = Rc::downgrade(self);
        target.connect_accept(move |_, drop| {
            drop.formats().contains_type(gdk::FileList::static_type())
                && weak.upgrade().is_some_and(|this| this.offers("picture"))
        });
        let weak = Rc::downgrade(self);
        target.connect_drop(move |_, files, _, _| {
            let file = files.get::<gdk::FileList>().ok().and_then(|files| files.files().into_iter().next());
            let Some((this, file)) = weak.upgrade().zip(file) else { return false };
            this.with(|window, p| edit::from_file(window, &p.id, &file));
            true
        });
        self.base.hero.cover.add_controller(target);

        page.add_start(&self.cancel);
        page.add_button(&self.done);
        let weak = Rc::downgrade(self);
        self.done.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.save_order();
            }
        });
        let leave = |weak: std::rc::Weak<Self>| {
            move || {
                if let Some(this) = weak.upgrade() {
                    this.leave();
                }
            }
        };
        let cancel = leave(Rc::downgrade(self));
        self.cancel.connect_clicked(move |_| cancel());
        page.on_leave(leave(Rc::downgrade(self)));
    }

    // -- another order

    fn start_moving(self: &Rc<Self>) {
        let Some(seen) = self.shown.borrow().ready().map(ids) else { return };
        if !self.offers("reorder") {
            return;
        }
        // Moving them only means something in the playlist's own order, which it keeps.
        if let Ok(engine) = backend::engine() {
            engine.choices.set_of(&self.id, SongOrder::CUSTOM, self.usual());
        }
        self.list();
        self.moving.replace(Some(Moving { seen, lost: false }));
        self.show_moving(true);
        self.base.to_first_song();
    }

    fn show_ways_out(&self, on: bool) {
        self.cancel.set_visible(on);
        self.done.set_visible(on);
    }

    fn show_moving(&self, on: bool) {
        self.base.set_moving(on);
        self.orders.button.set_sensitive(!on);
        self.show_ways_out(on);
        self.done.set_sensitive(true);
        if let Some(page) = self.base.page.upgrade() {
            page.hold(on);
        }
    }

    /// The songs' ids as they've been put.
    fn order_now(&self) -> Vec<String> {
        self.base.songs.first().iter().flatten().filter_map(|i| self.base.songs.song(&i)).map(|s| s.id).collect()
    }

    fn save_order(self: &Rc<Self>) {
        let Some(seen) = self.moving.borrow().as_ref().map(|m| m.seen.clone()) else { return };
        let (now, Some(window)) = (self.order_now(), self.base.window.upgrade()) else { return };
        if now == seen {
            return self.stop_moving();
        }
        self.done.set_sensitive(false);
        let (weak, wanted) = (Rc::downgrade(self), now.clone());
        edit::reorder(&window, &self.id, seen, now, move |outcome| {
            let Some(this) = weak.upgrade().filter(|this| this.moving.borrow().is_some()) else { return };
            match outcome {
                Outcome::Applied => {
                    // As it'll come back, so nothing jumps meanwhile.
                    this.shown.replace_with(|shown| match std::mem::replace(shown, Load::Loading) {
                        Load::Ready(p) if ids(&p) != wanted => Load::Ready(in_order(p, &wanted)),
                        as_is => as_is,
                    });
                    this.stop_moving();
                }
                Outcome::Conflict => {
                    if let Some(moving) = &mut *this.moving.borrow_mut() {
                        moving.lost = true;
                    }
                    this.done.set_sensitive(true);
                }
                // The moves are still there to save another time.
                _ => this.done.set_sensitive(true),
            }
        });
    }

    fn stop_moving(&self) {
        self.moving.take();
        self.show_moving(false);
        self.list();
    }

    /// Back, or Cancel. Asks, if there's something to lose.
    fn leave(self: &Rc<Self>) {
        let moved = self.moving.borrow().as_ref().is_some_and(|m| m.seen != self.order_now());
        let Some(window) = self.base.window.upgrade().filter(|_| moved) else { return self.stop_moving() };
        let dialog =
            adw::AlertDialog::builder().heading(tr!(edit_order_leave)).body(tr!(edit_order_leave_body)).build();
        dialog.add_responses(&[("keep", tr!(edit_order_keep)), ("discard", tr!(edit_order_discard))]);
        let weak = Rc::downgrade(self);
        window.ask_to_leave(&dialog, move || {
            if let Some(this) = weak.upgrade() {
                this.stop_moving();
            }
        });
    }

    /// Whether the moves made so far stand, though the playlist's come again.
    fn still_moving(&self, p: &Playlist) -> bool {
        let (came, now) = (ids(p), self.order_now());
        let Some(moving) = &mut *self.moving.borrow_mut() else { return false };
        // It's what was here, or what's just been saved.
        let same = came == moving.seen || came == now;
        let moved = now != moving.seen;
        moving.seen = came;
        if !same
            && moved
            && !std::mem::take(&mut moving.lost)
            && let Some(window) = self.base.window.upgrade()
        {
            window.toasts().say(tr!(common_edit_conflict));
        }
        same
    }

    /// The songs, in the order chosen.
    fn list(&self) {
        let shown = self.shown.borrow();
        let Some(p) = shown.ready() else { return };
        if self.still_moving(p) {
            return;
        }
        if self.is_plain() {
            self.orders.button.set_visible(false);
            return self.base.songs.show(vec![], &[], &[], From::default());
        }
        let moving = self.moving.borrow().is_some();
        let order = if moving { SongOrder::CUSTOM } else { self.order() };
        self.orders.show_songs(order);
        let another = self.ordered.replace(Some(order)).is_some_and(|before| before != order);
        self.orders.button.set_visible(p.entry.len() > 1);
        let keys = songs::keys(&p.entry);
        let places = order.sort(&p.entry, a_to_z::titles);
        let lines: Vec<Line> = places.iter().map(|&i| line::song(keys[i].clone(), &p.entry[i], true)).collect();
        let songs: Vec<Song> = places.iter().map(|&i| p.entry[i].clone()).collect();
        let picture = backend::engine().ok().and_then(|e| {
            let own = p.cover_art.clone().filter(|_| e.library.pictures().borrow().own.contains(&p.id));
            own.or_else(|| e.library.folders().borrow().picture(&p.id))
        });
        let from = From { name: p.name.clone(), playlist: Some(p.id.clone()), picture, counts: Some(p.id.clone()) };
        self.base.songs.show(songs, &lines, &[], from);
        self.base.can_play(&p.entry);
        self.base.songs.on_remove(self.rights.get().songs.then(|| self.removes(p)));
        if moving {
            self.base.reorder.set_on(true);
        }
        if another {
            self.base.to_top();
        }
    }
}

impl PlaylistPage {
    /// Takes one out by its place in the playlist, whatever order the page has them in.
    fn removes(&self, p: &Playlist) -> Rc<dyn Fn(&str)> {
        let (window, id, name) = (self.base.window.clone(), p.id.clone(), p.name.clone());
        let places: Vec<(String, String)> = songs::keys(&p.entry).into_iter().zip(ids(p)).collect();
        Rc::new(move |key| {
            let place = places.iter().position(|(k, _)| k == key);
            if let Some((window, at)) = window.upgrade().zip(place) {
                edit::remove(&window, &id, &name, &places[at].1, at);
            }
        })
    }
}

fn ids(p: &Playlist) -> Vec<String> {
    p.entry.iter().map(|s| s.id.clone()).collect()
}

/// The same songs, as `order` has their ids.
fn in_order(mut p: Playlist, order: &[String]) -> Playlist {
    let mut left = std::mem::take(&mut p.entry);
    for id in order {
        if let Some(i) = left.iter().position(|s| s.id == *id) {
            p.entry.push(left.remove(i));
        }
    }
    p
}

struct StockPage {
    which: Stock,
    base: Rc<Collection>,
    shown: RefCell<Load<Vec<Song>>>,
}

/// Loved, and those made from what's been played.
pub fn stock(window: &Window, which: Stock) -> Page {
    let (page, base) = Collection::new(window, tr!(library_playlist), true, false);
    let Ok(engine) = backend::engine() else { return page };
    engine.bus.sync_source(which.source_id());
    base.hero.cover.set_icon(line::stock_icon(which));
    base.hero.cover.set_sign(true);
    base.say(line::stock_title(which), "");
    let this = Rc::new(StockPage { which, base, shown: RefCell::new(Load::Loading) });
    if which == Stock::Loved {
        let weak = Rc::downgrade(&this);
        this.base.going.keep(follow(engine.library.loved(), move |loved| {
            if let Some(this) = weak.upgrade()
                && this.only(&loved.songs)
            {
                load_stock(&this, true);
            }
        }));
    } else if let Some(songs) = engine.library.stock().borrow().get(&which) {
        // As last made, while it's made again.
        this.show(Ok(songs.to_vec()), true);
    }
    collection::keep_fresh(&page, &this, |this| &this.base.going, Which::Other, None, load_stock);
    page
}

fn load_stock(this: &Rc<StockPage>, quiet: bool) {
    let (Ok(engine), Some(page)) = (backend::engine(), this.base.page.upgrade()) else { return };
    page.set_refreshing(!quiet && this.shown.borrow().ready().is_some());
    let (library, which) = (engine.library.clone(), this.which);
    let asked = engine.spawn(async move {
        match which {
            Stock::Loved => library.loved_songs().await.map(|seen| seen.into_inner()),
            _ => library.stock_songs(which).await.map(|songs| songs.to_vec()),
        }
    });
    let weak = Rc::downgrade(this);
    this.base.going.load(async move {
        let got = asked.await;
        if let Some(this) = weak.upgrade() {
            this.show(got, quiet);
        }
    });
}

impl StockPage {
    fn show(&self, got: Result<Vec<Song>, Error>, quiet: bool) {
        let Some(page) = self.base.page.upgrade() else { return };
        page.set_refreshing(false);
        let now = self.shown.replace(Load::Loading).reloaded(got, quiet);
        match &now {
            Load::Failed(why) => page.loader().failed(why),
            Load::Ready(songs) if songs.is_empty() && self.which != Stock::Loved => {
                let title = line::stock_title(self.which);
                page.loader().empty(line::stock_icon(self.which), title, tr!(stock_empty), None);
            }
            Load::Ready(songs) => {
                self.fill(songs);
                page.loader().ready();
            }
            Load::Loading => {}
        }
        self.shown.replace(now);
    }

    /// Leaves out what isn't loved any more. Whether there's one it hasn't got.
    fn only(&self, loved: &HashSet<String>) -> bool {
        let Load::Ready(mut songs) = self.shown.borrow().clone() else { return false };
        let before = songs.len();
        songs.retain(|s| loved.contains(&s.id));
        let more = loved.iter().any(|id| !songs.iter().any(|s| s.id == *id));
        if songs.len() != before {
            self.show(Ok(songs), true);
        }
        more
    }

    fn fill(&self, songs: &[Song]) {
        let base = &self.base;
        let title = line::stock_title(self.which);
        let about = match self.which {
            Stock::Loved => "",
            Stock::Anthems => tr!(stock_anthems_about),
            Stock::Hot => tr!(stock_hot_about),
            Stock::Rediscover => tr!(stock_rediscover_about),
        };
        let seconds = songs.iter().map(|s| s.duration).sum();
        let [count, approved, length] = collection::facts(songs.len() as u32, songs, seconds, base.kid());
        let facts = if songs.is_empty() { String::new() } else { line::dotted([about, &count, &approved, &length]) };
        base.say(title, &facts);
        let lines: Vec<Line> = songs.iter().zip(songs::keys(songs)).map(|(s, key)| line::song(key, s, true)).collect();
        let from = From { name: title.into(), counts: Some(self.which.key().into()), ..From::default() };
        base.songs.show(songs.to_vec(), &lines, &[], from);
        base.can_play(songs);
        let (kind, id) = match self.which {
            Stock::Loved => (SourceType::Starred, "starred"),
            played => (SourceType::Stock, played.key()),
        };
        let mut covers = songs.iter().map(|s| s.cover_art.as_deref());
        let cover = covers.next().flatten().filter(|one| self.which != Stock::Loved && covers.all(|c| c == Some(*one)));
        if !songs.is_empty() {
            let card = Card {
                title: title.to_owned(),
                facts: Some(count.clone()),
                covers: if self.which == Stock::Loved { vec![] } else { cover_id::mosaic(songs, None) },
                loved: self.which == Stock::Loved,
                name: title.to_owned(),
                top: picture_card::top(songs, None),
                ..Card::default()
            };
            base.offer_picture(Some(card));
        }
        base.offer(Source::new(kind, id, title), cover);
        base.star(Starrable::Stock(self.which));
    }
}
