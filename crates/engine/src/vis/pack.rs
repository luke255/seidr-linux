//! The visualiser's presets and textures, fetched once from projectM's own repositories: hardly any preset has a licence, so
//! none is ever shipped with the app, in the Flatpak or beside it.
//!
//! `data/milkdrop/manifest.txt` (made by `scripts/milkdrop-manifest.py`, the same as Android's) says all of what's in it: a
//! commit of each repository, and each file's git blob hash and path. A download counts only when every listed file is there
//! and matches; GitHub's archives aren't the same byte for byte each time, but what's in them is. One that isn't listed is
//! never used, which is how a preset is left out.
//!
//! The presets stay in their zip (120 MB otherwise); the textures come out of theirs, as projectM wants files.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use seidr_core::server::hex;
use sha1::{Digest, Sha1};
use tokio::sync::{Mutex, watch};
use url::Url;
use zip::ZipArchive;

use crate::Pace;
use crate::db::{Prefs, Store};
use crate::http::Http;
use crate::status::ServerStatus;
use crate::task::Worker;

/// Where it comes from, and the list of all that's in it.
pub struct Source {
    pub site: Url,
    pub manifest: Cow<'static, str>,
}

impl Default for Source {
    fn default() -> Source {
        Source { site: Url::parse(SITE).expect("an address"), manifest: MANIFEST.into() }
    }
}

const MANIFEST: &str = include_str!("../../../../data/milkdrop/manifest.txt");
const SITE: &str = "https://codeload.github.com";
/// What it's said to take, in MB.
pub const SIZE_MB: u32 = 36;
const PRESETS: &str = "presets/";
const TEXTURES: &str = "textures/";
const PRESETS_ZIP: &str = "presets.zip";
/// Written last: without it, it isn't all there.
const DONE: &str = ".complete";
/// Somebody deleted it, so it isn't fetched again by itself.
const DELETED: &str = "presets_deleted";
/// After Seiðr's opened, before it's fetched by itself: the system takes a moment to say what the network's like.
const SOON: Duration = Duration::from_secs(5);
const SAID_EVERY: u64 = 256 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Missing,
    /// How far, from 0 to 1: roughly, as GitHub doesn't say how much there is.
    Downloading(f32),
    Ready,
    Failed,
}

struct Repo {
    name: String,
    commit: String,
}

impl Repo {
    /// Everything in its archive is under this.
    fn folder(&self) -> String {
        format!("{}-{}/", self.name.rsplit('/').next().unwrap_or_default(), self.commit)
    }
}

struct Manifest {
    presets: Repo,
    textures: Repo,
    /// Hashes by path.
    files: BTreeMap<String, String>,
    /// Another for any other set of files, which is then fetched anew.
    id: String,
    /// In the order they're listed.
    list: Vec<String>,
}

impl Manifest {
    fn parse(text: &str) -> Manifest {
        let (heads, lines): (Vec<_>, Vec<_>) =
            text.lines().filter(|l| !l.is_empty()).partition(|line| line.starts_with('#'));
        let mut repos = heads.iter().filter_map(|head| {
            let (name, commit) = head.trim_start_matches('#').trim().split_once(' ')?;
            Some(Repo { name: name.to_owned(), commit: commit.to_owned() })
        });
        let mut repo = || repos.next().expect("the manifest names two repositories");
        let (presets, textures) = (repo(), repo());
        let id = hex(Sha1::digest(lines.join("\n")))[..12].to_owned();
        let files: Vec<(&str, &str)> = lines.iter().filter_map(|line| line.split_once(' ')).collect();
        let list = files.iter().filter_map(|(_, path)| path.strip_prefix(PRESETS)).map(str::to_owned).collect();
        let files = files.into_iter().map(|(hash, path)| (path.to_owned(), hash.to_owned())).collect();
        Manifest { presets, textures, files, id, list }
    }

    fn check(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
        if self.files.get(path).is_some_and(|hash| *hash == blob_hash(bytes)) {
            Ok(())
        } else {
            Err(io::Error::other(format!("{path} isn't what it should be")))
        }
    }
}

/// Git's hash of a file's contents.
fn blob_hash(bytes: &[u8]) -> String {
    let mut sha = Sha1::new();
    sha.update(format!("blob {}\0", bytes.len()));
    sha.update(bytes);
    hex(sha.finalize())
}

pub(super) struct Parts {
    pub root: PathBuf,
    pub http: Arc<Http>,
    pub prefs: Prefs,
    pub status: Arc<ServerStatus>,
    pub work: Worker,
    pub pace: Pace,
}

pub struct Pack {
    p: Parts,
    manifest: LazyLock<Manifest, Box<dyn FnOnce() -> Manifest + Send>>,
    site: Url,
    state: watch::Sender<State>,
    /// One download or deletion at a time.
    turn: Mutex<()>,
}

impl Pack {
    pub(super) fn new(p: Parts, Source { site, manifest }: Source) -> Arc<Pack> {
        let parse: Box<dyn FnOnce() -> Manifest + Send> = Box::new(move || Manifest::parse(&manifest));
        let pack = Arc::new(Pack {
            p,
            manifest: LazyLock::new(parse),
            site,
            state: watch::Sender::default(),
            turn: Mutex::default(),
        });
        // Reading the list takes a moment, which nobody should wait for as Seiðr opens.
        let look = pack.clone();
        pack.p
            .work
            .blocking(move || {
                if look.dir().join(DONE).is_file() {
                    look.state.send_if_modified(|s| std::mem::replace(s, State::Ready) != State::Ready);
                }
            })
            .detach();
        pack
    }

    fn dir(&self) -> PathBuf {
        self.p.root.join(&self.manifest.id)
    }

    pub fn state(&self) -> watch::Receiver<State> {
        self.state.subscribe()
    }

    pub fn is_ready(&self) -> bool {
        *self.state.borrow() == State::Ready
    }

    /// Every preset's path, as listed.
    pub fn presets(&self) -> &[String] {
        &self.manifest.list
    }

    /// To read presets from, for as long as it's kept, even if it's deleted meanwhile.
    pub fn open(&self) -> io::Result<Reader> {
        let dir = self.dir();
        let zip = ZipArchive::new(File::open(dir.join(PRESETS_ZIP))?)?;
        Ok(Reader { zip, folder: self.manifest.presets.folder(), textures: dir.join("textures") })
    }

    /// Fetches it now, whatever the network, unless it's here or on its way.
    pub fn download(self: &Arc<Self>) {
        let begun = self.state.send_if_modified(|state| {
            let wanted = matches!(state, State::Missing | State::Failed);
            if wanted {
                *state = State::Downloading(0.0);
            }
            wanted
        });
        if begun {
            self.p.prefs.set(Store::Device, DELETED, None);
            let pack = self.clone();
            self.p.work.spawn(async move { pack.fetch().await }).detach();
        }
    }

    /// Seiðr's window has come into sight. It's fetched quietly, unless somebody deleted it or the network's metered.
    pub fn came(self: &Arc<Self>) {
        let pack = Arc::downgrade(self);
        let wait = self.p.pace.of(SOON);
        self.p
            .work
            .spawn(async move {
                tokio::time::sleep(wait).await;
                let Some(pack) = pack.upgrade() else { return };
                let now = pack.p.status.now();
                let deleted = pack.p.prefs.get(Store::Device, DELETED).is_some();
                if now.network && !now.metered && !deleted {
                    pack.download();
                }
            })
            .detach();
    }

    /// Frees its space, until somebody asks for it again.
    pub fn delete(self: &Arc<Self>) {
        self.p.prefs.set(Store::Device, DELETED, Some("true"));
        let pack = self.clone();
        let gone = async move {
            let _turn = pack.turn.lock().await;
            pack.state.send_replace(State::Missing);
            let root = pack.p.root.clone();
            if let Err(e) = pack.p.work.blocking(move || std::fs::remove_dir_all(root)).await {
                log::warn!("the presets can't be deleted: {e}");
            }
        };
        self.p.work.spawn(gone).detach();
    }

    async fn fetch(self: Arc<Self>) {
        let _turn = self.turn.lock().await;
        let part = self.p.root.join(format!("{}.part", self.manifest.id));
        let state = match self.fetch_into(&part).await {
            Ok(()) => {
                log::info!("the visualiser's {} presets are here", self.manifest.list.len());
                State::Ready
            }
            Err(e) => {
                log::warn!("the visualiser's presets didn't download: {e}");
                let _ = std::fs::remove_dir_all(&part);
                State::Failed
            }
        };
        self.state.send_replace(state);
    }

    async fn fetch_into(self: &Arc<Self>, part: &Path) -> Result<(), String> {
        let said = |e: io::Error| e.to_string();
        let _ = std::fs::remove_dir_all(part);
        std::fs::create_dir_all(part).map_err(said)?;
        let m = &self.manifest;
        self.get(&m.presets, &part.join(PRESETS_ZIP), (0.0, 0.85), 33_000_000).await?;
        self.get(&m.textures, &part.join("textures.zip"), (0.85, 0.95), 3_500_000).await?;
        let (pack, part) = (self.clone(), part.to_owned());
        self.p.work.blocking(move || pack.finish(&part)).await.map_err(said)
    }

    /// Checks every listed file, and puts it all in its place.
    fn finish(&self, part: &Path) -> io::Result<()> {
        let m = &self.manifest;
        let mut bytes = vec![];
        let mut read = |zip: &mut ZipArchive<File>, name: &str| -> io::Result<Vec<u8>> {
            bytes.clear();
            zip.by_name(name).map_err(|e| io::Error::other(format!("{name}: {e}")))?.read_to_end(&mut bytes)?;
            Ok(std::mem::take(&mut bytes))
        };
        let mut presets = ZipArchive::new(File::open(part.join(PRESETS_ZIP))?)?;
        for path in &m.list {
            let file = read(&mut presets, &format!("{}{path}", m.presets.folder()))?;
            m.check(&format!("{PRESETS}{path}"), &file)?;
        }
        let zipped = part.join("textures.zip");
        let mut textures = ZipArchive::new(File::open(&zipped)?)?;
        for path in m.files.keys().filter(|path| path.starts_with(TEXTURES)) {
            let file = read(&mut textures, &format!("{}{path}", m.textures.folder()))?;
            m.check(path, &file)?;
            let to = part.join(path);
            std::fs::create_dir_all(to.parent().unwrap_or(part))?;
            std::fs::write(to, file)?;
        }
        std::fs::remove_file(zipped)?;
        std::fs::write(part.join(DONE), &m.id)?;
        let dir = self.dir();
        if dir.exists() {
            std::fs::remove_dir_all(&dir)?;
        }
        std::fs::rename(part, &dir)?;
        // An older one's.
        for old in std::fs::read_dir(&self.p.root)?.flatten().filter(|old| old.path() != dir) {
            std::fs::remove_dir_all(old.path()).unwrap_or_else(|e| log::info!("an old pack stays: {e}"));
        }
        Ok(())
    }

    async fn get(&self, repo: &Repo, to: &Path, (from, upto): (f32, f32), usual: u64) -> Result<(), String> {
        let mut url = self.site.clone();
        url.set_path(&format!("{}/zip/{}", repo.name, repo.commit));
        // Not the server's own: this goes to somebody else.
        let mut reply = self.p.http.public(&url).await.map_err(|e| format!("{e:?}"))?;
        if !reply.is_ok() {
            return Err(format!("{} said {}", repo.name, reply.status()));
        }
        let whole = reply.length().filter(|n| *n > 0).unwrap_or(usual);
        let mut file = File::create(to).map_err(|e| e.to_string())?;
        let (mut got, mut said) = (0u64, 0u64);
        while let Some(piece) = reply.chunk().await.map_err(|e| format!("{e:?}"))? {
            file.write_all(&piece).map_err(|e| e.to_string())?;
            got += piece.len() as u64;
            if got - said > SAID_EVERY {
                said = got;
                let share = (got as f32 / whole as f32).min(0.99);
                self.state.send_replace(State::Downloading(from + (upto - from) * share));
            }
        }
        Ok(())
    }
}

/// The pack, open.
pub struct Reader {
    zip: ZipArchive<File>,
    folder: String,
    pub textures: PathBuf,
}

impl Reader {
    /// A preset, by its path. Not always UTF-8.
    pub fn read(&mut self, path: &str) -> io::Result<Vec<u8>> {
        let mut bytes = vec![];
        self.zip.by_name(&format!("{}{path}", self.folder)).map_err(io::Error::other)?.read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}

/// A pack that's there already, in an app's data folder, for tests of what draws.
#[cfg(any(test, feature = "testing"))]
pub fn made_up(data: &Path, presets: &[(&str, &[u8])]) -> Source {
    use zip::write::{SimpleFileOptions, ZipWriter};
    let lines: Vec<_> = presets.iter().map(|(name, bytes)| format!("{} {PRESETS}{name}", blob_hash(bytes))).collect();
    let manifest = format!("# o/p aa\n# o/t bb\n{}\n", lines.join("\n"));
    let m = Manifest::parse(&manifest);
    let dir = data.join("milkdrop").join(&m.id);
    std::fs::create_dir_all(dir.join("textures")).expect("a folder");
    let mut zip = ZipWriter::new(File::create(dir.join(PRESETS_ZIP)).expect("a file"));
    for (name, bytes) in presets {
        zip.start_file(format!("{}{name}", m.presets.folder()), SimpleFileOptions::default()).expect("room");
        zip.write_all(bytes).expect("written");
    }
    zip.finish().expect("a zip");
    std::fs::write(dir.join(DONE), &m.id).expect("written");
    Source { manifest: manifest.into(), ..Source::default() }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::io::Cursor;

    use zip::write::{SimpleFileOptions, ZipWriter};

    use super::*;
    use crate::testing::{Answer, Server};

    // MilkdropAssetsTest
    #[test]
    fn the_manifest_pins_two_repositories_and_every_file() {
        let heads: Vec<_> = MANIFEST.lines().take_while(|l| l.starts_with('#')).collect();
        assert_eq!(heads.len(), 2);
        let m = Manifest::parse(MANIFEST);
        let is_hash = |h: &str| h.len() == 40 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        assert!(m.presets.name.ends_with("/presets-cream-of-the-crop") && is_hash(&m.presets.commit));
        assert!(m.textures.name.ends_with("/presets-milkdrop-texture-pack") && is_hash(&m.textures.commit));
        assert_eq!(m.files.len(), MANIFEST.lines().filter(|l| !l.is_empty()).count() - 2, "nothing twice");
        for (path, hash) in &m.files {
            assert!(
                is_hash(hash) && (path.ends_with(".milk") && path.starts_with(PRESETS) || path.starts_with(TEXTURES))
            );
        }
        assert!(m.list.len() > 9000 && m.files.len() - m.list.len() > 50);
        assert!(!m.list.iter().any(|p| p.starts_with("! Transition/")));
        assert_eq!(m.list.iter().collect::<BTreeSet<_>>().len(), m.list.len());
        // The folder it's kept in on Android too.
        assert_eq!(m.id.len(), 12);
    }

    #[test]
    fn hashes_are_gits() {
        assert_eq!(blob_hash(b"hello\n"), "ce013625030ba8dba906f756967f9e9ca394464a");
    }

    fn zipped(folder: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = ZipWriter::new(Cursor::new(vec![]));
        for (name, bytes) in files {
            zip.start_file(format!("{folder}/{name}"), SimpleFileOptions::default()).expect("a file");
            zip.write_all(bytes).expect("written");
        }
        zip.finish().expect("a zip").into_inner()
    }

    struct Desk {
        dir: tempfile::TempDir,
        prefs: Prefs,
        status: Arc<ServerStatus>,
        manifest: String,
        server: Server,
    }

    const ONE: (&str, &[u8]) = ("Dancer/A b.milk", b"[preset00]\n\xff");
    const TWO: (&str, &[u8]) = ("c.milk", b"two");
    const TEXTURE: (&str, &[u8]) = ("textures/deep/t.jpg", b"picture");

    impl Desk {
        async fn new() -> Desk {
            let line = |under: &str, (path, bytes): (&str, &[u8])| format!("{} {under}{path}\n", blob_hash(bytes));
            let manifest =
                ["# o/p aa\n# o/t bb\n".to_owned(), line(PRESETS, ONE), line(PRESETS, TWO), line("", TEXTURE)];
            let server = Server::start(|a| match a.path.as_str() {
                "/o/p/zip/aa" => Answer::new(200, "application/zip", zipped("p-aa", &[ONE, TWO, ("no.milk", b"no")])),
                "/o/t/zip/bb" => Answer::new(200, "application/zip", zipped("t-bb", &[TEXTURE])),
                _ => Answer::status(404),
            })
            .await;
            let prefs = Prefs::new(crate::db::Db::in_memory().expect("a database"));
            let dir = tempfile::tempdir().expect("a folder");
            Desk { dir, prefs, status: Arc::default(), manifest: manifest.concat(), server }
        }

        fn pack(&self) -> Arc<Pack> {
            let http = Http::new("Seidr/1".into(), crate::http::Limits::default(), crate::http::system_tls());
            let parts = Parts {
                root: self.dir.path().join("milkdrop"),
                http: Arc::new(http),
                prefs: self.prefs.clone(),
                status: self.status.clone(),
                work: Worker::new(tokio::runtime::Handle::current()),
                pace: Pace(1000),
            };
            let site = Url::parse(&self.server.url()).expect("an address");
            Pack::new(parts, Source { site, manifest: self.manifest.clone().into() })
        }

        fn kept(&self) -> Vec<String> {
            let all = std::fs::read_dir(self.dir.path().join("milkdrop"));
            all.map(|d| d.flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default()
        }
    }

    async fn until(pack: &Pack, state: State) {
        let mut now = pack.state();
        let got = tokio::time::timeout(Duration::from_secs(10), now.wait_for(|s| *s == state)).await;
        assert!(got.is_ok(), "{state:?}");
    }

    // VIS-023 to VIS-029
    #[tokio::test]
    async fn it_downloads_once_and_survives_a_restart() {
        let desk = Desk::new().await;
        std::fs::create_dir_all(desk.dir.path().join("milkdrop/older/textures")).expect("an older pack");
        let pack = desk.pack();
        assert!(pack.open().is_err() && !pack.is_ready());
        pack.download();
        pack.download();
        until(&pack, State::Ready).await;
        assert_eq!(pack.presets(), [ONE.0, TWO.0]);
        let mut open = pack.open().expect("opens");
        assert_eq!(open.read(ONE.0).expect("there"), ONE.1);
        assert!(open.read("no.milk").is_ok() && !pack.presets().contains(&"no.milk".into()));
        assert_eq!(std::fs::read(open.textures.join("deep/t.jpg")).expect("a texture"), TEXTURE.1);
        assert_eq!(desk.kept(), [pack.manifest.id.as_str()]);
        assert_eq!(desk.server.asked().len(), 2);
        let again = desk.pack();
        until(&again, State::Ready).await;
        again.came();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(desk.server.asked().len(), 2);
        // Another list is another pack.
        let other = Desk { manifest: desk.manifest.replace("c.milk", "d.milk"), ..desk };
        let pack = other.pack();
        pack.download();
        until(&pack, State::Failed).await;
    }

    #[tokio::test]
    async fn one_wrong_file_spoils_it_and_nothing_stays() {
        let desk = Desk::new().await;
        desk.server.answer(|a| match a.path.as_str() {
            "/o/p/zip/aa" => Answer::new(200, "application/zip", zipped("p-aa", &[ONE, (TWO.0, b"tow")])),
            _ => Answer::new(200, "application/zip", zipped("t-bb", &[TEXTURE])),
        });
        let pack = desk.pack();
        pack.download();
        until(&pack, State::Failed).await;
        assert_eq!(desk.kept(), Vec::<String>::new());
        desk.server.answer(|_| Answer::status(503));
        pack.download();
        assert_ne!(*pack.state().borrow(), State::Failed);
        until(&pack, State::Failed).await;
    }

    // VIS-020 to VIS-022
    #[tokio::test]
    async fn by_itself_only_where_it_costs_nothing_and_nobody_deleted_it() {
        let desk = Desk::new().await;
        let pack = desk.pack();
        let quiet = async |why: &str| {
            pack.came();
            tokio::time::sleep(Duration::from_millis(80)).await;
            assert!(desk.server.asked().is_empty() && !pack.is_ready(), "{why}");
        };
        desk.status.set_network(true, true);
        quiet("metered").await;
        desk.status.set_network(false, false);
        quiet("no network").await;
        desk.status.set_network(true, false);
        pack.came();
        until(&pack, State::Ready).await;
        let open = pack.open().expect("opens");
        pack.delete();
        until(&pack, State::Missing).await;
        pack.came();
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!((desk.server.asked().len(), desk.kept().len()), (2, 0));
        drop(open);
        pack.download();
        until(&pack, State::Ready).await;
        assert_eq!(desk.prefs.get(Store::Device, DELETED), None);
    }
}
