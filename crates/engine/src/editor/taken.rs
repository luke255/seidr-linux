//! What a change made here takes out of what's downloaded, noted so that a sync lets go of it without asking.
//!
//! **A note names only songs its source no longer has because of that change.** Worse than none is one naming a song that's
//! still there: when the server loses it, it's deleted and nobody's asked. What can't be known isn't noted.
//!
//! **An edit never waits for this, and nothing is asked between its reading a playlist and its writing it.** What it took from
//! the playlist itself is known by then. What the folders over that have lost is worked out once it's written ([`look`]), by
//! the playlists they're made of, not their own lists, which the server works out late: as they all are by then, and back
//! from there through what was done here. Another edit meanwhile has it start again. A sync waits for it ([`Takes::settled`])
//! before it judges; if the app closes first, there's no note.
//!
//! **But new rules wait, and not for long, till nothing here is asking for the playlist's songs** ([`Takes::before_rules`]).
//!
//! So every write that can move songs is made between [`Takes::begin`] and [`Taking::done`].

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use seidr_core::folders::made_of;
use seidr_core::server::AccountId;
use seidr_core::smart::Object;
use seidr_core::sync::SyncStore;
use tokio::sync::{OwnedRwLockWriteGuard, RwLock, Semaphore, oneshot, watch};

use super::folders::SETTLE;
use super::{Client, Parts, source, whole};
use crate::clock::now_ms;
use crate::downloads::Downloads;
use crate::library::{Library, SongIds};
use crate::lock;
use crate::sync_store::Account;
use crate::{Pace, Worker};

type Ids = BTreeSet<String>;
/// Everybody's playlists; none for an ordinary one.
type Rules = HashMap<String, Option<Object>>;

/// What each downloaded one that goes by rules is made of. None: that doesn't say.
type Shape = HashMap<String, Option<Ids>>;

fn made_ever<'a>(shapes: &'a [Arc<Shape>], f: &str) -> impl Iterator<Item = &'a Ids> {
    shapes.iter().filter_map(move |s| s.get(f)?.as_ref())
}

/// How long a sync waits for what's being worked out. After that it asks, if it comes to that.
const PATIENCE: Duration = Duration::from_secs(15);
/// So many playlists are fetched at once.
const AT_ONCE: usize = 8;

/// How long new rules wait for what the old ones make.
const RULES_WAIT: Duration = Duration::from_secs(3);

/// Held by each of our requests for a smart playlist's songs till it's answered, and by whoever writes its rules.
pub(super) type Gate = Arc<RwLock<()>>;

/// How things are when a playlist's rules are about to change ([`Takes::before_rules`]). Keep it till they have.
#[derive(Default)]
pub(super) struct Before {
    /// What the old ones make, as far as that's known and matters.
    pub had: Option<Ids>,
    /// The server may still be working that out: see [`Editor::look_again`](super::Editor::look_again).
    pub late: Option<Gate>,
    _alone: Option<OwnedRwLockWriteGuard<()>>,
}

/// Something that's done to a playlist.
pub(super) enum Change {
    Songs {
        gone: Ids,
        came: Ids,
    },
    /// Its rules, which were these. `had`: the songs of one that isn't just playlists.
    Rules {
        was: Object,
        had: Option<Ids>,
    },
    /// None for what isn't known.
    Deleted {
        rules: Option<Option<Object>>,
        songs: Option<Ids>,
    },
}

impl Change {
    pub(super) fn songs(was: &[String], now: &[String]) -> Change {
        let (was, now): (Ids, Ids) = (was.iter().cloned().collect(), now.iter().cloned().collect());
        Change::Songs { gone: was.difference(&now).cloned().collect(), came: now.difference(&was).cloned().collect() }
    }
}

#[derive(Clone)]
struct Done {
    playlist: String,
    change: Arc<Change>,
}

/// One account's.
#[derive(Default)]
struct Theirs {
    /// Moves with every turn at editing that begins.
    turn: u64,
    /// Turns under way.
    busy: usize,
    /// Somebody's working it out.
    looking: bool,
    /// What's been done since it was last worked out, in order.
    done: Vec<Done>,
    /// By source: notes taken away because an edit might put the songs back. They're good still if it didn't.
    again: HashMap<String, Ids>,
    /// Hearts and plays from before this have come through.
    since: i64,
    /// What each playlist had as it was last seen before all that.
    seen: Arc<SongIds>,
    /// By playlist: what edits here took out of it, which `seen` may not know yet.
    left: HashMap<String, Ids>,
    /// The rules of all playlists, as an edit last saw them.
    rules: Rules,
}

pub(super) struct Takes {
    downloads: Arc<Downloads>,
    library: Arc<Library>,
    work: Worker,
    pace: Pace,
    theirs: Mutex<HashMap<String, Theirs>>,
    /// Moves with any of them.
    moved: watch::Sender<u64>,
    /// By owner and playlist.
    gates: Mutex<HashMap<(String, String), Gate>>,
    /// What the server says is in these may be what their old rules make.
    doubtful: Mutex<HashSet<(String, String)>>,
}

fn owner(client: &Client) -> String {
    client.who().id().map(AccountId::id).unwrap_or_default()
}

/// No heart or play from here since then.
fn no_facts_since(account: &Account, since: i64) -> bool {
    account.facts_moved_at().is_ok_and(|at| at < since)
}

/// None if the server won't say. One that isn't there has none.
async fn songs_now(client: &Client, playlist: &str) -> Option<Ids> {
    match whole(client, playlist).await {
        Ok(songs) => Some(songs.songs().iter().cloned().collect()),
        Err(e) if e.not_found() => Some(Ids::new()),
        Err(e) => {
            log::info!("what a change took out can't be known: {e}");
            None
        }
    }
}

impl Takes {
    pub(super) fn new(p: &Parts) -> Arc<Takes> {
        Arc::new(Takes {
            downloads: p.downloads.clone(),
            library: p.library.clone(),
            work: p.work.clone(),
            pace: p.pace,
            theirs: Mutex::default(),
            moved: watch::Sender::default(),
            gates: Mutex::default(),
            doubtful: Mutex::default(),
        })
    }

    /// Their downloaded playlists that may go by rules, but for `playlist`; and whether that's downloaded itself.
    fn over(&self, client: &Client, playlist: &str) -> Option<(Account, Vec<String>, bool)> {
        let (account, followed) = self.downloads.playlists_of(client.who())?;
        let seen = self.library.pictures_of(client.who());
        let own = followed.iter().any(|f| f == playlist);
        Some((account, followed.into_iter().filter(|f| f != playlist && seen.may_be_ruled(&source(f))).collect(), own))
    }

    /// The listing an edit goes by.
    pub(super) fn listed(&self, client: &Client, rules: Rules) {
        lock(&self.theirs).entry(owner(client)).or_default().rules = rules;
    }

    /// The rules of one that's in it.
    pub(super) fn rules_of(&self, client: &Client, playlist: &str) -> Option<Option<Object>> {
        lock(&self.theirs).get(&owner(client))?.rules.get(playlist).cloned()
    }

    fn gate(&self, client: &Client, playlist: &str) -> Gate {
        let mut gates = lock(&self.gates);
        gates.retain(|_, g| Arc::strong_count(g) > 1);
        gates.entry((owner(client), playlist.to_owned())).or_default().clone()
    }

    /// A smart playlist's songs now. The server goes on working them out when nobody waits for them any more, so that's seen
    /// through, and its gate held till then.
    pub(super) async fn ask(&self, client: &Arc<Client>, playlist: &str) -> Option<Ids> {
        let one = self.gate(client, playlist).read_owned().await;
        let (tell, told) = oneshot::channel();
        let (client, playlist) = (client.clone(), playlist.to_owned());
        let asking = async move {
            let songs = songs_now(&client, &playlist).await;
            drop(one);
            _ = tell.send(songs);
        };
        self.work.spawn(asking).detach();
        told.await.ok().flatten()
    }

    /// Before a smart playlist's rules are read and changed: its songs, if they matter, as nobody can say once they have.
    ///
    /// **None of our requests for them may be under way when the rules are written.** Navidrome (0.66) can then keep what the
    /// old ones make as the new ones' songs, and says so till it looks again some seconds later.
    pub(super) async fn before_rules(&self, client: &Arc<Client>, playlist: &str) -> Before {
        let matter = self.over(client, playlist).is_some_and(|(_, over, own)| own || !over.is_empty());
        let gate = self.gate(client, playlist);
        let quiet = async {
            let had = if matter { self.ask(client, playlist).await } else { None };
            Before { had, late: None, _alone: Some(gate.clone().write_owned().await) }
        };
        match tokio::time::timeout(self.pace.limit(RULES_WAIT), quiet).await {
            Ok(before) => before,
            Err(_) => {
                log::info!("new rules don't wait any longer for what the old ones make");
                Before { late: Some(gate), ..Before::default() }
            }
        }
    }

    /// Whether what the server says is in it may be what its old rules make.
    pub(super) fn doubt(&self, client: &Client, playlist: &str, on: bool) {
        let it = (owner(client), playlist.to_owned());
        let mut all = lock(&self.doubtful);
        if on {
            all.insert(it)
        } else {
            all.remove(&it)
        };
    }

    /// `change` is about to be made to `playlist`, in their turn ([`Self::busy`]): call
    /// [`Taking::done`] once the server has done it. Asks nobody anything.
    ///
    /// What it may put back somewhere isn't noted there any more from here on: if the app closes now, a sync asks once too
    /// often, not once too few.
    pub(super) fn begin(self: &Arc<Self>, client: &Arc<Client>, playlist: &str, change: Change) -> Taking {
        let mut all = lock(&self.theirs);
        let t = all.entry(owner(client)).or_default();
        if t.done.is_empty() && t.again.is_empty() {
            t.since = now_ms() - i64::try_from(self.pace.of(SETTLE).as_millis()).unwrap_or(i64::MAX);
            t.seen = self.library.playlist_songs().borrow().clone();
            let seen = &t.seen;
            t.left.retain(|p, left| {
                left.retain(|s| seen.get(p).is_some_and(|had| had.contains(s)));
                !left.is_empty()
            });
        }
        let mut counts = false;
        if let Some((account, over, own)) = self.over(client, playlist) {
            let own = own.then(|| playlist.to_owned());
            counts = !over.is_empty() || (own.is_some() && matches!(change, Change::Rules { .. }));
            match &change {
                Change::Songs { came, .. } if !came.is_empty() => {
                    let came: Vec<_> = came.iter().cloned().collect();
                    own.iter().for_each(|f| drop(forget(&account, f, Some(&came))));
                    for f in over {
                        t.keep(&f, forget(&account, &f, Some(&came)));
                    }
                }
                Change::Rules { .. } => {
                    for f in over.into_iter().chain(own) {
                        t.keep(&f, forget(&account, &f, None));
                    }
                }
                _ => {}
            }
        }
        let done = Done { playlist: playlist.into(), change: Arc::new(change) };
        Taking { takes: self.clone(), client: client.clone(), done, counts }
    }

    /// Somebody has their turn at editing, till this goes. Nothing's worked out meanwhile: it'd only be done again, and an edit
    /// has the server to itself.
    pub(super) fn busy(self: &Arc<Self>, client: &Arc<Client>) -> Busy {
        let mut all = lock(&self.theirs);
        let t = all.entry(owner(client)).or_default();
        t.turn += 1;
        t.busy += 1;
        drop(all);
        self.moved.send_modify(|n| *n += 1);
        Busy { takes: self.clone(), client: client.clone() }
    }

    fn idle(self: &Arc<Self>, client: &Arc<Client>) {
        let mut all = lock(&self.theirs);
        let t = all.entry(owner(client)).or_default();
        t.busy -= 1;
        // Songs that only came take nothing out.
        let takes = |d: &Done| !matches!(&*d.change, Change::Songs { gone, .. } if gone.is_empty());
        if t.again.is_empty() && !t.done.iter().any(takes) {
            t.done.clear();
        } else if t.busy == 0 && !t.looking {
            t.looking = true;
            self.work.spawn(look(self.clone(), client.clone())).detach();
        }
        drop(all);
        self.moved.send_modify(|n| *n += 1);
    }

    /// Once what's been done so far is noted, or it's taken too long.
    pub(super) async fn settled(&self, client: &Client) {
        let (owner, mut moved) = (owner(client), self.moved.subscribe());
        let quiet = moved.wait_for(|_| lock(&self.theirs).get(&owner).is_none_or(|t| t.busy == 0 && !t.looking));
        if tokio::time::timeout(self.pace.limit(PATIENCE), quiet).await.is_err() {
            log::info!("a sync goes on without knowing what the last edits took out");
        }
    }
}

impl Theirs {
    fn keep(&mut self, source: &str, songs: Ids) {
        if !songs.is_empty() {
            self.again.entry(source.to_owned()).or_default().extend(songs);
        }
    }
}

pub(super) struct Busy {
    takes: Arc<Takes>,
    client: Arc<Client>,
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.takes.idle(&self.client);
    }
}

/// An edit on its way. Without [`Self::done`] it failed, or nobody knows.
pub(super) struct Taking {
    takes: Arc<Takes>,
    client: Arc<Client>,
    done: Done,
    counts: bool,
}

impl Taking {
    /// The server has done it. **Not for a write that may not have arrived.**
    pub(super) fn done(self) {
        let mut all = lock(&self.takes.theirs);
        let t = all.entry(owner(&self.client)).or_default();
        if let Change::Songs { gone, came } = &*self.done.change {
            let left = t.left.entry(self.done.playlist.clone()).or_default();
            left.extend(gone.iter().cloned());
            left.retain(|s| !came.contains(s));
            if !gone.is_empty()
                && let Some((account, _, true)) = self.takes.over(&self.client, &self.done.playlist)
            {
                note(&account, &self.done.playlist, gone);
            }
        }
        if self.counts {
            t.done.push(self.done);
        }
    }
}

/// Works out what the edits so far took out of what's made of other playlists, from the lists as they are now, and notes it.
/// Again if there's another edit meanwhile, until there isn't.
async fn look(takes: Arc<Takes>, client: Arc<Client>) {
    let owner = owner(&client);
    let mut moved = takes.moved.subscribe();
    loop {
        let (turn, todo) = {
            let mut all = lock(&takes.theirs);
            let Some(t) = all.get_mut(&owner) else { return };
            if t.busy > 0 {
                // It starts another when it's over.
                t.looking = false;
                return;
            }
            let (done, again, seen) = (t.done.clone(), t.again.clone(), t.seen.clone());
            (t.turn, Todo { done, again, seen, left: t.left.clone(), since: t.since })
        };
        let still = |all: &HashMap<String, Theirs>| all.get(&owner).is_some_and(|t| t.turn == turn);
        let found = tokio::select! {
            found = todo.work_out(&takes, &client) => found,
            _ = moved.wait_for(|_| !still(&lock(&takes.theirs))) => continue,
        };
        // Whoever edits next has to wait for this to be written, and then takes back what isn't so any more.
        let mut all = lock(&takes.theirs);
        if !still(&all) {
            continue;
        }
        if let Some((account, followed)) = takes.downloads.playlists_of(client.who()) {
            let settled = no_facts_since(&account, todo.since);
            for (f, lost) in found.iter().filter(|(f, lost)| followed.contains(f) && (settled || !lost.ruled)) {
                note(&account, f, &lost.songs);
            }
        }
        if let Some(t) = all.get_mut(&owner) {
            (t.done, t.again, t.looking) = (vec![], HashMap::new(), false);
        }
        drop(all);
        takes.moved.send_modify(|n| *n += 1);
        return;
    }
}

struct Todo {
    done: Vec<Done>,
    again: HashMap<String, Ids>,
    seen: Arc<SongIds>,
    left: HashMap<String, Ids>,
    since: i64,
}

struct Lost {
    songs: Ids,
    /// There's a smart one in it, whose songs go by hearts and plays as well.
    ruled: bool,
}

impl Todo {
    async fn work_out(&self, takes: &Takes, client: &Arc<Client>) -> BTreeMap<String, Lost> {
        let mut found = BTreeMap::new();
        let Some((account, followed)) = takes.downloads.playlists_of(client.who()) else { return found };
        let all = match client.native() {
            Ok(native) => native.playlists().await.map(|all| all.list),
            Err(e) => Err(e),
        };
        let now: Rules = match all {
            Ok(all) => all.into_iter().map(|p| (p.id, p.rules)).collect(),
            Err(e) => {
                log::info!("what a change took out of folders can't be known: {e}");
                return found;
            }
        };
        // What each was made of: now, and before each change, the last of them first.
        let shape = |rules: &Rules| -> Shape {
            followed
                .iter()
                .filter(|f| rules.get(*f).is_some_and(Option::is_some))
                .map(|f| (f.clone(), made_of(rules, f)))
                .collect()
        };
        let mut rules = now.clone();
        let mut shapes = vec![Arc::new(shape(&rules))];
        for d in self.done.iter().rev() {
            let was = match &*d.change {
                Change::Songs { .. } => None,
                Change::Rules { was, .. } => Some(Some(was.clone())),
                Change::Deleted { rules, .. } => rules.clone(),
            };
            shapes.push(match was {
                Some(was) => {
                    rules.insert(d.playlist.clone(), was);
                    Arc::new(shape(&rules))
                }
                None => shapes[shapes.len() - 1].clone(),
            });
        }
        let changed: HashSet<&String> = self.done.iter().map(|d| &d.playlist).collect();
        // Those that lost nothing needn't be looked at.
        let touched: Vec<&String> = shapes[0]
            .iter()
            .filter(|(f, now)| {
                now.is_some()
                    && (self.again.contains_key(*f)
                        || made_ever(&shapes, f)
                            .any(|l| Some(l) != now.as_ref() || l.iter().any(|p| changed.contains(p))))
            })
            .map(|(f, _)| f)
            .collect();
        let settled = no_facts_since(&account, self.since);
        let ruled = |p: &String| {
            now.get(p).is_some_and(Option::is_some)
                || self.done.iter().any(|d| {
                    d.playlist == *p
                        && matches!(&*d.change, Change::Rules { .. } | Change::Deleted { rules: Some(Some(_)), .. })
                })
        };
        let wanted: Ids = touched.iter().flat_map(|f| made_ever(&shapes, f)).flatten().cloned().collect();
        let line = Semaphore::new(AT_ONCE);
        let fetches: FuturesUnordered<_> = wanted
            .into_iter()
            .map(async |p| {
                let _one = line.acquire().await;
                // The server may answer with what a smart one was a few seconds ago.
                let songs = match ruled(&p) {
                    true if !settled || lock(&takes.doubtful).contains(&(owner(client), p.clone())) => None,
                    true => takes.ask(client, &p).await,
                    false => songs_now(client, &p).await,
                };
                (p, songs)
            })
            .collect();
        let mut songs: HashMap<String, Option<Ids>> = fetches.collect().await;

        let mut had: HashMap<&String, Ids> = HashMap::new();
        for f in touched {
            let Some(Some(made)) = shapes[0].get(f) else { continue };
            let lists: Option<Vec<&Ids>> = made.iter().map(|p| songs.get(p)?.as_ref()).collect();
            let Some(lists) = lists else { continue };
            let has = lists.into_iter().flatten().cloned().collect();
            had.insert(f, self.again.get(f).cloned().unwrap_or_default());
            found.insert(f.clone(), Lost { songs: has, ruled: made_ever(&shapes, f).flatten().any(ruled) });
        }
        // Back from there, change by change.
        for (d, shape) in self.done.iter().rev().zip(&shapes[1..]) {
            let list =
                match &*d.change {
                    Change::Songs { gone, came } => songs.get(&d.playlist).cloned().flatten().map(|now| {
                        now.union(gone).filter(|s| gone.contains(*s) || !came.contains(*s)).cloned().collect()
                    }),
                    Change::Deleted { songs, .. } => songs.clone(),
                    Change::Rules { had, .. } => had.clone(),
                };
            songs.insert(d.playlist.clone(), list);
            for (f, had) in &mut had {
                let Some(Some(made)) = shape.get(*f) else { continue };
                had.extend(made.iter().filter_map(|p| songs.get(p)?.as_ref()).flatten().cloned());
            }
        }
        for (f, had) in had {
            let (Some(lost), Some(Some(made))) = (found.get_mut(f), shapes[0].get(f)) else { continue };
            // One that another in it had when it was last seen, and nobody here took out of that: the server has lost it since.
            let elsewhere = |s: &String| {
                made.iter().filter(|p| !ruled(p)).any(|p| {
                    self.seen.get(p).is_some_and(|had| had.contains(s))
                        && !self.left.get(p).is_some_and(|l| l.contains(s))
                })
            };
            lost.songs = had.into_iter().filter(|s| !lost.songs.contains(s) && !elsewhere(s)).collect();
        }
        found
    }
}

fn note(account: &Account, playlist: &str, songs: &Ids) {
    let songs: Vec<_> = songs.iter().cloned().collect();
    if let Err(e) = account.took_out(&source(playlist), &songs) {
        log::warn!("an edit made here isn't noted: {e}");
    }
}

/// Takes the notes on these away (None: all of them), and says which there were.
fn forget(account: &Account, playlist: &str, songs: Option<&[String]>) -> Ids {
    let own = source(playlist);
    let noted = account.by_hand(&own).unwrap_or_default();
    let noted: Ids = noted.into_iter().filter(|s| songs.is_none_or(|songs| songs.contains(s))).collect();
    if let Err(e) = account.put_in(songs, |s| s == own) {
        log::error!("what was taken out here may be out of date: {e}");
    }
    noted
}
