//! Queues shared over Bluetooth LE, for where there's no network: Android's `Nearby.kt`. A host advertises, a guest looks
//! and connects. BlueZ does the adverts and the looking, on D-Bus; the line is a socket of our own ([`l2cap`]).
//!
//! The advert says nothing about whose it is: a random tag, new each time, and the channel's number (`share::near`).
//!
//! Two tasks: [`Bluetooth::hear`] reads what BlueZ says and never waits for anything, or the replies would be stuck behind
//! what it hasn't read. [`Bluetooth::keep`] makes the calls, and goes over everything each time it's nudged.
//!
//! With no BlueZ, no adapter, or a Flatpak that isn't allowed, it's [`Radio::None`] and nothing's offered.

mod l2cap;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use seidr_core::share::near::{SERVICE, advert, read_advert};
use socket2::Socket;
use tokio::net::UnixStream;
use tokio::sync::{Notify, broadcast, mpsc, watch};
use tokio::time::Instant;
use zbus::message::Type;
use zbus::{Connection, MatchRule, MessageStream, OwnedObjectPath, OwnedVariant, Variant};

use crate::engine::Pace;
use crate::{Task, Worker, lock};

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const ADVERTS: &str = "org.bluez.LEAdvertisingManager1";
const OBJECTS: &str = "org.freedesktop.DBus.ObjectManager";

/// Where our adverts are, on the bus.
const OURS: &str = "/eu/bradshaw/seidr";
/// BlueZ answers at once, or not at all.
const REPLY: Duration = Duration::from_secs(10);
/// After something BlueZ wouldn't do, and twice as long each time it won't again, up to the second.
const RETRY: Duration = Duration::from_secs(3);
const RETRY_MOST: Duration = Duration::from_secs(5 * 60);
/// How long it looks at a time. The adapter tells of each advert once for each time it's started, so looking on and on
/// would hear a host once and then lose it: it's started again well within `sharing`'s 12 s.
const LOOK: Duration = Duration::from_secs(4);
/// The same when nobody's waiting for it, and how long it rests in between.
const GLANCE: Duration = Duration::from_secs(3);
const REST: Duration = Duration::from_secs(5);
/// To connect: the row's 12 s, which the handshake has to fit in too.
const CONNECT: Duration = Duration::from_secs(12);
const FIND: Duration = Duration::from_secs(10);
const STOPS: Duration = Duration::from_secs(2);
/// Between adverts, in milliseconds: as Android's balanced and low-power ones. BlueZ's own would be 1.28 s.
const EAGER: (u32, u32) = (250, 300);
const CALM: (u32, u32) = (1000, 1100);

/// What this computer has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Radio {
    /// None that can do this, or Seiðr may not use it: nothing's said about it.
    #[default]
    None,
    Off,
    On,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Address {
    bytes: [u8; 6],
    /// Made up by the device, and new every so often, as phones' are.
    random: bool,
}

/// It's somebody's phone.
impl fmt::Debug for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Address(…)")
    }
}

impl Address {
    fn read(text: &str, kind: &str) -> Option<Address> {
        let mut bytes = [0; 6];
        let mut parts = text.split(':');
        for b in &mut bytes {
            *b = u8::from_str_radix(parts.next()?, 16).ok()?;
        }
        parts.next().is_none().then_some(Address { bytes, random: kind == "random" })
    }
}

/// A device advertising a queue. Its address changes every so often: use it soon.
#[derive(Clone, Debug)]
pub(crate) struct Spot {
    pub tag: String,
    address: Address,
    psm: u8,
}

/// The sockets, which a test has others for.
pub(crate) trait Air: Send + Sync {
    /// Whether there can be any here.
    fn allowed(&self) -> bool;
    /// Takes calls, and the channel's number.
    fn listen(&self) -> io::Result<(Socket, u8)>;
    /// Blocks until it's connected.
    fn dial(&self, from: Address, to: Address, psm: u8, limit: Duration) -> io::Result<Socket>;
    /// The most the other end takes at a time: some kernels refuse more, rather than sending it in parts.
    fn most(&self, socket: &Socket) -> usize;
}

/// What it's done with.
pub struct Ways {
    /// None: the system's.
    bus: Option<String>,
    air: Arc<dyn Air>,
}

impl Ways {
    /// This computer's own Bluetooth.
    pub fn system() -> Ways {
        Ways { bus: None, air: Arc::new(l2cap::L2cap) }
    }
}

/// An open line, before its handshake.
pub(crate) struct Line {
    /// Not a Unix socket at all, but it's read, written and closed in the same way.
    pub stream: UnixStream,
    pub most: usize,
}

impl Line {
    fn new(air: &dyn Air, socket: Socket) -> io::Result<Line> {
        let most = air.most(&socket);
        socket.set_nonblocking(true)?;
        let stream = std::os::unix::net::UnixStream::from(std::os::fd::OwnedFd::from(socket));
        Ok(Line { stream: UnixStream::from_std(stream)?, most })
    }
}

#[derive(Default)]
struct Adapter {
    address: Option<Address>,
    kind: String,
    powered: bool,
    /// It can look, and be found. Not said by an old BlueZ, which has an advertising manager only if it can.
    both: Option<bool>,
    advertises: bool,
}

impl Adapter {
    fn read(&mut self, mut said: Properties) {
        let mut text = |key: &str| String::try_from(said.remove(key)?).ok();
        if let Some(kind) = text("AddressType") {
            self.kind = kind;
        }
        if let Some(address) = text("Address") {
            self.address = Address::read(&address, &self.kind);
        }
        if let Some(on) = said.remove("Powered").and_then(|v| bool::try_from(v).ok()) {
            self.powered = on;
        }
        if let Some(roles) = said.remove("Roles").and_then(|v| Vec::<String>::try_from(v).ok()) {
            self.both = Some(["central", "peripheral"].iter().all(|r| roles.iter().any(|x| x == r)));
        }
    }
}

type Properties = HashMap<String, OwnedVariant>;
type Interfaces = HashMap<String, Properties>;

/// What BlueZ has said.
#[derive(Default)]
struct Known {
    /// The one that's running, by its own name on the bus.
    bluez: Option<String>,
    /// How often that's changed: it can go and come back before [`Bluetooth::keep`] looks.
    changes: u64,
    adapters: BTreeMap<String, Adapter>,
    devices: HashMap<String, Address>,
}

impl Known {
    fn take(&mut self, path: &str, all: Interfaces) {
        for (face, said) in all {
            match face.as_str() {
                ADAPTER => self.adapters.entry(path.into()).or_default().read(said),
                ADVERTS => self.adapters.entry(path.into()).or_default().advertises = true,
                DEVICE => {
                    let text = |key: &str| <&str>::try_from(said.get(key)?).ok();
                    if let Some(a) = text("Address").and_then(|a| Address::read(a, text("AddressType")?)) {
                        self.devices.insert(path.into(), a);
                    }
                }
                _ => {}
            }
        }
    }

    /// The one to use: one that's on, if there is one.
    fn adapter(&self) -> Option<(&String, &Adapter)> {
        let able = |(_, a): &(&String, &Adapter)| a.advertises && a.both != Some(false) && a.address.is_some();
        self.adapters.iter().filter(able).max_by_key(|(path, a)| (a.powered, std::cmp::Reverse(*path)))
    }
}

/// The bytes a device advertises under our service.
fn ours(said: &Properties) -> Option<Vec<u8>> {
    let all = HashMap::<String, OwnedVariant>::try_from(said.get("ServiceData")?.try_clone().ok()?).ok()?;
    let (_, data) = all.into_iter().find(|(uuid, _)| uuid.eq_ignore_ascii_case(SERVICE))?;
    Vec::<u8>::try_from(data).ok()
}

/// What's wanted of it.
#[derive(Default)]
struct Asked {
    /// Somebody has said it may be used. Until then nothing below is done.
    may: bool,
    /// The tag to be found by, and whether somebody's likely to be looking.
    host: Option<(String, bool)>,
    /// How many are looking, and how many of them hard.
    looks: (usize, usize),
    dials: usize,
}

/// Takes calls while it's kept.
struct Door {
    psm: u8,
    task: Task<()>,
}

/// What BlueZ is told to advertise, as an object it reads.
struct Ad {
    data: Vec<u8>,
    every: (u32, u32),
    gone: Arc<AtomicBool>,
    nudge: Arc<Notify>,
}

/// Nothing else: with a name, or how strong it's sent, it wouldn't fit in the 31 bytes of the only kind Android looks at.
#[zbus::interface(name = "org.bluez.LEAdvertisement1")]
impl Ad {
    #[zbus(property, name = "Type")]
    fn kind(&self) -> &str {
        "peripheral"
    }

    #[zbus(property)]
    fn service_data(&self) -> HashMap<String, Variant<'_>> {
        HashMap::from([(SERVICE.to_owned(), Variant::from(self.data.clone()))])
    }

    #[zbus(property)]
    fn min_interval(&self) -> u32 {
        self.every.0
    }

    #[zbus(property)]
    fn max_interval(&self) -> u32 {
        self.every.1
    }

    /// BlueZ has dropped it by itself.
    fn release(&self) {
        self.gone.store(true, Ordering::SeqCst);
        self.nudge.notify_one();
    }
}

struct Advertised {
    adapter: String,
    host: (String, bool),
    psm: u8,
    path: String,
    gone: Arc<AtomicBool>,
}

/// How often in a row BlueZ has refused something, and when it last did. What's asked for is wanted for hours.
#[derive(Default)]
struct Refusals {
    times: u32,
    last: Option<Instant>,
}

impl Refusals {
    /// One more. Whether it's the first, which is the one to log.
    fn add(&mut self) -> bool {
        self.times += 1;
        self.last = Some(Instant::now());
        self.times == 1
    }

    /// When to ask again, if that's still to come.
    fn until(&self, pace: Pace) -> Option<Instant> {
        let wait = RETRY.saturating_mul(1 << self.times.saturating_sub(1).min(16)).min(RETRY_MOST);
        self.last.map(|at| at + pace.of(wait)).filter(|at| *at > Instant::now())
    }
}

enum Scan {
    Off,
    On { adapter: String, since: Instant },
    Rest { since: Instant },
}

pub(crate) struct Bluetooth {
    ways: Option<Ways>,
    work: Worker,
    pace: Pace,
    known: Mutex<Known>,
    asked: Mutex<Asked>,
    nudge: Arc<Notify>,
    radio: watch::Sender<Radio>,
    scanning: watch::Sender<bool>,
    heard: broadcast::Sender<Spot>,
    calls: mpsc::Sender<Line>,
    /// An adapter makes one connection at a time.
    dialling: tokio::sync::Mutex<()>,
    count: AtomicUsize,
}

/// Looks for hosts while it's kept.
pub(crate) struct Looking {
    of: Arc<Bluetooth>,
    hard: bool,
}

impl Drop for Looking {
    fn drop(&mut self) {
        let mut a = lock(&self.of.asked);
        a.looks = (a.looks.0 - 1, a.looks.1 - usize::from(self.hard));
        drop(a);
        self.of.nudge.notify_one();
    }
}

/// Somebody's being connected to, while it's kept.
struct Dial<'a>(&'a Bluetooth);

impl Drop for Dial<'_> {
    fn drop(&mut self) {
        lock(&self.0.asked).dials -= 1;
        self.0.nudge.notify_one();
    }
}

impl Bluetooth {
    /// And whoever connects to this device. No ways: there's no Bluetooth.
    pub fn new(ways: Option<Ways>, work: Worker, pace: Pace) -> (Arc<Bluetooth>, mpsc::Receiver<Line>) {
        let (calls, called) = mpsc::channel(4);
        let bluetooth = Bluetooth {
            ways,
            work,
            pace,
            known: Mutex::default(),
            asked: Mutex::default(),
            nudge: Arc::default(),
            radio: watch::Sender::default(),
            scanning: watch::Sender::new(false),
            heard: broadcast::Sender::new(64),
            calls,
            dialling: tokio::sync::Mutex::default(),
            count: AtomicUsize::default(),
        };
        (Arc::new(bluetooth), called)
    }

    pub fn start(self: &Arc<Self>) -> Option<Task<()>> {
        let me = self.clone();
        self.ways.as_ref()?;
        Some(self.work.spawn(async move {
            if let Err(e) = me.run().await {
                log::info!("no Bluetooth: {e}");
            }
            me.radio.send_replace(Radio::None);
        }))
    }

    pub fn radio(&self) -> watch::Receiver<Radio> {
        self.radio.subscribe()
    }

    pub fn is_on(&self) -> bool {
        *self.radio.borrow() == Radio::On
    }

    // -- what's wanted

    /// Whether it may advertise, look or call at all. Not before this has been called with true.
    pub fn allow(&self, may: bool) {
        lock(&self.asked).may = may;
        self.nudge.notify_one();
    }

    /// Keeps this device findable as this tag (None: not at all), eagerly while somebody's likely to be looking. Cheap to
    /// call again, and it's then that what didn't work is tried again.
    pub fn host(&self, host: Option<(String, bool)>) {
        let mut asked = lock(&self.asked);
        if host.is_some() || asked.host.is_some() {
            asked.host = host;
            self.nudge.notify_one();
        }
    }

    /// Every host near, each time it's heard, while something's [`Looking`].
    pub fn heard(&self) -> broadcast::Receiver<Spot> {
        self.heard.subscribe()
    }

    pub fn look(self: &Arc<Self>, hard: bool) -> Looking {
        let mut a = lock(&self.asked);
        a.looks = (a.looks.0 + 1, a.looks.1 + usize::from(hard));
        drop(a);
        self.nudge.notify_one();
        Looking { of: self.clone(), hard }
    }

    /// The one that's advertised as `tag`, if it's near.
    pub async fn find(self: &Arc<Self>, tag: &str) -> Option<Spot> {
        let mut heard = self.heard();
        let _looking = self.look(true);
        let find = async {
            loop {
                match heard.recv().await {
                    Ok(spot) if spot.tag == tag => return Some(spot),
                    Err(broadcast::error::RecvError::Closed) => return None,
                    _ => {}
                }
            }
        };
        tokio::time::timeout(self.pace.limit(FIND), find).await.ok()?
    }

    pub async fn dial(&self, spot: &Spot) -> io::Result<Line> {
        let _turn = self.dialling.lock().await;
        {
            let mut a = lock(&self.asked);
            if !a.may {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            a.dials += 1;
        }
        let _dial = Dial(self);
        self.nudge.notify_one();
        // Looking and connecting at once is too much for some adapters.
        _ = tokio::time::timeout(STOPS, self.scanning.subscribe().wait_for(|on| !on)).await;
        let from = lock(&self.known).adapter().filter(|(_, a)| a.powered).and_then(|(_, a)| a.address);
        let (Some(from), Some(ways)) = (from, &self.ways) else { return Err(io::ErrorKind::NotConnected.into()) };
        let (air, to, psm) = (ways.air.clone(), spot.address, spot.psm);
        let dial = tokio::task::spawn_blocking(move || air.dial(from, to, psm, CONNECT));
        Line::new(&*ways.air, dial.await.map_err(io::Error::other)??)
    }

    // -- BlueZ

    async fn run(self: &Arc<Self>) -> zbus::Result<()> {
        let Some(ways) = &self.ways else { return Ok(()) };
        let to = match &ways.bus {
            Some(address) => zbus::connection::Builder::address(address.as_str()),
            None => zbus::connection::Builder::system(),
        };
        // With something of ours there from the start, it's listening once this is done. Otherwise zbus begins at the first
        // advert, without waiting, and BlueZ's asking what's in it can go unheard.
        let bus = to.serve_at(OURS, zbus::fdo::ObjectManager).method_timeout(REPLY).build().await?;
        let signals = || MatchRule::builder().msg_type(Type::Signal);
        let named = signals()
            .sender("org.freedesktop.DBus")
            .interface("org.freedesktop.DBus")
            .member("NameOwnerChanged")
            .add_arg(BLUEZ)
            .build()?;
        let named = MessageStream::for_match_rule(named, &bus, None).await?;
        let objects = signals().sender(BLUEZ).interface(OBJECTS).build()?;
        let objects = MessageStream::for_match_rule(objects, &bus, None).await?;
        let changes = signals()
            .sender(BLUEZ)
            .interface("org.freedesktop.DBus.Properties")
            .member("PropertiesChanged")
            .path_namespace("/org/bluez")
            .build()?;
        let changes = MessageStream::for_match_rule(changes, &bus, None).await?;
        let first = async {
            // Not started for this: if it isn't running, somebody wants it so.
            let body = &(BLUEZ,);
            let dbus = Some("org.freedesktop.DBus");
            let r = bus.call_method(dbus, "/org/freedesktop/DBus", dbus, "GetNameOwner", body).await;
            if let Some(name) = r.ok().and_then(|m| m.body().deserialize::<String>().ok()) {
                lock(&self.known).bluez.get_or_insert(name);
                self.nudge.notify_one();
            }
            self.keep(&bus).await;
        };
        tokio::select! {
            () = self.hear(named, objects, changes) => Err(zbus::Error::Failure("the system bus has gone".into())),
            () = first => Ok(()),
        }
    }

    /// Until the bus has gone.
    async fn hear(&self, mut named: MessageStream, mut objects: MessageStream, mut changes: MessageStream) {
        loop {
            tokio::select! {
                m = named.next() => {
                    let Some(Ok(m)) = m else { return };
                    let Ok((_, _, new)) = m.body().deserialize::<(String, String, String)>() else { continue };
                    self.renamed(new);
                }
                m = objects.next() => {
                    let Some(Ok(m)) = m else { return };
                    self.object(&m);
                }
                m = changes.next() => {
                    let Some(Ok(m)) = m else { return };
                    self.change(&m);
                }
            }
        }
    }

    /// BlueZ has gone, or another's there: nothing's known of what it has.
    fn renamed(&self, new: String) {
        let mut known = lock(&self.known);
        let changes = known.changes + 1;
        *known = Known { bluez: Some(new).filter(|n| !n.is_empty()), changes, ..Known::default() };
        drop(known);
        self.nudge.notify_one();
    }

    fn object(&self, m: &zbus::Message) {
        let body = m.body();
        if let Ok((path, all)) = body.deserialize::<(OwnedObjectPath, Interfaces)>() {
            let data = all.get(DEVICE).and_then(ours);
            let about_us = all.contains_key(ADAPTER) || all.contains_key(ADVERTS);
            lock(&self.known).take(path.as_str(), all);
            if let Some(data) = data {
                self.spotted(path.as_str(), &data);
            }
            if about_us {
                self.nudge.notify_one();
            }
        } else if let Ok((path, faces)) = body.deserialize::<(OwnedObjectPath, Vec<String>)>() {
            let mut known = lock(&self.known);
            for face in faces {
                match face.as_str() {
                    ADAPTER => drop(known.adapters.remove(path.as_str())),
                    ADVERTS => known.adapters.get_mut(path.as_str()).into_iter().for_each(|a| a.advertises = false),
                    DEVICE => drop(known.devices.remove(path.as_str())),
                    _ => continue,
                }
                self.nudge.notify_one();
            }
        }
    }

    fn change(&self, m: &zbus::Message) {
        let (header, body) = (m.header(), m.body());
        let Some(path) = header.path() else { return };
        let Ok((face, said, _)) = body.deserialize::<(String, Properties, Vec<String>)>() else { return };
        match face.as_str() {
            ADAPTER => {
                if let Some(a) = lock(&self.known).adapters.get_mut(path.as_str()) {
                    a.read(said);
                }
                self.nudge.notify_one();
            }
            DEVICE => {
                if let Some(data) = ours(&said) {
                    self.spotted(path.as_str(), &data);
                }
            }
            _ => {}
        }
    }

    fn spotted(&self, path: &str, data: &[u8]) {
        let Some((psm, tag)) = read_advert(data) else { return };
        if let Some(address) = lock(&self.known).devices.get(path).copied() {
            // Nobody may be looking.
            _ = self.heard.send(Spot { tag, address, psm });
        }
    }

    /// Has BlueZ do what's wanted.
    async fn keep(self: &Arc<Self>, bus: &Connection) {
        let mut bluez = (None, 0);
        let mut allowed = None;
        let (mut door, mut shown): (Option<Door>, Option<Advertised>) = (None, None);
        let (mut unshown, mut unlooked) = (Refusals::default(), Refusals::default());
        let mut was_on = None;
        let mut scan = Scan::Off;
        loop {
            let now_running = {
                let known = lock(&self.known);
                (known.bluez.clone(), known.changes)
            };
            if now_running != bluez {
                // A new one knows nothing of what the last was asked.
                (shown, scan, bluez) = (None, Scan::Off, now_running);
                was_on = None;
                if bluez.0.is_some()
                    && let Err(e) = self.fetch(bus).await
                {
                    log::info!("BlueZ doesn't say what there is: {e}");
                }
            }
            let adapter = lock(&self.known).adapter().map(|(path, a)| (path.clone(), a.powered));
            // Asked for once there's something to use it on.
            let may = |ways: &Ways| *allowed.get_or_insert_with(|| ways.air.allowed());
            let adapter = adapter.filter(|_| self.ways.as_ref().is_some_and(may));
            let radio = match &adapter {
                None => Radio::None,
                Some((_, false)) => Radio::Off,
                Some((_, true)) => Radio::On,
            };
            self.radio.send_if_modified(|r| std::mem::replace(r, radio) != radio);
            let on = adapter.filter(|(_, powered)| *powered).map(|(path, _)| path);
            if was_on != on {
                // What it wouldn't do before, it may now.
                (unshown, unlooked) = (Refusals::default(), Refusals::default());
                was_on.clone_from(&on);
            }
            let (host, looks) = {
                let a = lock(&self.asked);
                if a.may { (a.host.clone(), a.looks) } else { (None, (0, 0)) }
            };

            // Being found.
            let host = host.filter(|_| on.is_some());
            if host.is_none() || door.as_ref().is_some_and(|d| d.task.is_finished()) {
                door = None;
            }
            if host.is_some() && door.is_none() && unshown.until(self.pace).is_none() {
                match self.open() {
                    Ok(new) => door = Some(new),
                    Err(e) if unshown.add() => log::info!("can't take calls over Bluetooth: {e}"),
                    Err(_) => {}
                }
            }
            let wanted = on.as_ref().zip(host).zip(door.as_ref()).map(|((path, host), d)| (path, host, d.psm));
            if let Some(old) = shown.take_if(|s| s.gone.load(Ordering::SeqCst)) {
                Self::forget(bus, &old).await;
                unshown.add();
            }
            if shown.as_ref().map(|s| (&s.adapter, s.host.clone(), s.psm)) != wanted {
                if let Some(old) = shown.take() {
                    // It may be off, or gone, and have dropped it by itself.
                    if let Ok(path) = zbus::ObjectPath::try_from(old.path.as_str()) {
                        let (to, at) = (Some(BLUEZ), Some(ADVERTS));
                        _ = bus.call_method(to, &*old.adapter, at, "UnregisterAdvertisement", &(path,)).await;
                    }
                    Self::forget(bus, &old).await;
                }
                if let Some((adapter, host, psm)) = wanted.filter(|_| unshown.until(self.pace).is_none()) {
                    match self.advertise(bus, adapter, &host, psm).await {
                        Ok(new) => (shown, unshown) = (Some(new), Refusals::default()),
                        Err(e) if unshown.add() => log::info!("BlueZ won't advertise: {e}"),
                        Err(_) => {}
                    }
                }
            }

            // Looking.
            let hard = looks.1 > 0;
            let from = on.filter(|_| looks.0 > 0 && lock(&self.asked).dials == 0);
            let turn = self.pace.of(if hard { LOOK } else { GLANCE });
            let mut again = None;
            scan = match (scan, from) {
                (Scan::On { adapter, since }, Some(path)) if adapter == path && since.elapsed() < turn => {
                    again = Some(since + turn);
                    Scan::On { adapter, since }
                }
                (Scan::On { adapter, .. }, from) => {
                    _ = bus.call_method(Some(BLUEZ), &*adapter, Some(ADAPTER), "StopDiscovery", &()).await;
                    self.nudge.notify_one();
                    if from.is_some() { Scan::Rest { since: Instant::now() } } else { Scan::Off }
                }
                (Scan::Rest { since }, Some(_)) if !hard && since.elapsed() < self.pace.of(REST) => {
                    again = Some(since + self.pace.of(REST));
                    Scan::Rest { since }
                }
                (_, Some(_)) if let Some(at) = unlooked.until(self.pace) => {
                    again = Some(at);
                    Scan::Off
                }
                (_, Some(path)) => match Self::scan(bus, &path).await {
                    Ok(()) => {
                        unlooked = Refusals::default();
                        again = Some(Instant::now() + turn);
                        Scan::On { adapter: path, since: Instant::now() }
                    }
                    Err(e) => {
                        if unlooked.add() {
                            log::info!("BlueZ won't look: {e}");
                        }
                        again = unlooked.until(self.pace);
                        Scan::Off
                    }
                },
                (_, None) => Scan::Off,
            };
            let scans = matches!(scan, Scan::On { .. });
            self.scanning.send_if_modified(|s| std::mem::replace(s, scans) != scans);
            tokio::select! {
                () = self.nudge.notified() => {}
                () = tokio::time::sleep_until(again.unwrap_or_else(Instant::now)), if again.is_some() => {}
            }
        }
    }

    async fn fetch(&self, bus: &Connection) -> zbus::Result<()> {
        let all = bus.call_method(Some(BLUEZ), "/", Some(OBJECTS), "GetManagedObjects", &()).await?;
        let all: HashMap<OwnedObjectPath, Interfaces> = all.body().deserialize()?;
        let mut known = lock(&self.known);
        for (path, faces) in all {
            known.take(path.as_str(), faces);
        }
        Ok(())
    }

    async fn scan(bus: &Connection, adapter: &str) -> zbus::Result<()> {
        // Not by the service: BlueZ would look for it in another part of the advert, where it isn't.
        let filter = HashMap::from([("Transport", Variant::from("le")), ("DuplicateData", Variant::from(true))]);
        bus.call_method(Some(BLUEZ), adapter, Some(ADAPTER), "SetDiscoveryFilter", &(filter,)).await?;
        bus.call_method(Some(BLUEZ), adapter, Some(ADAPTER), "StartDiscovery", &()).await.map(drop)
    }

    async fn advertise(
        &self,
        bus: &Connection,
        adapter: &str,
        host: &(String, bool),
        psm: u8,
    ) -> zbus::Result<Advertised> {
        let data = advert(psm, &host.0).ok_or_else(|| zbus::Error::Failure("not a tag".into()))?;
        let path = format!("{OURS}/advert{}", self.count.fetch_add(1, Ordering::Relaxed));
        let gone = Arc::new(AtomicBool::default());
        let every = if host.1 { EAGER } else { CALM };
        let ad = Ad { data, every, gone: gone.clone(), nudge: self.nudge.clone() };
        bus.object_server().at(&*path, ad).await?;
        let new = Advertised { adapter: adapter.into(), host: host.clone(), psm, path, gone };
        let body = (zbus::ObjectPath::try_from(new.path.as_str())?, HashMap::<&str, Variant<'_>>::new());
        match bus.call_method(Some(BLUEZ), adapter, Some(ADVERTS), "RegisterAdvertisement", &body).await {
            Ok(_) => {
                log::info!("can be found over Bluetooth{}", if host.1 { ", eagerly" } else { "" });
                Ok(new)
            }
            Err(e) => {
                Self::forget(bus, &new).await;
                Err(e)
            }
        }
    }

    async fn forget(bus: &Connection, old: &Advertised) {
        _ = bus.object_server().remove::<Ad, _>(&*old.path).await;
    }

    fn open(self: &Arc<Self>) -> io::Result<Door> {
        let Some(ways) = &self.ways else { return Err(io::ErrorKind::Unsupported.into()) };
        let (socket, psm) = ways.air.listen()?;
        let (socket, air, calls) = (l2cap::waits(socket)?, ways.air.clone(), self.calls.clone());
        let nudge = self.nudge.clone();
        let task = self.work.spawn(async move {
            loop {
                let Ok(mut ready) = socket.readable().await else { break };
                let line = match ready.try_io(|s| s.get_ref().accept()) {
                    Ok(Ok((line, _))) => Line::new(&*air, line),
                    Ok(Err(e)) => Err(e),
                    Err(_) => continue,
                };
                match line {
                    Ok(line) => _ = calls.send(line).await,
                    // Whoever it was has gone already.
                    Err(e) if e.kind() == io::ErrorKind::ConnectionAborted => {}
                    Err(e) => {
                        log::info!("no more calls over Bluetooth: {e}");
                        break;
                    }
                }
            }
            nudge.notify_one();
        });
        Ok(Door { psm, task })
    }
}
