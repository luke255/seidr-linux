//! Playing something with no page open: by its name, or as picked from the search in Activities. The rules are in
//! `core::by_name`.

use std::time::Duration;

use seidr_core::by_name::{Found, Listed, found, listed};
use seidr_core::queue::Context;
use seidr_core::server::model::{Reply, SearchResult, Song};
use seidr_core::server::{Call, Error};
use seidr_core::stock::Stock;

use super::Library;
use super::plays::LastPlayed;

/// How long the server gets before the last-seen copy will do.
const WAIT: Duration = Duration::from_secs(4);

/// The start of a queue.
#[derive(Clone, Debug, Default)]
pub struct ToPlay {
    pub songs: Vec<Song>,
    pub from: Context,
    /// Playlists are shuffled, and anything else plays in order.
    pub shuffle: bool,
    /// What it counts as a play of: a playlist's id, or a built-in one's key.
    pub counts: Option<String>,
}

impl ToPlay {
    fn in_order(songs: Vec<Song>, name: String) -> ToPlay {
        ToPlay { songs, from: Context { name, ..Context::default() }, ..ToPlay::default() }
    }
}

impl Library {
    /// The best match for `words`, or with none the playlist played last. `stock`: the built-in ones that show, by what
    /// they're called here.
    pub async fn by_name(&self, words: &str, stock: &[(Stock, &str)], played: &LastPlayed) -> Option<ToPlay> {
        // Just started, the last-seen ones take a moment.
        let mut all = self.playlists();
        let there = tokio::time::timeout(self.p.pace.limit(WAIT), all.wait_for(Option::is_some)).await;
        let playlists = there.ok().and_then(Result::ok).and_then(|p| p.clone()).unwrap_or_default();
        let folders = self.folders().borrow().clone();
        let wrapped = self.wrapped().borrow().clone();
        let all = playlists.iter().filter(|p| !folders.is_plain(&p.id)).chain(wrapped.iter().map(|w| &w.playlist));
        let playlists: Vec<_> = all.cloned().collect();
        if let Some(it) = listed(words, &playlists, stock, played) {
            if let Some(p) = self.listed_songs(&it, stock).await {
                return Some(p);
            }
            if words.trim().is_empty() {
                return None;
            }
        }
        let all = self.soon(self.search(words)).await?;
        match found(words, all)? {
            Found::Album(id) => self.album_songs(&id).await,
            Found::Songs(songs) => Some(ToPlay::in_order(songs, words.trim().to_owned())),
            Found::Artist(name) => {
                let songs = tokio::time::timeout(self.p.pace.limit(WAIT), self.top_songs(&name)).await.ok()?;
                Some(ToPlay::in_order(songs, name)).filter(|p| !p.songs.is_empty())
            }
        }
    }

    /// Everything the server finds that has a name to play it by, for a list as somebody types. Nothing if it's slow.
    pub async fn find_soon(&self, words: &str) -> SearchResult {
        self.soon(self.search(words)).await.unwrap_or_default()
    }

    /// A playlist or a built-in one, shuffled. Its songs are as the server has them: the order the user chose is for
    /// whoever starts it to give them, for when shuffle is switched off.
    pub async fn listed_songs(&self, it: &Listed, stock: &[(Stock, &str)]) -> Option<ToPlay> {
        let mut art = None;
        let (songs, name, playlist) = match it {
            Listed::Playlist(id) => {
                let asked = self.soon(self.playlist(id)).await.map(|p| p.into_inner());
                let p = match asked {
                    Some(p) => p,
                    None => {
                        self.last_seen(Call::playlist(id), |r| r.playlist).and_then(|p| match self.rules_now() {
                            Some(rules) => rules.playlist(p),
                            None => Some(p),
                        })?
                    }
                };
                let own = p.cover_art.filter(|_| self.pictures().borrow().own.contains(&p.id));
                art = own.or_else(|| self.folders().borrow().picture(&p.id));
                (p.entry, p.name, Some(p.id))
            }
            Listed::Stock(which) => {
                let title = stock.iter().find(|(s, _)| s == which).map(|(_, t)| (*t).to_owned()).unwrap_or_default();
                (self.stock_soon(*which).await?, title, None)
            }
        };
        let from = Context { name, playlist, art };
        Some(ToPlay { songs, from, shuffle: true, counts: Some(it.key().to_owned()) }).filter(|p| !p.songs.is_empty())
    }

    async fn stock_soon(&self, which: Stock) -> Option<Vec<Song>> {
        if which != Stock::Loved {
            let made = self.soon(self.stock_songs(which)).await;
            return made.or_else(|| self.stock().borrow().get(&which).cloned()).map(|s| s.to_vec());
        }
        if let Some(songs) = self.soon(self.loved_songs()).await {
            return Some(songs.into_inner());
        }
        let songs = self.last_seen(Call::starred(), |r| r.starred2)?.song;
        Some(match self.rules_now() {
            Some(rules) => rules.songs(songs),
            None => songs,
        })
    }

    /// In its own order.
    pub async fn album_songs(&self, id: &str) -> Option<ToPlay> {
        let album = match self.soon(self.album(id)).await {
            Some(a) => a.into_inner(),
            None => self.last_seen(Call::album(id), |r| r.album).and_then(|a| match self.rules_now() {
                Some(rules) => rules.album(a),
                None => Some(a),
            })?,
        };
        Some(ToPlay::in_order(album.song, album.name)).filter(|p| !p.songs.is_empty())
    }

    /// What the server says, if it's quick about it.
    async fn soon<T>(&self, ask: impl Future<Output = Result<T, Error>>) -> Option<T> {
        tokio::time::timeout(self.p.pace.limit(WAIT), ask).await.ok()?.ok()
    }

    fn last_seen<T>(&self, call: Call, pick: fn(Reply) -> Option<T>) -> Option<T> {
        self.client().ok()?.kept(&call).and_then(pick)
    }

    /// Of whoever's in use: None is everything.
    fn rules_now(&self) -> Option<std::sync::Arc<seidr_core::kids::KidRules>> {
        self.client().ok().and_then(|c| self.rules(c.who()))
    }
}
