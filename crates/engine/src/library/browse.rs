//! Albums, artists, search, lyrics and pictures.

use std::sync::Arc;

use bytes::Bytes;
use seidr_core::kids::KidRules;
use seidr_core::server::Error;
use seidr_core::server::model::{Album, Artist, SearchResult, Song};

use super::{Library, ids};
use crate::server::{FoundLyrics, Seen};
use crate::session::Who;

/// The most `getAlbumList2` gives.
const PAGE: u32 = 500;
const TOP_SONGS: u32 = 10;
/// Artists, albums and songs in a search.
const FOUND: (u32, u32, u32) = (5, 10, 20);

impl Library {
    pub async fn album(&self, id: &str) -> Result<Seen<Album>, Error> {
        let client = self.client()?;
        let album = client.screens.album(id).await?;
        match self.rules(client.who()) {
            None => Ok(album),
            Some(rules) => album.keep(|a| rules.album(a)),
        }
    }

    pub async fn artist(&self, id: &str) -> Result<Seen<Artist>, Error> {
        let client = self.client()?;
        let artist = client.screens.artist(id).await?;
        match self.rules(client.who()) {
            None => Ok(artist),
            Some(rules) => artist.keep(|a| rules.artist(a)),
        }
    }

    pub async fn song(&self, id: &str) -> Result<Seen<Song>, Error> {
        let client = self.client()?;
        let song = client.screens.song(id).await?;
        match self.rules(client.who()) {
            None => Ok(song),
            Some(rules) => song.keep(|s| rules.song(s)),
        }
    }

    /// A song somebody's listening to, as `who` may see it. For a kid it's always there, but says only what they'd see of
    /// it elsewhere.
    pub(crate) fn as_heard(&self, who: &Who, song: &Song) -> Song {
        self.rules(who).map_or_else(|| song.clone(), |rules| rules.heard(song))
    }

    /// Everyone, from memory until `again` or the music changes.
    pub async fn artists(&self, again: bool) -> Result<Arc<Vec<Artist>>, Error> {
        let client = self.client()?;
        let who = client.who();
        let (known, music) = self.land(who, |s| (s.artists.clone(), s.music)).ok_or(Error::AccountChanged)?;
        let all = match known.filter(|_| !again) {
            Some(all) => all,
            None => {
                let list = client.screens.artists().await?;
                let kept = list.kept;
                let all = Arc::new(list.into_inner());
                self.land(who, |s| {
                    if !kept && s.music == music {
                        s.artists = Some(all.clone())
                    }
                });
                all
            }
        };
        Ok(self.through(client.who(), all, KidRules::artists))
    }

    /// Every album by name, from memory until `again` or the music changes.
    pub async fn albums(&self, again: bool) -> Result<Arc<Vec<Album>>, Error> {
        let client = self.client()?;
        let who = client.who();
        let (known, music) = self.land(who, |s| (s.albums.clone(), s.music)).ok_or(Error::AccountChanged)?;
        let all = match known.filter(|_| !again) {
            Some(all) => all,
            None => {
                let (mut all, mut kept) = (vec![], false);
                loop {
                    let page = client.screens.album_list("alphabeticalByName", PAGE, all.len() as u32).await?;
                    kept |= page.kept;
                    let page = page.into_inner();
                    let last = page.len() < PAGE as usize;
                    // One that ignores where to start would go on for ever.
                    let stuck = page.first().is_some_and(|a| ids(&all, |a: &Album| &a.id).contains(a.id.as_str()));
                    if !stuck {
                        all.extend(page);
                    }
                    if last || stuck {
                        break;
                    }
                }
                let all = Arc::new(all);
                self.land(who, |s| {
                    if !kept && s.music == music {
                        s.albums = Some(all.clone())
                    }
                });
                all
            }
        };
        Ok(self.through(client.who(), all, KidRules::albums))
    }

    fn through<T: Clone>(
        &self,
        who: &crate::session::Who,
        all: Arc<Vec<T>>,
        rule: fn(&KidRules, Vec<T>) -> Vec<T>,
    ) -> Arc<Vec<T>> {
        match self.rules(who) {
            None => all,
            Some(rules) => Arc::new(rule(&rules, Arc::unwrap_or_clone(all))),
        }
    }

    /// `order` is Subsonic's: `newest`, `recent`, `frequent`, `random`…
    pub async fn album_list(&self, order: &str, size: u32) -> Result<Seen<Vec<Album>>, Error> {
        let client = self.client()?;
        // Few albums pass a kid's rules, so look further down the list for enough that do.
        let ask = if client.who().login.is_limited() { PAGE } else { size };
        let list = client.screens.album_list(order, ask, 0).await?;
        Ok(match self.rules(client.who()) {
            None => list,
            Some(rules) => list.map(|l| {
                let mut shown = rules.albums(l);
                shown.truncate(size as usize);
                shown
            }),
        })
    }

    pub async fn search(&self, query: &str) -> Result<SearchResult, Error> {
        let client = self.client()?;
        let (artists, albums, songs) = FOUND;
        if !client.who().login.is_limited() {
            return Ok(client.screens.search(query, FOUND).await?.into_inner());
        }
        let found = client.screens.search(query, (artists * 10, albums * 10, songs * 10)).await?.into_inner();
        let mut found = self.rules(client.who()).unwrap_or_default().search(found);
        found.artist.truncate(artists as usize);
        found.album.truncate(albums as usize);
        found.song.truncate(songs as usize);
        Ok(found)
    }

    /// The artist's best known, by name. None is all a failure means: plenty of servers can't say.
    pub async fn top_songs(&self, artist: &str) -> Vec<Song> {
        let Ok(client) = self.client() else { return vec![] };
        let ask = if client.who().login.is_limited() { TOP_SONGS * 5 } else { TOP_SONGS };
        let mut top = client.screens.top_songs(artist, ask).await.map(Seen::into_inner).unwrap_or_default();
        if let Some(rules) = self.rules(client.who()) {
            top = rules.songs(top);
        }
        top.truncate(TOP_SONGS as usize);
        top
    }

    /// None if there are none, or it's a kid's login and the song isn't approved.
    pub async fn lyrics(&self, song: &str, artist: &str, title: &str) -> Result<FoundLyrics, Error> {
        let client = self.client()?;
        let allowed = self.rules_playing(client.who()).is_none_or(|r| r.playable(song));
        client.lyrics(song, artist, title, allowed).await
    }

    /// Whether a kid's rules let a cover be seen at all.
    pub(crate) fn shows_cover(&self, id: &str) -> bool {
        self.client().is_ok_and(|c| self.rules_playing(c.who()).is_none_or(|r| r.cover_allowed(id)))
    }

    /// The picture's file, still encoded. What fails is worth asking for again once `status.returns` moves.
    pub async fn cover(&self, id: &str, size: u32) -> Result<Bytes, Error> {
        let client = self.client()?;
        if self.rules_playing(client.who()).is_some_and(|r| !r.cover_allowed(id)) {
            return Err(Error::Hidden);
        }
        self.p.covers.get(&client, id, size).await
    }
}
