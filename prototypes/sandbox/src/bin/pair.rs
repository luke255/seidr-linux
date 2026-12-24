// Both ends of a Bluetooth queue on one machine with two (virtual) adapters: advert -> scan -> L2CAP channel, no pairing.
use bluer::{adv::Advertisement, l2cap::*, *};
use futures_util::StreamExt;
use std::{collections::BTreeMap, time::{Duration, Instant}};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
type E = Box<dyn std::error::Error + Send + Sync>;
const SERVICE: &str = "5ab1e000-7e57-4b0b-8a11-0dd5ea1d0001";
const N: usize = 100_000;

// bluer's own connect() can say yes too soon: tokio still remembers the socket as writable from before the connect.
async fn bluer_connect(a: &Adapter, to: Address, kind: AddressType, psm: u16) -> std::result::Result<(), E> {
    let s = Socket::<Stream>::new_stream()?; s.bind(SocketAddr::new(a.address().await?, AddressType::LePublic, 0))?;
    let t = Instant::now(); let l = s.connect(SocketAddr::new(to, kind, psm)).await?;
    println!("bluer connect(): said ok after {:?}; really connected: {:?}", t.elapsed(), l.as_ref().send_mtu().map_err(|e| e.to_string()));
    tokio::time::sleep(Duration::from_secs(3)).await; println!("bluer connect(): 3 s later: send MTU {:?}, peer {:?}", l.as_ref().send_mtu().map_err(|e| e.to_string()), l.peer_addr().is_ok()); Ok(())
}
#[repr(C)] struct L2 { family: u16, psm: u16, addr: [u8; 6], cid: u16, kind: u8 }
/// A blocking connect on its own thread with a time limit, then handed to bluer's Stream.
async fn raw_connect(own: Address, to: Address, kind: AddressType, psm: u16) -> std::result::Result<Stream, E> {
    let fd = tokio::task::spawn_blocking(move || unsafe {
        let rev = |a: Address| { let mut x = a.0; x.reverse(); x }; let err = std::io::Error::last_os_error;
        let sa = |a: Address, k: u8, psm: u16| L2 { family: 31, psm: psm.to_le(), addr: rev(a), cid: 0, kind: k }; let n = size_of::<L2>() as u32;
        let fd = libc::socket(31, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0); if fd < 0 { return Err(err()) }
        let tv = libc::timeval { tv_sec: 12, tv_usec: 0 }; libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_SNDTIMEO, &tv as *const _ as _, size_of_val(&tv) as u32);
        let me = sa(own, 1, 0); let peer = sa(to, if kind == AddressType::LeRandom { 2 } else { 1 }, psm);
        if libc::bind(fd, &me as *const _ as _, n) < 0 || libc::connect(fd, &peer as *const _ as _, n) < 0 { let e = err(); libc::close(fd); return Err(e) }
        libc::fcntl(fd, libc::F_SETFL, libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK); Ok(fd) }).await??;
    Ok(unsafe { Stream::from_raw_fd(fd)? })
}
async fn dial(a: &Adapter, to: Address, kind: AddressType, psm: u16) -> std::result::Result<(), E> {
    let t = Instant::now(); let l = raw_connect(a.address().await?, to, kind, psm).await?;
    println!("guest: connected in {:?}, send MTU {} receive MTU {}", t.elapsed(), l.as_ref().send_mtu()?, l.as_ref().recv_mtu()?);
    let (mut r, mut w) = l.into_split(); let out: Vec<u8> = (0..N).map(|i| (i % 251) as u8).collect(); let want = out.clone();
    let t = Instant::now(); let send = tokio::spawn(async move { let r = w.write_all(&out).await; println!("guest: wrote {N} bytes in one call: {r:?}"); w });
    let mut got = vec![0; N]; tokio::time::timeout(Duration::from_secs(30), r.read_exact(&mut got)).await??;
    println!("guest: echo of {N} bytes intact: {} in {:?}", got == want, t.elapsed()); drop(send.await?); Ok(())
}
#[tokio::main]
async fn main() -> std::result::Result<(), E> {
    let s = Session::new().await?; let names = s.adapter_names().await?; println!("adapters {names:?}");
    let (h, g) = (s.adapter("hci0")?, s.adapter("hci1")?); for a in [&h, &g] { a.set_powered(true).await?; }
    let l = StreamListener::bind(SocketAddr::new(h.address().await?, AddressType::LePublic, 0)).await?; let psm = l.as_ref().local_addr()?.psm; println!("host: listening, PSM 0x{psm:x}");
    let mut data = vec![1, psm as u8]; data.extend([0xAB; 8]);
    let _ad = h.advertise(Advertisement { advertisement_type: adv::Type::Peripheral, service_data: BTreeMap::from([(SERVICE.parse()?, data)]), ..Default::default() }).await?;
    tokio::spawn(async move { while let Ok((mut c, who)) = l.accept().await {
        println!("host: accepted {who:?}, security {:?}", c.as_ref().security().map(|s| s.level)); tokio::spawn(async move { let (mut r, mut w) = c.split(); let n = tokio::io::copy(&mut r, &mut w).await; println!("host: other end closed after {n:?}"); }); } });
    for keep_scanning in [false, true] {
        println!("--- dialling with the scan {}", if keep_scanning { "still running" } else { "stopped first" });
        g.set_discovery_filter(DiscoveryFilter { transport: DiscoveryTransport::Le, duplicate_data: true, ..Default::default() }).await?;
        let mut ev = Some(Box::pin(g.discover_devices_with_changes().await?)); let t = Instant::now(); let mut spot = None;
        while let Ok(Some(e)) = tokio::time::timeout(Duration::from_secs(15), ev.as_mut().unwrap().next()).await { if let AdapterEvent::DeviceAdded(d) = e { let d = g.device(d)?;
            if let Some(v) = d.service_data().await?.and_then(|m| m.get(&SERVICE.parse().unwrap()).cloned()) { println!("guest: heard {v:02x?} after {:?}, {:?}", t.elapsed(), d.address_type().await?); spot = Some((d.address(), d.address_type().await?, v[1] as u16)); break } } }
        let Some((a, k, p)) = spot else { println!("guest: heard nobody"); continue }; if !keep_scanning { ev.take(); }
        if !keep_scanning { println!("bluer: {:?}", bluer_connect(&g, a, k, p).await.map_err(|e| e.to_string())); tokio::time::sleep(Duration::from_secs(3)).await }
        println!("dial: {:?}", dial(&g, a, k, p).await.map_err(|e| e.to_string())); tokio::time::sleep(Duration::from_secs(1)).await;
        let d = g.device(a)?; println!("guest: paired {:?}, connected {:?}", d.is_paired().await, d.is_connected().await); drop(ev);
    }
    Ok(())
}
