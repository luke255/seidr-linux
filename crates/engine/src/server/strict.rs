use std::ops::Deref;
use std::sync::Arc;

use seidr_core::server::model::{
    Album, AlbumInfo, Artist, Bookmark, Extension, NowPlaying, Playlist, Reply, ScanStatus, SearchResult, Song,
    Starred, User,
};
use seidr_core::server::{Call, Error, PlaylistChange, Starred as What};

use super::Line;
use crate::http::For;

/// Straight from the server just now, whole, and never from a kept copy. Only [`Strict`] makes one, so what takes a
/// `Fresh` (sync, edits) can't be handed anything less.
#[derive(Clone, Debug, PartialEq)]
pub struct Fresh<T>(T);

impl<T> Fresh<T> {
    pub fn into_inner(self) -> T {
        self.0
    }

    /// Something worked out from it, and from nothing else.
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Fresh<U> {
        Fresh(f(self.0))
    }

    /// For a list the server only has the makings of. **Every answer it was worked out from was fetched just now, and whole.**
    pub(crate) fn from_whole(t: T) -> Fresh<T> {
        Fresh(t)
    }

    /// For tests of what takes one.
    #[cfg(any(test, feature = "testing"))]
    pub fn pretend(t: T) -> Fresh<T> {
        Fresh(t)
    }
}

impl<T> Deref for Fresh<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

/// For sync, edits, stars, plays and probes: a failure is always an error.
pub struct Strict {
    line: Arc<Line>,
}

impl Strict {
    pub(super) fn new(line: Arc<Line>) -> Strict {
        Strict { line }
    }

    async fn read<T>(&self, call: Call, pick: fn(Reply) -> Option<T>) -> Result<Fresh<T>, Error> {
        let (reply, _) = self.line.ask(&call, For::Truth).await?;
        // "ok", without what was asked for: that isn't the same as having none.
        pick(reply).map(Fresh).ok_or(Error::Incomplete(call.endpoint))
    }

    async fn write(&self, call: Call) -> Result<(), Error> {
        self.line.ask(&call, For::Truth).await.map(|_| ())
    }

    /// The server's name, version and API, for the log.
    pub async fn ping(&self) -> Result<Reply, Error> {
        Ok(self.line.ask(&Call::ping(), For::Truth).await?.0)
    }

    pub async fn playlists(&self) -> Result<Fresh<Vec<Playlist>>, Error> {
        self.read(Call::playlists(), |r| r.playlists.map(|p| p.playlist)).await
    }

    /// Check its `song_count` against its songs before deciding anything by what's missing.
    pub async fn playlist(&self, id: &str) -> Result<Fresh<Playlist>, Error> {
        self.read(Call::playlist(id), |r| r.playlist).await
    }

    pub async fn album(&self, id: &str) -> Result<Fresh<Album>, Error> {
        self.read(Call::album(id), |r| r.album).await
    }

    pub async fn artist(&self, id: &str) -> Result<Fresh<Artist>, Error> {
        self.read(Call::artist(id), |r| r.artist).await
    }

    pub async fn album_list(&self, order: &str, size: u32, offset: u32) -> Result<Fresh<Vec<Album>>, Error> {
        self.read(Call::album_list(order, size, offset), |r| r.album_list2.map(|a| a.album)).await
    }

    pub async fn song(&self, id: &str) -> Result<Fresh<Song>, Error> {
        self.read(Call::song(id), |r| r.song).await
    }

    pub async fn starred(&self) -> Result<Fresh<Starred>, Error> {
        self.read(Call::starred(), |r| r.starred2).await
    }

    pub async fn random_songs(&self, size: u32) -> Result<Fresh<Vec<Song>>, Error> {
        self.read(Call::random_songs(size), |r| r.random_songs.map(|s| s.song)).await
    }

    pub async fn search(
        &self,
        query: &str,
        (artists, albums, songs): (u32, u32, u32),
    ) -> Result<Fresh<SearchResult>, Error> {
        self.read(Call::search(query, artists, albums, songs), |r| r.search_result3).await
    }

    pub async fn user(&self, username: &str) -> Result<Fresh<User>, Error> {
        self.read(Call::user(username), |r| r.user).await
    }

    pub async fn scan_status(&self) -> Result<Fresh<ScanStatus>, Error> {
        self.read(Call::scan_status(), |r| r.scan_status).await
    }

    pub async fn now_playing(&self) -> Result<Fresh<Vec<NowPlaying>>, Error> {
        self.read(Call::now_playing(), |r| r.now_playing.map(|n| n.entry)).await
    }

    pub async fn bookmarks(&self) -> Result<Fresh<Vec<Bookmark>>, Error> {
        self.read(Call::bookmarks(), |r| r.bookmarks.map(|b| b.bookmark)).await
    }

    pub async fn album_info(&self, id: &str) -> Result<Fresh<AlbumInfo>, Error> {
        self.read(Call::album_info(id), |r| r.album_info).await
    }

    /// What the server can do beyond Subsonic. Go by these, never by what it's called.
    pub async fn extensions(&self) -> Result<Fresh<Vec<Extension>>, Error> {
        self.read(Call::extensions(), |r| Some(r.open_subsonic_extensions)).await
    }

    /// The new one, if the server says (OpenSubsonic's do).
    pub async fn create_playlist(&self, name: &str, songs: &[String]) -> Result<Option<Playlist>, Error> {
        Ok(self.line.ask(&Call::create_playlist(name, songs), For::Truth).await?.0.playlist)
    }

    /// Replaces the whole list: for a reorder only, and only when a fresh fetch equals what the user saw.
    pub async fn replace_songs(&self, id: &str, songs: &[String]) -> Result<(), Error> {
        self.write(Call::replace_songs(id, songs)).await
    }

    pub async fn update_playlist(&self, id: &str, change: &PlaylistChange) -> Result<(), Error> {
        self.write(Call::update_playlist(id, change)).await
    }

    pub async fn delete_playlist(&self, id: &str) -> Result<(), Error> {
        self.write(Call::delete_playlist(id)).await
    }

    pub async fn star(&self, what: What<'_>, on: bool) -> Result<(), Error> {
        self.write(Call::star(what, on)).await
    }

    /// `at`: epoch milliseconds. Without `submission`, only what's playing now.
    pub async fn scrobble(&self, id: &str, at: i64, submission: bool) -> Result<(), Error> {
        self.write(Call::scrobble(id, at, submission)).await
    }

    pub async fn report_playback(&self, id: &str, position: u64, state: &str) -> Result<(), Error> {
        self.write(Call::report_playback(id, position, state)).await
    }

    pub async fn create_bookmark(&self, id: &str, position: u64, comment: &str) -> Result<(), Error> {
        self.write(Call::create_bookmark(id, position, comment)).await
    }

    pub async fn delete_bookmark(&self, id: &str) -> Result<(), Error> {
        self.write(Call::delete_bookmark(id)).await
    }

    /// Makes the server name `list`, one of our own that's just been written, to every open app, so they look now. Never
    /// fails: they'd find out anyway, only later.
    pub async fn ring(&self, list: &str) {
        if let Err(e) = self.write(Call::ring(list)).await {
            log::info!("couldn't ring: {e}");
        }
    }
}
