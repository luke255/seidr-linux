//! What the window shows of downloads, read from the tables again whenever they change.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use rusqlite::params;
use seidr_core::downloads::{Batch, Batches};
use seidr_core::server::AccountId;
use seidr_core::sync::{Download, DownloadState, Held, PoolStore, Source, SyncStore};

use crate::db::Db;
use crate::sync_store::{Account, Edits};

/// Something that's switched on, and how much of it's here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub source: Source,
    /// 0 until it's been looked at for the first time.
    pub songs: usize,
    pub done: usize,
    pub bytes: u64,
}

/// A song that's here or on its way, whoever wanted it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Here {
    pub state: DownloadState,
    pub album: Option<String>,
    pub artist: Option<String>,
}

/// Somebody else's downloads on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Other {
    /// Their account's id, `<server>|<name>`.
    pub owner: String,
    pub songs: usize,
    pub bytes: u64,
}

/// Why nothing's coming, though something waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stuck {
    /// So many bytes have to go first.
    Full(u64),
    /// The disk with the user's folder isn't there.
    NoFolder,
    /// The connection's paid for by the byte.
    Metered,
}

/// All of it for whoever's in use, at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub who: Option<AccountId>,
    /// Every song from this server, by id.
    pub songs: Arc<HashMap<String, Here>>,
    /// What they switched on themselves.
    pub sources: Arc<Vec<Line>>,
    /// Theirs that are finished, and their size.
    pub done: usize,
    pub bytes: u64,
    pub queued: usize,
    pub failed: usize,
    /// Up to two different ones.
    pub reasons: Vec<String>,
    pub batch: Option<Batch>,
    /// The title and artist of the one that's coming, or came last.
    pub coming: Option<(String, String)>,
    /// Playlist edits the server hasn't had.
    pub edits: usize,
    pub held: Option<Held>,
    pub others: Vec<Other>,
    pub stuck: Option<Stuck>,
    /// The songs are on their way to another folder.
    pub moving: bool,
}

impl Shown {
    pub fn source(&self, id: &str) -> Option<&Line> {
        self.sources.iter().find(|l| l.source.id == id)
    }

    pub fn is_here(&self, song: &str) -> bool {
        self.songs.get(song).is_some_and(|h| h.state == DownloadState::Done)
    }

    /// Whether all of `songs` are here, whatever brought them.
    pub fn has_all<'a>(&self, songs: impl IntoIterator<Item = &'a String>) -> bool {
        let mut songs = songs.into_iter().peekable();
        songs.peek().is_some() && songs.all(|s| self.is_here(s))
    }
}

/// What it has to remember from one look to the next.
#[derive(Default)]
pub(super) struct Reader {
    who: Option<AccountId>,
    batches: Batches,
    coming: Option<(String, String)>,
}

impl Reader {
    /// Reads all of it for `who`. Slow enough for a thread of its own.
    /// What isn't `approved` is a kid's no more, and on its way out: it doesn't show.
    pub fn read(
        &mut self,
        db: &Db,
        who: Option<&AccountId>,
        approved: impl Fn(&str) -> bool,
        stuck: Option<Stuck>,
    ) -> Shown {
        if self.who.as_ref() != who {
            *self = Reader { who: who.cloned(), ..Reader::default() };
        }
        let Some(who) = who else { return Shown::default() };
        self.of(db, who, approved, stuck).unwrap_or_else(|e| {
            log::error!("downloads can't be read: {e}");
            Shown { who: Some(who.clone()), ..Shown::default() }
        })
    }

    fn of(
        &mut self,
        db: &Db,
        who: &AccountId,
        approved: impl Fn(&str) -> bool,
        stuck: Option<Stuck>,
    ) -> Result<Shown, Box<dyn std::error::Error>> {
        let owner = who.id();
        let account = Account::new(db.clone(), &owner, who.pool());
        let rows = account.downloads()?;
        let mine = db.with(|c| {
            let mut s = c.prepare_cached("SELECT DISTINCT track_id FROM claim WHERE owner = ?")?;
            s.query_map([&owner], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<HashSet<_>>>()
        })?;
        // Only their own: a card that shows somebody else's coming would be empty.
        let is_mine = |d: &&Download| mine.contains(&d.track.id) && approved(&d.track.id);
        let mine: HashMap<&str, &Download> = rows.iter().filter(is_mine).map(|d| (d.track.id.as_str(), d)).collect();
        let is = |state| mine.values().filter(move |d| d.state == state);
        if let Some(d) = is(DownloadState::Downloading).next() {
            self.coming = Some((d.track.title.clone(), d.track.artist.clone()));
        }
        let batch = self.batches.look(&mine);
        if batch.is_none() {
            self.coming = None;
        }
        let reasons: BTreeSet<_> = is(DownloadState::Failed).filter_map(|d| d.error.clone()).collect();
        let size = |d: &Download| u64::try_from(d.track.size).unwrap_or(0);
        Ok(Shown {
            who: Some(who.clone()),
            sources: Arc::new(lines(db, &account, &owner)?),
            done: is(DownloadState::Done).count(),
            bytes: is(DownloadState::Done).map(|d| size(d)).sum(),
            queued: is(DownloadState::Queued).count(),
            failed: is(DownloadState::Failed).count(),
            reasons: reasons.into_iter().take(2).collect(),
            stuck: stuck.filter(|_| batch.is_some()),
            moving: false,
            batch,
            coming: self.coming.clone(),
            edits: Edits::new(db.clone(), &owner).count()?,
            held: account.held()?,
            others: others(db, &owner)?,
            songs: Arc::new(
                rows.into_iter()
                    .map(|d| (d.track.id, Here { state: d.state, album: d.track.album_id, artist: d.track.artist_id }))
                    .collect(),
            ),
        })
    }
}

fn number(r: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<u64> {
    Ok(u64::try_from(r.get::<_, Option<i64>>(at)?.unwrap_or(0)).unwrap_or(0))
}

fn lines(db: &Db, account: &Account, owner: &str) -> Result<Vec<Line>, Box<dyn std::error::Error>> {
    let sql = "SELECT c.source_id, COUNT(*), SUM(d.state = 'done'), SUM(CASE d.state WHEN 'done' THEN d.size END)
        FROM claim c LEFT JOIN download d ON d.pool = c.pool AND d.track_id = c.track_id
        WHERE c.owner = ? GROUP BY c.source_id";
    let counts: HashMap<String, [u64; 3]> = db.with(|c| {
        let mut s = c.prepare_cached(sql)?;
        s.query_map([owner], |r| Ok((r.get(0)?, [number(r, 1)?, number(r, 2)?, number(r, 3)?])))?.collect()
    })?;
    let line = |source: Source| {
        let [songs, done, bytes] = counts.get(&source.id).copied().unwrap_or_default();
        Line { source, songs: songs as usize, done: done as usize, bytes }
    };
    Ok(account.sources()?.into_iter().map(line).collect())
}

/// A song two people want counts for each, though it's here once.
fn others(db: &Db, owner: &str) -> rusqlite::Result<Vec<Other>> {
    let sql = "SELECT owner, COUNT(*), SUM(size) FROM
        (SELECT DISTINCT c.owner, c.pool, c.track_id, d.size FROM claim c
         JOIN download d ON d.pool = c.pool AND d.track_id = c.track_id WHERE d.state = 'done' AND c.owner <> ?)
        GROUP BY owner ORDER BY owner";
    db.with(|c| {
        let mut s = c.prepare_cached(sql)?;
        let read =
            |r: &rusqlite::Row<'_>| Ok(Other { owner: r.get(0)?, songs: number(r, 1)? as usize, bytes: number(r, 2)? });
        s.query_map(params![owner], read)?.collect()
    })
}
