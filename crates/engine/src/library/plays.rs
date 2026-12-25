//! When each playlist was last played, for Home's order. The server keeps no such thing, so each device notes its own, and
//! settings sync brings them together.

use std::collections::HashMap;
use std::sync::Arc;

use rusqlite::{Transaction, params};
use seidr_core::server::AccountId;
use tokio::sync::watch;

use crate::clock::now_ms;
use crate::db::Db;
use crate::session::{InUse, Who};

/// A visitor's plays are nobody's here.
fn user_key(who: &Who) -> String {
    who.id().map(AccountId::id).unwrap_or_default()
}

/// Playlist ids, or a built-in one's key, to when (ms since 1970).
pub type LastPlayed = HashMap<String, i64>;

/// The newest time wins.
pub(crate) fn note_play(tx: &Transaction<'_>, user: &str, playlist: &str, at: i64) -> rusqlite::Result<()> {
    let sql = "INSERT INTO playlist_play VALUES (?, ?, ?)
               ON CONFLICT DO UPDATE SET at = excluded.at WHERE excluded.at > at";
    tx.prepare_cached(sql)?.execute(params![user, playlist, at]).map(|_| ())
}

pub struct Plays {
    db: Db,
    in_use: watch::Receiver<InUse>,
    now: watch::Sender<Arc<LastPlayed>>,
}

impl Plays {
    pub(crate) fn new(db: Db, in_use: watch::Receiver<InUse>) -> Plays {
        Plays { db, in_use, now: watch::Sender::default() }
    }

    /// Those of whoever's in use.
    pub fn watch(&self) -> watch::Receiver<Arc<LastPlayed>> {
        self.now.subscribe()
    }

    pub fn of(&self, who: &Who) -> LastPlayed {
        let read = self.db.with(|c| {
            let mut found = c.prepare_cached("SELECT playlist, at FROM playlist_play WHERE user = ?")?;
            found.query_map([user_key(who)], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
        });
        read.unwrap_or_else(|e| {
            log::warn!("can't read what was played: {e}");
            LastPlayed::new()
        })
    }

    /// One was just played (from its page, or a song in it), made, or copied here.
    pub fn record(&self, playlist: &str) {
        let who = self.in_use.borrow().now().cloned();
        if let Some(who) = who {
            self.take(&who, &[(playlist.to_owned(), now_ms())].into());
        }
    }

    /// What `who` played, here or on another device. The newest time wins.
    pub fn take(&self, who: &Who, plays: &LastPlayed) {
        let user = user_key(who);
        let done = self.db.with(|c| {
            let tx = c.transaction()?;
            for (playlist, at) in plays {
                note_play(&tx, &user, playlist, *at)?;
            }
            tx.commit()
        });
        if let Err(e) = done {
            log::warn!("can't note what was played: {e}");
        }
        self.look();
    }

    /// Somebody else is in use, or something was noted.
    pub(crate) fn look(&self) {
        let who = self.in_use.borrow().now().cloned();
        super::set(&self.now, Arc::new(who.map(|w| self.of(&w)).unwrap_or_default()));
    }
}
