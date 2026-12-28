//! The last reply to each kind of browsing request, so pages can show something with the server out of reach. For
//! showing only: nothing here ever reaches sync or an edit.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use seidr_core::server::hex;
use sha1::{Digest, Sha1};

use crate::lock;

pub(crate) struct Store {
    dir: PathBuf,
    /// Goes when the store does.
    temporary: bool,
    /// Held while writing, so a reply that lands as its account signs out can't bring the folder back.
    closed: Mutex<bool>,
    asks: AtomicU64,
    /// Which ask each key's reply was to.
    kept: Mutex<HashMap<String, u64>>,
}

impl Store {
    pub fn new(dir: PathBuf, temporary: bool) -> Store {
        Store { dir, temporary, closed: Mutex::new(false), asks: AtomicU64::new(0), kept: Mutex::default() }
    }

    fn file(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{}.json", hex(Sha1::digest(key.as_bytes()))))
    }

    /// For [`Self::put`], taken before the server's asked: an older reply can arrive after a newer one.
    pub fn ask(&self) -> u64 {
        self.asks.fetch_add(1, Ordering::SeqCst)
    }

    pub fn put(&self, key: &str, body: &[u8], ask: u64) -> io::Result<()> {
        let closed = lock(&self.closed);
        if *closed || lock(&self.kept).get(key).is_some_and(|newest| *newest > ask) {
            return Ok(());
        }
        private_dir(&self.dir)?;
        let file = self.file(key);
        let beside = file.with_extension("tmp");
        let mut f = File::create(&beside)?;
        f.write_all(body)?;
        // Before the rename, or a power cut can leave an empty file in the old one's place.
        f.sync_all()?;
        fs::rename(&beside, &file)?;
        lock(&self.kept).insert(key.to_owned(), ask);
        Ok(())
    }

    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        fs::read(self.file(key)).ok().filter(|b| !b.is_empty())
    }

    /// Whether there's one, without reading it.
    pub fn has(&self, key: &str) -> bool {
        fs::metadata(self.file(key)).is_ok_and(|m| m.is_file() && m.len() > 0)
    }

    /// Deletes everything, for good: nothing's kept here again.
    pub fn close(&self) {
        let mut closed = lock(&self.closed);
        *closed = true;
        if let Err(e) = fs::remove_dir_all(&self.dir)
            && e.kind() != io::ErrorKind::NotFound
        {
            log::warn!("last-seen replies not deleted: {e}");
        }
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        if self.temporary {
            self.close();
        }
    }
}

/// A folder nobody else on this computer can look in.
pub(crate) fn private_dir(dir: &std::path::Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_whole_files_only() {
        let dir = tempfile::tempdir().expect("folder");
        let s = Store::new(dir.path().join("a"), false);
        assert!(s.get("k").is_none() && !s.has("k"));
        let (first, second) = (s.ask(), s.ask());
        s.put("k", b"two", second).expect("kept");
        s.put("k", b"one", first).expect("late");
        assert_eq!(s.get("k").as_deref(), Some(b"two".as_slice()));
        assert!(s.has("k"));
        // As a crash before the rename would leave it: never read.
        fs::write(s.file("j").with_extension("tmp"), b"half").expect("written");
        assert!(s.get("j").is_none());
        // As a power cut once did.
        fs::write(s.file("k"), b"").expect("written");
        assert!(s.get("k").is_none() && !s.has("k"));
        // sha1("k"), as Android names it.
        assert!(s.file("k").ends_with("13fbd79c3d390e5d6585a21e11ff5ec1970cff0c.json"));
    }

    #[test]
    fn a_late_reply_cant_bring_a_closed_one_back() {
        let dir = tempfile::tempdir().expect("folder");
        let s = Store::new(dir.path().join("a"), false);
        s.put("k", b"x", 0).expect("kept");
        s.close();
        s.put("k", b"y", 1).expect("ignored");
        assert!(!dir.path().join("a").exists());
    }

    #[test]
    fn a_visitors_goes_with_them() {
        let dir = tempfile::tempdir().expect("folder");
        let s = Store::new(dir.path().join("v"), true);
        s.put("k", b"x", 0).expect("kept");
        drop(s);
        assert!(!dir.path().join("v").exists());
    }
}
