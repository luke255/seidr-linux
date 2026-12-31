//! A queue that several people are in, each on a device of their own. Android's `ShareSession.kt` and `Sharing.kt`; the
//! rules, and what goes between devices, are `core::share`'s.
//!
//! A device takes part in one of three ways. As the **host** its music plays here, for whoever's in use or for another
//! device that sent it, and it says who's in. When that queue goes to another device everyone in it goes along
//! ([`Sharing::move_to`], [`Sharing::adopt`]), and this one shows who's there and can still answer ([`Sharing::mirror`]).
//! While it's **asking** it waits to be let in. As a **guest** a [`Remote`] stands in for this computer's player, as under
//! Connect, and its own queue waits, paused, until they leave.
//!
//! What's said goes by the server, in one playlist each while it lasts, and straight over too when the two are on the same
//! network, or near each other ([`Line`], [`near`]).
//!
//! **Locks:** what `connect::host` and `own` hold, then the state here, then the queue's, then the remote player's, then
//! what's asked of the other device. So nothing of `own`'s that locks is called with the state held.

mod near;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use seidr_core::connect::message::{COMPUTER, Request};
use seidr_core::connect::text::{same_user, trim, user_key};
use seidr_core::connect::{Message, RemoteOp, State};
use seidr_core::listening::{Listener, Output, PAUSED_MS, is_status_list, listeners};
use seidr_core::server::model::Playlist;
use seidr_core::share::notes::{NO_APPROVAL, NO_SIGNAL, NO_TURNS, key_bytes};
use seidr_core::share::rules::{
    AFTER, BEFORE, KidAnswer, MAX_SET, MEMBER_QUIET_MS, PLAYS, Post, QUIET_MS, is_share_list, owed, posts,
};
use seidr_core::share::{
    Ask, Member, NumberedOp, Played, Refusal, Room, ShareNote, ShareOp, SharedState, asks, kid_refusal,
};
use tokio::sync::{Notify, broadcast, mpsc, watch};

use crate::accounts::{Accounts, Theirs};
use crate::asks::{self, Asked};
use crate::bluetooth::{self, Bluetooth};
use crate::bus::Hook;
use crate::clock::now_ms;
use crate::connect::{Caller, Connect, Ear, Mouth, Say, Share, Trouble};
use crate::db::Prefs;
use crate::engine::Pace;
use crate::kids::Kids;
use crate::listening::Listening;
use crate::listing::Listing;
use crate::live::{Keeper, Live};
use crate::own::Own;
use crate::queue::{self, CantDo, Queue, Whose};
use crate::remote::Remote;
use crate::scrobbles::Scrobbles;
use crate::server::{Client, Clients};
use crate::session::{InUse, Who};
use crate::share_box::ShareBox;
use crate::sound::{News, Sound};
use crate::status::ServerStatus;
use crate::{Boxed, Task, Worker, lock};
pub use near::Looks;
use near::Near;

/// Several changes often come together.
const GATHER: Duration = Duration::from_millis(250);
/// The same with somebody on a line.
const SOON: Duration = Duration::from_millis(40);
/// The server's copy, while everyone has a line: in case one drops.
const LAZY: Duration = Duration::from_secs(10);
const TICK: Duration = Duration::from_secs(3);
/// How often to look: while news arrives, while it doesn't, and while it's only in case somebody asks.
const CALM: Duration = Duration::from_secs(20);
const BUSY: Duration = Duration::from_secs(4);
const IDLE: Duration = Duration::from_secs(45);
const BEAT: Duration = Duration::from_secs(60);
const RETRY: Duration = Duration::from_secs(2);
/// A member whose list has gone: one listing could be an old one.
const GONE: Duration = Duration::from_secs(6);
/// The same for the room a guest's in.
const AGAIN: Duration = Duration::from_millis(1500);
const ASKING: Duration = Duration::from_secs(120);
const ACK: Duration = Duration::from_secs(15);
/// A room that has moved says so for this long.
const MOVED: Duration = Duration::from_secs(10);
/// How long a guest looks for where it went.
const MOVING: Duration = Duration::from_secs(16);
const MOVE_EVERY: Duration = Duration::from_secs(1);
/// Clocks that differ by more than this say nothing about a place in a song.
const MAX_AGE_MS: i64 = 10 * 60_000;
/// As [`QUIET_MS`], for a guest that hears nothing.
const QUIET: Duration = Duration::from_millis(QUIET_MS.unsigned_abs());
/// For a guest's first word on a line.
const FIRST: Duration = Duration::from_secs(10);
/// For the other to hang up once it's read that this one's leaving.
const GOODBYE: Duration = Duration::from_secs(2);
/// After a restart, how long the kids have to come back before clean mode goes off.
const SETTLE: Duration = Duration::from_secs(120);
/// Quitting waits this long for the others to be told.
const QUIT: Duration = Duration::from_millis(1500);
/// A list that has said nothing for this long was left by a device that stopped there.
const JUST_MADE: Duration = Duration::from_secs(60);

/// Someone whose queue could be joined: they're playing, on a device that can share it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Someone {
    pub user: String,
    /// Its Connect id.
    pub device_id: String,
    pub device: String,
    pub kind: String,
    pub output: Option<Output>,
    pub song_id: String,
}

/// The queue this device is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Joined {
    /// Whose it is.
    pub user: String,
    /// Everyone else in it, but for whoever's here.
    pub others: Vec<String>,
    /// A kid: they may only add songs, and take out their own.
    pub limited: bool,
}

/// While it's kept, whoever's asked and says no is shown by a dialog ([`Sharing::refused`]). A message would be behind it.
pub struct Showing(Arc<Sharing>);

impl Drop for Showing {
    fn drop(&mut self) {
        if self.0.showing.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.0.refused.send_replace(None);
        }
    }
}

pub(crate) struct Parts {
    pub accounts: Weak<Accounts>,
    pub in_use: watch::Receiver<InUse>,
    pub clients: Arc<Clients>,
    pub status: Arc<ServerStatus>,
    pub listing: Arc<Listing>,
    pub listening: Arc<Listening>,
    pub live: Live,
    pub queue: Arc<Queue>,
    pub sound: Arc<Sound>,
    pub connect: Arc<Connect>,
    pub own: Arc<Own>,
    pub kids: Arc<Kids>,
    pub scrobbles: Arc<Scrobbles>,
    pub bluetooth: Arc<Bluetooth>,
    pub prefs: Prefs,
    pub work: Worker,
    pub pace: Pace,
}

/// The latest is all that matters: a note is always whole.
#[derive(Clone, Default)]
struct Out {
    note: Option<ShareNote>,
    /// Hang up once that's said, with a goodbye.
    leaving: bool,
}

struct Line {
    n: u64,
    out: watch::Sender<Out>,
    told: Option<ShareNote>,
}

impl Line {
    fn leave(self) {
        self.out.send_modify(|o| o.leaving = true);
    }
}

struct Asking {
    someone: Someone,
    ask: Ask,
    since: Instant,
}

struct Guest {
    user: String,
    /// Their list, once it's known.
    room: Option<String>,
    ask: Ask,
    limited: bool,
    /// What they were asked on, for what's said of it.
    on_computer: bool,
    remote: Arc<Remote>,
    asked: Arc<Mutex<Asked>>,
    last: Option<Room>,
    /// By a clock that stops while the computer sleeps.
    heard: Instant,
    /// Plays this one has logged.
    logged: HashSet<String>,
    /// Their list wasn't there, last time.
    gone: bool,
    /// The music's changing devices.
    moving: bool,
    /// The last [`Refusal`] they've been told of here.
    told_no: i64,
}

#[derive(Default)]
struct Inside {
    /// Those who are being told they're out, too.
    members: Vec<Member>,
    /// Members whose list has gone from the server, and since when.
    missing: HashMap<String, Instant>,
    /// Members the server has had a list from.
    listed: HashSet<String>,
    /// Visits that are over here. Their list may take a moment to go, and isn't a new request.
    left: HashSet<String>,
    /// Kids who are this grown-up's, by session: what they add is checked against the grown-up's list.
    ours: HashSet<String>,
    /// The key of each who's in or asking, as their list has it.
    keys: HashMap<String, String>,
    heard_from: HashMap<String, Instant>,
    /// What each request says.
    askers: HashMap<String, Ask>,
    plays: VecDeque<Played>,
    asking: Option<Asking>,
    guest: Option<Guest>,
    /// By session: the host has one for each guest it can reach, a guest just its own.
    lines: HashMap<String, Line>,
    line_count: u64,
    dialled: Option<Instant>,
    dialling: bool,
    note_box: Option<Arc<ShareBox>>,
    sent: Option<ShareNote>,
    beat: i64,
    rev: i64,
    fetched: Option<Instant>,
    played_at: Option<Instant>,
    /// The queue here has come to its end.
    ended: bool,
    /// Clean mode came on for a kid in this run: they needn't be given time to come back.
    cleaned: bool,
    /// A list may have been left on the server, for want of a signal to clear it up.
    untidy: bool,
    keeper: Option<Keeper>,
    near: Near,
}

pub struct Sharing {
    p: Parts,
    me: Weak<Sharing>,
    inside: Mutex<Inside>,
    joined: watch::Sender<Option<Joined>>,
    members: watch::Sender<Arc<[Member]>>,
    requests: watch::Sender<Arc<[Request]>>,
    asking: watch::Sender<Option<Someone>>,
    refused: watch::Sender<Option<(String, String)>>,
    showing: AtomicUsize,
    /// In somebody else's queue, or on the way in or out.
    in_anothers: AtomicBool,
    /// This device's public key, once it's been needed.
    key: std::sync::OnceLock<String>,
    news: Notify,
    dirty: Notify,
    unwritten: Notify,
    /// A listing would tell something here.
    wanted: AtomicBool,
    /// How many look for people near, and how many of them hard.
    watching: watch::Sender<(usize, usize)>,
    found: watch::Sender<Arc<[Someone]>>,
    lets: watch::Sender<Option<bool>>,
    /// Lists that are being swept up, and others that are being closed.
    sweeping: watch::Sender<usize>,
    closing: watch::Sender<usize>,
    /// Lists that say where a queue went. They go once everyone's had time to read them, and not before.
    moved: Mutex<Vec<Arc<ShareBox>>>,
    started: Instant,
}

/// Counts one more while it's kept.
struct Counts<'a>(&'a watch::Sender<usize>);

impl Drop for Counts<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n -= 1);
    }
}

/// As if nobody had shown a sign of life.
fn still(note: &ShareNote) -> ShareNote {
    let mut n = note.clone();
    n.ask.iter_mut().for_each(|a| a.beat = 0);
    n.room.iter_mut().for_each(|r| r.beat = 0);
    n
}

/// Nothing worth sending: a song that's simply played on a bit.
fn same(a: &ShareNote, b: &ShareNote) -> bool {
    let timeless = |n: &ShareNote| {
        let mut n = n.clone();
        n.room.iter_mut().for_each(|r| (r.state.position_ms, r.state.at) = (0, 0));
        n
    };
    if timeless(a) != timeless(b) {
        return false;
    }
    let (Some(a), Some(b)) = (&a.room, &b.room) else { return true };
    let (a, b) = (&a.state, &b.state);
    let on = if plays(a) { b.at - a.at } else { 0 };
    (b.position_ms - a.position_ms - on).abs() < 3000
}

fn plays(s: &SharedState) -> bool {
    s.play && s.playback == seidr_core::connect::message::READY
}

fn who_is_in(members: &[Member]) -> impl Iterator<Item = (&str, bool)> {
    members.iter().map(|m| (m.session.as_str(), m.ok))
}

/// A list that says nothing, as the server has it: its id, and when it last changed.
#[derive(PartialEq, Eq)]
struct Blank(String, Option<String>);

impl Blank {
    fn of(p: &Playlist) -> Blank {
        Blank(p.id.clone(), p.changed.clone())
    }
}

/// This person's own lists for queues.
async fn lists_of(client: &Client) -> Result<Vec<Playlist>, seidr_core::server::Error> {
    let me = &client.who().login.username;
    let mine = |p: &&Playlist| is_share_list(&p.name) && p.owner.as_deref().is_some_and(|o| same_user(o, me));
    Ok(client.strict.playlists().await?.iter().filter(mine).cloned().collect())
}

/// Those of `blank` that nothing's come of since.
async fn sweep_blank(client: &Client, blank: &[Blank]) -> Result<(), seidr_core::server::Error> {
    for p in lists_of(client).await? {
        if trim(p.comment.as_deref().unwrap_or_default()).is_empty() && blank.contains(&Blank::of(&p)) {
            sweep_away(client, &p.id).await;
        }
    }
    Ok(())
}

async fn sweep_away(client: &Client, list: &str) {
    if let Err(e) = client.strict.delete_playlist(list).await {
        log::info!("a list that was left can't be deleted: {e}");
    }
}

/// It's charging, or never needs to, as far as the system says.
fn plugged_in() -> bool {
    let read = |path: std::path::PathBuf| std::fs::read_to_string(path).unwrap_or_default().trim().to_owned();
    let Ok(all) = std::fs::read_dir("/sys/class/power_supply") else { return true };
    let mut runs_down = false;
    for supply in all.flatten().map(|e| e.path()) {
        match read(supply.join("type")).as_str() {
            // A mouse has one too.
            "Battery" => {
                runs_down |= read(supply.join("scope")) != "Device" && read(supply.join("status")) == "Discharging"
            }
            _ if read(supply.join("online")) == "1" => return true,
            _ => {}
        }
    }
    !runs_down
}

impl Sharing {
    pub(crate) fn new(p: Parts) -> Arc<Sharing> {
        let sharing = Arc::new_cyclic(|me: &Weak<Sharing>| Sharing {
            me: me.clone(),
            lets: watch::Sender::new(Self::said_of_near(&p.prefs)),
            watching: watch::Sender::default(),
            found: watch::Sender::new([].into()),
            p,
            inside: Mutex::default(),
            joined: watch::Sender::default(),
            members: watch::Sender::new([].into()),
            requests: watch::Sender::new([].into()),
            asking: watch::Sender::default(),
            refused: watch::Sender::default(),
            showing: AtomicUsize::default(),
            in_anothers: AtomicBool::default(),
            key: std::sync::OnceLock::new(),
            news: Notify::new(),
            dirty: Notify::new(),
            unwritten: Notify::new(),
            wanted: AtomicBool::default(),
            sweeping: watch::Sender::default(),
            closing: watch::Sender::default(),
            moved: Mutex::default(),
            started: Instant::now(),
        });
        sharing.p.connect.shares_with(&sharing);
        sharing.p.own.shares_with(&sharing);
        sharing.p.bluetooth.allow(sharing.may_be_near());
        sharing
    }

    /// `calls`: whoever connects over Bluetooth.
    pub(crate) fn start(self: &Arc<Self>, calls: mpsc::Receiver<bluetooth::Line>) -> [Task<()>; 7] {
        let work = &self.p.work;
        [
            work.spawn(self.clone().follow()),
            work.spawn(self.clone().read()),
            work.spawn(self.clone().tell()),
            work.spawn(self.clone().write_down()),
            work.spawn(self.clone().tick()),
            work.spawn(self.clone().take_calls(calls)),
            work.spawn(self.clone().look_about()),
        ]
    }

    // -- for whoever's looking

    /// The queue this device is in, if it's in somebody else's.
    pub fn joined(&self) -> watch::Receiver<Option<Joined>> {
        self.joined.subscribe()
    }

    /// In this device's queue, wherever it plays.
    pub fn members(&self) -> watch::Receiver<Arc<[Member]>> {
        self.members.subscribe()
    }

    /// Waiting for an answer, here or where this device's music plays.
    pub fn requests(&self) -> watch::Receiver<Arc<[Request]>> {
        self.requests.subscribe()
    }

    /// Whose answer this device is waiting for.
    pub fn asking(&self) -> watch::Receiver<Option<Someone>> {
        self.asking.subscribe()
    }

    /// Why asking didn't work: the device's id, and what to say. Only while something's [`Showing`] it.
    pub fn refused(&self) -> watch::Receiver<Option<(String, String)>> {
        self.refused.subscribe()
    }

    pub fn show(self: &Arc<Self>) -> Showing {
        self.showing.fetch_add(1, Ordering::SeqCst);
        Showing(self.clone())
    }

    /// Not for the guest account.
    pub fn is_allowed(&self) -> bool {
        self.p.in_use.borrow().account.as_ref().is_some_and(|w| !w.login.guest)
    }

    /// `l`, if their queue could be joined by someone near them.
    pub fn someone(&self, l: &Listener) -> Option<Someone> {
        (l.joinable && self.is_allowed()).then(|| {
            Some(Someone {
                user: l.user.clone(),
                device_id: l.device_id.clone()?,
                device: l.device.clone(),
                kind: l.device_kind.clone().unwrap_or_default(),
                output: l.output.clone(),
                song_id: l.song_id.clone(),
            })
        })?
    }

    /// Everyone near whose queue could be joined, whatever they're playing: a kid may join one they can't see the song of.
    /// One for each device. Those on the server come first, then those only Bluetooth has found.
    pub fn near(&self) -> Vec<Someone> {
        let me = self.p.in_use.borrow().account.as_ref().map(|w| w.login.username.clone());
        let Some(me) = me.filter(|_| self.is_allowed()) else { return vec![] };
        let listed = self.p.listing.now().filter(|l| !l.kept).map(|l| {
            let all = listeners(Some(&me), &l.playlists, &[], now_ms(), Some(self.p.connect.id()));
            all.iter().filter_map(|l| self.someone(l)).filter(|s| self.is_near(&s.device_id)).collect::<Vec<_>>()
        });
        let mut seen = HashSet::new();
        let mut all = listed.unwrap_or_default();
        all.extend(self.found.borrow().iter().cloned());
        all.retain(|s| seen.insert(s.device_id.clone()));
        all
    }

    /// Whether anyone else on the server lets others see what they play. Without them there's nobody to listen with.
    pub fn others_here(&self) -> bool {
        let me = self.p.in_use.borrow().account.as_ref().map(|w| w.login.username.clone());
        let (Some(me), Some(l)) = (me, self.p.listing.now()) else { return false };
        let theirs = |p: &Playlist| p.owner.as_deref().is_some_and(|o| !same_user(o, &me));
        self.is_allowed() && l.playlists.iter().any(|p| is_status_list(&p.name) && theirs(p))
    }

    /// Fetches what [`Sharing::near`] goes by again.
    pub fn look_again(&self) {
        let listing = self.p.listing.clone();
        self.p.work.spawn(async move { listing.refresh().await.map(drop) }).detach();
    }

    // -- what's so

    fn say(&self, what: Share, who: &str) {
        self.p.connect.say(&Say::Share(what, who.to_owned()));
    }

    /// In someone else's queue, or on the way in.
    pub(crate) fn in_anothers(&self) -> bool {
        self.in_anothers.load(Ordering::SeqCst)
    }

    /// Whose queue plays here. The guest account doesn't share.
    fn who(&self) -> Option<Who> {
        self.p.in_use.borrow().now().filter(|w| !w.login.guest).cloned()
    }

    /// The queue plays here, or on a speaker that can't look after it; not on another Seiðr.
    fn runs_here(&self) -> bool {
        self.p.connect.plays_on().borrow().as_ref().is_none_or(|p| p.cast)
    }

    /// Listening privately: nobody can see this queue, so nobody's in it.
    fn is_private(&self) -> bool {
        self.who().is_none_or(|w| !self.p.scrobbles.shares(&w))
    }

    fn is_visited(&self) -> bool {
        self.p.in_use.borrow().account.is_none()
    }

    /// Listening costs little: not on mobile data, or plugged in.
    fn is_cheap(&self) -> bool {
        !self.p.status.now().metered || plugged_in()
    }

    /// Someone could ask to join: they can see it's playing.
    fn is_findable(&self, i: &Inside) -> bool {
        let lately = Duration::from_millis(PAUSED_MS.unsigned_abs());
        i.guest.is_none()
            && self.runs_here()
            && !self.is_private()
            && !self.p.queue.shown().queue.is_empty()
            && i.played_at.is_some_and(|at| at.elapsed() < lately)
    }

    fn changed(&self) {
        self.dirty.notify_one();
    }

    /// Tells everyone here who wants to know who's in.
    fn publish(&self, i: &Inside) {
        self.set_members(i.members.iter().filter(|m| m.ok).cloned().collect());
    }

    fn set_members(&self, now: Arc<[Member]>) {
        if self.members.send_if_modified(|m| std::mem::replace(m, now.clone()) != now) {
            self.p.connect.report_soon();
            self.p.own.changed(false);
        }
    }

    fn set_requests(&self, now: Vec<Request>) {
        if self.requests.send_if_modified(|r| (**r != *now).then(|| *r = now.into()).is_some()) {
            self.p.connect.report_soon();
        }
    }

    fn without(&self, session: &str) {
        // Not in one: it can't be changed while it's looked at.
        let left = self.requests.borrow().iter().filter(|r| r.session != session).cloned().collect();
        self.set_requests(left);
    }

    // -- the server

    fn heard(&self, all: &[Playlist]) {
        let mut i = lock(&self.inside);
        let Some(who) = self.who().filter(|_| i.guest.is_none()) else { return };
        let posts = posts(all);
        if let Some(a) = &i.asking {
            let (user, session) = (a.someone.user.clone(), a.ask.session.clone());
            let theirs = posts.iter().filter(|p| same_user(&p.owner, &user));
            for (p, room) in theirs.filter_map(|p| Some((p, p.note.room.as_ref()?))) {
                if self.answered(&mut i, &session, &p.owner, Some(&p.id), room) {
                    break;
                }
            }
        }
        if i.guest.is_none() && self.runs_here() {
            self.host(&mut i, &who, &posts);
        }
    }

    async fn refresh(&self) {
        let Some(who) = self.who().filter(|_| self.p.status.online()) else { return };
        let room = {
            let mut i = lock(&self.inside);
            i.fetched = Some(Instant::now());
            i.guest.as_ref().map(|g| (g.ask.session.clone(), g.room.clone()))
        };
        let looked = match room {
            Some((session, Some(id))) => match self.p.clients.of(&who).strict.playlist(&id).await {
                Ok(p) => {
                    let note = p.comment.as_deref().and_then(ShareNote::from_comment);
                    self.heard_room(&session, note.and_then(|n| n.room));
                    Ok(())
                }
                Err(e) if e.not_found() => {
                    self.heard_room(&session, None);
                    Ok(())
                }
                Err(e) => Err(e),
            },
            room => match self.p.listing.refresh().await {
                Ok(l) if l.kept => Ok(()),
                Ok(l) => {
                    if let Some((session, _)) = room {
                        // The music's changed devices, and their list turns up once it's there.
                        self.find_room(&session, &l.playlists);
                    }
                    Ok(())
                }
                Err(e) => Err(e),
            },
        };
        if let Err(e) = looked {
            log::info!("couldn't look for a shared queue: {e}");
        }
    }

    fn find_room(&self, session: &str, all: &[Playlist]) {
        let found = {
            let mut i = lock(&self.inside);
            let Some(g) = i.guest.as_mut().filter(|g| g.ask.session == session) else { return };
            let is = |p: &Post| {
                let room = p.note.room.as_ref().filter(|r| r.moved_to.is_none());
                same_user(&p.owner, &g.user) && room.is_some_and(|r| r.members.iter().any(|m| m.session == session))
            };
            let Some(found) = posts(all).into_iter().find(is) else { return };
            g.room = Some(found.id);
            found.note.room
        };
        self.heard_room(session, found);
    }

    fn note(&self, i: &Inside) -> Option<ShareNote> {
        let key = self.key.get().cloned();
        if let Some(g) = &i.guest {
            let ops = lock(&g.asked).ops.clone();
            return Some(ShareNote::ask(Ask { ops, beat: i.beat, key, ..g.ask.clone() }));
        }
        if let Some(a) = &i.asking {
            return Some(ShareNote::ask(Ask { beat: i.beat, key, ..a.ask.clone() }));
        }
        (!i.members.is_empty()).then(|| ShareNote::room(self.room(i)))
    }

    fn room(&self, i: &Inside) -> Room {
        Room {
            device: self.p.connect.id().to_owned(),
            members: i.members.clone(),
            state: self.p.connect.shared_state(BEFORE, AFTER, None, i.ended).unwrap_or_default(),
            beat: i.beat,
            key: self.key.get().cloned(),
            rev: 0,
            tag: i.near.tag.clone(),
            played: i.plays.iter().cloned().collect(),
            moved_to: None,
        }
    }

    fn numbered(i: &mut Inside, mut note: ShareNote) -> ShareNote {
        if let Some(room) = &mut note.room {
            i.rev += 1;
            room.rev = i.rev;
        }
        note
    }

    /// Everyone this device's notes are for has a line, and has all they say.
    fn everyone_heard(i: &Inside) -> bool {
        let Some(sent) = &i.sent else { return false };
        let has = |session: &str| i.lines.get(session).is_some_and(|l| l.told.is_some());
        if let Some(g) = &i.guest {
            return has(&g.ask.session);
        }
        // Who's in is for the server too: it's what says so to anyone who loses their line.
        let known = sent.room.as_ref().is_some_and(|r| who_is_in(&r.members).eq(who_is_in(&i.members)));
        known && !i.members.is_empty() && i.members.iter().all(|m| has(&m.session))
    }

    fn say_directly(&self) {
        let mut i = lock(&self.inside);
        if i.lines.is_empty() {
            return;
        }
        let Some(note) = self.note(&i) else { return };
        let numbered = Self::numbered(&mut i, note.clone());
        let Inside { lines, near, members, .. } = &mut *i;
        let turned_away = |session: &String| members.iter().any(|m| m.session == *session && !m.ok);
        // Whoever's still waiting to be let in hears nothing of it.
        for (session, line) in lines.iter_mut().filter(|(session, _)| !near.knocks.contains_key(*session)) {
            if !line.told.as_ref().is_some_and(|told| same(told, &note)) {
                line.told = Some(note.clone());
                // A no is the last they hear of this queue.
                let last = turned_away(session);
                line.out.send_modify(|o| {
                    o.note = Some(numbered.clone());
                    o.leaving |= last;
                });
            }
        }
    }

    async fn write(&self) {
        // What an earlier run left goes before anything new is made.
        _ = self.sweeping.subscribe().wait_for(|n| *n == 0).await;
        let (own_box, note, numbered, news) = {
            let mut i = lock(&self.inside);
            let Some(note) = self.note(&i) else { return };
            // It's told once it can be.
            let Some(who) = self.who().filter(|_| self.p.status.online()) else { return };
            if i.sent.as_ref().is_some_and(|was| same(was, &note)) {
                return;
            }
            let client = self.p.clients.of(&who);
            let own_box = i.note_box.get_or_insert_with(|| Arc::new(ShareBox::new(client, true, None))).clone();
            // Only a sign of life is no news, nor what everyone's been told.
            let news = i.sent.as_ref().is_none_or(|was| !same(&still(was), &still(&note)) && !Self::everyone_heard(&i));
            let numbered = Self::numbered(&mut i, note.clone());
            (own_box, note, numbered, news)
        };
        let put = match numbered.to_comment() {
            Ok(comment) => own_box.put(&comment, news).await,
            Err(e) => return log::warn!("a shared queue can't be written down: {e}"),
        };
        match put {
            Ok(()) => {
                let mut i = lock(&self.inside);
                if i.note_box.as_ref().is_some_and(|b| Arc::ptr_eq(b, &own_box)) {
                    i.sent = Some(note);
                }
            }
            Err(e) => {
                log::info!("couldn't write down a shared queue: {e}");
                tokio::time::sleep(self.p.pace.of(RETRY)).await;
                self.changed();
            }
        }
    }

    /// This device is done with its list, and with everyone who has a line to it, but for those still waiting to be let in.
    fn close_box(&self, i: &mut Inside) {
        let waits = |session: &String| i.near.knocks.contains_key(session);
        i.lines.retain(|session, _| waits(session));
        i.keys.retain(|session, _| waits(session));
        i.heard_from.retain(|session, _| waits(session));
        i.sent = None;
        let Some(b) = i.note_box.take() else { return };
        i.untidy |= !self.p.status.online();
        self.closes(async move { b.close().await });
    }

    /// Quitting waits for `end`, for a moment.
    fn closes(&self, end: impl Future<Output = ()> + Send + 'static) {
        let Some(me) = self.me.upgrade() else { return };
        self.closing.send_modify(|n| *n += 1);
        let end = async move {
            let _one = Counts(&me.closing);
            end.await;
        };
        self.p.work.spawn(end).detach();
    }

    /// What an earlier run of this device left on the server goes, if it was cut off part-way.
    pub(crate) fn sweep(&self) {
        let (Some(who), Some(me)) = (self.who(), self.me.upgrade()) else { return };
        self.sweeping.send_modify(|n| *n += 1);
        let client = self.p.clients.of(&who);
        let sweep = async move {
            let swept = {
                let _one = Counts(&me.sweeping);
                me.sweep_up(&client).await
            };
            let blank = match swept {
                Ok(blank) if blank.is_empty() => return,
                Ok(blank) => blank,
                Err(e) => {
                    log::info!("couldn't clear up after a shared queue: {e}");
                    lock(&me.inside).untidy = true;
                    return;
                }
            };
            let wait = me.p.pace.limit(JUST_MADE);
            let me = Arc::downgrade(&me);
            tokio::time::sleep(wait).await;
            if me.upgrade().is_none_or(|me| me.who().as_ref() != Some(client.who())) {
                return;
            }
            if let Err(e) = sweep_blank(&client, &blank).await {
                log::info!("couldn't clear up a list that says nothing: {e}");
            }
        };
        self.p.work.spawn(sweep).detach();
    }

    /// Those of this person's that say nothing are left alone for now, and given back: a list is made before it says
    /// anything, so one may be another of their devices' that's doing that right now.
    async fn sweep_up(&self, client: &Client) -> Result<Vec<Blank>, seidr_core::server::Error> {
        let mut blank = vec![];
        for p in lists_of(client).await? {
            let comment = p.comment.as_deref().unwrap_or_default();
            if trim(comment).is_empty() {
                blank.push(Blank::of(&p));
                continue;
            }
            let note = ShareNote::from_comment(comment);
            let device = note
                .as_ref()
                .and_then(|n| n.ask.as_ref().map(|a| &a.device).or_else(|| n.room.as_ref().map(|r| &r.device)));
            let is_read = || lock(&self.moved).iter().any(|b| b.id().as_ref() == Some(&p.id));
            if device.is_some_and(|d| d == self.p.connect.id()) && !is_read() {
                sweep_away(client, &p.id).await;
            }
        }
        Ok(blank)
    }

    // -- direct lines (the same notes, over the network or Bluetooth)

    /// The key of whoever was let in as `session`: what a line from them is made with.
    pub(crate) fn key_of(&self, session: &str) -> Option<Vec<u8>> {
        key_bytes(lock(&self.inside).keys.get(session)?)
    }

    /// Someone who's in has got through. Done when they've gone.
    pub(crate) async fn serve(
        self: &Arc<Self>,
        session: &str,
        mouth: Mouth,
        ear: Ear,
        caller: Option<&Caller>,
    ) -> Result<(), Trouble> {
        self.carry(session, mouth, ear, true, caller).await
    }

    /// Runs a line until it drops: this one's notes go out on it, and theirs come in.
    pub(super) async fn carry(
        self: &Arc<Self>,
        session: &str,
        mut mouth: Mouth,
        mut ear: Ear,
        hosted: bool,
        // Whoever has called over the network, to be let in once it's really them.
        caller: Option<&Caller>,
    ) -> Result<(), Trouble> {
        // The handshake doesn't show whose key they have, and what they say does. A guest speaks first: until then the line
        // that's there stays, as anyone on the server can read what a session is called.
        let mut first = if hosted { Some(ear.next_within(FIRST).await?) } else { None };
        let (n, mut out) = {
            let mut i = lock(&self.inside);
            let wanted = if hosted {
                // Or already told no, and yet to hear it.
                i.members.iter().any(|m| m.session == session) || i.near.knocks.contains_key(session)
            } else {
                i.guest.as_ref().is_some_and(|g| g.ask.session == session)
                    || i.asking.as_ref().is_some_and(|a| a.ask.session == session)
            };
            if !wanted {
                return Err(Trouble::Unexpected);
            }
            i.line_count += 1;
            let (n, line) = (i.line_count, watch::Sender::new(Out::default()));
            let out = line.subscribe();
            // One that was there before hangs up: it was dying.
            i.lines.insert(session.to_owned(), Line { n, out: line, told: None });
            if hosted {
                i.heard_from.insert(session.to_owned(), Instant::now());
            }
            (n, out)
        };
        ear.trust();
        caller.into_iter().for_each(Caller::let_in);
        self.changed();
        log::info!("a direct line for a shared queue is open");
        let speak = async {
            loop {
                if out.changed().await.is_err() {
                    return Ok(());
                }
                let said = out.borrow_and_update().clone();
                if let Some(note) = said.note {
                    mouth.say(&Message::Shared { note: Box::new(note) }).await?;
                }
                if said.leaving {
                    // Closing at once can lose what was just sent: they hang up when they've read it.
                    mouth.say(&Message::Ended { reason: "left".into() }).await?;
                    tokio::time::sleep(GOODBYE).await;
                    return Ok(());
                }
            }
        };
        let listen = async {
            loop {
                let said = match first.take() {
                    Some(said) => said,
                    None => ear.next().await?,
                };
                match said {
                    Message::Shared { note } if hosted => self.guest_says(session, *note),
                    Message::Shared { note } => self.host_says(session, note.room),
                    Message::Ended { .. } => {
                        if hosted {
                            let mut i = lock(&self.inside);
                            i.left.insert(session.to_owned());
                            self.gone(&mut i, session);
                        }
                        return Ok(());
                    }
                    _ => {}
                }
            }
        };
        let over = tokio::select! {
            r = speak => r,
            r = listen => r,
        };
        {
            let mut i = lock(&self.inside);
            if i.lines.get(session).is_some_and(|l| l.n == n) {
                i.lines.remove(session);
            }
            // Worth trying again at once.
            i.dialled = None;
            i.near.misses = 0;
        }
        log::info!("a direct line for a shared queue is closed");
        // Back to the server, which may have more to say: that they left, for one.
        self.changed();
        self.news.notify_one();
        over
    }

    fn guest_says(&self, session: &str, note: ShareNote) {
        let mut i = lock(&self.inside);
        i.heard_from.insert(session.to_owned(), Instant::now());
        if let Some(ask) = note.ask {
            self.carry_out(&mut i, session, ask.ops, ask.turns);
        }
    }

    /// What the host's note says, to someone who's in or waiting to be.
    fn host_says(&self, session: &str, room: Option<Room>) {
        let mut i = lock(&self.inside);
        let asked = i.asking.as_ref().filter(|a| a.ask.session == session).map(|a| a.someone.user.clone());
        match (asked, room) {
            (Some(user), Some(room)) => _ = self.answered(&mut i, session, &user, None, &room),
            (Some(_), None) => {}
            (None, room) => {
                drop(i);
                self.heard_room(session, room);
            }
        }
    }

    /// Guest: a line to the device whose queue it is, if it's on the same network, or else near.
    fn reach(&self, i: &mut Inside) {
        let Some(g) = &i.guest else { return };
        let Some(room) = &g.last else { return };
        let Some(key) = room.key.as_deref().and_then(key_bytes) else { return };
        let (device, tag) =
            (room.device.clone(), room.tag.clone().filter(|_| self.p.bluetooth.is_on() && self.may_be_near()));
        let every = self.p.pace.of(i.near.redial(self.p.status.online()));
        let lately = i.dialled.is_some_and(|at| at.elapsed() < every);
        let here = self.p.connect.around().borrow().contains(&device);
        let may = (here || tag.is_some()) && !i.dialling && i.lines.is_empty() && !lately;
        let Some(me) = self.me.upgrade().filter(|_| may) else { return };
        let session = g.ask.session.clone();
        (i.dialled, i.dialling) = (Some(Instant::now()), true);
        let dial = async move {
            let mut line = if here { me.p.connect.dial_share(&device, &session, &key).await } else { None };
            if let (None, Some(tag)) = (&line, tag) {
                match me.p.bluetooth.find(&tag).await {
                    Some(spot) => {
                        let called = me.call(&spot, Some((&session, &key))).await;
                        let called = called.inspect_err(|e| log::info!("no line to the host over Bluetooth: {e}"));
                        line = called.ok().map(|(mouth, ear, _)| (mouth, ear));
                    }
                    None => lock(&me.inside).near.misses += 1,
                }
            }
            lock(&me.inside).dialling = false;
            if let Some((mouth, ear)) = line
                && let Err(e) = me.carry(&session, mouth, ear, false, None).await
            {
                log::info!("the line to a shared queue went: {e}");
            }
        };
        self.p.work.spawn(dial).detach();
    }

    // -- host

    fn host(&self, i: &mut Inside, who: &Who, posts: &[Post]) {
        let (me, now) = (&who.login.username, now_ms());
        let waiting = self.requests.borrow().to_vec();
        let owners =
            waiting.iter().map(|r| (&r.session, &r.user)).chain(i.members.iter().map(|m| (&m.session, &m.user)));
        let owners = owners.map(|(session, user)| (session.clone(), user.clone())).collect();
        let asks: Vec<(&str, &Ask)> = asks(posts, me, &owners)
            .into_iter()
            .filter(|(_, a)| {
                let is_in = i.members.iter().any(|m| m.session == a.session);
                let quiet = if is_in { MEMBER_QUIET_MS } else { QUIET_MS };
                !i.left.contains(&a.session) && now.saturating_sub(a.beat).saturating_abs() < quiet
            })
            .collect();
        for m in i.members.clone() {
            let ask = asks.iter().find(|(user, a)| a.session == m.session && same_user(user, &m.user));
            let Some((_, a)) = ask else {
                if i.listed.contains(&m.session) && !i.lines.contains_key(&m.session) {
                    i.missing.entry(m.session).or_insert_with(Instant::now);
                } else {
                    i.missing.remove(&m.session);
                }
                continue;
            };
            i.missing.remove(&m.session);
            i.listed.insert(m.session.clone());
            if let Some(key) = &a.key {
                i.keys.insert(m.session.clone(), key.clone());
            }
            if m.kid && a.kid_of.as_deref().is_some_and(|of| same_user(of, me)) {
                self.is_ours(i, &m.session);
            }
            if m.ok {
                self.carry_out(i, &m.session, a.ops.clone(), a.turns);
            }
        }
        // Another of this person's devices may have answered already: they can all see it.
        let here = self.p.connect.id();
        let others = posts.iter().filter(|p| same_user(&p.owner, me)).filter_map(|p| p.note.room.as_ref());
        let answered: HashSet<&str> = others
            .filter(|r| r.device != here)
            .flat_map(|r| &r.members)
            .chain(&i.members)
            .map(|m| m.session.as_str())
            .collect();
        // Listening privately, nobody's asked about, and they hear nothing back.
        let private = self.is_private();
        let open: Vec<(String, Ask)> = asks
            .iter()
            .filter(|(_, a)| !private && a.to_device == here && !answered.contains(a.session.as_str()))
            .map(|(user, a)| ((*user).to_owned(), (*a).clone()))
            .collect();
        i.askers = open.iter().map(|(_, a)| (a.session.clone(), a.clone())).collect();
        // Ready for when they're let in: they may be quick.
        for (_, a) in &open {
            if !i.near.knocks.contains_key(&a.session) {
                i.keys.extend(a.key.clone().map(|key| (a.session.clone(), key)));
            }
            i.listed.insert(a.session.clone());
        }
        let mut waiting: Vec<Request> = waiting;
        waiting.retain(|r| i.askers.contains_key(&r.session) || i.near.knocks.contains_key(&r.session));
        let unasked = self.is_anyones();
        let mut straight_in = vec![];
        for (user, a) in open {
            if waiting.iter().any(|r| r.session == a.session) {
                continue;
            }
            let kid = a.kid_of.is_some() || self.is_own_kid(&user);
            let request = Request { session: a.session, user, kid };
            if unasked { straight_in.push(request) } else { waiting.push(request) }
        }
        self.set_requests(waiting);
        for r in straight_in {
            self.admit(i, r);
        }
    }

    /// Some queues are, and nobody's asked about who joins: Home Assistant's.
    fn is_anyones(&self) -> bool {
        self.p.connect.visit().borrow().as_ref().is_some_and(|v| v.open)
    }

    /// A kid this grown-up looks after, on this computer.
    fn is_own_kid(&self, user: &str) -> bool {
        let id = self.p.in_use.borrow().account.as_ref().and_then(|w| w.id().cloned());
        let kids = id.zip(self.p.accounts.upgrade()).map(|(id, a)| a.with(&id)).unwrap_or_default();
        kids.iter().any(|a| !a.guest && a.kid_of.is_some() && same_user(&a.username, user))
    }

    /// Lets someone who's asked in, or not.
    pub fn answer(&self, session: &str, let_in: bool) {
        let mut i = lock(&self.inside);
        let Some(r) = self.requests.borrow().iter().find(|r| r.session == session).cloned() else { return };
        self.without(session);
        if !self.runs_here() {
            return self.p.connect.tell_host(RemoteOp::Answer { session: r.session, let_in });
        }
        if let_in {
            return self.admit(&mut i, r);
        }
        let ask = i.near.knocks.remove(&r.session).or_else(|| i.askers.get(&r.session).cloned());
        let device = ask.map(|a| a.device).unwrap_or_default();
        i.members.push(Member { kid: r.kid, ok: false, ..Member::new(r.session, r.user, device) });
        self.changed();
    }

    fn admit(&self, i: &mut Inside, r: Request) {
        self.stop(i);
        self.without(&r.session);
        let ask = i.near.knocks.remove(&r.session).or_else(|| i.askers.get(&r.session).cloned()).unwrap_or_default();
        let (device, kid_of) = (ask.device, ask.kid_of);
        i.heard_from.insert(r.session.clone(), Instant::now());
        let me = self.who().map(|w| w.login.username).unwrap_or_default();
        if self.is_own_kid(&r.user) || kid_of.is_some_and(|of| same_user(&of, &me)) {
            self.is_ours(i, &r.session);
        }
        // Again from the same device: their last visit ended badly.
        i.members.retain(|m| m.device != device || !same_user(&m.user, &r.user));
        i.members.push(Member { kid: r.kid, since: now_ms(), ..Member::new(r.session, r.user.clone(), device) });
        self.publish(i);
        self.changed();
        self.be_near(i);
        self.say(Share::Joined, &r.user);
        if r.kid {
            self.clean_up();
        }
        log::info!("{} joined", if r.kid { "a kid" } else { "someone" });
    }

    fn is_ours(&self, i: &mut Inside, session: &str) {
        if !i.ours.insert(session.to_owned()) || !self.is_visited() {
            // Anywhere else, every sync keeps it.
            return;
        }
        let kids = self.p.kids.clone();
        let look = async move {
            if let Err(e) = kids.keep_own().await {
                log::info!("the songs approved for kids not fetched: {e}");
            }
        };
        self.p.work.spawn(look).detach();
    }

    /// A kid's listening now, so clean mode goes on, until they've gone. Not with nothing approved: that would be silence.
    fn clean_up(&self) {
        let Some(me) = self.me.upgrade() else { return };
        let clean = async move {
            let kids = &me.p.kids;
            // Whoever sent the music keeps it clean, from their own device.
            let grown_up = me.p.in_use.borrow().account.as_ref().is_some_and(|w| !w.login.is_limited());
            if !grown_up || me.p.connect.was_sent() || kids.clean().borrow().on {
                return;
            }
            if kids.for_their_kids().is_none() {
                _ = kids.keep_own().await;
            }
            let any = kids.for_their_kids().is_some_and(|k| !k.lists().approved.is_empty());
            if !any || !kids.clean_on(true).await {
                return log::info!("no songs approved here, so no clean mode");
            }
            lock(&me.inside).cleaned = true;
            me.say(Share::CleanModeOn, "");
        };
        self.p.work.spawn(clean).detach();
    }

    /// They've left, or have read that the answer's no.
    fn gone(&self, i: &mut Inside, session: &str) {
        let Some(at) = i.members.iter().position(|m| m.session == session) else { return };
        let m = i.members.remove(at);
        i.listed.remove(session);
        i.ours.remove(session);
        i.heard_from.remove(session);
        i.missing.remove(session);
        i.lines.remove(session);
        if m.ok {
            self.say(Share::Left, &m.user);
        }
        self.after_removal(i);
    }

    fn after_removal(&self, i: &mut Inside) {
        self.publish(i);
        if i.members.is_empty() { self.close_box(i) } else { self.changed() }
    }

    /// Private listening has gone on.
    fn go_private(&self) {
        let mut i = lock(&self.inside);
        Self::hang_up(&mut i);
        self.be_near(&mut i);
        if self.runs_here() {
            self.set_requests(vec![]);
        }
        if i.members.iter().any(|m| m.ok) {
            log::info!("private listening: everyone's let go");
            i.members.iter_mut().for_each(|m| m.ok = false);
            self.after_removal(&mut i);
        }
    }

    /// Takes someone out of the queue that plays here.
    pub(crate) fn take_out(&self, session: &str) {
        let mut i = lock(&self.inside);
        i.members.iter_mut().filter(|m| m.session == session).for_each(|m| m.ok = false);
        self.after_removal(&mut i);
    }

    /// Takes someone out of this device's queue, wherever it plays.
    pub fn remove(&self, session: &str) {
        if self.runs_here() {
            self.take_out(session);
        } else {
            self.p.connect.tell_host(RemoteOp::LetGo { session: Some(session.to_owned()) });
        }
    }

    /// Whatever this device's queue was shared as is over. Everyone in it sees the list go.
    fn stop_hosting(&self, i: &mut Inside) {
        if i.members.is_empty() {
            return;
        }
        let sessions: Vec<String> = i.members.drain(..).map(|m| m.session).collect();
        i.left.extend(sessions);
        i.missing.clear();
        i.listed.clear();
        i.ours.clear();
        i.plays.clear();
        self.publish(i);
        self.close_box(i);
    }

    // -- the queue changing devices

    /// This queue's music is on its way to `device`, and everyone in it with it. None: it's over, for them too.
    pub(crate) fn move_to(&self, device: Option<&str>) {
        let mut i = lock(&self.inside);
        let Some(device) = device.filter(|_| i.members.iter().any(|m| m.ok)) else {
            return self.stop_hosting(&mut i);
        };
        let last = Room { moved_to: Some(device.to_owned()), ..self.room(&i) };
        let last = Self::numbered(&mut i, ShareNote::room(last));
        let near = &i.near;
        let theirs: Vec<String> = i.lines.keys().filter(|s| !near.knocks.contains_key(*s)).cloned().collect();
        for line in theirs.iter().filter_map(|session| i.lines.remove(session)).collect::<Vec<_>>() {
            line.out.send_modify(|o| o.note = Some(last.clone()));
            line.leave();
        }
        if let Some(b) = i.note_box.take() {
            let (stays, me) = (self.p.pace.limit(MOVED), self.me.clone());
            lock(&self.moved).push(b.clone());
            self.closes(async move {
                if let Some(comment) = last.to_comment().ok()
                    && let Err(e) = b.put(&comment, true).await
                {
                    log::info!("couldn't say where a shared queue went: {e}");
                }
                tokio::time::sleep(stays).await;
                b.close().await;
                if let Some(me) = me.upgrade() {
                    lock(&me.moved).retain(|m| !Arc::ptr_eq(m, &b));
                }
            });
        }
        self.stop_hosting(&mut i);
    }

    /// They were in the queue where it last played.
    pub(crate) fn adopt(&self, them: Vec<Member>) {
        let mut i = lock(&self.inside);
        let them: Vec<Member> = them.into_iter().filter(|m| m.ok).collect();
        if them.is_empty() {
            return;
        }
        for m in &them {
            i.heard_from.insert(m.session.clone(), Instant::now());
            i.left.remove(&m.session);
        }
        i.members.retain(|m| them.iter().all(|t| t.session != m.session));
        i.members.extend(them);
        self.publish(&i);
        self.changed();
        self.news.notify_one();
    }

    /// This device's queue plays on another, which says who's in it and who's asking.
    pub(crate) fn mirror(&self, members: Vec<Member>, requests: Vec<Request>) {
        let _turn = lock(&self.inside);
        self.set_requests(requests);
        let now: Arc<[Member]> = members.into_iter().filter(|m| m.ok).collect();
        let was = self.members.borrow().clone();
        let kid = now.iter().any(|m| m.kid && was.iter().all(|w| w.session != m.session));
        self.set_members(now);
        if kid {
            self.clean_up();
        }
    }

    // -- carrying out what they ask

    /// `turns`: their [`Ask::turns`].
    fn carry_out(&self, i: &mut Inside, session: &str, ops: Vec<NumberedOp>, turns: bool) {
        let Some(m) = i.members.iter().find(|m| m.session == session && m.ok).cloned() else { return };
        let mut todo: Vec<NumberedOp> = ops.into_iter().filter(|o| o.n > m.ack).collect();
        todo.sort_by_key(|o| o.n);
        let Some(last) = todo.last().map(|o| o.n) else { return };
        let mut no = m.no.clone();
        for NumberedOp { n, o } in todo {
            let why = if m.kid { self.apply_kids(i, o, &m, turns) } else { self.apply(i, o, &m) };
            no = why.map(|why| Refusal { n, why: why.into() }).or(no);
        }
        for m in i.members.iter_mut().filter(|m| m.session == session) {
            (m.ack, m.no) = (last, no.clone());
        }
        self.publish(i);
        self.changed();
    }

    /// Whether `song` would play here: with no server, only what's downloaded.
    fn plays_here(&self, song: &str) -> bool {
        self.p.status.online() || self.p.sound.songs().file(song).is_some()
    }

    /// Does it. Why not, if some of what it adds had to be left out.
    fn apply(&self, i: &Inside, mut op: ShareOp, m: &Member) -> Option<&'static str> {
        if let ShareOp::Volume { volume, step } = op {
            let told = i.sent.as_ref().and_then(|n| n.room.as_ref()).map(|r| r.state.volume);
            self.p.connect.set_volume_of(&*self.p.queue.player(), volume, step, told);
            return None;
        }
        let mut no = None;
        let songs = matches!(op, ShareOp::Set { .. } | ShareOp::Add { .. });
        if let ShareOp::Set { entries, .. } | ShareOp::Add { entries, .. } = &mut op {
            let rules = self.p.kids.visiting();
            entries.retain(|e| {
                let approved = rules.as_ref().is_none_or(|r| r.playable(&e.song_id));
                if !approved {
                    no = Some(NO_APPROVAL);
                } else if !self.plays_here(&e.song_id) {
                    no = no.or(Some(NO_SIGNAL));
                } else {
                    return true;
                }
                false
            });
            entries.truncate(MAX_SET);
        }
        self.p.queue.carry_out(op, Some(&m.user));
        if songs {
            self.go_over();
        }
        no
    }

    /// Clean mode, or a report, may have something against what's just been put in.
    fn go_over(&self) {
        if !self.is_visited() {
            self.p.queue.rules_changed();
        }
    }

    /// On the list a kid in this queue goes by. This grown-up's own kids: theirs. Anyone else's: their own device's, and
    /// this one's while clean mode is on.
    fn is_approved(&self, i: &Inside, song: &str, m: &Member) -> bool {
        let kids = &self.p.kids;
        (!i.ours.contains(&m.session) || kids.for_their_kids().is_some_and(|r| r.playable(song)))
            && kids.may_play(song)
            && kids.visiting().is_none_or(|r| r.playable(song))
    }

    /// A kid may only add approved songs, a few at a time and in turns, and take back their own.
    fn apply_kids(&self, i: &Inside, op: ShareOp, m: &Member, turns: bool) -> Option<&'static str> {
        let mut no = None;
        match op {
            ShareOp::Add { entries, .. } => {
                let kids: Vec<&str> = i.members.iter().filter(|m| m.kid).map(|m| m.user.as_str()).collect();
                for e in entries {
                    let may = self.p.queue.kid_may(&e, &m.user);
                    if may != KidAnswer::Ok {
                        no = kid_refusal(may, turns).or(no);
                    } else if !self.is_approved(i, &e.song_id, m) {
                        no = Some(NO_APPROVAL);
                    } else if !self.plays_here(&e.song_id) {
                        no = Some(NO_SIGNAL);
                    } else if self.p.queue.kid_adds(e, &m.user, &kids) == KidAnswer::Ok {
                        self.go_over();
                    }
                }
            }
            ShareOp::Remove { keys } => {
                for key in keys {
                    let shown = self.p.queue.shown();
                    let by = shown.queue.place(&key).and_then(|at| shown.queue.entries()[at].by.clone());
                    if by.is_some_and(|by| same_user(&by, &m.user)) {
                        self.p.queue.carry_out(ShareOp::Remove { keys: vec![key] }, Some(&m.user));
                    }
                }
            }
            _ => {}
        }
        no
    }

    // -- asking

    /// Asks to join `to`'s queue. Whoever's in this device's is let go.
    pub fn ask(&self, to: Someone) {
        let Some(who) = self.p.in_use.borrow().account.clone().filter(|w| !w.login.guest) else { return };
        let mut i = lock(&self.inside);
        if i.asking.is_some() || i.guest.is_some() {
            return;
        }
        self.refused.send_replace(None);
        let spot = i.near.spot_of(&to.device_id);
        if spot.is_none() && !self.p.status.online() {
            return self.was_refused(&to, Share::CantReach);
        }
        self.stop_hosting(&mut i);
        self.close_box(&mut i);
        i.beat = now_ms();
        let ask = Ask {
            session: crate::connect::new_id(),
            device: self.p.connect.id().to_owned(),
            to_user: to.user.clone(),
            to_device: to.device_id.clone(),
            kid_of: who.login.kid_of.clone(),
            turns: true,
            ..Ask::default()
        };
        if let Some(spot) = spot {
            self.ask_near(who, ask.session.clone(), spot);
        }
        self.asking.send_replace(Some(to.clone()));
        i.asking = Some(Asking { someone: to, ask, since: Instant::now() });
        self.changed();
        self.look(&mut i);
    }

    /// Asking `who` came to nothing.
    fn was_refused(&self, who: &Someone, why: Share) {
        let say = Say::Share(why, who.user.clone());
        if self.showing.load(Ordering::SeqCst) > 0 {
            self.refused.send_replace(Some((who.device_id.clone(), self.p.connect.words(&say))));
        } else {
            self.p.connect.say(&say);
        }
    }

    pub fn stop_asking(&self) {
        self.stop(&mut lock(&self.inside));
    }

    fn stop(&self, i: &mut Inside) -> Option<Someone> {
        let a = i.asking.take()?;
        self.asking.send_replace(None);
        self.close_box(i);
        Some(a.someone)
    }

    /// What `owner`'s room says of this one's asking, as `session`. `list`: where it is on the server. False if it says
    /// nothing yet.
    fn answered(&self, i: &mut Inside, session: &str, owner: &str, list: Option<&str>, room: &Room) -> bool {
        let Some(m) = room.members.iter().find(|m| m.session == session) else { return false };
        if m.ok {
            self.enter(i, owner, list, room.clone(), m.kid);
        } else if let Some(someone) = self.stop(i) {
            self.was_refused(&Someone { user: owner.to_owned(), ..someone }, Share::Declined);
        }
        true
    }

    // -- guest

    fn enter(&self, i: &mut Inside, owner: &str, list: Option<&str>, room: Room, kid: bool) {
        let Some(who) = self.p.in_use.borrow().account.clone() else { return };
        let (Some(a), Some(me)) = (i.asking.take(), self.me.upgrade()) else { return };
        let limited = who.login.is_kid() || kid;
        let asked: Arc<Mutex<Asked>> = Arc::default();
        let (sharing, to) = (self.me.clone(), asked.clone());
        let ask = move |op, before: &seidr_core::queue::Queue| {
            let all = asks::said(&op, before, MAX_SET, |_| false);
            if limited && all.iter().any(|o| !matches!(o, ShareOp::Add { .. } | ShareOp::Remove { .. })) {
                return None;
            }
            let n = all.into_iter().fold(None, |_, o| Some(lock(&to).add(o)));
            sharing.upgrade()?.changed();
            n
        };
        let remote = Arc::new(Remote::new(Box::new(ask), self.p.pace.limit(ACK), true));
        let session = a.ask.session.clone();
        // From here on this device's own queue isn't what the others are told of.
        self.in_anothers.store(true, Ordering::SeqCst);
        i.guest = Some(Guest {
            user: owner.to_owned(),
            room: list.map(Into::into),
            ask: a.ask,
            limited,
            on_computer: a.someone.kind == COMPUTER,
            remote: remote.clone(),
            asked,
            last: None,
            heard: Instant::now(),
            logged: HashSet::new(),
            gone: false,
            moving: false,
            told_no: 0,
        });
        self.asking.send_replace(None);
        let (user, owner) = (who.login.username.clone(), owner.to_owned());
        let enter = async move {
            // Its music stops, wherever it is, and waits here.
            me.p.own.step_away();
            while me.p.connect.is_moving() {
                tokio::time::sleep(me.p.pace.of(GATHER)).await;
            }
            me.p.connect.put_away().await;
            let mut i = lock(&me.inside);
            let is_in = |i: &Inside| i.guest.as_ref().is_some_and(|g| g.ask.session == session);
            if !is_in(&i) {
                return;
            }
            // First, so there's something to show.
            me.hear_room(&mut i, Some(room));
            if !is_in(&i) {
                return;
            }
            let messages = me.p.connect.clone();
            let say = move |no| {
                let what = match no {
                    CantDo::OnlyAdd => Share::OnlyAdd,
                    CantDo::AlreadyThere => Share::AlreadyThere,
                    CantDo::TooMany => Share::TooMany,
                };
                messages.say(&Say::Share(what, String::new()));
            };
            let guest = queue::Guest { user, limited, say: Arc::new(say) };
            me.p.queue.go_away(remote.clone(), remote.as_said(), Whose::Theirs(guest));
            me.tell_joined(&i);
            me.say(Share::YouJoined, &owner);
        };
        self.p.work.spawn(enter).detach();
    }

    pub(crate) fn heard_room(&self, session: &str, room: Option<Room>) {
        let mut i = lock(&self.inside);
        if i.guest.as_ref().is_some_and(|g| g.ask.session == session) {
            self.hear_room(&mut i, room);
        }
    }

    fn hear_room(&self, i: &mut Inside, room: Option<Room>) {
        let has_line = !i.lines.is_empty();
        let Some(g) = &mut i.guest else { return };
        let user = g.user.clone();
        // The server's copy of what came straight over, or of something since.
        if let (Some(new), Some(last)) = (&room, &g.last)
            && new.rev < last.rev
        {
            return;
        }
        let mine = room.as_ref().and_then(|r| r.members.iter().find(|m| m.session == g.ask.session)).cloned();
        let (room, m) = match (room, mine) {
            (Some(room), Some(m)) => (room, m),
            // They're right here: the server's behind.
            (None, _) if has_line => return,
            // Twice, in case that was a slip of the server's.
            _ if !std::mem::replace(&mut g.gone, true) => return self.look_in(AGAIN),
            _ => {
                self.leave_now(i);
                return self.say(Share::Ended, &user);
            }
        };
        g.gone = false;
        if !m.ok {
            self.leave_now(i);
            return self.say(Share::Removed, &user);
        }
        self.log_plays(g, &room);
        if room.moved_to.is_some() {
            return self.moved(g);
        }
        if g.last.as_ref() == Some(&room) {
            return;
        }
        // The next device says who's in it before it has the songs.
        if g.moving && room.state.entries.is_empty() {
            return;
        }
        g.moving = false;
        let was = g.last.replace(room.clone());
        if was.as_ref().is_none_or(|was| was.beat != room.beat || was.state != room.state) {
            g.heard = Instant::now();
        }
        lock(&g.asked).done(m.ack);
        if let Some(no) = m.no.filter(|no| no.n > g.told_no) {
            g.told_no = no.n;
            let why = match no.why.as_str() {
                NO_APPROVAL => Share::NotApproved,
                NO_TURNS => Share::TooMany,
                _ if g.on_computer => Share::NoSignalComputer,
                _ => Share::NoSignal,
            };
            self.say(why, &user);
        }
        let s = &room.state;
        // Both clocks are set by the network. If they aren't, it isn't guessed at.
        let age = now_ms().saturating_sub(s.at);
        let age = if plays(s) && (0..=MAX_AGE_MS).contains(&age) { age } else { 0 };
        let rules = self.p.kids.current();
        let known = was.is_some_and(|was| was.state.entries == s.entries);
        let shown = |e: &seidr_core::connect::QueueEntry| match &rules {
            Some(rules) => rules.queued(e.clone()),
            None => e.clone(),
        };
        let state = State {
            ack: m.ack,
            queue: (!known).then(|| s.entries.iter().map(shown).collect()),
            index: s.index,
            position_ms: s.position_ms + age,
            duration_ms: s.duration_ms,
            play_when_ready: s.play,
            playback_state: s.playback,
            repeat: s.repeat,
            shuffle: s.shuffle,
            volume: s.volume,
            max_volume: s.max_volume,
            volume_steps: s.volume_steps,
            ..State::default()
        };
        let remote = g.remote.clone();
        if self.p.queue.plays_with(&remote) {
            self.p.queue.mirror(|| remote.heard(state));
            self.tell_joined(i);
        } else {
            // On the way in: it's shown once this device's own has been put away.
            remote.heard(state);
        }
        self.reach(i);
    }

    fn tell_joined(&self, i: &Inside) {
        let Some((g, room)) = i.guest.as_ref().and_then(|g| Some((g, g.last.as_ref()?))) else { return };
        let me = room.members.iter().find(|m| m.session == g.ask.session).map(|m| user_key(&m.user));
        let others = room.people().into_iter().filter(|u| Some(user_key(u)) != me).map(Into::into).collect();
        let now = Some(Joined { user: g.user.clone(), others, limited: g.limited });
        self.joined.send_if_modified(|j| std::mem::replace(j, now.clone()) != now);
    }

    /// Looks at the server again in a while.
    fn look_in(&self, wait: Duration) {
        let (me, wait) = (self.me.clone(), self.p.pace.of(wait));
        let look = async move {
            tokio::time::sleep(wait).await;
            me.upgrade().inspect(|m| m.news.notify_one());
        };
        self.p.work.spawn(look).detach();
    }

    /// What's been played counts for this one too.
    fn log_plays(&self, g: &mut Guest, room: &Room) {
        let due: Vec<Played> = owed(room, &g.ask.session, &g.logged).into_iter().cloned().collect();
        let Some(who) = self.p.in_use.borrow().account.clone().filter(|_| !due.is_empty()) else { return };
        let client = self.p.clients.of(&who);
        for p in due {
            g.logged.insert(p.id());
            self.p.scrobbles.log(&client, seidr_core::queue::song_of(&p.key), p.started);
        }
    }

    /// The music's on its way to another device: there as soon as its room is.
    fn moved(&self, g: &mut Guest) {
        // The new one numbers its notes from the start.
        (g.room, g.last, g.moving, g.heard) = (None, None, true, Instant::now());
        let (me, session, every) = (self.me.clone(), g.ask.session.clone(), self.p.pace.of(MOVE_EVERY));
        let until = Instant::now() + self.p.pace.limit(MOVING);
        let look = async move {
            while Instant::now() < until {
                let Some(me) = me.upgrade() else { return };
                let waits = |i: &Inside| i.guest.as_ref().is_some_and(|g| g.ask.session == session && g.last.is_none());
                if !waits(&lock(&me.inside)) {
                    return;
                }
                me.news.notify_one();
                tokio::time::sleep(every).await;
            }
            let Some(me) = me.upgrade() else { return };
            let mut i = lock(&me.inside);
            let Some(g) = i.guest.as_ref().filter(|g| g.ask.session == session && g.last.is_none()) else { return };
            let user = g.user.clone();
            me.leave_now(&mut i);
            me.say(Share::Ended, &user);
        };
        self.p.work.spawn(look).detach();
    }

    /// Back to this device's own queue, or everyone out of it.
    pub fn leave(&self) {
        if self.runs_here() || self.in_anothers() {
            self.let_go();
        } else {
            self.p.connect.tell_host(RemoteOp::LetGo { session: None });
        }
    }

    /// The same, for whoever's queue plays here.
    pub(crate) fn let_go(&self) {
        self.leave_now(&mut lock(&self.inside));
    }

    /// Music is about to play here for another reason: this device isn't anyone's guest any more.
    pub(crate) fn plays_here_now(&self) {
        let mut i = lock(&self.inside);
        if i.guest.is_some() {
            self.leave_now(&mut i);
        }
    }

    fn leave_now(&self, i: &mut Inside) {
        let Some(g) = i.guest.take() else { return self.stop_hosting(i) };
        if let Some(line) = i.lines.remove(&g.ask.session) {
            line.leave();
        }
        self.close_box(i);
        i.dialled = None;
        if self.p.queue.plays_with(&g.remote) {
            // As it was, paused.
            self.p.queue.come_back(None);
        }
        self.joined.send_replace(None);
        // Last: `own` takes over the moment it's so.
        self.in_anothers.store(false, Ordering::SeqCst);
        let own = self.p.own.clone();
        let look = async move {
            own.evaluate();
            own.changed(false);
        };
        self.p.work.spawn(look).detach();
        log::info!("back from somebody else's queue");
    }

    /// How many direct lines there are.
    #[cfg(test)]
    pub(crate) fn lines(&self) -> usize {
        lock(&self.inside).lines.len()
    }

    /// As if they'd gone out of reach of each other.
    #[cfg(test)]
    pub(crate) fn cut(&self) {
        lock(&self.inside).lines.clear();
    }

    /// As an app would that doesn't go by what may be asked.
    #[cfg(test)]
    pub(crate) fn ask_for(&self, op: ShareOp) {
        if let Some(g) = &lock(&self.inside).guest {
            lock(&g.asked).add(op);
        }
        self.changed();
    }

    // -- its loops

    async fn read(self: Arc<Self>) {
        loop {
            self.news.notified().await;
            tokio::time::sleep(self.p.pace.of(GATHER)).await;
            self.refresh().await;
        }
    }

    async fn tell(self: Arc<Self>) {
        loop {
            self.dirty.notified().await;
            let wait = if lock(&self.inside).lines.is_empty() { GATHER } else { SOON };
            tokio::time::sleep(self.p.pace.of(wait)).await;
            if self.key.get().is_none() {
                let needed = {
                    let i = lock(&self.inside);
                    i.guest.is_some() || i.asking.is_some() || !i.members.is_empty()
                };
                if !needed {
                    continue;
                }
                _ = self.key.set(self.p.connect.public_key().await);
            }
            {
                let mut i = lock(&self.inside);
                if self.is_beat_due(&i) {
                    i.beat = now_ms();
                }
            }
            self.say_directly();
            self.unwritten.notify_one();
        }
    }

    async fn write_down(self: Arc<Self>) {
        loop {
            self.unwritten.notified().await;
            // Everyone has it already: the server's copy needn't keep up with every change.
            let since = Instant::now();
            while Self::everyone_heard(&lock(&self.inside)) && since.elapsed() < self.p.pace.of(LAZY) {
                tokio::time::sleep(self.p.pace.of(GATHER)).await;
            }
            self.write().await;
        }
    }

    /// What's played, who's in, and whether others may see it.
    async fn follow(self: Arc<Self>) {
        let (mut shown, mut news) = (self.p.queue.watch(), self.p.queue.news());
        let mut counted = self.p.scrobbles.counted();
        let mut online = self.p.status.watch();
        let mut plays_on = self.p.connect.plays_on();
        let (mut private, mut visitor) = (self.p.listening.private(), self.p.scrobbles.visitor_shares());
        loop {
            tokio::select! {
                r = shown.changed() => {
                    if r.is_err() { return }
                    let playing = shown.borrow_and_update().playing;
                    lock(&self.inside).ended &= !playing;
                    self.changed();
                }
                n = news.recv() => match n {
                    Ok(News::Ended) => lock(&self.inside).ended = !self.p.queue.shown().playing,
                    Ok(News::Seeked { .. }) => self.changed(),
                    Err(broadcast::error::RecvError::Closed) => return,
                    _ => {}
                },
                c = counted.recv() => match c {
                    Ok(c) => {
                        let mut i = lock(&self.inside);
                        if !i.members.is_empty() {
                            i.plays.push_back(Played { key: c.key, started: c.at, counted: now_ms() });
                            while i.plays.len() > PLAYS {
                                i.plays.pop_front();
                            }
                            self.changed();
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                    Err(_) => {}
                },
                r = plays_on.changed() => if r.is_err() { return } else { self.changed() },
                r = private.changed() => if r.is_err() { return } else if self.is_private() { self.go_private() },
                r = visitor.changed() => if r.is_err() { return } else if self.is_private() { self.go_private() },
                r = online.changed() => {
                    if r.is_err() { return }
                    if self.p.status.online() {
                        // It hears what's happened meanwhile.
                        self.changed();
                        let mut i = lock(&self.inside);
                        if i.note_box.is_none() && std::mem::take(&mut i.untidy) {
                            self.sweep();
                        }
                    }
                }
            }
        }
    }

    async fn tick(self: Arc<Self>) {
        loop {
            tokio::time::sleep(self.p.pace.of(TICK)).await;
            self.look(&mut lock(&self.inside));
        }
    }

    fn look(&self, i: &mut Inside) {
        let here = i.guest.is_none() && self.runs_here();
        if here && self.p.queue.shown().playing {
            i.played_at = Some(Instant::now());
        }
        let busy = !i.members.is_empty() || i.asking.is_some() || i.guest.is_some();
        let findable = self.is_findable(i);
        self.wanted.store(busy || findable, Ordering::SeqCst);
        if busy || (findable && self.is_cheap()) {
            i.keeper.get_or_insert_with(|| self.p.live.keep());
        } else {
            i.keeper = None;
        }
        let connected = *self.p.live.connected().borrow();
        let every = match () {
            () if busy => Some(if connected { CALM } else { BUSY }),
            () if findable && !connected => Some(IDLE),
            () => None,
        };
        if every.is_some_and(|e| i.fetched.is_none_or(|at| at.elapsed() >= self.p.pace.of(e))) {
            self.news.notify_one();
        }
        if busy && self.is_beat_due(i) {
            self.changed();
        }
        let missing = |at: &Instant| at.elapsed() > self.p.pace.limit(GONE);
        let gone: Vec<String> = i.missing.iter().filter(|(_, at)| missing(at)).map(|(s, _)| s.clone()).collect();
        let quiet = self.gone_quiet(i, self.p.pace.of(Duration::from_millis(MEMBER_QUIET_MS.unsigned_abs())));
        for session in gone.into_iter().chain(quiet) {
            self.gone(i, &session);
        }
        if let Some(sent) = i.sent.as_ref().and_then(|n| n.room.as_ref())
            && self.volume() != sent.state.volume
        {
            self.changed();
        }
        if i.asking.as_ref().is_some_and(|a| a.since.elapsed() > self.p.pace.limit(ASKING))
            && let Some(someone) = self.stop(i)
        {
            self.was_refused(&someone, Share::NoAnswer);
        }
        if i.guest.as_ref().is_some_and(|g| g.heard.elapsed() > self.p.pace.limit(QUIET)) {
            let user = i.guest.as_ref().map(|g| g.user.clone()).unwrap_or_default();
            self.leave_now(i);
            self.say(Share::Lost, &user);
        }
        if let Some(g) = &i.guest {
            let remote = g.remote.clone();
            self.p.queue.mirror(|| remote.give_up());
            self.reach(i);
        }
        self.be_near(i);
        // The kids have gone.
        let kids = &self.p.kids;
        if kids.is_clean_for_kids()
            && !self.p.connect.was_sent()
            && !self.members.borrow().iter().any(|m| m.kid)
            && (i.cleaned || self.started.elapsed() > self.p.pace.of(SETTLE))
        {
            i.cleaned = false;
            kids.clean_off();
        }
    }

    fn is_beat_due(&self, i: &Inside) -> bool {
        now_ms().saturating_sub(i.beat) > i64::try_from(self.p.pace.of(BEAT).as_millis()).unwrap_or(i64::MAX)
    }

    /// Where the music is.
    fn volume(&self) -> i32 {
        let steps = self.p.queue.shown().steps.map(|s| s.level);
        steps.or_else(|| self.p.connect.own_volume().map(|(level, _)| level)).unwrap_or(0)
    }

    /// Everything of whoever was in use is over: a queue they're in, one others are in, and one they've asked to join.
    fn clear(&self) {
        let mut i = lock(&self.inside);
        self.leave_now(&mut i);
        self.stop(&mut i);
        self.set_requests(vec![]);
        *i = Inside { rev: i.rev, line_count: i.line_count, untidy: i.untidy, ..Inside::default() };
        self.p.bluetooth.host(None);
        self.found.send_replace([].into());
    }

    /// Seiðr's quitting. Waits a moment for the others to be told, on this thread.
    pub(crate) fn goodbye(&self) {
        self.clear();
        if *self.closing.borrow() == 0 {
            return;
        }
        let (done, wait) = std::sync::mpsc::channel();
        let mut closing = self.closing.subscribe();
        let closed = async move {
            _ = closing.wait_for(|n| *n == 0).await;
            _ = done.send(());
        };
        self.p.work.spawn(closed).detach();
        _ = wait.recv_timeout(QUIT);
    }
}

/// Before the rest, so that this device's own queue is what's put away.
impl Theirs for Sharing {
    fn leave(&self, _who: &Who) -> Boxed<'_, ()> {
        self.clear();
        Box::pin(async {})
    }

    fn arrive(&self, _who: &Who) {
        self.sweep();
        self.news.notify_one();
    }
}

impl Hook for Sharing {
    fn listed(&self, who: &Who, all: &[Playlist]) {
        if self.p.in_use.borrow().now() == Some(who) {
            self.heard(all);
        }
    }

    fn sharing(&self) -> bool {
        let wanted = self.wanted.load(Ordering::SeqCst);
        if wanted {
            self.news.notify_one();
        }
        wanted
    }
}
