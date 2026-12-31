//! Playing for another device: it calls, says whose music it is, and then has this computer's queue until it lets go, or
//! somebody else takes over. The receiving half of Android's `ConnectSession.kt`.
//!
//! Its login is held in memory only, as the visitor in [`InUse`](crate::session::InUse), and whoever was using this
//! computer is put away meanwhile. What it asks is done in order under [`Host::now`]'s lock, so nothing from a session
//! that's over can touch the next one's queue.
//!
//! Music from another of the account's own devices, while that account's in use here, puts nobody away: there's no visitor,
//! it's the account's queue like any other, and the session ([`Host::own`]) is only who controls it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use seidr_core::accounts::normalise_url;
use seidr_core::connect::message::SESSION;
use seidr_core::connect::message::{
    BUFFERING, ENDED, Guest, IDLE, READY, SEEK_NEXT, SEEK_NEXT_ITEM, SEEK_PREVIOUS, SEEK_PREVIOUS_ITEM, SIGN_IN_PROMPT,
    SignIn,
};
use seidr_core::connect::volume::{Action, Link, Output};
use seidr_core::connect::{Handshake, LineError, Message, QueueEntry, RemoteOp, State, Takes, VolumeRules, With};
use seidr_core::queue::Entry;
use seidr_core::server::{Login, Secret, is_address};
use seidr_core::share::SharedState;
use seidr_core::share::rules::window;
use tokio::net::TcpStream;
use tokio::sync::{Notify, broadcast, mpsc, watch};

use super::wire::{Ear, Mouth, Trouble, random, shake};
use super::{Answer, CHECK, Caller, Connect, Key, Posture, Request, Say, ShownCode, Up, deadline, fresh, is_wrong};
use crate::accounts::{NotIn, Stage};
use crate::queue::{Replace, Shown};
use crate::remote::{mode, repeat_of};
use crate::session::Who;
use crate::sound::{News, Player};
use crate::{clock, lock};

const HANDSHAKE: Duration = Duration::from_secs(5);
/// For all a caller has to say before it's let in.
const AT_THE_DOOR: Duration = Duration::from_secs(15);
/// The server's answer to a sign-in, once it's allowed.
const SIGN_IN_CHECK: Duration = Duration::from_secs(90);
/// For one session at once: a sender that's back may not be missed on its last one yet, but none needs many.
const LINES: usize = 4;
/// How long a sender's login may take to check before it's taken on trust.
const LOGIN_CHECK: Duration = Duration::from_secs(3);
/// For someone here to allow a sign-in; and for a sender from before there was a question, which gives up after 30 s.
const ASK: Duration = Duration::from_secs(90);
const OLD_ASK: Duration = Duration::from_secs(20);
/// After the last song, to put something else on.
const IDLE_END: Duration = Duration::from_secs(5 * 60);
/// The same for one that's only here for its queue.
const ONCE_END: Duration = Duration::from_millis(1500);
/// For the queue to follow the session it's for, when it's the account's own.
const EXPECTED: Duration = Duration::from_secs(10);
/// For the last report to get out.
const RELEASED: Duration = Duration::from_secs(2);
/// Controllers work out the place by themselves; this keeps them right.
const HEARTBEAT: Duration = Duration::from_secs(5);
const TICK: Duration = Duration::from_secs(1);
/// A burst of changes goes as one.
const BURST: Duration = Duration::from_millis(10);
/// Seiðr's own volume as others see it: few enough steps for one press of a key to be heard.
const VOLUME_STEPS: i32 = 20;

/// Who this computer's playing for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Visit {
    /// The device it came from.
    pub from: String,
    pub user: String,
    /// Its colour: a key of `core::palette`, or whatever a newer one sent.
    pub theme: Option<String>,
    pub private: bool,
    /// Anyone near may join without being asked about.
    pub open: bool,
    /// Counts each new queue, for what's to happen when music arrives.
    pub queues: u32,
}

struct Session {
    id: String,
    once: bool,
    /// The device it came from.
    from: String,
}

/// A device controlling this one. One session can have several: a new line beside one that's dying.
struct Client {
    n: u64,
    session: String,
    ack: i64,
    sent_version: Option<i32>,
    sent_volume: i32,
    /// What's queued is still said once this is dropped, and then it hangs up.
    out: mpsc::UnboundedSender<Message>,
}

#[derive(Default)]
struct Now {
    session: Option<Session>,
    clients: Vec<Client>,
    next: u64,
    /// The queue as it was last sent, and how many there have been.
    entries: Vec<Entry>,
    version: i32,
    /// It came to its own end, so it's still meant to be playing.
    ended: bool,
    idle: bool,
    /// When it's over, by the clock that runs while the computer sleeps.
    ending: Option<Duration>,
    /// What the sender's told when somebody else comes instead.
    why: Option<String>,
}

#[derive(Default)]
pub(super) struct Host {
    now: Mutex<Now>,
    visit: watch::Sender<Option<Visit>>,
    /// The visitor's login, for keeping out of a shared log.
    login: Mutex<Option<Login>>,
    /// The session is of the account in use, whose own device sent the music. Apart from `now`, which is held while its
    /// queue is seen to.
    own: AtomicBool,
    /// That one's queue is on its way, so the one here isn't to win, or be shown, meanwhile.
    expects: AtomicBool,
    /// One session begins or ends at a time.
    turn: tokio::sync::Mutex<()>,
    /// There's something to report.
    news: Notify,
}

impl Host {
    pub fn names(&self) -> Vec<(String, &'static str)> {
        let visit = self.visit.borrow();
        let from = visit.iter().map(|v| (v.from.clone(), "<device>"));
        let login = lock(&self.login).clone();
        let login = login.into_iter().flat_map(|l| {
            let host = url::Url::parse(&l.url).ok().and_then(|u| u.host_str().map(str::to_owned));
            [(l.url, "<server>"), (host.unwrap_or_default(), "<server>"), (l.username, "<user>")]
        });
        from.chain(login).collect()
    }
}

impl Now {
    fn is_on(&self, session: &str) -> bool {
        self.session.as_ref().is_some_and(|s| s.id == session)
    }

    /// The queue's done, or never came: time for something else to be put on, and then the session is too.
    fn watch_end(&mut self, empty: bool, connect: &Connect) {
        let Some(session) = &self.session else { return };
        let idle = empty || self.ended;
        if idle == self.idle && (self.ending.is_some() || !idle) {
            return;
        }
        self.idle = idle;
        // With none yet, one that's only here for its queue has it on the way: only its end counts.
        let wait = if session.once && !empty { ONCE_END } else { IDLE_END };
        self.ending = idle.then(|| deadline(connect.p.pace, wait));
        connect.host.news.notify_one();
    }
}

impl Connect {
    /// Who it's playing for, if another device sent the music.
    pub fn visit(&self) -> watch::Receiver<Option<Visit>> {
        self.host.visit.subscribe()
    }

    /// Another device is playing here, and hasn't sent its queue yet.
    pub(crate) fn awaits_queue(&self) -> bool {
        self.host.visit.borrow().as_ref().is_some_and(|v| v.queues == 0)
    }

    /// The queue here came from another device: somebody else's, or the account's own, which still controls it.
    pub(crate) fn was_sent(&self) -> bool {
        self.is_own() || self.p.in_use.borrow().account.is_none()
    }

    /// It's the account's own, from another of its devices.
    pub(super) fn is_own(&self) -> bool {
        self.host.own.load(Ordering::SeqCst)
    }

    pub(crate) fn expects_queue(&self) -> bool {
        self.host.expects.load(Ordering::SeqCst)
    }

    /// Someone here has had enough of it.
    pub fn disconnect(&self) {
        let Some(me) = self.me.upgrade() else { return };
        let why = me.words(&Say::Disconnected { device: me.named() });
        self.p.work.spawn(async move { me.end(Some(why)).await }).detach();
    }

    // -- a call

    pub(super) async fn serve(self: Arc<Self>, stream: TcpStream) {
        let from = stream.peer_addr().ok().map(|a| a.ip().to_canonical());
        let caller = self.door.come(from, self.p.pace.limit(AT_THE_DOOR));
        let over = tokio::select! {
            over = self.answer(stream, &caller) => over,
            () = caller.over() => Err(Trouble::Late),
        };
        if let Err(e) = over {
            log::info!("a device that called has gone: {e}");
        }
    }

    async fn answer(self: &Arc<Self>, stream: TcpStream, caller: &Caller) -> Result<(), Trouble> {
        let greet = async {
            let posture = self.settled().await;
            // Whoever's been let into the queue here, by the key they asked with.
            let sharing = self.sharing();
            let key_of = move |session: &str| sharing.as_ref()?.key_of(session);
            let own = posture.own().map(|own| (own.clone(), fresh()));
            let takes = Takes::network(own, posture.guests(), Box::new(key_of)).or_for_a_lock(self.is_forgotten());
            let handshake = Handshake::answer(takes, self.identity().await.clone(), random());
            shake(stream, handshake).await.map(|line| (line, posture))
        };
        let ((mut mouth, mut ear, with), posture) =
            tokio::time::timeout(HANDSHAKE, greet).await.unwrap_or(Err(Trouble::Late))?;
        if let With::Share { session } = with {
            let Some(sharing) = self.sharing() else { return Err(Trouble::Unexpected) };
            return sharing.serve(&session, mouth, ear, Some(caller)).await;
        }
        if let With::Met { key, .. } = &with {
            return self.answer_for_a_lock(key, (mouth, ear), caller).await;
        }
        let greet = async {
            let Message::Hello(hello) = ear.next().await? else { return Err(Trouble::Unexpected) };
            if with == With::Refused {
                let reason = self.words(&Say::SignedIn { device: self.named() });
                mouth.say(&Message::Ended { reason }).await?;
                return Err(LineError::SignedInOrOut.into());
            }
            mouth.say(&Message::Hello(self.hello(false, false, with == With::Account).await)).await?;
            Ok((mouth, ear, hello))
        };
        let (mut mouth, mut ear, hello) = tokio::time::timeout(HANDSHAKE, greet).await.unwrap_or(Err(Trouble::Late))?;
        let code = match with {
            With::Account => None,
            With::Guest { code, .. } => Some(code),
            With::Refused | With::Share { .. } | With::Met { .. } => return Err(Trouble::Unexpected),
        };
        // Somebody's comparing the code. (A sender from before SESSION always has them do it, and doesn't say.)
        let compared = code.is_some() && (hello.verify || hello.version < SESSION);
        let wait = self.p.pace.limit(if compared { CHECK + Duration::from_secs(10) } else { AT_THE_DOOR });
        caller.within(wait);
        if hello.visit && code.is_none() {
            let said = ear.next_within(wait).await?;
            // While somebody else plays here there's nobody it's for.
            if self.is_still(&posture) && !posture.visited {
                match said {
                    Message::Synced { lists } => self.p.synced.heard(&lists).await,
                    Message::Own { note } => self.own().into_iter().for_each(|own| own.heard_directly((*note).clone())),
                    _ => {}
                }
            }
            return Ok(());
        }
        // Not one of this account's devices: the code's shown if they're to compare it, then they say what they want.
        let wants = {
            let shown = code.clone().filter(|_| hello.verify).map(|code| ShownCode { code, from: hello.name.clone() });
            let _up = shown.map(|s| Up::new(&self.shown, s));
            ear.next_within(wait).await?
        };
        match wants {
            Message::SignIn(login) if code.is_some() => {
                if !is_address(&normalise_url(&login.url)) {
                    return Err(Trouble::NoSense);
                }
                caller.within(self.p.pace.limit(ASK + SIGN_IN_CHECK));
                let error = self.be_signed_in(&hello.name, hello.version, login).await;
                mouth.say(&Message::SignedIn { error }).await
            }
            Message::Guest(guest) => {
                // Coming back, it doesn't say one.
                if !guest.resume && !is_address(&normalise_url(&guest.url)) {
                    return Err(Trouble::NoSense);
                }
                let session = guest.session.clone();
                let own = code.is_none().then_some(posture);
                // To the end, whatever becomes of the line: half-way, whoever was here is put away for nobody.
                let (me, from) = (self.clone(), (hello.id, hello.name));
                let receive = async move { me.receive(from, *guest, own.as_ref()).await };
                match self.p.work.to_the_end(receive).await {
                    Some(Ok(())) => {}
                    Some(Err(reason)) => return mouth.say(&Message::Ended { reason }).await,
                    None => return Err(Trouble::Gone),
                }
                caller.let_in();
                ear.trust();
                self.control(session, mouth, ear).await
            }
            _ => Err(Trouble::Unexpected),
        }
    }

    /// Whoever's key a line was made with is still whose this computer is.
    fn is_still(&self, then: &Posture) -> bool {
        self.posture.borrow().key == then.key && then.key != Key::Unknown
    }

    // -- being signed in

    /// What went wrong, for its sender. The code protects them, not this computer: it asks here before anything's tried.
    async fn be_signed_in(self: &Arc<Self>, from: &str, version: i32, login: SignIn) -> Option<String> {
        let device = self.named();
        // Open to play on, but someone's using it.
        let in_use = || self.p.in_use.borrow().account.is_some() && !self.posture.borrow().picker;
        if in_use() {
            return Some(self.words(&Say::SignedIn { device }));
        }
        let login = Login {
            url: normalise_url(&login.url),
            username: login.username.trim().into(),
            password: Secret::new(login.password.reveal()),
            kid_of: kid_of(login.kid_of),
            guest: login.guest_account,
        };
        let (answer, answered) = Answer::new();
        let host = url::Url::parse(&login.url).ok().and_then(|u| u.host_str().map(str::to_owned));
        let request = Arc::new(Request {
            from: from.into(),
            username: login.username.clone(),
            server: host.unwrap_or_else(|| login.url.clone()),
            kid: login.is_limited(),
            answer,
        });
        let wait = if version >= SIGN_IN_PROMPT { ASK } else { OLD_ASK };
        let allowed = {
            let _up = Up::new(&self.request, request);
            tokio::time::timeout(self.p.pace.limit(wait), answered).await
        };
        match allowed {
            Err(_) => return Some(self.words(&Say::NobodyAnswered { device })),
            Ok(Ok(true)) => {}
            Ok(_) => return Some(self.words(&Say::NotAllowed { device })),
        }
        // Somebody may have come in while it was asked.
        if in_use() {
            return Some(self.words(&Say::SignedIn { device }));
        }
        let accounts = self.p.accounts.upgrade()?;
        // Whether it may go unencrypted was for the sender to say, whose login it is.
        let done = accounts.sign_in(login, true).await;
        log::info!("another device signed this one in: {}", if done.is_ok() { "ok" } else { "it didn't work" });
        done.err().map(|why| match why {
            // Somebody here chose something else meanwhile.
            NotIn::Left => self.words(&Say::SignedIn { device: self.named() }),
            why => self.words(&Say::NotIn(why)),
        })
    }

    // -- a session

    /// Lets it play here, or says why not. `own`: it's one of this account's, by the key that was so then.
    async fn receive(
        self: &Arc<Self>,
        (id, from): (String, String),
        guest: Guest,
        own: Option<&Posture>,
    ) -> Result<(), String> {
        let here = self.named();
        let signed_in = || self.words(&Say::SignedIn { device: here.clone() });
        let is_on = || lock(&self.host.now).is_on(&guest.session);
        let may_start = || own.map_or_else(|| self.posture.borrow().open, |then| self.is_still(then));
        let login = Login {
            kid_of: kid_of(guest.kid_of.clone()),
            ..Login::new(normalise_url(&guest.url), guest.username.trim(), guest.password.reveal())
        };
        // Before anyone's music stops for it.
        if !guest.resume && !is_on() && may_start() {
            self.turned_down(&login).await.map_or(Ok(()), Err)?;
        }
        let _turn = self.host.turn.lock().await;
        if is_on() {
            self.be_private(guest.private);
            return Ok(());
        }
        if guest.resume {
            // It's over, or someone else's: theirs to carry on with.
            let now = lock(&self.host.now).session.as_ref().map(|s| s.from.clone());
            let taken = now.map(|device| self.words(&Say::TakenOver { device, here: here.clone() }));
            return Err(taken.unwrap_or_default());
        }
        if !may_start() {
            return Err(signed_in());
        }
        let Some(accounts) = self.p.accounts.upgrade() else { return Err(String::new()) };
        lock(&self.host.now).why = Some(self.words(&Say::TakenOver { device: from.clone(), here }));
        if own.is_some() && self.stays_in_use(&accounts, &login, &guest) {
            self.let_go();
            lock(&self.host.now).why = None;
            self.begin_own(&id, from, guest);
            return Ok(());
        }
        accounts.make_way(login.clone()).await;
        lock(&self.host.now).why = None;
        let client = self.p.clients.of(&Who::visitor(login.clone()));
        self.p.queue.welcome(client.clone());
        self.p.scrobbles.let_visitor_share(!guest.private);
        *lock(&self.host.login) = Some(login.clone());
        self.host.visit.send_replace(Some(Visit {
            from: from.clone(),
            user: login.username.clone(),
            theme: guest.theme,
            private: guest.private,
            open: guest.open,
            queues: 0,
        }));
        {
            let mut now = lock(&self.host.now);
            now.session = Some(Session { id: guest.session, once: guest.once, from });
            (now.ended, now.idle, now.ending) = (false, false, None);
            self.keep_up(&mut now);
        }
        if let Some(sharing) = self.sharing() {
            // Whoever was in the queue where it last played comes with it.
            sharing.sweep();
            sharing.adopt(guest.members);
        }
        // Whether the server's there decides if streams are tried: for this login, not the last one's.
        let kids = login.is_kid().then(|| self.p.kids.clone());
        let look = async move {
            _ = client.strict.ping().await;
            // For what whoever joins may add.
            if let Some(kids) = kids
                && let Err(e) = kids.refresh_of(&client).await
            {
                log::warn!("a visiting kid's lists: {e}");
            }
        };
        self.p.work.spawn(look).detach();
        log::info!("playing for another device");
        Ok(())
    }

    /// Whether whoever's using this computer is who `login`'s music is for, on a line under the account's own key, and has the
    /// app in front of them. Not while it asks who's there, or for a code: then it plays without anyone's library behind it.
    /// Nor for a sender that isn't a person with a device (Home Assistant's).
    fn stays_in_use(&self, accounts: &crate::accounts::Accounts, login: &Login, guest: &Guest) -> bool {
        let Some(me) = self.p.in_use.borrow().account.as_ref().map(|w| w.login.clone()) else { return false };
        let same =
            me.username.trim().to_lowercase() == login.username.trim().to_lowercase() && me.kid_of == login.kid_of;
        same && !me.guest && !guest.open && !guest.once && accounts.watch().borrow().stage == Stage::App
    }

    /// The account's own music, sent by its device `id`, plays here from now on.
    fn begin_own(self: &Arc<Self>, id: &str, from: String, guest: Guest) {
        self.host.expects.store(true, Ordering::SeqCst);
        self.host.own.store(true, Ordering::SeqCst);
        if let Some(own) = self.own() {
            own.step_away();
        }
        let sharing = self.sharing();
        if let Some(sharing) = &sharing {
            sharing.leave();
        }
        self.come_home(id);
        self.p.queue.pause();
        let session = guest.session.clone();
        {
            let mut now = lock(&self.host.now);
            now.session = Some(Session { id: guest.session, once: false, from });
            (now.ended, now.idle, now.ending) = (false, false, None);
            self.keep_up(&mut now);
        }
        if let Some(sharing) = sharing {
            sharing.sweep();
            sharing.adopt(guest.members);
        }
        let me = self.clone();
        let late = async move {
            tokio::time::sleep(me.p.pace.limit(EXPECTED)).await;
            if lock(&me.host.now).is_on(&session) {
                me.host.expects.store(false, Ordering::SeqCst);
            }
        };
        self.p.work.spawn(late).detach();
        log::info!("playing this account's own from another device");
    }

    /// Why `login`'s server won't have it. One that can't be reached, or is slow to say, gets the benefit of the doubt.
    async fn turned_down(&self, login: &Login) -> Option<String> {
        let trying = Who::trying(login.clone());
        let client = self.p.clients.of(&trying);
        let said = tokio::time::timeout(LOGIN_CHECK, client.strict.ping()).await;
        self.p.clients.forget(&trying);
        said.ok()?.err().filter(is_wrong).map(|e| e.to_string())
    }

    fn be_private(&self, on: bool) {
        self.p.scrobbles.let_visitor_share(!on);
        self.host.visit.send_if_modified(|v| v.as_mut().is_some_and(|v| std::mem::replace(&mut v.private, on) != on));
    }

    /// Ends whatever session there is. `why` goes to its sender.
    pub(super) async fn end(&self, why: Option<String>) {
        let _turn = self.host.turn.lock().await;
        if self.is_own() {
            // But for its queue, which is the account's and stays.
            lock(&self.host.now).why = Some(why.unwrap_or_default());
            self.let_go();
            lock(&self.host.now).why = None;
            return;
        }
        if self.host.visit.borrow().is_none() {
            return;
        }
        lock(&self.host.now).why = Some(why.unwrap_or_default());
        if let Some(accounts) = self.p.accounts.upgrade() {
            accounts.visitor_left().await;
        }
        lock(&self.host.now).why = None;
    }

    /// Everyone who's controlling this computer is told it's over: `why`, or else that somebody signed in.
    pub(super) fn let_go(&self) {
        let mut now = lock(&self.host.now);
        let reason = now.why.clone().unwrap_or_else(|| self.words(&Say::SignedIn { device: self.named() }));
        for c in now.clients.drain(..) {
            // It may have hung up first.
            _ = c.out.send(Message::Ended { reason: reason.clone() });
        }
        (now.session, now.ending, now.ended, now.idle) = (None, None, false, false);
        drop(now);
        self.host.expects.store(false, Ordering::SeqCst);
        self.host.own.store(false, Ordering::SeqCst);
        lock(&self.host.login).take();
        self.host.visit.send_if_modified(|v| v.take().is_some());
    }

    // -- one that controls it

    async fn control(self: &Arc<Self>, session: String, mut mouth: Mouth, mut ear: Ear) -> Result<(), Trouble> {
        let (out, mut outbox) = mpsc::unbounded_channel();
        let n = {
            let mut now = lock(&self.host.now);
            if !now.is_on(&session) {
                return Ok(());
            }
            now.next += 1;
            let n = now.next;
            let its = |c: &Client| c.session == session;
            if now.clients.iter().filter(|c| its(c)).count() >= LINES
                && let Some(oldest) = now.clients.iter().position(its)
            {
                // It hangs up.
                now.clients.remove(oldest);
            }
            now.clients.push(Client { n, session, ack: 0, sent_version: None, sent_volume: 0, out });
            self.report_to(&mut now, |c| c.n == n);
            n
        };
        log::info!("a device controls this one");
        let speak = async {
            while let Some(message) = outbox.recv().await {
                mouth.say(&message).await?;
            }
            Ok(())
        };
        let listen = async {
            loop {
                let message = ear.next().await?;
                self.told(n, message);
            }
        };
        // Whichever ends first. A quiet one is fine; one that's dead is noticed when it's next told something.
        let over = tokio::select! {
            r = speak => r,
            r = listen => r,
        };
        lock(&self.host.now).clients.retain(|c| c.n != n);
        over
    }

    /// How many control it now.
    #[cfg(test)]
    pub(super) fn lines(&self) -> usize {
        lock(&self.host.now).clients.len()
    }

    fn told(&self, n: u64, message: Message) {
        let Message::Op { seq, op } = message else { return };
        let mut now = lock(&self.host.now);
        // What was still on its way when someone else took over.
        let Some(i) = now.clients.iter().position(|c| c.n == n && now.is_on(&c.session)) else { return };
        let told = now.clients[i].sent_volume;
        self.carry_out(&mut now, op, told);
        now.clients[i].ack = seq;
        self.keep_up(&mut now);
        self.host.news.notify_one();
    }

    /// Places that aren't there are ignored, as Android ignores them.
    fn carry_out(&self, now: &mut Now, op: RemoteOp, told: i32) {
        let queue = &self.p.queue;
        // One that's come to its end is still meant to be playing.
        let ended = std::mem::take(&mut now.ended);
        match op {
            RemoteOp::SetQueue { entries, index, position_ms, play, shuffle, repeat } => {
                let any = !entries.is_empty();
                if any && self.is_own() {
                    // What this account had here before is kept, as when a queue's copied from another device.
                    if let Some(own) = self.own() {
                        own.replacing(&entries);
                    }
                    self.host.expects.store(false, Ordering::SeqCst);
                }
                queue.replace(Replace {
                    entries,
                    at: index,
                    from: seconds(position_ms),
                    play: play.or(ended.then_some(true)),
                    shuffle,
                    repeat: repeat.and_then(repeat_of),
                });
                if any {
                    if let Some(own) = self.own() {
                        own.chose();
                    }
                    self.host.visit.send_modify(|v| v.iter_mut().for_each(|v| v.queues += 1));
                }
            }
            RemoteOp::Add { index, entries } => {
                now.ended = ended;
                queue.insert(index, entries);
            }
            RemoteOp::Move { from, to, new_index } => {
                now.ended = ended;
                queue.move_range(from, to, new_index);
            }
            RemoteOp::Remove { from, to } => now.ended = queue.remove_range(from, to) || ended,
            RemoteOp::Seek { index, position_ms, command } => {
                match command {
                    SEEK_NEXT | SEEK_NEXT_ITEM if !queue.shown().queue.has_next() => return now.ended = ended,
                    SEEK_NEXT | SEEK_NEXT_ITEM => queue.next_item(),
                    SEEK_PREVIOUS => queue.previous(),
                    SEEK_PREVIOUS_ITEM => queue.previous_item(),
                    _ if usize::try_from(index).is_ok_and(|i| i < queue.shown().queue.entries().len()) => {
                        queue.go_to(index, seconds(position_ms));
                    }
                    _ => return now.ended = ended,
                }
                if ended {
                    queue.play();
                }
            }
            RemoteOp::Play { play: true } => queue.play(),
            RemoteOp::Play { play: false } | RemoteOp::Stop => queue.pause(),
            RemoteOp::Repeat { mode } => {
                now.ended = ended;
                repeat_of(mode).into_iter().for_each(|r| queue.set_repeat(r));
            }
            RemoteOp::Shuffle { on } => {
                now.ended = ended;
                queue.mark_shuffled(on);
            }
            RemoteOp::Volume { volume, step } => {
                now.ended = ended;
                self.set_volume(volume, step, told);
            }
            RemoteOp::Private { on } => {
                now.ended = ended;
                self.be_private(on);
            }
            RemoteOp::Release { to } => {
                // While there's still a queue to tell them about.
                if let Some(sharing) = self.sharing() {
                    sharing.move_to(to.as_deref());
                }
                queue.pause();
                now.ending = Some(deadline(self.p.pace, RELEASED));
            }
            RemoteOp::Answer { session, let_in } => {
                now.ended = ended;
                if let Some(sharing) = self.sharing() {
                    sharing.answer(&session, let_in);
                }
            }
            RemoteOp::LetGo { session } => {
                now.ended = ended;
                match (self.sharing(), session) {
                    (Some(sharing), Some(session)) => sharing.take_out(&session),
                    (Some(sharing), None) => sharing.let_go(),
                    _ => {}
                }
            }
            // It's always ready.
            RemoteOp::Prepare => now.ended = ended,
        }
    }

    fn volume(&self) -> Option<i32> {
        let level = self.p.sound.volume()?;
        Some((level * f64::from(VOLUME_STEPS)).round() as i32)
    }

    /// Seiðr's own, never the system's (docs/DECISIONS.md #5).
    fn set_volume(&self, asked: i32, pressed: i32, told: i32) {
        let Some(level) = self.volume() else { return };
        // One that any level can be set on.
        let output = Output { kind: 0, link: Link::Other };
        if let Action::Level(to) = VolumeRules::new(false).ask(output, asked, pressed, told, level, VOLUME_STEPS) {
            self.p.sound.set_volume(f64::from(to) / f64::from(VOLUME_STEPS));
        }
    }

    /// This computer's own, for whoever shows its queue: the level, and how many there are.
    pub(crate) fn own_volume(&self) -> Option<(i32, i32)> {
        Some((self.volume()?, VOLUME_STEPS))
    }

    pub(crate) fn set_own_volume(&self, asked: i32, pressed: i32, told: Option<i32>) {
        if let Some(level) = self.volume() {
            self.set_volume(asked, pressed, told.unwrap_or(level));
        }
    }

    /// The same, for a player that may be on another device.
    pub(crate) fn set_volume_of(&self, player: &dyn Player, volume: i32, step: i32, told: Option<i32>) {
        // Not while it's borrowed: the player says at once how loud it is then.
        let steps = player.now().borrow().steps;
        match steps {
            Some(s) if !s.only && step == 0 => player.set_volume(f64::from(volume) / f64::from(s.max)),
            Some(_) if step != 0 => player.press_volume(step > 0),
            Some(_) => {}
            None => self.set_own_volume(volume, step, told),
        }
    }

    /// The queue that's here as others are told of it, with up to `before` songs before the current one and `after` after.
    /// `play`: None as it is. None if there's nothing in it.
    pub(crate) fn shared_state(
        &self,
        before: usize,
        after: usize,
        play: Option<bool>,
        ended: bool,
    ) -> Option<SharedState> {
        let q = self.p.queue.handed()?;
        let shown = self.p.queue.shown();
        let from = q.at.saturating_sub(before);
        let near: Vec<QueueEntry> =
            q.entries.iter().skip(from).take(before + after + 1).map(|e| QueueEntry::clone(e)).collect();
        let (entries, index) = window(&near, q.at - from, before, after);
        let (volume, max_volume, volume_steps) = match shown.steps {
            Some(s) => (s.level, s.max, s.only),
            None => self.own_volume().map_or((0, 0, false), |(level, max)| (level, max, false)),
        };
        // The song's own, until the player knows.
        let said = || q.entries.get(q.at).map_or(0, |e| i64::from(e.duration) * 1000);
        Some(SharedState {
            entries: entries.to_vec(),
            index: i32::try_from(index).unwrap_or(0),
            position_ms: millis(q.from),
            at: clock::now_ms(),
            duration_ms: shown.length.map(millis).filter(|l| *l > 0).unwrap_or_else(said),
            play: play.unwrap_or(q.play),
            // Loading comes and goes, and a queue that's only been put back is as good as ready.
            playback: if ended { ENDED } else { READY },
            repeat: mode(q.repeat),
            shuffle: q.shuffle,
            volume,
            max_volume,
            volume_steps,
        })
    }

    // -- telling them

    /// Something they're told has changed that isn't the queue: who's in it, or asking.
    pub(crate) fn report_soon(&self) {
        self.host.news.notify_one();
    }

    /// Follows the queue and the player: what's changed is reported, and the session ends when it's done.
    pub(super) async fn report(self: Arc<Self>) {
        let (mut shown, mut news) = (self.p.queue.watch(), self.p.queue.news());
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let (mut volume, mut last) = (None, tokio::time::Instant::now());
        loop {
            let ending = lock(&self.host.now).ending;
            let due = async {
                match ending {
                    Some(at) => clock::until(at).await,
                    None => std::future::pending().await,
                }
            };
            let report = tokio::select! {
                r = shown.changed() => if r.is_err() { return } else { true },
                n = news.recv() => match n {
                    Ok(News::Ended) => {
                        let mut now = lock(&self.host.now);
                        // Unless something else has been put on since.
                        now.ended = now.session.is_some() && !self.p.queue.shown().playing;
                        true
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                    _ => true,
                },
                () = self.host.news.notified() => true,
                _ = tick.tick() => {
                    let now = self.volume();
                    let any = !lock(&self.host.now).clients.is_empty();
                    any && (std::mem::replace(&mut volume, now) != now || last.elapsed() >= HEARTBEAT)
                }
                () = due => {
                    // A new queue may have come in the last moment.
                    if lock(&self.host.now).ending.take_if(|at| clock::boottime() >= *at).is_some() {
                        self.end(None).await;
                    }
                    false
                }
            };
            if report {
                tokio::time::sleep(BURST).await;
                let mut now = lock(&self.host.now);
                shown.mark_unchanged();
                self.keep_up(&mut now);
                self.report_to(&mut now, |_| true);
                last = tokio::time::Instant::now();
            }
        }
    }

    /// Whether it's another queue than the one that was sent, and whether it's done.
    fn keep_up(&self, now: &mut Now) {
        let shown = self.p.queue.shown();
        let entries = shown.queue.entries();
        if !(entries.len() == now.entries.len() && entries.iter().zip(&now.entries).all(|(a, b)| Arc::ptr_eq(a, b))) {
            now.entries = entries.to_vec();
            now.version = now.version.wrapping_add(1).max(1);
        }
        if shown.playing {
            now.ended = false;
        }
        now.watch_end(shown.queue.is_empty(), self);
    }

    fn report_to(&self, now: &mut Now, which: impl Fn(&Client) -> bool) {
        if !now.clients.iter().any(&which) {
            return;
        }
        let state = self.state(now, &self.p.queue.shown());
        let mut queue: Option<Vec<QueueEntry>> = None;
        for c in now.clients.iter_mut().filter(|c| which(c)) {
            let stale = c.sent_version != Some(now.version);
            let queue = stale.then(|| {
                queue.get_or_insert_with(|| now.entries.iter().map(|e| QueueEntry::clone(e)).collect()).clone()
            });
            let state = State { ack: c.ack, session: Some(c.session.clone()), queue, ..state.clone() };
            (c.sent_version, c.sent_volume) = (Some(now.version), state.volume);
            // One that has just hung up takes itself off the list.
            _ = c.out.send(Message::State(Box::new(state)));
        }
    }

    fn state(&self, now: &Now, shown: &Shown) -> State {
        let current = shown.queue.current();
        let length = shown.length.unwrap_or(0.0);
        let at = match current {
            Some(_) if now.ended => length,
            Some(e) => self.p.queue.spot().filter(|s| s.key == e.key).map_or(0.0, |s| s.at),
            None => 0.0,
        };
        let volume = self.volume();
        State {
            version: now.version,
            index: shown.queue.at().and_then(|i| i32::try_from(i).ok()).unwrap_or(0),
            position_ms: millis(at),
            duration_ms: millis(length),
            play_when_ready: shown.playing || now.ended,
            playback_state: match () {
                () if current.is_none() => IDLE,
                () if now.ended => ENDED,
                () if shown.waiting => BUFFERING,
                () => READY,
            },
            repeat: mode(shown.queue.repeat),
            shuffle: shown.queue.shuffle,
            volume: volume.unwrap_or(0),
            max_volume: volume.map_or(0, |_| VOLUME_STEPS),
            // Said even if there's nobody, which says it can be joined.
            members: self.sharing().map(|s| s.members().borrow().to_vec()),
            requests: self.sharing().map(|s| s.requests().borrow().to_vec()).unwrap_or_default(),
            ..State::default()
        }
    }
}

/// The grown-up who signed them in. Blank means it isn't a kid's.
pub(super) fn kid_of(name: Option<String>) -> Option<String> {
    name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty())
}

fn seconds(ms: i64) -> f64 {
    ms.max(0) as f64 / 1000.0
}

fn millis(secs: f64) -> i64 {
    (secs * 1000.0) as i64
}
