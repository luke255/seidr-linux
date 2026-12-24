use std::ops::Deref;
use std::sync::Arc;

use seidr_core::server::model::{
    Album, Artist, LyricsList, NowPlaying, PlainLyrics, Playlist, Reply, SearchResult, Song, Starred,
};
use seidr_core::server::{Call, Error};

use super::Line;
use super::store::Store;
use crate::http::For;

/// What to show, which may be from the last-seen copy.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen<T> {
    value: T,
    /// It's what the server said last time, not now.
    pub kept: bool,
}

impl<T> Seen<T> {
    pub fn into_inner(self) -> T {
        self.value
    }

    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Seen<U> {
        Seen { value: f(self.value), kept: self.kept }
    }

    /// Through a kid's rules: what doesn't pass isn't there.
    pub(crate) fn keep(self, f: impl FnOnce(T) -> Option<T>) -> Result<Seen<T>, Error> {
        let kept = self.kept;
        f(self.value).map(|value| Seen { value, kept }).ok_or(Error::Hidden)
    }
}

impl<T> Deref for Seen<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

/// For pages: with the server out of reach, browsing gives the last reply kept. An answer that arrives once somebody
/// else is in use is [`Error::AccountChanged`].
pub struct Screens {
    line: Arc<Line>,
    store: Arc<Store>,
}

impl Screens {
    pub(super) fn new(line: Arc<Line>, store: Arc<Store>) -> Screens {
        Screens { line, store }
    }

    fn still_theirs(&self) -> Result<(), Error> {
        if self.line.is_now() { Ok(()) } else { Err(Error::AccountChanged) }
    }

    /// Off the async threads: a big library's replies are megabytes, and each write waits for the disk.
    async fn on_disk<T: Send + 'static>(&self, work: impl FnOnce(&Store) -> T + Send + 'static) -> Option<T> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || work(&store)).await.ok()
    }

    async fn kept(&self, key: &str) -> Option<Reply> {
        let key = key.to_owned();
        self.on_disk(move |s| Reply::read(&s.get(&key)?).ok()).await.flatten()
    }

    async fn ask(&self, call: &Call) -> Result<Seen<Reply>, Error> {
        self.still_theirs()?;
        let key = call.key();
        let seen = |value, kept| Ok(Seen { value, kept });
        // Known to be offline: at once, rather than wait to find out again. Something else notices when it's back.
        if let Some(key) = &key
            && !self.line.status.online()
            && let Some(kept) = self.kept(key).await
        {
            return seen(kept, true);
        }
        let asked = self.line.ask(call, For::Screens).await;
        if let (Ok((_, body)), Some(key)) = (&asked, &key) {
            let (body, key) = (body.clone(), key.clone());
            if let Some(Err(e)) = self.on_disk(move |s| s.put(&key, &body)).await {
                log::warn!("a reply not kept: {e}");
            }
        }
        self.still_theirs()?;
        match (asked, key) {
            (Ok((reply, _)), _) => seen(reply, false),
            (Err(e), Some(key)) if e.out_of_reach() => match self.kept(&key).await {
                Some(kept) => seen(kept, true),
                None => Err(e),
            },
            (Err(e), _) => Err(e),
        }
    }

    /// One thing: none in the reply is an error.
    async fn one<T>(&self, call: Call, pick: fn(Reply) -> Option<T>) -> Result<Seen<T>, Error> {
        let Seen { value, kept } = self.ask(&call).await?;
        pick(value).map(|value| Seen { value, kept }).ok_or(Error::Incomplete(call.endpoint))
    }

    /// A list: none in the reply is an empty one, as there's nothing to show either way.
    async fn all<T: Default>(&self, call: Call, pick: fn(Reply) -> Option<T>) -> Result<Seen<T>, Error> {
        Ok(self.ask(&call).await?.map(|r| pick(r).unwrap_or_default()))
    }

    pub async fn playlists(&self) -> Result<Seen<Vec<Playlist>>, Error> {
        self.all(Call::playlists(), |r| r.playlists.map(|p| p.playlist)).await
    }

    pub async fn playlist(&self, id: &str) -> Result<Seen<Playlist>, Error> {
        self.one(Call::playlist(id), |r| r.playlist).await
    }

    pub async fn album(&self, id: &str) -> Result<Seen<Album>, Error> {
        self.one(Call::album(id), |r| r.album).await
    }

    pub async fn artist(&self, id: &str) -> Result<Seen<Artist>, Error> {
        self.one(Call::artist(id), |r| r.artist).await
    }

    /// Every artist, whatever letter they're under.
    pub async fn artists(&self) -> Result<Seen<Vec<Artist>>, Error> {
        self.all(Call::artists(), |r| r.artists.map(|a| a.index.into_iter().flat_map(|i| i.artist).collect())).await
    }

    /// `order` is Subsonic's: `newest`, `frequent`, `alphabeticalByName`…
    pub async fn album_list(&self, order: &str, size: u32, offset: u32) -> Result<Seen<Vec<Album>>, Error> {
        self.all(Call::album_list(order, size, offset), |r| r.album_list2.map(|a| a.album)).await
    }

    pub async fn starred(&self) -> Result<Seen<Starred>, Error> {
        self.all(Call::starred(), |r| r.starred2).await
    }

    /// By name, not id. The server needs its Last.fm agent for this.
    pub async fn top_songs(&self, artist: &str, count: u32) -> Result<Seen<Vec<Song>>, Error> {
        self.all(Call::top_songs(artist, count), |r| r.top_songs.map(|s| s.song)).await
    }

    /// Never from a copy.
    pub async fn search(
        &self,
        query: &str,
        (artists, albums, songs): (u32, u32, u32),
    ) -> Result<Seen<SearchResult>, Error> {
        self.all(Call::search(query, artists, albums, songs), |r| r.search_result3).await
    }

    /// Never from a copy.
    pub async fn song(&self, id: &str) -> Result<Seen<Song>, Error> {
        self.one(Call::song(id), |r| r.song).await
    }

    /// Never from a copy.
    pub async fn now_playing(&self) -> Result<Seen<Vec<NowPlaying>>, Error> {
        self.all(Call::now_playing(), |r| r.now_playing.map(|n| n.entry)).await
    }

    pub(super) async fn lyrics_by_song(&self, id: &str) -> Result<Seen<LyricsList>, Error> {
        self.all(Call::lyrics_by_song(id), |r| r.lyrics_list).await
    }

    pub(super) async fn plain_lyrics(&self, artist: &str, title: &str) -> Result<Seen<Option<PlainLyrics>>, Error> {
        self.all(Call::lyrics(artist, title), |r| Some(r.lyrics)).await
    }
}
