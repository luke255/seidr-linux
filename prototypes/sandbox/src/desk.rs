use std::{collections::HashMap, time::Duration};
use futures_util::StreamExt;
use zbus::{interface, proxy, wire::{ObjectPath, OwnedFd, OwnedVariant, Variant}};
type R = Result<(), Box<dyn std::error::Error>>;

#[proxy(interface = "org.freedesktop.login1.Manager", default_service = "org.freedesktop.login1", default_path = "/org/freedesktop/login1")]
trait Login {
    fn inhibit(&self, what: &str, who: &str, why: &str, mode: &str) -> zbus::Result<OwnedFd>;
    #[zbus(property)] fn preparing_for_sleep(&self) -> zbus::Result<bool>;
    #[zbus(signal)] fn prepare_for_sleep(&self, start: bool) -> zbus::Result<()>;
}
pub async fn login1(secs: u64) -> R {
    let c = zbus::Connection::system().await?; let l = LoginProxy::new(&c).await?;
    println!("login1: PreparingForSleep {:?}", l.preparing_for_sleep().await.map_err(|e| e.to_string()));
    let u = LoginProxy::builder(&c).cache_properties(zbus::proxy::CacheProperties::No).build().await?;
    println!("login1: PreparingForSleep, no cache {:?}", u.preparing_for_sleep().await.map_err(|e| e.to_string()));
    let mut s = l.receive_prepare_for_sleep().await?;
    let mut hold = match l.inhibit("sleep", "Seidr probe", "Test", "delay").await { Ok(f) => { println!("login1: delay lock taken"); Some(f) } Err(e) => { println!("login1: delay lock refused: {e}"); None } };
    while let Ok(Some(e)) = tokio::time::timeout(Duration::from_secs(secs), s.next()).await {
        let start = e.args()?.start; println!("login1: PrepareForSleep({start})"); if start { hold.take(); println!("login1: delay lock let go") } }
    Ok(())
}
pub async fn inhibit(secs: u64) -> R {
    use ashpd::desktop::inhibit::*;
    let p = InhibitProxy::new().await?;
    let r = p.inhibit(None, InhibitFlags::SUSPEND.into(), InhibitOptions::default().set_reason("Playing music (probe)")).await?;
    println!("inhibit: portal v{} said {:?}", p.version(), r.response()); tokio::time::sleep(Duration::from_secs(secs)).await;
    println!("inhibit: closing -> {:?}", r.close().await); tokio::time::sleep(Duration::from_secs(1)).await; Ok(())
}
pub async fn metered() -> R {
    let n = ashpd::desktop::network_monitor::NetworkMonitor::new().await?;
    println!("portal network: {:?}", n.status().await);
    use gtk4::gio::{self, prelude::*}; let m = gio::NetworkMonitor::default();
    println!("gio network: {} available {} metered {} connectivity {:?}", m.type_().name(), m.is_network_available(), m.is_network_metered(), m.connectivity());
    m.connect_network_changed(|m, up| println!("gio network-changed: available {up} metered {}", m.is_network_metered()));
    let c = gtk4::glib::MainContext::default(); let t = std::time::Instant::now();
    while t.elapsed().as_secs() < 2 { while c.iteration(false) {} std::thread::sleep(Duration::from_millis(20)) }
    println!("gio network after 2 s of main loop: available {} metered {} connectivity {:?}", m.is_network_available(), m.is_network_metered(), m.connectivity()); Ok(())
}
pub async fn secret(what: &str) -> R {
    println!("secret portal: {:?}", tokio::time::timeout(Duration::from_secs(8), ashpd::desktop::secret::retrieve()).await.map(|r| r.map(|s| format!("{} bytes", s.len()))));
    let attrs = HashMap::from([("app", "seidrprobe")]);
    match tokio::time::timeout(Duration::from_secs(8), oo7::Keyring::sandboxed()).await {
        Err(_) => println!("oo7 file: no answer in 8 s"), Ok(Err(e)) => println!("oo7 file: ERROR {e:?}"),
        Ok(Ok(k)) => { if what == "set" { println!("oo7 file: store {:?}", k.create_item("Seidr probe", &attrs, "hunter2", true).await) }
            println!("oo7 file: locked {:?}, items {:?}", k.is_locked().await, k.search_items(&attrs).await.map(|v| v.len())) }
    }
    // The Secret Service itself: only there with --talk-name=org.freedesktop.secrets.
    match tokio::time::timeout(Duration::from_secs(8), oo7::Keyring::host()).await {
        Err(_) => println!("secret service: no answer in 8 s"), Ok(Err(e)) => println!("secret service: ERROR {e:?}"),
        Ok(Ok(k)) => { if what == "set" { println!("secret service: store {:?}", tokio::time::timeout(Duration::from_secs(8), k.create_item("Seidr probe", &attrs, "hunter2", true)).await) }
            println!("secret service: locked {:?}, items {:?}", k.is_locked().await, k.search_items(&attrs).await.map(|v| v.len())) }
    }
    Ok(())
}
pub async fn background(auto: bool) -> R {
    use ashpd::desktop::background::Background;
    let r = Background::request().reason("Keep playing with the window closed").auto_start(auto).command(["seidr-probe", "app", "--background"]).dbus_activatable(false).send().await?.response();
    println!("background: {:?}", r.map(|r| (r.run_in_background(), r.auto_start()))); Ok(())
}
#[proxy(interface = "org.freedesktop.portal.Background", default_service = "org.freedesktop.portal.Desktop", default_path = "/org/freedesktop/portal/desktop")]
trait Status { fn set_status(&self, o: HashMap<&str, Variant<'_>>) -> zbus::Result<()>; }
pub async fn status(text: &str) -> R { let c = zbus::Connection::session().await?; println!("status: {:?}", StatusProxy::new(&c).await?.set_status(HashMap::from([("message", Variant::from(text))])).await); Ok(()) }

struct Root; struct Player { playing: bool }
#[interface(name = "org.mpris.MediaPlayer2")]
impl Root {
    fn raise(&self) { println!("mpris: Raise") } fn quit(&self) { println!("mpris: Quit") }
    #[zbus(property)] fn can_quit(&self) -> bool { true } #[zbus(property)] fn can_raise(&self) -> bool { true }
    #[zbus(property)] fn has_track_list(&self) -> bool { false } #[zbus(property)] fn identity(&self) -> &str { "Seidr Probe" }
    #[zbus(property)] fn desktop_entry(&self) -> &str { "eu.bradshaw.SeidrProbe" }
    #[zbus(property)] fn supported_uri_schemes(&self) -> Vec<String> { vec![] } #[zbus(property)] fn supported_mime_types(&self) -> Vec<String> { vec![] }
}
#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    async fn play_pause(&mut self, #[zbus(signal_emitter)] e: zbus::object_server::SignalEmitter<'_>) { self.playing = !self.playing; println!("mpris: PlayPause"); let _ = self.playback_status_changed(&e).await; }
    fn play(&self) {} fn pause(&self) {} fn stop(&self) {} fn next(&self) { println!("mpris: Next") } fn previous(&self) { println!("mpris: Previous") }
    fn seek(&self, _o: i64) {} fn set_position(&self, _t: ObjectPath<'_>, _p: i64) {} fn open_uri(&self, _u: &str) {}
    #[zbus(property)] fn playback_status(&self) -> &str { if self.playing { "Playing" } else { "Paused" } }
    #[zbus(property)] fn rate(&self) -> f64 { 1.0 } #[zbus(property)] fn minimum_rate(&self) -> f64 { 1.0 } #[zbus(property)] fn maximum_rate(&self) -> f64 { 1.0 }
    #[zbus(property)] fn volume(&self) -> f64 { 1.0 } #[zbus(property)] fn position(&self) -> i64 { 1_000_000 }
    #[zbus(property)] fn metadata(&self) -> HashMap<String, OwnedVariant> {
        let v = |x: Variant<'_>| OwnedVariant::try_from(x).unwrap();
        // The shell reads the picture itself, outside the sandbox, so it needs a path the host knows.
        let art = std::env::var("PROBE_ART").unwrap_or_default();
        HashMap::from([("mpris:trackid".into(), v(ObjectPath::try_from("/probe/1").unwrap().into())), ("xesam:title".into(), v("A test song".into())),
            ("xesam:artist".into(), v(vec!["Nobody".to_string()].into())), ("mpris:length".into(), v(200_000_000i64.into())), ("mpris:artUrl".into(), v(art.into()))]) }
    #[zbus(property)] fn can_go_next(&self) -> bool { true } #[zbus(property)] fn can_go_previous(&self) -> bool { true } #[zbus(property)] fn can_play(&self) -> bool { true }
    #[zbus(property)] fn can_pause(&self) -> bool { true } #[zbus(property)] fn can_seek(&self) -> bool { false } #[zbus(property)] fn can_control(&self) -> bool { true }
}
pub async fn mpris(name: &str) -> zbus::Result<zbus::Connection> {
    let r = zbus::connection::Builder::session().serve_at("/org/mpris/MediaPlayer2", Root).serve_at("/org/mpris/MediaPlayer2", Player { playing: true }).name(name.to_string()).build().await;
    println!("mpris: own {name}: {:?}", r.as_ref().map(|_| "yes").map_err(|e| e.to_string())); r
}
/// The window case: music "plays", the window closes, the process stays.
pub fn app(rt: &tokio::runtime::Runtime, background: bool) {
    use gtk4::{glib, prelude::*}; use libadwaita as adw;
    let a = adw::Application::builder().application_id("eu.bradshaw.SeidrProbe").build();
    let hold = std::cell::RefCell::new(None); let up = std::cell::Cell::new(false); let h = rt.handle().clone();
    a.connect_activate(move |a| {
        println!("app: activate");
        if hold.borrow().is_none() { *hold.borrow_mut() = Some(a.hold());
            h.spawn(async { let _c = mpris("org.mpris.MediaPlayer2.eu.bradshaw.SeidrProbe").await; let _ = background_ask().await; std::future::pending::<()>().await });
        }
        if background && !up.replace(true) { println!("app: started with no window"); return }
        let w = a.active_window().unwrap_or_else(|| { let w = adw::ApplicationWindow::builder().application(a).title("Seidr Probe").default_width(500).default_height(300).content(&gtk4::Label::new(Some("probe"))).build();
            w.connect_close_request(|_| { println!("app: window closed, still running"); glib::Propagation::Proceed }); w.upcast() });
        w.present();
        if std::env::var_os("PROBE_CLOSE").is_some() { glib::timeout_add_seconds_local_once(4, move || w.close()); }
    });
    // GNOME's background apps list asks for app.quit first, and kills the sandbox if there isn't one.
    if std::env::var_os("PROBE_NO_QUIT").is_none() { let q = gtk4::gio::SimpleAction::new("quit", None); let b = a.clone(); q.connect_activate(move |_, _| { println!("app: quit action"); b.quit() }); a.add_action(&q); }
    a.connect_shutdown(|_| println!("app: shutdown")); a.run_with_args::<&str>(&[]);
}
async fn background_ask() -> R { background(false).await?; status("Playing A test song").await }
