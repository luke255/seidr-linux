//! A pretend Cast device for the app to find and play on, in the driver's own network and nowhere else: real devices would
//! list it. `cast_receiver NAME [MODEL CAPABILITIES] [SPEED]`, for example `cast_receiver Kitchen "Nest Mini" 2052`.
//!
//! What's written to it does something there: `pause`, `play`, `next`, `volume 0.8`, `taken`, `cut`, `refuse`, `accept`,
//! `broken ID…` (the songs it can't play) and `show`. After each it says what it holds and does.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::process::ExitCode;

use mdns_sd::{ServiceDaemon, ServiceInfo};
use seidr_engine::cast::pretend::Pretend;
use tokio::io::{AsyncBufReadExt, BufReader};

/// The driver's, whose sessions can't reach the real network.
const DRIVER: [u8; 2] = [10, 77];

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |n: usize, or: &str| args.get(n).cloned().unwrap_or_else(|| or.to_owned());
    let (name, model, can, speed) = (arg(0, "Kitchen"), arg(1, "Nest Mini"), arg(2, "2052"), arg(3, "1"));
    let here = |ip: IpAddr| match ip {
        IpAddr::V4(ip) => ip.is_loopback() || ip.octets()[..2] == DRIVER,
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unicast_link_local(),
    };
    let all = if_addrs::get_if_addrs().unwrap_or_default();
    let mine = all.iter().map(|i| i.ip()).find(|ip| !ip.is_loopback() && ip.is_ipv4());
    let Some(ip) = mine.filter(|_| all.iter().all(|i| here(i.ip()))) else {
        eprintln!("not in a driver's session, so nothing's advertised");
        return ExitCode::FAILURE;
    };
    let p = Pretend::on((Ipv4Addr::UNSPECIFIED, 0).into(), speed.parse().unwrap_or(1.0)).await;
    let txt = [("id", name.as_str()), ("fn", &name), ("md", &model), ("ca", &can)];
    let txt: HashMap<String, String> = txt.into_iter().map(|(k, v)| (k.to_owned(), v.to_owned())).collect();
    let id = format!("cast-{}", p.address.port());
    let info = ServiceInfo::new("_googlecast._tcp.local.", &id, &format!("{id}.local."), ip, p.address.port(), txt);
    let daemon = ServiceDaemon::new().expect("mDNS");
    daemon.register(info.expect("an advert")).expect("advertised");
    println!("{name} at {ip}:{}", p.address.port());

    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let mut words = line.split_whitespace();
        match (words.next(), words.next()) {
            (Some("pause"), _) => p.press(false),
            (Some("play"), _) => p.press(true),
            (Some("next"), _) => p.press_next(),
            (Some("volume"), Some(to)) => p.turn_to(to.parse().unwrap_or(0.5), false),
            (Some("taken"), _) => p.is_taken(),
            (Some("cut"), _) => p.cut(),
            (Some("refuse"), _) => p.refuses(true),
            (Some("accept"), _) => p.refuses(false),
            (Some("broken"), first) => p.cant_play(&first.into_iter().chain(words).collect::<Vec<_>>()),
            _ => {}
        }
        let titles: Vec<_> = p.held().iter().map(|h| h.item["media"]["metadata"]["title"].to_string()).collect();
        let fetched: Vec<_> = p.fetched().iter().map(|(_, status)| *status).collect();
        println!(
            "{} at {:.1}, volume {:.2}, running {}, holds {titles:?}, fetched {fetched:?}",
            p.state(),
            p.place(),
            p.volume(),
            p.is_running()
        );
    }
    // Until it's stopped.
    std::future::pending().await
}
