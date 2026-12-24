//! The queue's files: one an account, and a small one beside it for the place in its song.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::{fs, io};

use seidr_core::queue::{Place, Saved};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::lock;
use crate::server::private_dir;

pub struct Job {
    /// The account's, as a file name.
    pub key: String,
    /// None: it hasn't changed. Some(None): there's nothing in it.
    pub queue: Option<Option<Saved>>,
    pub place: Option<Place>,
}

pub struct Files {
    folder: PathBuf,
    /// The last of each account's that hasn't been written.
    waiting: Mutex<Vec<Job>>,
    /// One writes at a time, so an older queue never lands on a newer.
    turn: Mutex<()>,
}

fn read<T: DeserializeOwned>(file: &Path) -> Option<T> {
    let text = fs::read(file).ok()?;
    serde_json::from_slice(&text).inspect_err(|e| log::warn!("a kept queue can't be read: {e}")).ok()
}

/// Written beside, then put in its place, so there's always a whole one.
fn write(file: &Path, what: &impl Serialize) -> io::Result<()> {
    let beside = file.with_extension("new");
    fs::write(&beside, serde_json::to_vec(what)?)?;
    fs::rename(&beside, file)
}

fn remove(file: &Path) -> io::Result<()> {
    fs::remove_file(file).or_else(|e| if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
}

impl Files {
    pub fn new(folder: PathBuf) -> Files {
        Files { folder, waiting: Mutex::default(), turn: Mutex::default() }
    }

    fn files(&self, key: &str) -> (PathBuf, PathBuf) {
        (self.folder.join(format!("{key}.queue")), self.folder.join(format!("{key}.place")))
    }

    /// Takes the place of what's waiting for the same account.
    pub fn keep(&self, mut job: Job) {
        let mut waiting = lock(&self.waiting);
        if let Some(i) = waiting.iter().position(|w| w.key == job.key) {
            let old = waiting.remove(i);
            job.queue = job.queue.or(old.queue);
        }
        waiting.push(job);
    }

    /// Writes all that's waiting.
    pub fn write(&self) {
        let _turn = lock(&self.turn);
        for job in std::mem::take(&mut *lock(&self.waiting)) {
            if let Err(e) = self.write_one(&job) {
                log::warn!("the queue can't be kept: {e}");
            }
        }
    }

    fn write_one(&self, job: &Job) -> io::Result<()> {
        private_dir(&self.folder)?;
        let (queue, place) = self.files(&job.key);
        match &job.queue {
            Some(Some(q)) => write(&queue, q)?,
            Some(None) => remove(&queue)?,
            None => {}
        }
        match &job.place {
            Some(p) => write(&place, p),
            None => remove(&place),
        }
    }

    pub fn read(&self, key: &str) -> Option<(Saved, Option<Place>)> {
        self.write();
        let (queue, place) = self.files(key);
        Some((read(&queue)?, read(&place)))
    }

    pub fn forget(&self, key: &str) {
        let _turn = lock(&self.turn);
        lock(&self.waiting).retain(|w| w.key != key);
        let (queue, place) = self.files(key);
        if let Err(e) = remove(&queue).and(remove(&place)) {
            log::warn!("a queue can't be removed: {e}");
        }
    }
}
