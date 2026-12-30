//! A BlueZ that isn't one, on a bus of its own, and lines that are ordinary sockets: this computer's Bluetooth is never
//! asked for anything. Those that share a folder are near each other.

use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use socket2::{Domain, SockAddr, Socket, Type};
use zbus::message::Header;
use zbus::{Connection, OwnedObjectPath, OwnedVariant, Variant, interface};

use super::{ADAPTER, ADVERTS, Address, Air, BLUEZ, DEVICE, Interfaces, OBJECTS, Properties, Ways};
use crate::lock;

const HCI: &str = "/org/bluez/hci0";
const TICK: Duration = Duration::from_millis(10);

fn owned<'a>(v: impl Into<Variant<'a>>) -> OwnedVariant {
    v.into().try_into().expect("a value")
}

fn file(dir: &Path, address: &str, of: &str) -> PathBuf {
    dir.join(format!("{}.{of}", address.replace(':', "")))
}

fn text(a: Address) -> String {
    a.bytes.map(|b| format!("{b:02X}")).join(":")
}

struct Sockets {
    dir: PathBuf,
    address: String,
    allowed: bool,
}

impl Air for Sockets {
    fn allowed(&self) -> bool {
        self.allowed
    }

    fn listen(&self) -> io::Result<(Socket, u8)> {
        let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
        for psm in 0x80..=0xffu8 {
            if socket.bind(&SockAddr::unix(file(&self.dir, &self.address, &psm.to_string()))?).is_ok() {
                socket.listen(4)?;
                return Ok((socket, psm));
            }
        }
        Err(io::ErrorKind::AddrInUse.into())
    }

    fn dial(&self, _: Address, to: Address, psm: u8, limit: Duration) -> io::Result<Socket> {
        let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
        socket.set_write_timeout(Some(limit))?;
        socket.connect(&SockAddr::unix(file(&self.dir, &text(to), &psm.to_string()))?)?;
        Ok(socket)
    }

    /// As little as a real one might.
    fn most(&self, _: &Socket) -> usize {
        100
    }
}

/// What was asked for in an advert.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Advert {
    pub data: Vec<u8>,
    /// Milliseconds.
    pub every: u32,
}

#[derive(Default)]
struct Now {
    off: bool,
    /// By whose they are and where.
    adverts: HashMap<(String, String), Advert>,
    /// Who has it look.
    scans: Option<String>,
    filtered: bool,
    /// Those that have been told of since looking was started: an adapter tells once.
    told: HashSet<String>,
    devices: HashSet<String>,
    refuses: bool,
    /// How often it's been told to look or to advertise.
    asked: usize,
}

/// A computer's Bluetooth.
pub struct Pretend {
    dir: PathBuf,
    address: String,
    /// Where BlueZ is to be found.
    bus: String,
    now: Arc<Mutex<Now>>,
    conn: Connection,
    going: tokio::task::JoinHandle<()>,
    daemon: Option<Child>,
}

impl Drop for Pretend {
    fn drop(&mut self) {
        self.going.abort();
        if let Some(d) = &mut self.daemon {
            _ = d.kill();
            _ = d.wait();
        }
    }
}

/// A bus with nothing on it.
fn daemon(dir: &Path) -> (Child, String) {
    let config = dir.join("bus.conf");
    let said = format!(
        "<busconfig><type>custom</type><listen>unix:dir={}</listen><auth>EXTERNAL</auth>\
         <policy context='default'><allow send_destination='*' eavesdrop='true'/><allow eavesdrop='true'/><allow own='*'/>\
         </policy></busconfig>",
        dir.display()
    );
    std::fs::write(&config, said).expect("a config");
    let mut child = Command::new("dbus-daemon")
        .arg(format!("--config-file={}", config.display()))
        .args(["--nofork", "--print-address"])
        .stdout(Stdio::piped())
        .spawn()
        .expect("dbus-daemon");
    let mut address = String::new();
    BufReader::new(child.stdout.take().expect("its output")).read_line(&mut address).expect("an address");
    (child, address.trim().to_owned())
}

/// One for a test, until it's dropped.
#[cfg(test)]
pub(crate) struct Bus {
    address: String,
    daemon: Child,
    _dir: tempfile::TempDir,
}

#[cfg(test)]
pub(crate) fn a_bus() -> Bus {
    let dir = tempfile::tempdir().expect("a folder");
    let (daemon, address) = daemon(dir.path());
    Bus { address, daemon, _dir: dir }
}

#[cfg(test)]
impl Bus {
    pub(crate) async fn connect(&self) -> Connection {
        zbus::connection::Builder::address(self.address.as_str()).build().await.expect("a line to the bus")
    }
}

#[cfg(test)]
impl Drop for Bus {
    fn drop(&mut self) {
        _ = self.daemon.kill();
        _ = self.daemon.wait();
    }
}

/// What the app's to use, near whatever else has `dir`. It's told by the app's own system bus, so never outside a session
/// that has one of its own.
pub fn ways(dir: &Path, address: &str) -> Ways {
    Ways { bus: None, air: Arc::new(Sockets { dir: dir.into(), address: address.into(), allowed: true }) }
}

impl Pretend {
    /// On a bus of its own.
    pub async fn new(dir: &Path, address: &str) -> Pretend {
        let (daemon, bus) = daemon(dir);
        let to = zbus::connection::Builder::address(bus.as_str());
        let mut it = Pretend::on(to, bus.clone(), dir, address).await.expect("a pretend BlueZ");
        it.daemon = Some(daemon);
        it
    }

    /// On this session's system bus, which must be a pretend one too.
    pub async fn on_system(dir: &Path, address: &str) -> zbus::Result<Pretend> {
        Pretend::on(zbus::connection::Builder::system(), String::new(), dir, address).await
    }

    async fn on(to: zbus::connection::Builder<'_>, bus: String, dir: &Path, address: &str) -> zbus::Result<Pretend> {
        let now = Arc::<Mutex<Now>>::default();
        let conn = to
            .serve_at("/", Objects { address: address.into(), now: now.clone() })
            .serve_at(HCI, Hci { now: now.clone() })
            .serve_at(HCI, Adverts { now: now.clone() })
            .name(BLUEZ)
            .build()
            .await?;
        let air = Radio { dir: dir.into(), address: address.into(), now: now.clone(), conn: conn.clone() };
        let going = tokio::spawn(async move {
            loop {
                if let Err(e) = air.tick().await {
                    log::warn!("the pretend BlueZ: {e}");
                }
                tokio::time::sleep(TICK).await;
            }
        });
        Ok(Pretend { dir: dir.into(), address: address.into(), bus, now, conn, going, daemon: None })
    }

    pub fn ways(&self) -> Ways {
        self.ways_if(true)
    }

    /// As in a Flatpak that may talk to BlueZ, and have its sockets if `allowed`.
    pub fn ways_if(&self, allowed: bool) -> Ways {
        let air = Sockets { dir: self.dir.clone(), address: self.address.clone(), allowed };
        Ways { bus: Some(self.bus.clone()), air: Arc::new(air) }
    }

    pub async fn turn(&self, on: bool) {
        let off = !on;
        if std::mem::replace(&mut lock(&self.now).off, off) != off {
            tell_power(&self.conn, on).await.expect("a signal");
        }
        if off {
            // BlueZ keeps none of it.
            let mut now = lock(&self.now);
            (now.adverts, now.scans) = (HashMap::new(), None);
        }
    }

    pub fn adverts(&self) -> Vec<Advert> {
        lock(&self.now).adverts.values().cloned().collect()
    }

    pub fn looks(&self) -> bool {
        lock(&self.now).scans.is_some()
    }

    /// Whether it does nothing it's told to.
    pub fn refuse(&self, all: bool) {
        lock(&self.now).refuses = all;
    }

    /// How often it's been told to look or to advertise, whether it did or not.
    pub fn asked(&self) -> usize {
        lock(&self.now).asked
    }

    /// It's stopped, and started again.
    pub async fn restarts(&self) {
        self.conn.release_name(BLUEZ).await.expect("released");
        *lock(&self.now) = Now::default();
        self.conn.request_name(BLUEZ).await.expect("there again");
    }
}

async fn tell_power(conn: &Connection, on: bool) -> zbus::Result<()> {
    let said = HashMap::from([("Powered", Variant::from(on))]);
    changed(conn, HCI, ADAPTER, said).await
}

async fn changed(conn: &Connection, path: &str, face: &str, said: HashMap<&str, Variant<'_>>) -> zbus::Result<()> {
    let none: Vec<&str> = vec![];
    let to = None::<zbus::names::BusName<'_>>;
    conn.emit_signal(to, path, "org.freedesktop.DBus.Properties", "PropertiesChanged", &(face, said, none)).await
}

struct Radio {
    dir: PathBuf,
    address: String,
    now: Arc<Mutex<Now>>,
    conn: Connection,
}

impl Radio {
    /// BlueZ ends what somebody asked for when they leave the bus, however they went.
    async fn forget_gone(&self) -> zbus::Result<()> {
        let asked: HashSet<String> = {
            let now = lock(&self.now);
            now.adverts.keys().map(|(who, _)| who.clone()).chain(now.scans.clone()).collect()
        };
        let bus = zbus::fdo::DBusProxy::new(&self.conn).await?;
        for who in asked {
            if !bus.name_has_owner(who.as_str().try_into()?).await? {
                let mut now = lock(&self.now);
                now.adverts.retain(|(whose, _), _| *whose != who);
                if now.scans.as_ref() == Some(&who) {
                    now.scans = None;
                    now.devices.clear();
                }
            }
        }
        Ok(())
    }

    /// What it advertises goes in the folder, and what others do is read there.
    async fn tick(&self) -> zbus::Result<()> {
        let power = file(&self.dir, &self.address, "off").exists();
        // Only from outside: a test turns it off itself.
        if power && !lock(&self.now).off {
            {
                let mut now = lock(&self.now);
                (now.off, now.scans) = (true, None);
                now.adverts.clear();
            }
            tell_power(&self.conn, false).await?;
        } else if file(&self.dir, &self.address, "on").exists() && lock(&self.now).off {
            lock(&self.now).off = false;
            tell_power(&self.conn, true).await?;
        }
        self.forget_gone().await?;
        let mine = file(&self.dir, &self.address, "advert");
        let (said, scans) = {
            let now = lock(&self.now);
            (now.adverts.values().next().map(|a| a.data.clone()), now.scans.is_some())
        };
        match said {
            Some(data) => std::fs::write(&mine, data).unwrap_or_default(),
            None => _ = std::fs::remove_file(&mine),
        }
        if !scans {
            return Ok(());
        }
        for f in std::fs::read_dir(&self.dir).into_iter().flatten().flatten().map(|f| f.path()) {
            let Some(who) = f.file_stem().and_then(|s| s.to_str()).map(str::to_owned) else { continue };
            if f.extension().is_none_or(|e| e != "advert") || f == mine {
                continue;
            }
            let Some(data) = std::fs::read(&f).ok().filter(|d| !d.is_empty()) else { continue };
            let known = {
                let mut now = lock(&self.now);
                if !now.told.insert(who.clone()) {
                    continue;
                }
                !now.devices.insert(who.clone())
            };
            let who: Vec<&str> = (0..6).filter_map(|i| who.get(i * 2..i * 2 + 2)).collect();
            let path = format!("{HCI}/dev_{}", who.join("_"));
            let data = HashMap::from([(seidr_core::share::near::SERVICE.to_owned(), Variant::from(data))]);
            if known {
                changed(&self.conn, &path, DEVICE, HashMap::from([("ServiceData", Variant::from(data))])).await?;
            } else {
                let said: HashMap<&str, HashMap<&str, Variant<'_>>> = HashMap::from([(
                    DEVICE,
                    HashMap::from([
                        ("Address", Variant::from(who.join(":"))),
                        ("AddressType", Variant::from("random")),
                        ("ServiceData", Variant::from(data)),
                    ]),
                )]);
                let to = None::<zbus::names::BusName<'_>>;
                let body = (zbus::ObjectPath::try_from(path)?, said);
                self.conn.emit_signal(to, "/", OBJECTS, "InterfacesAdded", &body).await?;
            }
        }
        Ok(())
    }
}

struct Objects {
    address: String,
    now: Arc<Mutex<Now>>,
}

#[interface(name = "org.freedesktop.DBus.ObjectManager")]
impl Objects {
    fn get_managed_objects(&self) -> HashMap<OwnedObjectPath, Interfaces> {
        let adapter: Properties = HashMap::from([
            ("Address".into(), owned(self.address.as_str())),
            ("AddressType".into(), owned("public")),
            ("Powered".into(), owned(!lock(&self.now).off)),
            ("Roles".into(), owned(vec!["central", "peripheral"])),
        ]);
        let faces = HashMap::from([(ADAPTER.into(), adapter), (ADVERTS.into(), Properties::new())]);
        HashMap::from([(OwnedObjectPath::try_from(HCI).expect("a path"), faces)])
    }
}

struct Hci {
    now: Arc<Mutex<Now>>,
}

fn refused(why: &str) -> zbus::fdo::Error {
    zbus::fdo::Error::Failed(why.into())
}

#[interface(name = "org.bluez.Adapter1")]
impl Hci {
    fn set_discovery_filter(&self, filter: HashMap<String, OwnedVariant>) -> zbus::fdo::Result<()> {
        let le = filter.get("Transport").and_then(|t| <&str>::try_from(t).ok()) == Some("le");
        lock(&self.now).filtered = le && !filter.contains_key("UUIDs");
        Ok(())
    }

    fn start_discovery(&self, #[zbus(header)] header: Header<'_>) -> zbus::fdo::Result<()> {
        let mut now = lock(&self.now);
        now.asked += 1;
        if now.refuses || now.off || now.scans.is_some() || !now.filtered {
            return Err(refused("not now"));
        }
        now.scans = Some(header.sender().ok_or_else(|| refused("nobody"))?.to_string());
        now.told.clear();
        Ok(())
    }

    fn stop_discovery(&self) -> zbus::fdo::Result<()> {
        if lock(&self.now).scans.take().is_some() { Ok(()) } else { Err(refused("not looking")) }
    }
}

struct Adverts {
    now: Arc<Mutex<Now>>,
}

#[interface(name = "org.bluez.LEAdvertisingManager1")]
impl Adverts {
    /// As strict as Android's looking: anything but the service's bytes wouldn't fit.
    async fn register_advertisement(
        &self,
        path: OwnedObjectPath,
        _options: HashMap<String, OwnedVariant>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &Connection,
    ) -> zbus::fdo::Result<()> {
        let from = header.sender().ok_or_else(|| refused("nobody"))?.to_owned();
        let props = Some("org.freedesktop.DBus.Properties");
        let body = &("org.bluez.LEAdvertisement1",);
        let said = bus.call_method(Some(from.clone()), path.as_str(), props, "GetAll", body).await?;
        let said: Properties = said.body().deserialize()?;
        let mut keys: Vec<&str> = said.keys().map(String::as_str).collect();
        keys.sort_unstable();
        let kind = said.get("Type").and_then(|t| <&str>::try_from(t).ok());
        let data = super::ours(&said).filter(|d| d.len() == 10);
        let every = said.get("MinInterval").and_then(|v| u32::try_from(v).ok());
        let mut now = lock(&self.now);
        now.asked += 1;
        match (data, every) {
            (Some(data), Some(every))
                if !now.off
                    && !now.refuses
                    && kind == Some("peripheral")
                    && keys == ["MaxInterval", "MinInterval", "ServiceData", "Type"] =>
            {
                now.adverts.insert((from.to_string(), path.to_string()), Advert { data, every });
                Ok(())
            }
            _ => Err(refused("not one to advertise")),
        }
    }

    fn unregister_advertisement(
        &self,
        path: OwnedObjectPath,
        #[zbus(header)] header: Header<'_>,
    ) -> zbus::fdo::Result<()> {
        let from = header.sender().map(ToString::to_string).unwrap_or_default();
        let had = lock(&self.now).adverts.remove(&(from, path.to_string()));
        had.map(drop).ok_or_else(|| refused("there's none"))
    }
}
