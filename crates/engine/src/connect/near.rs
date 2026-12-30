//! Being found and finding others: mDNS, with `mdns-sd`. It runs beside Avahi, needs no permission, and notices by itself
//! when the network changes. What an advert says, and what one that's heard means, is `core::connect::discovery`'s.

use std::net::IpAddr;
use std::sync::Mutex;
use std::time::Duration;

use mdns_sd::{IfKind, IfPredicate, Receiver, ScopedIp, ServiceDaemon, ServiceEvent, ServiceInfo};
use seidr_core::connect::discovery::{CALL_BACK_SERVICE, CAST_SERVICE, Found, SERVICE, call_back_txt, instance};
use tokio::time::Instant;

use crate::lock;

/// A goodbye is said twice, the second time a moment later: it would take a new advert back.
const GOODBYE: Duration = Duration::from_millis(300);
/// Networks only this computer is on: containers' and virtual machines'.
const INSIDE: [&str; 5] = ["veth", "br-", "docker", "podman", "virbr"];

/// Whether that's all the interface `name` leads to.
pub(crate) fn is_inside(name: &str) -> bool {
    INSIDE.iter().any(|start| name.starts_with(start))
}

fn kind() -> String {
    format!("{SERVICE}.local.")
}

fn cast() -> String {
    format!("{CAST_SERVICE}.local.")
}

fn requests() -> String {
    format!("{CALL_BACK_SERVICE}.local.")
}

#[derive(Default)]
pub(super) struct State {
    daemon: Option<ServiceDaemon>,
    /// The advert that's up, by its full name.
    up: Option<String>,
    down: Option<Instant>,
    /// Seiðr's closing: nothing's said or heard any more.
    pub(super) over: bool,
    /// Hears its requests, in place of the network.
    #[cfg(test)]
    pub(super) hears: Option<Box<dyn Fn(Found) + Send>>,
}

#[derive(Default)]
pub(super) struct Near(pub(super) Mutex<State>);

/// A request for a call back that's up. Dropped, it's taken down.
pub(super) struct Asks(Option<(ServiceDaemon, String)>);

impl Drop for Asks {
    fn drop(&mut self) {
        if let Some((daemon, name)) = &self.0 {
            _ = daemon.unregister(name);
        }
    }
}

/// Which network each address that only works on one is on.
pub(super) type Scopes = Vec<(IpAddr, u32)>;

/// What's become of a device's advert.
pub(super) enum Heard {
    Is(String, Found, Scopes),
    Gone(String),
}

/// In lower case, which is the same name to everybody else. `mdns-sd` 0.23.1 looks its own up by that, so with a capital
/// it's announced only once, and one that had to become "… (2)" (the last run's was still there) isn't answered for: it's
/// gone from everybody's list 2 minutes later.
fn advert(id: &str, port: u16, txt: &[(&'static str, String)]) -> mdns_sd::Result<ServiceInfo> {
    // Its host needs a name of its own, whatever the computer's called.
    let host = format!("seidr-{id}.local.").to_lowercase();
    ServiceInfo::new(&kind(), &instance(id).to_lowercase(), &host, "", port, txt).map(ServiceInfo::enable_addr_auto)
}

impl Near {
    /// Started when it's first needed. None if it can't be, which is tried again next time.
    fn daemon(&self) -> Option<ServiceDaemon> {
        let mut state = lock(&self.0);
        if state.over {
            return None;
        }
        if state.daemon.is_none() {
            let started = ServiceDaemon::new().and_then(|d| {
                let inside = IfPredicate::new(|i| is_inside(&i.name));
                d.disable_interface(IfKind::Predicate(inside))?;
                d.disable_interface(vec![IfKind::LoopbackV4, IfKind::LoopbackV6])?;
                Ok(d)
            });
            state.daemon = started.inspect_err(|e| log::warn!("can't be found nearby, or find anyone: {e}")).ok();
        }
        state.daemon.clone()
    }

    /// Puts the advert up, or changes what it says.
    pub async fn advertise(&self, id: &str, port: u16, txt: &[(&'static str, String)]) {
        let Some(daemon) = self.daemon() else { return };
        let down = lock(&self.0).down.take();
        if let Some(down) = down {
            tokio::time::sleep_until(down + GOODBYE).await;
        }
        let up = advert(id, port, txt).and_then(|info| {
            let name = info.get_fullname().to_owned();
            daemon.register(info).map(|()| name)
        });
        match up {
            Ok(name) => lock(&self.0).up = Some(name),
            Err(e) => log::warn!("can't be found nearby: {e}"),
        }
    }

    /// Asks the device `to` to call `port` here.
    pub fn ask(&self, to: &str, request: &str, port: u16) -> std::io::Result<Asks> {
        #[cfg(test)]
        if let Some(hears) = &lock(&self.0).hears {
            let txt = call_back_txt(to, request).into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
            hears(Found { txt, addresses: vec![std::net::Ipv4Addr::LOCALHOST.into()], port });
            return Ok(Asks(None));
        }
        let daemon = self.running().ok_or_else(|| std::io::Error::other("nothing can be said on the network"))?;
        let host = format!("seidr-call-{request}.local.");
        let up = ServiceInfo::new(&requests(), request, &host, "", port, &call_back_txt(to, request)[..])
            .map(ServiceInfo::enable_addr_auto)
            .and_then(|info| {
                let name = info.get_fullname().to_owned();
                daemon.register(info).map(|()| name)
            });
        up.map(|name| Asks(Some((daemon, name)))).map_err(std::io::Error::other)
    }

    /// If it's been started: it never is where only this computer's to hear of it.
    fn running(&self) -> Option<ServiceDaemon> {
        lock(&self.0).daemon.clone()
    }

    /// Everybody's requests for a call back.
    pub fn requests(&self) -> Option<Receiver<ServiceEvent>> {
        let heard = self.daemon()?.browse(&requests());
        heard.inspect_err(|e| log::warn!("can't hear who can't call: {e}")).ok()
    }

    pub fn no_more_requests(&self) {
        if let Some(daemon) = self.running() {
            _ = daemon.stop_browse(&requests());
        }
    }

    /// Whether anything can be said or heard on the network at all.
    pub fn works(&self) -> bool {
        self.daemon().is_some()
    }

    pub fn withdraw(&self) {
        let mut state = lock(&self.0);
        if let (Some(daemon), Some(up)) = (&state.daemon, &state.up) {
            // Nobody waits to hear how it went.
            _ = daemon.unregister(up);
            state.down = Some(Instant::now());
            state.up = None;
        }
    }

    /// Other Seiðrs, and Cast devices.
    pub fn browse(&self) -> Option<[Receiver<ServiceEvent>; 2]> {
        let daemon = self.daemon()?;
        let look = |kind: String| daemon.browse(&kind).inspect_err(|e| log::warn!("can't look for devices: {e}")).ok();
        Some([look(kind())?, look(cast())?])
    }

    pub fn stop_browsing(&self) {
        if let Some(daemon) = &lock(&self.0).daemon {
            _ = daemon.stop_browse(&kind());
            _ = daemon.stop_browse(&cast());
        }
    }

    /// The last thing it does: a goodbye, or this device would stay in others' lists for minutes. Waits until it's said, as
    /// the program's about to end.
    pub fn finish(&self) {
        let daemon = {
            let mut state = lock(&self.0);
            state.over = true;
            state.daemon.take()
        };
        if let Some(Ok(done)) = daemon.map(|d| d.shutdown()) {
            _ = done.recv_timeout(GOODBYE);
        }
    }
}

pub(super) fn read(event: ServiceEvent) -> Option<Heard> {
    match event {
        ServiceEvent::ServiceResolved(s) => {
            let txt = s.txt_properties.iter().map(|p| {
                let value = String::from_utf8_lossy(p.val().unwrap_or_default()).into_owned();
                (p.key().to_owned(), value)
            });
            let mut addresses: Vec<_> = s.addresses.iter().map(ScopedIp::to_ip_addr).collect();
            addresses.sort_unstable();
            let scope = |a: &ScopedIp| match a {
                ScopedIp::V6(a) if a.addr().is_unicast_link_local() => {
                    Some((IpAddr::V6(*a.addr()), a.scope_id().index))
                }
                _ => None,
            };
            let scopes = s.addresses.iter().filter_map(scope).collect();
            Some(Heard::Is(s.fullname.clone(), Found { txt: txt.collect(), addresses, port: s.port }, scopes))
        }
        ServiceEvent::ServiceRemoved(_, name) => Some(Heard::Gone(name)),
        _ => None,
    }
}

/// Only what it says, where it's been found.
pub(super) fn found(event: &ServiceEvent) -> Option<Found> {
    if let Some(Heard::Is(_, found, _)) = read(event.clone()) { Some(found) } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    // CON-007. See `advert`.
    #[test]
    fn its_name_has_no_capitals() {
        let info = advert("50771DED-ab", 5000, &[("id", "50771DED-ab".into())]).unwrap();
        assert_eq!(info.get_fullname(), "seiðr 50771ded._seidr._tcp.local.");
        assert_eq!(info.get_hostname(), "seidr-50771ded-ab.local.");
        assert_eq!(info.get_property_val_str("id"), Some("50771DED-ab"), "what they go by");
    }
}
