//! The same over Bluetooth, with whoever's near, server or none ([`crate::bluetooth`]). A host is found by an advert that
//! says nothing of whose it is. A guest calls it, and says who they are and what shows they're on the same server; only
//! then does the host say who it is, and nothing to anyone else. A call to ask stays open, and is their direct line once
//! they're in.
//!
//! A name counts only with a key that's in that person's own list on the server (`seidr_core::synced::devices`), as the
//! last listing has it. So nobody who's only just signed in can join, or be joined, before both have been online since.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD as BASE64;
use seidr_core::connect::message::{COMPUTER, Request};
use seidr_core::connect::text::same_user;
use seidr_core::connect::{Handshake, Message, Takes, With};
use seidr_core::share::near::{is_who, places, tag};
use seidr_core::share::notes::key_bytes;
use seidr_core::share::{Ask, Member};
use tokio::sync::{broadcast, mpsc, watch};
use tokio::time::Instant;

use super::{Inside, Sharing, Someone};
use crate::bluetooth::{Line, Radio, Spot};
use crate::connect::{Ear, Mouth, Share, Trouble, random, shake_near};
use crate::db::Store;
use crate::lock;
use crate::session::Who;

/// To connect and shake hands, and again to knock and be answered.
const SLOW: Duration = Duration::from_secs(12);
/// An advert that isn't heard for this long has gone.
const LOST: Duration = Duration::from_secs(12);
/// Somebody who was on another server is left alone for this long.
const STRANGER: Duration = Duration::from_secs(60);
const EVERY: Duration = Duration::from_secs(1);
/// After this many times of not finding the host, it's probably not near at all.
const MANY_MISSES: u32 = 6;
const REDIAL: Duration = Duration::from_secs(20);
const REDIAL_FAR: Duration = Duration::from_secs(5 * 60);

/// Whether Bluetooth may be used for people near: to find them, and to be found. Not there: nobody's been asked.
const LET: &str = "share_near";

struct Found {
    spot: Spot,
    /// None: they're not on this server, or didn't say.
    someone: Option<Someone>,
    at: Instant,
    met: Instant,
}

#[derive(Default)]
pub(super) struct Near {
    /// What this device is found by: a new one each time it can be.
    pub tag: Option<String>,
    /// Those who've asked over Bluetooth, and haven't been answered. By session.
    pub knocks: HashMap<String, Ask>,
    /// By tag.
    spots: HashMap<String, Found>,
    /// Those who're being asked who they are.
    meeting: HashSet<String>,
    dials: usize,
    /// How many times in a row the host whose queue this is in wasn't there.
    pub misses: u32,
}

impl Near {
    /// How long to leave it before looking for the host again.
    pub fn redial(&self, online: bool) -> Duration {
        if self.misses >= MANY_MISSES && online { REDIAL_FAR } else { REDIAL }
    }

    pub fn spot_of(&self, device: &str) -> Option<Spot> {
        let is = |f: &&Found| f.someone.as_ref().is_some_and(|s| s.device_id == device);
        self.spots.values().find(is).map(|f| f.spot.clone())
    }
}

/// People near are looked for while it's kept.
pub struct Looks {
    of: Arc<Sharing>,
    hard: bool,
}

impl Drop for Looks {
    fn drop(&mut self) {
        self.of.watching.send_modify(|(all, hard)| (*all, *hard) = (*all - 1, *hard - usize::from(self.hard)));
    }
}

impl Sharing {
    // -- for whoever's looking

    /// Whether this computer has Bluetooth to find people with.
    pub fn bluetooth(&self) -> watch::Receiver<Radio> {
        self.p.bluetooth.radio()
    }

    /// Whether people near may be looked for, and find this computer's queue, over Bluetooth. None: that's still to be asked,
    /// and it isn't used.
    pub fn lets_near(&self) -> watch::Receiver<Option<bool>> {
        self.lets.subscribe()
    }

    pub fn let_near(&self, on: bool) {
        self.p.prefs.set(Store::Device, LET, Some(if on { "1" } else { "0" }));
        self.lets.send_replace(Some(on));
        self.p.bluetooth.allow(on);
        let mut i = lock(&self.inside);
        if !on {
            i.near.spots.clear();
            self.set_found(vec![]);
        }
        self.be_near(&mut i);
    }

    pub(super) fn may_be_near(&self) -> bool {
        *self.lets.borrow() == Some(true)
    }

    pub(super) fn said_of_near(prefs: &crate::db::Prefs) -> Option<bool> {
        prefs.get(Store::Device, LET).map(|v| v == "1")
    }

    /// Those Bluetooth has found, while anything [looks](Self::look_near).
    pub fn found(&self) -> watch::Receiver<Arc<[Someone]>> {
        self.found.subscribe()
    }

    /// Has people near looked for. `hard` if that's all it's for: found sooner, for more of the battery.
    pub fn look_near(self: &Arc<Self>, hard: bool) -> Looks {
        self.watching.send_modify(|(all, h)| (*all, *h) = (*all + 1, *h + usize::from(hard)));
        Looks { of: self.clone(), hard }
    }

    /// Whether `device` is near enough for its queue to be joined.
    pub fn is_near(&self, device: &str) -> bool {
        self.p.connect.around().borrow().contains(device) || self.found.borrow().iter().any(|s| s.device_id == device)
    }

    // -- host

    /// Whoever's near can find this queue while it could be joined, signal or not.
    pub(super) fn be_near(&self, i: &mut Inside) {
        let hosting = !i.members.is_empty();
        let on = self.who().is_some()
            && self.may_be_near()
            && self.runs_here()
            && i.guest.is_none()
            && i.asking.is_none()
            && !self.is_private()
            && (hosting || self.is_findable(i));
        if !on || !self.p.bluetooth.is_on() {
            i.near.tag = None;
        } else if i.near.tag.is_none() {
            i.near.tag = Some(tag(random()));
            // It's in the note, for those who're in to find it again.
            self.changed();
        }
        self.p.bluetooth.host(i.near.tag.clone().map(|tag| (tag, hosting)));
    }

    pub(super) async fn take_calls(self: Arc<Self>, mut calls: mpsc::Receiver<Line>) {
        while let Some(line) = calls.recv().await {
            let me = self.clone();
            let met = async move {
                if let Err(e) = me.met(line).await {
                    log::info!("someone near has gone: {e}");
                }
            };
            self.p.work.spawn(met).detach();
        }
    }

    /// Someone's come by Bluetooth: already in, looking, or asking to be let in.
    async fn met(self: &Arc<Self>, line: Line) -> Result<(), Trouble> {
        let me = self.clone();
        let takes = Takes::near(Box::new(move |session| me.key_of(session)));
        let shake = async {
            shake_near(line, Handshake::answer(takes, self.p.connect.identity().await.clone(), random())).await
        };
        let (mut mouth, mut ear, with) = within(shake).await?;
        let (key, salt) = match with {
            With::Share { session } => return self.serve(&session, mouth, ear, None).await,
            With::Met { key, salt } => (key, salt),
            _ => return Err(Trouble::Unexpected),
        };
        let Message::Knock { user, places: theirs, ask } = ear.next_within(SLOW).await? else {
            return Err(Trouble::Unexpected);
        };
        let who = self.who().filter(|_| !self.is_private()).ok_or(Trouble::NobodyHere)?;
        let device = ask.as_ref().map(|a| a.device.as_str());
        // Somebody else's server, somebody who isn't who they say, or another of this person's own devices: they're told
        // nothing.
        if !self.is_who(&who, &user, device, (&key, &salt), &theirs) || same_user(&user, &who.login.username) {
            log::info!("someone near isn't on this server, or not known there yet");
            return Ok(());
        }
        let places = self.places(&who, &salt);
        let here = Message::Here {
            user: who.login.username,
            id: self.p.connect.id().to_owned(),
            name: self.p.connect.name().borrow().clone(),
            kind: COMPUTER.into(),
            places,
        };
        within(mouth.say(&here)).await?;
        let Some(ask) = ask else {
            // Only looking: they hang up once they've read it.
            _ = ear.next_within(SLOW).await;
            return Ok(());
        };
        let session = ask.session.clone();
        if !self.knocked(&user, *ask, &key) {
            return Ok(());
        }
        let over = self.serve(&session, mouth, ear, None).await;
        let mut i = lock(&self.inside);
        // They gave up before anyone answered, unless the server's asking too.
        if i.near.knocks.remove(&session).is_some() && !i.askers.contains_key(&session) {
            self.without(&session);
        }
        // Or they've read that the answer's no.
        if i.members.iter().any(|m| m.session == session && !m.ok) {
            // Their list may take a moment to go, and isn't a new request.
            i.left.insert(session.clone());
            self.gone(&mut i, &session);
        }
        over
    }

    /// Whether they may wait on the line.
    fn knocked(&self, user: &str, ask: Ask, key: &[u8]) -> bool {
        let mut i = lock(&self.inside);
        if self.is_private() || i.guest.is_some() || !self.runs_here() {
            return false;
        }
        let session = ask.session.clone();
        // Anyone on the server can read what a visit's called there. The key with it is only theirs.
        if i.keys.get(&session).is_some_and(|k| key_bytes(k).as_deref() != Some(key)) {
            return false;
        }
        if let Some(m) = i.members.iter().find(|m| m.session == session) {
            // Let in by the server's way, before this got here.
            return m.ok && i.keys.contains_key(&session);
        }
        i.keys.insert(session.clone(), BASE64.encode(key));
        let kid = ask.kid_of.is_some() || self.is_own_kid(user);
        i.near.knocks.insert(session.clone(), ask);
        let request = Request { session, user: user.to_owned(), kid };
        if self.is_anyones() {
            self.admit(&mut i, request);
        } else if self.requests.borrow().iter().all(|r| r.session != request.session) {
            let all = self.requests.borrow().iter().cloned().chain([request]).collect();
            self.set_requests(all);
        }
        true
    }

    /// Nobody's told anything any more, and whoever's waiting is hung up on.
    pub(super) fn hang_up(i: &mut Inside) {
        for (session, _) in std::mem::take(&mut i.near.knocks) {
            i.lines.remove(&session);
        }
    }

    /// Those who came by Bluetooth, and the server's never heard of, when they've been silent for long.
    pub(super) fn gone_quiet(&self, i: &Inside, quiet: Duration) -> Vec<String> {
        let silent = |m: &&Member| {
            !i.lines.contains_key(&m.session)
                && !i.listed.contains(&m.session)
                && i.heard_from.get(&m.session).is_some_and(|at| at.elapsed() > quiet)
        };
        i.members.iter().filter(silent).map(|m| m.session.clone()).collect()
    }

    // -- guest

    /// What shows which server `who` is on, to someone who has `salt` too. Nothing before there's a listing.
    fn places(&self, who: &Who, salt: &[u8]) -> Vec<String> {
        let listed = self.p.listing.now().filter(|l| l.who == *who);
        listed.map(|l| places(&l.playlists, salt)).unwrap_or_default()
    }

    /// Whether whoever's met is `user`, on the same server as `who`.
    fn is_who(&self, who: &Who, user: &str, device: Option<&str>, met: (&[u8], &[u8]), say: &[String]) -> bool {
        let listed = self.p.listing.now().filter(|l| l.who == *who);
        listed.is_some_and(|l| is_who(&l.playlists, user, device, met, say, crate::clock::now_ms()))
    }

    /// Whoever's here, if they may look for people.
    fn looker(&self) -> Option<Who> {
        let who = self.p.in_use.borrow().account.clone().filter(|w| !w.login.guest && self.may_be_near())?;
        self.p.listing.now().filter(|l| l.who == who).map(|_| who)
    }

    pub(super) async fn look_about(self: Arc<Self>) {
        let (mut watching, mut heard) = (self.watching.subscribe(), self.p.bluetooth.heard());
        loop {
            if watching.wait_for(|(all, _)| *all > 0).await.is_err() {
                return;
            }
            let mut looking = None;
            loop {
                let (all, hard) = *watching.borrow_and_update();
                if all == 0 {
                    break;
                }
                let free = lock(&self.inside).guest.is_none();
                let wanted = (free && self.looker().is_some()).then_some(hard > 0);
                if looking.as_ref().map(|(hard, _)| *hard) != wanted {
                    // The new before the old goes, so it doesn't stop in between.
                    let new = wanted.map(|hard| (hard, self.p.bluetooth.look(hard)));
                    drop(std::mem::replace(&mut looking, new));
                }
                self.show_near();
                tokio::select! {
                    r = watching.changed() => if r.is_err() { return },
                    spot = heard.recv() => match spot {
                        Ok(spot) => self.spotted(spot),
                        Err(broadcast::error::RecvError::Closed) => return,
                        Err(_) => {}
                    },
                    () = tokio::time::sleep(self.p.pace.of(EVERY)) => {}
                }
            }
            self.set_found(vec![]);
        }
    }

    fn set_found(&self, all: Vec<Someone>) {
        self.found.send_if_modified(|f| (**f != *all).then(|| *f = all.into()).is_some());
    }

    fn show_near(&self) {
        let mut i = lock(&self.inside);
        let lost = self.p.pace.limit(LOST);
        // Nobody's heard while somebody's being connected to.
        if i.near.dials == 0 {
            i.near.spots.retain(|_, f| f.at.elapsed() <= lost);
        }
        let mut all: Vec<Someone> = vec![];
        for s in i.near.spots.values().filter_map(|f| f.someone.as_ref()) {
            if all.iter().all(|a| a.device_id != s.device_id) {
                all.push(s.clone());
            }
        }
        all.sort_by(|a, b| (&a.user, &a.device_id).cmp(&(&b.user, &b.device_id)));
        self.set_found(all);
    }

    fn spotted(self: &Arc<Self>, spot: Spot) {
        let mut i = lock(&self.inside);
        let stranger = self.p.pace.of(STRANGER);
        let again = match i.near.spots.get_mut(&spot.tag) {
            Some(f) => {
                (f.spot, f.at) = (spot.clone(), Instant::now());
                f.someone.is_none() && f.met.elapsed() > stranger
            }
            None => true,
        };
        if !again || i.asking.is_some() || i.guest.is_some() || !i.near.meeting.insert(spot.tag.clone()) {
            return;
        }
        let me = self.clone();
        let meet = async move {
            let who = me.looker();
            let met = match &who {
                Some(who) => me.meet(who, &spot).await,
                None => Err(Trouble::NobodyHere),
            };
            let mut i = lock(&me.inside);
            i.near.meeting.remove(&spot.tag);
            match met {
                Ok(someone) if me.looker() == who => {
                    log::info!(
                        "someone near {}",
                        if someone.is_some() { "has a queue" } else { "is on another server" }
                    );
                    let now = Instant::now();
                    i.near.spots.insert(spot.tag.clone(), Found { spot, someone, at: now, met: now });
                }
                Ok(_) => {}
                Err(e) => log::info!("someone near can't be reached: {e}"),
            }
            drop(i);
            me.show_near();
        };
        self.p.work.spawn(meet).detach();
    }

    /// Whose it is.
    async fn meet(&self, who: &Who, spot: &Spot) -> Result<Option<Someone>, Trouble> {
        let (mut mouth, mut ear, with) = self.call(spot, None).await?;
        Ok(self.knock(who, &mut mouth, &mut ear, &with, None).await)
    }

    /// A line to `spot`: as someone it may never have met, or as the `session` that's in its queue, with the key its note
    /// has.
    pub(super) async fn call(&self, spot: &Spot, as_in: Option<(&str, &[u8])>) -> Result<(Mouth, Ear, With), Trouble> {
        lock(&self.inside).near.dials += 1;
        let call = async {
            let line = self.p.bluetooth.dial(spot).await?;
            let identity = self.p.connect.identity().await.clone();
            let handshake = match as_in {
                Some((session, key)) => Handshake::dial_share(session, identity, key, random()),
                None => Handshake::meet(identity, random()),
            };
            shake_near(line, handshake).await
        };
        let called = within(call).await;
        let mut i = lock(&self.inside);
        i.near.dials = i.near.dials.saturating_sub(1);
        // Nobody could be heard meanwhile.
        let now = Instant::now();
        i.near.spots.values_mut().for_each(|f| f.at = now);
        called
    }

    /// Says who's here, with `ask` to be let in. Whose queue it is: None if it isn't someone's on this server.
    async fn knock(
        &self,
        who: &Who,
        mouth: &mut Mouth,
        ear: &mut Ear,
        with: &With,
        ask: Option<Ask>,
    ) -> Option<Someone> {
        let With::Met { key, salt } = with else { return None };
        // It may have been turned off while the line was being made.
        if !self.may_be_near() {
            return None;
        }
        let mine = self.places(who, salt);
        let knock = Message::Knock { user: who.login.username.clone(), places: mine, ask: ask.map(Box::new) };
        within(mouth.say(&knock)).await.ok()?;
        match ear.next_within(SLOW).await.ok()? {
            Message::Here { user, id, name, kind, places }
                if self.is_who(who, &user, Some(&id), (key, salt), &places) =>
            {
                Some(Someone { user, device_id: id, device: name, kind, output: None, song_id: String::new() })
            }
            _ => None,
        }
    }

    /// Asks over Bluetooth, on a line that stays for as long as they're in.
    pub(super) fn ask_near(&self, who: Who, session: String, spot: Spot) {
        let Some(me) = self.me.upgrade() else { return };
        let ask = async move {
            let key = me.p.connect.public_key().await;
            let asked = |i: &Inside| i.asking.as_ref().filter(|a| a.ask.session == session).map(|a| a.ask.clone());
            let Some(ask) = asked(&lock(&me.inside)) else { return };
            let to = ask.to_device.clone();
            let ask = Ask { key: Some(key), beat: crate::clock::now_ms(), ..ask };
            match me.call(&spot, None).await {
                Ok((mut mouth, mut ear, with)) => {
                    let theirs = me.knock(&who, &mut mouth, &mut ear, &with, Some(ask)).await;
                    if theirs.is_some_and(|s| s.device_id == to)
                        && asked(&lock(&me.inside)).is_some()
                        && let Err(e) = me.carry(&session, mouth, ear, false, None).await
                    {
                        log::info!("the line to somebody near went: {e}");
                    }
                }
                Err(e) => log::info!("somebody near can't be asked: {e}"),
            }
            // Nothing came of it, and the server isn't asking them too.
            let mut i = lock(&me.inside);
            if asked(&i).is_some()
                && !me.p.status.online()
                && let Some(someone) = me.stop(&mut i)
            {
                me.was_refused(&someone, Share::NoAnswer);
            }
        };
        self.p.work.spawn(ask).detach();
    }
}

async fn within<T>(work: impl Future<Output = Result<T, Trouble>>) -> Result<T, Trouble> {
    tokio::time::timeout(SLOW, work).await.unwrap_or(Err(Trouble::Late))
}

#[cfg(test)]
impl Sharing {
    /// Knocks with an `ask` that isn't its own, and gives what comes back after the greeting.
    pub(crate) async fn poses(&self, device: &str, ask: Ask) -> Result<Message, Trouble> {
        let spot = lock(&self.inside).near.spot_of(device).expect("near");
        let who = self.looker().expect("someone");
        let (mut mouth, mut ear, with) = self.call(&spot, None).await?;
        assert!(self.knock(&who, &mut mouth, &mut ear, &with, Some(ask.clone())).await.is_some());
        let note = Box::new(seidr_core::share::ShareNote::ask(ask));
        _ = mouth.say(&Message::Shared { note }).await;
        ear.next_within(Duration::from_secs(5)).await
    }

    /// Says it's `user`, on this server as it is, and what comes back.
    pub(crate) async fn knocks_as(&self, user: &str, device: &str, ask: Ask) -> Result<Message, Trouble> {
        let spot = lock(&self.inside).near.spot_of(device).expect("near");
        let who = self.looker().expect("someone");
        let (mut mouth, mut ear, with) = self.call(&spot, None).await?;
        let With::Met { salt, .. } = with else { panic!("{with:?}") };
        let knock = Message::Knock { user: user.into(), places: self.places(&who, &salt), ask: Some(Box::new(ask)) };
        mouth.say(&knock).await?;
        ear.next_within(Duration::from_secs(5)).await
    }
}
