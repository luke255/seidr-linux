//! Addresses told from names.

use std::net::{IpAddr, Ipv6Addr};

/// `s` if it's an address: IPv4, or IPv6 with or without a zone (`fe80::1%wlan0`). Anything else is None, so what a
/// stranger says is an address can never cause a DNS lookup.
pub fn literal(s: &str) -> Option<(IpAddr, Option<&str>)> {
    match s.split_once('%') {
        Some((ip, zone)) => {
            let named =
                !zone.is_empty() && zone.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
            ip.parse::<Ipv6Addr>().ok().filter(|_| named).map(|ip| (ip.into(), Some(zone)))
        }
        None => s.parse().ok().map(|ip| (ip, None)),
    }
}

/// This computer: `host` as a server's address has it. It's there whatever the network's doing.
pub fn is_this_computer(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost") || literal(host).is_some_and(|(ip, _)| ip.to_canonical().is_loopback())
}

/// This computer, the network it's on, or a tailnet (100.64/10): where plain http is nobody else's to read.
pub fn is_private(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_unspecified()
                || (a == 100 && b >> 6 == 1)
        }
        IpAddr::V6(ip) => {
            // The last is what fc00::/7 replaced.
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_unicast_link_local()
                || ip.is_unique_local()
                || ip.segments()[0] & 0xffc0 == 0xfec0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Android's OlderAndroidTest.
    #[test]
    fn tells_addresses_from_names() {
        for s in ["192.168.1.20", "10.0.0.255", "::1", "fe80::1%wlan0", "fd00:1:2::3"] {
            assert!(literal(s).is_some(), "{s}");
        }
        for s in ["", "nas.local", "256.1.1.1", "1.2.3", "1.2.3.4.5", "evil.com:80", "10.0.0.1 ", "dead.beef"] {
            assert!(literal(s).is_none(), "{s}");
        }
    }

    #[test]
    fn odd_zones_are_refused() {
        assert_eq!(literal("fe80::1%enp0s31f6").and_then(|(_, z)| z), Some("enp0s31f6"));
        for s in ["fe80::1%", "fe80::1%a b", "fe80::1%a/b", "1.2.3.4%eth0", "%eth0"] {
            assert!(literal(s).is_none(), "{s}");
        }
    }

    #[test]
    fn this_computer() {
        for h in ["localhost", "LOCALHOST", "127.0.0.1", "127.1.2.3", "[::1]", "::ffff:127.0.0.1"] {
            assert!(is_this_computer(h), "{h}");
        }
        for h in ["nas.local", "10.0.0.1", "localhost.example", ""] {
            assert!(!is_this_computer(h), "{h}");
        }
    }

    // Android's PlainHttpTest, and a few more.
    #[test]
    fn home_and_tailnet_addresses_are_private() {
        let private = |s: &str| is_private(s.parse().expect("an address"));
        let home = "10.1.2.3 192.168.1.20 172.16.4.1 172.31.0.1 127.0.0.1 169.254.3.3 100.64.0.1 100.101.2.3 100.127.255.254 \
                    0.0.0.0 fd7a:115c:a1e0::1 fe80::1 fec0::1 ::1 :: ::ffff:192.168.1.20";
        for ip in home.split_whitespace() {
            assert!(private(ip), "{ip}");
        }
        let internet = "8.8.8.8 100.63.255.255 100.128.0.1 172.32.0.1 2001:4860:4860::8888 ::ffff:8.8.8.8";
        for ip in internet.split_whitespace() {
            assert!(!private(ip), "{ip}");
        }
    }
}
