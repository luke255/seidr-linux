//! Playing on another device: this one sends its queue there, and drives it from here. The sending half of Android's
//! `ConnectSession.kt`.
//!
//! The device plays by itself: a line that's lost, or this computer quitting, doesn't stop it. So a line that's gone is
//! dialled again for the same session, and only an answer that it's over, or nobody answering while somebody's looking,
//! brings the queue back here, paused. **Songs that may not be played here are left out before anything's sent**
//! ([`Connect::checked`]): the other device plays what it's given.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use seidr_core::connect::message::{
    Guest, OWN, Request, SEEK_NEXT, SEEK_NEXT_ITEM, SEEK_PREVIOUS, SEEK_PREVIOUS_ITEM, SESSION,
};
use seidr_core::connect::{Message, Peer, RemoteOp, Secret as Password, State, json};
use seidr_core::queue::remote::told_apart;
use seidr_core::share::Member;
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, mpsc, oneshot, watch};

use super::wire::{Ear, Mouth, Trouble};
use super::{Connect, Dialled, READ, Say, random, reachable, uuid};
use crate::cast::Cast;
use crate::clock::boottime;
use crate::db::Store;
use crate::queue::{Handed, Whose};
use crate::remote::{Remote, repeat_of};
use crate::session::Who;
use crate::sound::{How, Player};
use crate::{Task, lock};

/// What it was sent to when Seiðr last stopped.
const CASTING: &str = "casting";
const FIRST_STATE: Duration = Duration::from_secs(5);
const REQUEST: Duration = Duration::from_secs(3);
/// How long what was asked for is shown as done with no answer.
const PATIENCE: Duration = Duration::from_secs(5);
/// Two reports missed, and a bit: this computer was asleep.
const QUIET: Duration = Duration::from_secs(12);
const RETRY: Duration = Duration::from_millis(1500);
const RETRY_FAR: Duration = Duration::from_secs(60);
/// While somebody's looking.
const TRIES: u32 = 5;
/// For the last that's said to get there.
const HANG_UP: Duration = Duration::from_secs(2);
/// Changing account waits this long for a line that has to be made again first.
const LEAVING: Duration = Duration::from_secs(5);

/// How moving the music went.
#[derive(Clone, Debug, PartialEq)]
pub enum Moved {
    Done,
    /// Why not, if there's anything to say: not that somebody said the code doesn't match, or something's on its way already.
    Not(Option<String>),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Casting {
    peer: Peer,
    session: String,
    /// The account's key.
    account: String,
    /// It calls back when it can't be called.
    #[serde(default)]
    calls_back: bool,
}

#[derive(Default)]
pub(super) struct Away {
    link: Mutex<Option<Arc<Link>>>,
    /// The Cast device it plays on. Never at the same time as `link`.
    pub(super) cast: Mutex<Option<Arc<Cast>>>,
    /// Where the music plays, if that isn't here.
    pub(super) active: watch::Sender<Option<Peer>>,
    connecting: watch::Sender<Option<String>>,
    /// The music's on its way from one device to another.
    moving: AtomicBool,
    returning: Mutex<Option<Task<()>>>,
    hurry: Notify,
    picked_up: AtomicBool,
    /// This person's colour, as other devices are told of it.
    colour: Mutex<Option<String>>,
}

enum Opened {
    Yes(Arc<Link>),
    /// It answered, and it's over: what to say about it, if anything.
    Over(String),
    No(Option<String>),
}

/// The line to a device this one controls, for one session there.
pub(super) struct Link {
    peer: Peer,
    session: String,
    version: i32,
    pub(super) remote: Arc<Remote>,
    line: Mutex<Line>,
    /// Whoever waits for the first it says.
    first: Mutex<Option<oneshot::Sender<Result<(), String>>>>,
    /// It's no use any more, whatever the socket says.
    dead: Notify,
    /// Its session's been asked to end, and whoever asked takes the queue from here.
    let_go: AtomicBool,
}

struct Line {
    /// What's still in it is said once it's dropped. None: gone.
    out: Option<mpsc::UnboundedSender<Message>>,
    seq: i64,
    heard: Duration,
    /// Asked for while it was gone, for when it's back: only what still means the same by then.
    unsent: Vec<RemoteOp>,
    acks: Vec<(i64, oneshot::Sender<State>)>,
    /// Who's joined the queue there, if it can be joined, and who's asking to.
    members: Option<Vec<Member>>,
    requests: Vec<Request>,
}

impl Link {
    fn is_gone(&self) -> bool {
        lock(&self.line).out.is_none()
    }

    fn hang_up(&self) {
        let mut line = lock(&self.line);
        line.out = None;
        line.acks.clear();
    }

    /// Its number. None if the line's gone.
    fn say(&self, op: RemoteOp) -> Option<i64> {
        lock(&self.line).say(op)
    }

    /// Asks for `op`, and waits for how things are once it's done.
    async fn request(&self, op: RemoteOp) -> Option<State> {
        let answer = {
            let mut line = lock(&self.line);
            let seq = line.say(op)?;
            let (tx, rx) = oneshot::channel();
            line.acks.push((seq, tx));
            rx
        };
        tokio::time::timeout(REQUEST, answer).await.ok()?.ok()
    }

    fn company(&self) -> (Vec<Member>, Vec<Request>) {
        let line = lock(&self.line);
        (line.members.clone().unwrap_or_default(), line.requests.clone())
    }

    /// Its queue as it's known here, to go on with elsewhere.
    fn handed(&self, last: Option<State>) -> Option<Handed> {
        let (known, entries) = self.remote.last();
        let s = last.unwrap_or(known);
        let at = usize::try_from(s.index).unwrap_or(0).min(entries.len().checked_sub(1)?);
        Some(Handed {
            entries: told_apart(entries),
            at,
            from: s.position_ms.max(0) as f64 / 1000.0,
            play: s.play_when_ready,
            shuffle: s.shuffle,
            repeat: repeat_of(s.repeat).unwrap_or_default(),
        })
    }
}

impl Line {
    fn say(&mut self, op: RemoteOp) -> Option<i64> {
        let seq = self.seq + 1;
        self.out.as_ref()?.send(Message::Op { seq, op }).ok()?;
        self.seq = seq;
        Some(seq)
    }

    fn keep(&mut self, op: RemoteOp) {
        let same = |a: &RemoteOp| std::mem::discriminant(a) == std::mem::discriminant(&op);
        match &op {
            RemoteOp::SetQueue { .. } => self.unsent.clear(),
            RemoteOp::Play { .. } | RemoteOp::Repeat { .. } | RemoteOp::Shuffle { .. } | RemoteOp::Private { .. } => {
                self.unsent.retain(|o| !same(o));
            }
            RemoteOp::Seek { command: SEEK_NEXT | SEEK_NEXT_ITEM | SEEK_PREVIOUS | SEEK_PREVIOUS_ITEM, .. } => {}
            _ => return,
        }
        self.unsent.push(op);
    }
}

/// One move at a time.
struct Moving<'a>(&'a Connect);

impl<'a> Moving<'a> {
    fn new(connect: &'a Connect) -> Option<Moving<'a>> {
        (!connect.away.moving.swap(true, Ordering::SeqCst)).then_some(Moving(connect))
    }
}

impl Drop for Moving<'_> {
    fn drop(&mut self) {
        self.0.away.moving.store(false, Ordering::SeqCst);
        self.0.away.connecting.send_replace(None);
    }
}

impl Connect {
    /// The device the music's playing on, if it isn't this one.
    pub fn plays_on(&self) -> watch::Receiver<Option<Peer>> {
        self.away.active.subscribe()
    }

    /// The device that's being connected to, by its id.
    pub fn connecting(&self) -> watch::Receiver<Option<String>> {
        self.away.connecting.subscribe()
    }

    /// It plays on a device that tells this person's others so itself.
    pub(crate) fn sent_on(&self) -> bool {
        self.link().is_some_and(|l| l.version >= OWN)
    }

    /// It was sent somewhere: another Seiðr, or a Cast device.
    pub(crate) fn has_link(&self) -> bool {
        self.link().is_some() || self.cast().is_some()
    }

    pub(crate) fn is_moving(&self) -> bool {
        self.away.moving.load(Ordering::SeqCst) || self.expects_queue()
    }

    /// Another of this person's devices has the queue, and it's shown here (`own`), or not any more.
    pub(crate) fn shows(&self, peer: Option<Peer>) {
        self.away.active.send_if_modified(|on| std::mem::replace(on, peer.clone()) != peer);
    }

    /// Their colour: a theme's key, or `hue:` and its degrees for the desktop's own accent. Never `system`, which would
    /// mean the other device's.
    pub fn set_colour(&self, key: &str) {
        *lock(&self.away.colour) = Some(key.to_owned());
    }

    pub(super) fn link(&self) -> Option<Arc<Link>> {
        lock(&self.away.link).clone()
    }

    /// As when the network goes.
    #[cfg(test)]
    pub(super) fn cut_off(&self) {
        let link = self.link().expect("a line");
        link.hang_up();
        link.dead.notify_one();
    }

    #[cfg(test)]
    pub(super) fn on_a_line(&self) -> bool {
        self.link().is_some_and(|l| !l.is_gone())
    }

    fn is_current(&self, link: &Arc<Link>) -> bool {
        self.link().is_some_and(|l| Arc::ptr_eq(&l, link))
    }

    // -- moving the music

    /// Plays on `to`, or here with None. It's finished whether or not anybody waits for it.
    pub async fn play_on(self: &Arc<Self>, to: Option<Peer>) -> Moved {
        let me = self.clone();
        self.p.work.to_the_end(async move { me.move_to(to).await }).await.unwrap_or(Moved::Not(None))
    }

    async fn move_to(self: &Arc<Self>, to: Option<Peer>) -> Moved {
        let Some(_moving) = Moving::new(self) else { return Moved::Not(None) };
        let sharing = self.sharing();
        if let Some(sharing) = &sharing {
            // Somebody else's queue isn't this person's to move.
            sharing.plays_here_now();
        }
        let now = self.link();
        // Another of this person's devices has the queue, and this one shows it: it comes from there.
        let own = self.own();
        let shown = own.as_ref().filter(|o| o.is_following());
        let Some(to) = to else {
            if let Some(link) = now {
                self.bring_back(&link, true, true).await;
            }
            self.end_cast(true);
            match (shown, &own) {
                (Some(own), _) => drop(own.take(true)),
                (None, Some(own)) => own.chose(),
                _ => {}
            }
            return Moved::Done;
        };
        if self.away.active.borrow().as_ref().is_some_and(|on| on.id == to.id) {
            return Moved::Done;
        }
        let who = self.p.in_use.borrow().account.clone();
        // The buttons don't offer it.
        if now.is_none() && self.p.queue.handed().is_none() {
            return Moved::Not(None);
        }
        self.away.connecting.send_replace(Some(to.id.clone()));
        if to.cast {
            return self.cast_on(to).await;
        }
        // Everyone in it goes along.
        let company = match (shown, &sharing) {
            (Some(own), _) => own.members(),
            (None, Some(sharing)) => sharing.members().borrow().to_vec(),
            _ => vec![],
        };
        let next = match self.open(&to, uuid(random()), false, company).await {
            Opened::Yes(next) => next,
            Opened::Over(why) => return Moved::Not(Some(why)),
            Opened::No(why) => return Moved::Not(why),
        };
        // Nobody's sent to a device that can't be joined: they'd wait for a queue that never comes.
        let joinable = lock(&next.line).members.is_some();
        let goes = joinable.then(|| to.id.clone());
        let from = match (&now, shown) {
            (Some(link), _) => self.let_go_of(link, goes).await,
            (None, Some(own)) => own.take(false).or_else(|| self.p.queue.handed()),
            (None, None) => {
                if let Some(sharing) = &sharing {
                    sharing.move_to(goes.as_deref());
                }
                self.let_go_of_cast().unwrap_or_else(|| self.p.queue.handed())
            }
        };
        self.p.sound.pause(How::Fade);
        // Shown once it has the queue: till then there'd be nothing playing for a moment.
        if let Some(op) = from.and_then(|h| self.checked(h.op())) {
            let kept = op.clone();
            if next.request(op).await.is_none() && next.is_gone() {
                lock(&next.line).keep(kept);
            }
        }
        if self.p.in_use.borrow().account != who {
            // Somebody else came in meanwhile, and it's not theirs.
            next.say(RemoteOp::Release { to: None });
            next.hang_up();
            return Moved::Not(None);
        }
        self.drive(next);
        if self.is_own() {
            self.end(None).await;
        }
        Moved::Done
    }

    /// Whatever this device has playing elsewhere stops there, unless that's `by`, which is taking it back.
    pub(super) fn come_home(self: &Arc<Self>, by: &str) {
        if let Some(link) = self.link() {
            if link.peer.id != by {
                link.say(RemoteOp::Release { to: None });
            }
            self.drop_link(&link, None);
        }
        self.end_cast(false);
    }

    /// Ends the session `link` is for, which carries on at the device `to`: how it's to carry on there. With the line
    /// down it's dialled again first, or it would go on playing.
    pub(super) async fn let_go_of(self: &Arc<Self>, link: &Arc<Link>, to: Option<String>) -> Option<Handed> {
        let again = if link.is_gone() {
            let peer = self.whereabouts(&link.peer);
            match self.open(&peer, link.session.clone(), true, vec![]).await {
                Opened::Yes(l) => Some(l),
                _ => None,
            }
        } else {
            None
        };
        let live = again.as_ref().unwrap_or(link);
        // It says it's over right after its answer, and that mustn't bring the queue back paused first.
        link.let_go.store(true, Ordering::SeqCst);
        // Read first: letting go pauses it.
        let was_playing = live.remote.now().borrow().playing;
        let last = live.request(RemoteOp::Release { to }).await;
        let handed = live.handed(last).map(|h| Handed { play: was_playing, ..h });
        if let Some(l) = again {
            l.hang_up();
        }
        handed
    }

    /// The music comes back here, from where it had got to, and with `company` everyone in the queue with it.
    async fn bring_back(self: &Arc<Self>, link: &Arc<Link>, play: bool, company: bool) {
        let sharing = self.sharing().filter(|_| company);
        let members = sharing.as_ref().map(|s| s.members().borrow().to_vec()).unwrap_or_default();
        let handed = self.let_go_of(link, (!members.is_empty()).then(|| self.id.clone())).await;
        self.drop_link(link, handed.map(|h| Handed { play: h.play && play, ..h }));
        if let Some(sharing) = sharing {
            sharing.adopt(members);
        }
    }

    /// Asks the device that plays this one's queue for something about who's in it. Only now: it means nothing later.
    pub(crate) fn tell_host(&self, op: RemoteOp) {
        if let Some(link) = self.link() {
            _ = link.say(op);
        }
    }

    fn mirror_company(&self, members: Vec<Member>, requests: Vec<Request>) {
        if let Some(sharing) = self.sharing() {
            sharing.mirror(members, requests);
        }
    }

    /// The queue's to be here, wherever it plays, and paused: this device is joining somebody else's, or another of this
    /// person's has theirs.
    /// How often music had been asked for here when it was paused: anything since came after ([`Queue::presses`](crate::queue::Queue)).
    pub async fn put_away(self: &Arc<Self>) -> u64 {
        if let Some(link) = self.link() {
            self.bring_back(&link, false, false).await;
        }
        self.end_cast(false);
        let presses = *self.p.queue.presses().borrow();
        self.p.sound.pause(How::Fade);
        presses
    }

    /// The music someone sent here is on another of their devices now.
    pub(crate) async fn end_visit(&self) {
        self.end(None).await;
    }

    /// Makes `next` the one this device controls.
    fn drive(self: &Arc<Self>, next: Arc<Link>) {
        let old = lock(&self.away.link).replace(next.clone());
        self.p.queue.go_away(next.remote.clone(), next.remote.as_said(), Whose::Sent);
        self.away.active.send_replace(Some(next.peer.clone()));
        if let Some(account) = self.p.in_use.borrow().account.as_ref().and_then(|w| w.id()) {
            let casting = Casting {
                peer: next.peer.clone(),
                session: next.session.clone(),
                account: account.key(),
                calls_back: self.calls_back(&next.peer.id),
            };
            self.p.prefs.set(Store::Device, CASTING, json::to_string(&casting).ok().as_deref());
        }
        let (members, requests) = next.company();
        self.mirror_company(members, requests);
        if next.is_gone() {
            // Already: nobody went back to it while it wasn't the one.
            self.lost(&next);
        }
        let Some(old) = old.filter(|o| !Arc::ptr_eq(o, &next)) else { return };
        if old.session == next.session {
            let unsent = std::mem::take(&mut lock(&old.line).unsent);
            // What may be sent can have changed since.
            for op in unsent.into_iter().filter_map(|op| self.checked(op)) {
                if next.say(op.clone()).is_none() {
                    lock(&next.line).keep(op);
                }
            }
        }
        old.hang_up();
    }

    /// Stops controlling `link`. The queue comes back here as `with`, or as it was when it was sent.
    fn drop_link(&self, link: &Arc<Link>, with: Option<Handed>) {
        if self.forget_link(link) {
            self.p.queue.come_back(with);
            self.away.active.send_replace(None);
        }
    }

    /// The same, with its queue going elsewhere. False if it wasn't the one any more.
    pub(super) fn forget_link(&self, link: &Arc<Link>) -> bool {
        let was = {
            let mut now = lock(&self.away.link);
            now.take_if(|l| Arc::ptr_eq(l, link))
        };
        if was.is_some() {
            self.p.prefs.set(Store::Device, CASTING, None);
            self.mirror_company(vec![], vec![]);
        }
        link.hang_up();
        was.is_some()
    }

    // -- the line

    /// Where a device is now, as far as anybody knows. Playing for someone, nobody's signed in there, so it's called as a
    /// stranger's, if there's a key to know it by. An own one's was in its first hello.
    fn whereabouts(&self, peer: &Peer) -> Peer {
        let found = lock(&self.found);
        let now = found.values().find_map(|(f, s)| Some(reachable(f.nearby(&self.id).filter(|p| p.id == peer.id)?, s)));
        let now = now.unwrap_or_else(|| peer.clone());
        Peer { guest: self.knows(peer), name: peer.name.clone(), ..now }
    }

    /// Connects to `peer` to play there as `session`. `resume`: it's playing it already, and nothing's asked of anybody, nor
    /// is the login sent again.
    async fn open(self: &Arc<Self>, peer: &Peer, session: String, resume: bool, members: Vec<Member>) -> Opened {
        let Some(who) = self.p.in_use.borrow().account.clone() else { return Opened::No(None) };
        let device = || peer.name.clone();
        let failed = |say: Say| Opened::No(Some(self.words(&say)));
        let mut line = match self.dial(peer, !resume, None, false).await {
            Ok(Some(line)) => line,
            Ok(None) => return Opened::No(None),
            // Somebody's signed in there since, so it isn't playing this any more. Only its own word for it will do, on a line
            // that has shown its key: anything near could say the rest.
            Err(Trouble::Refused) if resume => return Opened::Over(String::new()),
            Err(e) => {
                log::info!("couldn't reach a device to play on: {e}");
                return Opened::No(Some(self.why(peer, &e)));
            }
        };
        if line.hello.version < SESSION {
            return failed(Say::UpdateFirst { device: device() });
        }
        let login = &who.login;
        // Coming back, only the session counts (Android, tvOS and here): it has the login, and if it hasn't, it isn't the
        // one that was given it.
        let brings = if resume {
            Guest::default()
        } else {
            Guest {
                url: login.url.clone(),
                username: login.username.clone(),
                password: Password::new(login.password.expose()),
                theme: lock(&self.away.colour).clone(),
                kid_of: login.kid_of.clone(),
                members,
                ..Guest::default()
            }
        };
        let private = !self.p.scrobbles.shares(&who);
        let guest = Guest { session: session.clone(), resume, private, ..brings };
        if line.mouth.say(&Message::Guest(Box::new(guest))).await.is_err() {
            return failed(Say::LostConnection { device: device() });
        }
        let (tx, first) = oneshot::channel();
        let link = self.link_to(peer.clone(), session, line, tx);
        let answer = tokio::time::timeout(FIRST_STATE, first).await;
        match answer {
            Ok(Ok(Ok(()))) => Opened::Yes(link),
            Ok(Ok(Err(why))) => {
                link.hang_up();
                Opened::Over(why)
            }
            Ok(Err(_)) | Err(_) => {
                link.hang_up();
                failed(Say::NoAnswer { device: device() })
            }
        }
    }

    fn link_to(
        self: &Arc<Self>,
        peer: Peer,
        session: String,
        line: Dialled,
        first: oneshot::Sender<Result<(), String>>,
    ) -> Arc<Link> {
        let (out, outbox) = mpsc::unbounded_channel();
        let link = Arc::new_cyclic(|link: &Weak<Link>| {
            let (me, link) = (self.me.clone(), link.clone());
            let ask = move |op, _: &_| me.upgrade()?.ask(&link.upgrade()?, op);
            Link {
                peer,
                session,
                version: line.hello.version,
                remote: Arc::new(Remote::new(Box::new(ask), PATIENCE, false)),
                line: Mutex::new(Line {
                    out: Some(out),
                    seq: 0,
                    heard: boottime(),
                    unsent: vec![],
                    acks: vec![],
                    members: None,
                    requests: vec![],
                }),
                first: Mutex::new(Some(first)),
                dead: Notify::new(),
                let_go: AtomicBool::new(false),
            }
        });
        let Dialled { mouth, ear, .. } = line;
        self.p.work.spawn(self.clone().attend(link.clone(), mouth, ear, outbox)).detach();
        link
    }

    /// Says and hears what there is on a line, until it's over.
    async fn attend(
        self: Arc<Self>,
        link: Arc<Link>,
        mut mouth: Mouth,
        mut ear: Ear,
        mut outbox: mpsc::UnboundedReceiver<Message>,
    ) {
        let speak = async move {
            while let Some(message) = outbox.recv().await {
                mouth.say(&message).await?;
            }
            Ok::<_, Trouble>(())
        };
        let mut listen = Box::pin(async {
            loop {
                match ear.next_within(READ).await {
                    Ok(message) => self.hear_from(&link, message),
                    Err(e) => return e,
                }
            }
        });
        let over = {
            let impatient = async {
                loop {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    if self.is_current(&link) {
                        self.p.queue.mirror(|| link.remote.give_up());
                    }
                }
            };
            tokio::select! {
                r = speak => r,
                e = &mut listen => Err(e),
                () = link.dead.notified() => Err(Trouble::Gone),
                () = impatient => return,
            }
        };
        match over {
            // All's been said, and it's hung up on. It may still be saying something, which mustn't cut off the last of
            // this.
            Ok(()) => drop(tokio::time::timeout(HANG_UP, listen).await),
            Err(e) => {
                let ours = link.is_gone();
                link.hang_up();
                lock(&link.first).take();
                if !ours {
                    log::info!("lost the device that's playing: {e}");
                }
                self.lost(&link);
            }
        }
    }

    fn hear_from(self: &Arc<Self>, link: &Arc<Link>, message: Message) {
        if link.is_gone() {
            return;
        }
        lock(&link.line).heard = boottime();
        match message {
            Message::State(state) => {
                {
                    let mut line = lock(&link.line);
                    (line.members, line.requests) = (state.members.clone(), state.requests.clone());
                }
                let answer = State { queue: None, ..(*state).clone() };
                if self.is_current(link) {
                    self.p.queue.mirror(|| link.remote.heard(*state));
                    let (members, requests) = link.company();
                    self.mirror_company(members, requests);
                } else {
                    link.remote.heard(*state);
                }
                if let Some(first) = lock(&link.first).take() {
                    _ = first.send(Ok(()));
                }
                let mut line = lock(&link.line);
                for (n, tx) in std::mem::take(&mut line.acks) {
                    if n > answer.ack {
                        line.acks.push((n, tx));
                    } else {
                        // Whoever asked may have stopped waiting.
                        _ = tx.send(answer.clone());
                    }
                }
            }
            Message::Ended { reason } => match lock(&link.first).take() {
                Some(first) => drop(first.send(Err(reason))),
                None => self.ended(link, &reason),
            },
            _ => {}
        }
    }

    /// It's over there, on purpose: the music comes back here, paused. One that was meant for there and hadn't got there
    /// is what comes.
    fn ended(&self, link: &Arc<Link>, reason: &str) {
        if !self.is_current(link) || link.let_go.load(Ordering::SeqCst) {
            return link.hang_up();
        }
        let meant = lock(&link.line).unsent.iter().find_map(|op| match op {
            RemoteOp::SetQueue { entries, index, position_ms, shuffle, repeat, .. } => Some(Handed {
                entries: told_apart(entries.clone()),
                at: usize::try_from(*index).unwrap_or(0),
                from: *position_ms as f64 / 1000.0,
                play: false,
                shuffle: shuffle.unwrap_or(false),
                repeat: repeat.and_then(repeat_of).unwrap_or_default(),
            }),
            _ => None,
        });
        let handed = meant.or_else(|| link.handed(None)).map(|h| Handed { play: false, ..h });
        self.drop_link(link, handed);
        if !reason.trim().is_empty() {
            self.messages.send_replace(reason.to_owned());
        }
        log::info!("the device that played has let go");
    }

    // -- asking it for something

    /// `op` without the songs that may not be sent from here: a kid's that aren't approved, clean mode's, and those that
    /// have been reported. None if there's nothing left of it.
    pub(super) fn checked(&self, op: RemoteOp) -> Option<RemoteOp> {
        let out = |song: &str| self.p.queue.keeps_out(song);
        match op {
            RemoteOp::SetQueue { entries, index, position_ms, play, shuffle, repeat } => {
                let at = usize::try_from(index).unwrap_or(0);
                // The song to start with, or the next that may play, or else the first of them all.
                let first = entries.iter().enumerate().skip(at).find(|(_, e)| !out(&e.song_id)).map(|(i, _)| i);
                let index = first.map_or(0, |f| entries[..f].iter().filter(|e| !out(&e.song_id)).count());
                let entries: Vec<_> = entries.into_iter().filter(|e| !out(&e.song_id)).collect();
                (!entries.is_empty()).then(|| RemoteOp::SetQueue {
                    entries,
                    index: i32::try_from(index).unwrap_or(0),
                    position_ms: if first == Some(at) { position_ms } else { 0 },
                    play,
                    shuffle,
                    repeat,
                })
            }
            RemoteOp::Add { index, entries } => {
                let entries: Vec<_> = entries.into_iter().filter(|e| !out(&e.song_id)).collect();
                (!entries.is_empty()).then_some(RemoteOp::Add { index, entries })
            }
            op => Some(op),
        }
    }

    /// From its player.
    fn ask(self: &Arc<Self>, link: &Arc<Link>, op: RemoteOp) -> Option<i64> {
        let op = self.checked(op)?;
        if let Some(n) = link.say(op.clone()) {
            return Some(n);
        }
        // Somebody's using it, so it's worth another try now.
        if self.is_current(link) {
            lock(&link.line).keep(op);
            self.come_back();
        }
        None
    }

    /// Goes back to a line that's gone when there's a reason to, and says when others may or mayn't see what's played.
    pub(super) async fn mind_the_line(self: Arc<Self>) {
        let (mut looking, mut wakes) = (self.looking.subscribe(), self.p.wakes.clone());
        let mut touched = self.p.prefs.touched();
        let private =
            || self.p.in_use.borrow().account.as_ref().map(|who| (who.clone(), !self.p.scrobbles.shares(who)));
        let mut said = private();
        loop {
            tokio::select! {
                r = looking.changed() => {
                    if r.is_err() { return }
                    if *looking.borrow_and_update() {
                        self.come_back();
                    }
                }
                r = wakes.changed() => if r.is_err() { return } else { self.come_back() },
                r = touched.changed() => {
                    if r.is_err() { return }
                    let now = private();
                    if now == said { continue }
                    said = now;
                    if let (Some(link), Some((_, on))) = (self.link(), said.clone()) {
                        let op = RemoteOp::Private { on };
                        if link.say(op.clone()).is_none() {
                            lock(&link.line).keep(op);
                        }
                    }
                }
            }
        }
    }

    // -- a line that's gone

    /// The line's gone, but not the session: this computer slept, or the network went. It's tried for as long as it takes
    /// while nobody's looking. With somebody at the window and no answer for a while, the queue's here again, paused.
    fn lost(self: &Arc<Self>, link: &Arc<Link>) {
        let mut returning = lock(&self.away.returning);
        if !self.is_current(link) || returning.as_ref().is_some_and(|t| !t.is_finished()) {
            return;
        }
        let (me, mut link) = (Arc::downgrade(self), link.clone());
        *returning = Some(self.p.work.spawn(async move {
            let (mut wait, mut seen) = (RETRY, 0);
            loop {
                let Some(me) = me.upgrade().filter(|me| me.is_current(&link)) else { return };
                _ = tokio::time::timeout(me.p.pace.of(wait), me.away.hurry.notified()).await;
                // Whoever's moving it away sees to the line.
                if me.away.moving.load(Ordering::SeqCst) {
                    continue;
                }
                let peer = me.whereabouts(&link.peer);
                match me.open(&peer, link.session.clone(), true, vec![]).await {
                    Opened::Yes(next) if me.is_current(&link) && !me.away.moving.load(Ordering::SeqCst) => {
                        me.drive(next.clone());
                        if !next.is_gone() {
                            return;
                        }
                        link = next;
                        continue;
                    }
                    Opened::Yes(next) => {
                        next.hang_up();
                        continue;
                    }
                    Opened::Over(why) => return me.ended(&link, &why),
                    Opened::No(_) => {}
                }
                let looking = *me.looking.borrow();
                seen = if looking { seen + 1 } else { 0 };
                if seen >= TRIES {
                    let why = me.words(&Say::LostConnection { device: link.peer.name.clone() });
                    return me.ended(&link, &why);
                }
                wait = if looking { RETRY } else { (wait * 2).min(RETRY_FAR) };
            }
        }));
    }

    /// Seiðr's being looked at again, or used, or the computer's woken: straight back to a session whose line has gone.
    pub(super) fn come_back(self: &Arc<Self>) {
        let Some(link) = self.link() else { return };
        let quiet = boottime().saturating_sub(lock(&link.line).heard) > QUIET;
        if quiet && !link.is_gone() {
            link.hang_up();
            link.dead.notify_one();
        }
        if link.is_gone() {
            self.away.hurry.notify_one();
            self.lost(&link);
        }
    }

    /// Seiðr stopped while its music played on another device: it's still playing there, or it isn't and nothing's said.
    /// Once a run, for whoever's first in.
    pub(super) fn pick_up(self: &Arc<Self>, who: &Who) {
        if self.away.picked_up.swap(true, Ordering::SeqCst) {
            return;
        }
        let kept = || {
            let kept = self.p.prefs.get(Store::Device, CASTING)?;
            json::from_str::<Casting>(&kept).ok()
        };
        let Some(casting) = kept() else { return };
        if who.id().map(|id| id.key()).as_ref() != Some(&casting.account) {
            return self.p.prefs.set(Store::Device, CASTING, None);
        }
        if casting.calls_back {
            lock(&self.call_back).insert(casting.peer.id.clone());
        }
        let me = self.clone();
        let back = async move {
            let same = || {
                let kept = me.p.prefs.get(Store::Device, CASTING);
                me.away.active.borrow().is_none()
                    && kept.and_then(|k| json::from_str(&k).ok()).as_ref() == Some(&casting)
            };
            for _ in 0..TRIES {
                let peer = me.whereabouts(&casting.peer);
                match me.open(&peer, casting.session.clone(), true, vec![]).await {
                    Opened::Yes(link) => {
                        // Something else may have been started here since.
                        if same() && !me.p.queue.shown().playing && !me.away.moving.load(Ordering::SeqCst) {
                            return me.drive(link);
                        }
                        link.hang_up();
                        break;
                    }
                    Opened::Over(_) => break,
                    Opened::No(_) => tokio::time::sleep(me.p.pace.of(RETRY)).await,
                }
            }
            if same() {
                me.p.prefs.set(Store::Device, CASTING, None);
            }
        };
        self.p.work.spawn(back).detach();
    }

    /// Somebody else is coming in, or they're signing out: what plays elsewhere stops, and its queue's theirs here again,
    /// paused, so it's kept with the rest.
    pub(super) async fn leave_away(self: &Arc<Self>) {
        self.hush_cast().await;
        let Some(link) = self.link() else { return };
        let handed = if link.is_gone() {
            let let_go = self.let_go_of(&link, None);
            tokio::time::timeout(LEAVING, let_go).await.unwrap_or_else(|_| link.handed(None))
        } else {
            link.say(RemoteOp::Release { to: None });
            link.handed(None)
        };
        self.drop_link(&link, handed.map(|h| Handed { play: false, ..h }));
    }
}
