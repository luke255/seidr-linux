//! The app's database: one file, one connection, numbered migrations.

use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use tokio::sync::watch;

use seidr_core::server::AccountId;

use crate::session::Who;
use crate::{lock, random_hex};

/// Each takes the database from one version to the next. **Only ever add to the end**: people have the ones before.
const MIGRATIONS: &[&str] = &[
    // 1: small settings (`Prefs`).
    "CREATE TABLE pref (store TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY (store, key)) WITHOUT ROWID;",
    // 2: when each playlist was last played (`library::Plays`).
    "CREATE TABLE playlist_play (user TEXT NOT NULL, playlist TEXT NOT NULL, at INTEGER NOT NULL, PRIMARY KEY (user, playlist)) WITHOUT ROWID;",
    // 3: offline sync.
    crate::sync_store::SCHEMA_1,
    // 4: who's signed in, in the order they were added, without their passwords; and which server each address is.
    "CREATE TABLE account (place INTEGER PRIMARY KEY, id TEXT NOT NULL UNIQUE, pool TEXT NOT NULL, url TEXT NOT NULL,
        username TEXT NOT NULL, kid_of TEXT, guest INTEGER NOT NULL, locked INTEGER NOT NULL,
        last_used INTEGER NOT NULL, spelling TEXT);
     CREATE TABLE server_address (url TEXT PRIMARY KEY, pool TEXT NOT NULL) WITHOUT ROWID;",
    // 5: plays the server hasn't had yet (`scrobbles`): whose, and when it was, in ms.
    "CREATE TABLE pending_scrobble (id INTEGER PRIMARY KEY, owner TEXT NOT NULL, song_id TEXT NOT NULL, time INTEGER NOT NULL);
     CREATE INDEX pending_scrobble_owner ON pending_scrobble (owner, time);",
    // 6: asking before a sync deletes most of what somebody has, and who has signed out.
    crate::sync_store::SCHEMA_2,
    // 7: how a playlist was just before an edit was sent to it, until it's known whether it arrived.
    crate::sync_store::SCHEMA_3,
];

/// The versions that changed sync's tables: its tests open a full database of each.
#[cfg(test)]
pub(crate) const SYNC_VERSIONS: [usize; 3] = [3, 6, 7];

#[derive(Debug)]
pub enum DbError {
    Sql(rusqlite::Error),
    /// Written by a newer Seiðr. It's left as it is: opening it could lose what that one keeps.
    Newer(i64),
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DbError::Sql(e) => write!(f, "database: {e}"),
            DbError::Newer(v) => write!(f, "the database is from a newer Seiðr (version {v})"),
        }
    }
}

impl std::error::Error for DbError {}

impl From<rusqlite::Error> for DbError {
    fn from(e: rusqlite::Error) -> DbError {
        DbError::Sql(e)
    }
}

#[derive(Clone)]
pub struct Db(Arc<Mutex<Connection>>);

impl Db {
    pub fn open(file: &Path) -> Result<Db, DbError> {
        Db::ready(Connection::open(file)?, MIGRATIONS)
    }

    /// Nothing on disk, for tests.
    pub fn in_memory() -> Result<Db, DbError> {
        Db::ready(Connection::open_in_memory()?, MIGRATIONS)
    }

    fn ready(mut c: Connection, migrations: &[&str]) -> Result<Db, DbError> {
        c.busy_timeout(Duration::from_secs(5))?;
        c.pragma_update(None, "journal_mode", "WAL")?;
        c.pragma_update(None, "synchronous", "NORMAL")?;
        c.pragma_update(None, "foreign_keys", true)?;
        let version: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let done = usize::try_from(version).ok().filter(|v| *v <= migrations.len()).ok_or(DbError::Newer(version))?;
        for (n, sql) in migrations.iter().enumerate().skip(done) {
            // Whole or not at all: a crash half-way starts that one again.
            let tx = c.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", n as i64 + 1)?;
            tx.commit()?;
        }
        Ok(Db(Arc::new(Mutex::new(c))))
    }

    /// Uses the database here and now. For a line or two; anything longer goes through [`crate::Worker::blocking`], and
    /// never from GTK's thread.
    pub fn with<T>(&self, f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>) -> rusqlite::Result<T> {
        f(&mut lock(&self.0))
    }
}

/// Where a setting belongs. Secrets belong in neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Store {
    /// Would suit another computer just as well.
    Portable,
    /// About this one.
    Device,
}

impl Store {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Store::Portable => "settings",
            Store::Device => "device",
        }
    }
}

/// Small settings, by name. A person's own end in `:<their AccountId>` ([`own`]): the same name on two servers is two people.
#[derive(Clone)]
pub struct Prefs {
    pub(crate) db: Db,
    /// Moves when one that would suit another computer is set.
    touched: watch::Sender<u32>,
}

const FIRST: &str = "first_version";

/// The name of a setting that's `who`'s own. A visitor's and a login being tried are never anybody's here.
pub fn own(name: &str, who: &Who) -> String {
    match who.id() {
        Some(id) => own_by_id(name, id),
        None => format!("{name}:"),
    }
}

pub fn own_by_id(name: &str, id: &AccountId) -> String {
    format!("{name}:{}", id.id())
}

impl Prefs {
    pub fn new(db: Db) -> Prefs {
        Prefs { db, touched: watch::Sender::default() }
    }

    /// Counts up each time anything here changes, whoever changes it.
    pub fn touched(&self) -> watch::Receiver<u32> {
        self.touched.subscribe()
    }

    pub fn get(&self, store: Store, key: &str) -> Option<String> {
        let sql = "SELECT value FROM pref WHERE store = ? AND key = ?";
        let got = self.db.with(|c| c.query_row(sql, params![store.name(), key], |r| r.get(0)).optional());
        got.unwrap_or_else(|e| {
            log::warn!("can't read {key}: {e}");
            None
        })
    }

    /// All whose names start with this.
    pub(crate) fn starting(&self, store: Store, start: &str) -> Vec<(String, String)> {
        let sql = "SELECT key, value FROM pref WHERE store = ? AND substr(key, 1, ?) = ?";
        let got = self.db.with(|c| {
            let rows = params![store.name(), start.chars().count() as i64, start];
            c.prepare(sql)?.query_map(rows, |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()
        });
        got.unwrap_or_else(|e| {
            log::warn!("can't read {start}…: {e}");
            vec![]
        })
    }

    /// Takes all of those away.
    pub(crate) fn clear(&self, store: Store, start: &str) {
        let sql = "DELETE FROM pref WHERE store = ? AND substr(key, 1, ?) = ?";
        if let Err(e) = self.db.with(|c| c.execute(sql, params![store.name(), start.chars().count() as i64, start])) {
            log::warn!("can't clear {start}…: {e}");
        }
    }

    /// None takes it away, back to its default.
    pub fn set(&self, store: Store, key: &str, value: Option<&str>) {
        self.set_quietly(store, key, value);
        if store == Store::Portable {
            self.touched.send_modify(|n| *n = n.wrapping_add(1));
        }
    }

    /// Something of this device's about `id`, by [`own_by_id`]. Not once they've signed out: work of theirs that ends after
    /// that leaves nothing behind.
    pub fn set_theirs(&self, name: &str, id: &AccountId, value: &str) {
        let sql = "INSERT OR REPLACE INTO pref SELECT ?, ?, ? WHERE EXISTS (SELECT 1 FROM account WHERE id = ?)";
        let row = params![Store::Device.name(), own_by_id(name, id), value, id.id()];
        if let Err(e) = self.db.with(|c| c.execute(sql, row)) {
            log::warn!("can't save {name}: {e}");
        }
    }

    /// Makes it something else by what it is, with nothing able to change it in between.
    pub fn edit(&self, store: Store, key: &str, f: impl FnOnce(Option<&str>) -> Option<String>) {
        let done = self.db.with(|c| {
            let tx = c.transaction()?;
            let sql = "SELECT value FROM pref WHERE store = ? AND key = ?";
            let now: Option<String> = tx.query_row(sql, params![store.name(), key], |r| r.get(0)).optional()?;
            match f(now.as_deref()) {
                Some(v) => tx.execute("INSERT OR REPLACE INTO pref VALUES (?, ?, ?)", params![store.name(), key, v])?,
                None => tx.execute("DELETE FROM pref WHERE store = ? AND key = ?", params![store.name(), key])?,
            };
            tx.commit()
        });
        if let Err(e) = done {
            log::warn!("can't save {key}: {e}");
        }
        if store == Store::Portable {
            self.touched.send_modify(|n| *n = n.wrapping_add(1));
        }
    }

    /// For settings sync's own, which isn't something somebody chose.
    pub(crate) fn set_quietly(&self, store: Store, key: &str, value: Option<&str>) {
        if let Err(e) = self.set_all(store, &[(key, value)]) {
            log::warn!("can't save {key}: {e}");
        }
    }

    /// Settings that mean something only together: all of them, or none. Settings sync isn't told.
    pub(crate) fn set_all(&self, store: Store, all: &[(&str, Option<&str>)]) -> rusqlite::Result<()> {
        self.db.with(|c| {
            let tx = c.transaction()?;
            for (key, value) in all {
                match value {
                    Some(v) => {
                        tx.execute("INSERT OR REPLACE INTO pref VALUES (?, ?, ?)", params![store.name(), key, v])
                    }
                    None => tx.execute("DELETE FROM pref WHERE store = ? AND key = ?", params![store.name(), key]),
                }?;
            }
            tx.commit()
        })
    }

    /// Before anything else is kept here: the first run of `version` leaves which it was, unless there was one before that.
    pub(crate) fn note_first_version(&self, version: &str) {
        if self.get(Store::Device, FIRST).is_none() {
            let any =
                self.db.with(|c| c.query_row("SELECT EXISTS (SELECT 1 FROM pref)", [], |r| r.get(0))).unwrap_or(true);
            self.set(Store::Device, FIRST, Some(if any { "" } else { version }));
        }
    }

    /// The version first run on this computer; empty for one from before that was noted.
    pub fn first_version(&self) -> String {
        self.get(Store::Device, FIRST).unwrap_or_default()
    }

    /// The salt for covers' addresses: made once, so they never change.
    pub(crate) fn cover_salt(&self) -> String {
        self.get(Store::Device, "cover_salt").filter(|s| s.len() == 12).unwrap_or_else(|| {
            let salt = random_hex(6);
            self.set(Store::Device, "cover_salt", Some(&salt));
            salt
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// As a Seiðr of that version would have left it.
    pub(crate) fn open_at(file: &Path, version: usize) -> Db {
        Db::ready(Connection::open(file).expect("file"), &MIGRATIONS[..version]).expect("opens")
    }

    #[test]
    fn what_is_set_survives_a_restart() {
        let dir = tempfile::tempdir().expect("folder");
        let file = dir.path().join("seidr.db");
        let prefs = Prefs::new(Db::open(&file).expect("opens"));
        let salt = prefs.cover_salt();
        prefs.set(Store::Portable, "theme:luke", Some("red"));
        assert_eq!(prefs.get(Store::Device, "theme:luke"), None);
        drop(prefs);
        let prefs = Prefs::new(Db::open(&file).expect("opens again"));
        assert_eq!((prefs.cover_salt(), salt.len()), (salt, 12));
        assert_eq!(prefs.get(Store::Portable, "theme:luke").as_deref(), Some("red"));
        prefs.set(Store::Portable, "theme:luke", None);
        assert_eq!(prefs.get(Store::Portable, "theme:luke"), None);
    }

    #[test]
    fn the_first_version_is_noted_once() {
        let new = Prefs::new(Db::in_memory().expect("opens"));
        new.note_first_version("0.2.0");
        new.note_first_version("0.3.0");
        assert_eq!(new.first_version(), "0.2.0");
        let old = Prefs::new(Db::in_memory().expect("opens"));
        old.cover_salt();
        old.note_first_version("0.2.0");
        assert_eq!(old.first_version(), "");
    }

    #[test]
    fn migrations_run_once_and_in_order() {
        let dir = tempfile::tempdir().expect("folder");
        let open = |m: &[&str]| Db::ready(Connection::open(dir.path().join("x.db")).expect("file"), m);
        let one = ["CREATE TABLE a (n INTEGER); INSERT INTO a VALUES (1);"];
        let two = [one[0], "UPDATE a SET n = n + 10;"];
        let three = [two[0], two[1], "UPDATE a SET n = 0; SELECT nonsense;"];
        let n = |db: &Db| db.with(|c| c.query_row("SELECT n FROM a", [], |r| r.get::<_, i64>(0))).expect("reads");
        assert_eq!(n(&open(&one).expect("first")), 1);
        assert_eq!(n(&open(&two).expect("second")), 11);
        assert_eq!(n(&open(&two).expect("again")), 11);
        // One that fails leaves everything as it was.
        assert!(matches!(open(&three), Err(DbError::Sql(_))));
        assert_eq!(n(&open(&two).expect("still opens")), 11);
        // An older Seiðr doesn't touch it.
        assert!(matches!(open(&one), Err(DbError::Newer(2))));
    }
}
