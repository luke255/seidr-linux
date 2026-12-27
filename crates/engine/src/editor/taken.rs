//! What a change made here takes out of what's downloaded, noted so that a sync lets go of it without asking.
//!
//! **A note names only songs its source no longer has because of that change.** Worse than none is one naming a song that's
//! still there: when the server loses it, it's deleted and nobody's asked. So for a folder it goes by the playlists the
//! folder's made of, not by its own list, which the server works out late. What can't be known isn't noted. Every write that
//! can move songs is made between [`Editor::taking`] and [`Editor::note_taken`].

use std::collections::{BTreeSet, HashMap, HashSet};

use seidr_core::folders::made_of;
use seidr_core::smart::Object;
use seidr_core::sync::SyncStore;
use serde_json::json;

use super::folders::SETTLE;
use super::{Client, Editor, source, whole};
use crate::clock::now_ms;
use crate::sync_store::Account;

type Ids = BTreeSet<String>;

/// What's about to be done to a playlist.
pub(super) enum Change<'a> {
    /// Its songs, before and after.
    Songs {
        was: &'a [String],
        now: &'a [String],
    },
    Rules(&'a Object),
    Deleted,
}

/// To be noted once it's done.
#[derive(Default)]
pub(super) struct Taken {
    from: Vec<From>,
    began: i64,
}

struct From {
    playlist: String,
    songs: Ids,
    /// It has the changed playlist's songs too, and only the server can say what the new rules make those.
    unless_there: bool,
    /// There's a smart one in it, whose songs go by hearts and plays as well.
    ruled: bool,
}

/// How things are while a change is worked out.
struct Look<'a> {
    client: &'a Client,
    account: &'a Account,
    rules: HashMap<String, Option<Object>>,
    /// Each playlist's songs, once asked for. None: they can't be known.
    songs: HashMap<String, Option<Ids>>,
    /// These go by rules, before the change or after it.
    ruled: HashSet<String>,
    /// Hearts and plays from before this have come through.
    since: i64,
}

fn set(songs: &[String]) -> Ids {
    songs.iter().cloned().collect()
}

impl Look<'_> {
    async fn songs(&mut self, playlist: &str) -> Option<Ids> {
        if let Some(known) = self.songs.get(playlist) {
            return known.clone();
        }
        // The server may answer with what a smart one was a few seconds ago.
        let stale = self.ruled.contains(playlist) && !settled(self.account, self.since);
        let found = if stale { None } else { songs_now(self.client, playlist).await };
        self.songs.insert(playlist.to_owned(), found.clone());
        found
    }

    async fn all(&mut self, playlists: impl IntoIterator<Item = &String>) -> Option<Ids> {
        let mut all = Ids::new();
        for playlist in playlists {
            all.extend(self.songs(playlist).await?);
        }
        Some(all)
    }
}

/// No heart or play from here since then.
fn settled(account: &Account, since: i64) -> bool {
    account.facts_moved_at().is_ok_and(|at| at < since)
}

/// None if the server won't say. One that isn't there has none.
async fn songs_now(client: &Client, playlist: &str) -> Option<Ids> {
    match whole(client, playlist).await {
        Ok(songs) => Some(set(songs.songs())),
        Err(e) if e.not_found() => Some(Ids::new()),
        Err(e) => {
            log::info!("what a change takes out can't be known: {e}");
            None
        }
    }
}

impl Editor {
    /// Before `change` is made to `playlist`, with their turn held. What it puts back somewhere isn't noted there any more from
    /// here on: if it never arrives, a sync asks once too often, not once too few.
    pub(super) async fn taking(&self, client: &Client, playlist: &str, change: Change<'_>) -> Taken {
        let Some((account, followed)) = self.p.downloads.playlists_of(client.who()) else { return Taken::default() };
        let seen = self.p.library.pictures_of(client.who());
        let began = now_ms() - i64::try_from(self.p.pace.of(SETTLE).as_millis()).unwrap_or(i64::MAX);
        let mut taken = Taken { from: vec![], began };
        let over: Vec<_> = followed.iter().filter(|f| *f != playlist && seen.may_be_ruled(&source(f))).collect();
        // What it gains, if only its songs change. None: that can't be said.
        let mut gains = None;
        if let Change::Songs { was, now } = change {
            let (was, now) = (set(was), set(now));
            let came: Vec<_> = now.difference(&was).cloned().collect();
            let own = source(playlist);
            forget(&account, Some(&came), |s| s == own);
            let songs: Ids = was.difference(&now).cloned().collect();
            let noted = |f: &&&String| account.by_hand(&source(f)).map_or(true, |n| came.iter().any(|s| n.contains(s)));
            if songs.is_empty() && !over.iter().any(|f| noted(&f)) {
                return taken;
            }
            gains = Some(came);
            if !songs.is_empty() && followed.iter().any(|f| f == playlist) {
                taken.from.push(From { playlist: playlist.into(), songs, unless_there: false, ruled: false });
            }
        }
        let own = matches!(change, Change::Rules(_)) && followed.iter().any(|f| f == playlist);
        if over.is_empty() && !own {
            return taken;
        }
        let all = match client.native() {
            Ok(native) => native.playlists().await.map(|all| all.list),
            Err(e) => Err(e),
        };
        let rules: HashMap<_, _> = match all {
            Ok(all) => all.into_iter().map(|p| (p.id, p.rules)).collect(),
            Err(e) => {
                log::info!("what a change takes out of folders can't be known: {e}");
                forget(&account, gains.as_deref(), |s| {
                    seen.may_be_ruled(s) || (gains.is_none() && s == source(playlist))
                });
                return taken;
            }
        };
        let before = rules.clone();
        let mut ruled: HashSet<_> = rules.iter().filter(|(_, r)| r.is_some()).map(|(id, _)| id.clone()).collect();
        if matches!(change, Change::Rules(_)) {
            ruled.insert(playlist.into());
        }
        let mut look = Look { client, account: &account, rules, songs: HashMap::new(), ruled, since: began };
        let (mut goes, mut new_rules) = (None, false);
        match change {
            Change::Songs { was, now } => {
                goes = Some(set(was));
                look.songs.insert(playlist.into(), Some(set(now)));
            }
            Change::Rules(rules) => {
                if matches!(before.get(playlist), Some(Some(old)) if old == rules) {
                    return taken;
                }
                look.rules.insert(playlist.into(), Some(rules.clone()));
                new_rules = true;
            }
            // Made of nothing.
            Change::Deleted => {
                look.rules.insert(playlist.into(), json!({"any": []}).as_object().cloned());
            }
        }
        for one in over.into_iter().map(String::as_str).chain(own.then_some(playlist)) {
            let (had, has) = (made_of(&before, one), made_of(&look.rules, one));
            let Some(has) = has else {
                forget(&account, gains.as_deref(), |s| s == source(one));
                continue;
            };
            let changes = has.contains(playlist) && had.as_ref().is_some_and(|had| had.contains(playlist));
            if had.as_ref() == Some(&has) && !changes {
                continue;
            }
            if let Some(gains) = gains.as_deref().filter(|_| has.contains(playlist)) {
                forget(&account, Some(gains), |s| s == source(one));
            }
            let came: Vec<_> = has.iter().filter(|p| !had.as_ref().is_some_and(|had| had.contains(*p))).collect();
            let rest: Vec<_> = has.iter().filter(|p| !new_rules || *p != playlist).collect();
            if new_rules && has.contains(playlist) {
                forget(&account, None, |s| s == source(one));
            } else if !came.is_empty() {
                let came = look.all(came).await.map(|all| all.into_iter().collect::<Vec<_>>());
                forget(&account, came.as_deref(), |s| s == source(one));
            }
            let Some(had) = had else { continue };
            let mut songs = Ids::new();
            if changes {
                match (&goes, new_rules) {
                    (Some(was), _) => songs.extend(was.iter().cloned()),
                    (None, true) => match look.songs(playlist).await {
                        Some(was) => songs.extend(was),
                        None => continue,
                    },
                    (None, false) => {}
                }
            }
            let Some(left) = look.all(had.difference(&has)).await else { continue };
            songs.extend(left);
            if songs.is_empty() {
                continue;
            }
            let Some(still) = look.all(rest).await else { continue };
            songs.retain(|s| !still.contains(s));
            let ruled = has.iter().any(|p| look.ruled.contains(p));
            taken.from.push(From {
                playlist: one.into(),
                songs,
                unless_there: new_rules && has.contains(playlist),
                ruled,
            });
        }
        taken
    }

    /// The server has done it. **Not for a write that may not have arrived.**
    pub(super) async fn note_taken(&self, client: &Client, playlist: &str, taken: Taken) {
        if taken.from.iter().all(|f| f.songs.is_empty()) {
            return;
        }
        let Some((account, followed)) = self.p.downloads.playlists_of(client.who()) else { return };
        // Navidrome works a smart one's songs out afresh the first time it's fetched after its rules changed.
        let there = match taken.from.iter().any(|f| f.unless_there) {
            true => songs_now(client, playlist).await,
            false => None,
        };
        let settled = settled(&account, taken.began);
        for from in taken.from {
            let there = match (&there, from.unless_there) {
                (None, true) => continue,
                (Some(there), true) => there.clone(),
                (_, false) => Ids::new(),
            };
            if (from.ruled && !settled) || !followed.contains(&from.playlist) {
                continue;
            }
            let songs: Vec<_> = from.songs.difference(&there).cloned().collect();
            if let Err(e) = account.took_out(&source(&from.playlist), &songs) {
                log::warn!("an edit made here isn't noted: {e}");
            }
        }
    }
}

fn forget(account: &Account, songs: Option<&[String]>, into: impl Fn(&str) -> bool) {
    if songs.is_some_and(<[_]>::is_empty) {
        return;
    }
    if let Err(e) = account.put_in(songs, into) {
        log::error!("what was taken out here may be out of date: {e}");
    }
}
