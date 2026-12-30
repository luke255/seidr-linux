//! Playing through a Cast device: a speaker, a group of them or a TV. Android's `CastPlayer.kt`.
//!
//! It's a [`Player`] like this computer's own, which the queue tells what to play: the queue, its order and who may hear
//! what stay here, and this computer counts the plays and answers for the queue. The device only holds the current song
//! and the next two (`core::cast::queue`), topped up as songs change, and fetches them from [`relay`]. Each item's
//! `contentId` is its key in the queue, so what the device says names the entry it's at.
//!
//! **Nothing that's kept out of the queue is ever sent**: [`Cast::item`] asks again for each song, and the relay each time
//! one's fetched. Locks: the queue's, then this one's. What tells `connect` that it's over is called under neither.

mod link;
#[cfg(any(test, feature = "testing"))]
pub mod pretend;
mod relay;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use seidr_core::cast::protocol::{self, Item, MediaStatus, ReceiverStatus};
use seidr_core::cast::queue::{AHEAD, plan, upcoming};
use seidr_core::connect::Peer;
use seidr_core::connect::json::Value;
use seidr_core::queue::Entry;
use seidr_core::sound::next::skip;
use tokio::sync::{broadcast, watch};

use crate::clock::boottime;
use crate::library::Library;
use crate::queue::Queue;
use crate::scrobbles::Scrobbles;
use crate::server::Clients;
use crate::sound::{Heard, How, Line, News, Now, Player, Repeat, Sound, Spot, Steps, Why};
use crate::{Pace, Task, Worker, lock};
use link::{Answer, Hears, Link, kind};
use relay::Relay;

/// Of its volume, where it doesn't say.
const STEP: f64 = 0.05;
/// What's asked for here counts for more than what the device says, for this long.
const SETTLE: Duration = Duration::from_millis(2500);
const TOP_UP: Duration = Duration::from_millis(300);
const LOAD: Duration = Duration::from_secs(30);
/// For it to come for its first song. One that's let in took 3 s at most; one that isn't says nothing of it, ever.
const FETCH: Duration = Duration::from_secs(8);
/// The same once it's said that a song won't play: turned away by a firewall it says so at once, and what it fetched, however
/// little, is known by then.
const FETCHED: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_millis(1500);
const TRIES: u32 = 2;
const MOST_ERRORS: u32 = 5;
/// This much before a song's end, one that's changed did so by itself.
const NEAR_THE_END: f64 = 2.0;
/// How often it's asked where it is, once a song that repeats should have begun again.
const ASK: Duration = Duration::from_secs(5);

/// What it takes to play through one.
pub(crate) struct Around {
    pub queue: Arc<Queue>,
    pub sound: Arc<Sound>,
    pub library: Arc<Library>,
    pub clients: Arc<Clients>,
    pub scrobbles: Arc<Scrobbles>,
    pub work: Worker,
    pub pace: Pace,
    /// False: only this computer can reach the relay.
    pub nearby: bool,
    /// The one somebody chose for other devices, which the relay can't have.
    pub connect_port: Option<u16>,
}

/// What there is to tell people.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Said {
    CantPlay {
        song: String,
    },
    /// It's over: someone else plays there now.
    Taken,
    /// It's over: it can't be reached any more.
    Lost,
    /// It's over: it never came for its song, so it can't reach this computer.
    Blocked,
}

type Tell = Box<dyn Fn(&Arc<Cast>, Said) + Send + Sync>;

/// The song that's being heard, from when it was first.
struct Round {
    key: String,
    item: Option<i32>,
}

struct Inside {
    line: Line,
    index: usize,
    want: bool,
    want_since: Option<Duration>,
    /// Pressed while something was loading, so it's still to be told.
    pressed: bool,
    /// Where to begin when the window's next loaded, and what shows until then.
    start: f64,
    status: Option<MediaStatus>,
    status_since: Duration,
    /// Its own ids for what it holds, and their keys.
    items: BTreeMap<i32, String>,
    /// The entry that's on its way there.
    loading: Option<String>,
    /// The loads and jumps with no answer yet, by their turn. While there's one from before the last, what's said may be
    /// about that one, and of the same song.
    asked: Vec<u32>,
    /// The session that the last load takes the place of, whose last words may come after its answer. None once that load's
    /// been answered: a device may use its number again.
    replaces: Option<i64>,
    /// Which load it is: an older one's answer is nobody's business.
    turn: u32,
    /// Something was to be loaded while the line was down.
    owed: bool,
    returning: bool,
    ended: bool,
    round: Option<Round>,
    /// The next thing that's heard is another playing of the same song.
    again: bool,
    /// It got to this song without being told to.
    by_itself: bool,
    heard: f64,
    heard_till: Instant,
    pause_next: bool,
    /// News that it's stopped, for once `now` says so too: whoever hears it looks there.
    stopped: Option<News>,
    errors: u32,
    /// This one wouldn't play, and nothing's ever been fetched: which of the two it is isn't known yet.
    unheard: bool,
    told: bool,
    level: f64,
    step: f64,
    /// What it said of its volume while some of ours was still on its way.
    said_level: Option<f64>,
    volumes: u32,
    /// Places it's been sent to and hasn't answered yet: till then where it says it is may be from before.
    seeks: u32,
    left: bool,
}

pub(crate) struct Cast {
    me: Weak<Cast>,
    peer: Peer,
    link: Arc<Link<Cast>>,
    relay: Mutex<Option<Relay>>,
    around: Arc<Around>,
    tell: Tell,
    inside: Mutex<Inside>,
    now: watch::Sender<Now>,
    news: broadcast::Sender<News>,
    topping: Mutex<Option<Task<()>>>,
    /// Waits for it to come for its first song.
    fetch: Mutex<Option<Task<()>>>,
    going: Mutex<Vec<Task<()>>>,
}

impl Inside {
    fn current(&self) -> Option<&Entry> {
        self.line.entries.get(self.index)
    }

    fn key(&self) -> Option<&str> {
        self.current().map(|e| e.key.as_str())
    }

    fn place_of(&self, key: &str) -> Option<usize> {
        self.line.entries.iter().position(|e| e.key == key)
    }

    /// The entry the device says it's at.
    fn said_key(&self) -> Option<&str> {
        let s = self.status.as_ref()?;
        s.content_id.as_deref().or_else(|| self.items.get(&s.current_item_id?).map(String::as_str))
    }

    fn state(&self) -> &str {
        self.status.as_ref().map_or("", |s| &s.player_state)
    }

    /// It's making sound.
    fn sounds(&self) -> bool {
        self.state() == "PLAYING" && self.loading.is_none() && !self.ended
    }

    fn length(&self) -> Option<f64> {
        let said = self.status.as_ref().filter(|_| self.loading.is_none()).and_then(|s| s.duration_s);
        let own = || self.current().map(|e| f64::from(e.duration));
        said.filter(|l| *l > 0.0).or_else(own).filter(|l| *l > 0.0)
    }

    /// Seconds into the song, however far that is past its end.
    fn unbound(&self) -> f64 {
        match &self.status {
            _ if self.ended => 0.0,
            Some(s) if self.loading.is_none() && self.said_key() == self.key() => {
                let since = boottime().saturating_sub(self.status_since).as_secs_f64();
                s.current_time_s + if s.player_state == "PLAYING" { since } else { 0.0 }
            }
            _ => self.start,
        }
    }

    /// The load or jump of `turn` has its answer. Whether that's the last one, with nothing heard of it before.
    fn is_answered(&mut self, turn: u32) -> bool {
        let last = turn == self.turn;
        self.asked.retain(|t| *t != turn && !last);
        if last {
            self.replaces = None;
        }
        last && self.loading.is_some()
    }

    fn at(&self) -> f64 {
        let at = self.unbound().max(0.0);
        self.length().map_or(at, |l| at.min(l))
    }

    /// Adds what's been heard since it was last looked at. Before anything's changed.
    fn count(&mut self) {
        let now = Instant::now();
        if self.sounds() {
            self.heard += now.duration_since(self.heard_till).as_secs_f64();
        }
        self.heard_till = now;
    }

    fn wants(&mut self, on: bool) {
        (self.want, self.want_since) = (on, Some(boottime()));
    }

    fn is_settled(&self) -> bool {
        self.want_since.is_none_or(|at| boottime().saturating_sub(at) > SETTLE)
    }

    /// Too many in a row wouldn't play: nothing's tried until somebody asks for something.
    fn gave_up(&self) -> bool {
        self.errors >= MOST_ERRORS
    }

    fn most(&self) -> i32 {
        ((1.0 / self.step).round() as i32).max(1)
    }

    fn steps(&self) -> Steps {
        let max = self.most();
        Steps { level: ((self.level / self.step).round() as i32).clamp(0, max), max, only: false }
    }

    fn next(&self) -> Option<usize> {
        skip(self.line.entries.len(), self.index, self.line.repeat)
    }
}

impl Cast {
    /// Connects, and starts the receiver. Nothing plays until it's given a queue.
    pub async fn open(peer: Peer, around: &Arc<Around>, tell: Tell) -> std::io::Result<Arc<Cast>> {
        let inside = Inside {
            line: Line::default(),
            index: 0,
            want: false,
            want_since: None,
            pressed: false,
            start: 0.0,
            status: None,
            status_since: Duration::ZERO,
            items: BTreeMap::new(),
            loading: None,
            asked: Vec::new(),
            replaces: None,
            turn: 0,
            owed: false,
            returning: false,
            ended: false,
            round: None,
            again: false,
            by_itself: false,
            heard: 0.0,
            heard_till: Instant::now(),
            pause_next: false,
            stopped: None,
            errors: 0,
            unheard: false,
            told: false,
            level: 0.0,
            step: STEP,
            said_level: None,
            volumes: 0,
            seeks: 0,
            left: false,
        };
        let cast = Arc::new_cyclic(|me: &Weak<Cast>| Cast {
            me: me.clone(),
            link: Link::new(peer.clone(), me.clone(), around.work.clone(), around.pace),
            peer,
            relay: Mutex::default(),
            around: around.clone(),
            tell,
            inside: Mutex::new(inside),
            now: watch::Sender::default(),
            news: broadcast::Sender::new(64),
            topping: Mutex::default(),
            fetch: Mutex::default(),
            going: Mutex::default(),
        });
        // Its line's closed if this isn't waited for to the end.
        let opened = async {
            cast.link.open().await?;
            Relay::start(around, &around.work).await
        };
        match opened.await {
            Ok(relay) => *lock(&cast.relay) = Some(relay),
            Err(e) => {
                cast.link.hang_up();
                return Err(e);
            }
        }
        let counts = around.scrobbles.count_for(&cast, &around.queue);
        *lock(&cast.going) = vec![counts, around.work.spawn(minds_repeat(cast.me.clone(), around.pace))];
        Ok(cast)
    }

    pub fn peer(&self) -> &Peer {
        &self.peer
    }

    /// What it's about to be given, so that's what shows from the start.
    pub fn expects(&self, entries: &[Entry], at: usize, from: f64, play: bool) {
        self.with(|_, i| {
            i.line.entries = entries.into();
            (i.index, i.start) = (at, from);
            i.wants(play);
        });
    }

    /// It goes quiet, and the line's closed. Nobody can fetch anything from here from now on.
    pub async fn leave(&self) {
        if self.is_over() {
            return;
        }
        self.link.stop().await;
    }

    /// True if it was already.
    fn is_over(&self) -> bool {
        let was = std::mem::replace(&mut lock(&self.inside).left, true);
        lock(&self.topping).take();
        lock(&self.fetch).take();
        lock(&self.going).clear();
        lock(&self.relay).take();
        was
    }

    fn is_gone(&self, said: Said) {
        if self.is_over() {
            return;
        }
        self.link.hang_up();
        if let Some(me) = self.me.upgrade() {
            (self.tell)(&me, said);
        }
    }

    fn with(&self, f: impl FnOnce(&Self, &mut Inside)) {
        let mut i = lock(&self.inside);
        i.count();
        f(self, &mut i);
        let now = Now {
            key: i.key().map(str::to_owned),
            song: i.current().map(|e| e.song_id.clone()),
            playing: i.want && !i.ended && i.current().is_some(),
            waiting: i.want && !i.ended && (i.loading.is_some() || i.state() != "PLAYING"),
            length: i.length(),
            steps: Some(i.steps()),
        };
        self.now.send_if_modified(|was| std::mem::replace(was, now.clone()) != now);
        if let Some(news) = i.stopped.take() {
            self.says(news);
        }
    }

    fn says(&self, news: News) {
        // Nobody has to be listening.
        _ = self.news.send(news);
    }

    /// Goes on with `then` once what was asked has been answered, or hasn't for too long.
    fn after(&self, answer: Answer, then: impl FnOnce(&Self, Option<Value<'static>>) + Send + 'static) {
        let me = self.me.clone();
        let wait = async move {
            let said = answer.get().await;
            if let Some(me) = me.upgrade() {
                then(&me, said);
            }
        };
        self.around.work.spawn(wait).detach();
    }

    // -- what it's given

    /// What the device is told of a song. None for one that may not be played from here.
    fn item(&self, e: &Entry) -> Option<Item> {
        if self.around.queue.keeps_out(&e.song_id) {
            return None;
        }
        let here = self.link.here()?;
        let relay = lock(&self.relay);
        let relay = relay.as_ref()?;
        let art = e.cover_art.as_deref().filter(|c| self.around.library.shows_cover(c));
        Some(Item {
            key: e.key.clone(),
            url: relay.song(here, &e.song_id),
            // It only chooses the device's player, which looks at the file itself.
            content_type: "audio/flac".into(),
            title: e.title.clone(),
            artist: e.artist.clone(),
            album: e.album.clone(),
            art: art.map(|c| relay.art(here, c)),
            duration_s: e.duration,
        })
    }

    fn items(&self, i: &Inside, keys: &[String]) -> Vec<Item> {
        keys.iter().filter_map(|k| self.item(i.line.entries.get(i.place_of(k)?)?)).collect()
    }

    /// The keys that should follow the current one there.
    fn follow(&self, i: &Inside) -> Vec<String> {
        let current = i.key();
        let mut index = 0;
        let mut keys = vec![];
        for e in i.line.entries.iter() {
            if Some(e.key.as_str()) == current {
                index = keys.len();
            } else if self.around.queue.keeps_out(&e.song_id) {
                continue;
            }
            keys.push(e.key.as_str());
        }
        upcoming(&keys, index, i.line.repeat == Repeat::All, AHEAD).into_iter().map(str::to_owned).collect()
    }

    /// The window afresh, from where it should be.
    fn load_window(&self, i: &mut Inside) {
        let Some(current) = i.current().cloned() else { return };
        i.turn = i.turn.wrapping_add(1);
        (i.ended, i.pressed) = (false, false);
        if self.link.here().is_none() {
            i.owed = true;
            return;
        }
        // If it's just been taken out, the queue is about to say what's next.
        let Some(first) = self.item(&current) else { return };
        let mut window = vec![first];
        window.extend(self.items(i, &self.follow(i)));
        i.items.clear();
        (i.loading, i.replaces) = (Some(current.key.clone()), self.link.session());
        i.asked.push(i.turn);
        i.unheard = false;
        let (turn, one) = (i.turn, i.line.repeat == Repeat::One);
        self.expect_a_fetch();
        // Answered once it plays, which can take a while.
        let wait = self.around.pace.limit(LOAD);
        let answer = self.link.media_within(wait, |n| protocol::queue_load(n, &window, i.want, i.start, one));
        self.after(answer, move |me, said| {
            me.with(|me, i| {
                if !i.is_answered(turn) {
                    return;
                }
                match said.as_ref().map(kind) {
                    Some(Some(no @ ("LOAD_FAILED" | "INVALID_REQUEST" | "INVALID_PLAYER_STATE"))) => {
                        log::info!("a Cast device didn't load a song: {no}");
                        i.loading = None;
                        me.failed(i);
                    }
                    // No word either way, or it came while others were in the way: where's it got to?
                    _ => me.after(me.link.media(protocol::get_status), |_, _| {}),
                }
            });
        });
    }

    /// It's given up on if nothing's ever asked for. Once it's come, it can.
    fn expect_a_fetch(&self) {
        let mut fetch = lock(&self.fetch);
        // Counted from the first, however often they skip meanwhile.
        if fetch.is_none() && !self.was_asked() {
            *fetch = Some(self.gives_up_in(self.around.pace.limit(FETCH)));
        }
    }

    /// Then, if it still hasn't come. If it has, and a song failed meanwhile, that's the song's doing after all.
    fn gives_up_in(&self, wait: Duration) -> Task<()> {
        let me = self.me.clone();
        self.around.work.spawn(async move {
            let me = loop {
                tokio::time::sleep(wait).await;
                let Some(me) = me.upgrade() else { return };
                // A line that's gone is no firewall's doing. Once that's noticed, `lost` ends this.
                let there = me.was_asked() || me.link.answers().await;
                if me.was_asked() {
                    return me.with(|me, i| {
                        if std::mem::take(&mut i.unheard) {
                            me.failed(i);
                        }
                    });
                }
                {
                    let i = lock(&me.inside);
                    if i.current().is_none() {
                        // Nothing's left to come for. The next song is waited for afresh.
                        lock(&me.fetch).take();
                        return;
                    }
                }
                if there {
                    break me;
                }
            };
            log::info!("a Cast device never came for its song: is there a firewall?");
            if me.is_over() {
                return;
            }
            (me.tell)(&me, Said::Blocked);
            // Its receiver goes on waiting for the song, and wouldn't come for the next one either, however open it is by
            // then. By another task: this one ended with the rest.
            let work = me.around.work.clone();
            work.spawn(async move { me.link.stop().await }).detach();
        })
    }

    fn was_asked(&self) -> bool {
        lock(&self.relay).as_ref().is_some_and(Relay::was_asked)
    }

    fn tell_media(&self, i: &Inside, command: &'static str) {
        if let Some(session) = self.link.session().filter(|_| i.status.is_some()) {
            self.after(self.link.media(|n| protocol::media_command(command, n, session)), |_, _| {});
        }
    }

    fn top_up_soon(&self) {
        let (me, wait) = (self.me.clone(), self.around.pace.of(TOP_UP));
        let top_up = async move {
            tokio::time::sleep(wait).await;
            if let Some(me) = me.upgrade() {
                me.top_up().await;
            }
        };
        *lock(&self.topping) = Some(self.around.work.spawn(top_up));
    }

    /// What's true of it while nothing's on its way: its session, and the item it's at.
    fn steady(i: &Inside, session: Option<i64>) -> Option<(i64, Option<i32>)> {
        let busy = i.left || i.owed || i.ended || i.gave_up() || i.loading.is_some() || i.current().is_none();
        Some((session.filter(|_| !busy)?, i.status.as_ref()?.current_item_id))
    }

    /// Makes what the device holds what the queue says comes next.
    async fn top_up(&self) {
        let mut asks = None;
        self.with(|me, i| {
            let Some((session, item)) = Self::steady(i, me.link.session()) else { return };
            let is_there = item.and_then(|id| i.items.get(&id)).map(String::as_str) == i.key();
            match item.filter(|_| is_there) {
                Some(item) => asks = Some((session, item)),
                None => {
                    i.start = 0.0;
                    me.load_window(i);
                }
            }
        });
        let Some((session, item)) = asks else { return };
        let Some(ids) = self.link.media(|n| protocol::queue_item_ids(n, session)).get().await else { return };
        let ids = protocol::item_ids(&ids);
        let unknown: Vec<_> = {
            let i = lock(&self.inside);
            ids.iter().copied().filter(|id| !i.items.contains_key(id)).collect()
        };
        if !unknown.is_empty()
            && let Some(found) = self.link.media(|n| protocol::queue_items(n, session, &unknown)).get().await
        {
            lock(&self.inside).items.extend(protocol::item_keys(&found));
        }
        let still = |me: &Self, i: &Inside| Self::steady(i, me.link.session()) == Some((session, Some(item)));
        let mut change = None;
        self.with(|me, i| {
            if !still(me, i) {
                return;
            }
            let held: Vec<_> = ids.iter().filter_map(|id| Some((*id, i.items.get(id)?.clone()))).collect();
            let follow = me.follow(i);
            change = plan(&held, item, &follow.iter().map(String::as_str).collect::<Vec<_>>());
            if change.is_none() {
                i.start = i.at();
                me.load_window(i);
            }
        });
        let Some(change) = change else { return };
        if !change.remove.is_empty() {
            self.link.media(|n| protocol::queue_remove(n, session, &change.remove)).get().await;
            lock(&self.inside).items.retain(|id, _| !change.remove.contains(id));
        }
        let mut added = None;
        self.with(|me, i| {
            let add = if still(me, i) { me.items(i, &change.insert) } else { vec![] };
            if !add.is_empty() {
                added = Some(me.link.media(|n| protocol::queue_insert(n, session, &add)));
            }
        });
        if let Some(added) = added {
            added.get().await;
        }
    }

    // -- what it says

    fn hear(&self, i: &mut Inside, s: Option<MediaStatus>) {
        let Some(mut s) = s else {
            i.status = None;
            return;
        };
        if i.line.entries.is_empty() {
            // It was emptied while a song was on its way there.
            let plays = s.player_state != "IDLE";
            i.status = Some(s);
            if plays {
                self.tell_media(i, "STOP");
            }
            return;
        }
        if let (Some(id), Some(key)) = (s.current_item_id, &s.content_id) {
            i.items.insert(id, key.clone());
        }
        let (before, length, sounded) = (i.unbound(), i.length(), i.sounds());
        let ran_out = sounded && length.is_some_and(|l| before >= l - NEAR_THE_END);
        // One that's being replaced says so, even if it's by the same song.
        let real = s.player_state != "IDLE" || matches!(s.idle_reason.as_deref(), Some("FINISHED" | "ERROR"));
        let item = s.current_item_id;
        if i.seeks > 0 && i.loading.is_none() && item == i.status.as_ref().and_then(|was| was.current_item_id) {
            s.current_time_s = before;
        }
        if i.asked.iter().any(|t| *t != i.turn) {
            i.replaces = Some(s.media_session_id);
        }
        let old = i.replaces == Some(s.media_session_id);
        (i.status, i.status_since) = (Some(s), boottime());
        let key = i.said_key().map(str::to_owned);
        let loaded = real && key.is_some() && key == i.loading && !old;
        if loaded {
            i.loading = None;
            if let Some(round) = i.round.as_mut().filter(|r| !i.again && Some(&r.key) == key.as_ref()) {
                // The same playing of it, loaded once more.
                round.item = item;
            }
        }
        let to = key.as_deref().and_then(|k| i.place_of(k));
        let moved = i.loading.is_none() && !i.owed && to.is_some_and(|to| to != i.index);
        if let Some(to) = to.filter(|_| moved) {
            (i.index, i.start) = (to, 0.0);
        }
        if i.loading.is_none() && !i.owed {
            let over = ran_out && !moved && i.unbound() < NEAR_THE_END.min(before);
            i.again |= over;
            i.by_itself |= ran_out && (moved || over);
            self.follow_state(i, item);
        }
        // After a load, its ids are learned, so a skip can go to the next song there.
        if moved || loaded {
            self.top_up_soon();
        }
    }

    fn follow_state(&self, i: &mut Inside, item: Option<i32>) {
        let reason = i.status.as_ref().and_then(|s| s.idle_reason.clone());
        let plays = match i.state() {
            "PLAYING" => true,
            "PAUSED" => false,
            "IDLE" => {
                return match reason.as_deref() {
                    Some("FINISHED") if !i.ended => self.finished(i),
                    Some("ERROR") if !i.gave_up() => self.failed(i),
                    _ => {}
                };
            }
            _ => return,
        };
        if std::mem::take(&mut i.pressed) {
            if i.want != plays {
                self.tell_media(i, if i.want { "PLAY" } else { "PAUSE" });
            }
        } else if i.is_settled() {
            i.want = plays;
        }
        if !plays {
            return;
        }
        (i.errors, i.ended) = (0, false);
        let Some(e) = i.current().cloned() else { return };
        let same = i.round.as_ref().is_some_and(|r| {
            let another = r.item.is_some() && item.is_some() && r.item != item;
            r.key == e.key && !another
        });
        if same && !std::mem::take(&mut i.again) {
            return;
        }
        i.round = Some(Round { key: e.key.clone(), item });
        (i.again, i.heard) = (false, 0.0);
        self.says(News::Started { key: e.key.clone(), song: e.song_id.clone() });
        if std::mem::take(&mut i.by_itself) && i.want && std::mem::take(&mut i.pause_next) {
            // It can't stop at the very end there.
            i.wants(false);
            self.tell_media(i, "PAUSE");
            i.stopped = Some(News::PausedAtEnd);
        }
    }

    /// It ran out of songs: the end, or it got ahead of what it was given.
    fn finished(&self, i: &mut Inside) {
        match i.next() {
            Some(next) => {
                (i.index, i.start, i.again, i.by_itself) = (next, 0.0, true, false);
                if std::mem::take(&mut i.pause_next) {
                    i.wants(false);
                    i.stopped = Some(News::PausedAtEnd);
                }
                self.load_window(i);
            }
            None => {
                (i.ended, i.pause_next) = (true, false);
                i.stopped = Some(News::Ended);
            }
        }
    }

    /// The current song wouldn't play there: on to the next, but not for ever.
    fn failed(&self, i: &mut Inside) {
        let Some(e) = i.current().cloned() else { return };
        if !self.was_asked() {
            // Before it's ever come for one, that's most likely why.
            if !std::mem::replace(&mut i.unheard, true) {
                *lock(&self.fetch) = Some(self.gives_up_in(FETCHED));
            }
            return;
        }
        log::info!("a Cast device couldn't play {}", e.song_id);
        if !std::mem::replace(&mut i.told, true)
            && let Some(me) = self.me.upgrade()
        {
            (self.tell)(&me, Said::CantPlay { song: e.title.clone() });
        }
        self.says(News::Failed { key: e.key.clone(), song: e.song_id.clone(), why: Why::Broken("IDLE ERROR".into()) });
        i.errors += 1;
        let next = i.next();
        match next.filter(|_| !i.gave_up()) {
            Some(next) => {
                (i.index, i.start) = (next, 0.0);
                self.load_window(i);
            }
            None => {
                (i.want, i.ended) = (false, next.is_none());
                self.says(News::GaveUp);
            }
        }
    }

    // -- what's asked of it

    /// To another song, or a place in this one that has to be loaded.
    fn go(&self, i: &mut Inside, to: usize, at: f64) {
        let Some(key) = i.line.entries.get(to).map(|e| e.key.clone()) else { return };
        let held = i.items.iter().find(|(_, k)| **k == key).map(|(id, _)| *id);
        let steady = !i.gave_up() && !i.ended && !i.owed && i.loading.is_none() && i.status.is_some();
        let allowed = i.line.entries.get(to).is_some_and(|e| !self.around.queue.keeps_out(&e.song_id));
        // What it holds plays by itself, so paused it's loaded afresh.
        let there = held.zip(self.link.session()).filter(|_| to != i.index && steady && i.want && allowed);
        (i.index, i.start, i.errors, i.by_itself) = (to, at, 0, false);
        let Some((item, session)) = there else { return self.load_window(i) };
        i.turn = i.turn.wrapping_add(1);
        let (turn, paused) = (i.turn, i.state() == "PAUSED");
        (i.loading, i.replaces) = (Some(key), None);
        i.asked.push(turn);
        let answer = self.link.media(|n| protocol::queue_jump(n, session, item, at));
        if paused {
            self.tell_media(i, "PLAY");
        }
        self.after(answer, move |me, said| {
            me.with(|me, i| {
                if !i.is_answered(turn) {
                    return;
                }
                if said.as_ref().and_then(kind) == Some("MEDIA_STATUS") {
                    me.after(me.link.media(protocol::get_status), |_, _| {});
                } else {
                    me.load_window(i);
                }
            });
        });
    }

    fn stop_media(&self, i: &mut Inside) {
        self.tell_media(i, "STOP");
        i.turn = i.turn.wrapping_add(1);
        (i.index, i.start, i.loading, i.round, i.ended) = (0, 0.0, None, None, false);
    }

    fn give(&self, i: &mut Inside, line: Line) {
        if let Some(relay) = &*lock(&self.relay) {
            relay.only(&line.entries);
        }
        i.line = line;
    }

    fn set_level(&self, i: &mut Inside, level: i32) {
        i.level = (f64::from(level.clamp(0, i.most())) * i.step).clamp(0.0, 1.0);
        i.volumes += 1;
        let to = i.level;
        self.after(self.link.receiver(|n| protocol::set_volume(n, to)), |me, _| {
            me.with(|_, i| {
                i.volumes -= 1;
                if i.volumes == 0 {
                    i.level = i.said_level.take().unwrap_or(i.level);
                }
            });
        });
    }
}

impl Hears for Cast {
    fn receiver(self: Arc<Self>, status: ReceiverStatus) {
        if !self.link.is_among(&status.apps) {
            return self.is_gone(Said::Taken);
        }
        self.with(|_, i| {
            i.step = status.step.filter(|s| *s > 0.0).unwrap_or(i.step);
            let Some(level) = status.volume.map(|v| if status.muted { 0.0 } else { v }) else { return };
            if i.volumes > 0 { i.said_level = Some(level) } else { i.level = level }
        });
    }

    fn media(self: Arc<Self>, status: Option<MediaStatus>) {
        self.with(|me, i| {
            if !i.left {
                me.hear(i, status);
            }
        });
    }

    fn lost(self: Arc<Self>) {
        {
            let mut i = lock(&self.inside);
            if i.left || std::mem::replace(&mut i.returning, true) {
                return;
            }
            if i.loading.take().is_some() {
                i.owed = true;
            }
            // It can't come for anything meanwhile.
            lock(&self.fetch).take();
        }
        let (me, work) = (self.clone(), self.around.work.clone());
        let back = async move {
            for _ in 0..TRIES {
                tokio::time::sleep(me.around.pace.of(RETRY)).await;
                if lock(&me.inside).left {
                    return;
                }
                if !me.link.rejoin().await {
                    continue;
                }
                me.with(|me, i| {
                    i.returning = false;
                    if std::mem::take(&mut i.owed) {
                        me.load_window(i);
                    } else if i.current().is_some() {
                        me.expect_a_fetch();
                    }
                });
                me.top_up_soon();
                if me.link.here().is_none() {
                    // It went again before anybody was told.
                    me.lost();
                }
                return;
            }
            me.is_gone(Said::Lost);
        };
        work.spawn(back).detach();
    }
}

/// Asks where it is once a song that repeats should have begun again: some don't say, and each round's a play.
async fn minds_repeat(me: Weak<Cast>, pace: Pace) {
    loop {
        tokio::time::sleep(pace.of(ASK)).await;
        let Some(me) = me.upgrade() else { return };
        let i = lock(&me.inside);
        let over = i.length().is_some_and(|l| i.unbound() > l + 1.0);
        if over && i.sounds() && i.line.repeat == Repeat::One {
            me.after(me.link.media(protocol::get_status), |_, _| {});
        }
    }
}

impl Player for Cast {
    fn load(&self, line: Line, at: usize, from: f64, play: bool) {
        self.with(|me, i| {
            me.give(i, line);
            if i.line.entries.is_empty() {
                return me.stop_media(i);
            }
            (i.index, i.start, i.errors) = (at.min(i.line.entries.len() - 1), from, 0);
            i.wants(play);
            me.load_window(i);
        });
    }

    fn line(&self, line: Line) {
        self.with(|me, i| {
            let (key, one) = (i.key().map(str::to_owned), i.line.repeat == Repeat::One);
            me.give(i, line);
            if i.line.entries.is_empty() {
                return me.stop_media(i);
            }
            match key.and_then(|k| i.place_of(&k)) {
                Some(at) => i.index = at,
                None => {
                    (i.index, i.start) = (i.index.min(i.line.entries.len() - 1), 0.0);
                    return me.load_window(i);
                }
            }
            let now = i.line.repeat == Repeat::One;
            if let Some(session) = me.link.session().filter(|_| now != one) {
                me.after(me.link.media(|n| protocol::queue_repeat(n, session, now)), |_, _| {});
            }
            me.top_up_soon();
        });
    }

    fn jump(&self, key: &str, from: f64, play: Option<bool>) {
        self.with(|me, i| {
            let Some(to) = i.place_of(key) else { return };
            if let Some(play) = play {
                i.wants(play);
            }
            me.go(i, to, from);
        });
    }

    fn next(&self) {
        self.with(|me, i| {
            if let Some(to) = i.next() {
                i.wants(true);
                i.again = to == i.index;
                me.go(i, to, 0.0);
            }
        });
    }

    fn play(&self, _how: How) {
        self.with(|me, i| {
            i.wants(true);
            if i.gave_up() || i.ended {
                (i.start, i.again) = (0.0, i.again || i.ended);
                i.errors = 0;
                me.load_window(i);
            } else if i.loading.is_some() {
                i.pressed = true;
            } else if matches!(i.state(), "" | "IDLE") {
                i.start = i.at();
                me.load_window(i);
            } else {
                me.tell_media(i, "PLAY");
            }
        });
    }

    fn pause(&self, _how: How) {
        self.with(|me, i| {
            i.wants(false);
            if i.loading.is_some() {
                i.pressed = true;
            } else {
                me.tell_media(i, "PAUSE");
            }
        });
    }

    fn seek(&self, to: f64) {
        self.with(|me, i| {
            let Some(key) = i.key().map(str::to_owned) else { return };
            let there = !i.gave_up() && !i.ended && i.loading.is_none() && i.said_key() == Some(key.as_str());
            let session = me.link.session().filter(|_| there && i.state() != "IDLE");
            if let (Some(session), Some(s)) = (session, &mut i.status) {
                // Shown at once: what it says next confirms it.
                s.current_time_s = to;
                i.status_since = boottime();
                i.seeks += 1;
                me.after(me.link.media(|n| protocol::seek(n, session, to)), |me, _| {
                    me.with(|_, i| i.seeks -= 1);
                });
            } else {
                me.go(i, i.index, to);
            }
            me.says(News::Seeked { key, at: to });
        });
    }

    fn pause_at_end(&self, on: bool) {
        lock(&self.inside).pause_next = on;
    }

    fn now(&self) -> watch::Receiver<Now> {
        self.now.subscribe()
    }

    fn spot(&self) -> Option<Spot> {
        let mut i = lock(&self.inside);
        i.count();
        Some(Spot { key: i.key()?.to_owned(), at: i.at(), played: i.heard })
    }

    fn news(&self) -> broadcast::Receiver<News> {
        self.news.subscribe()
    }

    fn volume(&self) -> Option<f64> {
        let steps = lock(&self.inside).steps();
        Some(f64::from(steps.level) / f64::from(steps.max))
    }

    fn set_volume(&self, to: f64) {
        self.with(|me, i| {
            let level = (to.clamp(0.0, 1.0) * f64::from(i.most())).round() as i32;
            if level != i.steps().level {
                me.set_level(i, level);
            }
        });
    }

    fn press_volume(&self, up: bool) {
        self.with(|me, i| me.set_level(i, i.steps().level + if up { 1 } else { -1 }));
    }

    fn audible(&self, _frames: usize) -> Option<Heard> {
        None
    }
}
