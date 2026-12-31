//! What a kid may see and play, from the three playlists their grown-up keeps on the server.
//!
//! Approved: playable, title and picture shown. Otherwise a song shows, disabled, only if it's in Safe Titles or Safe Art,
//! with just what that list allows; one on no list doesn't show at all. Albums and artists show while they have a song that
//! does. Artists' pictures never do. Playlists show with their songs filtered and no cover (a mosaic of any song in them)
//! unless somebody gave them a picture. No lists means nothing shows and nothing plays.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::connect::QueueEntry;
use crate::server::model::{Album, Artist, Playlist, SearchResult, Song};
use crate::server::same_user;

pub const APPROVED: &str = "Seidr: Kids Approved";
pub const SAFE_TITLES: &str = "Seidr: Kids Safe Titles";
pub const SAFE_ART: &str = "Seidr: Kids Safe Art";

/// Shown in place of a title that isn't on Safe Titles. The app shows it translated, going by [`title_hidden`].
pub const HIDDEN_TITLE: &str = "Waiting for approval";

pub fn is_kids_list(name: &str) -> bool {
    [APPROVED, SAFE_TITLES, SAFE_ART].contains(&name.trim())
}

/// The song's title isn't for this kid to read.
pub fn title_hidden(song: &Song) -> bool {
    song.locked && song.title == HIDDEN_TITLE
}

/// A playlist counts only with the exact name, and owned by the grown-up who signed the kid in.
pub fn trusted(p: &Playlist, name: &str, owner: &str) -> bool {
    p.name.trim() == name && p.owner.as_deref().is_some_and(|o| same_user(o, owner))
}

/// One song on a list: enough to tell which albums and artists it opens up.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KidSong {
    pub id: String,
    #[serde(default)]
    pub album_id: Option<String>,
    #[serde(default)]
    pub artist_ids: Vec<String>,
}

impl From<&Song> for KidSong {
    fn from(s: &Song) -> KidSong {
        let mut artist_ids: Vec<String> = vec![];
        for id in s.artist_id.iter().chain(s.artists.iter().filter_map(|a| a.id.as_ref())) {
            if !artist_ids.contains(id) {
                artist_ids.push(id.clone());
            }
        }
        KidSong { id: s.id.clone(), album_id: s.album_id.clone(), artist_ids }
    }
}

/// The lists, as fetched.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct KidLists {
    pub approved: Vec<KidSong>,
    pub titles: Vec<KidSong>,
    pub art: Vec<KidSong>,
    /// The trusted playlists these came from, so a change to one is noticed.
    pub playlist_ids: Vec<String>,
    /// Each one's `changed|songCount` when it was fetched: the same, and it isn't fetched again.
    pub versions: BTreeMap<String, String>,
    /// Playlists with a picture of their own, whoever chose it.
    pub pictures: Vec<String>,
}

#[derive(Debug, Default)]
pub struct KidRules {
    lists: KidLists,
    approved: HashSet<String>,
    titles: HashSet<String>,
    art: HashSet<String>,
    albums: HashSet<String>,
    artists: HashSet<String>,
    art_albums: HashSet<String>,
    playable_artists: HashSet<String>,
    pictures: HashSet<String>,
}

impl KidRules {
    pub fn new(lists: KidLists) -> KidRules {
        let ids = |l: &[KidSong]| l.iter().map(|s| s.id.clone()).collect();
        let albums = |l: &[&[KidSong]]| l.iter().copied().flatten().filter_map(|s| s.album_id.clone()).collect();
        let artists = |l: &[&[KidSong]]| l.iter().copied().flatten().flat_map(|s| s.artist_ids.clone()).collect();
        let all: [&[KidSong]; 3] = [&lists.approved, &lists.titles, &lists.art];
        KidRules {
            approved: ids(&lists.approved),
            titles: ids(&lists.titles),
            art: ids(&lists.art),
            albums: albums(&all),
            artists: artists(&all),
            art_albums: albums(&[&lists.approved, &lists.art]),
            playable_artists: artists(&[&lists.approved]),
            pictures: lists.pictures.iter().cloned().collect(),
            lists,
        }
    }

    pub fn lists(&self) -> &KidLists {
        &self.lists
    }

    /// Would show and play just the same as `other`, however the lists were fetched.
    pub fn same_as(&self, other: &KidRules) -> bool {
        let bare = |r: &KidRules| KidLists { versions: BTreeMap::new(), ..r.lists.clone() };
        bare(self) == bare(other)
    }

    pub fn playable(&self, song: &str) -> bool {
        self.approved.contains(song)
    }

    pub fn visible(&self, song: &str) -> bool {
        self.playable(song) || self.titles.contains(song) || self.art.contains(song)
    }

    pub fn shows_title(&self, song: &str) -> bool {
        self.playable(song) || self.titles.contains(song)
    }

    pub fn shows_art(&self, song: &str) -> bool {
        self.playable(song) || self.art.contains(song)
    }

    pub fn album_shows(&self, id: &str) -> bool {
        self.albums.contains(id)
    }

    pub fn album_art_shows(&self, id: &str) -> bool {
        self.art_albums.contains(id)
    }

    pub fn artist_playable(&self, id: &str) -> bool {
        self.playable_artists.contains(id)
    }

    /// Whether a cover may be fetched at all. Navidrome names them by what they belong to: `mf-<song>`, `al-<album>`,
    /// `dc-<album>:<disc>` and `pl-<playlist>`. An artist's never shows, a playlist's only when somebody chose it, and
    /// anything else is refused.
    pub fn cover_allowed(&self, cover: &str) -> bool {
        let Some((kind, id)) = cover.split_at_checked(3) else { return false };
        let id = id.split(['_', ':']).next().unwrap_or_default();
        match kind {
            "mf-" => self.shows_art(id),
            "al-" | "dc-" => self.album_art_shows(id),
            "pl-" => self.pictures.contains(id),
            _ => false,
        }
    }

    /// The song as a kid sees it, or None if it doesn't show.
    pub fn song(&self, mut s: Song) -> Option<Song> {
        if self.playable(&s.id) {
            return Some(s);
        }
        if !self.visible(&s.id) {
            return None;
        }
        if !self.shows_title(&s.id) {
            s.title = HIDDEN_TITLE.into();
        }
        if !self.shows_art(&s.id) {
            s.cover_art = None;
        }
        s.locked = true;
        Some(s)
    }

    /// A song someone else is listening to. It always shows, as that's about them, but one on no list says nothing of
    /// itself: only its artist and album, and those only if the kid sees them elsewhere.
    pub fn heard(&self, s: &Song) -> Song {
        self.song(s.clone()).unwrap_or_else(|| {
            let album_id = s.album_id.clone().filter(|a| self.albums.contains(a));
            let artist_id = s.artist_id.clone().filter(|a| self.artists.contains(a));
            Song {
                id: s.id.clone(),
                title: HIDDEN_TITLE.into(),
                duration: s.duration,
                locked: true,
                album: s.album.clone().filter(|_| album_id.is_some()),
                artist: s.artist.clone().filter(|_| artist_id.is_some()),
                album_id,
                artist_id,
                ..Song::default()
            }
        })
    }

    /// One in somebody else's queue: it plays there whether or not the kid may see its name.
    pub fn queued(&self, e: QueueEntry) -> QueueEntry {
        if self.playable(&e.song_id) {
            return e;
        }
        let named = self.shows_title(&e.song_id);
        QueueEntry {
            title: if named { e.title } else { HIDDEN_TITLE.into() },
            artist: if named { e.artist } else { String::new() },
            album: if named { e.album } else { String::new() },
            album_id: None,
            artist_id: None,
            cover_art: e.cover_art.filter(|_| self.shows_art(&e.song_id)),
            ctx_art: None,
            ..e
        }
    }

    pub fn songs(&self, list: Vec<Song>) -> Vec<Song> {
        list.into_iter().filter_map(|s| self.song(s)).collect()
    }

    /// None if no song on it shows. Its counts stay the server's: pages add how many are approved.
    pub fn album(&self, mut a: Album) -> Option<Album> {
        if !self.albums.contains(&a.id) {
            return None;
        }
        a.cover_art.take_if(|_| !self.art_albums.contains(&a.id));
        a.song = self.songs(a.song);
        Some(a)
    }

    pub fn albums(&self, list: Vec<Album>) -> Vec<Album> {
        list.into_iter().filter_map(|a| self.album(a)).collect()
    }

    pub fn artist(&self, mut a: Artist) -> Option<Artist> {
        if !self.artists.contains(&a.id) {
            return None;
        }
        a.cover_art = None;
        a.album = self.albums(a.album);
        Some(a)
    }

    pub fn artists(&self, list: Vec<Artist>) -> Vec<Artist> {
        list.into_iter().filter_map(|a| self.artist(a)).collect()
    }

    /// The three lists themselves never show.
    pub fn playlist(&self, mut p: Playlist) -> Option<Playlist> {
        if is_kids_list(&p.name) {
            return None;
        }
        // Its folder's, if that has one, is as good.
        p.cover_art = p.cover_art.filter(|c| self.pictures.contains(&p.id) || self.cover_allowed(c));
        p.entry = self.songs(p.entry);
        Some(p)
    }

    pub fn playlists(&self, list: Vec<Playlist>) -> Vec<Playlist> {
        list.into_iter().filter_map(|p| self.playlist(p)).collect()
    }

    pub fn search(&self, r: SearchResult) -> SearchResult {
        SearchResult { artist: self.artists(r.artist), album: self.albums(r.album), song: self.songs(r.song) }
    }
}

#[cfg(test)]
mod tests;
