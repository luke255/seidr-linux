//! What sync asks of the server, over the strict client alone, as one account.

use std::collections::HashSet;
use std::sync::Arc;

use seidr_core::server::Error;
use seidr_core::server::model::{Playlist, Song};
use seidr_core::sync::{AlbumFetch, FetchError, PlaylistFetch, PlaylistInfo, ServerTrack, StrictReply, SyncServer};

use crate::server::{Client, Clients, Fresh};
use crate::session::Who;

/// The one and only: see [`StrictReply`]. A screen's reply, which may be a kept copy, isn't one:
///
/// ```
/// fn sync_takes<T: seidr_core::sync::StrictReply>() {}
/// sync_takes::<seidr_engine::server::Fresh<()>>();
/// ```
/// ```compile_fail,E0277
/// fn sync_takes<T: seidr_core::sync::StrictReply>() {}
/// sync_takes::<seidr_engine::server::Seen<()>>();
/// ```
impl<T> StrictReply for Fresh<T> {
    type Of = T;

    fn into_reply(self) -> T {
        self.into_inner()
    }
}

/// What isn't Subsonic's: the built-in playlists, and what a kid may have. Both strictly, whole or an error.
pub trait Lists: Sync {
    /// See [`SyncServer::before_judging`].
    fn before_judging(&self, _client: &Arc<Client>) -> impl Future<Output = ()> + Send {
        async {}
    }

    fn stock(
        &self,
        client: &Client,
        key: &str,
        allowed: Option<&HashSet<String>>,
    ) -> impl Future<Output = Result<Fresh<Vec<Song>>, Error>> + Send;

    /// None if the login isn't a kid's.
    fn approved(&self, client: &Client) -> impl Future<Output = Result<Option<Fresh<HashSet<String>>>, Error>> + Send;
}

/// `who` gives the account's login as it is now, whoever is in use, or None once it's signed out. Asked before each
/// request: the password may have changed.
pub struct AccountServer<W, L> {
    clients: Arc<Clients>,
    who: W,
    lists: L,
}

impl<W: Fn() -> Option<Who> + Sync, L: Lists> AccountServer<W, L> {
    pub fn new(clients: Arc<Clients>, who: W, lists: L) -> Self {
        AccountServer { clients, who, lists }
    }

    fn client(&self) -> Result<Arc<Client>, FetchError> {
        let who = (self.who)().ok_or_else(|| FetchError::Failed("signed out".into()))?;
        Ok(self.clients.of(&who))
    }
}

fn failed(e: Error) -> FetchError {
    if e.not_found() { FetchError::NotFound } else { FetchError::Failed(e.to_string()) }
}

pub(crate) fn fetched(p: Playlist) -> PlaylistFetch {
    PlaylistFetch { name: p.name, changed: p.changed, song_count: p.song_count as usize, tracks: tracks(p.entry) }
}

fn tracks(songs: Vec<Song>) -> Vec<ServerTrack> {
    songs.into_iter().map(track).collect()
}

pub fn track(s: Song) -> ServerTrack {
    let kind = s.content_type.as_deref().and_then(|t| t.split_once('/')).map(|(_, t)| t.split(';').next().unwrap_or(t));
    ServerTrack {
        artist: s.artist_line().into(),
        suffix: s.suffix.as_deref().or(kind).unwrap_or("bin").into(),
        size: i64::try_from(s.size).unwrap_or(0),
        id: s.id,
        title: s.title,
        album: s.album.unwrap_or_default(),
        album_id: s.album_id,
        artist_id: s.artist_id,
        cover_art: s.cover_art,
        duration: s.duration.into(),
    }
}

impl<W: Fn() -> Option<Who> + Sync, L: Lists> SyncServer for AccountServer<W, L> {
    type Reply<T: Send> = Fresh<T>;

    async fn before_judging(&self) {
        if let Ok(client) = self.client() {
            self.lists.before_judging(&client).await;
        }
    }

    async fn playlist_listing(&self) -> Result<Fresh<Vec<PlaylistInfo>>, FetchError> {
        let lists = self.client()?.strict.playlists().await.map_err(failed)?;
        let info = |p: Playlist| PlaylistInfo {
            id: p.id,
            changed: p.changed,
            song_count: p.song_count as usize,
            cover_art: p.cover_art,
        };
        Ok(lists.map(|l| l.into_iter().map(info).collect()))
    }

    async fn playlist(&self, id: &str) -> Result<Fresh<PlaylistFetch>, FetchError> {
        Ok(self.client()?.strict.playlist(id).await.map_err(failed)?.map(fetched))
    }

    async fn album(&self, id: &str) -> Result<Fresh<AlbumFetch>, FetchError> {
        let album = self.client()?.strict.album(id).await.map_err(failed)?;
        Ok(album.map(|a| AlbumFetch { song_count: a.song_count as usize, tracks: tracks(a.song) }))
    }

    async fn starred_songs(&self) -> Result<Fresh<Vec<ServerTrack>>, FetchError> {
        Ok(self.client()?.strict.starred().await.map_err(failed)?.map(|s| tracks(s.song)))
    }

    async fn stock(&self, key: &str, allowed: Option<&HashSet<String>>) -> Result<Fresh<Vec<ServerTrack>>, FetchError> {
        let client = self.client()?;
        // Whatever goes wrong, it isn't that the server says there's no such list.
        let list = self.lists.stock(&client, key, allowed).await;
        Ok(list.map_err(|e| FetchError::Failed(e.to_string()))?.map(tracks))
    }

    async fn approved(&self) -> Result<Option<Fresh<HashSet<String>>>, FetchError> {
        let client = self.client()?;
        self.lists.approved(&client).await.map_err(|e| FetchError::Failed(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU32, Ordering};

    use seidr_core::sync::testing::{FakeAround, FakeFiles, complete_all, on_disk, set};
    use seidr_core::sync::{Files, STARRED_ID, Source, SourceType, SyncEngine, SyncReport, SyncStore};
    use tokio::sync::watch;

    use super::*;
    use crate::db::Db;
    use crate::http::{Http, system_tls};
    use crate::server::tests::{account, quick};
    use crate::session::InUse;
    use crate::status::ServerStatus;
    use crate::sync_store::Account;
    use crate::testing::{Answer, Asked, Server};

    /// Neither a kid nor anything built in: jobs B4 and B6 bring those.
    struct Neither;

    impl Lists for Neither {
        async fn stock(&self, _: &Client, _: &str, _: Option<&HashSet<String>>) -> Result<Fresh<Vec<Song>>, Error> {
            Err(Error::NotNavidrome)
        }
        async fn approved(&self, _: &Client) -> Result<Option<Fresh<HashSet<String>>>, Error> {
            Ok(None)
        }
    }

    const LISTING: &str = r#""playlists":{"playlist":[{"id":"p","name":"P","songCount":2,"changed":"v1"}]}"#;
    const PLAYLIST: &str = r#""playlist":{"id":"p","name":"P","songCount":2,"changed":"v1","entry":[
        {"id":"a","size":5,"suffix":"flac"},{"id":"b","size":6,"contentType":"audio/ogg; codecs=opus"}]}"#;
    const ALBUM: &str = r#""album":{"id":"x","name":"X","songCount":2,"song":[{"id":"c"},{"id":"d"}]}"#;
    const LOVED: &str = r#""starred2":{"song":[{"id":"e"}]}"#;

    fn honest(a: &Asked) -> Answer {
        Answer::ok(match a.what() {
            "getPlaylists" => LISTING,
            "getPlaylist" => PLAYLIST,
            "getAlbum" => ALBUM,
            "getStarred2" => LOVED,
            other => panic!("nobody asks for {other}"),
        })
    }

    struct Set {
        server: Server,
        clients: Arc<Clients>,
        store: Account,
        disk: FakeFiles,
        who: Arc<Mutex<Option<Who>>>,
        _dir: tempfile::TempDir,
    }

    impl Set {
        /// Luke, with a playlist, an album and Loved downloaded.
        async fn new() -> Set {
            let server = Server::start(honest).await;
            let dir = tempfile::tempdir().expect("folder");
            let http = Arc::new(Http::new("Seidr/test".into(), quick(), system_tls()));
            let dirs = (dir.path().join("responses"), dir.path().join("visitors"));
            let luke = account(&server.url(), "luke");
            let in_use = watch::Sender::new(InUse { account: Some(luke.clone()), visitor: None });
            let clients =
                Clients::new(http, Arc::<ServerStatus>::default(), in_use.subscribe(), dirs, "fixedsalt123".into());
            let who = Arc::new(Mutex::new(Some(luke)));
            let store = Account::new(Db::in_memory().expect("opens"), "main|luke", "main");
            for (kind, id) in [(SourceType::Playlist, "p"), (SourceType::Album, "x"), (SourceType::Starred, "starred")]
            {
                store.switch_on(&Source::new(kind, id, id)).expect("on");
            }
            let set = Set { server, clients: Arc::new(clients), store, disk: FakeFiles::default(), who, _dir: dir };
            assert_eq!(set.sync().await.ok.len(), 3);
            complete_all(&set.store);
            assert_eq!(on_disk(&set.store), super::tests::set("a b c d e"));
            set
        }

        async fn sync(&self) -> SyncReport {
            let who = self.who.clone();
            let server = AccountServer::new(self.clients.clone(), move || who.lock().expect("held").clone(), Neither);
            let mut engine = SyncEngine::new(server, self.store.clone(), FakeAround::default());
            let mut files = Files::new(self.disk.clone());
            // As the app does it: on a thread of tokio's, so it has to be `Send`.
            let pass = async move { engine.sync(&mut files, &super::tests::set("playlist:p")).await };
            tokio::spawn(pass).await.expect("no panic").expect("a store that works")
        }

        fn intact(&self, r: &SyncReport, why: &str) {
            assert_eq!(on_disk(&self.store), super::tests::set("a b c d e"), "{why}: {r:?}");
            assert!(self.disk.deleted().is_empty(), "{why}");
            assert_eq!(self.store.sources().expect("reads").len(), 3, "{why}");
        }
    }

    #[tokio::test]
    async fn songs_come_with_what_the_downloads_need() {
        let s = Set::new().await;
        let row = |id| s.store.files().download(id).expect("reads").expect("there").track;
        assert_eq!((row("a").size, row("a").suffix), (5, "flac".into()));
        assert_eq!(row("b").suffix, "ogg");
        assert_eq!(row("c").suffix, "bin");
    }

    #[tokio::test]
    async fn a_misbehaving_server_costs_nothing() {
        let s = Set::new().await;
        type Say = fn() -> Answer;
        let all: [(&str, Say); 9] = [
            ("HTTP 500", || Answer::status(500)),
            ("a proxy", || Answer::status(502)),
            ("HTTP 404", || Answer::status(404)),
            ("a web page", || Answer::new(200, "text/html", "<html>")),
            ("cut short", || Answer::ok(PLAYLIST).cut()),
            ("no answer", Answer::hang),
            ("hung up", Answer::hang_up),
            ("ok, and nothing else", || Answer::ok(r#""x":1"#)),
            ("a wrong password", || Answer::refused(40, "Wrong username or password")),
        ];
        for (why, say) in all {
            s.server.answer(move |_| say());
            let r = s.sync().await;
            assert_eq!(r.failed.len(), 3, "{why}: {r:?}");
            s.intact(&r, why);
        }
        // One song short of its count, in a list of each kind that has one.
        s.server.answer(|a| match a.what() {
            "getPlaylist" => Answer::ok(&PLAYLIST.replace(r#"{"id":"a","size":5,"suffix":"flac"},"#, "")),
            "getAlbum" => Answer::ok(&ALBUM.replace(r#"{"id":"c"},"#, "")),
            _ => honest(a),
        });
        let r = s.sync().await;
        assert_eq!(r.failed["playlist:p"], "incomplete playlist response (1 of 2, listing 2)");
        assert_eq!(r.failed["album:x"], "album response incomplete");
        s.intact(&r, "a song short");
    }

    #[tokio::test]
    async fn only_code_70_twice_over_is_gone() {
        let s = Set::new().await;
        // An album once, and a playlist that's still listed.
        let asked = AtomicU32::new(0);
        s.server.answer(move |a| match a.what() {
            "getAlbum" if asked.fetch_add(1, Ordering::SeqCst) == 0 => Answer::refused(70, "not found"),
            "getPlaylist" => Answer::refused(70, "not found"),
            _ => honest(a),
        });
        let r = s.sync().await;
        assert_eq!(r.failed["album:x"], "album not-found was not repeatable");
        assert_eq!(r.failed["playlist:p"], "playlist listed but not found");
        s.intact(&r, "not found once");
        // Really gone.
        s.server.answer(|a| match a.what() {
            "getPlaylists" => Answer::ok(r#""playlists":{}"#),
            "getStarred2" => honest(a),
            _ => Answer::refused(70, "not found"),
        });
        assert_eq!(s.sync().await.gone, ["playlist:p", "album:x"]);
        assert_eq!(on_disk(&s.store), set("e"));
    }

    #[tokio::test]
    async fn sync_never_reads_a_kept_copy() {
        let mut s = Set::new().await;
        let who = s.who.lock().expect("held").clone().expect("signed in");
        let client = s.clients.of(&who);
        client.screens.playlists().await.expect("there");
        s.server.down().await;
        assert!(client.screens.playlists().await.expect("kept").kept);
        let r = s.sync().await;
        assert_eq!((r.failed.len(), r.ok.len()), (3, 0));
        s.intact(&r, "offline");
    }

    #[tokio::test]
    async fn an_account_signs_in_as_itself_and_stops_once_signed_out() {
        let s = Set::new().await;
        assert!(s.server.asked().iter().all(|a| a.field("u").as_deref() == Some("luke")));
        let before = s.server.asked().len();
        *s.who.lock().expect("held") = None;
        let r = s.sync().await;
        // `approved` is the first thing asked for, so it's where a pass stops.
        assert_eq!(r.failed[STARRED_ID], "kids' lists unavailable: signed out");
        s.intact(&r, "signed out");
        assert_eq!(s.server.asked().len(), before);
    }
}
