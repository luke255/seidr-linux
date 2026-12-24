//! Originals streamed lately, so going back or playing a song again doesn't fetch it twice. Each is a file with holes
//! where nothing's been fetched, and beside it a note of what's there. What was used longest ago goes first.
//!
//! It knows nothing of kids' or clean mode's rules: they're asked before anything is opened.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::clock::now_ms;
use crate::lock;
use crate::server::private_dir;

const MB: u64 = 1024 * 1024;
/// About fifteen songs of FLAC, or a tenth of what's free if that's less.
const MOST: u64 = 512 * MB;
/// Not worth having below this.
const LEAST: u64 = 100 * MB;
/// How often the server's asked whether a kept song is still the file it was.
const RECHECK: i64 = 10 * 60 * 1000;
/// The note is written again after this much more.
const NOTE: u64 = 4 * MB;

/// Stretches of a file, in order and never touching.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ranges(Vec<(u64, u64)>);

impl Ranges {
    pub fn add(&mut self, from: u64, to: u64) {
        if from >= to {
            return;
        }
        let first = self.0.partition_point(|r| r.1 < from);
        let after = self.0.partition_point(|r| r.0 <= to);
        let (mut from, mut to) = (from, to);
        for r in &self.0[first..after] {
            (from, to) = (from.min(r.0), to.max(r.1));
        }
        self.0.splice(first..after, [(from, to)]);
    }

    /// Where what's there from `at` on ends: `at` itself if it isn't.
    pub fn end(&self, at: u64) -> u64 {
        let i = self.0.partition_point(|r| r.1 <= at);
        self.0.get(i).filter(|r| r.0 <= at).map_or(at, |r| r.1)
    }

    /// Where the next stretch after `at` begins.
    pub fn next(&self, at: u64) -> Option<u64> {
        self.0.iter().map(|r| r.0).find(|from| *from > at)
    }

    pub fn total(&self) -> u64 {
        self.0.iter().map(|r| r.1 - r.0).sum()
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Note {
    /// The whole song's, in bytes.
    size: u64,
    have: Ranges,
    /// When it was last opened, and last known to match the server's, in ms.
    used: i64,
    checked: i64,
}

#[derive(Default)]
struct Entry {
    note: Note,
    /// How many are reading or writing it: it can't go while any are.
    open: usize,
    /// Bytes since the note was written.
    fresh: u64,
}

struct Shelf {
    most: u64,
    all: HashMap<String, Entry>,
}

/// The folder of them. None of it is there at all when the disk's nearly full.
pub struct Kept {
    dir: PathBuf,
    shelf: Mutex<Shelf>,
}

impl Kept {
    /// Looks at the disk: not from GTK's thread. None if there's no room for one, and the old one's deleted.
    pub fn open(dir: PathBuf) -> Option<Arc<Kept>> {
        let free = dir.parent().and_then(|p| rustix::fs::statvfs(p).ok()).map_or(0, |s| s.f_bavail * s.f_frsize);
        Kept::with(dir, free)
    }

    pub(crate) fn with(dir: PathBuf, free: u64) -> Option<Arc<Kept>> {
        let most = MOST.min(free / 10);
        if most < LEAST {
            if let Err(e) = fs::remove_dir_all(&dir)
                && e.kind() != io::ErrorKind::NotFound
            {
                log::warn!("kept streams can't be deleted: {e}");
            }
            return None;
        }
        let all =
            private_dir(&dir).and_then(|()| read(&dir)).inspect_err(|e| log::warn!("no streams kept: {e}")).ok()?;
        let kept = Kept { dir, shelf: Mutex::new(Shelf { most, all }) };
        kept.make_room(&mut lock(&kept.shelf));
        Some(Arc::new(kept))
    }

    /// The copy of what's called `key`, which may hold nothing yet. None if it can't be kept.
    pub fn song(self: &Arc<Kept>, key: &str) -> Option<Song> {
        let name = name(key);
        let file = File::options().read(true).write(true).create(true).truncate(false).open(self.dir.join(&name));
        let file = file.inspect_err(|e| log::warn!("a stream can't be kept: {e}")).ok()?;
        let mut shelf = lock(&self.shelf);
        let entry = shelf.all.entry(name.clone()).or_default();
        entry.open += 1;
        entry.note.used = now_ms();
        Some(Song { kept: self.clone(), name, file })
    }

    fn write_note(&self, name: &str, entry: &mut Entry) {
        entry.fresh = 0;
        let to = self.dir.join(format!("{name}.json"));
        let new = self.dir.join(format!("{name}.new"));
        let text = serde_json::to_vec(&entry.note).unwrap_or_default();
        if let Err(e) = fs::write(&new, text).and_then(|()| fs::rename(&new, to)) {
            log::warn!("a kept stream's note can't be written: {e}");
        }
    }

    fn make_room(&self, shelf: &mut Shelf) {
        let mut total: u64 = shelf.all.values().map(|e| e.note.have.total()).sum();
        while total > shelf.most {
            let oldest = shelf.all.iter().filter(|(_, e)| e.open == 0).min_by_key(|(_, e)| e.note.used);
            let Some(name) = oldest.map(|(n, _)| n.clone()) else { return };
            total -= shelf.all.remove(&name).map_or(0, |e| e.note.have.total());
            self.delete(&name);
        }
    }

    fn delete(&self, name: &str) {
        for file in [format!("{name}.json"), name.to_owned()] {
            let _ = fs::remove_file(self.dir.join(file));
        }
    }
}

/// Neither an address nor an id shows in the folder.
fn name(key: &str) -> String {
    use sha1::{Digest, Sha1};
    seidr_core::server::hex(Sha1::digest(key.as_bytes()))
}

/// What's there. A file with no note, or a note with no file, goes: the app was killed before it was written.
fn read(dir: &Path) -> io::Result<HashMap<String, Entry>> {
    let mut all = HashMap::new();
    let mut files = vec![];
    for file in fs::read_dir(dir)? {
        let file = file?;
        let name = file.file_name().to_string_lossy().into_owned();
        if let Some(name) = name.strip_suffix(".json") {
            let note = fs::read(file.path()).ok().and_then(|b| serde_json::from_slice::<Note>(&b).ok());
            if let Some(note) = note {
                all.insert(name.to_owned(), Entry { note, ..Entry::default() });
                continue;
            }
        }
        files.push(name);
    }
    all.retain(|name, _| {
        let there = files.contains(name);
        if !there {
            let _ = fs::remove_file(dir.join(format!("{name}.json")));
        }
        there
    });
    for file in files.iter().filter(|f| !all.contains_key(*f)) {
        let _ = fs::remove_file(dir.join(file));
    }
    Ok(all)
}

/// One song's copy, while it's open.
pub struct Song {
    kept: Arc<Kept>,
    name: String,
    file: File,
}

impl Song {
    fn with<T>(&self, f: impl FnOnce(&mut Entry) -> T) -> T {
        f(lock(&self.kept.shelf).all.entry(self.name.clone()).or_default())
    }

    /// The whole song's size, if any of it is here.
    pub fn size(&self) -> Option<u64> {
        self.with(|e| (e.note.size > 0 && e.note.have.total() > 0).then_some(e.note.size))
    }

    /// Whether to ask the server if it's still the same file.
    pub fn is_due(&self) -> bool {
        self.size().is_some() && self.with(|e| !(0..RECHECK).contains(&(now_ms() - e.note.checked)))
    }

    /// The server says the file has this many bytes now. False if it was another, and what was kept is gone.
    pub fn is_size(&self, size: u64) -> bool {
        self.with(|e| {
            let same = e.note.size == size || e.note.have.total() == 0;
            if !same {
                e.note.have.clear();
            }
            e.note.size = size;
            e.note.checked = now_ms();
            same
        })
    }

    pub fn have(&self) -> Ranges {
        self.with(|e| e.note.have.clone())
    }

    /// Too big a part of the whole to be worth throwing the rest out for.
    pub fn too_big(&self, size: u64) -> bool {
        size > lock(&self.kept.shelf).most / 2
    }

    pub fn write(&self, at: u64, bytes: &[u8]) -> io::Result<()> {
        self.file.write_all_at(bytes, at)?;
        let mut shelf = lock(&self.kept.shelf);
        let entry = shelf.all.entry(self.name.clone()).or_default();
        entry.note.have.add(at, at + bytes.len() as u64);
        entry.fresh += bytes.len() as u64;
        if entry.fresh >= NOTE {
            self.kept.write_note(&self.name, entry);
            self.kept.make_room(&mut shelf);
        }
        Ok(())
    }

    /// Up to `most` bytes from `at`, or None if they aren't here.
    pub fn read(&self, at: u64, most: usize) -> io::Result<Option<Vec<u8>>> {
        let end = self.with(|e| e.note.have.end(at)).min(at + most as u64);
        if end == at {
            return Ok(None);
        }
        let mut out = vec![0; (end - at) as usize];
        self.file.read_exact_at(&mut out, at)?;
        Ok(Some(out))
    }
}

impl Drop for Song {
    fn drop(&mut self) {
        let mut shelf = lock(&self.kept.shelf);
        let Some(entry) = shelf.all.get_mut(&self.name) else { return };
        entry.open -= 1;
        if entry.note.have.total() > 0 {
            self.kept.write_note(&self.name, entry);
        } else if entry.open == 0 {
            shelf.all.remove(&self.name);
            self.kept.delete(&self.name);
        }
        self.kept.make_room(&mut shelf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLENTY: u64 = 100 * 1024 * MB;

    #[test]
    fn ranges_join_up() {
        let mut r = Ranges::default();
        for (a, b) in [(10, 20), (30, 40), (50, 60), (5, 5)] {
            r.add(a, b);
        }
        assert_eq!((r.end(10), r.end(19), r.end(20), r.next(20), r.next(55)), (20, 20, 20, Some(30), None));
        r.add(20, 30);
        assert_eq!(r, Ranges(vec![(10, 40), (50, 60)]));
        r.add(0, 100);
        assert_eq!((r.clone(), r.total()), (Ranges(vec![(0, 100)]), 100));
        r.add(20, 30);
        assert_eq!(r, Ranges(vec![(0, 100)]));
    }

    #[test]
    fn a_partly_fetched_song_survives_a_restart() {
        let dir = tempfile::tempdir().expect("folder");
        let at = dir.path().join("streams");
        let kept = Kept::with(at.clone(), PLENTY).expect("room");
        let song = kept.song("http://a|1").expect("opens");
        assert_eq!((song.size(), song.is_due()), (None, false));
        assert!(song.is_size(1000));
        song.write(0, &[1; 100]).expect("writes");
        song.write(500, &[2; 100]).expect("writes");
        assert_eq!(song.read(50, 1000).expect("reads").expect("there").len(), 50);
        assert_eq!(song.read(100, 10).expect("reads"), None);
        drop((song, kept));
        fs::write(at.join("stray"), "x").expect("writes");
        let kept = Kept::with(at.clone(), PLENTY).expect("room");
        assert!(!at.join("stray").exists());
        let song = kept.song("http://a|1").expect("opens");
        assert_eq!((song.size(), song.is_due(), song.have().total()), (Some(1000), false, 200));
        assert_eq!(song.read(500, 10).expect("reads"), Some(vec![2; 10]));
        assert_eq!(kept.song("http://b|1").expect("opens").size(), None, "another server's song of the same id");
        // The file changed on the server.
        assert!(!song.is_size(999));
        assert_eq!((song.size(), song.read(0, 10).expect("reads")), (None, None));
    }

    #[test]
    fn the_longest_unused_goes_first_and_never_one_in_use() {
        let dir = tempfile::tempdir().expect("folder");
        let kept = Kept::with(dir.path().join("streams"), 1000 * MB).expect("room for 100 MB");
        let fill = |key: &str, used: i64| {
            let song = kept.song(key).expect("opens");
            song.is_size(40 * MB);
            song.write(0, &vec![0; 40 * MB as usize]).expect("writes");
            song.with(|e| e.note.used = used);
            song
        };
        let first = fill("a", 1);
        drop(fill("b", 2));
        drop(fill("c", 3));
        let has = |k: &str| kept.song(k).expect("opens").size().is_some();
        assert_eq!((has("a"), has("b"), has("c")), (true, false, true));
        drop(first);
        assert_eq!((first_too_big(&kept), has("a")), (true, true));
    }

    fn first_too_big(kept: &Arc<Kept>) -> bool {
        kept.song("d").expect("opens").too_big(51 * MB)
    }

    #[test]
    fn a_full_disk_keeps_none_and_lets_go_of_the_old() {
        let dir = tempfile::tempdir().expect("folder");
        let at = dir.path().join("streams");
        drop(Kept::with(at.clone(), PLENTY).expect("room"));
        assert!(at.exists());
        assert!(Kept::with(at.clone(), 999 * MB).is_none());
        assert!(!at.exists());
    }
}
