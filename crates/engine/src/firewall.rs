//! This computer's firewall: which one it is, and letting other devices in through it. What's to be opened and typed is
//! `core::firewall`'s.
//!
//! Only firewalld can be asked, on D-Bus, and it has whoever's here give a password for any change. Of the rest nothing can
//! be known from inside the Flatpak, so they're guessed from the system's name, and people do it themselves.

use std::fmt;
use std::net::IpAddr;

use seidr_core::firewall::{Kind, guess, ports, steps, written};
pub use seidr_core::firewall::{MDNS_PORT, Steps};
use zbus::proxy::MethodFlags;
use zbus::{Connection, OwnedObjectPath, Proxy};

const NAME: &str = "org.fedoraproject.FirewallD1";
const PATH: &str = "/org/fedoraproject/FirewallD1";
const ZONE: &str = "org.fedoraproject.FirewallD1.zone";
const CONFIG: &str = "org.fedoraproject.FirewallD1.config";
const CONFIG_PATH: &str = "/org/fedoraproject/FirewallD1/config";
const CONFIG_ZONE: &str = "org.fedoraproject.FirewallD1.config.zone";
/// The system's, which a Flatpak sees here.
const RELEASES: [&str; 2] = ["/run/host/os-release", "/etc/os-release"];

/// What was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Firewall {
    pub kind: Kind,
    /// It said so itself, and [`Firewall::allow`] can change it. Otherwise it's a guess.
    pub sure: bool,
    zone: Option<String>,
    network: Option<String>,
    /// The port somebody chose for other devices.
    chosen: Option<u16>,
}

/// Why nothing was changed.
#[derive(Debug, PartialEq, Eq)]
pub enum No {
    /// They closed the password box, or may not.
    Refused,
    Failed(String),
}

impl fmt::Display for No {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if let No::Failed(why) = self { why } else { "not allowed" })
    }
}

impl From<zbus::Error> for No {
    fn from(e: zbus::Error) -> No {
        let refused = |name: &str| name.ends_with(".NotAuthorizedException") || name.ends_with(".AccessDenied");
        match &e {
            zbus::Error::MethodError(name, ..) if refused(name.as_str()) => No::Refused,
            // `CODE: what's wrong`, in English.
            zbus::Error::MethodError(_, Some(why), _) => No::Failed(why.clone()),
            _ => No::Failed(e.to_string()),
        }
    }
}

impl Firewall {
    /// Looks. `chosen`: `connect.fixed_port()`.
    pub async fn look(chosen: Option<u16>) -> Firewall {
        match Connection::system().await {
            Ok(bus) => Firewall::look_on(&bus, chosen).await,
            Err(e) => {
                log::info!("the firewall can't be asked for: {e}");
                Firewall::guessed(chosen)
            }
        }
    }

    pub(crate) async fn look_on(bus: &Connection, chosen: Option<u16>) -> Firewall {
        let mut found = Firewall::guessed(chosen);
        match zone(bus).await {
            Ok(zone) => (found.kind, found.sure, found.zone) = (Kind::Firewalld, true, Some(zone)),
            Err(e) => log::info!("no firewalld here: {e}"),
        }
        found
    }

    fn guessed(chosen: Option<u16>) -> Firewall {
        let release = RELEASES.iter().find_map(|path| std::fs::read_to_string(path).ok()).unwrap_or_default();
        Firewall { kind: guess(&release), sure: false, zone: None, network: here().map(|(_, network)| network), chosen }
    }

    /// The TCP ports that have to be open, as people read them.
    pub fn ports(&self) -> String {
        ports(self.chosen).iter().map(|p| written(p, '-')).collect::<Vec<_>>().join(", ")
    }

    /// What to do by hand with a firewall of this `kind`.
    pub fn steps(&self, kind: Kind) -> Option<Steps> {
        steps(kind, &ports(self.chosen), self.zone.as_deref(), self.network.as_deref())
    }

    /// Opens them, now and for good. The system asks for a password, however long that takes.
    pub async fn allow(&self) -> Result<(), No> {
        let bus = Connection::system().await?;
        self.allow_on(&bus).await
    }

    pub(crate) async fn allow_on(&self, bus: &Connection) -> Result<(), No> {
        let zone = self.zone.as_deref().ok_or_else(|| No::Failed("no firewalld".into()))?;
        let config = Proxy::new(bus, NAME, CONFIG_PATH, CONFIG).await?;
        let kept: OwnedObjectPath = config.call("getZoneByName", &zone).await?;
        let kept = Proxy::new(bus, NAME, kept, CONFIG_ZONE).await?;
        let now = Proxy::new(bus, NAME, PATH, ZONE).await?;
        for range in ports(self.chosen) {
            let port = written(&range, '-');
            change::<(), _>(&kept, "addPort", &(&port, "tcp")).await?;
            change::<String, _>(&now, "addPort", &(zone, &port, "tcp", 0i32)).await?;
        }
        change::<(), _>(&kept, "addService", &"mdns").await?;
        change::<String, _>(&now, "addService", &(zone, "mdns", 0i32)).await
    }
}

/// Whoever's here may be asked for a password.
async fn change<R, B>(to: &Proxy<'_>, what: &'static str, with: &B) -> Result<(), No>
where
    R: for<'d> zbus::wire::DynamicDeserialize<'d>,
    B: serde::Serialize + zbus::DynamicType,
{
    match to.call_with_flags::<_, _, R>(what, MethodFlags::ALLOW_INTERACTIVE_AUTH, with).await.map_err(No::from) {
        // It being open already is as good.
        Err(No::Failed(why)) if why.starts_with("ALREADY_ENABLED") => Ok(()),
        r => r.map(drop),
    }
}

/// firewalld's zone for the network this computer's on.
async fn zone(bus: &Connection) -> zbus::Result<String> {
    let of = Proxy::new(bus, NAME, PATH, ZONE).await?;
    if let Some((interface, _)) = here()
        && let Ok(zone) = of.call::<_, _, String>("getZoneOfInterface", &interface).await
        && !zone.is_empty()
    {
        return Ok(zone);
    }
    Proxy::new(bus, NAME, PATH, NAME).await?.call("getDefaultZone", &()).await
}

/// The interface of the network at home, and that network, `10.0.0.0/24`.
fn here() -> Option<(String, String)> {
    let all = if_addrs::get_if_addrs().unwrap_or_default();
    all.into_iter().filter(|i| !crate::connect::near::is_inside(&i.name)).find_map(|i| match i.addr {
        if_addrs::IfAddr::V4(v4) if v4.ip.is_private() => {
            let network = IpAddr::V4(v4.ip & v4.netmask);
            Some((i.name, format!("{network}/{}", u32::from(v4.netmask).leading_ones())))
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use zbus::interface;

    use super::*;
    use crate::bluetooth::testing::a_bus;
    use crate::lock;

    /// firewalld, by the names and types a real one (2.x, in a container) took and gave.
    #[derive(Clone, Default)]
    struct Pretend {
        done: Arc<Mutex<Vec<String>>>,
        refuses: Arc<Mutex<bool>>,
    }

    #[derive(Debug, zbus::DBusError)]
    #[zbus(prefix = "org.fedoraproject.FirewallD1")]
    enum Wrong {
        Exception(String),
        NotAuthorizedException(String),
    }

    impl Pretend {
        fn takes(&self, what: String) -> Result<(), Wrong> {
            if *lock(&self.refuses) {
                return Err(Wrong::NotAuthorizedException("Not Authorized".into()));
            }
            let mut done = lock(&self.done);
            if done.contains(&what) {
                return Err(Wrong::Exception(format!("ALREADY_ENABLED: {what}")));
            }
            done.push(what);
            Ok(())
        }
    }

    struct Main;
    #[interface(name = "org.fedoraproject.FirewallD1")]
    impl Main {
        #[zbus(name = "getDefaultZone")]
        fn default_zone(&self) -> &str {
            "public"
        }
    }

    struct Zones(Pretend);
    #[interface(name = "org.fedoraproject.FirewallD1.zone")]
    impl Zones {
        /// Only those it was told of; of others, nothing.
        #[zbus(name = "getZoneOfInterface")]
        fn of_interface(&self, _name: &str) -> &str {
            ""
        }
        #[zbus(name = "addPort")]
        fn add_port(&self, zone: String, port: &str, protocol: &str, _timeout: i32) -> Result<String, Wrong> {
            self.0.takes(format!("now {zone} {port}/{protocol}")).map(|()| zone)
        }
        #[zbus(name = "addService")]
        fn add_service(&self, zone: String, service: &str, _timeout: i32) -> Result<String, Wrong> {
            self.0.takes(format!("now {zone} {service}")).map(|()| zone)
        }
    }

    struct Config;
    #[interface(name = "org.fedoraproject.FirewallD1.config")]
    impl Config {
        #[zbus(name = "getZoneByName")]
        fn by_name(&self, zone: &str) -> OwnedObjectPath {
            assert_eq!(zone, "public");
            OwnedObjectPath::try_from(format!("{CONFIG_PATH}/zone/7")).expect("a path")
        }
    }

    struct Kept(Pretend);
    #[interface(name = "org.fedoraproject.FirewallD1.config.zone")]
    impl Kept {
        #[zbus(name = "addPort")]
        fn add_port(&self, port: &str, protocol: &str) -> Result<(), Wrong> {
            self.0.takes(format!("kept {port}/{protocol}"))
        }
        #[zbus(name = "addService")]
        fn add_service(&self, service: &str) -> Result<(), Wrong> {
            self.0.takes(format!("kept {service}"))
        }
    }

    #[tokio::test]
    async fn firewalld_is_asked_and_told() {
        let bus = a_bus();
        let (here, there) = (bus.connect().await, bus.connect().await);
        assert!(!Firewall::look_on(&here, None).await.sure, "there's none yet");

        let it = Pretend::default();
        let at = there.object_server();
        at.at(PATH, Main).await.expect("up");
        at.at(PATH, Zones(it.clone())).await.expect("up");
        at.at(CONFIG_PATH, Config).await.expect("up");
        at.at(format!("{CONFIG_PATH}/zone/7"), Kept(it.clone())).await.expect("up");
        there.request_name(NAME).await.expect("its name");

        let found = Firewall::look_on(&here, Some(4000)).await;
        assert_eq!((found.kind, found.sure, found.zone.as_deref()), (Kind::Firewalld, true, Some("public")));
        *lock(&it.refuses) = true;
        assert_eq!(found.allow_on(&here).await, Err(No::Refused));
        *lock(&it.refuses) = false;
        found.allow_on(&here).await.expect("done");
        let all = [
            "kept 4000/tcp",
            "now public 4000/tcp",
            "kept 17318-17319/tcp",
            "now public 17318-17319/tcp",
            "kept mdns",
            "now public mdns",
        ];
        assert_eq!(*lock(&it.done), all);
        assert_eq!(found.allow_on(&here).await, Ok(()), "it's open already");
    }
}
