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
        // On a line of its own: in the loop's, it'd stay locked till the last was written.
        let jobs = std::mem::take(&mut *lock(&self.waiting));
        for job in jobs {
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

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    use super::*;

    fn job() -> Job {
        Job { key: "a".to_owned(), queue: Some(Some(Saved::default())), place: None }
    }

    /// Whoever changes the queue is the window, as often as not.
    #[test]
    fn a_slow_disk_keeps_nobody_waiting() {
        let dir = tempfile::tempdir().expect("folder");
        let files = Arc::new(Files::new(dir.path().to_owned()));
        // Writing to it waits until somebody reads it.
        let pipe = dir.path().join("a.new");
        assert!(Command::new("mkfifo").arg(&pipe).status().expect("mkfifo").success());
        files.keep(job());
        let slow = std::thread::spawn({
            let files = files.clone();
            move || files.write()
        });
        while files.turn.try_lock().is_ok() || files.waiting.try_lock().is_ok_and(|w| !w.is_empty()) {
            std::thread::yield_now();
        }
        let (tell, told) = mpsc::channel();
        std::thread::spawn({
            let files = files.clone();
            move || {
                files.keep(job());
                _ = tell.send(());
            }
        });
        let kept = told.recv_timeout(Duration::from_secs(3));
        fs::read(&pipe).expect("read");
        slow.join().expect("written");
        assert!(kept.is_ok(), "it waited for the disk");
    }
}
