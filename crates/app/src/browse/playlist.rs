//! A playlist's page, and a built-in one's.

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    rc::Rc,
};

use gtk::prelude::*;
use seidr_core::{
    cover_id,
    load::{Load, Page as Which},
    server::{
        Error,
        model::{Playlist, Song},
    },
    sort::{SongOrder, SongSort},
    star::Starrable,
    stock::Stock,
    sync::{Source, SourceType},
};
use seidr_i18n::{compare_names, tr};

use super::{
    collection::{self, Collection},
    follow,
    line::{self, Line},
    orders::Orders,
    play::From,
    songs,
};
use crate::{backend, page::Page, window::Window};

struct PlaylistPage {
    id: String,
    base: Rc<Collection>,
    orders: Orders,
    ordered: Cell<Option<SongOrder>>,
    shown: RefCell<Load<Playlist>>,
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
        PlaylistPage { id: id.to_owned(), base, orders, ordered: Cell::default(), shown: RefCell::new(Load::Loading) }
    });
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
    this.base.going.keep(follow(engine.library.pictures(), move |_| look()));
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

    /// Everything but the songs.
    fn say(&self) {
        let (shown, Ok(engine)) = (self.shown.borrow(), backend::engine()) else { return };
        let Some(p) = shown.ready() else { return };
        let base = &self.base;
        let (others, wrapped) = (engine.library.is_others(p), self.is_wrapped());
        let pictures = engine.library.pictures().borrow().clone();
        // A server marks other people's read-only as well, so theirs is smart only if its rules say so.
        let smart = p.readonly && !wrapped && (!others || pictures.smart.contains(&p.id));
        let by = p.owner.as_deref().filter(|_| others).map(|owner| tr!(playlist_by_owner, owner)).unwrap_or_default();
        let [songs, approved, length] = collection::facts(p.song_count, &p.entry, p.duration, base.kid());
        let facts = [
            by.as_str(),
            if smart { tr!(smart_badge) } else { "" },
            if !others && p.public { tr!(playlist_shared) } else { "" },
            &songs,
            &approved,
            &length,
        ];
        base.say(&p.name, &line::dotted(facts));
        let own = p.cover_art.as_deref().filter(|_| pictures.own.contains(&p.id));
        let covers = match own {
            Some(own) => vec![own.to_owned()],
            None => cover_id::mosaic(&p.entry, p.cover_art.as_deref()),
        };
        base.picture(covers, own);
        base.offer(Source { cover_art: p.cover_art.clone(), ..Source::new(SourceType::Playlist, &p.id, &p.name) });
        if !wrapped && *engine.library.can_star_playlists().borrow() {
            base.star(Starrable::Playlist(p.id.clone()));
        }
    }

    /// The songs, in the order chosen.
    fn list(&self) {
        let shown = self.shown.borrow();
        let Some(p) = shown.ready() else { return };
        let order = self.order();
        self.orders.show_songs(order);
        let another = self.ordered.replace(Some(order)).is_some_and(|before| before != order);
        self.orders.button.set_visible(p.entry.len() > 1);
        let keys = songs::keys(&p.entry);
        let places = order.sort(&p.entry, compare_names);
        let lines: Vec<Line> = places.iter().map(|&i| line::song(keys[i].clone(), &p.entry[i], true)).collect();
        let songs: Vec<Song> = places.iter().map(|&i| p.entry[i].clone()).collect();
        let own = backend::engine().is_ok_and(|e| e.library.pictures().borrow().own.contains(&p.id));
        let from = From {
            name: p.name.clone(),
            playlist: Some(p.id.clone()),
            picture: p.cover_art.clone().filter(|_| own),
            counts: Some(p.id.clone()),
        };
        self.base.songs.show(songs, &lines, &[], from);
        self.base.can_play(&p.entry);
        if another {
            self.base.to_top();
        }
    }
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
        base.star(Starrable::Stock(self.which));
        let lines: Vec<Line> = songs.iter().zip(songs::keys(songs)).map(|(s, key)| line::song(key, s, true)).collect();
        let from = From { name: title.into(), counts: Some(self.which.key().into()), ..From::default() };
        base.songs.show(songs.to_vec(), &lines, &[], from);
        base.can_play(songs);
        let (kind, id) = match self.which {
            Stock::Loved => (SourceType::Starred, "starred"),
            played => (SourceType::Stock, played.key()),
        };
        base.offer(Source::new(kind, id, title));
    }
}
