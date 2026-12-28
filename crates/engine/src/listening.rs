//! Listening now: tells the others on the server what this computer plays, and says what they play. The rules and the
//! format are `seidr_core::listening`'s, and Android's `Listening.kt` and `ListeningReporter.kt` do the same.
//!
//! **Telling** ([`Listening::report`]) is worked out from the queue each time something may have changed, once it's been
//! quiet for a moment. What was last written is kept with the login it was written as, so whoever's put away, goes private
//! or quits is taken off by the same way. Music that plays on another device is that one's to tell.
//!
//! **Hearing** goes on only while something on screen holds a [`Looking`], and the window can be seen. What a kid mustn't see of a song is taken out
//! here, by [`Library::as_heard`]: nothing past this has the rest.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use seidr_core::connect::message::COMPUTER;
use seidr_core::connect::text::same_user;
use seidr_core::faces::{Face, faces, key};
pub use seidr_core::listening::{Card, Listener};
use seidr_core::listening::{
    DeviceStatus, NAME, Output, PAUSE, PLAY, STOP, StatusList, cards, is_status_list, listeners, until,
};
use seidr_core::server::model::{NowPlaying, Playlist, Song};
use seidr_core::server::{Error, PlaylistChange, Why};
use tokio::sync::{Notify, broadcast, watch};
use tokio::time::Instant;

use crate::bus::{Bus, Change, Hook};
use crate::choices::word;
use crate::clock::now_ms;
use crate::connect::Connect;
use crate::db::{Prefs, Store, own_by_id};
use crate::engine::Pace;
use crate::library::Library;
use crate::listing::Listing;
use crate::live::Live;
use crate::queue::Queue;
use crate::scrobbles::{SHARES, Scrobbles};
use crate::server::{Client, Clients};
use crate::session::{InUse, Who};
use crate::sound::{News, Sound};
use crate::status::ServerStatus;
use crate::synced::Synced;
use crate::{Task, Worker, lock};

/// A skip is a burst of changes.
const SETTLE: Duration = Duration::from_millis(700);
/// Each device writes the whole list, so one that had read it before this one wrote puts back what was there. By now it's
/// done that.
const AFTER: Duration = Duration::from_secs(2);
/// As often at most for each piece of news: a server may not keep it as it was written.
const LOOKS: u32 = 3;
/// In case no word comes: the server may not be Navidrome.
const POLL: Duration = Duration::from_secs(30);
/// Several devices' news often comes together.
const GATHER: Duration = Duration::from_millis(300);
/// From one page to the next nobody's looking for a moment.
const LINGER: Duration = Duration::from_secs(5);
/// How long quitting waits to say so.
const QUIT: Duration = Duration::from_secs(2);
/// A place this near where it's expected isn't news.
const SLACK: i64 = 5000;
const SONGS: usize = 200;
/// They went private and the server hasn't been told: the song it still has them down for. Kept, as Seiðr may be quit first.
const OWED: &str = "listening_owed";

/// Everybody else who's listening.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Others {
    /// Playing first, then the latest news.
    pub listeners: Vec<Listener>,
    songs: HashMap<String, Song>,
    faces: BTreeMap<String, Face>,
}

impl Others {
    /// Anybody's picture and colour.
    pub fn face(&self, user: &str) -> Face {
        self.faces.get(&key(user)).cloned().unwrap_or_default()
    }

    /// What they're listening to, as whoever's in use may see it. None if it couldn't be looked up.
    pub fn song(&self, of: &Listener) -> Option<&Song> {
        self.songs.get(&of.song_id)
    }

    /// One for each person, or for everybody sharing a queue.
    pub fn cards(&self) -> Vec<Card> {
        cards(&self.listeners)
    }

    /// Whoever's playing from this playlist.
    pub fn from_playlist(&self, id: &str) -> Vec<Listener> {
        self.listeners.iter().filter(|l| l.playlist_id.as_deref() == Some(id)).cloned().collect()
    }

    /// Whoever's playing something on this album, from wherever.
    pub fn from_album(&self, id: &str) -> Vec<Listener> {
        let on = |l: &&Listener| self.song(l).is_some_and(|s| s.album_id.as_deref() == Some(id));
        self.listeners.iter().filter(on).cloned().collect()
    }
}

pub(crate) struct Parts {
    /// Emptied by [`crate::engine::Seat`] the moment somebody else is in use.
    pub others: Arc<watch::Sender<Arc<Others>>>,
    pub clients: Arc<Clients>,
    pub in_use: watch::Receiver<InUse>,
    pub library: Arc<Library>,
    pub listing: Arc<Listing>,
    pub queue: Arc<Queue>,
    pub sound: Arc<Sound>,
    pub scrobbles: Arc<Scrobbles>,
    pub synced: Arc<Synced>,
    pub connect: Arc<Connect>,
    pub live: Live,
    pub status: Arc<ServerStatus>,
    pub prefs: Prefs,
    pub bus: Arc<Bus>,
    pub work: Worker,
    pub pace: Pace,
}

pub struct Listening {
    p: Parts,
    /// How many things on screen show the others.
    looking: watch::Sender<usize>,
    poke: Notify,
    /// Private listening, for who has the choice.
    private: watch::Sender<Option<bool>>,
    /// Held while the server's told, so it hears things in order.
    told: tokio::sync::Mutex<Option<Told>>,
    /// Addresses whose server won't take a playback report: asked once.
    silent: Mutex<HashSet<String>>,
    quitting: AtomicBool,
}

/// What the server was last told.
struct Told {
    client: Arc<Client>,
    /// Their status list, once found or made.
    list: Option<String>,
    status: Option<DeviceStatus>,
    /// Sent since, but no answer came. It may have been heard all the same.
    unsure: Option<DeviceStatus>,
    /// How often it's still to be looked whether the list says so.
    looks: u32,
}

/// Keeps [`Listening::others`] fresh until it's dropped.
#[must_use = "dropping it lets go"]
pub struct Looking(Arc<Listening>);

impl Drop for Looking {
    fn drop(&mut self) {
        self.0.looking.send_modify(|n| *n = n.saturating_sub(1));
    }
}

impl Listening {
    pub(crate) fn new(p: Parts) -> Arc<Listening> {
        Arc::new(Listening {
            p,
            looking: watch::Sender::default(),
            poke: Notify::new(),
            private: watch::Sender::default(),
            told: tokio::sync::Mutex::default(),
            silent: Mutex::default(),
            quitting: AtomicBool::new(false),
        })
    }

    pub(crate) fn start(self: &Arc<Self>) -> [Task<()>; 2] {
        self.p.bus.hook(self.clone());
        [self.p.work.spawn(self.clone().report()), self.p.work.spawn(self.clone().hear())]
    }

    // -- private listening

    /// Whether private listening is on. None for whoever has no say in it: a kid's login always shares, and the guest's
    /// never does.
    pub fn private(&self) -> watch::Receiver<Option<bool>> {
        self.private.subscribe()
    }

    /// Theirs from now on, on their other devices too.
    pub fn set_private(&self, on: bool) {
        let who = self.p.in_use.borrow().account.clone();
        if let Some(id) = who.as_ref().filter(|w| !w.login.is_limited()).and_then(Who::id) {
            self.p.prefs.set(Store::Portable, &own_by_id(SHARES, id), Some(word(!on)));
        }
        self.look_at_private();
    }

    fn look_at_private(&self) {
        let who = self.p.in_use.borrow().account.clone().filter(|w| !w.login.is_limited());
        let now = who.map(|w| !self.p.scrobbles.shares(&w));
        self.private.send_if_modified(|p| std::mem::replace(p, now) != now);
    }

    // -- telling the others

    /// For as long as the engine lives.
    async fn report(self: Arc<Self>) {
        let p = &self.p;
        let (mut in_use, mut shown, mut players) = (p.in_use.clone(), p.queue.watch(), p.queue.players());
        let (mut news, mut output, mut name) = (p.queue.news(), p.sound.output_kind(), p.connect.name());
        let (mut synced, mut private) = (p.synced.news(), self.private.subscribe());
        let (mut visitor, mut status) = (p.scrobbles.visitor_shares(), p.status.watch());
        // Nothing of it's been heard yet, or it's come to its end: what's there isn't being listened to.
        let (mut idle, mut playing) = (true, false);
        let (mut due, mut owed, mut returns): (Option<Instant>, bool, u32) = (None, false, p.status.now().returns);
        let (mut who, mut look) = (None, None::<Instant>);
        loop {
            let now = in_use.borrow_and_update().now().cloned();
            if !is_same(now.as_ref(), who.as_ref()) {
                (idle, playing, due, owed) = (true, false, None, false);
                self.look_at_private();
                if now.as_ref().is_some_and(|w| self.owed(w).is_some()) {
                    due = Some(Instant::now());
                }
                // In the background, as they don't wait for each other. The lock keeps them in order.
                let (me, here) = (self.clone(), now.clone());
                p.work.spawn(async move { me.put_away(here.as_ref()).await }).detach();
            }
            who = now;
            let mut wait = SETTLE;
            let at = async |at: Option<Instant>| match at {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            };
            tokio::select! {
                r = in_use.changed() => { if r.is_err() { return } continue }
                r = shown.changed() => if r.is_err() { return },
                r = players.changed() => { if r.is_err() { return } idle = !shown.borrow().playing }
                n = news.recv() => match n {
                    Ok(News::Started { .. }) => idle = false,
                    Ok(News::Ended | News::GaveUp) => idle = true,
                    Err(broadcast::error::RecvError::Closed) => return,
                    _ => {}
                },
                r = output.changed() => if r.is_err() { return },
                r = name.changed() => if r.is_err() { return },
                r = synced.changed() => { if r.is_err() { return } self.look_at_private(); continue }
                r = private.changed() => { if r.is_err() { return } wait = Duration::ZERO }
                r = visitor.changed() => { if r.is_err() { return } wait = Duration::ZERO }
                r = status.changed() => {
                    if r.is_err() { return }
                    let (was, now) = (returns, status.borrow_and_update().returns);
                    returns = now;
                    if was == now || !owed { continue }
                }
                () = at(due) => {
                    due = None;
                    if let Some(who) = &who {
                        owed = !self.tell(who, idle).await;
                        look = Some(Instant::now() + p.pace.of(AFTER));
                    }
                    continue;
                }
                () = at(look) => {
                    look = None;
                    if let Some(who) = &who && self.look_again(who).await {
                        look = Some(Instant::now() + p.pace.of(AFTER));
                    }
                    continue;
                }
            }
            let plays = shown.borrow_and_update().playing;
            if plays && !playing {
                idle = false;
            }
            playing = plays;
            due = Some(Instant::now() + p.pace.of(wait));
        }
    }

    /// What this computer does now, for `who`. None if that's nobody's business: they don't share.
    fn status(&self, who: &Who, idle: bool) -> Option<DeviceStatus> {
        if !self.p.scrobbles.shares(who) {
            return None;
        }
        let at = now_ms();
        let stopped = self.stopped(at);
        let (queue, sound) = (&self.p.queue, &self.p.sound);
        // What plays on another device is that one's to tell, and a queue that's still somebody else's isn't theirs.
        // But a Cast device plays this one's, and can't tell.
        let through = self.p.connect.casts_to();
        let elsewhere = through.is_none() && !std::ptr::addr_eq(Arc::as_ptr(&queue.player()), Arc::as_ptr(sound));
        if idle || elsewhere || !is_same(queue.client().as_ref().map(|c| c.who()), Some(who)) {
            return Some(stopped);
        }
        let shown = queue.shown();
        let Some(entry) = shown.queue.current() else { return Some(stopped) };
        let ms = |secs: f64| (secs.max(0.0) * 1000.0) as i64;
        let position = queue.spot().filter(|s| s.key == entry.key).map_or(0, |s| ms(s.at));
        let state = if shown.playing { PLAY } else { PAUSE };
        Some(DeviceStatus {
            output: match through {
                Some(p) => Some(Output { kind: p.kind, name: Some(p.name) }),
                None => sound.output_kind().borrow().map(|kind| Output { kind: kind.into(), name: None }),
            },
            song: Some(entry.song_id.clone()),
            playlist: entry.ctx_playlist.clone(),
            state: state.into(),
            position,
            until: until(state, at, position, shown.length.map_or(0, ms)),
            join: seidr_core::share::notes::VERSION,
            ..stopped
        })
    }

    fn stopped(&self, at: i64) -> DeviceStatus {
        DeviceStatus {
            name: self.p.connect.name().borrow().clone(),
            kind: COMPUTER.into(),
            output: None,
            song: None,
            playlist: None,
            state: STOP.into(),
            position: 0,
            at,
            until: at,
            join: 0,
        }
    }

    /// False if there's something still to be told, once the server's back.
    async fn tell(&self, who: &Who, idle: bool) -> bool {
        let mut told = self.told.lock().await;
        if self.quitting.load(Ordering::SeqCst) || self.p.in_use.borrow().now() != Some(who) {
            return true;
        }
        // As it is by now, whatever the last one took.
        let status = self.status(who, idle);
        let told = match &mut *told {
            Some(t) if is_same(Some(t.client.who()), Some(who)) => t,
            t => t.insert(Told { client: self.p.clients.of(who), list: None, status: None, unsure: None, looks: 0 }),
        };
        // Their password may be another by now.
        told.client = self.p.clients.of(who);
        if status.is_some() {
            self.owe(who, None);
        } else if told.is_news(None) {
            // Before it's tried: it may be quit meanwhile.
            self.owe(who, Some(told.song()));
        } else if let Some(song) = self.owed(who) {
            // From before Seiðr was quit.
            told.status = Some(DeviceStatus { song: Some(song).filter(|s| !s.is_empty()), ..self.stopped(now_ms()) });
        }
        let is_private = status.is_none();
        let done = !told.is_news(status.as_ref()) || (self.p.status.online() && self.say(told, status).await.is_ok());
        if done && is_private {
            self.owe(who, None);
        }
        done
    }

    /// Whether the list still says what it was told, and if it doesn't, says it again. True if it's to be looked at once more.
    async fn look_again(&self, who: &Who) -> bool {
        let mut told = self.told.lock().await;
        let Some(told) = told.as_mut().filter(|t| is_same(Some(t.client.who()), Some(who))) else { return false };
        let here = !self.quitting.load(Ordering::SeqCst) && self.p.in_use.borrow().now() == Some(who);
        // What's unsure is told again anyway.
        if !here || told.looks == 0 || told.unsure.is_some() || !self.p.scrobbles.shares(who) {
            return false;
        }
        let (Some(status), Some(id)) = (told.status.clone(), told.list.clone()) else { return false };
        told.looks -= 1;
        // If it's gone, they went private on another device, and it has to stay gone.
        let Ok(list) = told.client.strict.playlist(&id).await else { return false };
        let all = list.into_inner().comment.as_deref().and_then(StatusList::from_comment).unwrap_or_default();
        let there = all.devices.iter().find(|(id, _)| id == self.p.connect.id()).map(|(_, s)| s);
        let stands = match there {
            Some(s) if status.state == STOP => s.state == STOP,
            Some(s) => s.at == status.at,
            None => status.state == STOP,
        };
        if stands {
            return false;
        }
        log::info!("another device wrote over what the others were told");
        // It may have been taken down since, and `write` would make another.
        let done = self.put(told, &id, &status).await;
        if done.is_ok() || done.is_err_and(|e| e.not_found()) {
            told.unsure = None;
        }
        true
    }

    fn owed(&self, who: &Who) -> Option<String> {
        self.p.prefs.get(Store::Device, &own_by_id(OWED, who.id()?))
    }

    fn owe(&self, who: &Who, song: Option<&str>) {
        let Some(id) = who.id() else { return };
        match song {
            Some(song) => self.p.prefs.set_theirs(OWED, id, song),
            None if self.owed(who).is_some() => self.p.prefs.set(Store::Device, &own_by_id(OWED, id), None),
            None => {}
        }
    }

    /// Whoever was here before `now` doesn't listen here any more.
    async fn put_away(&self, now: Option<&Who>) {
        let mut told = self.told.lock().await;
        if let Some(mut t) = told.take_if(|t| !is_same(Some(t.client.who()), now)) {
            _ = self.stop(&mut t).await;
        }
    }

    async fn stop(&self, told: &mut Told) -> Result<(), Error> {
        if [&told.status, &told.unsure].into_iter().flatten().all(|s| s.state == STOP) {
            return Ok(());
        }
        self.say(told, Some(self.stopped(now_ms()))).await
    }

    /// Seiðr's going. Others would think it plays on till the end of the song.
    pub(crate) fn finish(&self, runtime: &tokio::runtime::Runtime) {
        self.quitting.store(true, Ordering::SeqCst);
        let bye = async {
            if let Some(told) = &mut *self.told.lock().await {
                let who = told.client.who().clone();
                // They went private a moment ago, and it hasn't come to telling the server.
                if !self.p.scrobbles.shares(&who) && told.is_news(None) {
                    self.owe(&who, Some(told.song()));
                }
                _ = self.stop(told).await;
            }
        };
        // On a thread of its own, as whoever's quitting may be on a runtime's, which can't wait.
        let wait = || runtime.block_on(async { tokio::time::timeout(QUIT, bye).await });
        if !std::thread::scope(|s| s.spawn(wait).join()).is_ok_and(|r| r.is_ok()) {
            log::info!("quit before the others heard");
            // What was being said when they went private still waits for its answer.
            let who = self.p.in_use.borrow().now().cloned();
            if let Some(who) = who.filter(|w| !self.p.scrobbles.shares(w) && self.owed(w).is_none()) {
                self.owe(&who, Some(""));
            }
        }
    }

    /// Tells the server, if it's news. No status: they don't share any more, on any of their devices, so the list goes.
    async fn say(&self, told: &mut Told, status: Option<DeviceStatus>) -> Result<(), Error> {
        if !told.is_news(status.as_ref()) {
            return Ok(());
        }
        let done = match &status {
            Some(status) => self.write(told, status).await,
            None => self.take_down(told).await,
        };
        if let Err(e) = done {
            log::info!("the others aren't told: {e}");
            return Err(e);
        }
        let last = Some(told.song().to_owned()).filter(|s| !s.is_empty());
        (told.status, told.unsure, told.looks) = (status.clone(), None, LOOKS);
        if let Some(song) = status.as_ref().and_then(|s| s.song.clone()).or(last) {
            self.announce(told, &song, status.as_ref()).await;
        }
        Ok(())
    }

    /// The list goes whole, with whatever's on it. The device that plays their music hears of it in the same moment, and if
    /// each took only itself off, the last to write would put the other back. What's gone can't be written to.
    async fn take_down(&self, told: &mut Told) -> Result<(), Error> {
        let client = told.client.clone();
        told.list = None;
        let Some(id) = self.find(&client, &client.who().login.username).await? else { return Ok(()) };
        match client.strict.delete_playlist(&id).await {
            // Another of their devices was first.
            Err(e) if e.not_found() => Ok(()),
            done => done,
        }
    }

    /// Read, change, write back.
    async fn write(&self, told: &mut Told, status: &DeviceStatus) -> Result<(), Error> {
        let client = told.client.clone();
        let (server, me) = (&client.strict, &client.who().login.username);
        // The list may have been deleted since it was found: then another's found or made, once.
        for _ in 0..2 {
            let known = match told.list.take() {
                Some(id) => Some(id),
                None => self.find(&client, me).await?,
            };
            let id = match known {
                Some(id) => id,
                None => match server.create_playlist(NAME, &[]).await? {
                    Some(made) => made.id,
                    None => self.find(&client, me).await?.ok_or(Error::Incomplete("no id"))?,
                },
            };
            match self.put(told, &id, status).await {
                // Not once it's been read: what was sent then may have been heard.
                Err(e) if e.not_found() && told.list.is_none() => {}
                done => return done,
            }
        }
        Err(Error::Incomplete("no status list"))
    }

    /// On the list that's there.
    async fn put(&self, told: &mut Told, id: &str, status: &DeviceStatus) -> Result<(), Error> {
        let server = told.client.clone();
        let list = server.strict.playlist(id).await?.into_inner();
        told.list = Some(id.to_owned());
        let all = list.comment.as_deref().and_then(StatusList::from_comment).unwrap_or_default();
        let all = all.with_device(self.p.connect.id(), Some(status.clone()), now_ms());
        let comment = all.to_comment().map_err(|_| Error::Incomplete("a comment"))?;
        let public = (!list.public).then_some(true);
        let change = PlaylistChange { public, comment: Some(comment), ..PlaylistChange::default() };
        told.unsure = Some(status.clone());
        server.strict.update_playlist(id, &change).await
    }

    /// Two devices making one at once leaves two: the oldest is kept.
    async fn find(&self, client: &Client, me: &str) -> Result<Option<String>, Error> {
        let all = client.strict.playlists().await?.into_inner();
        let mine = |p: &Playlist| is_status_list(&p.name) && p.owner.as_deref().is_some_and(|o| same_user(o, me));
        let mut own: Vec<Playlist> = all.into_iter().filter(mine).collect();
        own.sort_by(|a, b| a.created.cmp(&b.created));
        let mut own = own.into_iter();
        let first = own.next().map(|p| p.id);
        for extra in own {
            if let Err(e) = client.strict.delete_playlist(&extra.id).await {
                log::info!("a second status list stays: {e}");
            }
        }
        Ok(first)
    }

    /// The server's own now playing, which other apps show. It has every open Seiðr look again too, so the list is written
    /// first. Not when one stops: the server takes all of somebody's devices for one player, and another may still play.
    async fn announce(&self, told: &Told, song: &str, status: Option<&DeviceStatus>) {
        let (client, address) = (&told.client, &told.client.who().login.url);
        let (state, position) = status.map_or((STOP, 0), |s| (s.state.as_str(), s.position));
        let name = match state {
            PLAY => "playing",
            PAUSE => "paused",
            _ => "stopped",
        };
        let is_silent = || lock(&self.silent).contains(address);
        if !is_silent() {
            let place = u64::try_from(position).unwrap_or_default();
            match client.strict.report_playback(song, place, name).await {
                Ok(()) => {}
                Err(e) if is_missing(&e) => _ = lock(&self.silent).insert(address.clone()),
                Err(e) => log::info!("what's playing isn't announced: {e}"),
            }
        }
        if (state == STOP || is_silent())
            && let Some(list) = &told.list
        {
            client.strict.ring(list).await;
        }
    }

    // -- hearing of the others

    /// Everybody else, while something holds [`Self::look`]. Nobody while offline.
    pub fn others(&self) -> watch::Receiver<Arc<Others>> {
        self.p.others.subscribe()
    }

    /// For as long as something on screen shows them.
    pub fn look(self: &Arc<Self>) -> Looking {
        self.looking.send_modify(|n| *n += 1);
        Looking(self.clone())
    }

    fn is_looked_at(&self) -> bool {
        *self.looking.borrow() > 0 && *self.p.live.seen().borrow()
    }

    /// Until that's so, or isn't. False: the engine's gone.
    async fn until_looked_at(&self, is: bool) -> bool {
        let (mut looking, mut seen) = (self.looking.subscribe(), self.p.live.seen());
        while self.is_looked_at() != is {
            tokio::select! {
                r = looking.changed() => if r.is_err() { return false },
                r = seen.changed() => if r.is_err() { return false },
            }
        }
        true
    }

    async fn hear(self: Arc<Self>) {
        let mut in_use = self.p.in_use.clone();
        loop {
            if !self.until_looked_at(true).await {
                return;
            }
            let who = in_use.borrow_and_update().now().cloned();
            let server = watch::Sender::new(vec![]);
            let gone = async {
                loop {
                    self.until_looked_at(false).await;
                    let linger = self.p.pace.of(LINGER);
                    if tokio::time::timeout(linger, self.until_looked_at(true)).await.is_err() {
                        return;
                    }
                }
            };
            let follow = async {
                match &who {
                    Some(who) => tokio::join!(self.fetch(&server), self.build(who, server.subscribe())),
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                _ = follow => {}
                () = gone => {}
                r = in_use.changed() => if r.is_err() { return },
            }
        }
    }

    /// The listing, which has everybody's status, and the server's now playing.
    async fn fetch(&self, server: &watch::Sender<Vec<NowPlaying>>) {
        loop {
            let now = if self.p.status.online() {
                if let Err(e) = self.p.listing.refresh().await {
                    log::info!("listing not fetched: {e}");
                }
                match self.p.clients.now() {
                    Ok(client) => client.strict.now_playing().await.map(|n| n.into_inner()).unwrap_or_default(),
                    Err(_) => vec![],
                }
            } else {
                vec![]
            };
            // Said even if it's the same: time has passed.
            server.send_replace(now);
            _ = tokio::time::timeout(self.p.pace.of(POLL), self.poke.notified()).await;
            tokio::time::sleep(self.p.pace.of(GATHER)).await;
        }
    }

    async fn build(&self, who: &Who, mut server: watch::Receiver<Vec<NowPlaying>>) {
        let (mut listing, mut status) = (self.p.listing.watch(), self.p.status.watch());
        let mut changes = self.p.bus.changes();
        let mut songs = Songs::default();
        // Not asked for again until the next look: each failure changes whether the server's there, which comes back here.
        let mut unknown = HashSet::new();
        loop {
            let online = status.borrow_and_update().online();
            let listed = listing.borrow_and_update().clone().filter(|l| online && l.who == *who);
            if server.has_changed().is_ok_and(|c| c) {
                unknown.clear();
            }
            let heard = server.borrow_and_update().clone();
            let playing = if online { heard } else { Default::default() };
            let lists = listed.map(|l| l.playlists).unwrap_or_default();
            let me = Some(who.login.username.as_str());
            let mut now = Others {
                listeners: listeners(me, &lists, &playing, now_ms(), Some(self.p.connect.id())),
                songs: HashMap::new(),
                faces: faces(&lists),
            };
            for l in &now.listeners {
                let known = l.reported.and_then(|i| playing.get(i)).map(told_of);
                let song = match known {
                    Some(song) => Some(song),
                    None if unknown.contains(&l.song_id) => None,
                    None => songs.get(&self.p.clients.of(who), &l.song_id).await,
                };
                match song {
                    Some(song) => _ = now.songs.insert(l.song_id.clone(), song),
                    None => _ = unknown.insert(l.song_id.clone()),
                }
            }
            // By the rules as they are now, not as they were before the last one was looked up.
            now.songs.values_mut().for_each(|s| *s = self.p.library.as_heard(who, s));
            self.p.others.send_if_modified(|o| {
                let here = self.p.in_use.borrow().now() == Some(who);
                let news = here && **o != now;
                if news {
                    *o = Arc::new(now);
                }
                news
            });
            tokio::select! {
                r = listing.changed() => if r.is_err() { return },
                r = server.changed() => if r.is_err() { return },
                r = status.changed() => if r.is_err() { return },
                // A kid's list.
                () = async { while changes.next().await.is_some_and(|c| c != Change::Kids) {} } => {}
            }
        }
    }
}

impl Told {
    /// What they were last down for.
    fn song(&self) -> &str {
        [&self.unsure, &self.status].into_iter().flatten().find_map(|s| s.song.as_deref()).unwrap_or_default()
    }

    /// Whether `status` says anything the server wasn't told: another song or state, or a place it wouldn't be at by now.
    fn is_news(&self, status: Option<&DeviceStatus>) -> bool {
        if self.unsure.is_some() {
            return true;
        }
        let (was, is) = match (&self.status, status) {
            (None, None) => return false,
            // Nothing's been played (a queue from last time, say), which is no reason to make a list.
            (None, Some(is)) => return is.state != STOP,
            (Some(_), None) => return true,
            (Some(was), Some(is)) => (was, is),
        };
        let what = |s: &DeviceStatus| DeviceStatus { position: 0, at: 0, until: 0, ..s.clone() };
        if what(was) != what(is) {
            return true;
        }
        let on = if was.state == PLAY { is.at - was.at } else { 0 };
        is.state != STOP && (is.position - was.position - on).abs() >= SLACK
    }
}

/// The same person, though their password or address may have changed since.
fn is_same(a: Option<&Who>, b: Option<&Who>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) if a.id().is_some() => a.id() == b.id(),
        _ => a == b,
    }
}

/// The server answered, and hasn't got the call. LMS has a web page for what it doesn't know.
fn is_missing(e: &Error) -> bool {
    match e {
        Error::OutOfReach { why, .. } => matches!(why, Why::WebPage | Why::Garbled),
        _ => true,
    }
}

/// What the server's own list says of a song.
fn told_of(n: &NowPlaying) -> Song {
    let n = n.clone();
    Song {
        id: n.id,
        title: n.title,
        album: n.album,
        artist: n.artist,
        display_artist: n.display_artist,
        album_id: n.album_id,
        artist_id: n.artist_id,
        cover_art: n.cover_art,
        duration: n.duration,
        ..Song::default()
    }
}

/// The last songs looked up, as the server has them.
#[derive(Default)]
struct Songs(Vec<Song>);

impl Songs {
    async fn get(&mut self, client: &Client, id: &str) -> Option<Song> {
        let known = self.0.iter().position(|s| s.id == id).map(|i| self.0.remove(i));
        let song = match known {
            Some(song) => song,
            None => match client.screens.song(id).await {
                Ok(song) => song.into_inner(),
                Err(e) => {
                    log::info!("somebody's song isn't known: {e}");
                    return None;
                }
            },
        };
        self.0.push(song.clone());
        if self.0.len() > SONGS {
            self.0.remove(0);
        }
        Some(song)
    }
}

impl Hook for Listening {
    fn listening(&self) -> bool {
        // Kept until it's read: news during a fetch means another.
        let looked_at = self.is_looked_at();
        if looked_at {
            self.poke.notify_one();
        }
        looked_at
    }
}
