use std::{collections::HashMap, io::{Read, Write}, time::{Duration, Instant}};
use futures_util::StreamExt;
type R = Result<(), Box<dyn std::error::Error>>;
const KIND: &str = "_seidrprobe._tcp";

pub fn tcp(port: u16, secs: u64) -> R {
    let l = std::net::TcpListener::bind(("::", port))?; println!("tcp: listening on {}", l.local_addr()?); l.set_nonblocking(true)?;
    let t = Instant::now();
    while t.elapsed().as_secs() < secs {
        if let Ok((mut s, who)) = l.accept() { println!("tcp: reached from {who}"); let _ = s.set_read_timeout(Some(Duration::from_secs(1))); let mut b = [0; 64]; let _ = s.read(&mut b); let _ = s.write_all(b"HTTP/1.0 200 OK\r\n\r\nseidrprobe\n"); }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}
pub fn mdns(port: u16, secs: u64, name: &str) -> R {
    use mdns_sd::*;
    let d = ServiceDaemon::new()?; let mon = d.monitor()?;
    let kind = format!("{KIND}.local.");
    if port > 0 { d.register(ServiceInfo::new(&kind, name, &format!("{name}.local."), "", port, &[("id", "probe-1234"), ("v", "6")][..])?.enable_addr_auto())?; }
    let b = d.browse(&kind)?; let t = Instant::now();
    while t.elapsed().as_secs() < secs {
        while let Ok(e) = mon.try_recv() { println!("mdns-sd [{:?}]: {e:?}", t.elapsed()) }
        if let Ok(e) = b.recv_timeout(Duration::from_millis(100)) { match e {
            ServiceEvent::ServiceResolved(r) => println!("mdns-sd [{:?}]: resolved {} at {:?} port {} txt {}", t.elapsed(), r.get_fullname(), r.get_addresses(), r.get_port(), r.get_properties()),
            e => println!("mdns-sd [{:?}]: {e:?}", t.elapsed()) } }
    }
    let _ = d.shutdown()?.recv_timeout(Duration::from_secs(2)); Ok(())
}
use zbus::{proxy, wire::OwnedObjectPath};
#[proxy(interface = "org.freedesktop.Avahi.Server", default_service = "org.freedesktop.Avahi", default_path = "/")]
trait Server {
    fn get_version_string(&self) -> zbus::Result<String>;
    fn get_host_name_fqdn(&self) -> zbus::Result<String>;
    fn entry_group_new(&self) -> zbus::Result<OwnedObjectPath>;
    fn service_browser_new(&self, i: i32, p: i32, t: &str, d: &str, f: u32) -> zbus::Result<OwnedObjectPath>;
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    fn resolve_service(&self, i: i32, p: i32, n: &str, t: &str, d: &str, ap: i32, f: u32) -> zbus::Result<(i32, i32, String, String, String, String, i32, String, u16, Vec<Vec<u8>>, u32)>;
}
#[proxy(interface = "org.freedesktop.Avahi.EntryGroup", default_service = "org.freedesktop.Avahi")]
trait Group {
    #[allow(clippy::too_many_arguments)]
    fn add_service(&self, i: i32, p: i32, f: u32, n: &str, t: &str, d: &str, h: &str, port: u16, txt: Vec<Vec<u8>>) -> zbus::Result<()>;
    fn commit(&self) -> zbus::Result<()>; fn free(&self) -> zbus::Result<()>;
    fn get_state(&self) -> zbus::Result<i32>;
}
pub async fn avahi(port: u16, secs: u64, name: &str) -> R {
    let c = zbus::Connection::system().await?; let s = ServerProxy::new(&c).await?;
    println!("avahi: {} as {}", s.get_version_string().await?, s.get_host_name_fqdn().await?.len());
    // Signals can beat the reply that names their object, so listen before asking.
    let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).sender("org.freedesktop.Avahi").interface("org.freedesktop.Avahi.ServiceBrowser").build()?;
    let mut sig = zbus::MessageStream::for_match_rule(rule, &c, None).await?;
    let mut group = None;
    if port > 0 { let g = GroupProxy::builder(&c).path(s.entry_group_new().await?).build().await?;
        g.add_service(-1, -1, 0, name, KIND, "", "", port, vec![b"id=probe-1234".to_vec(), b"v=6".to_vec()]).await?; g.commit().await?;
        tokio::time::sleep(Duration::from_millis(1500)).await; println!("avahi: group state {} (2 is established)", g.get_state().await?); group = Some(g) }
    let _b = s.service_browser_new(-1, -1, KIND, "", 0).await?; let t = Instant::now(); let mut seen = HashMap::new();
    while let Ok(Some(Ok(m))) = tokio::time::timeout(Duration::from_secs(secs).saturating_sub(t.elapsed()), sig.next()).await {
        let what = m.header().member().map(|x| x.to_string()).unwrap_or_default();
        if what == "ItemNew" { let (i, p, n, k, d, f): (i32, i32, String, String, String, u32) = m.body().deserialize()?;
            println!("avahi [{:?}]: {n} on interface {i}, protocol {p}, flags {f}", t.elapsed());
            if seen.insert((n.clone(), i, p), ()).is_none() { println!("avahi:   -> {:?}", s.resolve_service(i, p, &n, &k, &d, -1, 0).await.map(|r| (r.7, r.8, r.9.len())).map_err(|e| e.to_string())) }
        } else { println!("avahi [{:?}]: {what}", t.elapsed()) }
    }
    if let Some(g) = group { g.free().await? } Ok(())
}
