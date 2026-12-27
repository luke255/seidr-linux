//! Passwords and keys, by name. They're in one file of our own, encrypted with a key the desktop's keyring gives this
//! app and no other (the Secret portal).
//!
//! What can go wrong with that is told apart, because it means different things (docs/prototypes/sandbox.md):
//!
//! - **Locked, or its password box put away** ([`Keyring::Shut`]). Everything's still there. Nobody has signed out, and
//!   nothing of theirs may go. The same answer comes when there's no keyring at all: then what's saved goes in a plain
//!   file only this user can read, and [`Secrets::unprotected`] says so until a keyring turns up.
//! - **Reset or replaced** ([`Keyring::Lost`]): the key came but opens nothing. Only then are passwords asked for again.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use oo7::file::UnlockedKeyring;
use seidr_core::server::Secret;
use tokio::sync::watch;

use crate::engine::Pace;
use crate::task::Worker;
use crate::{Boxed, lock};

/// The portal may still be starting, above all when Seiðr's opened at login.
const TRIES: u32 = 12;
const BETWEEN: Duration = Duration::from_millis(500);

/// How long quitting waits for the key.
const QUIT: Duration = Duration::from_secs(2);

const NAME: &str = "name";

/// Whether a name's still somebody's.
pub(crate) type Wanted = Box<dyn Fn(&str) -> bool + Send + Sync>;

/// Where the file's key comes from.
pub trait Keys: Send + Sync {
    /// Takes as long as somebody takes to answer the password box.
    fn key(&self) -> Boxed<'_, Result<Vec<u8>, NoKey>>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoKey {
    /// The box was put away, or there's no keyring.
    Refused,
    /// Nothing there to ask, yet.
    NotThere,
}

/// The desktop's.
pub struct Portal;

impl Keys for Portal {
    fn key(&self) -> Boxed<'_, Result<Vec<u8>, NoKey>> {
        Box::pin(async {
            ashpd::desktop::secret::retrieve().await.map(|key| key.to_vec()).map_err(|e| {
                log::warn!("no key from the keyring: {e}");
                if matches!(e, ashpd::Error::Response(_)) { NoKey::Refused } else { NoKey::NotThere }
            })
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keyring {
    /// Asked for its key: it may be showing its password box.
    Asking,
    Open,
    /// Locked, or there isn't one.
    Shut,
    /// It opens nothing we have.
    Lost,
}

/// What's kept is there, but can't be read for now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unread;

pub struct Secrets {
    dir: PathBuf,
    keys: Arc<dyn Keys>,
    pace: Pace,
    state: watch::Sender<Keyring>,
    unprotected: watch::Sender<bool>,
    /// Waiting to be written, or taken away, once the keyring has answered.
    waiting: Mutex<BTreeMap<String, Option<Secret>>>,
    file: tokio::sync::Mutex<Files>,
}

#[derive(Default)]
struct Files {
    open: Option<UnlockedKeyring>,
    key: Option<oo7::Secret>,
}

impl Secrets {
    /// Asks for the key at once. `wanted` says whether a name's still somebody's: the rest go when it opens.
    pub(crate) fn new(dir: &Path, keys: Arc<dyn Keys>, pace: Pace, work: &Worker, wanted: Wanted) -> Arc<Secrets> {
        let secrets = Arc::new(Secrets {
            dir: dir.to_owned(),
            keys,
            pace,
            state: watch::Sender::new(Keyring::Asking),
            unprotected: watch::Sender::default(),
            waiting: Mutex::default(),
            file: tokio::sync::Mutex::default(),
        });
        let plain = secrets.plain();
        let kept: BTreeMap<_, _> = plain.clone().into_iter().filter(|(name, _)| wanted(name)).collect();
        if kept != plain {
            secrets.write_plain(&kept);
        }
        secrets.unprotected.send_replace(!kept.is_empty());
        work.spawn(secrets.clone().open(Some(wanted))).detach();
        secrets
    }

    pub fn keyring(&self) -> watch::Receiver<Keyring> {
        self.state.subscribe()
    }

    /// Something had to be kept without encryption.
    pub fn unprotected(&self) -> watch::Receiver<bool> {
        self.unprotected.subscribe()
    }

    /// Asks the keyring again, once it has answered. A keyring that's just been told no may say it again at once.
    pub(crate) async fn try_again(self: Arc<Self>) {
        let shut = |s: &mut Keyring| {
            *s == Keyring::Shut && {
                *s = Keyring::Asking;
                true
            }
        };
        if self.state.send_if_modified(shut) {
            self.open(None).await;
        } else {
            self.answered().await;
        }
    }

    async fn answered(&self) -> Keyring {
        let mut state = self.state.subscribe();
        state.wait_for(|s| *s != Keyring::Asking).await.map_or(Keyring::Shut, |s| *s)
    }

    /// The keyring has answered, and everything that waited for it is on disk.
    pub(crate) async fn settled(&self) -> Keyring {
        let state = self.answered().await;
        drop(self.file.lock().await);
        state
    }

    /// Seiðr's going. A password that's still to be written would be asked for again, so the keyring has a moment to open.
    pub(crate) fn finish(&self, runtime: &tokio::runtime::Runtime) {
        if lock(&self.waiting).is_empty() {
            return;
        }
        let written = async {
            // Only its password box may never be answered. With the key here (`open` has the file), the rest is our own work.
            let answered = tokio::time::timeout(QUIT, self.answered()).await.is_ok();
            let is_near = answered || self.file.try_lock().is_err();
            if is_near {
                self.settled().await;
            }
            is_near
        };
        // On a thread of its own, as whoever's quitting may be on a runtime's, which can't wait.
        if !std::thread::scope(|s| s.spawn(|| runtime.block_on(written)).join()).unwrap_or_default() {
            log::warn!("quit before the keyring opened: a login isn't saved");
        }
    }

    /// None: it was never saved, or it's gone for good.
    pub async fn get(&self, name: &str) -> Result<Option<Secret>, Unread> {
        if let Some(waiting) = lock(&self.waiting).get(name) {
            return Ok(waiting.clone());
        }
        // The newer of the two, if it's in both.
        if let Some(secret) = self.plain().remove(name) {
            return Ok(Some(secret));
        }
        if self.answered().await == Keyring::Shut {
            return Err(Unread);
        }
        let files = self.file.lock().await;
        let Some(open) = &files.open else { return Ok(None) };
        let found = open.lookup_item(&[(NAME, name)]).await.map_err(|e| {
            log::warn!("can't read from the keyring file: {e}");
            Unread
        })?;
        Ok(found.and_then(|item| item.secret().as_str().map(Secret::new)))
    }

    /// Whether something may be in the keyring's file, readable or not. If not, [`Unread`] hides nothing that would be lost.
    pub(crate) fn may_hold(&self) -> bool {
        self.path().try_exists().unwrap_or(true)
    }

    /// The same, if it's to be had without waiting for the keyring. None says nothing about whether it was saved.
    pub(crate) async fn at_hand(&self, name: &str) -> Option<Secret> {
        let here = lock(&self.waiting).contains_key(name) || self.plain().contains_key(name);
        if !here && *self.state.borrow() == Keyring::Asking {
            return None;
        }
        self.get(name).await.ok().flatten()
    }

    /// Kept from now on, though it's only written once the keyring has answered.
    pub async fn put(&self, name: &str, secret: &Secret) {
        self.change(name, Some(secret.clone())).await;
    }

    pub async fn remove(&self, name: &str) {
        self.change(name, None).await;
    }

    async fn change(&self, name: &str, to: Option<Secret>) {
        lock(&self.waiting).insert(name.to_owned(), to);
        if *self.state.borrow() != Keyring::Asking {
            self.write_waiting(&mut *self.file.lock().await).await;
        }
    }

    async fn open(self: Arc<Self>, wanted: Option<Wanted>) {
        let mut tried = 1;
        let key = loop {
            match self.keys.key().await {
                Err(NoKey::NotThere) if tried < TRIES => {
                    tried += 1;
                    tokio::time::sleep(self.pace.of(BETWEEN)).await;
                }
                answer => break answer,
            }
        };
        let mut files = self.file.lock().await;
        let state = match key {
            Err(_) => Keyring::Shut,
            Ok(key) => {
                let key = oo7::Secret::blob(key);
                files.key = Some(key.clone());
                match UnlockedKeyring::load(self.path(), Some(key)).await {
                    Ok(open) => {
                        files.open = Some(open);
                        Keyring::Open
                    }
                    // The disk's trouble, not the key's: what's there may be fine.
                    Err(oo7::file::Error::Io(e)) => {
                        log::warn!("can't read the keyring file: {e}");
                        Keyring::Shut
                    }
                    Err(e) => {
                        log::warn!("the keyring file can't be opened with this key: {e}");
                        Keyring::Lost
                    }
                }
            }
        };
        if let (Some(open), Some(wanted)) = (&files.open, wanted) {
            sweep(open, &wanted).await;
        }
        // Said first: anything saved from here on writes itself, once this has.
        self.state.send_replace(state);
        self.write_waiting(&mut files).await;
    }

    /// Writes what's waiting, and moves what's plain in with it.
    async fn write_waiting(&self, files: &mut Files) {
        let changes = lock(&self.waiting).clone();
        let mut plain = self.plain();
        let was = plain.clone();
        let mut due: BTreeMap<_, _> = plain.iter().map(|(name, s)| (name.clone(), Some(s.clone()))).collect();
        due.extend(changes.clone());
        if files.open.is_none() && *self.state.borrow() == Keyring::Lost && due.values().any(Option::is_some) {
            files.open = self.start_again(files.key.clone()).await;
        }
        for (name, to) in due {
            let kept = match &files.open {
                Some(open) => write(open, &name, to.as_ref()).await,
                None => false,
            };
            match to {
                Some(secret) if !kept => plain.insert(name, secret),
                _ => plain.remove(&name),
            };
        }
        if plain != was {
            self.write_plain(&plain);
        }
        self.unprotected.send_replace(!plain.is_empty());
        // Unless it has changed again since.
        lock(&self.waiting).retain(|name, to| changes.get(name) != Some(to));
    }

    /// Nothing can read the old file any more.
    async fn start_again(&self, key: Option<oo7::Secret>) -> Option<UnlockedKeyring> {
        std::fs::remove_file(self.path()).map_err(|e| log::warn!("the old keyring file stays: {e}")).ok()?;
        let open = UnlockedKeyring::load(self.path(), Some(key?)).await;
        let open = open.map_err(|e| log::warn!("no new keyring file: {e}")).ok()?;
        self.state.send_replace(Keyring::Open);
        Some(open)
    }

    fn path(&self) -> PathBuf {
        self.dir.join("secrets.keyring")
    }

    fn plain_path(&self) -> PathBuf {
        self.dir.join("secrets.json")
    }

    fn plain(&self) -> BTreeMap<String, Secret> {
        let Ok(bytes) = std::fs::read(self.plain_path()) else { return BTreeMap::new() };
        let read: BTreeMap<String, String> = serde_json::from_slice(&bytes).unwrap_or_default();
        read.into_iter().map(|(name, s)| (name, Secret::new(s))).collect()
    }

    fn write_plain(&self, all: &BTreeMap<String, Secret>) {
        let path = self.plain_path();
        let done = if all.is_empty() {
            std::fs::remove_file(&path)
        } else {
            let all: BTreeMap<_, _> = all.iter().map(|(name, s)| (name, s.expose())).collect();
            serde_json::to_vec(&all).map_err(io::Error::from).and_then(|bytes| write_private(&path, &bytes))
        };
        if let Err(e) = done
            && e.kind() != io::ErrorKind::NotFound
        {
            log::error!("a login can't be saved: {e}");
        }
    }
}

async fn write(open: &UnlockedKeyring, name: &str, to: Option<&Secret>) -> bool {
    let done = match to {
        Some(s) => open.create_item("Seiðr", &[(NAME, name)], s.expose(), true).await.map(|_| ()),
        None => open.delete(&[(NAME, name)]).await,
    };
    done.map_err(|e| log::warn!("can't write to the keyring file: {e}")).is_ok()
}

/// Left by somebody who signed out while it was locked.
async fn sweep(open: &UnlockedKeyring, wanted: &Wanted) {
    for item in open.items().await.unwrap_or_default() {
        let name = item.attributes().get(NAME).map(ToString::to_string);
        if let Some(name) = name.filter(|n| !wanted(n)) {
            write(open, &name, None).await;
        }
    }
}

/// Whole or not at all, and only this user's to read from the start.
fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let beside = path.with_extension("tmp");
    match std::fs::remove_file(&beside) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&beside)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    std::fs::rename(&beside, path)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use tokio::runtime::Handle;

    use super::*;
    use crate::testing::FakeKeys;

    struct Rig {
        dir: tempfile::TempDir,
        keys: Arc<FakeKeys>,
    }

    impl Rig {
        fn new() -> Rig {
            Rig { dir: tempfile::tempdir().expect("folder"), keys: FakeKeys::open() }
        }

        fn start(&self) -> Arc<Secrets> {
            self.start_with(|_| true)
        }

        fn start_with(&self, wanted: impl Fn(&str) -> bool + Send + Sync + 'static) -> Arc<Secrets> {
            Secrets::new(
                self.dir.path(),
                self.keys.clone(),
                Pace(50),
                &Worker::new(Handle::current()),
                Box::new(wanted),
            )
        }

        /// Kept, and on disk.
        async fn save(&self, name: &str, secret: &str) {
            let s = self.start();
            s.settled().await;
            s.put(name, &Secret::new(secret)).await;
        }

        /// Nothing in the folder has `secret` in it.
        fn hides(&self, secret: &str) -> bool {
            let files = std::fs::read_dir(self.dir.path()).expect("read");
            files.flatten().all(|f| {
                let bytes = std::fs::read(f.path()).unwrap_or_default();
                !bytes.windows(secret.len()).any(|w| w == secret.as_bytes())
            })
        }
    }

    fn some(s: &str) -> Result<Option<Secret>, Unread> {
        Ok(Some(Secret::new(s)))
    }

    #[tokio::test]
    async fn kept_encrypted_and_there_after_a_restart() {
        let rig = Rig::new();
        let s = rig.start();
        s.put("login:a", &Secret::new("hunter2")).await;
        assert_eq!(s.get("login:a").await, some("hunter2"));
        s.settled().await;
        s.put("login:b", &Secret::new("correct horse")).await;
        s.remove("login:a").await;
        let s = rig.start();
        assert_eq!((s.get("login:a").await, s.get("login:b").await), (Ok(None), some("correct horse")));
        assert!(rig.hides("hunter2") && rig.hides("correct horse") && rig.hides("login:b"));
        assert!(!*s.unprotected().borrow());
    }

    #[tokio::test]
    async fn a_locked_keyring_isnt_an_empty_one() {
        let rig = Rig::new();
        rig.save("login:a", "hunter2").await;
        let s = rig.start();
        assert_eq!(s.get("login:a").await, some("hunter2"));

        // The box is up: no answer, for as long as it takes.
        rig.keys.wait();
        let s = rig.start();
        assert!(tokio::time::timeout(Duration::from_millis(100), s.get("login:a")).await.is_err());
        rig.keys.refuse();
        assert_eq!(s.get("login:a").await, Err(Unread));
        // Told no again at once, then unlocked.
        s.clone().try_again().await;
        assert_eq!(s.get("login:a").await, Err(Unread));
        rig.keys.give(1);
        s.clone().try_again().await;
        assert_eq!(s.get("login:a").await, some("hunter2"));
    }

    #[tokio::test]
    async fn with_no_keyring_its_plain_and_private_until_theres_one() {
        let rig = Rig::new();
        rig.keys.missing();
        let s = rig.start();
        s.put("login:a", &Secret::new("hunter2")).await;
        // Usable at once, whatever becomes of it.
        assert_eq!(s.get("login:a").await, some("hunter2"));
        s.unprotected().wait_for(|u| *u).await.expect("said");
        let mode = std::fs::metadata(s.plain_path()).expect("there").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        let s = rig.start();
        assert!(*s.unprotected().borrow());
        assert_eq!(s.get("login:a").await, some("hunter2"));

        // It's done with the file: two at once would get in each other's way, and the app only ever has one.
        s.settled().await;
        rig.keys.give(1);
        let s = rig.start();
        s.unprotected().wait_for(|u| !*u).await.expect("said");
        assert!(rig.hides("hunter2") && !s.plain_path().exists());
        assert_eq!(s.get("login:a").await, some("hunter2"));
    }

    #[tokio::test]
    async fn a_portal_thats_slow_to_start_is_asked_again() {
        let rig = Rig::new();
        rig.save("login:a", "hunter2").await;
        rig.keys.missing_at_first(3);
        let s = rig.start();
        assert_eq!(s.get("login:a").await, some("hunter2"));
        assert_eq!(s.settled().await, Keyring::Open);
    }

    #[tokio::test]
    async fn a_new_keyring_loses_whats_saved_and_starts_again() {
        let rig = Rig::new();
        rig.save("login:a", "hunter2").await;
        rig.keys.give(2);
        let s = rig.start();
        assert_eq!(s.settled().await, Keyring::Lost);
        assert_eq!(s.get("login:a").await, Ok(None));
        s.put("login:a", &Secret::new("again")).await;
        assert!(!*s.unprotected().borrow() && rig.hides("again"));
        assert_eq!(rig.start().get("login:a").await, some("again"));
    }

    #[tokio::test]
    async fn whats_nobodys_goes_when_it_opens() {
        let rig = Rig::new();
        let s = rig.start();
        s.put("login:a", &Secret::new("hunter2")).await;
        s.put("login:b", &Secret::new("other")).await;
        s.settled().await;
        // `a` signs out while it's locked.
        rig.keys.refuse();
        let s = rig.start();
        s.settled().await;
        s.remove("login:a").await;
        rig.keys.give(1);
        let s = rig.start_with(|name| name != "login:a");
        s.settled().await;
        let s = rig.start();
        assert_eq!((s.get("login:a").await, s.get("login:b").await), (Ok(None), some("other")));
    }

    #[tokio::test]
    async fn a_password_typed_while_its_locked_replaces_the_old_one() {
        let rig = Rig::new();
        rig.save("login:a", "old").await;
        rig.keys.refuse();
        let s = rig.start();
        s.settled().await;
        s.put("login:a", &Secret::new("new")).await;
        rig.keys.give(1);
        s.clone().try_again().await;
        assert_eq!(s.get("login:a").await, some("new"));
        assert_eq!(rig.start().get("login:a").await, some("new"));
    }
}
