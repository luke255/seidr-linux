//! Finding each other: the mDNS service a device advertises, and what one that's found counts as.

use std::net::IpAddr;

use super::keys::OwnKeys;
use super::message::{PHONE, Peer, SPEAKER, SPEAKER_GROUP, TV};
use super::text::{cut, is_blank, trim};

pub const SERVICE: &str = "_seidr._tcp";
pub const CAST_SERVICE: &str = "_googlecast._tcp";
/// A Cast device's own port; a speaker group has another.
pub const CAST_PORT: u16 = 8009;

/// A device that couldn't call another asks it to call back, by advertising this for a moment. It's a service of its own,
/// so that those from before it list nobody twice.
pub const CALL_BACK_SERVICE: &str = "_seidr-call._tcp";
/// How long the name of a request is: 16 bytes, in hexadecimal.
const NAMED: usize = 32;

/// What a request for a call back says: whom it's for, and its own name. The port to call is its service's.
pub fn call_back_txt(to: &str, request: &str) -> Vec<(&'static str, String)> {
    vec![("to", to.into()), ("c", request.into())]
}

/// What a call back starts with, before the handshake, so nobody else's call is taken for it. It's no secret: who's there
/// is for the handshake to show.
pub fn call_back_preface(request: &str) -> Vec<u8> {
    format!("SLCB{request}").into_bytes()
}

/// A request for a call back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallBack {
    pub request: String,
    pub addresses: Vec<IpAddr>,
    pub port: u16,
}

/// Whether it's an address on a network of one's own. An advert may say anything, and mustn't send a call out into the world.
fn is_near(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || matches!(ip.octets(), [100, 64..=127, ..]),
        IpAddr::V6(ip) => ip.is_unique_local(),
    }
}

/// The instance name: `Seiðr ` and the start of the device's id.
pub fn instance(device_id: &str) -> String {
    format!("Seiðr {}", cut(device_id, 8))
}

/// How this device is, for [`txt`].
#[derive(Debug, Clone, Copy)]
pub struct Advert<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub kind: &'a str,
    /// The account's in use, once they're known.
    pub own: Option<&'a OwnKeys>,
    /// The account's that was in use, while this plays for somebody else: whoever it belongs to still finds it.
    pub lent: Option<&'a OwnKeys>,
    pub signed_in: bool,
    /// Anyone may play here.
    pub open: bool,
    /// Nobody's using it: who's listening is up.
    pub welcoming: bool,
    /// Somebody at its lock has forgotten the code. Only said while it's open.
    pub forgot: bool,
}

/// The TXT record, in Android's order.
pub fn txt(d: &Advert<'_>) -> Vec<(&'static str, String)> {
    let mut out = vec![("id", d.id.into()), ("n", cut(trim(d.name), 60)), ("k", d.kind.into())];
    if let Some(own) = d.own.or(d.lent.filter(|_| !d.signed_in)) {
        out.push(("a", own.tag().into()));
    }
    if d.open {
        out.push(("g", "1".into()));
    }
    if d.signed_in && !d.welcoming {
        out.push(("u", "1".into()));
    }
    if d.forgot && d.open {
        out.push(("f", "1".into()));
    }
    out
}

/// A service that was found, whoever's it is. `txt` as it came: the text of a value that isn't UTF-8 is its lossy one.
#[derive(Debug, Clone, Default)]
pub struct Found {
    pub txt: Vec<(String, String)>,
    pub addresses: Vec<IpAddr>,
    pub port: u16,
}

impl Found {
    fn get(&self, key: &str) -> Option<&str> {
        self.txt.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    /// Where to try, in order: the address it gives of itself if it's a numeric one, then IPv4, then the rest.
    fn hosts(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let own = self.get("h").filter(|h| h.parse::<IpAddr>().is_ok()).map(str::to_owned);
        let (four, six): (Vec<&IpAddr>, Vec<&IpAddr>) = self.addresses.iter().partition(|a| a.is_ipv4());
        for h in own.into_iter().chain(four.into_iter().chain(six).map(IpAddr::to_string)) {
            if !out.contains(&h) {
                out.push(h);
            }
        }
        out
    }

    /// Any Seiðr but this one, for joining a queue or calling its device. Its name may be blank.
    pub fn nearby(&self, own_id: &str) -> Option<Peer> {
        let (id, hosts) = (self.get("id")?, self.hosts());
        (id != own_id && !hosts.is_empty() && self.port > 0).then(|| Peer {
            id: id.into(),
            name: self.get("n").unwrap_or_default().into(),
            hosts,
            port: self.port.into(),
            kind: self.get("k").unwrap_or(PHONE).into(),
            guest: false,
            cast: false,
            in_use: false,
            old: false,
            forgot: false,
        })
    }

    /// One to play on: mine by its tag (call it with the account's handshake, even if it takes guests too), one that takes
    /// guests, or one of mine that's too old to call. `own`: this account's tag, None while it isn't known. Judge every one
    /// again when the account changes. A name that's blank comes back empty: show "Seiðr device".
    pub fn device(&self, own_id: &str, own: Option<&str>, old: &str) -> Option<Peer> {
        let a = self.get("a");
        let mine = a.is_some() && a == own;
        let guest = !mine && self.get("g") == Some("1");
        if !mine && !guest && a != Some(old) {
            return None;
        }
        let mut p = self.nearby(own_id)?;
        if is_blank(&p.name) {
            p.name.clear();
        }
        p.guest = guest;
        p.old = !mine && !guest;
        p.in_use = self.get("u") == Some("1");
        p.forgot = self.get("f") == Some("1");
        Some(p)
    }

    /// Whether it calls back when it's asked to, by [`CALL_BACK_SERVICE`].
    pub fn calls_back(&self) -> bool {
        self.get("b") == Some("1")
    }

    /// What it asks of the device `own_id`, if it's a request for a call back. None without an address too: that may come
    /// a moment after the rest. `alone`: only this computer's own addresses count, rather than those near it.
    pub fn call_back(&self, own_id: &str, alone: bool) -> Option<CallBack> {
        let request = self.get("c").filter(|c| c.len() == NAMED && c.bytes().all(|b| b.is_ascii_hexdigit()))?;
        let near = |ip: &&IpAddr| if alone { ip.is_loopback() } else { is_near(ip) };
        let addresses: Vec<IpAddr> = self.addresses.iter().filter(near).take(4).copied().collect();
        // Below are the services of a whole computer, which no request comes from.
        (self.get("to") == Some(own_id) && !addresses.is_empty() && self.port >= 1024).then(|| CallBack {
            request: request.into(),
            addresses,
            port: self.port,
        })
    }

    /// A Cast device.
    pub fn cast(&self) -> Option<Peer> {
        let (id, name, hosts) = (self.get("id")?, trim(self.get("fn")?), self.hosts_of_cast());
        let capabilities = self.get("ca").and_then(|c| c.parse::<i32>().ok()).unwrap_or_default();
        (!name.is_empty() && !hosts.is_empty() && self.port > 0)
            .then(|| cast_peer(id, name, hosts, self.port, self.get("md"), capabilities))
    }

    fn hosts_of_cast(&self) -> Vec<String> {
        Found { txt: Vec::new(), addresses: self.addresses.clone(), port: self.port }.hosts()
    }
}

/// `capabilities`: its first bit is a screen.
pub fn cast_peer(id: &str, name: &str, hosts: Vec<String>, port: u16, model: Option<&str>, capabilities: i32) -> Peer {
    Peer {
        id: format!("cast:{id}"),
        name: name.into(),
        hosts,
        port: port.into(),
        kind: match model {
            Some("Google Cast Group") => SPEAKER_GROUP,
            _ if capabilities & 1 != 0 => TV,
            _ => SPEAKER,
        }
        .into(),
        guest: false,
        cast: true,
        in_use: false,
        old: false,
        forgot: false,
    }
}

/// Play on's list: each Seiðr once, then the Cast devices that aren't one of them under another name (a TV running Seiðr,
/// or this very computer: `own_addresses`). Each group in the order `by_name` gives; the core has no language to sort in.
pub fn listed(
    seidr: Vec<Peer>,
    cast: Vec<Peer>,
    own_addresses: &[String],
    mut by_name: impl FnMut(&str, &str) -> std::cmp::Ordering,
) -> (Vec<Peer>, Vec<Peer>) {
    let mut devices = once_each(seidr);
    let mut speakers = once_each(cast);
    speakers.retain(|c| {
        c.port != i32::from(CAST_PORT)
            || !c.hosts.iter().any(|h| own_addresses.contains(h) || devices.iter().any(|d| d.hosts.contains(h)))
    });
    devices.sort_by(|a, b| by_name(&a.name, &b.name));
    speakers.sort_by(|a, b| by_name(&a.name, &b.name));
    (devices, speakers)
}

fn once_each(peers: Vec<Peer>) -> Vec<Peer> {
    let mut out: Vec<Peer> = Vec::new();
    for p in peers {
        if !out.iter().any(|o| o.id == p.id) {
            out.push(p);
        }
    }
    out
}
