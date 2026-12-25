//! The few covers other programs are given: a file each, so no address with a login in it ever leaves Seiðr, and only
//! what whoever's in use may see.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{fs, io};

use seidr_core::cover_cache::{Entry, MOST_BYTES, MOST_FILES, evict};
use sha1::{Digest, Sha1};

use crate::library::Library;
use crate::random_hex;
use crate::server::private_dir;
use crate::session::Who;

const SIZE: u32 = 600;
/// Left by a process that was stopped part-way.
const STALE: Duration = Duration::from_secs(60 * 60);

pub struct CoverFiles {
    dir: PathBuf,
    library: Arc<Library>,
}

impl CoverFiles {
    pub(crate) fn new(dir: PathBuf, library: Arc<Library>) -> CoverFiles {
        CoverFiles { dir, library }
    }

    /// `cover`, for whoever's in use, once it's all there. None if it isn't for them, or can't be had. Several may ask
    /// for one at once.
    pub async fn get(&self, who: &Who, cover: &str) -> Option<PathBuf> {
        let name = format!("{} {} {cover}", who.login.url, who.id().map(|i| i.pool()).unwrap_or_default());
        let file = self.dir.join(format!("{}.jpg", seidr_core::server::hex(Sha1::digest(name.as_bytes()))));
        // Asked every time, as this is what knows the rules.
        let picture = match self.library.cover(cover, SIZE).await {
            Ok(p) => p,
            Err(e) if e.out_of_reach() && file.is_file() => return Some(file),
            Err(e) => {
                log::debug!("no cover for outside: {e}");
                return None;
            }
        };
        let (dir, to) = (self.dir.clone(), file.clone());
        let kept = tokio::task::spawn_blocking(move || keep(&dir, &to, &picture)).await;
        match kept {
            Ok(Ok(())) => Some(file),
            other => {
                log::warn!("a cover can't be kept for outside: {other:?}");
                None
            }
        }
    }
}

fn keep(dir: &Path, file: &Path, picture: &[u8]) -> io::Result<()> {
    if fs::read(file).is_ok_and(|b| b == picture) {
        return Ok(());
    }
    private_dir(dir)?;
    let beside = dir.join(format!("{}.tmp", random_hex(8)));
    let put = fs::write(&beside, picture).and_then(|()| fs::rename(&beside, file));
    if put.is_err() {
        let _ = fs::remove_file(&beside);
    }
    put?;
    trim(dir);
    Ok(())
}

fn trim(dir: &Path) {
    let mut covers = vec![];
    for f in fs::read_dir(dir).into_iter().flatten().flatten() {
        let Some(name) = f.file_name().to_str().map(str::to_owned) else { continue };
        let Ok(meta) = f.metadata() else { continue };
        let modified = meta.modified().unwrap_or(UNIX_EPOCH);
        if name.ends_with(".tmp") {
            if SystemTime::now().duration_since(modified).is_ok_and(|age| age > STALE) {
                let _ = fs::remove_file(f.path());
            }
        } else {
            let modified = modified.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
            covers.push(Entry { name, bytes: meta.len(), modified });
        }
    }
    for name in evict(covers, MOST_FILES, MOST_BYTES) {
        let _ = fs::remove_file(dir.join(name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_stays_small_and_clears_up_after_a_crash() {
        let dir = tempfile::tempdir().expect("folder");
        let d = dir.path().join("covers");
        let age = |name: &str, hours: u64| {
            let f = fs::File::options().append(true).open(d.join(name)).expect("there");
            f.set_modified(SystemTime::now() - Duration::from_secs(3600 * hours)).expect("dated");
        };
        for n in 0..MOST_FILES {
            keep(&d, &d.join(format!("{n}.jpg")), b"x").expect("kept");
            age(&format!("{n}.jpg"), 1 + (MOST_FILES - n) as u64);
        }
        for (name, hours) in [("old.tmp", 2), ("new.tmp", 0)] {
            fs::write(d.join(name), "half").expect("written");
            age(name, hours);
        }
        keep(&d, &d.join("last.jpg"), b"y").expect("kept");
        let there = |name: &str| d.join(name).exists();
        assert!(!there("0.jpg") && there("1.jpg") && there("last.jpg"));
        assert!(!there("old.tmp") && there("new.tmp"));
    }
}
