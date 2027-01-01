//! One queue per person: whichever of their devices they pick up has it. Android's `OwnSession.kt`; the rules, and what goes
//! between devices, are `core::share::own`.
//!
//! A device either answers for the queue, which plays here (or on one that music was sent to and doesn't know about this),
//! or shows and drives the one that does: a [`Remote`] stands in for this computer's player, as under Connect, and its own
//! queue waits, paused. Each device writes one note, in a playlist of its own on the server, which the others read; what
//! can't wait goes straight over as well.
//!
//! Showing another's is for a device somebody's looking at: the window's open, and neither minimised nor hidden. Otherwise
//! this one only stops playing when the music's started elsewhere.
//!
//! **Locks:** the state here, then the queue's, then the remote player's, then what's asked of the other device. Nothing's
//! held while something's waited for.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use seidr_core::connect::message::COMPUTER;
use seidr_core::connect::{Message, Peer, QueueEntry, RemoteOp, State};
use seidr_core::listening::PAUSED_MS;
use seidr_core::queue::Entry;
use seidr_core::queue::remote::told_apart;
use seidr_core::server::AccountId;
use seidr_core::server::model::Playlist;
use seidr_core::share::own::{self, AFTER, BEFORE, MAX_SET, Mine, Verdict, WATCHED_MS, Where};
use seidr_core::share::{Hold, Member, NumberedOp, OwnAsk, OwnNote, ShareOp};
use tokio::sync::{Notify, broadcast, watch};

use crate::accounts::Theirs;
use crate::asks::{self, Asked};
use crate::bus::Hook;
use crate::clock::{boottime, now_ms};
use crate::connect::{Connect, Say};
use crate::db::{Prefs, Store, own_by_id};
use crate::engine::Pace;
use crate::listing::Listing;
use crate::live::{Keeper, Live};
use crate::queue::{Handed, Queue, Whose};
use crate::remote::{Remote, repeat_of};
use crate::server::Clients;
use crate::session::{InUse, Who};
use crate::share_box::ShareBox;
use crate::sharing::Sharing;
use crate::sleep::SleepTimer;
use crate::sound::News;
use crate::status::ServerStatus;
use crate::{Boxed, Task, Worker, lock};

/// `false` keeps this device's queue its own.
const ONE_QUEUE: &str = "one_queue";
/// When the queue here was last chosen, and whether it's a copy of another device's. By account.
const CHOSEN: &str = "chosen";
const COPIED: &str = "copied";

const GATHER: Duration = Duration::from_millis(200);
const TICK: Duration = Duration::from_secs(3);
/// How often the listing's read: while news arrives, while it doesn't, and only in case.
const CALM: Duration = Duration::from_secs(20);
const BUSY: Duration = Duration::from_secs(4);
const IDLE: Duration = Duration::from_secs(45);
const RETRY: Duration = Duration::from_secs(3);
const BEAT_MS: i64 = 60_000;
/// A phone away from Wi-Fi may only look every [`IDLE`].
const ACK: Duration = Duration::from_secs(50);
/// Play, for music that's paused elsewhere, and nothing heard.
const UNHEARD: Duration = Duration::from_secs(12);
/// Out of sight for this long, the other device's music isn't shown any more.
const LINGER: Duration = Duration::from_secs(120);
/// A note that came straight over stands for this long against a listing without it.
const DIRECT: Duration = Duration::from_secs(10);
const ABOUT: Duration = Duration::from_secs(3);
const MAX_ACKS: usize = 8;
/// Quitting waits this long for the last word to get there.
const GOODBYE: Duration = Duration::from_millis(1500);

pub(crate) struct Parts {
    pub in_use: watch::Receiver<InUse>,
    pub prefs: Prefs,
    pub clients: Arc<Clients>,
    pub status: Arc<ServerStatus>,
    pub listing: Arc<Listing>,
    pub live: Live,
    pub queue: Arc<Queue>,
    pub connect: Arc<Connect>,
    pub sleep: Arc<SleepTimer>,
    pub work: Worker,
    pub pace: Pace,
}

/// The device whose queue is shown here.
struct Following {
    device: String,
    name: String,
    session: String,
    remote: Arc<Remote>,
    asked: Arc<Mutex<Asked>>,
    last: Option<OwnNote>,
    /// What's picked plays there, and it isn't asked again.
    answered: bool,
}

impl Following {
    /// What it plays through, or itself.
    fn peer(&self) -> Option<Peer> {
        self.last.as_ref().map(peer)
    }
}

#[derive(Default)]
struct Inside {
    /// By this device's clock; 0: never.
    chosen: i64,
    /// The queue here came from another device, and hasn't been played since: that one's note still says it best.
    copied: bool,
    paused_at: i64,
    played: bool,
    /// How often music had been asked for by then ([`Queue::presses`](crate::queue::Queue)).
    presses: u64,
    /// Its own queue has come to its end.
    ended: bool,
    /// Something's about to play here, which the player doesn't know yet.
    about: Option<Duration>,
    /// The other devices' notes: the newest of what the server and they themselves have said.
    notes: BTreeMap<String, OwnNote>,
    direct: HashMap<String, Duration>,
    /// This device's own lists on the server. None: they haven't been seen yet.
    lists: Option<BTreeSet<String>>,
    /// Another device's queue is the one that counts, so this one's isn't offered.
    outranked: bool,
    giving_way: bool,
    following: Option<Following>,
    /// What was last copied here.
    copy: Option<OwnNote>,
    /// The last op done, by session, oldest first.
    acks: Vec<(String, i64)>,
    note_box: Option<Arc<ShareBox>>,
    sent: Option<OwnNote>,
    rev: i64,
    beat: i64,
    fetched: Duration,
    keeper: Option<Keeper>,
    /// Since when nobody's been looking.
    away: Option<Duration>,
    /// They're leaving, though they're still in use for a moment.
    left: Option<Who>,
}

pub struct Own {
    p: Parts,
    me: Weak<Own>,
    inside: Mutex<Inside>,
    earlier: watch::Sender<bool>,
    following: watch::Sender<bool>,
    news: Notify,
    dirty: Notify,
    sharing: OnceLock<Weak<Sharing>>,
    /// Worth telling the devices nearby straight away.
    urgent: AtomicBool,
    /// A listing would tell something here.
    wanted: AtomicBool,
}

fn peer(n: &OwnNote) -> Peer {
    let through = n.hold.as_ref().and_then(|h| h.through.clone());
    through.unwrap_or_else(|| Peer {
        id: n.device.clone(),
        name: n.name.clone(),
        hosts: vec![],
        port: 0,
        kind: n.kind.clone(),
        guest: false,
        cast: false,
        in_use: false,
        old: false,
        forgot: false,
    })
}

fn rev(n: Option<&OwnNote>) -> i64 {
    n.map_or(0, |n| n.rev)
}

fn same_keys(a: &[Entry], b: &[QueueEntry]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.key == b.key)
}

/// A hold's queue, where it's got to by now.
fn handed(h: &Hold) -> Option<Handed> {
    let s = &h.state;
    let at = usize::try_from(s.index).unwrap_or(0).min(s.entries.len().checked_sub(1)?);
    Some(Handed {
        entries: told_apart(s.entries.clone()),
        at,
        from: h.position_at(now_ms()) as f64 / 1000.0,
        play: false,
        shuffle: s.shuffle,
        repeat: repeat_of(s.repeat).unwrap_or_default(),
    })
}

impl Own {
    pub(crate) fn new(p: Parts) -> Arc<Own> {
        let own = Arc::new_cyclic(|me: &Weak<Own>| Own {
            me: me.clone(),
            p,
            inside: Mutex::default(),
            earlier: watch::Sender::default(),
            following: watch::Sender::default(),
            news: Notify::new(),
            dirty: Notify::new(),
            sharing: OnceLock::new(),
            urgent: AtomicBool::default(),
            wanted: AtomicBool::default(),
        });
        own.p.connect.answers_for(&own);
        own
    }

    pub(crate) fn start(self: &Arc<Self>) -> [Task<()>; 4] {
        let work = &self.p.work;
        [
            work.spawn(self.clone().follow()),
            work.spawn(self.clone().read()),
            work.spawn(self.clone().tell()),
            work.spawn(self.clone().tick()),
        ]
    }

    /// Who's in the queue besides, which is this one's to move and to take in.
    pub(crate) fn shares_with(&self, sharing: &Arc<Sharing>) {
        // Once: there's one of each.
        _ = self.sharing.set(Arc::downgrade(sharing));
    }

    fn sharing(&self) -> Option<Arc<Sharing>> {
        self.sharing.get()?.upgrade()
    }

    /// Whoever's in the queue that's shown, at the device that has it.
    pub(crate) fn members(&self) -> Vec<Member> {
        self.members_of(&lock(&self.inside))
    }

    fn members_of(&self, i: &Inside) -> Vec<Member> {
        let last = i.following.as_ref().and_then(|f| f.last.as_ref());
        last.and_then(|n| n.hold.as_ref()).map(|h| h.members.clone()).unwrap_or_default()
    }

    fn adopt(&self, them: Vec<Member>) {
        if let Some(sharing) = self.sharing() {
            sharing.adopt(them);
        }
    }

    /// One queue on all of this person's devices, as far as this one goes.
    pub fn is_on(&self) -> bool {
        self.p.prefs.get(Store::Device, ONE_QUEUE).as_deref() != Some("false")
    }

    pub fn set_on(&self, on: bool) {
        self.p.prefs.set(Store::Device, ONE_QUEUE, (!on).then_some("false"));
        // Nobody's listened to while it's off, so what they said last won't do when it's on again.
        lock(&self.inside).notes.clear();
        self.evaluate();
        self.changed(false);
        self.news.notify_one();
    }

    /// Another device's queue is shown here.
    pub fn is_following(&self) -> bool {
        lock(&self.inside).following.is_some()
    }

    /// As if it had gone to sleep.
    #[cfg(test)]
    pub(crate) fn stop_listening(&self) {
        lock(&self.inside).giving_way = true;
    }

    pub fn follows(&self) -> watch::Receiver<bool> {
        self.following.subscribe()
    }

    /// This device had a queue of its own before the one it has now, and it can be played again.
    pub fn has_earlier(&self) -> watch::Receiver<bool> {
        self.earlier.subscribe()
    }

    /// Whose queue it is. Not the guest account's, which is whoever's visiting, nor music that anyone may join in with
    /// (Home Assistant's, on several TVs at once), nor while this device's in somebody else's.
    fn whose(&self, i: &Inside) -> Option<Who> {
        if self.sharing().is_some_and(|s| s.in_anothers()) {
            return None;
        }
        let who = self.p.in_use.borrow().now().cloned()?;
        let open = who.id().is_none() && self.p.connect.visit().borrow().as_ref().is_none_or(|v| v.open);
        (!who.login.guest && !open && self.is_on() && i.left.as_ref() != Some(&who)).then_some(who)
    }

    pub(crate) fn changed(&self, urgent: bool) {
        if urgent {
            self.urgent.store(true, Ordering::SeqCst);
        }
        self.dirty.notify_one();
    }

    // -- what's played here

    fn id(&self) -> Option<AccountId> {
        self.p.in_use.borrow().account.as_ref()?.id().cloned()
    }

    fn remember(&self, i: &Inside) {
        let Some(id) = self.id() else { return };
        let set = |name, to: Option<String>| self.p.prefs.set(Store::Device, &own_by_id(name, &id), to.as_deref());
        set(CHOSEN, (i.chosen > 0).then(|| i.chosen.to_string()));
        set(COPIED, i.copied.then(|| "true".into()));
    }

    /// Play was pressed here, or something picked: from now on this is the queue.
    pub(crate) fn chose(&self) {
        let mut i = lock(&self.inside);
        self.choose(&mut i);
        self.decide(&mut i);
        self.changed(true);
    }

    fn choose(&self, i: &mut Inside) {
        // Clocks differ a little: later than anything it's known to come after.
        let known = i.notes.values().filter_map(|n| Some(n.hold.as_ref()?.chosen)).max().unwrap_or(0);
        i.chosen = now_ms().max(i.chosen.saturating_add(1)).max(known.saturating_add(1));
        (i.copied, i.outranked) = (false, false);
        self.remember(i);
    }

    /// This device answers for a queue: its own, or one it sent to a device that doesn't know how.
    fn holds(&self, i: &Inside) -> bool {
        self.whose(i).is_some() && i.following.is_none() && !self.p.connect.sent_on()
    }

    fn is_playing(&self, i: &Inside) -> bool {
        let about = i.about.is_some_and(|at| boottime().saturating_sub(at) < ABOUT);
        about || (self.holds(i) && self.p.queue.shown().playing)
    }

    /// The player's been started or stopped since it was last asked, or something else picked while it played.
    fn notice(&self, i: &mut Inside) {
        let holds = self.holds(i);
        let shown = self.p.queue.shown();
        let plays = holds && shown.playing;
        i.ended &= !shown.playing;
        let presses = *self.p.queue.presses().borrow();
        let pressed = std::mem::replace(&mut i.presses, presses) != presses;
        if std::mem::replace(&mut i.played, plays) == plays {
            if plays && pressed {
                // Another device may have started since, which hasn't been heard of yet.
                self.choose(i);
                self.changed(true);
            }
            return;
        }
        if plays {
            self.catch_up(i);
            self.choose(i);
            self.changed(true);
        } else if holds {
            i.paused_at = now_ms();
        }
    }

    // -- what the others say

    fn heard(&self, all: &[Playlist]) {
        let mut i = lock(&self.inside);
        let Some(who) = self.whose(&i) else { return };
        i.fetched = boottime();
        let me = self.p.connect.id();
        let (mine, others): (Vec<_>, Vec<_>) =
            own::notes(all, &who.login.username).into_iter().partition(|(_, n)| n.device == me);
        let mut fresh: BTreeMap<String, OwnNote> = BTreeMap::new();
        for (_, n) in others {
            if fresh.get(&n.device).is_none_or(|had| n.rev > had.rev) {
                fresh.insert(n.device.clone(), n);
            }
        }
        // One that spoke for itself just now may be ahead of the server.
        let now = boottime();
        for (device, n) in std::mem::take(&mut i.notes) {
            let just_now = i.direct.get(&device).is_some_and(|at| now.saturating_sub(*at) < DIRECT);
            if just_now && n.rev > rev(fresh.get(&device)) {
                fresh.insert(device, n);
            }
        }
        i.notes = fresh;
        let lists: BTreeSet<String> = mine.into_iter().map(|(id, _)| id).collect();
        let spare = lists.len() > 1 || (!lists.is_empty() && i.note_box.is_none());
        i.lists = Some(lists);
        self.decide(&mut i);
        if spare {
            self.changed(false);
        }
    }

    /// Straight from the device itself.
    pub(crate) fn heard_directly(&self, note: OwnNote) {
        let mut i = lock(&self.inside);
        let known = rev(i.notes.get(&note.device));
        if self.whose(&i).is_none() || note.device == self.p.connect.id() || note.rev <= known {
            return;
        }
        i.direct.insert(note.device.clone(), boottime());
        i.notes.insert(note.device.clone(), note);
        self.decide(&mut i);
    }

    /// What the devices that show this one's queue want.
    fn watchers<'i>(&self, i: &'i Inside) -> impl Iterator<Item = &'i OwnAsk> {
        let (now, me) = (now_ms(), self.p.connect.id().to_owned());
        i.notes
            .values()
            .filter_map(|n| n.ask.as_ref())
            .filter(move |a| a.to == me && now.saturating_sub(a.beat).saturating_abs() < WATCHED_MS)
    }

    /// The others' notes, as far as they count here. Music that somebody sent here was chosen after every queue there was,
    /// and those may not have been heard to let go: only one chosen since is another. Without this a pause, which leaves
    /// this device with less to say than one that says it's playing, would send the music away.
    fn rivals<'i>(&self, i: &'i Inside) -> impl Iterator<Item = &'i OwnNote> + use<'i> {
        let was_sent = self.p.connect.was_sent();
        let since = if was_sent { i.chosen } else { 0 };
        i.notes.values().filter(move |n| n.hold.as_ref().is_none_or(|h| since == 0 || h.chosen > since))
    }

    // -- who answers for it

    fn at(&self, i: &Inside) -> Where {
        let looking = *self.p.connect.is_looking().borrow();
        if self.p.in_use.borrow().account.is_none() || self.p.connect.is_asking() {
            // It plays for another device, or asks who's there: nobody here to show it to.
            Where::Away
        } else if looking {
            Where::Screen
        } else if i.following.is_some() {
            // A look at something else, or a sleep timer to see to.
            let lately = i.away.is_none_or(|at| boottime().saturating_sub(at) < LINGER);
            if lately || self.p.sleep.watch().borrow().is_some() { Where::Screen } else { Where::Away }
        } else {
            Where::Away
        }
    }

    pub(crate) fn evaluate(&self) {
        self.decide(&mut lock(&self.inside));
    }

    fn decide(&self, i: &mut Inside) {
        if i.giving_way || self.p.connect.is_moving() {
            return;
        }
        self.notice(i);
        if self.whose(i).is_none() {
            return self.step_aside(i);
        }
        if self.p.connect.sent_on() {
            return;
        }
        let now = now_ms();
        let me = Mine { device: self.p.connect.id(), chosen: i.chosen, playing: self.is_playing(i), at: self.at(i) };
        let verdict = match own::decide(&me, self.rivals(i), now) {
            Verdict::Lead => Verdict::Lead,
            // Not borrowed from what's about to change.
            Verdict::Follow(n) => return self.stand_back(i, Some((n.clone(), true)), now),
            Verdict::Copy(n) => return self.stand_back(i, Some((n.clone(), false)), now),
            Verdict::Quiet => return self.stand_back(i, None, now),
        };
        debug_assert!(matches!(verdict, Verdict::Lead));
        if std::mem::take(&mut i.outranked) {
            self.changed(false);
        }
        self.step_aside(i);
        self.carry_out(i);
    }

    /// Another device's queue is the one that counts: `to` is to be shown here, or copied.
    fn stand_back(&self, i: &mut Inside, to: Option<(OwnNote, bool)>, now: i64) {
        if self.p.connect.awaits_queue() {
            // It's the last device's that counts until the one that was sent here is in, and that one's meant to go on here.
            return;
        }
        if !std::mem::replace(&mut i.outranked, true) {
            self.changed(false);
        }
        let winner = own::best(self.rivals(i), now).cloned();
        // It was paused here while that one played on: when that stops too, it's still the later of the two.
        if let Some(theirs) = winner.as_ref().and_then(|w| w.hold.as_ref()).filter(|h| i.chosen > h.chosen) {
            i.chosen = theirs.chosen.saturating_sub(1);
            self.remember(i);
        }
        // A paused queue here needn't go anywhere, unless it's at another device, or is the music someone sent.
        let elsewhere = self.p.connect.has_link() || self.p.connect.was_sent();
        if i.following.is_none() && (self.is_playing(i) || elsewhere) {
            if let Some(winner) = winner {
                self.give_way(i, &winner);
            }
            return;
        }
        match to {
            Some((n, true)) if i.following.as_ref().is_some_and(|f| f.device == n.device) => self.update(i, n),
            Some((n, true)) => self.show(i, n),
            Some((n, false)) => {
                self.step_aside(i);
                self.copy(i, n);
            }
            None => self.step_aside(i),
        }
    }

    /// The music's been started on another: it stops here, and whoever's in the queue goes there if it has them all.
    fn give_way(&self, i: &mut Inside, to: &OwnNote) {
        log::info!("the music's on another device now");
        i.giving_way = true;
        if let Some(sharing) = self.sharing() {
            let took = to.hold.as_ref().is_some_and(|h| own::took(&sharing.members().borrow(), h));
            sharing.move_to(took.then_some(to.device.as_str()));
        }
        let Some(me) = self.me.upgrade() else { return };
        let gives = async move {
            let visited = me.p.in_use.borrow().account.is_none();
            if me.p.connect.was_sent() {
                me.p.connect.end_visit().await;
            }
            let mut before = *me.p.queue.presses().borrow();
            if !visited {
                before = me.p.connect.put_away().await;
            }
            // The player takes a moment to say so, and it'd be given way to again. Unless it's played again meanwhile: that's
            // somebody's choice, later than the other device's.
            let (mut shown, mut presses) = (me.p.queue.watch(), me.p.queue.presses());
            let stopped = async {
                tokio::select! {
                    _ = shown.wait_for(|s| !s.playing) => {}
                    _ = presses.wait_for(|n| *n != before) => {}
                }
            };
            let stopped = tokio::time::timeout(ABOUT, stopped).await.is_ok();
            {
                let mut i = lock(&me.inside);
                i.giving_way = false;
                // So that playing now is news.
                i.played &= !stopped;
            }
            me.evaluate();
            me.changed(false);
        };
        self.p.work.spawn(gives).detach();
    }

    /// This device is joining somebody else's queue, so it shows none of this person's.
    pub(crate) fn step_away(&self) {
        self.step_aside(&mut lock(&self.inside));
    }

    // -- showing another's

    fn show(&self, i: &mut Inside, n: OwnNote) {
        self.step_aside(i);
        let asked: Arc<Mutex<Asked>> = Arc::default();
        let session = crate::connect::new_id();
        let (me, to, of) = (self.me.clone(), asked.clone(), session.clone());
        let ask = move |op, before: &seidr_core::queue::Queue| me.upgrade()?.ask(&to, &of, op, before);
        let remote = Arc::new(Remote::new(Box::new(ask), ACK, true));
        log::info!("showing another device's queue");
        i.following = Some(Following {
            device: n.device.clone(),
            name: n.name.clone(),
            session,
            remote: remote.clone(),
            asked,
            last: None,
            answered: false,
        });
        i.played = false;
        self.update(i, n);
        self.p.queue.go_away(remote.clone(), remote.as_said(), Whose::Own);
        self.following.send_replace(true);
        self.changed(false);
    }

    fn update(&self, i: &mut Inside, n: OwnNote) {
        let (Some(f), Some(h)) = (&mut i.following, &n.hold) else { return };
        self.p.connect.shows(Some(peer(&n)));
        if rev(f.last.as_ref()) == n.rev {
            return;
        }
        let ack = h.acks.get(&f.session).copied().unwrap_or(0);
        let had = lock(&f.asked).done(ack);
        let s = &h.state;
        let known = f.last.as_ref().and_then(|l| l.hold.as_ref()).is_some_and(|l| l.state.entries == s.entries);
        let state = State {
            ack,
            queue: (!known).then(|| s.entries.clone()),
            index: s.index,
            position_ms: h.position_at(now_ms()),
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
        let remote = f.remote.clone();
        f.last = Some(n);
        // Before it's the queue's player there's nothing to mirror, and what it said is kept.
        if self.p.queue.plays_with(&remote) {
            self.p.queue.mirror(|| remote.heard(state));
        } else {
            remote.heard(state);
        }
        if had {
            self.changed(false);
        }
    }

    /// Back to this device's own queue, as it was.
    fn step_aside(&self, i: &mut Inside) {
        if self.stop_following(i) {
            self.p.queue.come_back(None);
        }
    }

    fn stop_following(&self, i: &mut Inside) -> bool {
        if i.following.take().is_none() {
            return false;
        }
        self.p.connect.shows(None);
        self.following.send_replace(false);
        self.changed(false);
        true
    }

    /// From the remote player, which still shows the queue as it was before this. The queue's locked meanwhile, so nothing
    /// but `asked` is.
    fn ask(
        self: &Arc<Self>,
        asked: &Mutex<Asked>,
        session: &str,
        op: RemoteOp,
        before: &seidr_core::queue::Queue,
    ) -> Option<i64> {
        // Whoever sends a song checks it's allowed.
        let all = asks::said(&op, before, MAX_SET, |song| self.p.queue.keeps_out(song));
        all.into_iter().map(|op| self.say(asked, session, op)).last()
    }

    fn say(self: &Arc<Self>, asked: &Mutex<Asked>, session: &str, op: ShareOp) -> i64 {
        let plays = matches!(op, ShareOp::Play { play: true });
        let n = lock(asked).add(op);
        self.changed(true);
        if plays {
            let (me, session) = (Arc::downgrade(self), session.to_owned());
            let wait = self.p.pace.limit(UNHEARD);
            let unheard = async move {
                tokio::time::sleep(wait).await;
                if let Some(me) = me.upgrade() {
                    me.unheard(&session, n);
                }
            };
            self.p.work.spawn(unheard).detach();
        }
        n
    }

    /// It was paused there, and may have gone to sleep since: better here than nowhere.
    fn unheard(&self, session: &str, n: i64) {
        let mut i = lock(&self.inside);
        let Some(f) = i.following.as_ref().filter(|f| f.session == session) else { return };
        let plays = f.last.as_ref().and_then(|l| l.hold.as_ref()).is_some_and(|h| h.playing(now_ms()));
        if plays || !lock(&f.asked).ops.iter().any(|o| o.n == n) {
            return;
        }
        log::info!("the other device isn't answering");
        let device = f.name.clone();
        self.take_from(&mut i, Some(true), true);
        self.p.connect.say(&Say::OwnNoAnswer { device });
    }

    /// The queue this device shows comes here, from where it is, playing if it was. The other device stops when it hears.
    /// None if it wasn't showing one. `company`: whoever's in it comes too.
    pub(crate) fn take(&self, company: bool) -> Option<Handed> {
        self.take_from(&mut lock(&self.inside), None, company)
    }

    fn take_from(&self, i: &mut Inside, play: Option<bool>, company: bool) -> Option<Handed> {
        let with = if company { self.members_of(i) } else { vec![] };
        i.following.as_ref()?;
        let shown = self.p.queue.handed();
        let play = play.unwrap_or_else(|| shown.as_ref().is_some_and(|h| h.play));
        if play {
            i.about = Some(boottime());
        }
        if let Some(h) = &shown {
            self.keep_earlier(i, &h.entries);
        }
        let shown = shown.map(|h| Handed { play, ..h });
        self.stop_following(i);
        self.p.queue.come_back(shown.clone());
        self.choose(i);
        self.adopt(with);
        self.changed(true);
        shown
    }

    // -- the question

    /// The device to ask about before something new plays. None if there's nothing to ask.
    pub fn asks_about(&self) -> Option<String> {
        let i = lock(&self.inside);
        let f = i.following.as_ref().filter(|f| !f.answered)?;
        Some(f.peer().map_or_else(|| f.name.clone(), |p| p.name))
    }

    /// What's about to be played is for `here`, or for the device that's shown.
    pub fn answered(&self, here: bool) {
        let mut i = lock(&self.inside);
        let Some(f) = &mut i.following else { return };
        if !here {
            f.answered = true;
            return;
        }
        i.about = Some(boottime());
        let with = self.members_of(&i);
        self.keep_earlier(&i, &[] as &[Entry]);
        self.step_aside(&mut i);
        self.choose(&mut i);
        self.adopt(with);
        self.changed(true);
    }

    // -- this device's own queue

    fn copy(&self, i: &mut Inside, n: OwnNote) {
        let Some(h) = &n.hold else { return };
        if i.copy.as_ref().is_some_and(|c| c.device == n.device && c.rev == n.rev) {
            return;
        }
        let Some(new) = handed(h) else { return };
        let home = self.p.queue.at_home();
        if !home.as_ref().is_some_and(|q| same_keys(&q.entries, &h.state.entries)) {
            self.keep_earlier(i, &new.entries);
        }
        self.p.queue.take_in(new);
        (i.chosen, i.copied) = (h.chosen, true);
        self.remember(i);
        i.copy = Some(n);
        self.changed(false);
    }

    /// Played here, from a copy of what's been playing elsewhere all along: on from where that is by now.
    fn catch_up(&self, i: &mut Inside) {
        let copy = i.copy.take_if(|_| i.copied);
        let Some(h) = copy.and_then(|n| n.hold).filter(|h| h.playing(now_ms())) else { return };
        let there = usize::try_from(h.state.index).ok().and_then(|at| h.state.entries.get(at));
        if there.map(|e| &e.key) == self.p.queue.shown().queue.current().map(|e| &e.key) {
            self.p.queue.seek(h.position_at(now_ms()) as f64 / 1000.0);
        }
    }

    /// `entries` are about to be this device's queue: the account's own, sent here.
    pub(crate) fn replacing(&self, entries: &[QueueEntry]) {
        self.keep_earlier(&lock(&self.inside), &entries.iter().collect::<Vec<_>>());
    }

    /// This device's queue is about to be replaced by `new`, from another: it's kept, if it's another queue altogether.
    fn keep_earlier(&self, i: &Inside, new: &[impl Deref<Target = QueueEntry>]) {
        let (Some(id), Some(now)) = (self.id(), self.p.queue.at_home()) else { return };
        if i.copied || now.key().is_some_and(|key| new.iter().any(|e| e.key == key)) {
            return;
        }
        self.p.queue.keep_earlier(&id, Some(&now));
        self.earlier.send_replace(true);
    }

    /// Plays the queue this device had before it took another's. The one it has now takes its place.
    pub fn play_earlier(self: &Arc<Self>) {
        let me = self.clone();
        self.p.work.spawn(async move { me.swap_earlier().await }).detach();
    }

    async fn swap_earlier(&self) {
        let Some(id) = self.id() else { return };
        let queue = self.p.queue.clone();
        let of = id.clone();
        let kept = self.p.work.blocking(move || queue.earlier(&of)).await;
        if self.id().as_ref() != Some(&id) {
            return;
        }
        let Some(kept) = kept else {
            self.earlier.send_replace(false);
            return;
        };
        if self.p.connect.sent_on() || self.sharing().is_some_and(|s| s.in_anothers()) {
            return;
        }
        let now = self.p.queue.handed();
        let with = {
            let mut i = lock(&self.inside);
            let with = self.members_of(&i);
            i.about = Some(boottime());
            self.step_aside(&mut i);
            with
        };
        if self.p.connect.has_link() {
            self.p.connect.put_away().await;
        }
        let mut i = lock(&self.inside);
        if self.id().as_ref() != Some(&id) || i.left.is_some() {
            return;
        }
        self.p.queue.take_in(Handed { play: true, ..kept });
        i.about = Some(boottime());
        self.choose(&mut i);
        self.adopt(with);
        self.changed(true);
        self.earlier.send_replace(now.is_some());
        self.p.queue.keep_earlier(&id, now.as_ref());
    }

    // -- carrying out what the others ask

    fn carry_out(&self, i: &mut Inside) {
        let asks: Vec<OwnAsk> = self.watchers(i).cloned().collect();
        for ask in asks {
            let done = i.acks.iter().find(|(s, _)| *s == ask.session).map_or(0, |(_, n)| *n);
            let mut todo: Vec<NumberedOp> = ask.ops.into_iter().filter(|o| o.n > done).collect();
            todo.sort_by_key(|o| o.n);
            let Some(last) = todo.last().map(|o| o.n) else { continue };
            // First: what it does comes back round to here.
            i.acks.retain(|(s, _)| *s != ask.session);
            i.acks.push((ask.session, last));
            if i.acks.len() > MAX_ACKS {
                i.acks.remove(0);
            }
            for NumberedOp { o, .. } in todo {
                if let ShareOp::Volume { volume, step } = o {
                    let told = i.sent.as_ref().and_then(|n| n.hold.as_ref()).map(|h| h.state.volume);
                    self.p.connect.set_volume_of(&*self.p.queue.player(), volume, step, told);
                } else {
                    self.p.queue.carry_out(o, None);
                }
            }
            self.changed(true);
        }
    }

    // -- this device's note

    /// `playing`: false when this device is done with it, so it's only where they left off.
    fn note(&self, i: &mut Inside, playing: Option<bool>) -> Option<OwnNote> {
        self.whose(i)?;
        let now = now_ms();
        let hold = if i.following.is_some() { None } else { Some(self.hold(i, playing, now)?) };
        let ask = i.following.as_ref().map(|f| OwnAsk {
            to: f.device.clone(),
            session: f.session.clone(),
            ops: lock(&f.asked).ops.clone(),
            beat: i.beat,
        });
        i.rev = i.rev.saturating_add(1).max(now);
        Some(OwnNote {
            device: self.p.connect.id().to_owned(),
            name: self.p.connect.name().borrow().clone(),
            kind: COMPUTER.into(),
            rev: i.rev,
            hold,
            ask,
            v: seidr_core::share::notes::VERSION,
        })
    }

    fn hold(&self, i: &Inside, playing: Option<bool>, now: i64) -> Option<Hold> {
        if !self.holds(i) || i.outranked || i.copied || i.chosen == 0 {
            return None;
        }
        let state = self.p.connect.shared_state(BEFORE, AFTER, playing, i.ended)?;
        let paused_at = if playing == Some(false) { 0 } else { i.paused_at };
        Some(Hold {
            chosen: i.chosen,
            until: own::until(state.play, paused_at, now, state.position_ms, state.duration_ms),
            through: self.p.connect.plays_on().borrow().clone().map(|p| Peer { hosts: vec![], port: 0, ..p }),
            members: self.sharing().map(|s| s.members().borrow().to_vec()).unwrap_or_default(),
            state,
            acks: i.acks.iter().cloned().collect(),
        })
    }

    /// Nothing worth sending: a song that's simply played on a bit, or a volume nobody's looking at.
    fn same(&self, i: &Inside, a: &OwnNote, b: &OwnNote) -> bool {
        let loud = self.watchers(i).next().is_some();
        let plain = |n: &OwnNote| {
            let mut n = OwnNote { rev: 0, ..n.clone() };
            if let Some(h) = &mut n.hold {
                (h.until, h.state.position_ms, h.state.at) = (0, 0, 0);
                h.state.volume = if loud { h.state.volume } else { 0 };
            }
            n
        };
        if plain(a) != plain(b) {
            return false;
        }
        match (&a.hold, &b.hold) {
            (Some(a), Some(b)) => (b.state.position_ms - a.position_at(b.state.at)).abs() < 3000,
            _ => true,
        }
    }

    async fn write(&self) {
        while lock(&self.inside).giving_way || self.p.connect.is_moving() {
            // It's on its way somewhere: what's true in a moment is all that matters.
            tokio::time::sleep(self.p.pace.of(GATHER)).await;
        }
        let online = self.p.status.online();
        let client = self.p.clients.now().ok();
        let next = {
            let mut i = lock(&self.inside);
            if i.left.is_some() {
                // The last word's said, and it stays.
                return;
            }
            self.notice(&mut i);
            let who = self.whose(&i);
            self.note(&mut i, None)
                .ok_or_else(|| {
                    i.sent = None;
                    (i.note_box.take(), i.lists.as_mut().map(std::mem::take).unwrap_or_default())
                })
                .map(|note| (note, who))
        };
        let (note, who) = match next {
            Ok(next) => next,
            Err((gone, left)) => {
                if online {
                    self.clear_up(gone, left, client.as_ref()).await;
                }
                return;
            }
        };
        let (was, own_box, spare, straight) = {
            let mut i = lock(&self.inside);
            let straight = self.urgent.swap(false, Ordering::SeqCst);
            // Two may have been made, or an earlier run's is still there.
            let ours = i.note_box.as_ref().and_then(|b| b.id());
            let mut lists: Vec<String> = i.lists.iter().flatten().cloned().collect();
            let first = lists.first().cloned();
            let keep = ours.clone().or(if i.note_box.is_none() { first } else { None });
            lists.retain(|id| Some(id) != keep.as_ref());
            let was = i.sent.clone();
            if lists.is_empty() && was.as_ref().is_some_and(|was| self.same(&i, was, &note)) {
                return;
            }
            let can = online && i.lists.is_some();
            let own_box = client.clone().filter(|c| can && Some(c.who()) == who.as_ref()).map(|client| {
                let new = || Arc::new(ShareBox::new(client, false, keep));
                i.note_box.get_or_insert_with(new).clone()
            });
            (was, own_box, lists, straight)
        };
        if straight {
            let to = note.ask.as_ref().map(|a| a.to.clone());
            self.p.connect.tell_mine(&Message::Own { note: Box::new(note.clone()) }, to.as_deref());
        }
        // It's told once it can be. Until the listing's been seen, there may be a list here already.
        let Some(own_box) = own_box else { return };
        let still = |n: &OwnNote| {
            let mut n = n.clone();
            if let Some(a) = &mut n.ask {
                a.beat = 0;
            }
            n
        };
        // Only a sign of life is no news.
        let news = was.is_none_or(|was| !self.same(&lock(&self.inside), &still(&was), &still(&note)));
        let put = match note.to_comment() {
            Ok(comment) => own_box.put(&comment, news).await,
            Err(e) => return log::warn!("a queue can't be written down: {e}"),
        };
        if put.is_ok() && !spare.is_empty() {
            self.clear_up(None, spare.iter().cloned().collect(), client.as_ref()).await;
        }
        let failed = {
            let mut i = lock(&self.inside);
            if !i.note_box.as_ref().is_some_and(|b| Arc::ptr_eq(b, &own_box)) {
                return;
            }
            if put.is_ok() {
                i.sent = Some(note);
                if let Some(lists) = &mut i.lists {
                    lists.retain(|id| !spare.contains(id));
                }
            }
            put.err()
        };
        if let Some(e) = failed {
            log::info!("couldn't write down the queue: {e}");
            tokio::time::sleep(self.p.pace.of(RETRY)).await;
            self.changed(straight);
        }
    }

    /// Lists that aren't wanted: this run's, or ones that an earlier run left.
    async fn clear_up(
        &self,
        this: Option<Arc<ShareBox>>,
        left: BTreeSet<String>,
        client: Option<&Arc<crate::server::Client>>,
    ) {
        let ours = this.as_ref().and_then(|b| b.id());
        if let Some(b) = this {
            b.close().await;
        }
        for id in left.into_iter().filter(|id| Some(id) != ours.as_ref()) {
            if let Some(client) = client {
                ShareBox::new(client.clone(), false, Some(id)).close().await;
            }
        }
    }

    /// The last word on what was playing, for whichever device is picked up next.
    fn last_word(&self, i: &mut Inside) -> Option<impl Future<Output = ()> + Send + use<>> {
        self.step_aside(i);
        let last = self.note(i, Some(false)).and_then(|n| n.to_comment().ok());
        let b = i.note_box.take()?;
        i.sent = None;
        Some(async move {
            match last {
                Some(last) => {
                    if let Err(e) = b.finish(&last).await {
                        log::info!("couldn't say where the queue was left: {e}");
                    }
                }
                None => b.close().await,
            }
        })
    }

    /// Seiðr's quitting. Waits a moment for it, on this thread.
    pub(crate) fn goodbye(&self) {
        let last = {
            let mut i = lock(&self.inside);
            let last = self.last_word(&mut i);
            i.left = self.p.in_use.borrow().now().cloned();
            last
        };
        let Some(last) = last else { return };
        let (done, wait) = std::sync::mpsc::channel();
        let say = async move {
            last.await;
            _ = done.send(());
        };
        self.p.work.spawn(say).detach();
        _ = wait.recv_timeout(GOODBYE);
    }

    // -- its loops

    /// What's played, who's in and who's looking.
    async fn follow(self: Arc<Self>) {
        let (mut shown, mut news) = (self.p.queue.watch(), self.p.queue.news());
        let (mut looking, mut in_use) = (self.p.connect.is_looking(), self.p.in_use.clone());
        let mut online = self.p.status.watch();
        let mut up = self.p.status.online();
        loop {
            tokio::select! {
                r = shown.changed() => {
                    if r.is_err() { return }
                    self.notice(&mut lock(&self.inside));
                    self.changed(false);
                }
                n = news.recv() => match n {
                    Ok(News::Ended) => {
                        let mut i = lock(&self.inside);
                        i.ended = self.holds(&i) && !self.p.queue.shown().playing;
                    }
                    Ok(News::Seeked { .. }) => self.changed(false),
                    Err(broadcast::error::RecvError::Closed) => return,
                    _ => {}
                },
                r = looking.changed() => {
                    if r.is_err() { return }
                    let on = *looking.borrow_and_update();
                    lock(&self.inside).away = (!on).then(boottime);
                    if on {
                        self.evaluate();
                        self.news.notify_one();
                    }
                }
                r = in_use.changed() => {
                    if r.is_err() { return }
                    // Nobody says when a visitor's come (`Theirs::arrive`), and it may be the same one again.
                    if in_use.borrow_and_update().account.is_none() {
                        lock(&self.inside).left = None;
                        self.news.notify_one();
                    }
                    self.evaluate();
                    self.changed(false);
                }
                r = online.changed() => {
                    if r.is_err() { return }
                    let now = self.p.status.online();
                    if now && !std::mem::replace(&mut up, now) {
                        self.news.notify_one();
                        self.changed(false);
                    }
                    up = now;
                }
            }
        }
    }

    async fn read(self: Arc<Self>) {
        loop {
            self.news.notified().await;
            tokio::time::sleep(self.p.pace.of(GATHER)).await;
            let wanted = {
                let mut i = lock(&self.inside);
                i.fetched = boottime();
                self.whose(&i).is_some()
            };
            if !wanted || !self.p.status.online() {
                continue;
            }
            // What it says comes by the hook.
            if let Err(e) = self.p.listing.refresh().await {
                log::info!("couldn't look for this person's queue: {e}");
            }
        }
    }

    async fn tell(self: Arc<Self>) {
        loop {
            self.dirty.notified().await;
            tokio::time::sleep(self.p.pace.of(GATHER)).await;
            self.write().await;
        }
    }

    async fn tick(self: Arc<Self>) {
        loop {
            self.look_again();
            tokio::time::sleep(self.p.pace.of(TICK)).await;
        }
    }

    fn look_again(&self) {
        let connected = *self.p.live.connected().borrow();
        let looking = *self.p.connect.is_looking().borrow();
        let mut i = lock(&self.inside);
        let there = self.whose(&i).is_some();
        let following = i.following.is_some();
        let watched = self.watchers(&i).next().is_some();
        // Played lately enough to be controlled from elsewhere.
        let lately = self.is_playing(&i) || now_ms().saturating_sub(i.paused_at) < PAUSED_MS;
        let live = self.holds(&i) && i.chosen > 0 && !i.outranked && !i.copied && lately;
        let wanted = there && (following || live || looking);
        if !self.wanted.swap(wanted, Ordering::SeqCst) && wanted {
            // Whatever was said up to now went by unheard.
            self.news.notify_one();
        }
        // Android asks whether it's charging, or off mobile data. A computer's as good as always one or the other.
        if there && (following || live) {
            i.keeper.get_or_insert_with(|| self.p.live.keep());
        } else {
            i.keeper = None;
        }
        let every = if !there {
            None
        } else if following || (live && watched) {
            Some(if connected { CALM } else { BUSY })
        } else {
            (live && !connected).then_some(IDLE)
        };
        if every.is_some_and(|every| boottime().saturating_sub(i.fetched) >= self.p.pace.of(every)) {
            self.news.notify_one();
        }
        if following && now_ms() - i.beat > BEAT_MS {
            i.beat = now_ms();
            self.changed(false);
        }
        if watched {
            // The volume may have been changed.
            self.changed(false);
        }
        if let Some(f) = &i.following {
            let remote = f.remote.clone();
            self.p.queue.mirror(|| remote.give_up());
        }
        self.decide(&mut i);
    }
}

/// Before `connect`, and before the queue's emptied: what's said last is what's playing now.
impl Theirs for Own {
    fn leave(&self, who: &Who) -> Boxed<'_, ()> {
        let mut i = lock(&self.inside);
        if who.id().is_some() {
            if let Some(last) = self.last_word(&mut i) {
                self.p.work.spawn(last).detach();
            }
        } else if let Some(b) = i.note_box.take() {
            // The queue goes back with whoever sent it, if it goes anywhere.
            self.p.work.spawn(async move { b.close().await }).detach();
        }
        *i = Inside { left: Some(who.clone()), rev: i.rev, away: i.away, ..Inside::default() };
        self.earlier.send_replace(false);
        Box::pin(async {})
    }

    fn forget(&self, id: &AccountId) -> Boxed<'_, ()> {
        for name in [CHOSEN, COPIED] {
            self.p.prefs.set(Store::Device, &own_by_id(name, id), None);
        }
        Box::pin(async {})
    }
}

/// Once their queue's back.
pub(crate) struct Arrives(pub Arc<Own>);

impl Theirs for Arrives {
    fn arrive(&self, who: &Who) {
        let Some(id) = who.id() else { return };
        let own = &self.0;
        let get = |name| own.p.prefs.get(Store::Device, &own_by_id(name, id));
        {
            let mut i = lock(&own.inside);
            i.left = None;
            i.chosen = get(CHOSEN).and_then(|c| c.parse().ok()).unwrap_or(0);
            i.copied = get(COPIED).is_some();
        }
        let (me, id) = (own.clone(), id.clone());
        let look = async move {
            let (queue, of) = (me.p.queue.clone(), id.clone());
            let any = me.p.work.blocking(move || queue.earlier(&of)).await.is_some();
            if me.id() == Some(id) {
                me.earlier.send_replace(any);
            }
        };
        own.p.work.spawn(look).detach();
        own.changed(false);
        own.news.notify_one();
    }
}

impl Hook for Own {
    fn listed(&self, who: &Who, all: &[Playlist]) {
        if self.p.in_use.borrow().now() == Some(who) {
            self.heard(all);
        }
    }

    fn own_queue(&self) -> bool {
        let wanted = self.wanted.load(Ordering::SeqCst);
        if wanted {
            self.news.notify_one();
        }
        wanted
    }
}
