use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};
use futures_util::StreamExt;
type R = Result<(), Box<dyn std::error::Error>>;

// Made up for this probe; not Seidr's.
pub const SERVICE: &str = "5ab1e000-7e57-4b0b-8a11-0dd5ea1d0001";

fn err() -> std::io::Error { std::io::Error::last_os_error() }
#[repr(C)] #[derive(Clone, Copy)]
struct L2 { family: u16, psm: u16, addr: [u8; 6], cid: u16, kind: u8 }
fn opt<T>(fd: i32, level: i32, name: i32, v: &T) -> std::io::Result<()> {
    if unsafe { libc::setsockopt(fd, level, name, v as *const T as _, size_of::<T>() as _) } < 0 { Err(err()) } else { Ok(()) }
}
fn get<T: Default>(fd: i32, level: i32, name: i32) -> std::io::Result<T> {
    let mut v = T::default(); let mut n = size_of::<T>() as u32;
    if unsafe { libc::getsockopt(fd, level, name, &mut v as *mut T as _, &mut n) } < 0 { Err(err()) } else { Ok(v) }
}
/// Raw AF_BLUETOOTH: create, security low, bind to PSM 0, listen, read the PSM back. No D-Bus.
pub fn raw_listen(kind: i32) -> std::io::Result<(i32, u16)> {
    unsafe {
        let fd = libc::socket(libc::AF_BLUETOOTH, kind | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK, 0);
        if fd < 0 { let e = err(); println!("raw: socket(AF_BLUETOOTH, type {kind}) failed: {e} (errno {:?})", e.raw_os_error()); return Err(e) }
        opt(fd, 274, 4, &[1u8, 0u8])?; // SOL_BLUETOOTH, BT_SECURITY = low
        let a = L2 { family: libc::AF_BLUETOOTH as u16, psm: 0, addr: [0; 6], cid: 0, kind: 1 };
        if libc::bind(fd, &a as *const L2 as _, size_of::<L2>() as u32) < 0 { println!("raw: bind {}", err()); return Err(err()) }
        if libc::listen(fd, 2) < 0 { println!("raw: listen {}", err()); return Err(err()) }
        let mut got = a; let mut n = size_of::<L2>() as u32;
        if libc::getsockname(fd, &mut got as *mut L2 as _, &mut n) < 0 { return Err(err()) }
        let sec: [u8; 2] = get(fd, 274, 4)?; let mtu: u16 = get(fd, 274, 13)?;
        println!("raw: type {kind} listening, PSM 0x{:x}, security {}, receive MTU {mtu}", u16::from_le(got.psm), sec[0]);
        Ok((fd, u16::from_le(got.psm)))
    }
}
/// Connects to our own adapter: the kernel refuses that before anything goes on the air, so it's safe.
fn raw_connect_self(own: [u8; 6], psm: u16) {
    unsafe {
        let fd = libc::socket(libc::AF_BLUETOOTH, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
        let mut addr = own; addr.reverse();
        let a = L2 { family: libc::AF_BLUETOOTH as u16, psm: psm.to_le(), addr, cid: 0, kind: 1 };
        let any = L2 { psm: 0, addr: [0; 6], ..a };
        println!("raw: client bind -> {}", if libc::bind(fd, &any as *const L2 as _, size_of::<L2>() as u32) < 0 { err().to_string() } else { "ok".into() });
        let r = libc::connect(fd, &a as *const L2 as _, size_of::<L2>() as u32);
        println!("raw: connect to our own address -> {} (no route to yourself is the expected answer)", if r < 0 { err().to_string() } else { "connected?!".into() });
        libc::close(fd);
    }
}

pub fn sockets() -> R { let _ = raw_listen(libc::SOCK_STREAM); let _ = raw_listen(libc::SOCK_SEQPACKET); Ok(()) }

pub async fn with_bluer(advert: u64, scan: u64) -> R {
    use bluer::{adv::Advertisement, l2cap, *};
    let s = Session::new().await?; let a = s.default_adapter().await?;
    println!("bluer: adapter powered {}, discovering {}, adverts free {:?}", a.is_powered().await?, a.is_discovering().await?, a.supported_advertising_instances().await?);
    let l = l2cap::StreamListener::bind(l2cap::SocketAddr::any_le()).await;
    let psm = match &l { Ok(l) => { l.as_ref().set_security(l2cap::Security { level: l2cap::SecurityLevel::Low, key_size: 0 })?; let p = l.as_ref().local_addr()?.psm; println!("bluer: listening, PSM 0x{p:x}"); p } Err(e) => { println!("bluer: listen failed: {e}"); 0 } };
    if let Ok(k) = l2cap::Socket::<l2cap::Stream>::new_stream() {
        k.bind(l2cap::SocketAddr::any_le())?;
        let me = l2cap::SocketAddr::new(a.address().await?, AddressType::LePublic, psm);
        println!("bluer: connect to our own address -> {:?}", k.connect(me).await.map(|_| ()).map_err(|e| e.to_string()));
    }
    if advert > 0 {
        let mut data = vec![1u8, psm as u8]; data.extend([0xAB; 8]);
        let h = a.advertise(Advertisement { advertisement_type: adv::Type::Peripheral, service_data: BTreeMap::from([(SERVICE.parse()?, data)]),
            min_interval: Some(Duration::from_millis(250)), max_interval: Some(Duration::from_millis(300)), ..Default::default() }).await?;
        println!("bluer: advert registered, instances in use {}", a.active_advertising_instances().await?);
        tokio::time::sleep(Duration::from_secs(advert)).await; drop(h);
        tokio::time::sleep(Duration::from_millis(500)).await;
        println!("bluer: advert dropped, instances in use {}", a.active_advertising_instances().await?);
    }
    if scan > 0 {
        a.set_discovery_filter(DiscoveryFilter { transport: DiscoveryTransport::Le, duplicate_data: true, ..Default::default() }).await?;
        let known = a.device_addresses().await?.len(); let (mut heard, mut data, mut kinds) = (0, 0, HashMap::<String, u32>::new());
        { let mut ev = Box::pin(a.discover_devices().await?); let t = Instant::now();
          while let Ok(Some(e)) = tokio::time::timeout(Duration::from_secs(scan).saturating_sub(t.elapsed()), ev.next()).await {
            if let AdapterEvent::DeviceAdded(d) = e { heard += 1; let d = a.device(d)?;
                if d.service_data().await.ok().flatten().is_some_and(|m| !m.is_empty()) { data += 1 }
                *kinds.entry(format!("{:?}", d.address_type().await)).or_default() += 1 } } }
        println!("bluer: scanned {scan} s: {heard} devices ({known} known before), {data} with service data, address kinds {kinds:?}");
        tokio::time::sleep(Duration::from_millis(500)).await; println!("bluer: discovering after: {}", a.is_discovering().await?);
    }
    Ok(())
}

use zbus::{interface, proxy, wire::{ObjectPath, OwnedObjectPath, OwnedVariant, Variant}};
struct Ad(Vec<u8>);
#[interface(name = "org.bluez.LEAdvertisement1")]
impl Ad {
    #[zbus(property, name = "Type")] fn kind(&self) -> &str { "peripheral" }
    #[zbus(property)] fn service_data(&self) -> HashMap<String, Variant<'_>> { HashMap::from([(SERVICE.into(), Variant::from(self.0.clone()))]) }
    #[zbus(property)] fn min_interval(&self) -> u32 { 250 }
    #[zbus(property)] fn max_interval(&self) -> u32 { 300 }
    fn release(&self) { println!("zbus: BlueZ released the advert") }
}
#[proxy(interface = "org.bluez.LEAdvertisingManager1", default_service = "org.bluez", default_path = "/org/bluez/hci0")]
trait AdMan {
    fn register_advertisement(&self, ad: &ObjectPath<'_>, options: HashMap<&str, Variant<'_>>) -> zbus::Result<()>;
    fn unregister_advertisement(&self, ad: &ObjectPath<'_>) -> zbus::Result<()>;
    #[zbus(property)] fn active_instances(&self) -> zbus::Result<u8>;
}
#[proxy(interface = "org.bluez.Adapter1", default_service = "org.bluez", default_path = "/org/bluez/hci0")]
trait Adapter {
    fn start_discovery(&self) -> zbus::Result<()>;
    fn stop_discovery(&self) -> zbus::Result<()>;
    fn set_discovery_filter(&self, f: HashMap<&str, Variant<'_>>) -> zbus::Result<()>;
    #[zbus(property)] fn address(&self) -> zbus::Result<String>;
    #[zbus(property)] fn powered(&self) -> zbus::Result<bool>;
}
type Ifaces = HashMap<String, HashMap<String, OwnedVariant>>;
#[proxy(interface = "org.freedesktop.DBus.ObjectManager", default_service = "org.bluez", default_path = "/")]
trait Objects { fn get_managed_objects(&self) -> zbus::Result<HashMap<OwnedObjectPath, Ifaces>>; #[zbus(signal)] fn interfaces_added(&self, path: OwnedObjectPath, i: Ifaces) -> zbus::Result<()>; }

pub async fn with_zbus(advert: u64, scan: u64) -> R {
    let c = zbus::Connection::system().await?;
    let a = AdapterProxy::new(&c).await?; println!("zbus: adapter powered {}", a.powered().await?);
    let psm = raw_listen(libc::SOCK_STREAM).map(|x| x.1).unwrap_or(0);
    let own: Vec<u8> = a.address().await?.split(':').map(|x| u8::from_str_radix(x, 16).unwrap()).collect();
    if psm > 0 { raw_connect_self(own.try_into().unwrap(), psm) }
    if advert > 0 {
        let p = ObjectPath::try_from("/probe/advert")?; let mut d = vec![1, psm as u8]; d.extend([0xAB; 8]);
        c.object_server().at(&p, Ad(d)).await?;
        let m = AdManProxy::builder(&c).cache_properties(zbus::proxy::CacheProperties::No).build().await?;
        m.register_advertisement(&p, HashMap::new()).await?; println!("zbus: advert registered, instances in use {}", m.active_instances().await?);
        tokio::time::sleep(Duration::from_secs(advert)).await;
        m.unregister_advertisement(&p).await?; println!("zbus: advert dropped, instances in use {}", m.active_instances().await?);
    }
    if scan > 0 {
        let o = ObjectsProxy::new(&c).await?; let mut added = o.receive_interfaces_added().await?;
        a.set_discovery_filter(HashMap::from([("Transport", Variant::from("le")), ("DuplicateData", Variant::from(true))])).await?;
        a.start_discovery().await?; let t = Instant::now(); let (mut n, mut data) = (0, 0);
        while let Ok(Some(e)) = tokio::time::timeout(Duration::from_secs(scan).saturating_sub(t.elapsed()), added.next()).await {
            if let Some(d) = e.args()?.i.get("org.bluez.Device1") { n += 1; if d.contains_key("ServiceData") { data += 1 } } }
        a.stop_discovery().await?; println!("zbus: scanned {scan} s: {n} new devices, {data} with service data");
    }
    Ok(())
}
