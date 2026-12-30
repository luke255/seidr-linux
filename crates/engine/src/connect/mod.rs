//! Seiðr Connect: being found by other devices and played on by them, finding them, and signing one in. Android's
//! `Connect.kt`, and in [`host`] the receiving half of its `ConnectSession.kt`. What goes over a line, and who a line's
//! taken from, is `core::connect`'s.
//!
//! **Who gets in here is one value, [`Posture`]**, worked out afresh whenever who's in use changes. The advert and every
//! line that's answered go by it. While it isn't known whose this computer is ([`Key::Unknown`]) nothing's advertised and
//! callers wait: never as anybody's by mistake.

#[cfg(test)]
mod attack_tests;
mod away;
#[cfg(test)]
mod away_tests;
mod back;
#[cfg(test)]
mod cast_tests;
mod door;
mod host;
mod locks;
pub(crate) mod near;
#[cfg(test)]
mod near_tests;
#[cfg(test)]
mod own_tests;
#[cfg(test)]
mod share_tests;
mod speaker;
#[cfg(test)]
mod tests;
mod wire;

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, SocketAddr, SocketAddrV6};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use seidr_core::connect::discovery::{Advert, Found, listed, txt};
use seidr_core::connect::message::{COMPUTER, Hello, KIDS, PROTOCOL, SignIn};
use seidr_core::connect::{
    AccountKey, Handshake, Identity, LineError, Message, OwnKeys, Peer, Secret as Password, With, keys,
};
use seidr_core::firewall::CONNECT_PORT;
use seidr_core::server::model::Playlist;
use seidr_core::server::{AccountId, Error, Login, Secret};
use seidr_core::share::notes::key_bytes;
use seidr_core::synced::secret::OwnSecret;
use tokio::net::{TcpListener, TcpSocket};
use tokio::sync::{Notify, oneshot, watch};

use crate::accounts::{Accounts, NotIn, Stage, Theirs};
use crate::db::{Prefs, Store};
use crate::firewall::{self, Firewall};
use crate::kids::Kids;
use crate::library::Library;
use crate::own::Own;
use crate::queue::Queue;
use crate::scrobbles::Scrobbles;
use crate::server::Clients;
use crate::session::{InUse, Who};
use crate::sharing::Sharing;
use crate::sound::Sound;
use crate::synced::Synced;
use crate::{Boxed, Pace, Task, Worker, clock, lock};

pub use away::Moved;
pub(crate) use door::Caller;
use door::Door;
pub use host::Visit;
use locks::Forgotten;
pub use locks::{Forgot, LockAsk, LockOff};
use near::{Heard, Near, Scopes};
pub use wire::Trouble;
use wire::shake;
pub(crate) use wire::{Ear, Mouth, random, shake_near};

/// This install's own, for as long as its data is on this computer.
const ID: &str = "connect_id";
/// `true`: anyone on the network may play here, whoever's in use.
const ANYONE: &str = "anyone_plays";
/// The one to listen on, for a firewall. None: whichever is free.
const PORT: &str = "connect_port";

const DIAL: Duration = Duration::from_secs(3);
/// Three of the other side's missed reports.
const READ: Duration = Duration::from_secs(15);
/// For someone to compare a code.
const CHECK: Duration = Duration::from_secs(120);
/// For someone to allow a sign-in there (90 s), and their server to answer.
const SIGN_IN: Duration = Duration::from_secs(120);

/// What's said to a person, here or on the other device, in this one's language. The app has the words ([`Words`]).
#[derive(Clone, Debug, PartialEq)]
pub enum Say {
    NotSignedIn,
    /// The other one's version can't keep a kid's login safe.
    UpdateForKids {
        device: String,
    },
    NoAnswer {
        device: String,
    },
    Lost {
        device: String,
        why: String,
    },
    /// It's too old to be played on.
    UpdateFirst {
        device: String,
    },
    LostConnection {
        device: String,
    },
    OtherAccount {
        device: String,
    },
    HasChanged {
        device: String,
    },
    Unreachable {
        device: String,
    },
    /// A Cast device.
    CantCast {
        device: String,
    },
    /// It's a computer that was asked to call back as well, so something keeps both from getting through.
    Firewalled {
        device: String,
    },
    /// Someone else plays there now.
    CastTaken {
        device: String,
    },
    CantPlay {
        device: String,
        song: String,
    },
    /// This one: someone pressed Disconnect.
    Disconnected {
        device: String,
    },
    /// This one: it isn't anyone's any more.
    /// Its queue's come here instead: another of this person's devices, which had it.
    OwnNoAnswer {
        device: String,
    },
    SignedIn {
        device: String,
    },
    NobodyAnswered {
        device: String,
    },
    NotAllowed {
        device: String,
    },
    /// `device`'s music plays on `here` now.
    TakenOver {
        device: String,
        here: String,
    },
    /// Whose `device` is, which a forgotten code's lock is on, isn't known.
    LockUnknown {
        device: String,
    },
    /// This one: it's for somebody else to take the lock off.
    LockNotTheirs {
        device: String,
    },
    /// This one: "Forgot your code?" isn't open any more.
    LockClosed {
        device: String,
    },
    /// A login that was sent here won't do.
    NotIn(NotIn),
    /// About a queue that's shared, with whoever it's about.
    Share(Share, String),
}

/// Something that needs a way in through this computer's firewall, and has none.
#[derive(Clone, Debug, PartialEq)]
pub enum Blocked {
    /// A Cast device never came for its song. The music's here again, paused.
    Speaker(Peer),
    /// Another device couldn't call this computer, nor be called back.
    Caller,
}

/// What's said about a queue that's shared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Share {
    /// They're in this device's queue now.
    Joined,
    /// They've left it.
    Left,
    /// This one's in theirs.
    YouJoined,
    /// They've stopped sharing it.
    Ended,
    /// They've taken this one out of it.
    Removed,
    /// Nothing's been heard from them for a while.
    Lost,
    /// They said no.
    Declined,
    /// They never answered.
    NoAnswer,
    /// Nobody could be asked: the server's out of reach.
    CantReach,
    /// Their device is offline, and hasn't got that song.
    NoSignal,
    NoSignalComputer,
    /// That song isn't approved.
    NotApproved,
    /// It came on for a kid.
    CleanModeOn,
    /// A kid may only add songs.
    OnlyAdd,
    AlreadyThere,
    TooMany,
}

pub type Words = Arc<dyn Fn(&Say) -> String + Send + Sync>;

/// Whose this computer is, as far as other devices go.
#[derive(Clone, PartialEq)]
enum Key {
    Unknown,
    Nobodys,
    Is {
        /// None until the server's been asked for the account's secret: never the keys without one instead, which would only
        /// need the password to be guessed.
        own: Option<OwnKeys>,
        /// What its devices from before protocol 7 say.
        old_tag: String,
    },
}

/// Whose this computer is, or was before another device played here.
struct Owner {
    who: Option<AccountId>,
    guest: bool,
    key: AccountKey,
}

#[derive(Clone, PartialEq)]
struct Posture {
    /// The account in use's, or while another device plays here, whoever's it was before.
    key: Key,
    /// Who's listening is up, or Log in: it's anyone's, as when nobody's signed in.
    picker: bool,
    /// Anyone may play here: it's nobody's, the picker's up, or the setting says so.
    open: bool,
    /// Another device plays here.
    visited: bool,
}

impl Posture {
    /// Whether strangers may call. Only the visitor may come back to a computer that isn't open.
    fn guests(&self) -> bool {
        self.open || self.visited || self.key == Key::Nobodys
    }

    fn is_someones(&self) -> bool {
        matches!(self.key, Key::Is { .. })
    }

    fn own(&self) -> Option<&OwnKeys> {
        if let Key::Is { own, .. } = &self.key { own.as_ref() } else { None }
    }
}

/// The port and what's said of it.
type Advertised = (u16, Vec<(&'static str, String)>);

/// Six digits this computer shows while another one's owner compares them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownCode {
    pub code: String,
    pub from: String,
}

/// A question that's answered once. Dropped, it's No.
#[derive(Debug, Default)]
pub struct Answer(Mutex<Option<oneshot::Sender<bool>>>);

impl Answer {
    fn new() -> (Answer, oneshot::Receiver<bool>) {
        let (tx, rx) = oneshot::channel();
        (Answer(Mutex::new(Some(tx))), rx)
    }

    pub fn give(&self, yes: bool) {
        if let Some(tx) = lock(&self.0).take() {
            // They may have hung up.
            _ = tx.send(yes);
        }
    }
}

/// Another device wants to sign this one in. Nothing's kept, or even tried, until someone here allows it.
#[derive(Debug)]
pub struct Request {
    pub from: String,
    pub username: String,
    /// The server's host.
    pub server: String,
    pub kid: bool,
    pub answer: Answer,
}

/// A code to compare with the other device's before it's given a login.
#[derive(Debug)]
pub struct Check {
    pub peer: Peer,
    pub code: String,
    /// To sign it in as this person. None: to play on it.
    pub signs_in: Option<String>,
    /// They're a kid, or the guest account.
    pub kid: bool,
    pub answer: Answer,
}

/// How signing a device in went.
#[derive(Clone, Debug, PartialEq)]
pub enum SignedIn {
    Done,
    /// The code wasn't confirmed.
    Cancelled,
    Failed(String),
}

/// A line to another device, greeted.
struct Dialled {
    mouth: Mouth,
    ear: Ear,
    hello: Hello,
}

pub(crate) struct Parts {
    pub accounts: Weak<Accounts>,
    pub in_use: watch::Receiver<InUse>,
    pub prefs: Prefs,
    pub clients: Arc<Clients>,
    pub queue: Arc<Queue>,
    pub sound: Arc<Sound>,
    pub library: Arc<Library>,
    pub kids: Arc<Kids>,
    pub synced: Arc<Synced>,
    pub scrobbles: Arc<Scrobbles>,
    pub networks: watch::Receiver<u32>,
    pub wakes: watch::Receiver<u32>,
    pub words: Words,
    /// False: only this computer hears of it, and nothing's said on the network.
    pub nearby: bool,
    pub work: Worker,
    pub pace: Pace,
}

pub struct Connect {
    p: Parts,
    me: Weak<Connect>,
    id: String,
    name: watch::Sender<String>,
    posture: watch::Sender<Posture>,
    /// They're being put away, so their key's no good any more, though they're still in use for a moment.
    leaving: Mutex<Option<Who>>,
    /// Something [`Connect::follow`] goes by has changed.
    again: Notify,
    identity: tokio::sync::OnceCell<Identity>,
    near: Near,
    answered: Mutex<back::Answered>,
    /// Those that call back when they're asked, kept while nobody's looking around: the music may be on one.
    call_back: Mutex<BTreeSet<String>>,
    blocked: watch::Sender<Option<Blocked>>,
    port: watch::Sender<u16>,
    looking: watch::Sender<bool>,
    /// Looking, and the network can't be asked.
    deaf: watch::Sender<bool>,
    /// Everything that's advertised nearby, by its full name, whoever's it is.
    found: Mutex<BTreeMap<String, (Found, Scopes)>>,
    /// The same of Cast devices.
    speakers: Mutex<BTreeMap<String, (Found, Scopes)>>,
    devices: watch::Sender<Arc<[Peer]>>,
    /// Held from what's been heard till it's in `devices`, or an older answer could come after a newer one, and stay.
    judging: Mutex<()>,
    around: watch::Sender<BTreeSet<String>>,
    welcomes: watch::Sender<Option<String>>,
    shown: watch::Sender<Option<ShownCode>>,
    request: watch::Sender<Option<Arc<Request>>>,
    check: watch::Sender<Option<Arc<Check>>>,
    lock_ask: watch::Sender<Option<Arc<LockAsk>>>,
    forgotten: Mutex<Option<Arc<Forgotten>>>,
    door: Arc<Door>,
    messages: watch::Sender<String>,
    host: host::Host,
    away: away::Away,
    own: OnceLock<Weak<Own>>,
    sharing: OnceLock<Weak<Sharing>>,
}

impl Connect {
    pub(crate) fn new(p: Parts) -> Arc<Connect> {
        let id = p.prefs.get(Store::Device, ID).unwrap_or_else(|| {
            let id = uuid(random());
            p.prefs.set(Store::Device, ID, Some(&id));
            id
        });
        let name = rustix::system::uname().nodename().to_string_lossy().into_owned();
        let nobody = Posture { key: Key::Unknown, picker: false, open: false, visited: false };
        Arc::new_cyclic(|me| Connect {
            p,
            me: me.clone(),
            id,
            name: watch::Sender::new(name),
            posture: watch::Sender::new(nobody),
            leaving: Mutex::default(),
            again: Notify::new(),
            identity: tokio::sync::OnceCell::new(),
            near: Near::default(),
            answered: Mutex::default(),
            call_back: Mutex::default(),
            blocked: watch::Sender::default(),
            port: watch::Sender::new(0),
            looking: watch::Sender::new(false),
            deaf: watch::Sender::new(false),
            found: Mutex::default(),
            speakers: Mutex::default(),
            devices: watch::Sender::new([].into()),
            judging: Mutex::default(),
            around: watch::Sender::default(),
            welcomes: watch::Sender::default(),
            shown: watch::Sender::default(),
            request: watch::Sender::default(),
            check: watch::Sender::default(),
            lock_ask: watch::Sender::default(),
            forgotten: Mutex::default(),
            door: Arc::default(),
            messages: watch::Sender::default(),
            host: host::Host::default(),
            away: away::Away::default(),
            own: OnceLock::new(),
            sharing: OnceLock::new(),
        })
    }

    pub(crate) fn start(self: &Arc<Self>) -> [Task<()>; 6] {
        let work = &self.p.work;
        [
            work.spawn(self.clone().follow()),
            work.spawn(self.clone().listen()),
            work.spawn(self.clone().call_back()),
            work.spawn(self.clone().look_around()),
            work.spawn(self.clone().report()),
            work.spawn(self.clone().mind_the_line()),
        ]
    }

    /// What keeps one queue for each person, which goes by this and is asked by it.
    pub(crate) fn answers_for(&self, own: &Arc<Own>) {
        // Once: there's one of each.
        _ = self.own.set(Arc::downgrade(own));
    }

    fn own(&self) -> Option<Arc<Own>> {
        self.own.get()?.upgrade()
    }

    /// The same for queues that are shared.
    pub(crate) fn shares_with(&self, sharing: &Arc<Sharing>) {
        _ = self.sharing.set(Arc::downgrade(sharing));
    }

    fn sharing(&self) -> Option<Arc<Sharing>> {
        self.sharing.get()?.upgrade()
    }

    /// It asks who's there.
    pub(crate) fn is_asking(&self) -> bool {
        let accounts = self.p.accounts.upgrade();
        accounts.is_none_or(|a| matches!(a.watch().borrow().stage, Stage::Picker { .. } | Stage::Code { .. }))
    }

    pub(crate) fn is_looking(&self) -> watch::Receiver<bool> {
        self.looking.subscribe()
    }

    /// Tells whoever's here.
    pub(crate) fn say(&self, say: &Say) {
        self.messages.send_replace(self.words(say));
    }

    // -- this computer

    /// Its own for good, as other devices know it.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// What it's called, to begin with by its host name.
    pub fn name(&self) -> watch::Receiver<String> {
        self.name.subscribe()
    }

    pub fn set_name(&self, name: &str) {
        let name = name.trim();
        if !name.is_empty() && self.name.send_if_modified(|n| std::mem::replace(n, name.to_owned()) != name) {
            self.again.notify_one();
        }
    }

    fn named(&self) -> String {
        self.name.borrow().clone()
    }

    pub(crate) fn words(&self, say: &Say) -> String {
        (self.p.words)(say)
    }

    /// The last thing that couldn't get in, until it's been shown.
    pub fn blocked(&self) -> watch::Receiver<Option<Blocked>> {
        self.blocked.subscribe()
    }

    pub fn blocked_shown(&self) {
        self.blocked.send_replace(None);
    }

    /// Something to tell whoever's here, each time it's sent.
    pub fn messages(&self) -> watch::Receiver<String> {
        self.messages.subscribe()
    }

    /// Other devices' names, and a visitor's login: not for a log that's shared.
    pub fn names(&self) -> Vec<(String, &'static str)> {
        let mut all = vec![(self.named(), "<this device>")];
        let found = lock(&self.found);
        let theirs = found.values().filter_map(|(f, _)| Some(f.nearby(&self.id)?.name));
        all.extend(theirs.map(|name| (name, "<device>")));
        drop(found);
        let speakers = lock(&self.speakers);
        all.extend(speakers.values().filter_map(|(f, _)| Some((f.cast()?.name, "<device>"))));
        drop(speakers);
        all.extend(self.host.names());
        all.retain(|(name, _)| !name.trim().is_empty());
        all
    }

    /// Let anyone play here.
    pub fn anyone_plays(&self) -> bool {
        self.p.prefs.get(Store::Device, ANYONE).as_deref() == Some("true")
    }

    pub fn let_anyone_play(&self, on: bool) {
        self.p.prefs.set(Store::Device, ANYONE, Some(if on { "true" } else { "false" }));
        self.again.notify_one();
    }

    /// The port it listens on always, if one's been chosen.
    pub fn fixed_port(&self) -> Option<u16> {
        self.p.prefs.get(Store::Device, PORT)?.parse().ok().filter(|p| *p > 0)
    }

    pub fn fix_port(&self, port: Option<u16>) {
        self.p.prefs.set(Store::Device, PORT, port.map(|p| p.to_string()).as_deref());
        // Heard by `listen`, which binds again.
        self.port.send_modify(|_| {});
    }

    /// Looks at what this computer's firewall is.
    pub async fn firewall(&self) -> Firewall {
        let chosen = self.fixed_port();
        self.p.work.spawn(async move { Firewall::look(chosen).await }).await
    }

    /// Lets other devices in through `it`. The system may ask for a password first.
    pub async fn let_in(&self, it: Firewall) -> Result<(), firewall::No> {
        self.p.work.spawn(async move { it.allow().await }).await
    }

    /// The port it listens on now; 0 before it does.
    pub fn port(&self) -> u16 {
        *self.port.borrow()
    }

    /// What it's called by others, while anyone may play here or sign it in.
    pub fn welcomes_as(&self) -> watch::Receiver<Option<String>> {
        self.welcomes.subscribe()
    }

    // -- whose it is

    /// Who may play here as things are, and whether that's worth telling the network: not half-way from one person to the
    /// next. `owner` is kept while another device plays here, so theirs can still take it back.
    async fn stand(&self, owner: &mut Option<Owner>, said: &mut Option<Advertised>) -> Option<(Posture, bool)> {
        let accounts = self.p.accounts.upgrade()?.watch().borrow().clone();
        let in_use = self.p.in_use.borrow().clone();
        // The log-in page too, with others signed in: this computer's nobody's while it's up, and another device may sign it in.
        let picker = matches!(accounts.stage, Stage::Picker { .. } | Stage::Code { .. } | Stage::LogIn(_));
        let open = picker || self.anyone_plays() || accounts.accounts.is_empty();
        let mut posture = Posture { key: Key::Unknown, picker, open, visited: false };
        match &in_use.account {
            Some(who) if lock(&self.leaving).as_ref() == Some(who) => return Some((posture, false)),
            Some(who) => {
                let kept = self.kept_key(who).await;
                let key = match kept {
                    Some(key) => key,
                    None => {
                        self.posture.send_replace(posture.clone());
                        self.withdraw(said);
                        self.derive(who).await
                    }
                };
                // Somebody else may be in by now, and this is run again then.
                if self.p.in_use.borrow().account.as_ref() == Some(who) && lock(&self.leaving).is_none() {
                    let is = Owner { who: who.id().cloned(), guest: who.login.guest, key };
                    posture.key = self.key_of(&is);
                    *owner = Some(is);
                }
            }
            None if in_use.visitor.is_some() => {
                // They may have signed out meanwhile.
                let is_here = |o: &Owner| accounts.accounts.iter().any(|a| Some(&a.id) == o.who.as_ref());
                owner.take_if(|o| !is_here(o));
                posture.visited = true;
                posture.key = owner.as_ref().map_or(Key::Nobodys, |o| self.key_of(o));
            }
            // Someone's signed in, but not who can't be told until the keyring opens.
            None if matches!(accounts.stage, Stage::Keyring { .. }) => {}
            None if matches!(accounts.stage, Stage::App | Stage::Visitor) => return Some((posture, false)),
            None => {
                *owner = None;
                posture.key = Key::Nobodys;
            }
        }
        Some((posture, true))
    }

    fn key_of(&self, owner: &Owner) -> Key {
        let secret = owner.who.as_ref().map_or(OwnSecret::Unknown, |id| self.p.synced.secret(id, owner.guest));
        let own = match &secret {
            OwnSecret::Unknown => None,
            OwnSecret::None => Some(OwnKeys::of(&owner.key, None)),
            OwnSecret::Kept(secret) => Some(OwnKeys::of(&owner.key, Some(secret))),
        };
        Key::Is { own, old_tag: owner.key.old_tag() }
    }

    /// Keeps the posture, the advert and the list in step with who's in use.
    async fn follow(self: Arc<Self>) {
        let Some(mut accounts) = self.p.accounts.upgrade().map(|a| a.watch()) else { return };
        let (mut in_use, mut secrets) = (self.p.in_use.clone(), self.p.synced.secrets());
        let (mut networks, mut wakes) = (self.p.networks.clone(), self.p.wakes.clone());
        let mut port = self.port.subscribe();
        let mut owner = None;
        let mut said = None;
        loop {
            accounts.borrow_and_update();
            in_use.borrow_and_update();
            secrets.borrow_and_update();
            let port_now = *port.borrow_and_update();
            let Some((posture, settled)) = self.stand(&mut owner, &mut said).await else { return };
            self.posture.send_if_modified(|p| std::mem::replace(p, posture.clone()) != posture);
            self.judge();
            if posture.is_someones() && !posture.visited {
                // Not before the keyring's open: it's kept there.
                self.p.synced.is_on(&self.id, keys::fingerprint(self.identity().await.public()));
            }
            if settled {
                self.advertise(&posture, port_now, &mut said).await;
            }
            let open = posture.open && posture.key != Key::Unknown && port_now > 0;
            let welcomes = (open && (!self.p.nearby || self.near.works())).then(|| self.named());
            self.welcomes.send_if_modified(|w| std::mem::replace(w, welcomes.clone()) != welcomes);
            tokio::select! {
                r = accounts.changed() => if r.is_err() { return },
                r = in_use.changed() => if r.is_err() { return },
                r = secrets.changed() => if r.is_err() { return },
                r = port.changed() => if r.is_err() { return },
                // It may be another network, whose devices haven't heard it.
                r = networks.changed() => if r.is_err() { return } else { said = None },
                r = wakes.changed() => if r.is_err() { return } else { said = None },
                () = self.again.notified() => {}
            }
        }
    }

    async fn advertise(&self, posture: &Posture, port: u16, said: &mut Option<Advertised>) {
        if !self.p.nearby {
            return;
        }
        if posture.key == Key::Unknown || port == 0 {
            return self.withdraw(said);
        }
        let new = (port, self.txt(posture));
        if said.as_ref() != Some(&new) {
            self.near.advertise(&self.id, port, &new.1).await;
            *said = Some(new);
        }
    }

    fn withdraw(&self, said: &mut Option<Advertised>) {
        if said.take().is_some() {
            self.near.withdraw();
        }
    }

    fn txt(&self, posture: &Posture) -> Vec<(&'static str, String)> {
        let name = self.named();
        // While another device plays here it's nobody's to sign in or out of, but whoever's it was can still have it back.
        let (own, lent) = if posture.visited { (None, posture.own()) } else { (posture.own(), None) };
        let signed_in = posture.is_someones() && !posture.visited;
        let (open, welcoming, forgot) = (posture.open, posture.picker, self.is_forgotten());
        let mut txt =
            txt(&Advert { id: &self.id, name: &name, kind: COMPUTER, own, lent, signed_in, open, welcoming, forgot });
        // It calls back when it's asked to.
        txt.push(("b", "1".into()));
        txt
    }

    /// The key that was worked out for this login before. It's slow on purpose, so that's done once for each.
    async fn kept_key(&self, who: &Who) -> Option<AccountKey> {
        let accounts = self.p.accounts.upgrade()?;
        let kept = accounts.secrets().get(&key_name(who.id()?)).await.ok()??;
        let (login, key) = kept.expose().split_once(':')?;
        (login == login_id(&who.login)).then(|| AccountKey::from_bytes(&BASE64.decode(key).ok()?)).flatten()
    }

    async fn derive(&self, who: &Who) -> AccountKey {
        let login = who.login.clone();
        let derive = move || derived(&login);
        let key = self.p.work.blocking(derive).await;
        log::info!("account key derived");
        if let (Some(id), Some(accounts)) = (who.id(), self.p.accounts.upgrade())
            // Not if they've signed out meanwhile.
            && accounts.account(id).is_some()
        {
            let kept = Secret::new(format!("{}:{}", login_id(&who.login), BASE64.encode(key.as_bytes())));
            accounts.secrets().put(&key_name(id), &kept).await;
        }
        key
    }

    /// Once it's known whose this computer is.
    async fn settled(&self) -> Posture {
        let mut posture = self.posture.subscribe();
        let known = posture.wait_for(|p| p.key != Key::Unknown).await.map(|p| p.clone());
        // It can't be gone while this is here.
        known.unwrap_or_else(|_| self.posture.borrow().clone())
    }

    /// This install's long-term key, which devices that have played here know it by.
    pub(crate) async fn identity(&self) -> &Identity {
        self.identity
            .get_or_init(|| async {
                // By the id: a copy of this folder on another computer is another device.
                let name = format!("identity {}", self.id);
                let secrets = self.p.accounts.upgrade().map(|a| a.secrets().clone());
                let kept = match &secrets {
                    Some(s) => s.get(&name).await,
                    None => Ok(None),
                };
                let old = kept.as_ref().ok().and_then(|k| k.as_ref());
                if let Some(old) = old.and_then(|k| Identity::from_pkcs8(&BASE64.decode(k.expose()).ok()?)) {
                    return old;
                }
                let new = fresh();
                // With the keyring shut there may be one in it: this is only until it's open. Unless nothing's ever been kept
                // there, or with no keyring at all this would be another device at every start.
                if let (Some(secrets), Some(der)) = (&secrets, new.to_pkcs8())
                    && (kept.is_ok() || !secrets.may_hold())
                {
                    secrets.put(&name, &Secret::new(BASE64.encode(&*der))).await;
                }
                new
            })
            .await
    }

    /// This device's public key, for shared queues.
    pub async fn public_key(&self) -> String {
        BASE64.encode(self.identity().await.public())
    }

    // -- the others

    /// Devices to play on: this account's own, and those that take guests ([`Peer::guest`]), then the Cast ones. A name that's empty isn't known.
    pub fn devices(&self) -> watch::Receiver<Arc<[Peer]>> {
        self.devices.subscribe()
    }

    /// Whether it takes anyone's music, and has never been met here: it may not be what its name says.
    pub fn is_new(&self, peer: &Peer) -> bool {
        peer.guest && !peer.cast && !self.knows(peer)
    }

    /// The ids of every Seiðr on this network, anyone's: only their queues can be joined.
    pub fn around(&self) -> watch::Receiver<BTreeSet<String>> {
        self.around.subscribe()
    }

    /// There's no way to look for devices on this computer now.
    pub fn cant_look(&self) -> watch::Receiver<bool> {
        self.deaf.subscribe()
    }

    /// Whether anybody can see the window. Others are only looked for while they can.
    pub fn look(&self, looking: bool) {
        self.looking.send_if_modified(|l| std::mem::replace(l, looking) != looking);
    }

    /// Looks for devices while somebody's in and looking, and forgets them after.
    async fn look_around(self: Arc<Self>) {
        let (mut looking, mut posture) = (self.looking.subscribe(), self.posture.subscribe());
        let (mut networks, mut wakes) = (self.p.networks.clone(), self.p.wakes.clone());
        loop {
            // A visitor's here to play, not to look round.
            let wanted = |p: &Posture| p.is_someones() && !p.visited;
            let on = *looking.borrow_and_update() && wanted(&posture.borrow_and_update());
            let browsing = if on && self.p.nearby { self.near.browse() } else { None };
            self.deaf.send_replace(on && self.p.nearby && browsing.is_none());
            loop {
                let heard = |which: usize| {
                    let browsing = &browsing;
                    async move {
                        match browsing {
                            Some(b) => b[which].recv_async().await.ok(),
                            None => std::future::pending().await,
                        }
                    }
                };
                tokio::select! {
                    event = heard(0) => match event {
                        Some(event) => near::read(event).into_iter().for_each(|h| self.hear(&self.found, h)),
                        None => break,
                    },
                    event = heard(1) => match event {
                        Some(event) => near::read(event).into_iter().for_each(|h| self.hear(&self.speakers, h)),
                        None => break,
                    },
                    r = looking.changed() => if r.is_err() { return } else { break },
                    r = posture.changed() => {
                        if r.is_err() { return }
                        let now = *looking.borrow() && wanted(&posture.borrow_and_update());
                        // Whoever's they are is judged again as it changes, with nothing asked of the network.
                        if now != on { break }
                    }
                    r = networks.changed() => if r.is_err() { return } else { break },
                    r = wakes.changed() => if r.is_err() { return } else { break },
                }
            }
            if browsing.is_some() {
                self.near.stop_browsing();
                lock(&self.found).clear();
                lock(&self.speakers).clear();
                self.judge();
            }
        }
    }

    fn hear(&self, among: &Mutex<BTreeMap<String, (Found, Scopes)>>, heard: Heard) {
        match heard {
            Heard::Is(name, found, scopes) => {
                if let Some(peer) = found.nearby(&self.id) {
                    let mut all = lock(&self.call_back);
                    if found.calls_back() {
                        all.insert(peer.id)
                    } else {
                        all.remove(&peer.id)
                    };
                }
                lock(among).insert(name, (found, scopes));
            }
            Heard::Gone(name) => drop(lock(among).remove(&name)),
        }
        self.judge();
    }

    /// Goes over everything that's been heard: whose each device is depends on who's asking.
    fn judge(&self) {
        let _one = lock(&self.judging);
        let key = self.posture.borrow().key.clone();
        let found = lock(&self.found);
        let around = found.values().filter_map(|(f, _)| Some(f.nearby(&self.id)?.id)).collect();
        let device = |f: &Found| match &key {
            Key::Is { own, old_tag } => f.device(&self.id, own.as_ref().map(OwnKeys::tag), old_tag),
            Key::Unknown | Key::Nobodys => None,
        };
        let devices = found.values().filter_map(|(f, _)| device(f)).collect();
        let speakers = lock(&self.speakers);
        let cast: Vec<_> =
            speakers.values().filter_map(|(f, _)| f.cast()).filter(|_| matches!(key, Key::Is { .. })).collect();
        let here = if cast.is_empty() { vec![] } else { own_addresses() };
        let (mut devices, cast) = listed(devices, cast, &here, |a, b| a.cmp(b));
        devices.extend(cast);
        let scopes: Scopes = found.values().chain(speakers.values()).flat_map(|(_, s)| s.iter().copied()).collect();
        let devices: Vec<_> = devices.into_iter().map(|p| reachable(p, &scopes)).collect();
        drop((found, speakers));
        self.around.send_if_modified(|a| std::mem::replace(a, around) != *a);
        let devices: Arc<[Peer]> = devices.into();
        self.devices.send_if_modified(|d| std::mem::replace(d, devices.clone()) != devices);
    }

    /// As if `other`'s advert had been heard, with nothing said on the network.
    #[cfg(any(test, feature = "testing"))]
    pub fn meet(&self, other: &Connect) {
        let said = other.txt(&other.posture.borrow());
        let txt = said.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
        let found = Found { txt, addresses: vec![std::net::Ipv4Addr::LOCALHOST.into()], port: other.port() };
        self.hear(&self.found, Heard::Is(other.id.clone(), found, vec![]));
    }

    /// It, as an own device is called, whatever it advertises.
    #[cfg(test)]
    fn found_as(&self, other: &Connect) -> Peer {
        let is_it = |(f, _): &(Found, Scopes)| f.nearby(&self.id).filter(|p| p.id == other.id);
        lock(&self.found).values().find_map(is_it).expect("met")
    }

    /// The same for a Cast device, or a pretend one.
    #[cfg(any(test, feature = "testing"))]
    pub fn meet_speaker(&self, found: Found) {
        self.hear(&self.speakers, Heard::Is(format!("{:?}", found.txt), found, vec![]));
    }

    /// As if `other`'s code had been compared before.
    #[cfg(test)]
    pub(crate) async fn has_met(&self, other: &Connect) {
        let key = keys::fingerprint(other.identity().await.public());
        self.p.prefs.set(Store::Device, &format!("connect_host:{}", other.id), Some(&key));
    }

    /// A line to `device`, whose queue this one's in as `session`, if it's on this network. `key`: what its list on the
    /// server says is its own. None if it isn't, or won't have it: the server carries on.
    pub(crate) async fn dial_share(&self, device: &str, session: &str, key: &[u8]) -> Option<(Mouth, Ear)> {
        let peer = {
            let found = lock(&self.found);
            found.values().find_map(|(f, s)| Some(reachable(f.nearby(&self.id).filter(|p| p.id == device)?, s)))?
        };
        let dial = async {
            let stream = self.reach(&peer).await?;
            let handshake = Handshake::dial_share(session, self.identity().await.clone(), key, random());
            shake(stream, handshake).await
        };
        match tokio::time::timeout(READ, dial).await.unwrap_or(Err(Trouble::Late)) {
            Ok((mouth, ear, _)) => Some((mouth, ear)),
            Err(e) => {
                log::info!("no direct line to the device whose queue it is: {e}");
                None
            }
        }
    }

    fn host_key_name(peer: &Peer) -> String {
        format!("connect_host:{}", peer.id)
    }

    /// The keys it's known by: from when it was met, and what the list of whoever's in use says of their own. Its id is in
    /// its advert, so anything near can say it's that device, to be sent a login. Never by anyone else's list: they could
    /// write what they like.
    fn known_keys(&self, peer: &Peer) -> Vec<String> {
        let met = self.p.prefs.get(Store::Device, &Self::host_key_name(peer));
        let id = self.p.in_use.borrow().account.as_ref().and_then(|w| w.id().cloned());
        met.into_iter().chain(id.and_then(|id| self.p.synced.device_key(&id, &peer.id))).collect()
    }

    fn knows(&self, peer: &Peer) -> bool {
        !self.known_keys(peer).is_empty()
    }

    /// What one that has shown it's this account's own said of itself. While it plays for this one it has to be called as a
    /// stranger's ([`Connect::whereabouts`]), and then only its key tells it from another. It counts over a key known
    /// before: the account vouches for it. False: it isn't `peer`, which is only what its advert said.
    fn heard_from(&self, peer: &Peer, hello: &Hello) -> bool {
        if hello.id != peer.id {
            return false;
        }
        if let Some(key) = hello.key.as_deref().and_then(key_bytes) {
            self.remember(peer, &key);
        }
        true
    }

    fn remember(&self, peer: &Peer, host_key: &[u8]) {
        self.p.prefs.set(Store::Device, &Self::host_key_name(peer), Some(&keys::fingerprint(host_key)));
    }

    /// Calls `peer` and says hello. If it's a guest's and its key isn't the one it's known by, or for `signs_in`, somebody
    /// compares a code first. None: they didn't confirm it. `ask`: somebody has just picked it, so one that's never been
    /// met is trusted, and known from then. Without, nobody's there to ask, and any key but the known one fails.
    async fn dial(
        &self,
        peer: &Peer,
        ask: bool,
        signs_in: Option<&Login>,
        visit: bool,
    ) -> Result<Option<Dialled>, Trouble> {
        let posture = self.settled().await;
        if !posture.is_someones() {
            return Err(Trouble::NobodyHere);
        }
        if peer.old {
            return Err(Trouble::TooOld);
        }
        let stream = self.reach(peer).await?;
        let greet = async {
            let handshake = if peer.guest {
                Handshake::dial_guest(fresh(), random())
            } else {
                Handshake::dial_account(posture.own().ok_or(Trouble::NotKnownYet)?, fresh())
            };
            let (mut mouth, mut ear, with) = shake(stream, handshake).await?;
            let guest = if let With::Guest { host_key, code } = with { Some((host_key, code)) } else { None };
            // Signing in always shows it: that leaves the password there for good.
            let known = self.known_keys(peer);
            let is_known = |key: &[u8]| if known.is_empty() { ask } else { known.contains(&keys::fingerprint(key)) };
            let check = guest.as_ref().is_some_and(|(key, _)| signs_in.is_some() || !is_known(key));
            if check && !ask {
                return Err(Trouble::KeyUnknown);
            }
            mouth.say(&Message::Hello(self.hello(check, visit, guest.is_none()).await)).await?;
            let hello = match ear.next().await? {
                Message::Hello(hello) => hello,
                Message::Ended { .. } => return Err(Trouble::Refused),
                _ => return Err(Trouble::Unexpected),
            };
            if guest.is_none() && !self.heard_from(peer, &hello) {
                return Err(Trouble::SomeoneElse);
            }
            Ok((Dialled { mouth, ear, hello }, guest, check))
        };
        let (mut line, guest, check) = tokio::time::timeout(READ, greet).await.unwrap_or(Err(Trouble::Late))?;
        let Some((host_key, code)) = guest else { return Ok(Some(line)) };
        if check && !self.compare(peer, code, signs_in, &mut line.ear).await? {
            return Ok(None);
        }
        self.remember(peer, &host_key);
        Ok(Some(line))
    }

    /// `own`: to one of this account's, which only they can hear.
    async fn hello(&self, verify: bool, visit: bool, own: bool) -> Hello {
        let key = if own { Some(self.public_key().await) } else { None };
        Hello { id: self.id.clone(), name: self.named(), version: PROTOCOL, verify, visit, key }
    }

    /// Whether somebody here says the code matches.
    async fn compare(
        &self,
        peer: &Peer,
        code: String,
        signs_in: Option<&Login>,
        line: &mut Ear,
    ) -> Result<bool, Trouble> {
        let (answer, answered) = Answer::new();
        let check = Arc::new(Check {
            peer: peer.clone(),
            code,
            signs_in: signs_in.map(|l| l.username.clone()),
            kid: signs_in.is_some_and(Login::is_limited),
            answer,
        });
        let _up = Up::new(&self.check, check);
        tokio::select! {
            yes = answered => Ok(yes.unwrap_or(false)),
            // Nothing's due from them, so they've hung up.
            said = line.next() => Err(said.err().unwrap_or(Trouble::Unexpected)),
            () = tokio::time::sleep(self.p.pace.limit(CHECK)) => Ok(false),
        }
    }

    /// A code waiting for someone here to compare it.
    pub fn check(&self) -> watch::Receiver<Option<Arc<Check>>> {
        self.check.subscribe()
    }

    /// What to say when [`Connect::dial`] fails.
    fn why(&self, peer: &Peer, trouble: &Trouble) -> String {
        let device = peer.name.clone();
        self.words(&match trouble {
            Trouble::Line(LineError::WrongAccount) => Say::OtherAccount { device },
            Trouble::Refused | Trouble::Line(LineError::SignedInOrOut) => Say::HasChanged { device },
            Trouble::TooOld => Say::UpdateFirst { device },
            Trouble::KeptOut => Say::Firewalled { device },
            _ => Say::Unreachable { device },
        })
    }

    /// Signs `peer` in once its code checks out: as whoever's in use, or as `kid`, one of theirs (or their guest account).
    pub async fn sign_in(self: &Arc<Self>, peer: Peer, kid: Option<AccountId>) -> SignedIn {
        let me = self.clone();
        self.p.work.spawn(async move { me.sign_it_in(&peer, kid.as_ref()).await }).await
    }

    async fn sign_it_in(&self, peer: &Peer, kid: Option<&AccountId>) -> SignedIn {
        let failed = |say: Say| SignedIn::Failed(self.words(&say));
        let device = || peer.name.clone();
        let own = self.p.in_use.borrow().account.clone();
        let theirs = match (kid, self.p.accounts.upgrade()) {
            (Some(kid), Some(accounts)) => accounts.who_quietly(kid).await,
            _ => own.clone(),
        };
        let (Some(own), Some(theirs)) = (own, theirs) else { return failed(Say::NotSignedIn) };
        // By the address this one has: a kid's may have been kept with another.
        let login = Login { url: own.login.url.clone(), ..theirs.login };
        let mut line = match self.dial(peer, true, Some(&login), false).await {
            Ok(Some(line)) => line,
            Ok(None) => return SignedIn::Cancelled,
            Err(e) => {
                log::info!("couldn't sign a device in: {e}");
                return SignedIn::Failed(self.why(peer, &e));
            }
        };
        if login.is_limited() && line.hello.version < KIDS {
            return failed(Say::UpdateForKids { device: device() });
        }
        let sign_in = Message::SignIn(SignIn {
            url: login.url,
            username: login.username,
            password: Password::new(login.password.expose()),
            kid_of: login.kid_of,
            guest_account: login.guest,
        });
        let answer = match line.mouth.say(&sign_in).await {
            // Somebody there allows it, and it asks its server, before it answers.
            Ok(()) => line.ear.next_within(self.p.pace.limit(SIGN_IN)).await,
            Err(e) => Err(e),
        };
        match answer {
            Ok(Message::SignedIn { error: None }) => SignedIn::Done,
            Ok(Message::SignedIn { error: Some(why) }) => SignedIn::Failed(why),
            Ok(_) => failed(Say::NoAnswer { device: device() }),
            Err(e) => failed(Say::Lost { device: device(), why: e.to_string() }),
        }
    }

    /// Says one thing to this person's other devices, or to one of them by its id, as far as they're here and listening.
    /// Whatever it's about has another way to get there.
    pub fn tell_mine(&self, message: &Message, only: Option<&str>) {
        let devices = self.devices.borrow().clone();
        for peer in devices.iter().filter(|p| !p.guest && !p.cast && !p.old && only.is_none_or(|id| p.id == id)) {
            let (Some(me), peer, message) = (self.me.upgrade(), peer.clone(), message.clone()) else { return };
            let tell = async move {
                let told = match me.dial(&peer, false, None, true).await {
                    Ok(Some(mut line)) => line.mouth.say(&message).await,
                    Ok(None) => Ok(()),
                    Err(e) => Err(e),
                };
                if let Err(e) = told {
                    log::info!("couldn't tell one of this person's devices: {e}");
                }
            };
            self.p.work.spawn(tell).detach();
        }
    }

    // -- being called

    async fn listen(self: Arc<Self>) {
        // Settings that have just changed go straight to this person's other devices.
        let mut say = self.p.synced.to_say();
        let mut port = self.port.subscribe();
        loop {
            let fixed = self.fixed_port();
            // The usual one is only for where there are others to call it.
            let usual = self.p.nearby.then_some(CONNECT_PORT);
            let Some(listener) = bind(self.p.nearby, fixed.or(usual)).await else {
                self.port.send_if_modified(|p| std::mem::take(p) != 0);
                tokio::time::sleep(self.p.pace.of(Duration::from_secs(30))).await;
                continue;
            };
            let here = listener.local_addr().map_or(0, |a| a.port());
            self.port.send_if_modified(|p| std::mem::replace(p, here) != here);
            port.mark_unchanged();
            loop {
                tokio::select! {
                    call = listener.accept() => match call {
                        Ok((stream, _)) => self.p.work.spawn(self.clone().serve(stream)).detach(),
                        Err(e) => {
                            log::warn!("can't take a call: {e}");
                            tokio::time::sleep(Duration::from_secs(1)).await;
                        }
                    },
                    r = port.changed() => {
                        if r.is_err() { return }
                        if self.fixed_port() != fixed { break }
                    }
                    r = say.changed() => {
                        if r.is_err() { return }
                        let said = say.borrow_and_update().clone();
                        let now = self.p.in_use.borrow().account.as_ref().and_then(|w| w.id().cloned());
                        if let Some((_, lists)) = said.filter(|(id, _)| Some(id) == now.as_ref()) {
                            self.tell_mine(&Message::Synced { lists }, None);
                        }
                    }
                }
            }
        }
    }

    /// The code this computer shows for another one's owner to compare.
    pub fn shown_code(&self) -> watch::Receiver<Option<ShownCode>> {
        self.shown.subscribe()
    }

    /// Another device asking to sign this one in.
    pub fn request(&self) -> watch::Receiver<Option<Arc<Request>>> {
        self.request.subscribe()
    }
}

/// First to hear, so whoever plays here is told before their queue's emptied.
impl Theirs for Connect {
    fn leave(&self, who: &Who) -> Boxed<'_, ()> {
        let who = who.clone();
        Box::pin(async move {
            if who.id().is_some() {
                // While their key's still good.
                if let Some(me) = self.me.upgrade() {
                    me.leave_away().await;
                }
                *lock(&self.leaving) = Some(who);
                // Every line was made under their key.
                self.posture.send_modify(|p| p.key = Key::Unknown);
            }
            self.let_go();
        })
    }

    fn arrive(&self, who: &Who) {
        lock(&self.leaving).take();
        self.again.notify_one();
        if let Some(me) = self.me.upgrade() {
            me.pick_up(who);
        }
    }

    fn forget(&self, id: &AccountId) -> Boxed<'_, ()> {
        let name = key_name(id);
        Box::pin(async move {
            if let Some(accounts) = self.p.accounts.upgrade() {
                accounts.secrets().remove(&name).await;
            }
        })
    }
}

/// Shows something for as long as it's kept, unless something newer has taken its place.
struct Up<'a, T: PartialEqPtr>(&'a watch::Sender<Option<T>>, T);

/// The same one, not merely one like it.
trait PartialEqPtr: Clone {
    fn is(&self, other: &Self) -> bool;
}

impl<T> PartialEqPtr for Arc<T> {
    fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(self, other)
    }
}

impl PartialEqPtr for ShownCode {
    fn is(&self, other: &Self) -> bool {
        self == other
    }
}

impl<'a, T: PartialEqPtr> Up<'a, T> {
    fn new(place: &'a watch::Sender<Option<T>>, it: T) -> Up<'a, T> {
        place.send_replace(Some(it.clone()));
        Up(place, it)
    }
}

impl<T: PartialEqPtr> Drop for Up<'_, T> {
    fn drop(&mut self) {
        self.0.send_if_modified(|now| {
            let mine = now.as_ref().is_some_and(|n| n.is(&self.1));
            if mine {
                *now = None;
            }
            mine
        });
    }
}

fn key_name(id: &AccountId) -> String {
    format!("connect:{}", id.key())
}

#[cfg(not(test))]
fn derived(login: &Login) -> AccountKey {
    AccountKey::derive(&login.username, login.password.expose())
}

/// Not the real one, which takes half a second of every test that signs in. `core`'s tests go over that.
#[cfg(test)]
fn derived(login: &Login) -> AccountKey {
    AccountKey::from_bytes(&*keys::login_id(&login.username, login.password.expose())).expect("32 bytes")
}

fn login_id(login: &Login) -> String {
    BASE64.encode(*keys::login_id(&login.username, login.password.expose()))
}

pub(crate) fn new_id() -> String {
    uuid(random())
}

/// A random one (version 4), as other devices' are.
fn uuid(mut bytes: [u8; 16]) -> String {
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let hex = seidr_core::server::hex(bytes);
    [&hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]].join("-")
}

/// `host` with the network it's on after a `%`, where the address needs one.
fn reachable(mut peer: Peer, scopes: &Scopes) -> Peer {
    for host in &mut peer.hosts {
        let on = host.parse::<IpAddr>().ok().and_then(|ip| scopes.iter().find(|(a, _)| *a == ip));
        if let Some((ip, scope)) = on {
            *host = format!("{ip}%{scope}");
        }
    }
    peer
}

/// This computer's, on every network it's on.
fn own_addresses() -> Vec<String> {
    let all = if_addrs::get_if_addrs().inspect_err(|e| log::warn!("this computer's addresses can't be read: {e}"));
    all.unwrap_or_default().iter().map(|i| i.ip().to_string()).collect()
}

/// A new key pair. Not every 32 bytes are one.
fn fresh() -> Identity {
    loop {
        if let Some(new) = Identity::new(&random()) {
            return new;
        }
    }
}

/// An address as [`Peer::hosts`] has it, which may name its network's number after a `%`.
pub(crate) fn address(host: &str, port: i32) -> Option<SocketAddr> {
    let port = u16::try_from(port).ok()?;
    match host.split_once('%') {
        Some((ip, scope)) => Some(SocketAddrV6::new(ip.parse().ok()?, port, 0, scope.parse().ok()?).into()),
        None => Some(SocketAddr::new(host.parse().ok()?, port)),
    }
}

/// On every address, or only this computer's own; calls back go from there too ([`back`]). At the first of `ports` that's
/// free, or else any that is: better than none.
pub(crate) async fn bind(nearby: bool, ports: impl IntoIterator<Item = u16>) -> Option<TcpListener> {
    let hosts: &[&str] = if nearby { &["[::]", "0.0.0.0"] } else { &["127.0.0.1"] };
    for port in ports.into_iter().chain([0]) {
        for host in hosts {
            match listen_at(host, port).await {
                Ok(listener) => return Some(listener),
                Err(e) => log::warn!("can't listen on {host}:{port}: {e}"),
            }
        }
    }
    None
}

/// A port that others of ours can call from. One that's chosen has to be free first: two Seiðrs that both had it would each
/// get some of the other's calls.
async fn listen_at(host: &str, port: u16) -> std::io::Result<TcpListener> {
    if port != 0 {
        drop(TcpListener::bind(format!("{host}:{port}")).await?);
    }
    let at: SocketAddr = format!("{host}:{port}").parse().map_err(std::io::Error::other)?;
    let socket = if at.is_ipv4() { TcpSocket::new_v4()? } else { TcpSocket::new_v6()? };
    socket.set_reuseaddr(true)?;
    socket.set_reuseport(true)?;
    socket.bind(at)?;
    socket.listen(1024)
}

/// The server turned that login down, rather than something being in the way (40 to 44).
fn is_wrong(e: &Error) -> bool {
    matches!(e, Error::Refused { code: 40..=44, .. })
}

fn deadline(pace: Pace, wait: Duration) -> Duration {
    clock::boottime() + pace.of(wait)
}
