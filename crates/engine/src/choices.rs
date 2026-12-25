//! What each person chose while browsing: the orders of lists, grid or rows, and what they searched for. Everything but the
//! searches and the Shared filter follows them to their other devices, by these names.

use std::collections::BTreeMap;
use std::sync::Arc;

use seidr_core::find;
use seidr_core::sort::{AlbumSort, ArtistSort, PlaylistSort, SongOrder};
use tokio::sync::watch;

use crate::db::{Prefs, Store, own};
use crate::session::InUse;

#[derive(Clone, Debug, PartialEq)]
pub struct Chosen {
    /// Library's playlists and Home's.
    pub playlists: PlaylistSort,
    pub albums: AlbumSort,
    pub artists: ArtistSort,
    /// Library as a grid of covers.
    pub grid: bool,
    /// Library's playlists are other people's.
    pub shared: bool,
    /// A playlist's songs, until one's chosen for it.
    pub songs: SongOrder,
    /// By playlist, only where it's not `songs`.
    each: BTreeMap<String, String>,
    /// Looks for missing lyrics online without asking.
    pub look_up_lyrics: bool,
    /// Newest first.
    pub searches: Vec<String>,
}

impl Default for Chosen {
    fn default() -> Self {
        Self {
            playlists: PlaylistSort::default(),
            albums: AlbumSort::default(),
            artists: ArtistSort::default(),
            grid: false,
            shared: false,
            songs: SongOrder::FIRST,
            each: BTreeMap::new(),
            look_up_lyrics: false,
            searches: vec![],
        }
    }
}

impl Chosen {
    /// The order chosen for this playlist, if there is one.
    pub fn of(&self, playlist: &str) -> Option<SongOrder> {
        SongOrder::of(self.each.get(playlist)?)
    }
}

pub(crate) const PLAYLISTS: &str = "playlists_sort";
pub(crate) const ALBUMS: &str = "album_sort";
pub(crate) const ARTISTS: &str = "artist_sort";
pub(crate) const GRID: &str = "library_grid";
const SHARED: &str = "library_shared";
pub(crate) const SONGS: &str = "playlist_sort_default";
pub(crate) const EACH: &str = "playlist_sorts";
pub(crate) const LYRICS: &str = "lyrics_lookup";
const SEARCHES: &str = "recent_searches";

/// Off is written out too: it's a choice, and their other devices hear of it.
pub(crate) fn word(on: bool) -> &'static str {
    if on { "true" } else { "false" }
}

pub struct Choices {
    prefs: Prefs,
    in_use: watch::Receiver<InUse>,
    now: watch::Sender<Arc<Chosen>>,
}

impl Choices {
    pub(crate) fn new(prefs: Prefs, in_use: watch::Receiver<InUse>) -> Choices {
        Choices { prefs, in_use, now: watch::Sender::default() }
    }

    /// Those of whoever's in use.
    pub fn watch(&self) -> watch::Receiver<Arc<Chosen>> {
        self.now.subscribe()
    }

    pub fn now(&self) -> Arc<Chosen> {
        self.now.borrow().clone()
    }

    pub fn set_playlists(&self, sort: PlaylistSort) {
        self.set(PLAYLISTS, Some(sort.key()));
    }

    pub fn set_albums(&self, sort: AlbumSort) {
        self.set(ALBUMS, Some(sort.key()));
    }

    pub fn set_artists(&self, sort: ArtistSort) {
        self.set(ARTISTS, Some(sort.key()));
    }

    pub fn set_grid(&self, on: bool) {
        self.set(GRID, Some(word(on)));
    }

    pub fn set_shared(&self, on: bool) {
        self.set(SHARED, on.then_some("true"));
    }

    pub fn set_songs(&self, order: SongOrder) {
        self.set(SONGS, Some(&order.key()));
    }

    /// How `playlist` shows its songs. One that's no different from `usual` isn't kept, so that the playlist follows it when
    /// it changes.
    pub fn set_of(&self, playlist: &str, order: SongOrder, usual: SongOrder) {
        let Some(who) = self.in_use.borrow().now().cloned() else { return };
        let known = self.now().each.clone();
        self.prefs.edit(Store::Portable, &own(EACH, &who), |now| {
            // What another device just said may not be in `now()` yet. One that can't be read isn't all of them gone.
            let mut each = now.map_or_else(BTreeMap::new, |j| serde_json::from_str(j).unwrap_or(known));
            if order == usual {
                each.remove(playlist);
            } else {
                each.insert(playlist.to_owned(), order.key());
            }
            serde_json::to_string(&each).ok()
        });
        self.look();
    }

    pub fn set_look_up_lyrics(&self, on: bool) {
        self.set(LYRICS, Some(word(on)));
    }

    /// A search that was made, or whose result was used.
    pub fn searched(&self, query: &str) {
        self.set_json(SEARCHES, &find::remember(&self.now().searches, query));
    }

    pub fn forget_searches(&self) {
        self.set(SEARCHES, None);
    }

    fn set_json(&self, name: &str, value: &impl serde::Serialize) {
        self.set(name, serde_json::to_string(value).ok().as_deref());
    }

    fn set(&self, name: &str, value: Option<&str>) {
        let who = self.in_use.borrow().now().cloned();
        if let Some(who) = who {
            self.prefs.set(Store::Portable, &own(name, &who), value);
            self.look();
        }
    }

    /// Somebody else is in use, or something was chosen.
    pub(crate) fn look(&self) {
        let who = self.in_use.borrow().now().cloned();
        let get = |name| who.as_ref().and_then(|w| self.prefs.get(Store::Portable, &own(name, w)));
        let chosen = Chosen {
            playlists: get(PLAYLISTS).and_then(|k| PlaylistSort::of(&k)).unwrap_or_default(),
            albums: get(ALBUMS).and_then(|k| AlbumSort::of(&k)).unwrap_or_default(),
            artists: get(ARTISTS).and_then(|k| ArtistSort::of(&k)).unwrap_or_default(),
            grid: get(GRID).as_deref() == Some("true"),
            shared: get(SHARED).as_deref() == Some("true"),
            songs: get(SONGS).and_then(|k| SongOrder::of(&k)).unwrap_or(SongOrder::FIRST),
            each: get(EACH).and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default(),
            look_up_lyrics: get(LYRICS).as_deref() == Some("true"),
            searches: get(SEARCHES).and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default(),
        };
        self.now.send_if_modified(|now| {
            let changed = **now != chosen;
            if changed {
                *now = Arc::new(chosen);
            }
            changed
        });
    }
}

#[cfg(test)]
mod tests {
    use seidr_core::sort::SongSort;

    use super::*;
    use crate::db::Db;
    use crate::server::tests::account;

    #[test]
    fn each_persons_are_their_own_and_a_playlist_follows_the_usual_order() {
        let who = |name: &str| InUse { account: Some(account("http://s", name)), ..InUse::default() };
        let using = watch::Sender::new(who("alice"));
        let choices = Choices::new(Prefs::new(Db::in_memory().expect("opens")), using.subscribe());
        choices.look();
        assert_eq!(*choices.now(), Chosen::default());

        choices.set_playlists(PlaylistSort::Name);
        choices.set_grid(true);
        choices.searched("blue");
        choices.searched("Red");
        choices.searched("BLUE");
        let title = SongOrder::new(SongSort::Title);
        choices.set_of("p", title, SongOrder::FIRST);
        let now = choices.now();
        assert_eq!((now.playlists, now.grid, now.of("p"), now.of("q")), (PlaylistSort::Name, true, Some(title), None));
        assert_eq!(now.searches, ["BLUE", "Red"]);

        using.send_replace(who("bob"));
        choices.look();
        assert_eq!(*choices.now(), Chosen::default());
        using.send_replace(who("alice"));
        choices.look();
        assert_eq!(choices.now(), now);

        choices.set_of("p", title, title);
        assert_eq!(choices.now().of("p"), None, "it's the usual one now");
        choices.forget_searches();
        assert!(choices.now().searches.is_empty());
    }
}
