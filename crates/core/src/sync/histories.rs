//! Made-up histories: a household's servers, accounts and computer, with things going wrong. After every step, what was
//! deleted and what's still claimed are held against what the servers really had, worked out here from scratch and never by
//! asking the engine or trusting the store's own idea of what's claimed.
//!
//! No two lies in a pass back each other up (hidden from the listing *and* "not found", say): two signals that agree are
//! what the rules believe.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use super::testing::*;
use super::*;

/// SplitMix64: the same seed is the same history.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    fn pick<'a, T>(&mut self, from: &'a [T]) -> &'a T {
        &from[self.below(from.len())]
    }
}

/// Who, on which server.
type Account = (&'static str, &'static str);

/// Two servers with songs of the same names. Mia's a kid.
const ACCOUNTS: [Account; 4] = [("luke", "main"), ("sam", "main"), ("mia", "main"), ("luke2", "second")];
const SONGS: [&str; 9] = ["a", "b", "c", "d", "e", "f", "g", "h", "i"];
const SOURCES: [&str; 6] = ["playlist:p", "playlist:q", "playlist:r", "album:x", "album:y", STARRED_ID];
const HOT: &str = "stock:hot";

fn source(id: &str) -> Source {
    let (kind, server_id) = id.split_once(':').expect("type:id");
    Source::new(SourceType::of(kind), server_id, server_id)
}

/// How often things happened, over many histories: a check on something that never happens proves nothing.
#[derive(Clone, Debug, Default)]
pub struct Tally {
    pub histories: usize,
    pub steps: usize,
    pub passes: usize,
    pub deleted: usize,
    pub deferred: usize,
    pub gone: usize,
    pub failed_sources: usize,
    pub claims_lost: usize,
    pub cut_short: usize,
    pub store_errors: usize,
    pub stuck: usize,
    pub changed_mid_pass: usize,
    pub settled: usize,
}

impl Tally {
    /// Everything that must have happened for a run to mean anything.
    pub fn is_varied(&self) -> bool {
        let t = self;
        let counts = [t.passes, t.deleted, t.deferred, t.gone, t.failed_sources, t.claims_lost, t.cut_short];
        counts.into_iter().chain([t.store_errors, t.stuck, t.changed_mid_pass, t.settled]).all(|n| n >= 20)
    }
}

/// A store that breaks after so many calls. Less than 0: it doesn't.
struct Shaky<S> {
    store: S,
    fuse: Arc<AtomicI64>,
}

impl<S> Shaky<S> {
    fn get(&self) -> Result<&S, StoreError> {
        match self.fuse.fetch_sub(1, Ordering::SeqCst) {
            0 => Err(StoreError("disk full".into())),
            _ => Ok(&self.store),
        }
    }
}

impl<S: PoolStore> PoolStore for Shaky<S> {
    fn pool(&self) -> &str {
        self.store.pool()
    }
    fn claimed(&self) -> Result<HashSet<String>, StoreError> {
        self.get()?.claimed()
    }
    fn downloads(&self) -> Result<Vec<Download>, StoreError> {
        self.get()?.downloads()
    }
    fn save_downloads(&self, rows: &[Download]) -> Result<(), StoreError> {
        self.get()?.save_downloads(rows)
    }
    fn letting_go(&self, files: &[Doomed]) -> Result<(), StoreError> {
        self.get()?.letting_go(files)
    }
    fn forget(&self, files: &[Doomed]) -> Result<(), StoreError> {
        self.get()?.forget(files)
    }
    fn retry_failed(&self) -> Result<(), StoreError> {
        self.get()?.retry_failed()
    }
}

impl<S: SyncStore> SyncStore for Shaky<S> {
    fn sources(&self) -> Result<Vec<Source>, StoreError> {
        self.get()?.sources()
    }
    fn claims(&self, source: &str) -> Result<HashSet<String>, StoreError> {
        self.get()?.claims(source)
    }
    fn set_cover(&self, source: &str, cover: &str) -> Result<(), StoreError> {
        self.get()?.set_cover(source, cover)
    }
    fn apply(&self, change: &ClaimChange) -> Result<(), StoreError> {
        self.get()?.apply(change)
    }
    fn fetched(&self, records: &[FetchRecord]) -> Result<(), StoreError> {
        self.get()?.fetched(records)
    }
    fn drop_gone(&self, gone: &Gone) -> Result<(), StoreError> {
        self.get()?.drop_gone(gone)
    }
    fn switch_on(&self, source: &Source) -> Result<(), StoreError> {
        self.get()?.switch_on(source)
    }
    fn remove_source(&self, source: &str) -> Result<(), StoreError> {
        self.get()?.remove_source(source)
    }
    fn held(&self) -> Result<Option<Held>, StoreError> {
        self.get()?.held()
    }
    fn set_held(&self, held: Option<&Held>) -> Result<(), StoreError> {
        self.get()?.set_held(held)
    }
    fn lost_since(&self, since: i64) -> Result<HashSet<String>, StoreError> {
        self.get()?.lost_since(since)
    }
    fn note_lost(&self, songs: &BTreeSet<String>, now: i64, since: i64) -> Result<(), StoreError> {
        self.get()?.note_lost(songs, now, since)
    }
    fn by_hand(&self, source: &str) -> Result<HashSet<String>, StoreError> {
        self.get()?.by_hand(source)
    }
    fn by_hand_done(&self, source: &str, songs: &BTreeSet<String>, before: i64) -> Result<(), StoreError> {
        self.get()?.by_hand_done(source, songs, before)
    }
}

/// By account and source: the songs claimed.
type Claims = BTreeMap<(Account, String), BTreeSet<String>>;

fn claims_of<H: Home>(home: &H) -> Claims {
    let mut all = Claims::new();
    for a in ACCOUNTS {
        let store = home.account(a.0, a.1);
        for s in store.sources().expect("reads") {
            all.insert((a, s.id.clone()), store.claims(&s.id).expect("reads").into_iter().collect());
        }
    }
    all
}

fn wanted(claims: &Claims, pool: &str, song: &str) -> bool {
    claims.iter().any(|(((_, p), _), songs)| *p == pool && songs.contains(song))
}

/// The files there are, and what was wrong with deleting any of them.
#[derive(Default)]
struct Drive {
    files: BTreeSet<(String, String)>,
    wrong: Vec<String>,
    stubborn: bool,
}

/// Checks each deletion as it happens.
struct Watched<H> {
    home: Arc<H>,
    around: FakeAround,
    drive: Arc<Mutex<Drive>>,
}

impl<H: Home> FileRemover for Watched<H> {
    fn remove(&mut self, file: &Doomed) -> Result<(), String> {
        let claims = claims_of(&*self.home);
        let mut d = self.drive.lock().unwrap_or_else(PoisonError::into_inner);
        if wanted(&claims, file.pool(), file.track()) {
            d.wrong.push(format!("deleted {}, which somebody claims", file.track()));
        }
        if self.around.playing().contains(file.track()) {
            d.wrong.push(format!("deleted {}, which is playing", file.track()));
        }
        if std::mem::take(&mut d.stubborn) {
            return Err("busy".into());
        }
        d.files.remove(&(file.pool().into(), file.track().into()));
        Ok(())
    }
}

/// What a source really held, and what the kid was really allowed, at one moment of a pass.
struct Moment {
    songs: HashMap<String, Option<Vec<String>>>,
    allowed: Option<HashSet<String>>,
}

type Pass<H> = SyncEngine<Login, Shaky<<H as Home>::Store>, FakeAround>;

struct World<H: Home> {
    dice: Dice,
    servers: BTreeMap<&'static str, FakeServer>,
    home: Arc<H>,
    around: FakeAround,
    fuse: Arc<AtomicI64>,
    drive: Arc<Mutex<Drive>>,
    files: Files<Watched<H>>,
    /// Gone when an account signs out or the app restarts.
    engines: HashMap<Account, Pass<H>>,
    /// Just switched on, so to be fetched whole next time.
    force: HashSet<(Account, String)>,
    /// The latest the clock has said.
    latest: i64,
    tally: Tally,
    log: Vec<String>,
}

/// One history of `steps` steps. An error is what went wrong, with everything that led up to it.
pub fn history<H: Home>(home: H, seed: u64, steps: usize) -> Result<Tally, String> {
    let (home, around, drive) = (Arc::new(home), FakeAround::default(), Arc::<Mutex<Drive>>::default());
    let files = Files::new(Watched { home: home.clone(), around: around.clone(), drive: drive.clone() });
    let mut w = World {
        latest: around.now(),
        dice: Dice(seed),
        servers: ["main", "second"].map(|p| (p, FakeServer::default())).into(),
        home,
        around,
        fuse: Arc::new(AtomicI64::new(-1)),
        drive,
        files,
        engines: HashMap::new(),
        force: HashSet::new(),
        tally: Tally { histories: 1, ..Tally::default() },
        log: vec![],
    };
    w.set_up();
    for n in 0..steps {
        w.tally.steps += 1;
        if let Err(why) = w.step() {
            return Err(format!("seed {seed}, step {n}: {why}\n  {}", w.log.join("\n  ")));
        }
    }
    Ok(w.tally)
}

/// Many of them, on a fresh home each. Panics at the first that goes wrong.
pub fn histories<H: Home>(seeds: std::ops::Range<u64>, steps: usize, home: impl Fn() -> H) -> Tally {
    let mut all = Tally::default();
    for seed in seeds {
        let t = history(home(), seed, steps).unwrap_or_else(|why| panic!("{why}"));
        all.histories += 1;
        all.steps += t.steps;
        all.passes += t.passes;
        all.deleted += t.deleted;
        all.deferred += t.deferred;
        all.gone += t.gone;
        all.failed_sources += t.failed_sources;
        all.claims_lost += t.claims_lost;
        all.cut_short += t.cut_short;
        all.store_errors += t.store_errors;
        all.stuck += t.stuck;
        all.changed_mid_pass += t.changed_mid_pass;
        all.settled += t.settled;
    }
    all
}

fn some_songs(dice: &mut Dice) -> String {
    let n = dice.below(5);
    (0..n).map(|_| *dice.pick(&SONGS)).collect::<Vec<_>>().join(" ")
}

/// Somebody changes something on a server.
fn change_server(dice: &mut Dice, s: &mut Shelf, pool: &str) -> String {
    let said = change(dice, s, pool);
    s.same_everywhere();
    said
}

fn change(dice: &mut Dice, s: &mut Shelf, pool: &str) -> String {
    let playlist = *dice.pick(&["p", "q", "r"]);
    let album = *dice.pick(&["x", "y"]);
    let song = *dice.pick(&SONGS);
    let who = dice.pick(&ACCOUNTS).0;
    let songs = some_songs(dice);
    match dice.below(19) {
        0..=2 => {
            let shelf_has = s.playlists.contains_key(playlist);
            if shelf_has {
                s.edit(playlist, |l| *l = tracks(&songs));
            } else {
                s.playlist(playlist, &songs);
                // Never the timestamp of the one before.
                s.playlists.get_mut(playlist).expect("made").changed = dice.next() as u32 | 1 << 31;
            }
            format!("{pool}: {playlist} = {songs}")
        }
        3 | 4 if s.playlists.contains_key(playlist) => {
            s.edit(playlist, |l| l.push(track(song)));
            format!("{pool}: {playlist} + {song}")
        }
        5 | 6 if s.playlists.contains_key(playlist) => {
            s.edit(playlist, |l| l.retain(|t| t.id != song));
            format!("{pool}: {playlist} - {song}")
        }
        7 => {
            s.playlists.remove(playlist);
            format!("{pool}: {playlist} deleted")
        }
        8 => {
            if let Some(p) = s.playlists.get_mut(playlist) {
                p.private_to = if p.private_to.is_some() { None } else { Some(who.into()) };
            }
            format!("{pool}: {playlist} shared, or only {who}'s")
        }
        9 => {
            s.albums.insert(album.into(), tracks(&songs));
            format!("{pool}: album {album} = {songs}")
        }
        10 => {
            s.albums.remove(album);
            format!("{pool}: album {album} deleted")
        }
        11 => {
            s.starred.insert(who.into(), tracks(&songs));
            format!("{pool}: {who} loves {songs}")
        }
        12 => {
            let key = (who.to_string(), "hot".to_string());
            if dice.one_in(4) {
                s.stock.remove(&key);
                return format!("{pool}: {who}'s Hot can't be worked out");
            }
            s.stock.insert(key, tracks(&songs));
            format!("{pool}: {who}'s Hot = {songs}")
        }
        13 | 16..=18 => {
            // Often back to what it was a moment ago.
            let mia = match dice.below(8) {
                0..=2 => set("a b c d e f"),
                3..=5 => set("a c e g"),
                6 => HashSet::new(),
                _ => SONGS.iter().filter(|_| dice.one_in(2)).map(|s| s.to_string()).collect(),
            };
            let said = format!("{pool}: mia may have {:?}", mia.iter().collect::<BTreeSet<_>>());
            s.approved.insert("mia".into(), mia);
            said
        }
        14 => {
            s.delete_song(song);
            format!("{pool}: {song} deleted from the library")
        }
        _ => {
            let (size, suffix) = (1000 + dice.below(3) as i64, *dice.pick(&["flac", "FLAC", "opus"]));
            let title = format!("Song {song}, take {}", dice.below(3));
            s.library.insert(song.into(), (size, suffix.into(), title));
            format!("{pool}: {song} is now {size} bytes of {suffix}")
        }
    }
}

fn moment(server: &FakeServer, who: &str) -> Moment {
    let shelf = server.now();
    let songs = SOURCES.iter().chain([&HOT]).map(|id| {
        let songs = shelf.truth(who, &source(id));
        (id.to_string(), songs.map(|l| l.into_iter().map(|t| t.id).collect()))
    });
    Moment { songs: songs.collect(), allowed: shelf.approved.get(who).cloned() }
}

impl Moment {
    fn allows(&self, song: &str) -> bool {
        self.allowed.as_ref().is_none_or(|a| a.contains(song))
    }

    /// Whether `id` could rightly lose `song` going by this moment.
    fn lacks(&self, id: &str, song: &str) -> bool {
        // Emptied is believed only of the two that people do empty.
        let may_empty = id.starts_with("playlist:") || id == STARRED_ID;
        match &self.songs[id] {
            None => id != HOT,
            Some(l) => !l.iter().any(|s| s == song) && (may_empty || !l.is_empty()),
        }
    }

    fn has(&self, id: &str, song: &str) -> bool {
        self.songs[id].as_ref().is_some_and(|l| l.iter().any(|s| s == song))
    }
}

impl<H: Home> World<H> {
    fn set_up(&mut self) {
        for (pool, server) in &self.servers {
            let mut s = server.now();
            for list in ["p", "q", "r"] {
                s.playlist(list, &some_songs(&mut self.dice));
            }
            for album in ["x", "y"] {
                s.albums.insert(album.into(), tracks(&format!("{} a", some_songs(&mut self.dice))));
            }
            if *pool == "main" {
                s.approved.insert("mia".into(), set("a b c d e f"));
            }
        }
        for a in ACCOUNTS {
            for id in SOURCES.iter().chain([&HOT]) {
                if self.dice.one_in(2) {
                    self.switch_on(a, id);
                }
            }
        }
    }

    fn switch_on(&mut self, a: Account, id: &str) {
        self.log.push(format!("{} switches {id} on", a.0));
        self.home.account(a.0, a.1).switch_on(&source(id)).expect("switched on");
        self.force.insert((a, id.into()));
    }

    fn step(&mut self) -> Result<(), String> {
        let a = *self.dice.pick(&ACCOUNTS);
        let before = claims_of(&*self.home);
        match self.dice.below(20) {
            0..=6 => {
                let pool = *self.dice.pick(&["main", "main", "second"]);
                let said = change_server(&mut self.dice, &mut self.servers[pool].now(), pool);
                self.log.push(said);
            }
            7..=12 => return self.pass(a, before),
            13 => {
                let songs = if self.dice.one_in(3) { String::new() } else { self.dice.pick(&SONGS).to_string() };
                self.log.push(format!("playing {songs:?}"));
                self.around.play(&songs);
                self.sweep(a)?;
            }
            14 | 15 => self.download(a.1),
            16 => {
                let id = *self.dice.pick(&[SOURCES[0], SOURCES[1], SOURCES[3], SOURCES[5], HOT]);
                if before.contains_key(&(a, id.into())) {
                    self.log.push(format!("{} switches {id} off", a.0));
                    let store = self.home.account(a.0, a.1);
                    switch_off(&mut self.files, &store, id, &self.around).map_err(|e| e.to_string())?;
                    return self.check(&before, |k| k.0 == a && k.1 == id);
                }
                self.switch_on(a, id);
            }
            17 if self.dice.one_in(3) => {
                self.log.push(format!("{} is taken off this computer", a.0));
                self.engines.remove(&a);
                self.home.forget_owner(a.0);
                self.sweep(a)?;
                return self.check(&before, |k| k.0 == a);
            }
            17 => {
                self.log.push("the app restarts".into());
                self.engines.clear();
            }
            18 => {
                let ms = *self.dice.pick(&[1000, FULL_RECHECK_MS / 3, FULL_RECHECK_MS * 2, -FULL_RECHECK_MS * 3]);
                self.log.push(format!("the clock moves {ms} ms"));
                self.around.wait(ms);
                self.latest = self.latest.max(self.around.now());
            }
            _ => return self.settle(),
        }
        self.check(&before, |_| false)
    }

    fn sweep(&mut self, a: Account) -> Result<(), String> {
        let store = self.home.account(a.0, a.1);
        sweep(&mut self.files, &store, &self.around).map(drop).map_err(|e| e.to_string())
    }

    /// The downloader finishes some, and fails at others. It checks the claims again first, as it must.
    fn download(&mut self, pool: &str) {
        let store = self.home.account("luke", pool);
        let claims = claims_of(&*self.home);
        let mut rows = store.downloads().expect("reads");
        rows.retain(|r| r.state == DownloadState::Queued && wanted(&claims, pool, &r.track.id));
        rows.retain(|_| self.dice.below(4) > 0);
        for r in &mut rows {
            if self.dice.one_in(6) {
                r.state = DownloadState::Failed;
                r.error = Some("cut off".into());
            } else {
                r.state = DownloadState::Done;
                r.path = Some(format!("/{pool}/{}.{}", r.track.id, r.track.suffix));
                self.disk().files.insert((pool.into(), r.track.id.clone()));
            }
        }
        self.log.push(format!("{pool}: {} downloads end", rows.len()));
        store.save_downloads(&rows).expect("saves");
    }

    fn disk(&self) -> std::sync::MutexGuard<'_, Drive> {
        self.drive.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One lie at most about each thing, told whenever it's asked, or only once where asking twice is the safeguard.
    fn lies(&mut self, pool: &str) {
        let mut s = self.servers[pool].now();
        s.lies.clear();
        s.calls.clear();
        for id in SOURCES.iter().chain([&HOT, &"listing", &"approved"]) {
            if self.dice.below(3) > 0 {
                continue;
            }
            let always = 0..usize::MAX;
            let once = |n: usize| n..n + 1;
            let cut = Lie::Cut(self.dice.below(3));
            let one = self.dice.below(2);
            let lie = match id.split(':').next().expect("a kind") {
                "playlist" => {
                    let lies = [
                        Lie::Error,
                        cut,
                        Lie::NoSongs,
                        Lie::Empty,
                        Lie::NotFound,
                        Lie::Unlisted,
                        Lie::UnlistedError,
                        Lie::ListedEmpty,
                    ];
                    (*self.dice.pick(&lies), always)
                }
                "album" => match self.dice.below(6) {
                    0 => (Lie::NotFound, once(one)),
                    1 => (Lie::Empty, always),
                    2 => (Lie::NoSongs, always),
                    3 => (cut, always),
                    4 => (Lie::NotFoundThenError, always),
                    _ => (Lie::Error, once(one)),
                },
                "starred" | "approved" if self.dice.one_in(2) => (Lie::Empty, once(one)),
                "stock" if self.dice.one_in(2) => (Lie::Empty, always),
                _ => (Lie::Error, always),
            };
            // Hidden from the listing, it's still asked for, and that answer's honest; the same with an empty listing.
            self.log.push(format!("  lying about {id}: {:?} in {:?}", lie.0, lie.1));
            s.lies.insert(id.to_string(), lie);
        }
        s.offline = self.dice.one_in(12);
        if s.offline {
            self.log.push("  offline".into());
        }
    }

    fn engine(&mut self, a: Account) -> Pass<H> {
        self.engines.remove(&a).unwrap_or_else(|| {
            let store = Shaky { store: self.home.account(a.0, a.1), fuse: self.fuse.clone() };
            SyncEngine::new(self.servers[a.1].login(a.0), store, self.around.clone())
        })
    }

    /// One account's pass, with lies, the world changing under it, and perhaps the app closing or the store failing.
    fn pass(&mut self, a: Account, before: Claims) -> Result<(), String> {
        self.log.push(format!("{} syncs", a.0));
        self.lies(a.1);
        let force: HashSet<String> = self.force.iter().filter(|(who, _)| *who == a).map(|(_, id)| id.clone()).collect();
        let mut engine = self.engine(a);
        let ends_at = if self.dice.one_in(6) { self.dice.below(8) } else { usize::MAX };
        self.fuse.store(if self.dice.one_in(8) { self.dice.below(40) as i64 } else { -1 }, Ordering::SeqCst);
        self.disk().stubborn = self.dice.one_in(8);

        let server = self.servers[a.1].clone();
        let mut moments = vec![moment(&server, a.0)];
        let (mut waits, mut changes) = (0, 0);
        let mut off = HashSet::new();
        let (dice, log, around, home) = (&mut self.dice, &mut self.log, &self.around, &self.home);
        let out = drive(engine.sync(&mut self.files, &force), || {
            waits += 1;
            if waits > ends_at {
                return false;
            }
            if dice.one_in(6) {
                changes += 1;
                let said = change_server(dice, &mut server.now(), a.1);
                log.push(format!("  meanwhile, {said}"));
                moments.push(moment(&server, a.0));
            }
            // Holding the files, [`switch_off`] can't come in the middle. The store has to cope all the same.
            if dice.one_in(25) {
                let id = *dice.pick(&SOURCES);
                log.push(format!("  meanwhile, {id} is switched off"));
                home.account(a.0, a.1).remove_source(id).expect("removed");
                off.insert(id.to_string());
            }
            if dice.one_in(12) {
                let song = *dice.pick(&SONGS);
                log.push(format!("  meanwhile, playing {song}"));
                around.play(song);
            }
            true
        });
        self.fuse.store(-1, Ordering::SeqCst);
        self.disk().stubborn = false;
        self.tally.passes += 1;
        self.tally.changed_mid_pass += changes;
        match out {
            Some(Ok(r)) => {
                self.log.push(format!("  {r:?}"));
                self.tally.deleted += r.deleted.len();
                self.tally.deferred += r.deferred.len();
                self.tally.gone += r.gone.len();
                self.tally.failed_sources += r.failed.len();
                self.tally.stuck += r.stuck.len();
                self.force.retain(|(who, id)| *who != a || r.failed.contains_key(id));
                self.engines.insert(a, engine);
            }
            Some(Err(e)) => {
                self.log.push(format!("  store: {e}"));
                self.tally.store_errors += 1;
                self.engines.insert(a, engine);
            }
            None => {
                self.log.push("  the app closes".into());
                self.tally.cut_short += 1;
                // The computer's asleep or the pass was cancelled, or the whole app went.
                if self.dice.one_in(2) {
                    self.engines.insert(a, engine);
                }
            }
        }

        // Every claim lost was rightly lost at some moment of the pass, and every one gained rightly gained.
        let after = claims_of(&*self.home);
        for ((who, id), had) in before.iter().filter(|(k, _)| k.0 == a && !off.contains(&k.1)) {
            let has = after.get(&(*who, id.clone())).cloned().unwrap_or_default();
            for song in had.difference(&has) {
                self.tally.claims_lost += 1;
                if !moments.iter().any(|m| m.lacks(id, song) || !m.allows(song)) {
                    return Err(format!("{}'s {id} let go of {song}, which the server still had", a.0));
                }
            }
            if !after.contains_key(&(*who, id.clone())) && !moments.iter().any(|m| m.songs[id].is_none()) {
                return Err(format!("{}'s {id} is off, though the server still had it", a.0));
            }
        }
        for ((_, id), has) in after.iter().filter(|(k, _)| k.0 == a) {
            for song in has.difference(before.get(&(a, id.clone())).unwrap_or(&BTreeSet::new())) {
                if !moments.iter().any(|m| m.has(id, song)) || !moments.iter().any(|m| m.allows(song)) {
                    return Err(format!("{}'s {id} claims {song}, which it shouldn't", a.0));
                }
            }
        }
        self.check(&before, |k| k.0 == a)
    }

    /// What must hold after any step. Only the claims `may_lose` names can have gone.
    fn check(&mut self, before: &Claims, may_lose: impl Fn(&(Account, String)) -> bool) -> Result<(), String> {
        let claims = claims_of(&*self.home);
        for (key, had) in before.iter().filter(|(k, _)| !may_lose(k)) {
            let kept = claims.get(key).is_some_and(|has| had.is_subset(has));
            if !kept {
                return Err(format!("{}'s {} lost claims it had no reason to", key.0.0, key.1));
            }
        }
        let wrong = std::mem::take(&mut self.disk().wrong);
        if !wrong.is_empty() {
            return Err(wrong.join("; "));
        }
        for pool in ["main", "second"] {
            for r in self.home.account("luke", pool).downloads().expect("reads") {
                let there = self.disk().files.contains(&(pool.to_string(), r.track.id.clone()));
                if r.state == DownloadState::Done && !there {
                    return Err(format!("{pool}: {} looks downloaded, and there's no file", r.track.id));
                }
            }
        }
        // Whatever happened, a wanted song's file is never missing its row, or it'd never be found again.
        for (pool, song) in &self.disk().files {
            let rows = self.home.account("luke", pool).downloads().expect("reads");
            if !rows.iter().any(|r| r.track.id == *song) {
                return Err(format!("{pool}: {song}'s file is left with no row"));
            }
        }
        Ok(())
    }

    /// Whether a list that claims `song` really has it.
    fn is_served(&self, claims: &Claims, pool: &str, song: &str) -> bool {
        let claimed = claims.iter().filter(|((a, _), songs)| a.1 == pool && songs.contains(song));
        claimed.map(|(k, _)| k).any(|(a, id)| moment(&self.servers[a.1], a.0).has(id, song))
    }

    /// Everybody syncs with nothing going wrong, and downloads finish: everything is then exactly as the servers have it.
    fn settle(&mut self) -> Result<(), String> {
        self.log.push("all goes well for a while".into());
        self.tally.settled += 1;
        let day = self.dice.one_in(2);
        if day {
            // A day after any fetch, wherever the clock has been.
            self.around.wait(self.latest - self.around.now() + FULL_RECHECK_MS + 1);
            self.latest = self.around.now();
        }
        for a in ACCOUNTS {
            {
                let mut s = self.servers[a.1].now();
                s.lies.clear();
                s.offline = false;
            }
            let held = claims_of(&*self.home);
            let force = self.force.iter().filter(|(who, _)| *who == a).map(|(_, id)| id.clone()).collect();
            let mut engine = self.engine(a);
            let r = run(engine.sync(&mut self.files, &force)).map_err(|e| e.to_string())?;
            self.engines.insert(a, engine);
            self.force.retain(|(who, _)| *who != a);
            self.log.push(format!("  {}: {r:?}", a.0));
            self.check(&held, |k| k.0 == a)?;

            let truth = moment(&self.servers[a.1], a.0);
            let now = claims_of(&*self.home);
            for ((_, id), had) in held.iter().filter(|(k, _)| k.0 == a) {
                let has = now.get(&(a, id.clone()));
                let real = truth.songs[id].as_ref();
                let kept = |l: &BTreeSet<String>| l.iter().filter(|s| truth.allows(s)).cloned().collect();
                let want: Option<BTreeSet<String>> = match real {
                    None if id == HOT => Some(kept(had)),
                    None => None,
                    Some(l) if l.is_empty() && (id == HOT || id.starts_with("album:")) => Some(kept(had)),
                    // A list with nothing in it a kid may have counts as empty too.
                    Some(l) if id == HOT && !l.iter().any(|s| truth.allows(s)) => Some(kept(had)),
                    Some(l) => Some(kept(&l.iter().cloned().collect())),
                };
                if has != want.as_ref() {
                    return Err(format!("{}'s {id} settled at {has:?}, not {want:?}", a.0));
                }
            }
        }
        let claims = claims_of(&*self.home);
        for (pool, server) in &self.servers {
            let store = self.home.account("luke", pool);
            sweep(&mut self.files, &store, &self.around).map_err(|e| e.to_string())?;
            let rows = store.downloads().expect("reads");
            for song in SONGS {
                let row = rows.iter().find(|r| r.track.id == song);
                match (wanted(&claims, pool, song), row) {
                    // One kept only because its album looks empty can't be fetched.
                    (true, None) if self.is_served(&claims, pool, song) => {
                        return Err(format!("{pool}: {song} is wanted and never downloads"));
                    }
                    (false, Some(_)) if !self.around.playing().contains(song) => {
                        return Err(format!("{pool}: nobody wants {song}, and it's still here"));
                    }
                    _ => {}
                }
                // Everything was just fetched whole, so a file that isn't the server's is on its way out.
                let shelf = server.now();
                let real = shelf.playlists.iter().filter(|(_, p)| p.private_to.is_none());
                let real = real.filter(|(id, _)| {
                    ACCOUNTS.iter().any(|a| {
                        let kid = shelf.approved.get(a.0);
                        a.1 == *pool
                            && kid.is_none_or(|k| k.contains(song))
                            && claims.contains_key(&(*a, format!("playlist:{id}")))
                    })
                });
                if let Some(t) = real.flat_map(|(_, p)| &p.tracks).find(|t| t.id == song).filter(|_| day) {
                    let row = &row.ok_or(format!("{pool}: {song} has no row"))?.track;
                    if row.size != t.size || !row.suffix.eq_ignore_ascii_case(&t.suffix) {
                        return Err(format!("{pool}: {song} is {} bytes, not {}", row.size, t.size));
                    }
                }
            }
        }
        self.check(&claims, |_| false)
    }
}
