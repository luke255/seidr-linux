//! What the server's things say in a row or on a card, and bringing a list up to date without it moving.

use std::collections::BTreeMap;

use gtk::{gio, prelude::*};
use seidr_core::{
    cover_id,
    folders::Tree,
    route::Route,
    server::model::{Album, Artist, Playlist, Song},
    stock::Stock,
    wrapped::FOLDER,
};
use seidr_engine::library::Library;
use seidr_i18n::tr;

use super::pictures::{self, Size};
use crate::{widgets::item::Item, wrapped};

/// All an [`Item`] says, to compare with what it said before.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    /// Its place, and what's there: `3:song-id`.
    pub key: String,
    pub title: String,
    pub subtitle: String,
    pub trailing: String,
    pub number: u32,
    pub cover: Option<String>,
    pub icon: &'static str,
    pub round: bool,
    /// The icon's a built-in playlist's sign.
    pub sign: bool,
    pub locked: bool,
    /// How many folders it's in, in a list that opens them in place.
    pub depth: u32,
    /// A folder in such a list, and whether it's open.
    pub unfolded: Option<bool>,
    pub opens: String,
    /// No menu, in a list where others have one.
    pub menuless: bool,
    pub heading: String,
    /// All of it's here, or on its way.
    pub here: bool,
}

impl Line {
    fn new(key: impl Into<String>, title: &str) -> Self {
        Self { key: key.into(), title: title.to_owned(), icon: NOTE, ..Self::default() }
    }

    fn opening(route: Route, title: &str) -> Self {
        let name = route.to_string();
        Self { opens: name.clone(), ..Self::new(name, title) }
    }
}

const NOTE: &str = "audio-x-generic-symbolic";
const PERSON: &str = "avatar-default-symbolic";

/// Those that say something, with dots between.
pub fn dotted<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// A song in a list of any. `album` is its album's name, where that isn't said already.
pub fn song(key: String, s: &Song, album: bool) -> Line {
    let subtitle = dotted([s.artist_line(), s.album.as_deref().filter(|_| album).unwrap_or("")]);
    let trailing = if s.duration > 0 { seidr_core::format::duration(s.duration.into()) } else { String::new() };
    Line { subtitle, trailing, cover: s.cover_art.clone(), locked: s.locked, ..Line::new(key, &s.title) }
}

/// Said under it: `artist` for a card, both with a year in a list.
pub fn album(a: &Album, subtitle: String) -> Line {
    Line { subtitle, cover: a.cover_art.clone(), ..Line::opening(Route::Album(a.id.clone()), &a.name) }
}

/// The artist, and the year if there is one.
pub fn by_and_year(a: &Album) -> String {
    dotted([a.artist_line(), &year(a)])
}

pub fn year(a: &Album) -> String {
    a.year.filter(|y| *y > 0).map(|y| y.to_string()).unwrap_or_default()
}

pub fn artist(a: &Artist, subtitle: String) -> Line {
    Line {
        subtitle,
        cover: a.cover_art.clone(),
        icon: PERSON,
        round: true,
        ..Line::opening(Route::Artist(a.id.clone()), &a.name)
    }
}

/// "12 albums", or nothing from a server that doesn't say.
pub fn albums(a: &Artist) -> String {
    if a.album_count > 0 { tr!(library_albums, count = a.album_count) } else { String::new() }
}

pub fn songs(count: usize) -> String {
    tr!(library_songs, count = count)
}

pub fn playlists(count: usize) -> String {
    tr!(folder_playlists, count = count)
}

/// What a playlist has in it: songs, or for a folder how many playlists, and songs too if it plays as one.
pub fn contents(p: &Playlist, folders: &Tree) -> String {
    if p.id == FOLDER {
        return playlists(p.song_count as usize);
    }
    let inside = if folders.is_folder(&p.id) { playlists(folders.children(&p.id).len()) } else { String::new() };
    let all = if folders.is_plain(&p.id) { String::new() } else { songs(p.song_count as usize) };
    dotted([inside.as_str(), &all])
}

/// `others`: whose it is goes first. Then the folders it's in.
pub fn playlist(p: &Playlist, others: bool, folders: &Tree) -> Line {
    let by = p.owner.as_deref().filter(|_| others).map(|owner| tr!(library_by_owner, owner)).unwrap_or_default();
    Line {
        subtitle: dotted([by.as_str(), &folders.path(&p.id).unwrap_or_default(), &contents(p, folders)]),
        cover: wrapped::cover::id(&p.id).or_else(|| folders.cover(&p.id)).or_else(|| p.cover_art.clone()),
        ..Line::opening(if p.id == FOLDER { Route::Wrapped } else { Route::Playlist(p.id.clone()) }, &p.name)
    }
}

/// Loved is there with nothing in it, and before anybody knows what is: then it's just its name.
pub fn stock(which: Stock, count: usize) -> Line {
    Line {
        subtitle: if count > 0 { songs(count) } else { String::new() },
        icon: stock_icon(which),
        sign: true,
        ..Line::opening(Route::Stock(which.key().to_owned()), stock_title(which))
    }
}

/// Those there are for whoever's here, and how many songs each has. Loved always is, and the guest account has none.
pub fn built_in(library: &Library, guest: bool) -> BTreeMap<Stock, usize> {
    if guest {
        return BTreeMap::new();
    }
    let played = library.stock().borrow().iter().map(|(which, songs)| (*which, songs.len())).collect::<Vec<_>>();
    [(Stock::Loved, library.loved().borrow().songs.len())].into_iter().chain(played).collect()
}

pub fn stock_title(which: Stock) -> &'static str {
    match which {
        Stock::Loved => tr!(loved_title),
        Stock::Anthems => tr!(stock_anthems),
        Stock::Hot => tr!(stock_hot),
        Stock::Rediscover => tr!(stock_rediscover),
    }
}

pub fn stock_icon(which: Stock) -> &'static str {
    match which {
        Stock::Loved => "seidr-heart-symbolic",
        Stock::Anthems => "seidr-trophy-symbolic",
        Stock::Hot => "seidr-flame-symbolic",
        Stock::Rediscover => "seidr-compass-symbolic",
    }
}

impl Item {
    pub fn of(line: &Line, size: Size) -> Self {
        let item = Self::new(&line.key, &line.title, &line.subtitle);
        item.say(line, size);
        item
    }

    fn is_badged(&self) -> bool {
        !self.badge().is_empty()
    }

    /// Its small icon and what that means, or none.
    pub fn put_badge(&self, badge: Option<(&str, &str)>) {
        let (icon, label) = badge.unwrap_or_default();
        if self.badge() != icon {
            self.set_badge(icon);
            self.set_badge_label(label);
        }
    }

    /// Only what's different: a row on screen redraws for each.
    pub fn say(&self, line: &Line, size: Size) {
        fn put<T: PartialEq + ?Sized>(now: &T, new: &T, set: impl FnOnce()) {
            if now != new {
                set();
            }
        }
        put(&self.title(), &line.title, || self.set_title(line.title.as_str()));
        put(&self.subtitle(), &line.subtitle, || self.set_subtitle(line.subtitle.as_str()));
        put(&self.trailing(), &line.trailing, || self.set_trailing(line.trailing.as_str()));
        put(&self.number(), &line.number, || self.set_number(line.number));
        put(self.icon().as_str(), line.icon, || self.set_icon(line.icon));
        put(&self.round(), &line.round, || self.set_round(line.round));
        put(&self.sign(), &line.sign, || self.set_sign(line.sign));
        put(&self.locked(), &line.locked, || self.set_locked(line.locked));
        put(&self.depth(), &line.depth, || self.set_depth(line.depth));
        put(&self.unfolds(), &line.unfolded.is_some(), || self.set_unfolds(line.unfolded.is_some()));
        let unfolded = line.unfolded == Some(true);
        put(&self.unfolded(), &unfolded, || self.set_unfolded(unfolded));
        put(&self.opens(), &line.opens, || self.set_opens(line.opens.as_str()));
        put(&self.menuless(), &line.menuless, || self.set_menuless(line.menuless));
        if line.here != self.is_badged() {
            self.put_badge(line.here.then_some(("seidr-downloaded-symbolic", tr!(library_downloaded))));
        }
        put(&self.heading(), &line.heading, || self.set_heading(line.heading.as_str()));
        let (now, new) = (self.cover_id(), line.cover.clone().unwrap_or_default());
        if now != new {
            let picture = line.cover.as_deref().map(|id| pictures::of(id, size));
            self.change_picture(picture.as_ref(), !new.is_empty() && cover_id::same(&now, &new));
            self.set_cover_id(new);
        }
    }
}

/// Makes `store` say `lines`. What's in both stays as it is: rows keep their covers, the keyboard and their place on screen.
pub fn refresh(store: &gio::ListStore, lines: &[Line], size: Size) {
    let (old, new) = (store.n_items() as usize, lines.len());
    let item = |i: usize| store.item(i as u32).and_downcast::<Item>().expect("only these are put in");
    let same = |i: usize, j: usize| item(i).key() == lines[j].key;
    let start = (0..old.min(new)).take_while(|&i| same(i, i)).count();
    let end = (0..old.min(new) - start).take_while(|&i| same(old - 1 - i, new - 1 - i)).count();
    for (i, line) in lines.iter().enumerate().take(start) {
        item(i).say(line, size);
    }
    for i in 1..=end {
        item(old - i).say(&lines[new - i], size);
    }
    let mut kept: std::collections::HashMap<String, Item> =
        (start..old - end).map(|i| (item(i).key(), item(i))).collect();
    let middle: Vec<Item> = lines[start..new - end]
        .iter()
        .map(|line| match kept.remove(&line.key) {
            Some(item) => {
                item.say(line, size);
                item
            }
            None => Item::of(line, size),
        })
        .collect();
    if old - end > start || !middle.is_empty() {
        store.splice(start as u32, (old - end - start) as u32, &middle);
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use super::*;

    fn lines(keys: &str) -> Vec<Line> {
        keys.chars().map(|k| Line::new(k, "t")).collect()
    }

    #[test]
    fn only_what_changed_is_put_in() {
        let store = gio::ListStore::new::<Item>();
        let changes = Rc::new(RefCell::new(vec![]));
        let seen = changes.clone();
        store.connect_items_changed(move |_, at, gone, came| seen.borrow_mut().push((at, gone, came)));
        for (keys, change) in [
            ("abcd", Some((0, 0, 4))),
            ("abcd", None),
            ("acd", Some((1, 1, 0))),
            ("xacd", Some((0, 0, 1))),
            ("xdca", Some((1, 3, 3))),
            ("", Some((0, 4, 0))),
        ] {
            let before: Vec<Item> = store.iter::<Item>().flatten().collect();
            refresh(&store, &lines(keys), Size::Row);
            let now: Vec<Item> = store.iter::<Item>().flatten().collect();
            assert_eq!(now.iter().map(Item::key).collect::<String>(), keys);
            assert_eq!(changes.take().first().copied(), change, "{keys}");
            for item in now.iter().filter(|i| before.iter().any(|b| b.key() == i.key())) {
                assert!(before.contains(item), "it's the same one");
            }
        }
    }

    #[test]
    fn what_a_row_says() {
        let s = Song {
            title: "T".into(),
            artist: Some("A".into()),
            album: Some("L".into()),
            duration: 4512,
            ..Song::default()
        };
        let line = song("k".into(), &s, true);
        assert_eq!((line.subtitle.as_str(), line.trailing.as_str()), ("A · L", "75:12"));
        assert_eq!(song("k".into(), &Song { duration: 0, ..s }, false).trailing, "");
        let p = Playlist { song_count: 1, owner: Some("bob".into()), ..Playlist::default() };
        let said = seidr_i18n::in_language("en", || {
            let none = Tree::default();
            (playlist(&p, false, &none).subtitle, playlist(&p, true, &none).subtitle)
        });
        assert_eq!((said.0.as_str(), said.1.as_str()), ("1 song", "by bob · 1 song"));
    }
}
