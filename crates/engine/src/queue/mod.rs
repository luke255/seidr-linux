//! The queue of whoever's in use, and what plays it. Screens, media keys and notifications go through this, never
//! straight to a player: it keeps the list, and tells the player of every change.
//!
//! The list is `core::queue`, whose rules these are. The player says which song it's got to, and it's the one that's
//! right about that, but it may still be on its way there: [`Inside::going`].

mod away;
mod remote;
mod store;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use seidr_core::connect::{self, text::same_user};
use seidr_core::queue::{self, Context, Hid, Keys, Place};
use seidr_core::server::AccountId;
use seidr_core::server::model::Song;
use seidr_core::share::rules::{KidAnswer, kid_may_add};
use tokio::sync::{broadcast, watch};

use crate::accounts::Theirs;
use crate::db::{Prefs, Store, own_by_id};
use crate::server::{Client, Clients};
use crate::session::Who;
use crate::sound::{How, Item, Line, News, Now, Player, Repeat, Sound, Spot, Steps};
use crate::status::ServerStatus;
use crate::{Boxed, Pace, Task, Worker, lock};

pub(crate) use away::{CantDo, Guest, Handed, Whose};
pub(crate) use remote::Replace;
use store::{Files, Job};

/// How often the place in a song is written while it plays.
const PLACE: Duration = Duration::from_secs(10);
/// Shuffle's last state, for when there's no queue to have it. Per account.
const SHUFFLE: &str = "shuffle";

/// Whether a song's kept out of the queue for now. Asked for each one in it, so it answers from memory.
pub type Blocked = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// What to show.
#[derive(Clone, Default)]
pub struct Shown {
    pub queue: Arc<queue::Queue>,
    /// Playing or about to be, for the Play button: never "Play" for a moment between songs.
    pub playing: bool,
    /// It should be playing, but there's no sound yet.
    pub waiting: bool,
    /// The current song's length in seconds, if it's known.
    pub length: Option<f64>,
    /// The volume of the device it plays on, if that's another one.
    pub steps: Option<Steps>,
}

struct Inside {
    queue: queue::Queue,
    keys: Keys,
    /// Whose it is, and so where it's kept. None for a visitor's, which isn't.
    owner: Option<AccountId>,
    client: Option<Arc<Client>>,
    /// Where the player's just been sent. Until it says it's there, whatever else it says is older.
    going: Option<String>,
    /// It's played on another device: what's above is that one's queue, and nothing of it's kept here.
    away: Option<away::Away>,
    /// What may be in it has changed, and it's still to be gone over.
    due: bool,
}

pub struct Queue {
    inside: Mutex<Inside>,
    shown: watch::Sender<Shown>,
    player: watch::Sender<Arc<dyn Player>>,
    news: broadcast::Sender<News>,
    blocked: Mutex<Option<Blocked>>,
    /// Asked what's downloaded, and what's allowed.
    sound: Arc<Sound>,
    status: Arc<ServerStatus>,
    clients: Arc<Clients>,
    prefs: Prefs,
    files: Arc<Files>,
    work: Worker,
    presses: watch::Sender<u64>,
}

pub(crate) struct Parts {
    pub sound: Arc<Sound>,
    pub status: Arc<ServerStatus>,
    pub clients: Arc<Clients>,
    pub prefs: Prefs,
    pub folder: PathBuf,
    pub work: Worker,
}

#[cfg(feature = "demo")]
fn below(n: usize) -> usize {
    n / 3
}

#[cfg(not(feature = "demo"))]
fn below(n: usize) -> usize {
    let mut bytes = [0; 8];
    getrandom::fill(&mut bytes).expect("the system's random numbers");
    (u64::from_ne_bytes(bytes) % n as u64) as usize
}

impl Inside {
    fn line(&self) -> Line {
        let item = |e: &queue::Entry| Item {
            key: e.key.as_str().into(),
            song: e.song_id.as_str().into(),
            album: e.album_id.as_deref().map(Into::into),
            track_gain: e.track_gain,
            album_gain: e.album_gain,
            secs: e.duration.max(0) as u32,
        };
        Line {
            items: self.queue.entries().iter().map(item).collect(),
            entries: self.queue.entries().into(),
            repeat: self.queue.repeat,
            shuffle: self.queue.shuffle,
            client: self.client.clone(),
        }
    }

    /// The player's being sent to what's current.
    fn go(&mut self) {
        self.going = self.queue.current().map(|e| e.key.clone());
    }
}

impl Queue {
    pub(crate) fn new(with: Parts) -> Arc<Queue> {
        let Parts { sound, status, clients, prefs, folder, work } = with;
        let inside = Inside {
            queue: queue::Queue::default(),
            keys: Keys::new(crate::clock::now_ms().max(0) as u64),
            owner: None,
            client: None,
            going: None,
            away: None,
            due: false,
        };
        Arc::new(Queue {
            inside: Mutex::new(inside),
            shown: watch::Sender::default(),
            player: watch::Sender::new(sound.clone()),
            news: broadcast::Sender::new(64),
            blocked: Mutex::default(),
            sound,
            status,
            clients,
            prefs,
            files: Arc::new(Files::new(folder)),
            work,
            presses: watch::Sender::new(0),
        })
    }

    /// Keeps up with the player, and writes down where it's got to.
    pub(crate) fn follow(self: &Arc<Self>, pace: Pace) -> Task<()> {
        let (me, mut players) = (Arc::downgrade(self), self.player.subscribe());
        self.work.spawn(async move {
            let mut every = tokio::time::interval(pace.of(PLACE));
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                let (mut now, mut news) = {
                    let player = players.borrow_and_update();
                    (player.now(), player.news())
                };
                me.upgrade().inspect(|m| m.look());
                loop {
                    tokio::select! {
                        new = players.changed() => if new.is_err() { return } else { break },
                        is = now.changed() => if is.is_err() { break },
                        n = news.recv() => match n.inspect(|n| {
                            if matches!(n, News::Ended | News::PausedAtEnd) {
                                // It's shown as stopped before anybody hears that it has.
                                me.upgrade().inspect(|m| m.look());
                            }
                            me.upgrade().inspect(|m| drop(m.news.send(n.clone())));
                        }) {
                            Err(broadcast::error::RecvError::Closed) => break,
                            Ok(News::Started { .. } | News::Failed { .. } | News::GaveUp) | Err(_) => {
                                me.upgrade().inspect(|m| lock(&m.inside).going = None);
                            }
                            Ok(_) => {}
                        },
                        _ = every.tick() => {
                            if let Some(m) = me.upgrade().filter(|m| m.shown.borrow().playing) {
                                m.keep_place();
                            }
                            continue;
                        }
                    }
                    let Some(me) = me.upgrade() else { return };
                    me.look();
                }
            }
        })
    }

    pub fn watch(&self) -> watch::Receiver<Shown> {
        self.shown.subscribe()
    }

    pub fn shown(&self) -> Shown {
        self.shown.borrow().clone()
    }

    /// What's playing it: this computer, unless the music's been sent somewhere.
    pub fn player(&self) -> Arc<dyn Player> {
        self.player.borrow().clone()
    }

    /// What the player has to say, whichever it is by then.
    pub fn news(&self) -> broadcast::Receiver<News> {
        self.news.subscribe()
    }

    /// The same, as it changes.
    /// The one that plays now, and each that takes over.
    pub fn players(&self) -> watch::Receiver<Arc<dyn Player>> {
        self.player.subscribe()
    }

    /// Whose music it is.
    pub(crate) fn client(&self) -> Option<Arc<Client>> {
        lock(&self.inside).client.clone()
    }

    /// Where it is. For a bar that moves, ask at each frame.
    pub fn spot(&self) -> Option<Spot> {
        self.player().spot()
    }

    /// The song sync mustn't delete, played or paused.
    pub fn current_song(&self) -> Option<String> {
        self.shown.borrow().queue.current().map(|e| e.song_id.clone())
    }

    // -- keeping up

    /// What the player says, unless it's still being sent somewhere.
    fn catch_up(&self, i: &mut Inside, now: &Now) -> bool {
        let Some(key) = &now.key else { return false };
        if i.going.as_ref().is_some_and(|g| g != key) {
            return false;
        }
        i.going = None;
        let was = i.queue.at();
        i.queue.moved_to(key) && i.queue.at() != was
    }

    fn look(&self) {
        let now = self.player().now().borrow().clone();
        let mut i = lock(&self.inside);
        if i.going.is_some() && now.key != i.going {
            return;
        }
        let moved = self.catch_up(&mut i, &now);
        let paused = self.shown.borrow().playing && !now.playing;
        self.show(&i, &now, moved);
        if moved || paused {
            self.save(&i, moved);
        }
    }

    fn show(&self, i: &Inside, now: &Now, changed: bool) {
        self.shown.send_if_modified(|s| {
            let here = i.queue.current().is_some_and(|e| Some(&e.key) == now.key.as_ref());
            let known = i.queue.current().map(|e| f64::from(e.duration)).filter(|d| *d > 0.0);
            let length = now.length.filter(|_| here).or(known);
            let playing = now.playing && !i.queue.is_empty();
            let same =
                !changed && (s.playing, s.waiting, s.length, s.steps) == (playing, now.waiting, length, now.steps);
            if changed {
                s.queue = Arc::new(i.queue.clone());
            }
            (s.playing, s.waiting, s.length, s.steps) = (playing, now.waiting && playing, length, now.steps);
            !same
        });
    }

    /// Changes the queue with `f`, then tells the player as it says, and everybody else.
    fn change<T>(&self, f: impl FnOnce(&mut Inside, &dyn Player) -> (T, Tell)) -> T {
        let player = self.player();
        let mut now = player.now().borrow().clone();
        let mut i = lock(&self.inside);
        let moved = self.catch_up(&mut i, &now);
        if i.going.is_some() {
            // It hasn't got to the last one yet, so whether it plays is what it was told, not what it says.
            now.playing = self.shown.borrow().playing;
        }
        let (out, tell) = f(&mut i, &*player);
        // The player may take a moment to be there, and a place that's lost isn't found again.
        let sent = match &tell {
            Tell::Load { from, .. } => i.queue.place_at(*from),
            Tell::Jump { .. } => i.queue.place_at(0.0),
            _ => self.place(&i),
        };
        match tell {
            Tell::Nothing => {
                if moved {
                    // Whoever looks next won't see that it has.
                    self.show(&i, &now, true);
                    self.save(&i, true);
                }
                return out;
            }
            Tell::Line => player.line(i.line()),
            Tell::Load { from, play } => {
                i.go();
                (now.playing, now.waiting) = (play, play);
                player.load(i.line(), i.queue.at().unwrap_or(0), from, play);
            }
            Tell::Jump { play } => {
                i.go();
                now.playing = play.unwrap_or(now.playing);
                if let Some(key) = &i.going {
                    player.jump(key, 0.0, play);
                }
            }
            Tell::Shown => {}
        }
        if let Some(theirs) = player.theirs() {
            // It couldn't be told.
            i.believe(theirs);
            now = player.now().borrow().clone();
        }
        self.show(&i, &now, true);
        self.save_at(&i, true, sent);
        out
    }

    // -- starting music

    /// Plays `songs`, from `first` or, with none chosen, the first of them (a random one, shuffled). `shuffle`: None
    /// leaves it as it was, as clicking a song does. What's been added by hand stays next. Songs that can't play here
    /// now are left out. False if that's all of them. For a kid in somebody else's queue it adds the one that was chosen.
    pub fn start(&self, songs: &[Song], first: Option<usize>, from: &Context, shuffle: Option<bool>) -> bool {
        self.begin(songs, first, from, shuffle, false)
    }

    /// `songs` in order, with shuffle off. If the first of them is the current song, it plays on from where it is.
    pub fn carry_on(&self, songs: &[Song], from: &Context) -> bool {
        let done = self.begin(songs, Some(0), from, Some(false), true);
        if done && !self.shown().playing {
            self.play();
        }
        done
    }

    fn begin(
        &self,
        songs: &[Song],
        first: Option<usize>,
        from: &Context,
        shuffle: Option<bool>,
        carries_on: bool,
    ) -> bool {
        let guest = self.guest();
        if let Some(guest) = guest.as_ref().filter(|g| g.limited) {
            let Some(song) = first.and_then(|f| songs.get(f)) else {
                (guest.say)(CantDo::OnlyAdd);
                return false;
            };
            return self.add(std::slice::from_ref(song)) > 0;
        }
        let known = self.sound.songs();
        // In somebody's queue it's their device that plays, and knows what it can.
        let online = self.status.online() || guest.is_some();
        let fits = |s: &Song| !s.locked && known.may_have(&s.id) && (online || known.file(&s.id).is_some());
        let client = self.clients.now().ok();
        let owner = self.owner();
        self.pressed();
        let started = self.change(|i, player| {
            let all = i.keys.context(songs, from);
            let key = first.and_then(|f| all.get(f)).map(|e| e.key.clone());
            let all: Vec<_> = all.into_iter().zip(songs).filter(|(_, s)| fits(s)).map(|(e, _)| e).collect();
            let first = key.and_then(|k| all.iter().position(|e| e.key == k));
            let stays = carries_on && i.queue.carry_on(&all);
            if !stays && !i.queue.start(all, first, shuffle, &mut below) {
                return (false, Tell::Nothing);
            }
            if guest.is_none() {
                (i.client, i.owner) = (client, owner);
                i.queue.hide(|s| self.keeps_out(s));
            }
            let tell = match player.spot().map_or(0.0, |s| s.at) {
                // There may be more to it than is known here, so all of it's replaced. The other device lets the song be.
                at if stays && player.sees_part() => Tell::Load { from: at, play: true },
                _ if stays => Tell::Line,
                _ => Tell::Load { from: 0.0, play: !i.queue.is_empty() },
            };
            (true, tell)
        });
        if started && shuffle.is_some() {
            self.keep_shuffle();
        }
        started
    }

    /// Adds to the end of "Next in queue", or as the queue itself, paused, if there's none. How many were: a kid's
    /// unapproved songs aren't, nor more than they may have in somebody else's queue.
    pub fn add(&self, songs: &[Song]) -> usize {
        let known = self.sound.songs();
        let songs: Vec<Song> = songs.iter().filter(|s| !s.locked && known.may_have(&s.id)).cloned().collect();
        if songs.is_empty() {
            return 0;
        }
        let guest = self.guest();
        if let Some(guest) = guest.as_ref().filter(|g| g.limited) {
            // Whoever's queue it is goes by what's there when it arrives. This is so the kid hears about it.
            let shown = self.shown();
            let queue: Vec<_> = shown.queue.entries().iter().map(|e| connect::QueueEntry::clone(e)).collect();
            let at = shown.queue.at().unwrap_or(0);
            let no = songs.iter().find_map(|s| match kid_may_add(&queue, at, &guest.user, &s.id) {
                KidAnswer::Ok => None,
                KidAnswer::AlreadyThere => Some(CantDo::AlreadyThere),
                KidAnswer::TooMany => Some(CantDo::TooMany),
            });
            if let Some(no) = no {
                (guest.say)(no);
                return 0;
            }
        }
        let client = self.clients.now().ok();
        let owner = self.owner();
        self.change(|i, _| {
            let added = i.keys.added(&songs, guest.as_ref().map(|g| g.user.as_str()));
            let first = i.queue.is_empty();
            i.queue.add(added);
            if guest.is_none() {
                if first {
                    (i.client, i.owner) = (client, owner);
                }
                i.queue.hide(|s| self.keeps_out(s));
            }
            (songs.len(), if first { Tell::Load { from: 0.0, play: false } } else { Tell::Line })
        })
    }

    // -- changing it

    fn edit(&self, f: impl FnOnce(&mut queue::Queue) -> bool) -> bool {
        self.change(|i, _| {
            let did = f(&mut i.queue);
            (did, if did { Tell::Line } else { Tell::Nothing })
        })
    }

    /// Puts the entry `key` where `to` is, or at the end with none. The current song plays on.
    pub fn shift(&self, key: &str, to: Option<&str>) -> bool {
        !self.only_adds() && self.edit(|q| q.shift(key, to))
    }

    /// Never the current one. A kid in somebody else's queue can only take out their own.
    pub fn remove(&self, key: &str) -> bool {
        if let Some(guest) = self.guest().filter(|g| g.limited) {
            let shown = self.shown();
            let by = shown.queue.place(key).and_then(|i| shown.queue.entries()[i].by.as_deref());
            if !by.is_some_and(|by| same_user(by, &guest.user)) {
                return !self.only_adds();
            }
        }
        self.edit(|q| q.remove(key))
    }

    /// Takes out what was added by hand.
    pub fn clear_added(&self) -> bool {
        !self.only_adds() && self.edit(queue::Queue::clear_added)
    }

    pub fn cycle_repeat(&self) {
        if self.only_adds() {
            return;
        }
        self.edit(|q| {
            q.cycle_repeat();
            true
        });
    }

    pub fn set_repeat(&self, to: Repeat) {
        if !self.only_adds() {
            self.edit(|q| std::mem::replace(&mut q.repeat, to) != to);
        }
    }

    pub fn set_shuffle(&self, on: bool) {
        self.shuffle(on, false);
    }

    /// Another random order, whether or not it was shuffled.
    pub fn reshuffle(&self) {
        self.shuffle(true, true);
    }

    fn shuffle(&self, on: bool, fresh: bool) {
        if self.only_adds() {
            return;
        }
        if self.player().shuffles(on) {
            return self.change(|i, _| (i.queue.shuffle = on, Tell::Shown));
        }
        self.edit(|q| {
            q.set_shuffle(on, fresh, &mut below);
            true
        });
        self.keep_shuffle();
    }

    // -- playing it

    /// Goes to `key` and plays it. What's passed over is earlier now.
    pub fn play_at(&self, key: &str) {
        if self.only_adds() {
            return;
        }
        if self.shown.borrow().queue.current().is_some_and(|e| e.key == key) {
            // Back to its start, which isn't another play of it.
            self.seek(0.0);
            return self.play();
        }
        self.pressed();
        self.change(|i, _| {
            let there = i.queue.moved_to(key);
            ((), if there { Tell::Jump { play: Some(true) } } else { Tell::Nothing })
        });
    }

    pub fn play_pause(&self) {
        if self.shown.borrow().playing { self.pause() } else { self.play() }
    }

    /// At the end of the queue, plays its last song again.
    pub fn play(&self) {
        if !self.only_adds() {
            self.pressed();
            self.player().play(How::Fade);
        }
    }

    fn pressed(&self) {
        self.presses.send_modify(|n| *n += 1);
    }

    /// How often music has been asked for here: what's shown can go from playing to playing again with no pause seen between.
    pub(crate) fn presses(&self) -> watch::Receiver<u64> {
        self.presses.subscribe()
    }

    pub fn pause(&self) {
        if !self.only_adds() {
            self.player().pause(How::Fade);
        }
    }

    /// Plays, if it was paused.
    pub fn next(&self) {
        if self.only_adds() {
            return;
        }
        self.pressed();
        let going = {
            let i = lock(&self.inside);
            i.going.is_some() && i.away.is_none()
        };
        if going && self.status.online() {
            // Sent past a song it hasn't got to yet, it'd never say it had, and that's what's waited for.
            self.go_on(Some(true));
        } else {
            self.player().next();
        }
    }

    /// Back to the song's start, or the one before if it's only just begun. Paused, it stays so.
    pub fn previous(&self) {
        if self.only_adds() || self.player().previous() {
            return;
        }
        let at = self.spot().map_or(0.0, |s| s.at);
        self.change(|i, player| match i.queue.previous(at).map(|e| e.key.clone()) {
            Some(key) => {
                i.queue.moved_to(&key);
                ((), Tell::Jump { play: None })
            }
            None => {
                player.seek(0.0);
                ((), Tell::Shown)
            }
        });
    }

    /// Seconds into the song, played yet or not.
    pub fn seek(&self, to: f64) {
        if self.only_adds() {
            return;
        }
        let shown = self.shown.borrow().clone();
        // A little before the end, so there's an end to hear.
        let most = shown.length.map_or(f64::MAX, |l| (l - 0.5).max(0.0));
        let to = to.clamp(0.0, most);
        self.player().seek(to);
        if !shown.playing {
            // It isn't there yet, and nothing else says so while it's paused.
            let i = lock(&self.inside);
            self.save_at(&i, false, i.queue.place_at(to));
        }
    }

    // -- songs that are kept out

    /// Whether `song` mustn't be played now, here or by what's sent from here: it isn't on the kid's list or clean mode's,
    /// or it's been reported.
    pub(crate) fn keeps_out(&self, song: &str) -> bool {
        let too = lock(&self.blocked).clone();
        too.is_some_and(|b| b(song)) || !self.sound.songs().allowed(song)
    }

    /// What's kept out besides what isn't allowed: songs reported as bad.
    pub fn set_blocked(&self, to: Option<Blocked>) {
        *lock(&self.blocked) = to;
        self.rules_changed();
    }

    /// What's allowed or blocked has changed: puts back what can be, and takes out what can't. If the current song goes,
    /// it moves on to the next.
    pub fn rules_changed(&self) {
        self.change(|i, player| {
            // Another device's queue is another's to go over, if it wasn't sent from here.
            if i.away.as_ref().is_some_and(|a| !a.is_sent()) {
                return ((), Tell::Nothing);
            }
            i.due = true;
            ((), self.go_over(i, player))
        });
    }

    /// Takes out what may not be in it, and puts back what may again. Another device's queue only once that's done all it
    /// was asked: till then the one here may be an old one, and [`Queue::mirror`] asks again.
    fn go_over(&self, i: &mut Inside, player: &dyn Player) -> Tell {
        if player.is_behind() {
            return Tell::Nothing;
        }
        let blocked = |s: &str| self.keeps_out(s);
        let empty = i.queue.is_empty();
        let back = std::mem::take(&mut i.due) && i.queue.unhide(blocked);
        match i.queue.hide(blocked) {
            Some(Hid::Current) => Tell::Load { from: 0.0, play: player.now().borrow().playing },
            Some(Hid::TheRest) if !i.queue.is_empty() => Tell::Load { from: 0.0, play: false },
            _ if back && empty => Tell::Load { from: 0.0, play: false },
            None if !back => Tell::Nothing,
            _ => Tell::Line,
        }
    }

    // -- keeping it

    fn owner(&self) -> Option<AccountId> {
        self.clients.who_now().and_then(|w| w.id().cloned())
    }

    fn keep_shuffle(&self) {
        let i = lock(&self.inside);
        if let Some(id) = i.owner.as_ref().filter(|_| i.away.is_none()) {
            self.prefs.set(Store::Device, &own_by_id(SHUFFLE, id), i.queue.shuffle.then_some("true"));
        }
    }

    fn place(&self, i: &Inside) -> Option<Place> {
        let current = i.queue.current()?;
        let at = self.spot().filter(|s| s.key == current.key).map_or(0.0, |s| s.at);
        i.queue.place_at(at)
    }

    /// `whole`: the queue too, not just how far it's got.
    fn save(&self, i: &Inside, whole: bool) {
        self.save_at(i, whole, self.place(i));
    }

    fn save_at(&self, i: &Inside, whole: bool, place: Option<Place>) {
        // Away, it's the one that waits here that's kept, as it was.
        let Some(id) = i.owner.as_ref().filter(|_| i.away.is_none()) else { return };
        let gone = i.queue.is_empty() && i.queue.hidden().is_empty();
        let queue = whole.then(|| (!gone).then(|| i.queue.saved()));
        self.files.keep(Job { key: id.key(), queue, place });
        let files = self.files.clone();
        self.work.blocking(move || files.write()).detach();
    }

    fn keep_place(&self) {
        let i = lock(&self.inside);
        // One that's only just been given its queue doesn't say yet, and what was written then is right.
        let known = self.spot().is_some_and(|s| i.queue.current().is_some_and(|e| e.key == s.key));
        if known {
            self.save(&i, false);
        }
    }

    /// Everything's written before this returns, for when Seiðr quits.
    pub(crate) fn finish(&self) {
        self.keep_place();
        self.files.write();
    }
}

/// What the player's told after a change.
enum Tell {
    /// Nothing changed.
    Nothing,
    /// Nothing, as it knows.
    Shown,
    /// The list, around what's playing.
    Line,
    /// Another list, or another place in it that isn't near what was playing.
    Load { from: f64, play: bool },
    /// To what's current now.
    Jump { play: Option<bool> },
}

/// Each account has its own.
impl Theirs for Queue {
    fn playing(&self) -> bool {
        self.shown.borrow().playing
    }

    fn leave(&self, _who: &Who) -> Boxed<'_, ()> {
        Box::pin(async {
            // Whoever sent it away has brought it back by now.
            self.come_back(None);
            {
                let mut i = lock(&self.inside);
                let player = self.player();
                self.save(&i, true);
                // Let go of first, or emptying it would empty the one that's kept.
                (i.owner, i.client, i.going) = (None, None, None);
                i.queue = queue::Queue::default();
                player.pause(How::Now);
                player.line(i.line());
                self.show(&i, &Now::default(), true);
            }
            let files = self.files.clone();
            self.work.blocking(move || files.write()).await;
        })
    }

    /// Shown as it was left, paused. Nothing's asked of the server until it's played.
    fn arrive(&self, who: &Who) {
        let Some(id) = who.id() else { return };
        let kept = self.files.read(&id.key());
        let shuffle = self.prefs.get(Store::Device, &own_by_id(SHUFFLE, id)).as_deref() == Some("true");
        let client = self.clients.of(who);
        self.change(|i, _| {
            let (mut found, mut at) = kept.map_or_else(Default::default, |(q, p)| queue::Queue::restored(q, p));
            if found.is_empty() && found.hidden().is_empty() {
                found.shuffle = shuffle;
            }
            (i.queue, i.owner, i.client) = (found, Some(id.clone()), Some(client));
            if i.queue.hide(|s| self.keeps_out(s)).is_some_and(|h| h != Hid::Others) {
                at = 0.0;
            }
            if i.queue.is_empty() { ((), Tell::Shown) } else { ((), Tell::Load { from: at, play: false }) }
        });
    }

    fn forget(&self, id: &AccountId) -> Boxed<'_, ()> {
        let (files, key, before) = (self.files.clone(), id.key(), away::earlier(id));
        self.prefs.set(Store::Device, &own_by_id(SHUFFLE, id), None);
        Box::pin(self.work.blocking(move || {
            files.forget(&key);
            files.forget(&before);
        }))
    }
}
