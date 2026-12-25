//! Where downloaded songs and their covers are kept. A song's file is named by its id, in the app's own folder or one the
//! user has chosen, and the database has its name below that, so the folder can move.
//!
//! **A folder that isn't there is not an empty one**: a disk that's unplugged takes nothing with it. The one chosen has a
//! mark in it, so what's left at a mount point when the disk's away isn't taken for it, and nor is another Seiðr's (another
//! computer's, on a shared disk): each would delete what the other wants.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, SystemTime};

use seidr_core::cover_id::{is_stamped, stable};
use seidr_core::downloads::{ENDINGS, ending, stem};
use seidr_core::server::md5;
use seidr_core::sync::{Doomed, FileRemover};

use crate::db::{Prefs, Store};
use crate::server::private_dir;
use crate::{lock, random_hex};

const FOLDER: &str = "music_folder";
/// Where the songs were, while they move.
const BEFORE: &str = "music_folder_before";
const MARK: &str = ".seidr-music";
/// What this Seiðr's mark says.
const OUR_MARK: &str = "music_mark";
/// The folder made in the one that's chosen: nothing else in there is ever touched.
const OURS: &str = "Seidr";
/// How long a cover whose id says nothing of its version is good for.
const OLD: Duration = Duration::from_secs(30 * 24 * 60 * 60);

pub(crate) struct Folders {
    /// In the app's own folder.
    usual: PathBuf,
    covers: PathBuf,
    prefs: Prefs,
    now: RwLock<Roots>,
    /// By server, then by what they show: covers to stand in for another version of theirs.
    saved: Mutex<HashMap<String, HashMap<String, PathBuf>>>,
    /// The new folder's on a disk with no room.
    #[cfg(test)]
    pub no_room: std::sync::atomic::AtomicBool,
}

#[derive(Clone, Debug)]
struct Roots {
    now: PathBuf,
    before: Option<PathBuf>,
}

/// A song's files, all in its server's folder.
fn name(pool: &str, file: &str) -> String {
    if pool == "main" { file.into() } else { format!("{}/{file}", stem(pool)) }
}

/// A name of ours: never a way out of the folder.
fn is_ours(rel: &str) -> bool {
    !rel.is_empty() && Path::new(rel).components().all(|c| matches!(c, Component::Normal(_)))
}

pub(crate) fn gone(e: io::Error) -> io::Result<()> {
    if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) { Ok(()) } else { Err(e) }
}

/// One file or folder, whatever it's called: a link, or the same disk in two places.
fn same(a: &Path, b: &Path) -> bool {
    let is = |p: &Path| fs::metadata(p).map(|m| (m.dev(), m.ino())).ok();
    a == b || is(a).is_some_and(|one| is(b) == Some(one))
}

fn remove(file: &Path) -> io::Result<()> {
    fs::remove_file(file).or_else(gone)
}

pub(crate) fn is_full(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::StorageFull | ErrorKind::QuotaExceeded)
}

/// So the name's there after a power cut, and not just what's in it.
fn sync_folder(file: &Path) {
    if let Some(folder) = file.parent().and_then(|d| File::open(d).ok()) {
        let _ = folder.sync_all();
    }
}

impl Folders {
    pub fn new(data: &Path, prefs: Prefs) -> Folders {
        let usual = data.join("music");
        let get = |key| prefs.get(Store::Device, key);
        let path = |p: String| if p.is_empty() { usual.clone() } else { PathBuf::from(p) };
        let now = Roots { now: path(get(FOLDER).unwrap_or_default()), before: get(BEFORE).map(path) };
        Folders {
            covers: data.join("covers"),
            usual,
            prefs,
            now: RwLock::new(now),
            saved: Mutex::default(),
            #[cfg(test)]
            no_room: std::sync::atomic::AtomicBool::default(),
        }
    }

    fn roots(&self) -> Roots {
        self.now.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    fn set_roots(&self, to: Roots) -> io::Result<()> {
        let text = |p: &Path| if p == self.usual { String::new() } else { p.to_string_lossy().into_owned() };
        let (now, before) = (text(&to.now), to.before.as_deref().map(text));
        // Together: one without the other names the wrong folder.
        let both = [(BEFORE, before.as_deref()), (FOLDER, Some(now.as_str()).filter(|p| !p.is_empty()))];
        self.prefs.set_all(Store::Device, &both).map_err(io::Error::other)?;
        *self.now.write().unwrap_or_else(std::sync::PoisonError::into_inner) = to;
        Ok(())
    }

    /// The user's own choice, if it isn't the usual one.
    pub fn chosen(&self) -> Option<PathBuf> {
        Some(self.roots().now).filter(|p| *p != self.usual)
    }

    pub fn is_moving(&self) -> bool {
        self.roots().before.is_some()
    }

    fn is_there(&self, root: &Path) -> bool {
        if root == self.usual { private_dir(root).is_ok() } else { self.is_marked(root) }
    }

    fn is_marked(&self, root: &Path) -> bool {
        let ours = self.prefs.get(Store::Device, OUR_MARK);
        ours.is_some() && fs::read_to_string(root.join(MARK)).ok() == ours
    }

    /// The folder for songs inside `chosen`: one of ours, or a new one.
    fn within(&self, chosen: &Path) -> PathBuf {
        if self.is_marked(chosen) {
            return chosen.to_owned();
        }
        let names = std::iter::once(OURS.to_owned()).chain((2..).map(|n| format!("{OURS} {n}")));
        let mut all = names.map(|n| chosen.join(n));
        all.find(|f| self.is_marked(f) || !f.join(MARK).exists()).expect("it never ends")
    }

    /// Songs can be put there now.
    pub fn ready(&self) -> bool {
        self.is_there(&self.roots().now)
    }

    /// Where a downloaded song's file is, if it's there.
    pub fn find(&self, rel: &str) -> Option<PathBuf> {
        let r = self.roots();
        let at = |root: &PathBuf| Some(root.join(rel)).filter(|p| p.is_file());
        if is_ours(rel) { at(&r.now).or_else(|| r.before.as_ref().and_then(at)) } else { None }
    }

    /// Where a song's being put together.
    pub fn part(&self, pool: &str, id: &str) -> io::Result<PathBuf> {
        let r = self.roots();
        if !self.is_there(&r.now) {
            return Err(io::Error::new(ErrorKind::NotFound, "the folder for music isn't there"));
        }
        let part = r.now.join(name(pool, &format!("{}.part", stem(id))));
        if let Some(folder) = part.parent() {
            fs::create_dir_all(folder)?;
        }
        Ok(part)
    }

    /// Puts a finished part in its place, over any version before, and gives its name for the database. **Only for the
    /// downloader's commit, holding the lock on the files.**
    pub fn keep(&self, pool: &str, id: &str, suffix: &str, part: &Path) -> io::Result<String> {
        let rel = name(pool, &format!("{}.{}", stem(id), ending(suffix)));
        let r = self.roots();
        let file = r.now.join(&rel);
        // Somebody playing the one before goes on with it.
        fs::rename(part, &file)?;
        sync_folder(&file);
        remove(&note(part))?;
        if let Some(old) = r.before.map(|b| b.join(&rel)).filter(|old| !same(old, &file)) {
            remove(&old)?;
        }
        Ok(rel)
    }

    /// The version before, in another format, once the new one's in place.
    pub fn drop_older(&self, rel: &str) -> io::Result<()> {
        let r = self.roots();
        if !is_ours(rel) {
            return Ok(());
        }
        [Some(r.now), r.before].into_iter().flatten().try_for_each(|root| remove(&root.join(rel)))
    }

    /// What there's room for, in bytes.
    pub fn free(&self) -> Option<u64> {
        let root = self.roots().now;
        self.is_there(&root).then_some(())?;
        let s = rustix::fs::statvfs(&root).ok()?;
        Some(s.f_bavail * s.f_frsize)
    }

    // -- another folder

    /// From now on songs go in `folder` (None: the usual one), and those there are move by themselves
    /// ([`Folders::move_one`]). True if there's anything to move from. While they move there's only the way back.
    pub fn choose(&self, folder: Option<&Path>) -> io::Result<bool> {
        let r = self.roots();
        let to = folder.map_or_else(|| self.usual.clone(), |f| self.within(f));
        if same(&to, &r.now) {
            return Ok(false);
        }
        // Stuck half-way, one of the two disks gone for good, they may have another go.
        let whole = |root: &PathBuf| self.is_there(root);
        let back = r.before.as_ref().is_some_and(|b| same(b, &to));
        if !back && r.before.as_ref().is_some_and(whole) && whole(&r.now) {
            return Err(io::Error::new(ErrorKind::ResourceBusy, "still moving"));
        }
        if to != self.usual {
            fs::create_dir_all(&to)?;
            let mark = self.prefs.get(Store::Device, OUR_MARK).unwrap_or_else(|| random_hex(16));
            self.prefs.set_all(Store::Device, &[(OUR_MARK, Some(&mark))]).map_err(io::Error::other)?;
            // It can be written to, for one thing.
            let mut file = File::create(to.join(MARK))?;
            io::Write::write_all(&mut file, mark.as_bytes())?;
            file.sync_all()?;
        }
        // A disk that's gone has nothing to bring.
        let before = [Some(r.now), r.before].into_iter().flatten().find(|old| !same(old, &to) && self.is_there(old));
        let any = before.is_some();
        self.set_roots(Roots { now: to, before })?;
        Ok(any)
    }

    /// Moves one song. True if it's in the new folder now. With the lock on the files held.
    pub fn move_one(&self, rel: &str) -> io::Result<bool> {
        let r = self.roots();
        let Some(before) = r.before.filter(|_| is_ours(rel)) else { return Ok(true) };
        if !self.is_there(&before) || !self.is_there(&r.now) {
            return Err(io::Error::new(ErrorKind::NotFound, "a folder for music isn't there"));
        }
        let (from, to) = (before.join(rel), r.now.join(rel));
        let size = match fs::metadata(&from) {
            Ok(m) => m.len(),
            Err(e) => return gone(e).map(|()| to.is_file()),
        };
        if same(&from, &to) {
            return Ok(true);
        }
        // Copied before it was stopped, perhaps.
        if fs::metadata(&to).is_ok_and(|m| m.len() == size) {
            return remove(&from).map(|()| true);
        }
        #[cfg(test)]
        if self.no_room.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(ErrorKind::StorageFull.into());
        }
        if let Some(folder) = to.parent() {
            fs::create_dir_all(folder)?;
        }
        if fs::rename(&from, &to).is_ok() {
            sync_folder(&to);
            return Ok(true);
        }
        // Another disk. The old one goes only once the new one's safe.
        let beside = to.with_extension("tmp");
        let copied = (|| {
            let mut out = File::create(&beside)?;
            let n = io::copy(&mut File::open(&from)?, &mut out)?;
            out.sync_all()?;
            if n == size { Ok(()) } else { Err(io::Error::other("it changed while it was copied")) }
        })();
        if let Err(e) = copied {
            let _ = remove(&beside);
            return Err(e);
        }
        fs::rename(&beside, &to)?;
        sync_folder(&to);
        remove(&from)?;
        Ok(true)
    }

    /// The song's still in the old folder: somebody changed their mind, and it was passed already.
    pub fn is_left(&self, rel: &str) -> bool {
        let r = self.roots();
        let old = r.before.filter(|_| is_ours(rel)).map(|b| b.join(rel));
        old.is_some_and(|old| old.is_file() && !same(&old, &r.now.join(rel)))
    }

    /// Everything's been moved: the old folder keeps nothing of ours.
    pub fn moved(&self) {
        let r = self.roots();
        let Some(before) = r.before else { return };
        // First, or stopped in between they'd be moving for ever, from a folder without its mark.
        if let Err(e) = self.set_roots(Roots { before: None, now: r.now.clone() }) {
            return log::warn!("the music has moved, but that can't be saved: {e}");
        }
        if same(&before, &r.now) {
            return;
        }
        // Parts of songs, which start again in the new one.
        let folders = fs::read_dir(&before).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir());
        for folder in folders.collect::<Vec<_>>().iter().chain([&before]) {
            for file in fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()) {
                let name = file.file_name().and_then(|n| n.to_str()).unwrap_or_default();
                if name.ends_with(".part") || name.ends_with(".part.since") {
                    let _ = remove(&file);
                }
            }
            if *folder != before {
                let _ = fs::remove_dir(folder);
            }
        }
        if before != self.usual {
            let _ = remove(&before.join(MARK));
            let _ = fs::remove_dir(&before);
        }
    }

    // -- covers

    fn cover_folder(&self, pool: &str) -> PathBuf {
        self.covers.join(stem(pool))
    }

    /// `<what it shows>@<its very id>.jpg`.
    fn cover_file(&self, pool: &str, id: &str) -> PathBuf {
        self.cover_folder(pool).join(format!("{}@{}.jpg", stem(&stable(id)), &md5(id)[..8]))
    }

    /// The saved cover, or another version of the same picture.
    pub fn cover(&self, pool: &str, id: &str) -> Option<PathBuf> {
        let usable = |f: &PathBuf| fs::metadata(f).is_ok_and(|m| m.is_file() && m.len() > 0);
        let own = Some(self.cover_file(pool, id)).filter(usable);
        own.or_else(|| {
            let mut all = lock(&self.saved);
            let of_pool = all.entry(pool.into()).or_insert_with(|| {
                let files = fs::read_dir(self.cover_folder(pool)).into_iter().flatten().flatten().map(|e| e.path());
                files.filter(usable).filter_map(|f| Some((shows(&f)?, f))).collect()
            });
            of_pool.get(&stem(&stable(id))).cloned().filter(usable)
        })
    }

    /// Whether to fetch it: it's missing, or it's old and its id says nothing of its version.
    pub fn cover_due(&self, pool: &str, id: &str) -> bool {
        let Ok(m) = fs::metadata(self.cover_file(pool, id)) else { return true };
        let old = || m.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > OLD);
        m.len() == 0 || (!is_stamped(id) && old())
    }

    /// The server has no such picture: the one there is will do for another while.
    pub fn cover_refused(&self, pool: &str, id: &str) {
        if let Ok(f) = File::options().append(true).open(self.cover_file(pool, id)) {
            let _ = f.set_modified(SystemTime::now());
        }
    }

    pub fn save_cover(&self, pool: &str, id: &str, picture: &[u8]) -> io::Result<()> {
        let (folder, file) = (self.cover_folder(pool), self.cover_file(pool, id));
        private_dir(&folder)?;
        let beside = folder.join(format!("{}.tmp", random_hex(8)));
        let written = (|| {
            let mut f = File::create(&beside)?;
            io::Write::write_all(&mut f, picture)?;
            f.sync_all()?;
            fs::rename(&beside, &file)
        })();
        if written.is_err() {
            let _ = remove(&beside);
        }
        written?;
        if let (Some(of_pool), Some(shows)) = (lock(&self.saved).get_mut(pool), shows(&file)) {
            of_pool.insert(shows, file);
        }
        Ok(())
    }

    /// Deletes every saved cover of `pool`'s but `keep`, and what an interrupted save left. One that's wanted and not here
    /// yet keeps its older version.
    pub fn prune_covers(&self, pool: &str, keep: &[String]) {
        let files: std::collections::HashSet<_> = keep.iter().map(|id| self.cover_file(pool, id)).collect();
        let missing = keep.iter().filter(|id| fs::metadata(self.cover_file(pool, id)).is_err());
        let stand_ins: std::collections::HashSet<_> = missing.map(|id| stem(&stable(id))).collect();
        for file in fs::read_dir(self.cover_folder(pool)).into_iter().flatten().flatten().map(|e| e.path()) {
            let wanted = files.contains(&file) || shows(&file).is_some_and(|s| stand_ins.contains(&s));
            if !wanted {
                let _ = remove(&file);
            }
        }
        lock(&self.saved).remove(pool);
    }
}

/// What a saved cover shows, by its file's name.
fn shows(file: &Path) -> Option<String> {
    let name = file.file_name()?.to_str()?.strip_suffix(".jpg")?;
    Some(name.rsplit_once('@')?.0.to_owned())
}

/// Beside a part: which version of the song it's of.
pub(crate) fn note(part: &Path) -> PathBuf {
    let mut name = part.as_os_str().to_owned();
    name.push(".since");
    name.into()
}

/// What deletes songs. There's one, inside the lock on the files.
pub(crate) struct Remover(pub std::sync::Arc<Folders>);

impl FileRemover for Remover {
    fn remove(&mut self, file: &Doomed) -> Result<(), String> {
        let r = self.0.roots();
        let roots: Vec<_> = [Some(r.now), r.before].into_iter().flatten().collect();
        // Looked at before anything's deleted: the row stays until all of it can be.
        if let Some(away) = roots.iter().find(|root| !self.0.is_there(root)) {
            return Err(format!("{} isn't there", away.display()));
        }
        let stem = stem(file.track());
        let endings = ENDINGS.iter().copied().chain(["part", "part.since", "tmp"]);
        let names = endings.map(|e| name(file.pool(), &format!("{stem}.{e}")));
        for rel in names.chain(file.path().filter(|p| is_ours(p)).map(String::from)) {
            for root in &roots {
                remove(&root.join(&rel)).map_err(|e| format!("{rel}: {e}"))?;
            }
        }
        log::info!("deleted {}", file.track());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use seidr_core::sync::testing::{FakeAround, track};
    use seidr_core::sync::{Download, DownloadState, Files, PoolStore, sweep};

    use super::*;
    use crate::db::Db;
    use crate::sync_store::Pool;

    struct Rig {
        dir: tempfile::TempDir,
        db: Db,
        folders: Arc<Folders>,
    }

    impl Rig {
        fn new() -> Rig {
            let dir = tempfile::tempdir().expect("folder");
            let db = Db::in_memory().expect("opens");
            let folders = Arc::new(Folders::new(&dir.path().join("data"), Prefs::new(db.clone())));
            assert!(folders.ready());
            Rig { dir, db, folders }
        }

        fn put(&self, pool: &str, id: &str, suffix: &str) -> String {
            let part = self.folders.part(pool, id).expect("a part");
            fs::write(&part, id).expect("written");
            let rel = self.folders.keep(pool, id, suffix, &part).expect("kept");
            let row =
                Download { state: DownloadState::Done, path: Some(rel.clone()), ..Download::queued(&track(id), 0) };
            Pool::new(self.db.clone(), pool).save_downloads(&[row]).expect("saved");
            rel
        }

        /// Nobody claims anything, so all of it goes.
        fn sweep(&self, pool: &str) -> seidr_core::sync::SyncReport {
            let mut files = Files::new(Remover(self.folders.clone()));
            sweep(&mut files, &Pool::new(self.db.clone(), pool), &FakeAround::default()).expect("swept")
        }
    }

    #[test]
    fn a_songs_files_go_and_nobody_elses() {
        let r = Rig::new();
        let root = r.dir.path().join("data/music");
        r.put("main", "a", "flac");
        r.put("s2", "a", "flac");
        // Navidrome's ids have no dots. Other servers' may.
        fs::write(root.join("a.b.flac"), "x").expect("written");
        for more in ["a.part", "a.part.since", "a.mp3"] {
            fs::write(root.join(more), "x").expect("written");
        }
        assert_eq!(r.sweep("main").deleted, ["a"]);
        let mut left: Vec<_> = fs::read_dir(&root).expect("reads").flatten().map(|e| e.file_name()).collect();
        left.sort();
        assert_eq!(left, ["a.b.flac", "s2"]);
        assert!(root.join("s2/a.flac").is_file());
    }

    #[test]
    fn a_path_that_isnt_ours_is_never_followed() {
        let r = Rig::new();
        let theirs = r.dir.path().join("precious");
        fs::write(&theirs, "x").expect("written");
        for path in [theirs.to_str().expect("text"), "../../precious", ""] {
            let row = Download { path: Some(path.into()), ..Download::queued(&track("a"), 0) };
            Pool::new(r.db.clone(), "main").save_downloads(&[row]).expect("saved");
            r.sweep("main");
            assert!(theirs.is_file(), "{path}");
            assert_eq!(r.folders.find(path), None);
        }
    }

    #[test]
    fn a_disk_thats_away_takes_nothing_with_it() {
        let r = Rig::new();
        let disk = r.dir.path().join("disk");
        fs::create_dir(&disk).expect("made");
        assert!(!r.folders.choose(Some(&disk)).expect("chosen") || r.folders.is_moving());
        r.folders.moved();
        r.put("main", "a", "flac");
        // Unplugged: the mount point's an empty folder.
        fs::rename(&disk, r.dir.path().join("away")).expect("away");
        fs::create_dir(&disk).expect("made");
        assert!(!r.folders.ready() && r.folders.part("main", "b").is_err() && r.folders.free().is_none());
        let report = r.sweep("main");
        assert_eq!((report.deleted.len(), report.stuck.len()), (0, 1));
        assert!(fs::read_dir(&disk).expect("reads").next().is_none(), "nothing's written there either");
        // Back, and the deletion with it.
        fs::remove_dir(&disk).expect("gone");
        fs::rename(r.dir.path().join("away"), &disk).expect("back");
        assert_eq!(r.sweep("main").deleted, ["a"]);
    }

    #[test]
    fn songs_move_to_another_folder_and_play_all_the_while() {
        let r = Rig::new();
        let rels = [r.put("main", "a", "flac"), r.put("s2", "a", "mp3"), r.put("main", "b", "flac")];
        fs::write(r.dir.path().join("data/music/c.part"), "x").expect("written");
        let disk = r.dir.path().join("disk");
        assert!(r.folders.choose(Some(&disk)).expect("chosen"));
        assert!(r.folders.choose(Some(&r.dir.path().join("third"))).is_err(), "one at a time");
        assert!(r.folders.move_one(&rels[0]).expect("moved"));
        assert!(rels.iter().all(|rel| r.folders.find(rel).is_some()));
        // Stopped in the middle, and started again.
        let again = Folders::new(&r.dir.path().join("data"), Prefs::new(r.db.clone()));
        assert!(again.is_moving() && rels.iter().all(|rel| again.find(rel).is_some()));
        assert!(rels.iter().all(|rel| again.move_one(rel).expect("moved")));
        again.moved();
        assert!(!again.is_moving());
        assert_eq!(fs::read_dir(r.dir.path().join("data/music")).expect("reads").count(), 0);
        assert!(disk.join("Seidr/s2/a.mp3").is_file());
        assert_eq!(again.chosen(), Some(disk.join("Seidr")));
        // And home again. Nothing of ours is left there, and what isn't ours is.
        fs::write(disk.join("Seidr/holiday.jpg"), "x").expect("written");
        assert!(again.choose(None).expect("chosen"));
        assert!(rels.iter().all(|rel| again.move_one(rel).expect("moved")));
        again.moved();
        let left: Vec<_> = fs::read_dir(disk.join("Seidr")).expect("reads").flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, ["holiday.jpg"]);
        assert!(rels.iter().all(|rel| again.find(rel).is_some_and(|f| f.starts_with(r.dir.path().join("data")))));
    }

    /// Whatever the settings say, however they came to.
    #[test]
    fn a_song_thats_there_already_is_never_deleted_as_moved() {
        let r = Rig::new();
        let (data, prefs) = (r.dir.path().join("data"), Prefs::new(r.db.clone()));
        let rels = [r.put("main", "a", "flac"), r.put("s2", "a", "mp3")];
        let link = r.dir.path().join("link");
        std::os::unix::fs::symlink(data.join("music"), &link).expect("linked");
        let mark = random_hex(16);
        fs::write(link.join(MARK), &mark).expect("written");
        prefs.set(Store::Device, OUR_MARK, Some(&mark));
        for before in ["", link.to_str().expect("text")] {
            prefs.set(Store::Device, BEFORE, Some(before));
            let again = Folders::new(&data, prefs.clone());
            assert!(rels.iter().all(|rel| again.move_one(rel).expect("moved")));
            // Nor is one that comes meanwhile.
            let part = again.part("main", "b").expect("a part");
            fs::write(&part, "b").expect("written");
            let b = again.keep("main", "b", "flac", &part).expect("kept");
            again.moved();
            assert!(!again.is_moving() && again.find(&b).is_some());
            assert!(rels.iter().all(|rel| again.find(rel).is_some()), "{before:?}");
            assert!(link.join(MARK).exists());
        }
        // The same folder by another name is no other folder.
        let disk = r.dir.path().join("disk");
        r.folders.choose(Some(&disk)).expect("chosen");
        let other = r.dir.path().join("other");
        std::os::unix::fs::symlink(&disk, &other).expect("linked");
        r.folders.moved();
        assert!(!r.folders.choose(Some(&other)).expect("the same") && !r.folders.is_moving());
    }

    #[test]
    fn a_choice_that_cant_be_saved_changes_nothing() {
        let r = Rig::new();
        let rel = r.put("main", "a", "flac");
        // The second of the two settings.
        let full = "CREATE TRIGGER full BEFORE INSERT ON pref WHEN NEW.key = 'music_folder'
            BEGIN SELECT RAISE(ABORT, 'disk full'); END";
        r.db.with(|c| c.execute_batch(full)).expect("made");
        assert!(r.folders.choose(Some(&r.dir.path().join("disk"))).is_err());
        assert!(!r.folders.is_moving() && r.folders.chosen().is_none());
        let again = Folders::new(&r.dir.path().join("data"), Prefs::new(r.db.clone()));
        assert!(!again.is_moving() && again.move_one(&rel).expect("nothing to do") && again.find(&rel).is_some());
    }

    #[test]
    fn two_of_us_never_share_a_folder() {
        let (a, b) = (Rig::new(), Rig::new());
        let disk = a.dir.path().join("disk");
        a.folders.choose(Some(&disk)).expect("chosen");
        b.folders.choose(Some(&disk)).expect("chosen");
        assert_ne!(a.folders.chosen(), b.folders.chosen());
        a.folders.moved();
        // The one inside, picked by hand.
        assert!(!a.folders.choose(Some(&disk.join("Seidr"))).expect("the same"));
        assert_eq!(a.folders.chosen(), Some(disk.join("Seidr")));
    }

    #[test]
    fn covers_stand_in_for_their_other_versions() {
        let r = Rig::new();
        let f = &r.folders;
        assert!(f.cover_due("main", "al-1_65a1b2c3") && f.cover("main", "al-1_65a1b2c3").is_none());
        f.save_cover("main", "al-1_65a1b2c3", b"one").expect("saved");
        assert!(!f.cover_due("main", "al-1_65a1b2c3") && f.cover_due("main", "al-1_65a1b2c4"));
        let read = |pool: &str, id: &str| f.cover(pool, id).map(|p| fs::read(p).expect("reads"));
        assert_eq!(read("main", "dc-1:2").as_deref(), Some(&b"one"[..]));
        assert_eq!(read("s2", "al-1_65a1b2c3"), None);
        // Still wanted by a newer id, so it stays; then that one's here.
        f.prune_covers("main", &["al-1_65a1b2c4".into()]);
        assert_eq!(read("main", "al-1_65a1b2c4").as_deref(), Some(&b"one"[..]));
        f.save_cover("main", "al-1_65a1b2c4", b"two").expect("saved");
        f.prune_covers("main", &["al-1_65a1b2c4".into()]);
        assert_eq!(read("main", "al-1_65a1b2c3").as_deref(), Some(&b"two"[..]));
        // Left empty by a power cut: as good as missing.
        fs::write(f.cover_file("main", "al-9"), "").expect("written");
        assert!(f.cover_due("main", "al-9") && f.cover("main", "al-9").is_none());
        f.prune_covers("main", &[]);
        assert_eq!(fs::read_dir(r.dir.path().join("data/covers/main")).expect("reads").count(), 0);
    }

    #[test]
    fn an_unstamped_cover_is_looked_at_again_after_a_month() {
        let r = Rig::new();
        r.folders.save_cover("main", "1234", b"x").expect("saved");
        let age = |days: u64| {
            let f = File::options().append(true).open(r.folders.cover_file("main", "1234")).expect("there");
            f.set_modified(SystemTime::now() - Duration::from_secs(days * 86400)).expect("dated");
        };
        age(29);
        assert!(!r.folders.cover_due("main", "1234"));
        age(31);
        assert!(r.folders.cover_due("main", "1234"));
        r.folders.cover_refused("main", "1234");
        assert!(!r.folders.cover_due("main", "1234"));
    }
}
