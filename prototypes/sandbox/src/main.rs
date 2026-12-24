// Throwaway: what a Flatpak lets us do. See docs/prototypes/sandbox.md.
mod bt; mod desk; mod net;
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect(); let s = |i: usize| a.get(i).map(String::as_str).unwrap_or("");
    let n = |i: usize| s(i).parse::<u64>().unwrap_or(0);
    let rt = tokio::runtime::Runtime::new().unwrap();
    if s(0) == "app" { return desk::app(&rt, s(1) == "--background") }
    let r = rt.block_on(async { match s(0) {
        "bt-sockets" => bt::sockets(), "bt-bluer" => bt::with_bluer(n(1), n(2)).await, "bt-zbus" => bt::with_zbus(n(1), n(2)).await,
        "tcp" => net::tcp(n(1) as u16, n(2)), "mdns" => net::mdns(n(1) as u16, n(2), s(3)), "avahi" => net::avahi(n(1) as u16, n(2), s(3)).await,
        "login1" => desk::login1(n(1)).await, "inhibit" => desk::inhibit(n(1)).await, "metered" => desk::metered().await, "secret" => desk::secret(s(1)).await,
        "background" => desk::background(s(1) == "auto").await, "status" => desk::status(s(1)).await,
        "mpris" => { let c = desk::mpris(s(1)).await; tokio::time::sleep(std::time::Duration::from_secs(n(2))).await; drop(c); Ok(()) }
        x => Err(format!("what is {x:?}?").into()) } });
    if let Err(e) = r { println!("ERROR: {e}"); std::process::exit(1) }
}
