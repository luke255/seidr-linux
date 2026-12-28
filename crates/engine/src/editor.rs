//! Playlist edits. **Every write to a playlist goes through here**, as whoever made it, even if somebody else is in use
//! before it's done.
//!
//! What's added, taken out or renamed is written down first, then put to the playlist as the server has it at that moment,
//! and crossed out once the server has it or has turned it down. So whatever goes wrong in between, quitting included, it's
//! still there for the next sync, which sends what waits, in order. A write can arrive although its answer didn't: how the
//! playlist was just before is kept with the edit, and compared before it's sent again.
//!
//! Everything else needs the server there and then, and never waits. The app keeps no version of its own: afterwards the
//! playlist and the listing are fetched again, and a downloaded one follows.

mod folders;
mod smart;
mod taken;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use seidr_core::names::is_hidden;
use seidr_core::server::model::Playlist;
use seidr_core::server::{AccountId, Error, PlaylistChange, Why};
use seidr_core::sync::SourceType;
use seidr_core::sync::edits::{self, Edit, Whole};
use serde_json::{Map, Value};
use tokio::sync::oneshot;

use crate::accounts::Theirs;
use crate::bus::{Bus, Hook, SyncAsk};
use crate::clock::now_ms;
use crate::db::Db;
use crate::downloads::Downloads;
use crate::history::History;
use crate::library::{Library, Plays};
use crate::listing::Listing;
use crate::server::{Client, Clients, Fresh};
use crate::session::Who;
use crate::status::ServerStatus;
use crate::sync_server::fetched;
use crate::sync_store::{Edits, PendingEdit};
use crate::{Boxed, Pace, Worker, lock};

pub use folders::Place;
pub use smart::{Rules, Saved};
use taken::{Busy, Change, Takes};

/// The server's asked again before an edit that waited is thrown away.
const SURE: Duration = Duration::from_secs(1);
/// Longer than this to say whether a song's there already, and what was last seen will do.
const LOOK: Duration = Duration::from_secs(3);

/// What came of an edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Applied,
    /// The server's out of reach: it's sent at the next sync.
    Queued,
    /// The playlist isn't what the user was looking at any more. Nothing was written.
    Conflict,
    Failed(Error),
}

/// A playlist that was deleted, to make again.
#[derive(Clone, Debug, PartialEq)]
pub struct Deleted {
    pub id: String,
    /// Its own, without its folder's.
    pub name: String,
    pub songs: Vec<String>,
    pub shared: bool,
    /// A smart one's, which make its songs.
    pub rules: Option<Map<String, Value>>,
    /// The folder it was in.
    pub place: Place,
}

pub(crate) struct Parts {
    pub db: Db,
    pub clients: Arc<Clients>,
    pub listing: Arc<Listing>,
    pub library: Arc<Library>,
    pub plays: Arc<Plays>,
    pub history: Arc<History>,
    pub downloads: Arc<Downloads>,
    pub status: Arc<ServerStatus>,
    pub bus: Arc<Bus>,
    pub work: Worker,
    pub pace: Pace,
}

pub struct Editor {
    p: Parts,
    /// One edit at a time for each account: positions hold only until the next.
    turns: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Signed out while something of theirs may still be on its way: it isn't kept.
    gone: Mutex<HashSet<String>>,
    unsettled: Mutex<folders::Unsettled>,
    takes: Arc<Takes>,
}

/// Why an edit didn't go through.
enum Trouble {
    /// Nothing was sent: the playlist as it is now couldn't be had.
    Reading(Error),
    Writing(Error),
}

impl Trouble {
    fn error(self) -> Error {
        let (Trouble::Reading(e) | Trouble::Writing(e)) = self;
        e
    }

    /// The server's own no to this edit, which it'd only say again. Anything about the login isn't, except where that
    /// login has just been shown the playlist: then it's this it may not do.
    fn is_no(&self) -> bool {
        match self {
            Trouble::Reading(e) => e.not_found(),
            Trouble::Writing(e) => e.refused_for_good() || matches!(e, Error::Refused { code: 50, .. }),
        }
    }
}

fn source(playlist: &str) -> String {
    SourceType::Playlist.source_id(playlist)
}

/// The login's to put right, or the server's to come back: the same would happen to every other edit.
fn stops_all(e: &Error) -> bool {
    e.out_of_reach() || matches!(e, Error::NotSignedIn | Error::Refused { code: 40..=50, .. })
}

impl Editor {
    pub(crate) fn new(p: Parts) -> Arc<Editor> {
        let (turns, gone, takes) = (Mutex::default(), Mutex::default(), Takes::new(&p));
        let editor = Arc::new(Editor { p, turns, gone, unsettled: Mutex::default(), takes });
        editor.p.bus.hook(Arc::new(Before(Arc::downgrade(&editor))));
        editor.p.work.spawn(folders::follow(Arc::downgrade(&editor), editor.p.bus.edits())).detach();
        editor
    }

    // -- what can wait

    /// Puts them on the end.
    pub async fn add(self: &Arc<Self>, playlist: &str, songs: &[String]) -> Outcome {
        let edits = songs.iter().map(|song| Edit::Add { song: song.clone() }).collect();
        self.make(playlist, edits).await.0
    }

    /// Takes one copy of `song` out: the one at `at`, where the user saw it, or the nearest. With it, what was there just
    /// before, for [`Self::undo_remove`]; none if there's nothing to undo.
    pub async fn remove(self: &Arc<Self>, playlist: &str, song: &str, at: usize) -> (Outcome, Option<Vec<String>>) {
        let (outcome, before) =
            self.make(playlist, vec![Edit::Remove { song: song.into(), hint: i64::try_from(at).ok() }]).await;
        (outcome, before.filter(|b| b.iter().any(|s| s == song)))
    }

    /// `name` with nothing round it, and not blank: its own, without its folder's. Everything in a folder is renamed with
    /// it, which needs the server.
    pub async fn rename(self: &Arc<Self>, playlist: &str, name: &str) -> Outcome {
        let tree = self.p.library.folders().borrow().clone();
        if tree.is_folder(playlist) {
            return self.rename_folder(playlist, name.trim()).await;
        }
        let name = tree.prefix_in(tree.parent(playlist)) + name.trim();
        self.make(playlist, vec![Edit::Rename { name }]).await.0
    }

    // -- what needs the server

    /// The last copy of each comes off again.
    pub async fn undo_add(self: &Arc<Self>, playlist: &str, songs: Vec<String>) -> Outcome {
        self.now(playlist, async move |me, client, id| {
            let had = whole(&client, &id).await?;
            let remove = edits::undo_add(&had, &songs);
            if remove.is_empty() {
                return Ok(Outcome::Applied);
            }
            let left = without(had.songs(), &remove);
            let taking = me.takes.begin(&client, &id, Change::songs(had.songs(), &left));
            client.strict.update_playlist(&id, &PlaylistChange { remove, ..PlaylistChange::default() }).await?;
            taking.done();
            Ok(Outcome::Applied)
        })
        .await
    }

    /// `song` goes back, where it was if the playlist has just what it had `before`, and otherwise on the end.
    pub async fn undo_remove(self: &Arc<Self>, playlist: &str, song: String, before: Vec<String>) -> Outcome {
        self.now(playlist, async move |me, client, id| {
            let add = PlaylistChange { add: vec![song], ..PlaylistChange::default() };
            let taking = me.takes.begin(&client, &id, Change::songs(&[], &add.add));
            client.strict.update_playlist(&id, &add).await?;
            taking.done();
            if let Some(order) = edits::undo_remove(&whole(&client, &id).await?, before) {
                client.strict.replace_songs(&id, &order).await?;
            }
            Ok(Outcome::Applied)
        })
        .await
    }

    /// Only if the playlist is still exactly what was `seen`: there's no moving a song, so the whole list is sent.
    pub async fn reorder(self: &Arc<Self>, playlist: &str, seen: Vec<String>, wanted: Vec<String>) -> Outcome {
        self.now(playlist, async move |_, client, id| {
            let now = whole(&client, &id).await?;
            // A try before this one got there after all.
            if now.songs() == wanted {
                return Ok(Outcome::Applied);
            }
            let Some(order) = edits::reorder(&now, &seen, wanted) else { return Ok(Outcome::Conflict) };
            client.strict.replace_songs(&id, &order).await?;
            Ok(Outcome::Applied)
        })
        .await
    }

    /// With everybody on the server, or not. A folder, with everything in it.
    pub async fn share(self: &Arc<Self>, playlist: &str, on: bool) -> Outcome {
        if self.p.library.folders().borrow().is_folder(playlist) {
            return self.share_folder(playlist, on).await;
        }
        self.now(playlist, async move |me, client, id| {
            let public = PlaylistChange { public: Some(on), ..PlaylistChange::default() };
            client.strict.update_playlist(&id, &public).await?;
            me.ring(&client).await;
            Ok(Outcome::Applied)
        })
        .await
    }

    /// A new one with these in it, for nobody else to see. Its id.
    pub async fn create(self: &Arc<Self>, name: &str, songs: Vec<String>) -> Result<String, Error> {
        let (client, name) = (self.client()?, name.trim().to_owned());
        self.see_through(async move |me| me.make_new(&client, &name, &songs).await).await
    }

    /// A copy of one's own, as the playlist is now. Whatever's done to either, the other stays as it is.
    pub async fn copy(self: &Arc<Self>, playlist: &str, name: &str) -> Result<String, Error> {
        let (client, id, name) = (self.client()?, playlist.to_owned(), name.to_owned());
        self.see_through(async move |me| {
            let songs = whole(&client, &id).await?;
            me.make_new(&client, &name, songs.songs()).await
        })
        .await
    }

    /// Gone from the server, and its downloads with it. The folder it was in goes too if that leaves it with nothing. Not for
    /// a folder: [`Self::delete_folder`]. With what [`Self::undelete`] needs, unless it had gone already.
    pub async fn delete(self: &Arc<Self>, playlist: &str) -> Result<Option<Deleted>, Error> {
        let (client, id) = (self.client()?, playlist.to_owned());
        self.see_through(async move |me| {
            let _one = me.turn(&client).await;
            // What waits for it is part of what Undo brings back.
            if let Err(e) = me.send_waiting(&client, Some((&id, None))).await
                && stops_all(&e)
            {
                return Err(e);
            }
            let tree = me.p.library.folders().borrow().clone();
            let place = Place::of(&tree, &id);
            let deleted = match client.strict.playlist(&id).await {
                Ok(p) => {
                    let p = p.into_inner();
                    let rules = if p.readonly { rules(&client, &id).await? } else { None };
                    me.note(&client, &p, rules.as_ref());
                    let name = tree.short_of(&id, &p.name);
                    let songs: Vec<_> = p.entry.into_iter().map(|s| s.id).collect();
                    Some(Deleted { id: id.clone(), name, songs, shared: p.public, rules, place })
                }
                Err(e) if e.not_found() => None,
                Err(e) => return Err(e),
            };
            if deleted.is_some() {
                let had = deleted.as_ref().map(|d| d.songs.iter().cloned().collect());
                let rules = deleted.as_ref().map(|d| d.rules.clone());
                me.off_the_server(&client, &id, Change::Deleted { rules, songs: had }).await?;
            } else {
                me.is_gone(&client, &id);
            }
            me.leave_folders(&client, &tree, &id).await;
            me.ring(&client).await;
            me.afterwards(&client, [id].into());
            Ok(deleted)
        })
        .await
    }

    /// Made again: a new one, with the name, songs, sharing and folder it had, and its earlier versions. Its id.
    pub async fn undelete(self: &Arc<Self>, it: Deleted) -> Result<String, Error> {
        let client = self.client()?;
        self.see_through(async move |me| {
            let id = if let Some(rules) = it.rules {
                let id = me.make_smart(&client, &it.name, rules, "", it.shared).await?;
                me.came(&client, &id);
                id
            } else {
                let id = me.make_new(&client, &it.name, &it.songs).await?;
                if it.shared {
                    let public = PlaylistChange { public: Some(true), ..PlaylistChange::default() };
                    match client.strict.update_playlist(&id, &public).await {
                        Ok(()) => me.ring(&client).await,
                        Err(e) => log::warn!("a restored playlist isn't shared: {e}"),
                    }
                    me.afterwards(&client, [id.clone()].into());
                }
                id
            };
            me.p.history.restored(client.who(), &it.id, &id);
            me.put_back(&client, &id, it.place).await;
            Ok(id)
        })
        .await
    }

    /// Whether `song` is in the playlist: as the server says, if it does so soon, or as last seen. False if neither knows.
    pub async fn has(&self, playlist: &str, song: &str) -> bool {
        let Ok(client) = self.client() else { return false };
        match tokio::time::timeout(self.p.pace.limit(LOOK), client.strict.playlist(playlist)).await {
            Ok(Ok(p)) => p.entry.iter().any(|s| s.id == song),
            _ => {
                let seen = self.p.library.playlist_songs().borrow().clone();
                seen.get(playlist).is_some_and(|ids| ids.iter().any(|id| id == song))
            }
        }
    }

    // -- how

    /// How one of theirs is, before something's done to it.
    fn note(&self, client: &Client, p: &Playlist, rules: Option<&Map<String, Value>>) {
        if !p.owned_by(&client.who().login.username) {
            return;
        }
        match rules {
            Some(rules) => self.p.history.seen_rules(client.who(), &p.id, &p.name, rules),
            None => self.p.history.seen(client.who(), p),
        }
    }

    async fn off_the_server(&self, client: &Arc<Client>, playlist: &str, change: Change) -> Result<(), Error> {
        let taking = self.takes.begin(client, playlist, change);
        match client.strict.delete_playlist(playlist).await {
            Ok(()) => taking.done(),
            Err(e) if e.not_found() => {}
            Err(e) => return Err(e),
        }
        self.is_gone(client, playlist);
        Ok(())
    }

    /// Nothing here is still about it, except its history.
    fn is_gone(&self, client: &Client, playlist: &str) {
        if let Some(edits) = self.edits(client)
            && let Err(e) = edits.forget(playlist)
        {
            log::warn!("a deleted playlist's edits still wait: {e}");
        }
        self.p.history.gone(client.who(), playlist);
        self.p.downloads.deleted(client.who(), &source(playlist));
    }

    /// Whoever's in use, if they may change anything. An edit is theirs from here on.
    fn client(&self) -> Result<Arc<Client>, Error> {
        let client = self.p.clients.now()?;
        if client.who().login.guest || client.who().id().is_none() { Err(Error::ReadOnly) } else { Ok(client) }
    }

    fn edits(&self, client: &Client) -> Option<Edits> {
        Some(Edits::new(self.p.db.clone(), &client.who().id()?.id()))
    }

    /// Once it's this edit's turn, and till what it gives goes.
    async fn turn(&self, client: &Arc<Client>) -> (Busy, tokio::sync::OwnedMutexGuard<()>) {
        let owner = client.who().id().map(AccountId::id).unwrap_or_default();
        let turn = lock(&self.turns).entry(owner).or_default().clone();
        let one = turn.lock_owned().await;
        (self.takes.busy(client), one)
    }

    /// Does all of `work`, even if whoever asked stops waiting: a page that's closed, a sync that's cut short.
    async fn see_through<T: Send + 'static, F: Future<Output = Result<T, Error>> + Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce(Arc<Self>) -> F,
    ) -> Result<T, Error> {
        let (tell, told) = oneshot::channel();
        let work = work(self.clone());
        self.p.work.spawn(async move { _ = tell.send(work.await) }).detach();
        told.await.unwrap_or(Err(Error::NotSignedIn))
    }

    /// Something done to a playlist here and now, after whatever waits for it.
    async fn now<F: Future<Output = Result<Outcome, Error>> + Send + 'static>(
        self: &Arc<Self>,
        playlist: &str,
        work: impl FnOnce(Arc<Self>, Arc<Client>, String) -> F + Send + 'static,
    ) -> Outcome {
        let (client, id) = match self.client() {
            Ok(client) => (client, playlist.to_owned()),
            Err(e) => return Outcome::Failed(e),
        };
        let done = self.see_through(async move |me| {
            let _one = me.turn(&client).await;
            me.send_waiting(&client, Some((&id, None))).await?;
            let outcome = work(me.clone(), client.clone(), id.clone()).await?;
            me.afterwards(&client, [id].into());
            Ok(outcome)
        });
        done.await.unwrap_or_else(Outcome::Failed)
    }

    /// Writes `edits` down and sends them, or leaves them to wait. With the songs from just before.
    async fn make(self: &Arc<Self>, playlist: &str, edits: Vec<Edit>) -> (Outcome, Option<Vec<String>>) {
        let client = match self.client() {
            Ok(client) => client,
            Err(e) => return (Outcome::Failed(e), None),
        };
        let id = playlist.to_owned();
        let done = self.see_through(async move |me| Ok(me.write_down_and_send(&client, &id, edits).await)).await;
        done.unwrap_or_else(|e| (Outcome::Failed(e), None))
    }

    async fn write_down_and_send(
        &self,
        client: &Arc<Client>,
        playlist: &str,
        edits: Vec<Edit>,
    ) -> (Outcome, Option<Vec<String>>) {
        let Some(store) = self.edits(client) else { return (Outcome::Failed(Error::ReadOnly), None) };
        let ids = match write_down(&store, playlist, &edits) {
            Ok(ids) => ids,
            Err(e) => return (Outcome::Failed(e), None),
        };
        if !self.p.status.online() {
            return (self.waits(client), None);
        }
        let _one = self.turn(client).await;
        let (outcome, before) = self.send_written(client, playlist, &ids).await;
        if outcome == Outcome::Applied && before.is_some() {
            if edits.iter().any(|e| matches!(e, Edit::Rename { .. })) {
                self.ring(client).await;
            }
            self.afterwards(client, [playlist.to_owned()].into());
        }
        (outcome, before)
    }

    /// Sends what's written down under `ids`, after whatever waits for the same playlist. Hold their turn.
    async fn send_written(&self, client: &Arc<Client>, playlist: &str, ids: &[i64]) -> (Outcome, Option<Vec<String>>) {
        let Some(store) = self.edits(client) else { return (Outcome::Failed(Error::ReadOnly), None) };
        if self.send_waiting(client, Some((playlist, ids.first().copied()))).await.is_err() {
            return (self.waits(client), None);
        }
        // A sync that had its turn first may have sent it.
        let rows: Vec<_> = store.all().unwrap_or_default().into_iter().filter(|r| ids.contains(&r.id)).collect();
        if rows.is_empty() {
            return (Outcome::Applied, None);
        }
        let sent = self.send(client, playlist, &rows).await;
        if matches!(&sent, Err(Trouble::Reading(e) | Trouble::Writing(e)) if e.out_of_reach()) {
            return (self.waits(client), None);
        }
        self.cross_out(client, &rows);
        match sent {
            Ok(before) => (Outcome::Applied, Some(before)),
            Err(e) => {
                let e = e.error();
                if e.maybe_done() {
                    // The page says how it turned out.
                    self.afterwards(client, [playlist.to_owned()].into());
                }
                (Outcome::Failed(e), None)
            }
        }
    }

    fn waits(&self, client: &Client) -> Outcome {
        self.p.downloads.edits_changed();
        if lock(&self.gone).contains(&client.who().id().map(AccountId::id).unwrap_or_default())
            && let Some(edits) = self.edits(client)
        {
            _ = edits.clear();
        } else if self.p.status.online() {
            // It came back meanwhile, so nothing else would ask.
            self.p.bus.sync(SyncAsk::These(BTreeSet::new()));
        }
        Outcome::Queued
    }

    fn cross_out(&self, client: &Client, rows: &[PendingEdit]) {
        let Some(edits) = self.edits(client) else { return };
        for row in rows {
            if let Err(e) = edits.done(row.id) {
                log::error!("an edit that was sent can't be crossed out: {e}");
            }
        }
        self.p.downloads.edits_changed();
    }

    /// Puts `rows`, all of one playlist, to it as it is now, in one call. Gives the songs from just before.
    async fn send(&self, client: &Arc<Client>, playlist: &str, rows: &[PendingEdit]) -> Result<Vec<String>, Trouble> {
        let Some(edits) = self.edits(client) else { return Err(Trouble::Reading(Error::ReadOnly)) };
        let fresh = client.strict.playlist(playlist).await.map_err(Trouble::Reading)?;
        let before: Vec<String> = fresh.entry.iter().map(|s| s.id.clone()).collect();
        let (mut songs, mut change, mut marks) = (before.clone(), PlaylistChange::default(), vec![]);
        for row in rows {
            let Some(mark) = edits::still_to_send(&row.edit, row.tried.as_deref(), &fresh.name, &songs) else {
                continue;
            };
            match &row.edit {
                Edit::Add { song } => {
                    change.add.push(song.clone());
                    songs.push(song.clone());
                }
                Edit::Remove { song, hint } => {
                    let now = Whole::of(fresh.clone().map(fetched));
                    // Places in a list with songs missing aren't the server's.
                    let now = now.ok_or(Trouble::Reading(Error::Incomplete("playlist cut short")))?;
                    let Some(at) = edits::remove_index(&now, song, *hint) else { continue };
                    change.remove.push(at);
                }
                Edit::Rename { name } => change.name = Some(name.clone()),
            }
            marks.push((row.id, Some(mark)));
        }
        if marks.is_empty() {
            return Ok(before);
        }
        if let Err(e) = edits.tried(&marks) {
            log::error!("an edit can't be marked as sent, so it waits: {e}");
            return Err(Trouble::Reading(Error::OutOfReach { why: Why::Connect, sent: false }));
        }
        let now = [without(&before, &change.remove), change.add.clone()].concat();
        let taking = self.takes.begin(client, playlist, Change::songs(&before, &now));
        let sent = client.strict.update_playlist(playlist, &change).await;
        if sent.as_ref().is_err_and(|e| !e.maybe_done()) {
            // It never got there, so what others do meanwhile won't be taken for it.
            marks.iter_mut().for_each(|(_, mark)| *mark = None);
            if let Err(e) = edits.tried(&marks) {
                log::warn!("an edit that wasn't sent still looks it: {e}");
            }
        }
        if sent.is_ok() {
            taking.done();
        }
        sent.map(|()| before).map_err(Trouble::Writing)
    }

    /// Sends what waits for `client`'s owner, in order: all of it, or one playlist's, from before the edit given. Hold their
    /// turn. The error is what still keeps some of it here. One the server won't have goes; one that something else is
    /// wrong with keeps those after it for the same playlist waiting, and no others.
    async fn send_waiting(&self, client: &Arc<Client>, only: Option<(&str, Option<i64>)>) -> Result<(), Error> {
        let Some(edits) = self.edits(client) else { return Ok(()) };
        let (mut stuck, mut last, mut changed) = (HashMap::new(), 0, BTreeSet::new());
        let mut renamed = false;
        let mut stopped = None;
        loop {
            let waiting = match edits.all() {
                Ok(all) => all,
                Err(e) => {
                    log::error!("the edits that wait can't be read: {e}");
                    stopped = Some(Error::Incomplete("the edits that wait"));
                    break;
                }
            };
            let wanted = |r: &PendingEdit| {
                r.id > last
                    && !stuck.contains_key(&r.playlist)
                    && only.is_none_or(|(id, before)| r.playlist == id && before.is_none_or(|b| r.id < b))
            };
            let Some(row) = waiting.into_iter().find(wanted) else { break };
            last = row.id;
            let rows = std::slice::from_ref(&row);
            let mut sent = self.send(client, &row.playlist, rows).await;
            if sent.as_ref().is_err_and(Trouble::is_no) {
                tokio::time::sleep(self.p.pace.of(SURE)).await;
                sent = self.send(client, &row.playlist, rows).await;
            }
            match sent {
                Ok(_) => {
                    renamed |= matches!(row.edit, Edit::Rename { .. });
                    changed.insert(row.playlist.clone());
                    self.cross_out(client, rows);
                }
                Err(e) if e.is_no() => {
                    log::warn!("the server won't have an edit: {}", e.error());
                    self.cross_out(client, rows);
                }
                Err(e) => {
                    let e = e.error();
                    log::info!("an edit still waits: {e}");
                    if stops_all(&e) {
                        stopped = Some(e);
                        break;
                    }
                    stuck.insert(row.playlist, e);
                }
            }
        }
        if renamed {
            self.ring(client).await;
        }
        if !changed.is_empty() {
            self.afterwards(client, changed);
        }
        stopped.or_else(|| stuck.into_values().next()).map_or(Ok(()), Err)
    }

    async fn make_new(&self, client: &Arc<Client>, name: &str, songs: &[String]) -> Result<String, Error> {
        let made = client.strict.create_playlist(name, songs).await?.ok_or(Error::Incomplete("no playlist"))?;
        // It can't be asked for as private, and a server may share new ones by itself.
        if made.public {
            let private = PlaylistChange { public: Some(false), ..PlaylistChange::default() };
            if let Err(e) = client.strict.update_playlist(&made.id, &private).await {
                log::warn!("a new playlist stays shared: {e}");
            }
        }
        self.came(client, &made.id);
        Ok(made.id)
    }

    /// A new one counts as just played, which puts it first in Recent.
    fn came(&self, client: &Arc<Client>, id: &str) {
        self.p.plays.take(client.who(), &[(id.to_owned(), now_ms())].into());
        self.afterwards(client, [id.to_owned()].into());
    }

    /// Shows it everywhere, as the server has it.
    fn afterwards(&self, client: &Client, playlists: BTreeSet<String>) {
        if !self.announce(client, &playlists) {
            return;
        }
        let library = self.p.library.clone();
        let look = async move {
            if let Err(e) = library.refresh_playlists().await {
                log::info!("listing not fetched after an edit: {e}");
            }
        };
        self.p.work.spawn(look).detach();
    }

    /// To open pages and the downloads. False if somebody else is in use by now.
    fn announce(&self, client: &Client, playlists: &BTreeSet<String>) -> bool {
        let here = self.p.clients.who_now().as_ref() == Some(client.who());
        if here {
            playlists.iter().for_each(|id| self.p.bus.edited(id));
        }
        here
    }

    /// The server tells nobody that a playlist was shared, renamed or deleted. So it's made to name one of Seiðr's own,
    /// never the playlist itself, which might have a rating to lose.
    async fn ring(&self, client: &Client) {
        let listed = self.p.listing.now().filter(|l| l.who == *client.who());
        let own = listed.and_then(|l| {
            let mine = |p: &&Playlist| is_hidden(&p.name) && p.owner.is_some() && p.owned_by(&l.who.login.username);
            l.playlists.iter().find(mine).map(|p| p.id.clone())
        });
        if let Some(own) = own {
            client.strict.ring(&own).await;
        }
    }
}

/// `songs` but for those at these places.
fn without(songs: &[String], places: &[usize]) -> Vec<String> {
    songs.iter().enumerate().filter(|(at, _)| !places.contains(at)).map(|(_, s)| s.clone()).collect()
}

/// Without it, one that's cut off could be lost, or done twice.
fn write_down(store: &Edits, playlist: &str, edits: &[Edit]) -> Result<Vec<i64>, Error> {
    store.add(playlist, edits, now_ms()).map_err(|e| {
        log::error!("an edit can't be written down: {e}");
        Error::Incomplete("the edit can't be kept")
    })
}

/// The playlist's songs, all of them.
async fn whole(client: &Client, playlist: &str) -> Result<Whole, Error> {
    let fresh: Fresh<_> = client.strict.playlist(playlist).await?;
    Whole::of(fresh.map(fetched)).ok_or(Error::Incomplete("playlist cut short"))
}

/// None if it has none, or the server's no Navidrome. Any other trouble is an error: without them, Undo would bring back
/// something else.
async fn rules(client: &Client, playlist: &str) -> Result<Option<Map<String, Value>>, Error> {
    match client.native() {
        Ok(native) => match native.playlist(playlist).await {
            Ok(p) => Ok(p.rules),
            Err(Error::NotNavidrome) => Ok(None),
            Err(e) => Err(e),
        },
        Err(_) => Ok(None),
    }
}

/// Edits go out before a sync looks at what's there. Weak, as the editor has the bus.
struct Before(Weak<Editor>);

impl Hook for Before {
    fn before_sync<'a>(&'a self, client: &'a Arc<Client>) -> Boxed<'a, ()> {
        Box::pin(async move {
            let Some(me) = self.0.upgrade().filter(|_| client.who().id().is_some()) else { return };
            let client = client.clone();
            let sent = me.see_through(async move |me| {
                let _one = me.turn(&client).await;
                me.send_waiting(&client, None).await
            });
            _ = sent.await;
        })
    }

    fn before_judging<'a>(&'a self, client: &'a Arc<Client>) -> Boxed<'a, ()> {
        Box::pin(async move {
            if let Some(me) = self.0.upgrade() {
                me.takes.settled(client).await;
            }
        })
    }
}

impl Theirs for Editor {
    fn arrive(&self, who: &Who) {
        if let Some(id) = who.id() {
            lock(&self.gone).remove(&id.id());
        }
    }

    /// Those that wait go with the rest of what's kept for them (`Downloads`), which counts them too.
    fn forget(&self, id: &AccountId) -> Boxed<'_, ()> {
        lock(&self.gone).insert(id.id());
        Box::pin(async {})
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_native;
