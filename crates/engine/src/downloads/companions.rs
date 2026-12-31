//! What a downloaded song needs besides its file to be whole with no server: its cover, kept beside the music, and its
//! lyrics, kept as the server's last reply, which is where they're looked for. Android's `Companions`.
//!
//! For whoever's in use. The rest of the server's are filled in when their owner's next here, and nothing here deletes
//! a cover any of them needs.

use std::collections::{BTreeSet, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use seidr_core::cover_id::album_of;
use seidr_core::folders::Tree;
use seidr_core::server::{Call, Error};
use seidr_core::sync::{Download, DownloadState, PoolStore, Source, SyncStore};

use super::Downloads;
use crate::lock;
use crate::server::Client;
use crate::sync_store::{self, Account, Pool};

/// One small request each: a big library takes a few runs.
const LYRICS: usize = 1000;
const SIZE: u32 = 600;

/// What there's no use asking for again while Seiðr runs.
#[derive(Default)]
pub(super) struct Asked {
    /// The server can't do lyrics.
    no_lyrics: AtomicBool,
    /// Covers it hasn't got, by server.
    no_cover: Mutex<HashSet<(String, String)>>,
}

/// A playlist in one of `folders` may show the folder's.
fn covers<'a>(rows: impl IntoIterator<Item = &'a Download>, sources: &[Source], folders: &Tree) -> BTreeSet<String> {
    let of_song =
        |d: &Download| [d.track.cover_art.clone(), album_of(d.track.cover_art.as_deref(), d.track.album_id.as_deref())];
    let songs = rows.into_iter().flat_map(of_song).flatten();
    let lists = sources.iter().filter(|s| s.enabled).flat_map(|s| [s.cover_art.clone(), folders.picture(&s.server_id)]);
    songs.chain(lists.flatten()).collect()
}

fn lyrics_missing(client: &Client, d: &Download) -> bool {
    !client.has_kept(&Call::lyrics_by_song(&d.track.id))
        && !client.has_kept(&Call::lyrics(&d.track.artist, &d.track.title))
}

impl Downloads {
    /// For one that has just landed.
    pub(super) async fn fill_for(&self, client: &Arc<Client>, row: &Download) {
        let filled = async {
            for id in covers([row], &[], &Tree::default()) {
                self.fill_cover(client, &id).await?;
            }
            self.fill_lyrics(client, row).await.map(drop)
        };
        if let Err(e) = filled.await {
            log::info!("{}: no cover or lyrics yet: {e}", row.track.id);
        }
    }

    /// For all of them that lack something. Stops quietly when the server's out of reach, or somebody else is in use.
    pub(super) async fn fill(&self) {
        let Some(who) = self.p.in_use.borrow().account.clone() else { return };
        let Some(id) = who.id() else { return };
        if !self.p.status.online() {
            return;
        }
        let account = Account::new(self.p.db.clone(), &id.id(), id.pool());
        let client = self.p.clients.of(&who);
        let (Ok(rows), Ok(sources)) = (account.downloads(), account.sources()) else { return };
        let mine: HashSet<String> = sources.iter().flat_map(|s| account.claims(&s.id).unwrap_or_default()).collect();
        let done = |d: &&Download| d.state == DownloadState::Done && mine.contains(&d.track.id);
        let rows: Vec<&Download> = rows.iter().filter(done).collect();
        let still = || self.p.in_use.borrow().account.as_ref() == Some(&who) && self.may();
        let folders = self.p.library.folders().borrow().clone();
        let all = async {
            for cover in covers(rows.iter().copied(), &sources, &folders) {
                if !still() {
                    return Ok(());
                }
                self.fill_cover(&client, &cover).await?;
            }
            let mut asked = 0;
            for row in rows {
                if !still() || asked == LYRICS {
                    return Ok(());
                }
                asked += usize::from(self.fill_lyrics(&client, row).await?);
            }
            Ok::<_, Error>(())
        };
        if let Err(e) = all.await {
            log::info!("the rest of the covers and lyrics wait: {e}");
        }
        self.prune_covers(id.pool());
    }

    /// Deletes covers nothing of anybody's on `pool` uses. Those of songs still to come stay.
    pub(super) fn prune_covers(&self, pool: &str) {
        let rows = Pool::new(self.p.db.clone(), pool).downloads();
        let sources = sync_store::sources_of(&self.p.db, pool);
        // If it can't be told what's wanted, all of it is.
        if let (Ok(rows), Ok(sources)) = (rows, sources) {
            let keep: Vec<_> = covers(&rows, &sources, &self.p.library.folders().borrow()).into_iter().collect();
            self.folders.prune_covers(pool, &keep);
        }
    }

    /// An error only if nobody answers.
    async fn fill_cover(&self, client: &Arc<Client>, id: &str) -> Result<(), Error> {
        let Some(pool) = client.who().id().map(|a| a.pool().to_owned()) else { return Ok(()) };
        let key = (pool.clone(), id.to_owned());
        if !self.folders.cover_due(&pool, id) || lock(&self.companions.no_cover).contains(&key) {
            return Ok(());
        }
        match client.picture(id, SIZE).await {
            Ok(picture) => {
                let (folders, id) = (self.folders.clone(), id.to_owned());
                let saved = self.p.work.blocking(move || folders.save_cover(&pool, &id, &picture)).await;
                if let Err(e) = saved {
                    log::warn!("a cover not saved: {e}");
                }
                Ok(())
            }
            Err(e) if e.out_of_reach() => Err(e),
            Err(_) => {
                self.folders.cover_refused(&pool, id);
                lock(&self.companions.no_cover).insert(key);
                Ok(())
            }
        }
    }

    /// True if it asked.
    async fn fill_lyrics(&self, client: &Arc<Client>, row: &Download) -> Result<bool, Error> {
        let t = &row.track;
        if self.companions.no_lyrics.load(Ordering::Relaxed) || !lyrics_missing(client, row) {
            return Ok(false);
        }
        match client.lyrics(&t.id, &t.artist, &t.title, true).await {
            // It answered, and not with lyrics: no use asking about every song.
            Err(Error::Refused { .. } | Error::Http(_)) => self.companions.no_lyrics.store(true, Ordering::Relaxed),
            Err(e) => return Err(e),
            Ok(_) => {}
        }
        Ok(true)
    }
}
