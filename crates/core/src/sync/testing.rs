//! A Navidrome, a store and a disk, all made up, for tests of sync (engine's too: the `testing` feature).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

use super::*;

pub fn track(id: &str) -> ServerTrack {
    ServerTrack {
        id: id.into(),
        size: 1000,
        suffix: "flac".into(),
        title: format!("Song {id}"),
        ..ServerTrack::default()
    }
}

pub fn tracks(ids: &str) -> Vec<ServerTrack> {
    ids.split_whitespace().map(track).collect()
}

pub fn set(ids: &str) -> HashSet<String> {
    ids.split_whitespace().map(String::from).collect()
}

/// A strict reply, for tests alone.
pub struct Pretend<T>(pub T);

impl<T> StrictReply for Pretend<T> {
    type Of = T;
    fn into_reply(self) -> T {
        self.0
    }
}

/// Runs `f` to its end. Each time it waits, `between` may change the world, and returns false to drop `f` there and then.
pub fn drive<T>(f: impl Future<Output = T>, mut between: impl FnMut() -> bool) -> Option<T> {
    let mut f = pin!(f);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        match f.as_mut().poll(&mut cx) {
            Poll::Ready(out) => return Some(out),
            Poll::Pending if between() => {}
            Poll::Pending => return None,
        }
    }
}

pub fn run<T>(f: impl Future<Output = T>) -> T {
    drive(f, || true).expect("never dropped")
}

/// Waits once, so the world can change on either side of a request.
async fn pause() {
    let mut waited = false;
    std::future::poll_fn(|_| if std::mem::replace(&mut waited, true) { Poll::Ready(()) } else { Poll::Pending }).await;
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Default)]
pub struct Playlist {
    pub tracks: Vec<ServerTrack>,
    pub changed: u32,
    pub cover_art: Option<String>,
    /// Only this person sees it. None: everybody does.
    pub private_to: Option<String>,
}

/// One way for a reply to be wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lie {
    /// No answer, or one that can't be read.
    Error,
    /// Only the first so many songs, with the true count.
    Cut(usize),
    /// No songs at all, with the true count.
    NoSongs,
    /// No songs, and a count of 0.
    Empty,
    /// "Not found", though it's there.
    NotFound,
    /// Left out of the listing.
    Unlisted,
    /// The same, and asking for it fails, which isn't the same as "not found".
    UnlistedError,
    /// Listed with 0 songs.
    ListedEmpty,
    /// "Not found" the first time, and no answer after that.
    NotFoundThenError,
}

/// What the server has. Tests change it as somebody using its web page would, and can have it lie.
#[derive(Default)]
pub struct Shelf {
    pub playlists: BTreeMap<String, Playlist>,
    pub albums: BTreeMap<String, Vec<ServerTrack>>,
    pub starred: BTreeMap<String, Vec<ServerTrack>>,
    /// By person and key. One that isn't here can't be worked out.
    pub stock: BTreeMap<(String, String), Vec<ServerTrack>>,
    /// What each kid may have. Somebody who isn't here is no kid.
    pub approved: BTreeMap<String, HashSet<String>>,
    /// The size, suffix and title of songs that aren't as [`track`] has them: see [`Shelf::same_everywhere`].
    pub library: BTreeMap<String, (i64, String, String)>,
    pub offline: bool,
    /// By source id (`listing` and `approved` too): the lie, and which answers it's told in, counted from 0.
    pub lies: HashMap<String, (Lie, std::ops::Range<usize>)>,
    pub calls: Vec<String>,
}

impl Shelf {
    pub fn playlist(&mut self, id: &str, songs: &str) {
        self.playlists.insert(id.into(), Playlist { tracks: tracks(songs), changed: 1, ..Playlist::default() });
    }

    pub fn edit(&mut self, id: &str, f: impl FnOnce(&mut Vec<ServerTrack>)) {
        let p = self.playlists.get_mut(id).expect("a playlist");
        f(&mut p.tracks);
        p.changed += 1;
    }

    /// From the whole library, as after a rescan.
    pub fn delete_song(&mut self, song: &str) {
        for p in self.playlists.values_mut() {
            let had = p.tracks.len();
            p.tracks.retain(|t| t.id != song);
            p.changed += u32::from(p.tracks.len() != had);
        }
        self.albums.values_mut().chain(self.starred.values_mut()).for_each(|l| l.retain(|t| t.id != song));
    }

    /// A server has one of each song, whatever list it's in.
    pub fn same_everywhere(&mut self) {
        let lists = self.playlists.values_mut().map(|p| &mut p.tracks).chain(self.albums.values_mut());
        for t in lists.chain(self.starred.values_mut()).chain(self.stock.values_mut()).flatten() {
            if let Some((size, suffix, title)) = self.library.get(&t.id) {
                t.size = *size;
                t.suffix = suffix.clone();
                t.title = title.clone();
            }
        }
    }

    pub fn lie(&mut self, about: &str, lie: Lie) {
        self.lies.insert(about.into(), (lie, 0..usize::MAX));
    }

    pub fn lie_once(&mut self, about: &str, lie: Lie) {
        let n = self.asked(about);
        self.lies.insert(about.into(), (lie, n..n + 1));
    }

    fn asked(&self, what: &str) -> usize {
        self.calls.iter().filter(|c| *c == what).count()
    }

    fn seen_by(p: &Playlist, who: &str) -> bool {
        p.private_to.as_deref().is_none_or(|o| o == who)
    }

    /// What `who` really has there now, by source id, or None if there's no such thing.
    pub fn truth(&self, who: &str, source: &Source) -> Option<Vec<ServerTrack>> {
        let id = &source.server_id;
        match source.kind {
            SourceType::Playlist => self.playlists.get(id).filter(|p| Self::seen_by(p, who)).map(|p| p.tracks.clone()),
            SourceType::Album => self.albums.get(id).cloned(),
            SourceType::Starred => Some(self.starred.get(who).cloned().unwrap_or_default()),
            SourceType::Stock => self.stock.get(&(who.into(), id.clone())).cloned(),
            SourceType::Unknown(_) => None,
        }
    }

    /// Counts the request, and says how the answer to it is wrong.
    fn ask(&mut self, what: &str) -> Result<Option<Lie>, FetchError> {
        let n = self.asked(what);
        self.calls.push(what.into());
        let lie = self.lies.get(what).filter(|(_, when)| when.contains(&n)).map(|(l, _)| *l);
        match lie {
            _ if self.offline => Err(FetchError::Failed("unreachable".into())),
            Some(Lie::NotFoundThenError) if n == 0 => Err(FetchError::NotFound),
            Some(Lie::Error | Lie::UnlistedError | Lie::NotFoundThenError) => {
                Err(FetchError::Failed("HTTP 500".into()))
            }
            Some(Lie::NotFound) => Err(FetchError::NotFound),
            lie => Ok(lie),
        }
    }
}

/// The songs and the count, as `lie` has them.
fn told(mut songs: Vec<ServerTrack>, lie: Option<Lie>) -> (Vec<ServerTrack>, usize) {
    let mut count = songs.len();
    match lie {
        Some(Lie::Cut(n)) => songs.truncate(n),
        Some(Lie::NoSongs) => songs.clear(),
        Some(Lie::Empty) => {
            songs.clear();
            count = 0;
        }
        _ => {}
    }
    (songs, count)
}

#[derive(Clone, Default)]
pub struct FakeServer(Arc<Mutex<Shelf>>);

impl FakeServer {
    pub fn now(&self) -> MutexGuard<'_, Shelf> {
        lock(&self.0)
    }

    /// Signed in as `who`.
    pub fn login(&self, who: &str) -> Login {
        Login { server: self.clone(), who: who.into() }
    }
}

pub struct Login {
    server: FakeServer,
    who: String,
}

impl SyncServer for Login {
    type Reply<T: Send> = Pretend<T>;

    async fn playlist_listing(&self) -> Result<Pretend<Vec<PlaylistInfo>>, FetchError> {
        pause().await;
        let mut s = self.server.now();
        s.ask("listing")?;
        let lie = |id: &str| s.lies.get(&format!("playlist:{id}")).map(|(l, _)| *l);
        let seen = s.playlists.iter().filter(|(id, p)| {
            Shelf::seen_by(p, &self.who) && !matches!(lie(id), Some(Lie::Unlisted | Lie::UnlistedError))
        });
        let listed = seen.map(|(id, p)| PlaylistInfo {
            id: id.clone(),
            changed: Some(format!("v{}", p.changed)),
            song_count: if lie(id) == Some(Lie::ListedEmpty) { 0 } else { p.tracks.len() },
            cover_art: p.cover_art.clone(),
        });
        Ok(Pretend(listed.collect()))
    }

    async fn playlist(&self, id: &str) -> Result<Pretend<PlaylistFetch>, FetchError> {
        pause().await;
        let mut s = self.server.now();
        let lie = s.ask(&format!("playlist:{id}"))?;
        let p = s.playlists.get(id).filter(|p| Shelf::seen_by(p, &self.who)).ok_or(FetchError::NotFound)?;
        let (tracks, song_count) = told(p.tracks.clone(), lie);
        Ok(Pretend(PlaylistFetch { name: id.into(), changed: Some(format!("v{}", p.changed)), song_count, tracks }))
    }

    async fn album(&self, id: &str) -> Result<Pretend<AlbumFetch>, FetchError> {
        pause().await;
        let mut s = self.server.now();
        let lie = s.ask(&format!("album:{id}"))?;
        let (tracks, song_count) = told(s.albums.get(id).cloned().ok_or(FetchError::NotFound)?, lie);
        Ok(Pretend(AlbumFetch { song_count, tracks }))
    }

    async fn starred_songs(&self) -> Result<Pretend<Vec<ServerTrack>>, FetchError> {
        pause().await;
        let mut s = self.server.now();
        let lie = s.ask(STARRED_ID)?;
        Ok(Pretend(told(s.starred.get(&self.who).cloned().unwrap_or_default(), lie).0))
    }

    async fn stock(
        &self,
        key: &str,
        allowed: Option<&HashSet<String>>,
    ) -> Result<Pretend<Vec<ServerTrack>>, FetchError> {
        pause().await;
        let mut s = self.server.now();
        let lie = s.ask(&format!("stock:{key}"))?;
        let list = s.stock.get(&(self.who.clone(), key.into())).cloned();
        let mut list = told(list.ok_or(FetchError::Failed("no play log".into()))?, lie).0;
        list.retain(|t| allowed.is_none_or(|a| a.contains(&t.id)));
        Ok(Pretend(list))
    }

    async fn approved(&self) -> Result<Option<Pretend<HashSet<String>>>, FetchError> {
        let Some(_) = self.server.now().approved.get(&self.who) else { return Ok(None) };
        pause().await;
        let mut s = self.server.now();
        let lie = s.ask("approved")?;
        let list = s.approved.get(&self.who).cloned().unwrap_or_default();
        Ok(Some(Pretend(if lie == Some(Lie::Empty) { HashSet::new() } else { list })))
    }
}

/// Where every account's sources and claims are kept, and every server's downloads.
pub trait Home: Send + Sync + 'static {
    type Store: SyncStore + Send + Sync + 'static;
    fn account(&self, owner: &str, pool: &str) -> Self::Store;
    /// Takes an account off this computer, with what it claimed. Its files wait for a sweep.
    fn forget_owner(&self, owner: &str);
}

#[derive(Default)]
struct Rows {
    sources: Vec<(String, Source)>,
    /// Owner, pool, source, track.
    claims: BTreeSet<(String, String, String, String)>,
    downloads: Vec<(String, Download)>,
    held: BTreeMap<String, Held>,
    /// Owner, track, when.
    lost: Vec<(String, String, i64)>,
    /// Owner, source, track, and when.
    by_hand: BTreeMap<(String, String, String), i64>,
}

/// In memory, and as simple as can be.
#[derive(Clone, Default)]
pub struct FakeHome(Arc<Mutex<Rows>>);

impl Home for FakeHome {
    type Store = FakeStore;

    fn account(&self, owner: &str, pool: &str) -> FakeStore {
        FakeStore { home: self.clone(), owner: owner.into(), pool: pool.into() }
    }

    fn forget_owner(&self, owner: &str) {
        let mut r = lock(&self.0);
        r.claims.retain(|c| c.0 != owner);
        r.sources.retain(|(o, _)| o != owner);
    }
}

pub struct FakeStore {
    home: FakeHome,
    owner: String,
    pool: String,
}

impl FakeStore {
    /// The person takes `songs` out of `source` themselves.
    pub fn take_out(&self, source: &str, songs: &str, now: i64) {
        let marks = songs.split(' ').map(|s| ((self.owner.clone(), source.into(), s.into()), now));
        self.rows().by_hand.extend(marks);
    }

    fn rows(&self) -> MutexGuard<'_, Rows> {
        lock(&self.home.0)
    }

    fn with_source(&self, source: &str, f: impl FnOnce(&mut Source)) {
        if let Some((_, s)) = self.rows().sources.iter_mut().find(|(o, s)| *o == self.owner && s.id == source) {
            f(s);
        }
    }
}

impl PoolStore for FakeStore {
    fn pool(&self) -> &str {
        &self.pool
    }

    fn claimed(&self) -> Result<HashSet<String>, StoreError> {
        Ok(self.rows().claims.iter().filter(|c| c.1 == self.pool).map(|c| c.3.clone()).collect())
    }

    fn downloads(&self) -> Result<Vec<Download>, StoreError> {
        Ok(self.rows().downloads.iter().filter(|(p, _)| *p == self.pool).map(|(_, d)| d.clone()).collect())
    }

    fn save_downloads(&self, rows: &[Download]) -> Result<(), StoreError> {
        let mut r = self.rows();
        for d in rows {
            match r.downloads.iter_mut().find(|(p, old)| *p == self.pool && old.track.id == d.track.id) {
                Some((_, old)) => *old = d.clone(),
                None => r.downloads.push((self.pool.clone(), d.clone())),
            }
        }
        Ok(())
    }

    fn letting_go(&self, files: &[Doomed]) -> Result<(), StoreError> {
        let going: HashSet<&str> = files.iter().map(Doomed::track).collect();
        let mut r = self.rows();
        let rows = r.downloads.iter_mut().filter(|(p, d)| *p == self.pool && going.contains(d.track.id.as_str()));
        rows.for_each(|(_, d)| d.state = DownloadState::Queued);
        Ok(())
    }

    fn forget(&self, files: &[Doomed]) -> Result<(), StoreError> {
        let gone: HashSet<&str> = files.iter().map(Doomed::track).collect();
        self.rows().downloads.retain(|(p, d)| *p != self.pool || !gone.contains(d.track.id.as_str()));
        Ok(())
    }

    fn retry_failed(&self) -> Result<(), StoreError> {
        let mut r = self.rows();
        let failed = r.downloads.iter_mut().filter(|(p, d)| *p == self.pool && d.state == DownloadState::Failed);
        failed.for_each(|(_, d)| {
            d.state = DownloadState::Queued;
            d.error = None;
        });
        Ok(())
    }
}

impl SyncStore for FakeStore {
    fn sources(&self) -> Result<Vec<Source>, StoreError> {
        Ok(self.rows().sources.iter().filter(|(o, _)| *o == self.owner).map(|(_, s)| s.clone()).collect())
    }

    fn claims(&self, source: &str) -> Result<HashSet<String>, StoreError> {
        let r = self.rows();
        Ok(r.claims.iter().filter(|c| c.0 == self.owner && c.2 == source).map(|c| c.3.clone()).collect())
    }

    fn set_cover(&self, source: &str, cover: &str) -> Result<(), StoreError> {
        self.with_source(source, |s| s.cover_art = Some(cover.into()));
        Ok(())
    }

    fn apply(&self, change: &ClaimChange) -> Result<(), StoreError> {
        let mut r = self.rows();
        if !r.sources.iter().any(|(o, s)| *o == self.owner && s.id == change.source()) {
            return Ok(());
        }
        let claim = |t: &String| (self.owner.clone(), self.pool.clone(), change.source().to_string(), t.clone());
        r.claims.extend(change.add().iter().map(claim));
        change.remove().iter().for_each(|t| {
            r.claims.remove(&claim(t));
        });
        Ok(())
    }

    fn fetched(&self, records: &[FetchRecord]) -> Result<(), StoreError> {
        for f in records {
            self.with_source(f.source(), |s| {
                s.changed = f.changed().map(String::from);
                s.name = f.name().into();
                s.last_full_fetch = f.at();
            });
        }
        Ok(())
    }

    fn drop_gone(&self, gone: &Gone) -> Result<(), StoreError> {
        self.remove_source(gone.source())
    }

    fn switch_on(&self, source: &Source) -> Result<(), StoreError> {
        let mut r = self.rows();
        r.sources.retain(|(o, s)| *o != self.owner || s.id != source.id);
        r.sources.push((self.owner.clone(), source.clone()));
        Ok(())
    }

    fn remove_source(&self, source: &str) -> Result<(), StoreError> {
        let mut r = self.rows();
        r.claims.retain(|c| c.0 != self.owner || c.2 != source);
        r.sources.retain(|(o, s)| *o != self.owner || s.id != source);
        Ok(())
    }

    fn held(&self) -> Result<Option<Held>, StoreError> {
        Ok(self.rows().held.get(&self.owner).cloned())
    }

    fn set_held(&self, held: Option<&Held>) -> Result<(), StoreError> {
        let mut r = self.rows();
        match held {
            Some(h) => r.held.insert(self.owner.clone(), h.clone()),
            None => r.held.remove(&self.owner),
        };
        Ok(())
    }

    fn lost_since(&self, since: i64) -> Result<HashSet<String>, StoreError> {
        Ok(self.rows().lost.iter().filter(|l| l.0 == self.owner && l.2 >= since).map(|l| l.1.clone()).collect())
    }

    fn note_lost(&self, songs: &BTreeSet<String>, now: i64, since: i64) -> Result<(), StoreError> {
        let mut r = self.rows();
        r.lost.retain(|l| l.2 >= since);
        r.lost.extend(songs.iter().map(|s| (self.owner.clone(), s.clone(), now)));
        Ok(())
    }

    fn by_hand(&self, source: &str) -> Result<HashSet<String>, StoreError> {
        let r = self.rows();
        Ok(r.by_hand.keys().filter(|b| b.0 == self.owner && b.1 == source).map(|b| b.2.clone()).collect())
    }

    fn by_hand_done(&self, source: &str, songs: &BTreeSet<String>, whole: i64) -> Result<(), StoreError> {
        let done = |s: &String, at: i64| if s.is_empty() { at <= whole } else { songs.contains(s) };
        self.rows().by_hand.retain(|b, at| b.0 != self.owner || b.1 != source || !done(&b.2, *at));
        Ok(())
    }
}

/// The disk: what was deleted, in order.
#[derive(Clone, Default)]
pub struct FakeFiles(Arc<Mutex<Vec<String>>>);

impl FakeFiles {
    pub fn deleted(&self) -> Vec<String> {
        lock(&self.0).clone()
    }
}

impl FileRemover for FakeFiles {
    fn remove(&mut self, file: &Doomed) -> Result<(), String> {
        lock(&self.0).push(file.track().into());
        Ok(())
    }
}

/// What's playing, and the time.
#[derive(Clone, Default)]
pub struct FakeAround(Arc<Mutex<(HashSet<String>, i64)>>);

impl FakeAround {
    pub fn play(&self, songs: &str) {
        lock(&self.0).0 = set(songs);
    }

    pub fn wait(&self, ms: i64) {
        lock(&self.0).1 += ms;
    }
}

impl Around for FakeAround {
    fn playing(&self) -> HashSet<String> {
        lock(&self.0).0.clone()
    }

    fn now(&self) -> i64 {
        1_000_000 + lock(&self.0).1
    }
}

/// Every download that's waiting is finished.
pub fn complete_all(store: &impl PoolStore) {
    let mut rows = store.downloads().expect("reads");
    for d in rows.iter_mut().filter(|d| d.state == DownloadState::Queued) {
        d.state = DownloadState::Done;
        d.path = Some(format!("/music/{}.{}", d.track.id, d.track.suffix));
    }
    store.save_downloads(&rows).expect("saves");
}

/// The songs downloaded.
pub fn on_disk(store: &impl PoolStore) -> HashSet<String> {
    let rows = store.downloads().expect("reads").into_iter();
    rows.filter(|d| d.state == DownloadState::Done).map(|d| d.track.id).collect()
}
