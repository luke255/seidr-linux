//! Pictures, kept on disk by server, id and size: never by address, which a new password or a move changes.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use seidr_core::server::{Error, hex, md5};
use sha1::{Digest, Sha1};
use tokio::sync::OnceCell;

use crate::server::{Client, private_dir};
use crate::{lock, random_hex};

const MOST: u64 = 512 * 1024 * 1024;

/// Covers saved beside downloads, which are used first: they're there with no server.
pub trait SavedCovers: Send + Sync {
    /// `pool`'s cover `id`, as a file.
    fn find(&self, pool: &str, id: &str) -> Option<PathBuf>;
}

type Flight = Arc<OnceCell<Result<Bytes, Error>>>;

pub struct Covers {
    shelf: Arc<Shelf>,
    /// Being fetched: a page showing one cover ten times asks once.
    flying: Mutex<HashMap<String, Flight>>,
    saved: Mutex<Option<Arc<dyn SavedCovers>>>,
}

impl Covers {
    pub(crate) fn new(dir: PathBuf) -> Covers {
        Covers::holding(dir, MOST)
    }

    fn holding(dir: PathBuf, most: u64) -> Covers {
        let shelf = Arc::new(Shelf { dir, most, size: Mutex::default() });
        Covers { shelf, flying: Mutex::default(), saved: Mutex::default() }
    }

    pub fn set_saved(&self, saved: Arc<dyn SavedCovers>) {
        *lock(&self.saved) = Some(saved);
    }

    /// The picture's file, still encoded. What fails is worth asking for again once `status.returns` moves.
    pub async fn get(&self, client: &Client, id: &str, size: u32) -> Result<Bytes, Error> {
        let who = client.who();
        // A visitor's server is known only by its address.
        let pool = who.id().map_or_else(|| format!("at {}", md5(&who.login.url)), |a| a.pool().to_owned());
        let key = format!("{pool} cover:{id}:{size}");
        let saved = lock(&self.saved).clone();
        let (shelf, name, id_) = (self.shelf.clone(), key.clone(), id.to_owned());
        let here = move || {
            let beside = saved.and_then(|s| s.find(&pool, &id_)).and_then(|f| fs::read(f).ok());
            beside.or_else(|| shelf.get(&name)).map(Bytes::from)
        };
        if let Ok(Some(found)) = tokio::task::spawn_blocking(here).await {
            return Ok(found);
        }
        let flight = lock(&self.flying).entry(key.clone()).or_default().clone();
        let got = flight.get_or_init(|| self.fetch(client, id, size, &key)).await.clone();
        // The next to ask starts afresh, or finds it on disk.
        lock(&self.flying).retain(|_, f| !Arc::ptr_eq(f, &flight));
        got
    }

    async fn fetch(&self, client: &Client, id: &str, size: u32, key: &str) -> Result<Bytes, Error> {
        let picture = Bytes::from(client.picture(id, size).await?);
        let (shelf, key, copy) = (self.shelf.clone(), key.to_owned(), picture.clone());
        let kept = tokio::task::spawn_blocking(move || shelf.put(&key, &copy)).await;
        if let Ok(Err(e)) = kept {
            log::warn!("a cover not kept: {e}");
        }
        Ok(picture)
    }
}

struct Shelf {
    dir: PathBuf,
    most: u64,
    /// All of it together, once somebody's added it up.
    size: Mutex<Option<u64>>,
}

impl Shelf {
    fn file(&self, key: &str) -> PathBuf {
        self.dir.join(hex(Sha1::digest(key.as_bytes())))
    }

    fn get(&self, key: &str) -> Option<Vec<u8>> {
        let file = self.file(key);
        let found = fs::read(&file).ok().filter(|b| !b.is_empty())?;
        // When it was last wanted, to the hour, so looking at a page doesn't write for each cover.
        let old = |f: &fs::File| f.metadata().ok()?.modified().ok()?.elapsed().ok();
        if let Ok(f) = fs::File::options().append(true).open(&file)
            && old(&f).is_some_and(|age| age > Duration::from_secs(3600))
        {
            let _ = f.set_modified(SystemTime::now());
        }
        Some(found)
    }

    fn put(&self, key: &str, picture: &[u8]) -> std::io::Result<()> {
        let mut size = lock(&self.size);
        private_dir(&self.dir)?;
        let before = size.unwrap_or_else(|| all(&self.dir).iter().map(|(_, _, n)| n).sum());
        // Whole or not there. It's only a cache, so it needn't reach the disk before the rename.
        let beside = self.dir.join(format!("{}.tmp", random_hex(8)));
        fs::write(&beside, picture)?;
        fs::rename(&beside, self.file(key))?;
        let mut now = before + picture.len() as u64;
        if now > self.most {
            now = self.tidy();
        }
        *size = Some(now);
        Ok(())
    }

    /// Takes out what's been wanted least lately, to a tenth under the limit so it isn't at it every time.
    fn tidy(&self) -> u64 {
        let mut files = all(&self.dir);
        files.sort();
        let mut size: u64 = files.iter().map(|(_, _, n)| n).sum();
        for (_, file, n) in files {
            if size <= self.most / 10 * 9 {
                break;
            }
            if fs::remove_file(file).is_ok() {
                size -= n;
            }
        }
        size
    }
}

fn all(dir: &Path) -> Vec<(SystemTime, PathBuf, u64)> {
    let files = fs::read_dir(dir).into_iter().flatten().flatten();
    files
        .filter_map(|f| {
            let m = f.metadata().ok().filter(fs::Metadata::is_file)?;
            Some((m.modified().ok()?, f.path(), m.len()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_least_wanted_go_first() {
        let dir = tempfile::tempdir().expect("folder");
        let shelf = |most| Shelf { dir: dir.path().join("covers"), most, size: Mutex::default() };
        let s = shelf(100);
        let hour = Duration::from_secs(3600);
        for (n, key) in ["a", "b", "c"].into_iter().enumerate() {
            s.put(key, &[1; 30]).expect("kept");
            let f = fs::File::options().append(true).open(s.file(key)).expect("there");
            f.set_modified(SystemTime::now() - hour * (10 - n as u32)).expect("dated");
        }
        // The oldest is wanted again.
        assert!(s.get("a").is_some());
        // Counted afresh, as after a restart: 120 is too much, so 90 stay.
        let s = shelf(100);
        s.put("d", &[1; 30]).expect("kept");
        assert_eq!(["a", "b", "c", "d"].map(|k| s.get(k).is_some()), [true, false, true, true]);
        assert_eq!(*lock(&s.size), Some(90));
    }
}
