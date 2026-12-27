//! What sync keeps in the database: sources, claims, downloads, waiting playlist edits, and playlists' earlier versions.
//! The rules are core's (`seidr_core::sync`); nothing here decides anything.
//!
//! Sources, claims, edits and versions are one person's (`owner`, an account's id). Downloads are a server's (`pool`),
//! whoever wants them. **What's deleted goes by [`PoolStore::claimed`], which looks at everyone's claims in the pool.**

use std::collections::{BTreeSet, HashSet};

use rusqlite::{Connection, OptionalExtension, Params, Row, Transaction, params};
use seidr_core::sync::edits::Edit;
use seidr_core::sync::{
    Answer, ClaimChange, Doomed, Download, DownloadState, FetchRecord, Gone, Held, PoolStore, ServerTrack, Source,
    SourceType, StoreError, SyncStore,
};

use crate::db::Db;

/// The first version of these tables, for `db::MIGRATIONS`. **Once released it never changes**: a later one is another
/// constant after it, and `tests` opens a full database of every version.
pub(crate) const SCHEMA_1: &str = "
CREATE TABLE offline_source (
    owner TEXT NOT NULL CHECK (owner <> ''),
    id TEXT NOT NULL,
    pool TEXT NOT NULL,
    type TEXT NOT NULL,
    server_id TEXT NOT NULL,
    name TEXT NOT NULL,
    changed TEXT,
    enabled INTEGER NOT NULL,
    last_full_fetch INTEGER NOT NULL,
    cover_art TEXT,
    PRIMARY KEY (owner, id)
) STRICT;
CREATE TABLE claim (
    owner TEXT NOT NULL,
    source_id TEXT NOT NULL,
    track_id TEXT NOT NULL,
    pool TEXT NOT NULL,
    PRIMARY KEY (owner, source_id, track_id),
    FOREIGN KEY (owner, source_id) REFERENCES offline_source (owner, id) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE INDEX claim_by_track ON claim (pool, track_id);
CREATE TABLE download (
    pool TEXT NOT NULL,
    track_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('queued', 'downloading', 'done', 'failed')),
    path TEXT,
    size INTEGER NOT NULL,
    suffix TEXT NOT NULL,
    bytes_done INTEGER NOT NULL,
    error TEXT,
    title TEXT NOT NULL,
    artist TEXT NOT NULL,
    album TEXT NOT NULL,
    album_id TEXT,
    artist_id TEXT,
    cover_art TEXT,
    duration INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (pool, track_id)
) STRICT;
CREATE TABLE pending_edit (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    owner TEXT NOT NULL CHECK (owner <> ''),
    playlist_id TEXT NOT NULL,
    type TEXT NOT NULL,
    song_id TEXT,
    index_hint INTEGER,
    name TEXT,
    created_at INTEGER NOT NULL
) STRICT;
CREATE TABLE playlist_version (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    owner TEXT NOT NULL CHECK (owner <> ''),
    playlist_id TEXT NOT NULL,
    name TEXT NOT NULL,
    song_ids TEXT NOT NULL,
    saved_at INTEGER NOT NULL,
    deleted_at INTEGER,
    rules TEXT
) STRICT;
CREATE INDEX playlist_version_by_playlist ON playlist_version (owner, playlist_id);
";

/// `held_deletion`: what a pass wants to know before it takes most of somebody's songs. `sync_lost`: songs that went without
/// asking. `by_hand`: songs a source lost to what somebody did here (an empty id is no song: see `FACTS`). `signed_out`: accounts whose
/// downloads are to go, in case Seiðr's stopped before they have.
pub(crate) const SCHEMA_2: &str = "
CREATE TABLE held_deletion (
    owner TEXT PRIMARY KEY,
    songs TEXT NOT NULL,
    sources TEXT NOT NULL,
    since INTEGER NOT NULL,
    answer TEXT CHECK (answer IN ('delete', 'keep')),
    answered_at INTEGER
) STRICT, WITHOUT ROWID;
CREATE TABLE sync_lost (
    owner TEXT NOT NULL,
    track_id TEXT NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (owner, track_id)
) STRICT, WITHOUT ROWID;
CREATE TABLE by_hand (
    owner TEXT NOT NULL,
    source_id TEXT NOT NULL,
    track_id TEXT NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (owner, source_id, track_id)
) STRICT, WITHOUT ROWID;
CREATE TABLE signed_out (owner TEXT PRIMARY KEY) STRICT, WITHOUT ROWID;
";

pub(crate) const SCHEMA_3: &str = "ALTER TABLE pending_edit ADD COLUMN tried TEXT;";

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

fn failed(e: rusqlite::Error) -> StoreError {
    StoreError(format!("database: {e}"))
}

/// All of `f`, or none of it.
fn whole<T>(db: &Db, f: impl FnOnce(&Transaction<'_>) -> rusqlite::Result<T>) -> Result<T, StoreError> {
    db.with(|c| {
        let tx = c.transaction()?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    })
    .map_err(failed)
}

fn all<T, C: FromIterator<T>>(
    c: &Connection,
    sql: &str,
    with: impl Params,
    read: impl Fn(&Row<'_>) -> rusqlite::Result<T>,
) -> rusqlite::Result<C> {
    c.prepare_cached(sql)?.query_map(with, |r| read(r))?.collect()
}

const DOWNLOAD: &str = "SELECT state, path, size, suffix, bytes_done, error, title, artist, album, album_id, artist_id, \
                        cover_art, duration, updated_at, track_id, pool FROM download";

fn download(r: &Row<'_>) -> rusqlite::Result<Download> {
    let state: String = r.get(0)?;
    Ok(Download {
        // The table allows no others.
        state: DownloadState::of(&state).ok_or(rusqlite::Error::InvalidQuery)?,
        path: r.get(1)?,
        bytes_done: r.get(4)?,
        error: r.get(5)?,
        updated_at: r.get(13)?,
        track: ServerTrack {
            id: r.get(14)?,
            size: r.get(2)?,
            suffix: r.get(3)?,
            title: r.get(6)?,
            artist: r.get(7)?,
            album: r.get(8)?,
            album_id: r.get(9)?,
            artist_id: r.get(10)?,
            cover_art: r.get(11)?,
            duration: r.get(12)?,
        },
    })
}

/// One server's files, whoever wants them: enough for a sweep.
#[derive(Clone)]
pub struct Pool {
    db: Db,
    pool: String,
}

impl Pool {
    pub fn new(db: Db, pool: &str) -> Pool {
        Pool { db, pool: pool.into() }
    }

    fn for_each(&self, files: &[Doomed], sql: &str) -> Result<(), StoreError> {
        whole(&self.db, |tx| {
            let mut s = tx.prepare_cached(sql)?;
            files.iter().try_for_each(|f| s.execute([&self.pool, f.track()]).map(drop))
        })
    }

    pub fn download(&self, track: &str) -> Result<Option<Download>, StoreError> {
        let sql = format!("{DOWNLOAD} WHERE pool = ? AND track_id = ?");
        self.db.with(|c| c.query_row(&sql, [&self.pool, track], download).optional()).map_err(failed)
    }

    /// Who wants a song: the downloader fetches it as one of them, and keeps it only if there's still somebody.
    pub fn claimants(&self, track: &str) -> Result<Vec<String>, StoreError> {
        let sql = "SELECT DISTINCT owner FROM claim WHERE pool = ? AND track_id = ?";
        self.db.with(|c| all(c, sql, [&self.pool, track], |r| r.get(0))).map_err(failed)
    }

    pub fn set_state(
        &self,
        track: &str,
        state: DownloadState,
        error: Option<&str>,
        now: i64,
    ) -> Result<(), StoreError> {
        let sql = "UPDATE download SET state = ?, error = ?, updated_at = ? WHERE pool = ? AND track_id = ?";
        self.db
            .with(|c| c.execute(sql, params![state.as_str(), error, now, self.pool, track]))
            .map(drop)
            .map_err(failed)
    }

    /// Its file has gone, and nobody asked for that.
    pub fn fetch_again(&self, track: &str) -> Result<(), StoreError> {
        let sql = "UPDATE download SET state = 'queued', path = NULL, bytes_done = 0 WHERE pool = ? AND track_id = ?";
        self.db.with(|c| c.execute(sql, [&self.pool, track])).map(drop).map_err(failed)
    }

    pub fn set_progress(&self, track: &str, bytes: i64) -> Result<(), StoreError> {
        let sql = "UPDATE download SET bytes_done = ? WHERE pool = ? AND track_id = ?";
        self.db.with(|c| c.execute(sql, params![bytes, self.pool, track])).map(drop).map_err(failed)
    }
}

impl PoolStore for Pool {
    fn pool(&self) -> &str {
        &self.pool
    }

    fn claimed(&self) -> Result<HashSet<String>, StoreError> {
        let sql = "SELECT DISTINCT track_id FROM claim WHERE pool = ?";
        self.db.with(|c| all(c, sql, [&self.pool], |r| r.get(0))).map_err(failed)
    }

    fn downloads(&self) -> Result<Vec<Download>, StoreError> {
        let sql = format!("{DOWNLOAD} WHERE pool = ? ORDER BY rowid");
        self.db.with(|c| all(c, &sql, [&self.pool], download)).map_err(failed)
    }

    fn save_downloads(&self, rows: &[Download]) -> Result<(), StoreError> {
        // Not INSERT OR REPLACE, which would move the row to the back of the queue.
        let sql = "INSERT INTO download VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
            ON CONFLICT (pool, track_id) DO UPDATE SET state = ?3, path = ?4, size = ?5, suffix = ?6, bytes_done = ?7,
            error = ?8, title = ?9, artist = ?10, album = ?11, album_id = ?12, artist_id = ?13, cover_art = ?14,
            duration = ?15, updated_at = ?16";
        whole(&self.db, |tx| {
            let mut s = tx.prepare_cached(sql)?;
            rows.iter().try_for_each(|d| {
                let t = &d.track;
                s.execute(params![
                    self.pool,
                    t.id,
                    d.state.as_str(),
                    d.path,
                    t.size,
                    t.suffix,
                    d.bytes_done,
                    d.error,
                    t.title,
                    t.artist,
                    t.album,
                    t.album_id,
                    t.artist_id,
                    t.cover_art,
                    t.duration,
                    d.updated_at,
                ])
                .map(drop)
            })
        })
    }

    fn letting_go(&self, files: &[Doomed]) -> Result<(), StoreError> {
        self.for_each(files, "UPDATE download SET state = 'queued', bytes_done = 0 WHERE pool = ? AND track_id = ?")
    }

    fn forget(&self, files: &[Doomed]) -> Result<(), StoreError> {
        self.for_each(files, "DELETE FROM download WHERE pool = ? AND track_id = ?")
    }

    fn retry_failed(&self) -> Result<(), StoreError> {
        let sql = "UPDATE download SET state = 'queued', error = NULL WHERE state = 'failed' AND pool = ?";
        self.db.with(|c| c.execute(sql, [&self.pool])).map(drop).map_err(failed)
    }
}

/// One account's sources and claims, over its server's files.
#[derive(Clone)]
pub struct Account {
    files: Pool,
    owner: String,
}

impl Account {
    /// `owner`: the account's id. `pool`: its server's.
    pub fn new(db: Db, owner: &str, pool: &str) -> Account {
        Account { files: Pool::new(db, pool), owner: owner.into() }
    }

    pub fn files(&self) -> &Pool {
        &self.files
    }

    fn db(&self) -> &Db {
        &self.files.db
    }
}

impl PoolStore for Account {
    fn pool(&self) -> &str {
        self.files.pool()
    }
    fn claimed(&self) -> Result<HashSet<String>, StoreError> {
        self.files.claimed()
    }
    fn downloads(&self) -> Result<Vec<Download>, StoreError> {
        self.files.downloads()
    }
    fn save_downloads(&self, rows: &[Download]) -> Result<(), StoreError> {
        self.files.save_downloads(rows)
    }
    fn letting_go(&self, files: &[Doomed]) -> Result<(), StoreError> {
        self.files.letting_go(files)
    }
    fn forget(&self, files: &[Doomed]) -> Result<(), StoreError> {
        self.files.forget(files)
    }
    fn retry_failed(&self) -> Result<(), StoreError> {
        self.files.retry_failed()
    }
}

const SOURCE: &str =
    "SELECT id, type, server_id, name, changed, enabled, last_full_fetch, cover_art FROM offline_source";

fn source(r: &Row<'_>) -> rusqlite::Result<Source> {
    Ok(Source {
        id: r.get(0)?,
        kind: SourceType::of(&r.get::<_, String>(1)?),
        server_id: r.get(2)?,
        name: r.get(3)?,
        changed: r.get(4)?,
        enabled: r.get(5)?,
        last_full_fetch: r.get(6)?,
        cover_art: r.get(7)?,
    })
}

/// Everybody's from one server.
pub(crate) fn sources_of(db: &Db, pool: &str) -> Result<Vec<Source>, StoreError> {
    db.with(|c| all(c, &format!("{SOURCE} WHERE pool = ?"), [pool], source)).map_err(failed)
}

impl SyncStore for Account {
    fn sources(&self) -> Result<Vec<Source>, StoreError> {
        let sql = format!("{SOURCE} WHERE owner = ? ORDER BY rowid");
        self.db().with(|c| all(c, &sql, [&self.owner], source)).map_err(failed)
    }

    fn claims(&self, source: &str) -> Result<HashSet<String>, StoreError> {
        let sql = "SELECT track_id FROM claim WHERE owner = ? AND source_id = ?";
        self.db().with(|c| all(c, sql, [&self.owner, source], |r| r.get(0))).map_err(failed)
    }

    fn set_cover(&self, source: &str, cover: &str) -> Result<(), StoreError> {
        let sql = "UPDATE offline_source SET cover_art = ? WHERE owner = ? AND id = ?";
        self.db().with(|c| c.execute(sql, [cover, &self.owner, source])).map(drop).map_err(failed)
    }

    fn apply(&self, change: &ClaimChange) -> Result<(), StoreError> {
        // The pool is the source's own, and with no source there's nothing to add to.
        let add = "INSERT INTO claim (owner, source_id, track_id, pool)
            SELECT owner, id, ?3, pool FROM offline_source WHERE owner = ?1 AND id = ?2 ON CONFLICT DO NOTHING";
        let remove = "DELETE FROM claim WHERE owner = ? AND source_id = ? AND track_id = ?";
        whole(self.db(), |tx| {
            for (sql, songs) in [(add, change.add()), (remove, change.remove())] {
                // One at a time: a list of any length would run into SQLite's limit on parameters.
                let mut s = tx.prepare_cached(sql)?;
                songs.iter().try_for_each(|t| s.execute([&self.owner, change.source(), t]).map(drop))?;
            }
            Ok(())
        })
    }

    fn fetched(&self, records: &[FetchRecord]) -> Result<(), StoreError> {
        let sql = "UPDATE offline_source SET changed = ?, name = ?, last_full_fetch = ? WHERE owner = ? AND id = ?";
        whole(self.db(), |tx| {
            let mut s = tx.prepare_cached(sql)?;
            records
                .iter()
                .try_for_each(|f| s.execute(params![f.changed(), f.name(), f.at(), self.owner, f.source()]).map(drop))
        })
    }

    fn drop_gone(&self, gone: &Gone) -> Result<(), StoreError> {
        self.remove_source(gone.source())
    }

    fn switch_on(&self, s: &Source) -> Result<(), StoreError> {
        let sql = "INSERT INTO offline_source
            (owner, id, pool, type, server_id, name, changed, enabled, last_full_fetch, cover_art)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
            ON CONFLICT (owner, id) DO UPDATE SET type = ?4, server_id = ?5, name = ?6, changed = ?7, enabled = ?8,
            last_full_fetch = ?9, cover_art = ?10";
        let kind = s.kind.as_str();
        let with = params![
            self.owner,
            s.id,
            self.pool(),
            kind,
            s.server_id,
            s.name,
            s.changed,
            s.enabled,
            s.last_full_fetch,
            s.cover_art,
        ];
        self.db().with(|c| c.execute(sql, with)).map(drop).map_err(failed)
    }

    fn remove_source(&self, source: &str) -> Result<(), StoreError> {
        whole(self.db(), |tx| {
            // By name, rather than counting on the foreign key.
            tx.execute("DELETE FROM claim WHERE owner = ? AND source_id = ?", [&self.owner, source])?;
            tx.execute("DELETE FROM by_hand WHERE owner = ? AND source_id = ?", [&self.owner, source])?;
            tx.execute("DELETE FROM offline_source WHERE owner = ? AND id = ?", [&self.owner, source]).map(drop)
        })
    }

    fn held(&self) -> Result<Option<Held>, StoreError> {
        let sql = "SELECT songs, sources, since, answer, answered_at FROM held_deletion WHERE owner = ?";
        let lines = |s: String| s.lines().map(String::from).collect::<Vec<_>>();
        let read = |r: &Row<'_>| {
            let answer = match r.get::<_, Option<String>>(3)?.as_deref() {
                Some("delete") => Some(Answer::Delete),
                Some(_) => Some(Answer::Keep),
                None => None,
            };
            Ok(Held {
                songs: lines(r.get(0)?).into_iter().collect(),
                from: lines(r.get(1)?),
                since: r.get(2)?,
                answer: answer.zip(r.get(4)?),
            })
        };
        self.db().with(|c| c.query_row(sql, [&self.owner], read).optional()).map_err(failed)
    }

    fn set_held(&self, held: Option<&Held>) -> Result<(), StoreError> {
        let sql = "INSERT OR REPLACE INTO held_deletion VALUES (?, ?, ?, ?, ?, ?)";
        self.db()
            .with(|c| match held {
                None => c.execute("DELETE FROM held_deletion WHERE owner = ?", [&self.owner]),
                Some(h) => {
                    let songs = h.songs.iter().map(String::as_str).collect::<Vec<_>>().join("\n");
                    let from = h.from.iter().map(|n| n.replace('\n', " ")).collect::<Vec<_>>().join("\n");
                    let answer = h.answer.map(|(a, _)| if a == Answer::Delete { "delete" } else { "keep" });
                    let at = h.answer.map(|(_, at)| at);
                    c.execute(sql, params![self.owner, songs, from, h.since, answer, at])
                }
            })
            .map(drop)
            .map_err(failed)
    }

    fn lost_since(&self, since: i64) -> Result<HashSet<String>, StoreError> {
        let sql = "SELECT track_id FROM sync_lost WHERE owner = ? AND at >= ?";
        self.db().with(|c| all(c, sql, params![self.owner, since], |r| r.get(0))).map_err(failed)
    }

    fn note_lost(&self, songs: &BTreeSet<String>, now: i64, since: i64) -> Result<(), StoreError> {
        whole(self.db(), |tx| {
            tx.execute("DELETE FROM sync_lost WHERE at < ?", [since])?;
            let mut s = tx.prepare_cached("INSERT OR REPLACE INTO sync_lost VALUES (?, ?, ?)")?;
            songs.iter().try_for_each(|t| s.execute(params![self.owner, t, now]).map(drop))
        })
    }

    fn by_hand(&self, source: &str) -> Result<HashSet<String>, StoreError> {
        // An edit can wait a long time for the server.
        let sql = "SELECT track_id FROM by_hand WHERE owner = ? AND source_id = ? AND at > ?";
        let with = params![self.owner, source, crate::clock::now_ms() - 30 * DAY_MS];
        self.db().with(|c| all(c, sql, with, |r| r.get(0))).map_err(failed)
    }

    fn by_hand_done(&self, source: &str, songs: &BTreeSet<String>, before: i64) -> Result<(), StoreError> {
        whole(self.db(), |tx| {
            let old = "DELETE FROM by_hand WHERE owner = ? AND source_id = ? AND at <= ?";
            tx.execute(old, params![self.owner, source, before])?;
            let sql = "DELETE FROM by_hand WHERE owner = ? AND source_id = ? AND track_id = ?";
            let mut s = tx.prepare_cached(sql)?;
            songs.iter().try_for_each(|t| s.execute([&self.owner, source, t]).map(drop))
        })
    }
}

impl Account {
    /// `source` no longer has `songs`, because of what the person did here, so a sync that lets go of them needn't ask. **Never
    /// for one it still has**: when the server loses that, nobody would be asked either.
    pub fn took_out(&self, source: &str, songs: &[String]) -> Result<(), StoreError> {
        whole(self.db(), |tx| {
            let mut s = tx.prepare_cached("INSERT OR REPLACE INTO by_hand VALUES (?, ?, ?, ?)")?;
            let now = crate::clock::now_ms();
            songs.iter().try_for_each(|t| s.execute(params![self.owner, source, t, now]).map(drop))
        })
    }
}

/// By this source and song, when something here last changed what the server's rules go by. No source has it for an id.
const FACTS: &str = "";

impl Account {
    /// These are put back in the sources `into` picks, or all there are may be: what goes from there now isn't the person's
    /// doing any more.
    pub fn put_in(&self, songs: Option<&[String]>, into: impl Fn(&str) -> bool) -> Result<(), StoreError> {
        whole(self.db(), |tx| {
            let sources = "SELECT DISTINCT source_id FROM by_hand WHERE owner = ? AND source_id <> ?";
            let sources: Vec<String> = all(tx, sources, [&self.owner, FACTS], |r| r.get(0))?;
            for source in sources.iter().filter(|s| into(s)) {
                let Some(songs) = songs else {
                    tx.execute("DELETE FROM by_hand WHERE owner = ? AND source_id = ?", [&self.owner, source])?;
                    continue;
                };
                let sql = "DELETE FROM by_hand WHERE owner = ? AND source_id = ? AND track_id = ?";
                let mut s = tx.prepare_cached(sql)?;
                songs.iter().try_for_each(|t| s.execute([&self.owner, source, t]).map(drop))?;
            }
            Ok(())
        })
    }

    /// A heart or a play from here can put songs (or anything) in what goes by rules: the sources `ruled` picks.
    pub fn facts_moved(&self, songs: Option<&[String]>, ruled: impl Fn(&str) -> bool) -> Result<(), StoreError> {
        self.put_in(songs, ruled)?;
        self.took_out(FACTS, &[FACTS.to_owned()])
    }

    /// When that last was (epoch ms), or 0.
    pub fn facts_moved_at(&self) -> Result<i64, StoreError> {
        let sql = "SELECT coalesce(max(at), 0) FROM by_hand WHERE owner = ? AND source_id = ?";
        self.db().with(|c| c.query_row(sql, [&self.owner, FACTS], |r| r.get(0))).map_err(failed)
    }
}

/// Everyone who has something switched on, signed in here or not.
pub fn owners(db: &Db) -> Result<Vec<String>, StoreError> {
    db.with(|c| all(c, "SELECT DISTINCT owner FROM offline_source", [], |r| r.get(0))).map_err(failed)
}

/// Forgets what `owner` asked for, once they've signed out for good. Hold the lock on [`Files`](seidr_core::sync::Files),
/// then sweep their server.
/// **Not for a login that couldn't be read**: that's nobody signing out.
pub fn forget_owner(db: &Db, owner: &str) -> Result<(), StoreError> {
    whole(db, |tx| {
        for table in ["claim", "offline_source", "held_deletion", "sync_lost", "by_hand", "signed_out"] {
            tx.execute(&format!("DELETE FROM {table} WHERE owner = ?"), [owner])?;
        }
        Ok(())
    })
}

/// Every server there's a song from, or a row for one.
pub fn pools(db: &Db) -> Result<Vec<String>, StoreError> {
    db.with(|c| all(c, "SELECT DISTINCT pool FROM download", [], |r| r.get(0))).map_err(failed)
}

/// Up to `most` finished downloads from `pool`, any of them: their ids and sizes.
pub fn sample(db: &Db, pool: &str, most: usize) -> Result<Vec<(String, u64)>, StoreError> {
    let sql = "SELECT track_id, size FROM download WHERE pool = ? AND state = 'done' AND size > 0
        ORDER BY random() LIMIT ?";
    let read = |r: &Row<'_>| Ok((r.get(0)?, u64::try_from(r.get::<_, i64>(1)?).unwrap_or(0)));
    db.with(|c| all(c, sql, params![pool, i64::try_from(most).unwrap_or(i64::MAX)], read)).map_err(failed)
}

/// Where each song that's here is, by server and song: a version that's being replaced too.
pub(crate) fn paths(db: &Db) -> Result<Vec<(String, String, String)>, StoreError> {
    let sql = "SELECT pool, track_id, path FROM download WHERE path IS NOT NULL";
    db.with(|c| all(c, sql, [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))).map_err(failed)
}

/// Whatever failed gets another go, whoever it's for.
pub fn retry_all_failed(db: &Db) -> Result<(), StoreError> {
    db.with(|c| c.execute("UPDATE download SET state = 'queued', error = NULL WHERE state = 'failed'", []))
        .map(drop)
        .map_err(failed)
}

/// Accounts that have signed out, and may still have downloads here.
pub fn signed_out(db: &Db) -> Result<Vec<String>, StoreError> {
    db.with(|c| all(c, "SELECT owner FROM signed_out", [], |r| r.get(0))).map_err(failed)
}

/// What's still to download, oldest first, with its pool: whoever it's for, on every server.
pub fn pending_downloads(db: &Db) -> Result<Vec<(String, Download)>, StoreError> {
    let sql = format!("{DOWNLOAD} WHERE state <> 'done' ORDER BY updated_at, rowid");
    db.with(|c| all(c, &sql, [], |r| Ok((r.get(15)?, download(r)?)))).map_err(failed)
}

/// At start: nothing can be half-way through.
pub fn reset_interrupted(db: &Db) -> Result<(), StoreError> {
    db.with(|c| c.execute("UPDATE download SET state = 'queued' WHERE state = 'downloading'", []))
        .map(drop)
        .map_err(failed)
}

/// A playlist edit the server hasn't had, as far as is known: what was meant, to be put to a fresh list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingEdit {
    pub id: i64,
    pub playlist: String,
    pub edit: Edit,
    pub created_at: i64,
    /// From before it was last sent, if nobody knows what came of that ([`still_to_send`](seidr_core::sync::edits::still_to_send)).
    pub tried: Option<String>,
}

/// One account's waiting edits.
#[derive(Clone)]
pub struct Edits {
    db: Db,
    owner: String,
}

impl Edits {
    pub fn new(db: Db, owner: &str) -> Edits {
        Edits { db, owner: owner.into() }
    }

    /// All of them together, in this order: several songs added at once are an edit each. Their ids. A song that's already
    /// waiting to be taken out of the same place isn't taken out twice: until the server's back, the page still shows it.
    pub fn add(&self, playlist: &str, edits: &[Edit], now: i64) -> Result<Vec<i64>, StoreError> {
        let sql = "INSERT INTO pending_edit (owner, playlist_id, type, song_id, index_hint, name, created_at)
            SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7 WHERE ?3 <> 'remove' OR NOT EXISTS (SELECT 1 FROM pending_edit
                WHERE owner = ?1 AND playlist_id = ?2 AND type = 'remove' AND song_id = ?4 AND index_hint = ?5)";
        whole(&self.db, |tx| {
            let mut ids = vec![];
            for e in edits {
                let (kind, song, hint, name) = match e {
                    Edit::Add { song } => ("add", Some(song), None, None),
                    Edit::Remove { song, hint } => ("remove", Some(song), *hint, None),
                    Edit::Rename { name } => ("rename", None, None, Some(name)),
                };
                if tx.execute(sql, params![self.owner, playlist, kind, song, hint, name, now])? > 0 {
                    ids.push(tx.last_insert_rowid());
                }
            }
            Ok(ids)
        })
    }

    /// What to remember of the playlist while each is on its way, or None once it's sure that it never arrived.
    pub fn tried(&self, marks: &[(i64, Option<String>)]) -> Result<(), StoreError> {
        whole(&self.db, |tx| {
            let mut s = tx.prepare_cached("UPDATE pending_edit SET tried = ? WHERE owner = ? AND id = ?")?;
            marks.iter().try_for_each(|(id, mark)| s.execute(params![mark, self.owner, id]).map(drop))
        })
    }

    /// In the order they were made. One this version can't read stays where it is, and isn't here.
    pub fn all(&self) -> Result<Vec<PendingEdit>, StoreError> {
        let sql = "SELECT id, playlist_id, type, song_id, index_hint, name, created_at, tried FROM pending_edit
            WHERE owner = ? ORDER BY id";
        let read = |r: &Row<'_>| {
            let (kind, song, name) = (r.get::<_, String>(2)?, r.get::<_, Option<_>>(3)?, r.get::<_, Option<_>>(5)?);
            let edit = match (kind.as_str(), song, name) {
                ("add", Some(song), _) => Edit::Add { song },
                ("remove", Some(song), _) => Edit::Remove { song, hint: r.get(4)? },
                ("rename", _, Some(name)) => Edit::Rename { name },
                _ => return Ok(None),
            };
            Ok(Some(PendingEdit { id: r.get(0)?, playlist: r.get(1)?, edit, created_at: r.get(6)?, tried: r.get(7)? }))
        };
        let rows: Vec<_> = self.db.with(|c| all(c, sql, [&self.owner], read)).map_err(failed)?;
        Ok(rows.into_iter().flatten().collect())
    }

    /// Those this version can't read as well.
    pub fn count(&self) -> Result<usize, StoreError> {
        let sql = "SELECT COUNT(*) FROM pending_edit WHERE owner = ?";
        let n: i64 = self.db.with(|c| c.query_row(sql, [&self.owner], |r| r.get(0))).map_err(failed)?;
        Ok(usize::try_from(n).unwrap_or(0))
    }

    /// The server has it, or never will. Others that wait were made from the same list, so after a song's gone from it
    /// they mean one place less.
    pub fn done(&self, id: i64) -> Result<(), StoreError> {
        let shift = "UPDATE pending_edit SET index_hint = pending_edit.index_hint - 1 FROM pending_edit AS gone
            WHERE gone.owner = ?1 AND gone.id = ?2 AND gone.type = 'remove' AND pending_edit.owner = ?1
                AND pending_edit.playlist_id = gone.playlist_id AND pending_edit.type = 'remove'
                AND pending_edit.id > ?2 AND pending_edit.index_hint > gone.index_hint";
        whole(&self.db, |tx| {
            tx.execute(shift, params![self.owner, id])?;
            tx.execute("DELETE FROM pending_edit WHERE owner = ?1 AND id = ?2", params![self.owner, id]).map(drop)
        })
    }

    /// The playlist's gone.
    pub fn forget(&self, playlist: &str) -> Result<(), StoreError> {
        let sql = "DELETE FROM pending_edit WHERE owner = ? AND playlist_id = ?";
        self.db.with(|c| c.execute(sql, params![self.owner, playlist])).map(drop).map_err(failed)
    }

    /// Signed out for good.
    pub fn clear(&self) -> Result<(), StoreError> {
        self.db.with(|c| c.execute("DELETE FROM pending_edit WHERE owner = ?", [&self.owner])).map(drop).map_err(failed)
    }
}

/// One state a playlist was in, kept so it can be saved as a copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub id: i64,
    pub playlist: String,
    pub name: String,
    pub songs: Vec<String>,
    pub saved_at: i64,
    /// On the newest only, once the playlist has gone from the server.
    pub deleted_at: Option<i64>,
    /// A smart playlist's rules (JSON). Its songs aren't kept, as the rules make them.
    pub rules: Option<String>,
}

/// One account's playlist versions. The newest is the last added.
#[derive(Clone)]
pub struct Versions {
    db: Db,
    owner: String,
}

const VERSION: &str =
    "SELECT id, playlist_id, name, song_ids, saved_at, deleted_at, rules FROM playlist_version WHERE owner = ?1";

fn version(r: &Row<'_>) -> rusqlite::Result<Version> {
    let songs: String = r.get(3)?;
    Ok(Version {
        id: r.get(0)?,
        playlist: r.get(1)?,
        name: r.get(2)?,
        songs: songs.lines().map(String::from).collect(),
        saved_at: r.get(4)?,
        deleted_at: r.get(5)?,
        rules: r.get(6)?,
    })
}

impl Versions {
    pub fn new(db: Db, owner: &str) -> Versions {
        Versions { db, owner: owner.into() }
    }

    fn run(&self, sql: &str, with: impl Params) -> Result<(), StoreError> {
        self.db.with(|c| c.execute(sql, with)).map(drop).map_err(failed)
    }

    /// Its own id is ignored: the new one comes back.
    pub fn add(&self, v: &Version) -> Result<i64, StoreError> {
        let sql = "INSERT INTO playlist_version (owner, playlist_id, name, song_ids, saved_at, deleted_at, rules)
            VALUES (?, ?, ?, ?, ?, ?, ?)";
        let songs = v.songs.join("\n");
        let with = params![self.owner, v.playlist, v.name, songs, v.saved_at, v.deleted_at, v.rules];
        self.db.with(|c| c.execute(sql, with).map(|_| c.last_insert_rowid())).map_err(failed)
    }

    /// Newest first.
    pub fn of(&self, playlist: &str) -> Result<Vec<Version>, StoreError> {
        let sql = format!("{VERSION} AND playlist_id = ?2 ORDER BY id DESC");
        self.db.with(|c| all(c, &sql, [&self.owner, playlist], version)).map_err(failed)
    }

    pub fn newest(&self, playlist: &str) -> Result<Option<Version>, StoreError> {
        let sql = format!("{VERSION} AND playlist_id = ?2 ORDER BY id DESC LIMIT 1");
        self.db.with(|c| c.query_row(&sql, [&self.owner, playlist], version).optional()).map_err(failed)
    }

    /// The newest of every playlist: its id, whose it is, and whether that's gone.
    pub fn newest_of_each(&self) -> Result<Vec<(i64, String, bool)>, StoreError> {
        let sql = "SELECT id, playlist_id, deleted_at IS NOT NULL FROM playlist_version WHERE id IN
            (SELECT MAX(id) FROM playlist_version WHERE owner = ? GROUP BY playlist_id)";
        self.db.with(|c| all(c, sql, [&self.owner], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))).map_err(failed)
    }

    /// The last of each deleted playlist, the latest to go first.
    pub fn deleted(&self) -> Result<Vec<Version>, StoreError> {
        let sql = format!("{VERSION} AND deleted_at IS NOT NULL ORDER BY deleted_at DESC, id DESC");
        self.db.with(|c| all(c, &sql, [&self.owner], version)).map_err(failed)
    }

    /// None: it's back.
    pub fn set_deleted(&self, id: i64, at: Option<i64>) -> Result<(), StoreError> {
        let sql = "UPDATE playlist_version SET deleted_at = ? WHERE owner = ? AND id = ?";
        self.run(sql, params![at, self.owner, id])
    }

    pub fn keep_newest(&self, playlist: &str, keep: u32) -> Result<(), StoreError> {
        let sql = "DELETE FROM playlist_version WHERE owner = ?1 AND playlist_id = ?2 AND id NOT IN
            (SELECT id FROM playlist_version WHERE owner = ?1 AND playlist_id = ?2 ORDER BY id DESC LIMIT ?3)";
        self.run(sql, params![self.owner, playlist, keep])
    }

    /// Never a playlist's newest, which is what it's compared with.
    pub fn drop_older_than(&self, before: i64) -> Result<(), StoreError> {
        let sql = "DELETE FROM playlist_version WHERE owner = ?1 AND saved_at < ?2 AND id NOT IN
            (SELECT MAX(id) FROM playlist_version WHERE owner = ?1 GROUP BY playlist_id)";
        self.run(sql, params![self.owner, before])
    }

    /// Everything about playlists that went before then.
    pub fn drop_deleted_before(&self, before: i64) -> Result<(), StoreError> {
        let sql = "DELETE FROM playlist_version WHERE owner = ?1 AND playlist_id IN
            (SELECT playlist_id FROM playlist_version WHERE owner = ?1 AND deleted_at < ?2)";
        self.run(sql, params![self.owner, before])
    }

    /// A deleted playlist came back under a new id: its history goes with it.
    pub fn move_to(&self, from: &str, to: &str) -> Result<(), StoreError> {
        let sql = "UPDATE playlist_version SET playlist_id = ?, deleted_at = NULL WHERE owner = ? AND playlist_id = ?";
        self.run(sql, [to, &self.owner, from])
    }

    pub fn clear(&self) -> Result<(), StoreError> {
        self.run("DELETE FROM playlist_version WHERE owner = ?", [&self.owner])
    }
}

#[cfg(test)]
mod tests {
    use seidr_core::sync::testing::{FakeAround, FakeFiles, FakeServer, Home, complete_all, on_disk, run, set, tracks};
    use seidr_core::sync::{FileRemover, Files, SyncEngine, histories, switch_off};

    use super::*;

    /// The made-up histories' home, in a real database.
    struct Disk(Db);

    impl Home for Disk {
        type Store = Account;

        fn account(&self, owner: &str, pool: &str) -> Account {
            Account::new(self.0.clone(), &format!("{pool}|{owner}"), pool)
        }

        fn forget_owner(&self, owner: &str) {
            for pool in ["main", "second"] {
                forget_owner(&self.0, &format!("{pool}|{owner}")).expect("forgotten");
            }
        }
    }

    fn db() -> Db {
        Db::in_memory().expect("opens")
    }

    fn playlist(id: &str) -> Source {
        Source::new(SourceType::Playlist, id, id)
    }

    fn count(db: &Db, what: &str) -> i64 {
        db.with(|c| c.query_row(&format!("SELECT COUNT(*) FROM {what}"), [], |r| r.get(0))).expect("counts")
    }

    /// `account`'s first pass, with every download finished.
    fn sync(server: &FakeServer, who: &str, account: &Account) {
        let mut engine = SyncEngine::new(server.login(who), account.clone(), FakeAround::default());
        run(engine.sync(&mut Files::new(FakeFiles::default()), &set(""))).expect("synced");
        complete_all(account);
    }

    /// `SEIDR_HISTORIES=20000` for more.
    #[test]
    fn made_up_histories_never_lose_a_wanted_file() {
        let n = std::env::var("SEIDR_HISTORIES").ok().and_then(|v| v.parse().ok()).unwrap_or(300);
        // Not the seeds core's test has done.
        let tally = histories::histories(1_000_000..1_000_000 + n, 80, || Disk(db()));
        println!("{tally:?}");
        assert!(tally.is_varied(), "{tally:?}");
    }

    #[test]
    fn a_shared_song_is_one_download_and_a_claim_each() {
        let (db, server) = (db(), FakeServer::default());
        server.now().playlist("p", "a b");
        server.now().albums.insert("x".into(), tracks("b c"));
        let luke = Account::new(db.clone(), "main|luke", "main");
        luke.switch_on(&playlist("p")).expect("on");
        luke.switch_on(&Source::new(SourceType::Album, "x", "X")).expect("on");
        sync(&server, "luke", &luke);
        assert_eq!(count(&db, "download WHERE track_id = 'b'"), 1);
        assert_eq!(count(&db, "claim WHERE track_id = 'b'"), 2);
        let sam = Account::new(db.clone(), "main|sam", "main");
        sam.switch_on(&playlist("p")).expect("on");
        sync(&server, "sam", &sam);
        assert_eq!(count(&db, "offline_source WHERE id = 'playlist:p'"), 2);
        assert_eq!(count(&db, "download"), 3);
        assert_eq!(luke.files().claimants("b").expect("reads"), ["main|luke", "main|sam"]);
        assert_eq!(owners(&db).expect("reads").len(), 2);
    }

    #[test]
    fn everything_reads_back_as_it_was_saved() {
        let account = Account::new(db(), "main|o'neil", "main");
        let s = Source {
            changed: Some("v1".into()),
            enabled: false,
            last_full_fetch: 5,
            cover_art: Some("pl-1".into()),
            ..Source::new(SourceType::of("zzz"), "9", "It's \"new\"")
        };
        account.switch_on(&s).expect("on");
        assert_eq!(account.sources().expect("reads"), [s]);
        let track = ServerTrack {
            id: "t".into(),
            size: 9,
            suffix: "opus".into(),
            title: "Å".into(),
            artist: "B".into(),
            album: "C".into(),
            album_id: Some("al".into()),
            artist_id: Some("ar".into()),
            cover_art: Some("mf".into()),
            duration: 71,
        };
        let row = Download {
            state: DownloadState::Failed,
            path: Some("/x".into()),
            bytes_done: 4,
            error: Some("why".into()),
            updated_at: 6,
            track,
        };
        account.save_downloads(std::slice::from_ref(&row)).expect("saves");
        assert_eq!(account.downloads().expect("reads"), std::slice::from_ref(&row));
        assert_eq!(account.files().download("t").expect("reads"), Some(row));
        account.retry_failed().expect("retries");
        let again = account.files().download("t").expect("reads").expect("there");
        assert_eq!((again.state, again.error), (DownloadState::Queued, None));
    }

    #[test]
    fn two_servers_songs_with_the_same_id_are_kept_apart() {
        let (db, server) = (db(), FakeServer::default());
        server.now().playlist("p", "a");
        let accounts = ["main", "second"].map(|pool| Account::new(db.clone(), &format!("{pool}|luke"), pool));
        for a in &accounts {
            a.switch_on(&playlist("p")).expect("on");
            sync(&server, "luke", a);
        }
        let [main, second] = accounts;
        let mut files = Files::new(FakeFiles::default());
        switch_off(&mut files, &main, "playlist:p", &FakeAround::default()).expect("off");
        assert_eq!((on_disk(&main), on_disk(&second)), (set(""), set("a")));
    }

    /// 5,000 songs, over any limit on parameters.
    #[test]
    fn a_big_playlist_can_be_emptied() {
        let (db, server) = (db(), FakeServer::default());
        let songs: Vec<String> = (0..5000).map(|n| format!("s{n}")).collect();
        server.now().playlist("p", &songs.join(" "));
        let a = Account::new(db.clone(), "main|luke", "main");
        a.switch_on(&playlist("p")).expect("on");
        sync(&server, "luke", &a);
        assert_eq!((count(&db, "claim"), count(&db, "download")), (5000, 5000));
        // In the order they came.
        assert!(a.downloads().expect("reads").iter().map(|d| &d.track.id).eq(&songs));
        server.now().edit("p", Vec::clear);
        sync(&server, "luke", &a);
        assert_eq!((count(&db, "claim"), a.held().expect("reads").expect("asked").songs.len()), (5000, 5000));
        let agreed = Held { answer: Some((Answer::Delete, 0)), ..a.held().expect("reads").expect("asked") };
        a.set_held(Some(&agreed)).expect("saved");
        assert_eq!(a.held().expect("reads"), Some(agreed));
        sync(&server, "luke", &a);
        assert_eq!((count(&db, "claim"), count(&db, "download"), count(&db, "offline_source")), (0, 0, 1));
    }

    #[test]
    fn a_source_and_its_claims_go_together_or_not_at_all() {
        let (db, server) = (db(), FakeServer::default());
        server.now().playlist("p", "a b");
        let a = Account::new(db.clone(), "main|luke", "main");
        a.switch_on(&playlist("p")).expect("on");
        sync(&server, "luke", &a);
        // Stopped after the claims have gone and before the source has.
        let stop = "CREATE TRIGGER stop BEFORE DELETE ON offline_source BEGIN SELECT RAISE(ABORT, 'stop'); END";
        db.with(|c| c.execute_batch(stop)).expect("made");
        a.remove_source("playlist:p").expect_err("stopped");
        assert_eq!((count(&db, "claim"), count(&db, "offline_source")), (2, 1));
        db.with(|c| c.execute_batch("DROP TRIGGER stop")).expect("dropped");
        a.remove_source("playlist:p").expect("removed");
        assert_eq!((count(&db, "claim"), count(&db, "offline_source")), (0, 0));
    }

    #[test]
    fn what_goes_unasked_and_what_was_done_here_are_remembered() {
        let db = db();
        let (luke, sam) = (Account::new(db.clone(), "main|luke", "main"), Account::new(db.clone(), "main|sam", "main"));
        let songs = |s: &str| set(s).into_iter().collect::<BTreeSet<_>>();
        luke.note_lost(&songs("a b"), 100, 0).expect("noted");
        luke.note_lost(&songs("b c"), 200, 0).expect("noted");
        assert_eq!(luke.lost_since(150).expect("reads"), set("b c"));
        assert_eq!(sam.lost_since(0).expect("reads"), set(""));
        sam.note_lost(&songs("z"), 300, 150).expect("noted");
        assert_eq!(luke.lost_since(0).expect("reads"), set("b c"));

        luke.took_out("playlist:p", &["a".into(), "b".into()]).expect("noted");
        luke.took_out("playlist:q", &["a".into()]).expect("noted");
        assert_eq!(luke.by_hand("playlist:p").expect("reads"), set("a b"));
        let now = crate::clock::now_ms();
        luke.by_hand_done("playlist:p", &songs("a"), now - 60_000).expect("done");
        assert_eq!(luke.by_hand("playlist:p").expect("reads"), set("b"));
        assert_eq!(luke.by_hand("playlist:q").expect("reads"), set("a"));
        // One the list still has a while later.
        luke.by_hand_done("playlist:p", &songs(""), now + 60_000).expect("done");
        assert_eq!(luke.by_hand("playlist:p").expect("reads"), set(""));
        forget_owner(&db, "main|luke").expect("forgotten");
        assert_eq!((count(&db, "by_hand"), count(&db, "sync_lost")), (0, 1));
    }

    #[test]
    fn no_row_is_nobodys() {
        let db = db();
        assert!(Account::new(db.clone(), "", "main").switch_on(&playlist("p")).is_err());
        assert!(Edits::new(db, "").add("p", &[Edit::Add { song: "a".into() }], 0).is_err());
    }

    #[test]
    fn a_failed_database_deletes_nothing() {
        /// Would tell on anyone who asked it to delete.
        struct Never;
        impl FileRemover for Never {
            fn remove(&mut self, file: &Doomed) -> Result<(), String> {
                panic!("deleted {}", file.track())
            }
        }
        let (db, server) = (db(), FakeServer::default());
        server.now().playlist("p", "a");
        let a = Account::new(db.clone(), "main|luke", "main");
        a.switch_on(&playlist("p")).expect("on");
        sync(&server, "luke", &a);
        a.remove_source("playlist:p").expect("removed");
        db.with(|c| c.execute_batch("ALTER TABLE claim RENAME TO elsewhere")).expect("broken");
        seidr_core::sync::sweep(&mut Files::new(Never), &a, &FakeAround::default()).expect_err("no claims to go by");
    }

    /// Stopped between the file and its row, it'd play as downloaded with nothing there.
    #[test]
    fn a_file_is_no_longer_downloaded_before_it_goes() {
        struct Looks(Pool);
        impl FileRemover for Looks {
            fn remove(&mut self, file: &Doomed) -> Result<(), String> {
                let row = self.0.download(file.track()).expect("reads").expect("still there");
                assert_eq!(row.state, DownloadState::Queued);
                Ok(())
            }
        }
        let (db, server) = (db(), FakeServer::default());
        server.now().playlist("p", "a");
        let luke = Account::new(db.clone(), "main|luke", "main");
        luke.switch_on(&playlist("p")).expect("on");
        sync(&server, "luke", &luke);
        complete_all(&luke);
        let mut files = Files::new(Looks(Pool::new(db, "main")));
        let report = switch_off(&mut files, &luke, "playlist:p", &FakeAround::default()).expect("done");
        assert_eq!(report.deleted, ["a"]);
    }

    #[test]
    fn edits_wait_in_order_and_are_their_owners() {
        let db = db();
        let (luke, sam) = (Edits::new(db.clone(), "main|luke"), Edits::new(db.clone(), "main|sam"));
        let (a, b) = (Edit::Add { song: "a".into() }, Edit::Remove { song: "b".into(), hint: Some(3) });
        luke.add("p", &[a.clone(), b.clone()], 1).expect("adds");
        luke.add("q", &[Edit::Rename { name: "New".into() }], 2).expect("adds");
        sam.add("p", std::slice::from_ref(&a), 3).expect("adds");
        let waiting = luke.all().expect("reads");
        let first = waiting[0].id;
        assert_eq!(waiting.iter().map(|e| &e.edit).collect::<Vec<_>>(), [&a, &b, &Edit::Rename { name: "New".into() }]);
        sam.done(first).expect("not his");
        assert_eq!(luke.all().expect("reads").len(), 3);
        luke.done(first).expect("done");
        // One from a newer Seiðr waits for it.
        db.with(|c| c.execute("UPDATE pending_edit SET type = 'dance' WHERE type = 'rename'", [])).expect("changed");
        assert_eq!(luke.all().expect("reads").len(), 1);
        luke.clear().expect("cleared");
        assert_eq!(count(&db, "pending_edit"), 1);
    }

    #[test]
    fn versions_are_kept_and_dropped_as_androids_are() {
        let db = db();
        let (luke, sam) = (Versions::new(db.clone(), "main|luke"), Versions::new(db, "main|sam"));
        let v = |playlist: &str, songs: &[&str], saved_at| Version {
            id: 0,
            playlist: playlist.into(),
            name: "P".into(),
            songs: songs.iter().map(|s| s.to_string()).collect(),
            saved_at,
            deleted_at: None,
            rules: None,
        };
        for (n, songs) in [&[][..], &["a"], &["a", "b"]].into_iter().enumerate() {
            luke.add(&v("p", songs, n as i64)).expect("adds");
            sam.add(&v("p", songs, n as i64)).expect("adds");
        }
        let q = luke.add(&Version { rules: Some("{}".into()), ..v("q", &[], 0) }).expect("adds");
        let songs = |v: &Versions| v.of("p").expect("reads").into_iter().map(|v| v.songs.len()).collect::<Vec<_>>();
        assert_eq!(songs(&luke), [2, 1, 0]);
        assert_eq!(luke.newest("p").expect("reads").expect("there").songs, ["a", "b"]);
        luke.keep_newest("p", 2).expect("drops");
        assert_eq!((songs(&luke), songs(&sam)), (vec![2, 1], vec![2, 1, 0]));
        // However old, the newest stays.
        luke.drop_older_than(100).expect("drops");
        assert_eq!((songs(&luke), songs(&sam)), (vec![2], vec![2, 1, 0]));
        let playlists = |v: &Versions| {
            let all = v.newest_of_each().expect("reads");
            all.into_iter().map(|(_, playlist, _)| playlist).collect::<HashSet<_>>()
        };
        assert_eq!(playlists(&luke), set("p q"));

        luke.set_deleted(q, Some(50)).expect("marked");
        assert_eq!(luke.deleted().expect("reads")[0].rules.as_deref(), Some("{}"));
        luke.move_to("q", "q2").expect("moved");
        assert!(luke.deleted().expect("reads").is_empty());
        luke.set_deleted(q, Some(50)).expect("marked");
        luke.drop_deleted_before(50).expect("not yet");
        assert_eq!(playlists(&luke), set("p q2"));
        luke.drop_deleted_before(51).expect("drops");
        assert_eq!(playlists(&luke), set("p"));
        luke.clear().expect("cleared");
        assert_eq!((songs(&luke), songs(&sam)), (vec![], vec![2, 1, 0]));
    }

    /// A row or more in every table, as each version of the tables would have had them. A new version adds its own; the
    /// ones before stay as they are.
    const FULL: [&str; 3] = [
        "
        INSERT INTO offline_source VALUES ('main|o''neil', 'playlist:p', 'main', 'playlist', 'p', 'P', 'v1', 1, 5, 'c');
        INSERT INTO claim VALUES ('main|o''neil', 'playlist:p', 'a', 'main');
        INSERT INTO download VALUES
            ('main', 'a', 'done', '/a.flac', 9, 'flac', 9, NULL, 'A', 'B', 'C', 'al', 'ar', 'mf', 71, 6);
        INSERT INTO pending_edit VALUES (7, 'main|o''neil', 'p', 'remove', 'a', 3, NULL, 8);
        INSERT INTO playlist_version VALUES (4, 'main|o''neil', 'p', 'P', 'a', 1, 2, '{}');
    ",
        "
        INSERT INTO offline_source VALUES ('main|o''neil', 'playlist:p', 'main', 'playlist', 'p', 'P', 'v1', 1, 5, 'c');
        INSERT INTO claim VALUES ('main|o''neil', 'playlist:p', 'a', 'main');
        INSERT INTO download VALUES
            ('main', 'a', 'done', '/a.flac', 9, 'flac', 9, NULL, 'A', 'B', 'C', 'al', 'ar', 'mf', 71, 6);
        INSERT INTO pending_edit VALUES (7, 'main|o''neil', 'p', 'remove', 'a', 3, NULL, 8);
        INSERT INTO playlist_version VALUES (4, 'main|o''neil', 'p', 'P', 'a', 1, 2, '{}');
        INSERT INTO held_deletion VALUES ('main|o''neil', 'a', 'P', 1, 'keep', 2);
        INSERT INTO sync_lost VALUES ('main|o''neil', 'b', 3);
        INSERT INTO by_hand VALUES ('main|o''neil', 'playlist:p', 'a', 4);
        INSERT INTO signed_out VALUES ('main|sam');
    ",
        "
        INSERT INTO offline_source VALUES ('main|o''neil', 'playlist:p', 'main', 'playlist', 'p', 'P', 'v1', 1, 5, 'c');
        INSERT INTO claim VALUES ('main|o''neil', 'playlist:p', 'a', 'main');
        INSERT INTO download VALUES
            ('main', 'a', 'done', '/a.flac', 9, 'flac', 9, NULL, 'A', 'B', 'C', 'al', 'ar', 'mf', 71, 6);
        INSERT INTO pending_edit VALUES (7, 'main|o''neil', 'p', 'remove', 'a', 3, NULL, 8, '2');
        INSERT INTO playlist_version VALUES (4, 'main|o''neil', 'p', 'P', 'a', 1, 2, '{}');
        INSERT INTO held_deletion VALUES ('main|o''neil', 'a', 'P', 1, 'keep', 2);
        INSERT INTO sync_lost VALUES ('main|o''neil', 'b', 3);
        INSERT INTO by_hand VALUES ('main|o''neil', 'playlist:p', 'a', 4);
        INSERT INTO signed_out VALUES ('main|sam');
    ",
    ];

    #[test]
    fn every_older_database_opens_with_everything_in_it() {
        for (n, rows) in FULL.iter().enumerate() {
            let dir = tempfile::tempdir().expect("folder");
            let file = dir.path().join("seidr.db");
            crate::db::tests::open_at(&file, crate::db::SYNC_VERSIONS[n])
                .with(|c| c.execute_batch(rows))
                .expect("filled");

            let db = Db::open(&file).expect("opens");
            let a = Account::new(db.clone(), "main|o'neil", "main");
            let s = &a.sources().expect("reads")[0];
            assert_eq!((s.id.as_str(), s.changed.as_deref(), s.last_full_fetch), ("playlist:p", Some("v1"), 5));
            assert_eq!(a.claims("playlist:p").expect("reads"), set("a"));
            let d = &a.downloads().expect("reads")[0];
            assert_eq!((d.path.as_deref(), d.track.duration, d.state), (Some("/a.flac"), 71, DownloadState::Done));
            let e = &Edits::new(db.clone(), "main|o'neil").all().expect("reads")[0];
            assert_eq!((e.id, &e.edit), (7, &Edit::Remove { song: "a".into(), hint: Some(3) }));
            let v = &Versions::new(db.clone(), "main|o'neil").of("p").expect("reads")[0];
            assert_eq!((v.id, v.deleted_at, v.rules.as_deref()), (4, Some(2), Some("{}")));
            // And what it's now made of holds together.
            let ok: String = db.with(|c| c.query_row("PRAGMA integrity_check", [], |r| r.get(0))).expect("checks");
            assert_eq!(ok, "ok");
            assert_eq!(count(&db, "pragma_foreign_key_check"), 0);
        }
        assert_eq!(FULL.len(), crate::db::SYNC_VERSIONS.len(), "a version of the tables with no rows to try");
    }
}
