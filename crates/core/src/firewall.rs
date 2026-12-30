//! This computer's firewall, and what lets others in through it. Seiðr's own devices are called back instead
//! (`connect::discovery`); a Cast device can't be asked to wait for that, so it needs a way in.

use std::ops::RangeInclusive;

/// Where other devices are listened for, unless somebody chose another. Always the same ones, so there's something to open,
/// and below those the system gives out by itself.
pub const CONNECT_PORT: u16 = 17317;
/// Where a Cast device fetches its songs. Two, as moving from one to another has both for a moment.
pub const CAST_PORTS: RangeInclusive<u16> = 17318..=17319;
/// mDNS, by which devices find each other.
pub const MDNS_PORT: u16 = 5353;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Firewalld,
    Ufw,
    NixOs,
    Other,
}

/// The one a system usually has, from its `os-release`.
pub fn guess(os_release: &str) -> Kind {
    let value = |key: &str| {
        let line = os_release.lines().find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('='));
        line.unwrap_or_default().trim_matches(['"', '\'']).to_lowercase()
    };
    let ids = format!("{} {}", value("ID"), value("ID_LIKE"));
    ids.split_whitespace()
        .find_map(|id| match id {
            "nixos" => Some(Kind::NixOs),
            "fedora" | "rhel" | "centos" | "suse" => Some(Kind::Firewalld),
            "ubuntu" | "debian" | "linuxmint" | "pop" | "manjaro" => Some(Kind::Ufw),
            id if id.starts_with("opensuse") => Some(Kind::Firewalld),
            _ => None,
        })
        .unwrap_or(Kind::Other)
}

/// The TCP ports to open, first to last. `connect`: the one somebody chose for other devices.
#[expect(clippy::single_range_in_vec_init, reason = "it's ranges that are listed")]
pub fn ports(connect: Option<u16>) -> Vec<RangeInclusive<u16>> {
    match connect {
        Some(port) if port != CONNECT_PORT && !CAST_PORTS.contains(&port) => vec![port..=port, CAST_PORTS],
        _ => vec![CONNECT_PORT..=*CAST_PORTS.end()],
    }
}

/// Where to listen for Cast devices. If somebody chose one of [`CAST_PORTS`] for other devices, theirs is used in its place.
pub fn cast_ports(connect: Option<u16>) -> impl Iterator<Item = u16> {
    let swapped = connect.filter(|p| CAST_PORTS.contains(p));
    CAST_PORTS.filter(move |p| Some(*p) != swapped).chain(swapped.map(|_| CONNECT_PORT))
}

/// `17317-17319`, or one by itself.
pub fn written(range: &RangeInclusive<u16>, between: char) -> String {
    let (first, last) = (range.start(), range.end());
    if first == last { first.to_string() } else { format!("{first}{between}{last}") }
}

/// What somebody types, or adds to their system's configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Steps {
    pub allow: String,
    /// None: by taking it out again.
    pub undo: Option<String>,
}

/// `zone`: firewalld's, for this network. `network`: the one this computer is on, `10.0.0.0/24`, for those that can keep to it.
/// None for a firewall that isn't known.
pub fn steps(kind: Kind, ports: &[RangeInclusive<u16>], zone: Option<&str>, network: Option<&str>) -> Option<Steps> {
    let list = |between: char, join: &str| ports.iter().map(|p| written(p, between)).collect::<Vec<_>>().join(join);
    match kind {
        Kind::Firewalld => {
            // It's for a terminal: only a name that's nothing else there.
            let plain = |z: &&str| {
                let fits = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
                !z.is_empty() && !z.starts_with('-') && z.chars().all(fits)
            };
            let zone = zone.filter(plain).map(|z| format!(" --zone={z}")).unwrap_or_default();
            let change = |verb: &str| {
                let ports: String = ports.iter().map(|p| format!(" --{verb}-port={}/tcp", written(p, '-'))).collect();
                format!("sudo firewall-cmd --permanent{zone}{ports}")
            };
            // It takes no services along with ports. mDNS may have been let in before Seiðr was, so it stays.
            let mdns = format!("sudo firewall-cmd --permanent{zone} --add-service=mdns");
            let again = "sudo firewall-cmd --reload";
            Some(Steps {
                allow: format!("{} && {mdns} && {again}", change("add")),
                undo: Some(format!("{} && {again}", change("remove"))),
            })
        }
        Kind::Ufw => {
            // It lets mDNS in by itself.
            let rule = format!("allow proto tcp from {} to any port {}", network.unwrap_or("any"), list(':', ","));
            Some(Steps { allow: format!("sudo ufw {rule}"), undo: Some(format!("sudo ufw delete {rule}")) })
        }
        Kind::NixOs => {
            let ranges: Vec<_> =
                ports.iter().map(|p| format!("{{ from = {}; to = {}; }}", p.start(), p.end())).collect();
            let allow = format!(
                "networking.firewall.allowedTCPPortRanges = [ {} ];\nnetworking.firewall.allowedUDPPorts = [ {MDNS_PORT} ];",
                ranges.join(" ")
            );
            Some(Steps { allow, undo: None })
        }
        Kind::Other => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_says_which_it_usually_has() {
        for (text, kind) in [
            ("NAME=NixOS\nID=nixos\n", Kind::NixOs),
            ("ID=fedora\nVERSION_ID=44\n", Kind::Firewalld),
            ("ID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"\n", Kind::Firewalld),
            ("ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\n", Kind::Firewalld),
            ("ID=ubuntu\nID_LIKE=debian\n", Kind::Ufw),
            ("ID=elementary\nID_LIKE='ubuntu debian'\n", Kind::Ufw),
            ("ID=arch\n", Kind::Other),
            ("PRETTY_NAME=\"ID=ubuntu\"\n", Kind::Other),
            ("", Kind::Other),
        ] {
            assert_eq!(guess(text), kind, "{text}");
        }
    }

    #[test]
    fn what_to_type() {
        let steps = |kind, connect| steps(kind, &ports(connect), Some("home"), Some("10.0.0.0/24")).unwrap();
        let s = steps(Kind::Firewalld, None);
        assert_eq!(
            s.allow,
            "sudo firewall-cmd --permanent --zone=home --add-port=17317-17319/tcp && sudo firewall-cmd --permanent --zone=home --add-service=mdns && sudo firewall-cmd --reload"
        );
        assert_eq!(
            s.undo.unwrap(),
            "sudo firewall-cmd --permanent --zone=home --remove-port=17317-17319/tcp && sudo firewall-cmd --reload"
        );
        let s = steps(Kind::Ufw, Some(4000));
        assert_eq!(s.allow, "sudo ufw allow proto tcp from 10.0.0.0/24 to any port 4000,17318:17319");
        assert_eq!(s.undo.unwrap(), "sudo ufw delete allow proto tcp from 10.0.0.0/24 to any port 4000,17318:17319");
        let s = steps(Kind::NixOs, Some(4000));
        assert!(s.allow.starts_with("networking.firewall.allowedTCPPortRanges = [ { from = 4000; to = 4000; } { from = 17318; to = 17319; } ];\n"));
        assert_eq!(s.undo, None);
        assert_eq!(super::steps(Kind::Other, &ports(None), None, None), None);
    }

    #[test]
    fn nothing_but_a_name_is_put_in_a_command() {
        let s = steps(Kind::Firewalld, &ports(None), Some("a; rm -rf ~"), None).unwrap();
        assert!(!s.allow.contains("zone") && !s.allow.contains("rm -rf"));
    }

    #[test]
    fn casting_always_has_two_and_theyre_among_those_opened() {
        let cast = |connect| cast_ports(connect).collect::<Vec<_>>();
        assert_eq!(
            (cast(None), cast(Some(4000)), cast(Some(CONNECT_PORT))),
            (vec![17318, 17319], vec![17318, 17319], vec![17318, 17319])
        );
        assert_eq!((cast(Some(17318)), cast(Some(17319))), (vec![17319, 17317], vec![17318, 17317]));
        for connect in [CONNECT_PORT, 17318, 17319] {
            assert_eq!(ports(Some(connect)), ports(None));
        }
    }
}
