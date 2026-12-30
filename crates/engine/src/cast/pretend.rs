//! A Cast device that isn't one, for tests: Google's Default Media Receiver as far as Seiðr uses it, speaking the real
//! protocol over TLS. It fetches the start of each song and cover it's given, as a real one would, and keeps the time of a
//! song by the clock, sped up. **It's never advertised by itself**: `examples/cast_receiver.rs` does that, and only in the
//! driver's own network.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustls::crypto::ring;
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use seidr_core::cast::CastMessage;
use seidr_core::cast::protocol::{CONNECTION, HEARTBEAT, MEDIA, PLATFORM, RECEIVER};
use seidr_core::cast::wire::Deframer;
use seidr_core::connect::discovery::Found;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio_rustls::TlsAcceptor;

use crate::lock;

const TRANSPORT: &str = "web-1";

#[derive(Clone, Debug)]
pub struct Held {
    pub id: i64,
    /// As it was sent.
    pub item: Value,
}

impl Held {
    pub fn key(&self) -> &str {
        self.item["media"]["contentId"].as_str().unwrap_or_default()
    }

    pub fn url(&self) -> &str {
        self.item["media"]["contentUrl"].as_str().unwrap_or_default()
    }

    pub fn art(&self) -> Option<&str> {
        self.item["media"]["metadata"]["images"][0]["url"].as_str()
    }

    fn length(&self) -> f64 {
        self.item["media"]["duration"].as_f64().unwrap_or(30.0)
    }
}

#[derive(Debug)]
struct State {
    /// The receiver's session, while Seiðr's app runs there.
    app: Option<String>,
    apps: u32,
    volume: f64,
    muted: bool,
    step: Option<f64>,
    media: i64,
    ids: i64,
    held: Vec<Held>,
    at: usize,
    state: &'static str,
    why: Option<&'static str>,
    place: f64,
    since: Instant,
    one: bool,
    /// Songs it can't play, by a part of their key.
    broken: Vec<String>,
    /// It loads nothing, and says nothing of it.
    mute: bool,
    /// It can't get through to this computer: it loads nothing, and says nothing of it.
    kept_out: bool,
    /// The same, but turned away: it says at once that it can't play.
    turned_away: bool,
    /// Whether it says so when a song it repeats begins again.
    tells_repeats: bool,
    refuses: bool,
    asked: Vec<Value>,
    fetched: Vec<(String, u16)>,
}

struct Inner {
    state: Mutex<State>,
    /// Seconds of a song for each real one.
    speed: f64,
    said: broadcast::Sender<CastMessage>,
    cut: watch::Sender<u32>,
}

pub struct Pretend {
    inner: Arc<Inner>,
    pub address: SocketAddr,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for Pretend {
    fn drop(&mut self) {
        self.tasks.iter().for_each(JoinHandle::abort);
    }
}

fn message(to: &str, namespace: &str, from: &str, body: &Value) -> CastMessage {
    CastMessage {
        source: from.into(),
        destination: to.into(),
        namespace: namespace.into(),
        payload: Some(body.to_string()),
    }
}

impl State {
    fn now(&self, speed: f64) -> f64 {
        self.place + if self.state == "PLAYING" { self.since.elapsed().as_secs_f64() * speed } else { 0.0 }
    }

    fn set(&mut self, state: &'static str, place: f64) {
        (self.state, self.place, self.since, self.why) = (state, place, Instant::now(), None);
    }

    /// Starts on the item it's at, if it can.
    fn begin(&mut self, place: f64, play: bool) {
        self.set(if play { "PLAYING" } else { "PAUSED" }, place);
        let key = self.held.get(self.at).map(|h| h.key().to_owned()).unwrap_or_default();
        if self.turned_away || self.broken.iter().any(|b| key.contains(b)) {
            (self.state, self.why) = ("IDLE", Some("ERROR"));
        }
    }

    fn receiver(&self) -> Value {
        let app = |id: &String| json!([{ "appId": "CC1AD845", "sessionId": id, "transportId": TRANSPORT }]);
        let mut volume = json!({ "level": self.volume, "muted": self.muted });
        if let Some(step) = self.step {
            volume["stepInterval"] = json!(step);
        }
        json!({ "type": "RECEIVER_STATUS", "status": { "applications": self.app.as_ref().map(app), "volume": volume } })
    }

    fn media(&self, speed: f64) -> Value {
        let Some(now) = self.held.get(self.at) else { return json!({ "type": "MEDIA_STATUS", "status": [] }) };
        json!({ "type": "MEDIA_STATUS", "status": [{
            "mediaSessionId": self.media, "playerState": self.state, "idleReason": self.why,
            "currentTime": self.now(speed), "currentItemId": now.id, "media": now.item["media"],
        }] })
    }

    fn hold(&mut self, items: &Value) {
        for item in items.as_array().into_iter().flatten() {
            self.ids += 1;
            self.held.push(Held { id: self.ids, item: item.clone() });
        }
    }
}

impl Pretend {
    /// On this computer only. `speed`: how much faster than real its songs go by.
    pub async fn start(speed: f64) -> Pretend {
        Pretend::on((Ipv4Addr::LOCALHOST, 0).into(), speed).await
    }

    pub async fn on(address: SocketAddr, speed: f64) -> Pretend {
        let listener = TcpListener::bind(address).await.expect("a port");
        let address = listener.local_addr().expect("an address");
        let state = State {
            app: None,
            apps: 0,
            volume: 0.5,
            muted: false,
            step: Some(0.05),
            media: 0,
            ids: 0,
            held: vec![],
            at: 0,
            state: "IDLE",
            why: None,
            place: 0.0,
            since: Instant::now(),
            one: false,
            broken: vec![],
            mute: false,
            kept_out: false,
            turned_away: false,
            tells_repeats: true,
            refuses: false,
            asked: vec![],
            fetched: vec![],
        };
        let inner = Arc::new(Inner {
            state: Mutex::new(state),
            speed,
            said: broadcast::Sender::new(256),
            cut: watch::Sender::new(0),
        });
        let accept = tokio::spawn(accept(inner.clone(), listener));
        let play = tokio::spawn(play(inner.clone()));
        Pretend { inner, address, tasks: vec![accept, play] }
    }

    /// Its advert, as it'd be found. `kind`: its model and what it can do.
    pub fn found(&self, id: &str, name: &str, kind: (&str, &str)) -> Found {
        let txt = [("id", id), ("fn", name), ("md", kind.0), ("ca", kind.1)];
        let txt = txt.map(|(k, v)| (k.to_owned(), v.to_owned())).to_vec();
        Found { txt, addresses: vec![IpAddr::from(Ipv4Addr::LOCALHOST)], port: self.address.port() }
    }

    fn with<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        f(&mut lock(&self.inner.state))
    }

    /// The same, and it says how it is then.
    fn tell<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        let out = self.with(f);
        self.inner.tell_all();
        out
    }

    // -- how it is

    pub fn held(&self) -> Vec<Held> {
        self.with(|s| s.held.clone())
    }

    /// The song ids in what it holds, the one it's at first.
    pub fn songs(&self) -> String {
        self.with(|s| s.held.iter().skip(s.at).filter_map(|h| h.key().chars().next()).collect())
    }

    pub fn state(&self) -> &'static str {
        self.with(|s| s.state)
    }

    pub fn place(&self) -> f64 {
        self.with(|s| s.now(self.inner.speed))
    }

    pub fn volume(&self) -> f64 {
        self.with(|s| s.volume)
    }

    pub fn is_running(&self) -> bool {
        self.with(|s| s.app.is_some())
    }

    /// Everything of a kind it was asked, as it came.
    pub fn asked(&self, kind: &str) -> Vec<Value> {
        self.with(|s| s.asked.iter().filter(|a| a["type"] == kind).cloned().collect())
    }

    /// Everything it was ever sent, as text.
    pub fn heard(&self) -> String {
        self.with(|s| s.asked.iter().map(Value::to_string).collect())
    }

    /// What it got from the links it was given.
    pub fn fetched(&self) -> Vec<(String, u16)> {
        self.with(|s| s.fetched.clone())
    }

    // -- what happens there

    pub fn cant_play(&self, songs: &[&str]) {
        self.with(|s| s.broken = songs.iter().map(|k| format!("{k}|")).collect());
    }

    pub fn is_mute(&self, on: bool) {
        self.with(|s| s.mute = on);
    }

    pub fn is_kept_out(&self, on: bool) {
        self.with(|s| s.kept_out = on);
    }

    pub fn is_turned_away(&self, on: bool) {
        self.with(|s| s.turned_away = on);
    }

    pub fn keeps_repeats_quiet(&self) {
        self.with(|s| s.tells_repeats = false);
    }

    /// It takes no calls, as if switched off.
    pub fn refuses(&self, on: bool) {
        self.with(|s| s.refuses = on);
    }

    /// Someone there says pause, or play.
    pub fn press(&self, play: bool) {
        self.tell(|s| {
            let at = s.now(self.inner.speed);
            s.set(if play { "PLAYING" } else { "PAUSED" }, at);
        });
    }

    pub fn press_next(&self) {
        self.tell(|s| {
            s.at = (s.at + 1).min(s.held.len().saturating_sub(1));
            s.begin(0.0, true);
        });
    }

    pub fn turn_to(&self, volume: f64, muted: bool) {
        self.tell(|s| (s.volume, s.muted) = (volume, muted));
    }

    pub fn go_to(&self, place: f64) {
        self.with(|s| (s.place, s.since) = (place, Instant::now()));
    }

    /// Something else is cast to it.
    pub fn is_taken(&self) {
        self.tell(|s| s.app = Some("somebody's".into()));
    }

    /// The network drops every line to it.
    pub fn cut(&self) {
        self.inner.cut.send_modify(|n| *n += 1);
    }

    pub fn lines(&self) -> usize {
        self.inner.said.receiver_count()
    }
}

impl Inner {
    fn tell_all(&self) {
        let (receiver, media) = {
            let s = lock(&self.state);
            (s.receiver(), s.media(self.speed))
        };
        _ = self.said.send(message("*", RECEIVER, PLATFORM, &receiver));
        _ = self.said.send(message("*", MEDIA, TRANSPORT, &media));
    }

    /// What's said back to a request, and whether everybody's to hear how it is now.
    fn answer(&self, m: &CastMessage, body: &Value) -> (Option<CastMessage>, bool) {
        let n = body["requestId"].clone();
        let mut s = lock(&self.state);
        s.asked.push(body.clone());
        let back = |namespace: &str, from: &str, mut said: Value| {
            said["requestId"] = n.clone();
            Some(message(&m.source, namespace, from, &said))
        };
        let kind = body["type"].as_str().unwrap_or_default();
        if m.namespace == HEARTBEAT {
            let pong = json!({ "type": "PONG" });
            return ((kind == "PING").then(|| message(&m.source, HEARTBEAT, PLATFORM, &pong)), false);
        }
        if m.namespace == CONNECTION {
            return (None, false);
        }
        if m.namespace == RECEIVER {
            match kind {
                "LAUNCH" => {
                    s.apps += 1;
                    s.app = Some(format!("session-{}", s.apps));
                    (s.held, s.state, s.why) = (vec![], "IDLE", None);
                }
                "STOP" if body["sessionId"].as_str() == s.app.as_deref() => {
                    (s.app, s.held, s.state) = (None, vec![], "IDLE");
                }
                "SET_VOLUME" => s.volume = body["volume"]["level"].as_f64().unwrap_or(0.0),
                _ => {}
            }
            return (back(RECEIVER, PLATFORM, s.receiver()), kind != "GET_STATUS");
        }
        if kind == "QUEUE_LOAD" {
            if s.mute || s.kept_out {
                return (None, false);
            }
            s.media += 1;
            (s.held, s.at) = (vec![], 0);
            s.hold(&body["items"]);
            s.one = body["repeatMode"] == "REPEAT_SINGLE";
            let first = s.held.first().map(|h| h.item.clone()).unwrap_or_default();
            s.begin(first["startTime"].as_f64().unwrap_or(0.0), first["autoplay"] != false);
            if s.why == Some("ERROR") {
                return (back(MEDIA, TRANSPORT, json!({ "type": "LOAD_FAILED" })), true);
            }
        } else if kind != "GET_STATUS" && body["mediaSessionId"] != json!(s.media) {
            return (back(MEDIA, TRANSPORT, json!({ "type": "INVALID_PLAYER_STATE" })), false);
        }
        let numbers = |v: &Value| v.as_array().into_iter().flatten().filter_map(Value::as_i64).collect::<Vec<_>>();
        let now = s.now(self.speed);
        match kind {
            "PLAY" => s.set("PLAYING", now),
            "PAUSE" => s.set("PAUSED", now),
            "STOP" => (s.state, s.why) = ("IDLE", Some("CANCELLED")),
            "SEEK" => (s.place, s.since) = (body["currentTime"].as_f64().unwrap_or(0.0), Instant::now()),
            "QUEUE_INSERT" => s.hold(&body["items"]),
            "QUEUE_REMOVE" => {
                let (gone, current) = (numbers(&body["itemIds"]), s.held.get(s.at).map(|h| h.id));
                s.held.retain(|h| !gone.contains(&h.id));
                s.at = s.held.iter().position(|h| Some(h.id) == current).unwrap_or(0);
            }
            "QUEUE_UPDATE" => {
                if let Some(one) = body["repeatMode"].as_str() {
                    s.one = one == "REPEAT_SINGLE";
                }
                if let Some(to) = body["currentItemId"].as_i64() {
                    s.at = s.held.iter().position(|h| h.id == to).unwrap_or(s.at);
                    let play = s.held[s.at].item["autoplay"] != false;
                    s.begin(body["currentTime"].as_f64().unwrap_or(0.0), play);
                }
            }
            "QUEUE_GET_ITEM_IDS" => {
                let ids: Vec<_> = s.held.iter().map(|h| h.id).collect();
                return (back(MEDIA, TRANSPORT, json!({ "type": "QUEUE_ITEM_IDS", "itemIds": ids })), false);
            }
            "QUEUE_GET_ITEMS" => {
                let wanted = numbers(&body["itemIds"]);
                let held = s.held.iter().filter(|h| wanted.contains(&h.id));
                let items: Vec<_> = held.map(|h| json!({ "itemId": h.id, "media": h.item["media"] })).collect();
                return (back(MEDIA, TRANSPORT, json!({ "type": "QUEUE_ITEMS", "items": items })), false);
            }
            _ => {}
        }
        (back(MEDIA, TRANSPORT, s.media(self.speed)), kind != "GET_STATUS")
    }

    async fn serve(self: Arc<Self>, stream: TcpStream, tls: TlsAcceptor) {
        let Ok(stream) = tls.accept(stream).await else { return };
        let (mut ear, mut mouth) = tokio::io::split(stream);
        let (mut said, mut cut) = (self.said.subscribe(), self.cut.subscribe());
        cut.mark_unchanged();
        let (mut deframer, mut piece) = (Deframer::default(), [0; 4096]);
        loop {
            tokio::select! {
                n = ear.read(&mut piece) => {
                    let Ok(n) = n else { return };
                    if n == 0 { return }
                    deframer.feed(&piece[..n]);
                    while let Ok(Some(m)) = deframer.next() {
                        let body = m.payload.as_deref().and_then(|p| serde_json::from_str::<Value>(p).ok());
                        let Some(body) = body else { continue };
                        // What was said before this goes first, as a real one's line has an order.
                        while let Ok(m) = said.try_recv() {
                            if mouth.write_all(&m.frame().expect("small")).await.is_err() { return }
                        }
                        let (back, news) = self.answer(&m, &body);
                        if let Some(back) = back
                            && mouth.write_all(&back.frame().expect("small")).await.is_err()
                        {
                            return;
                        }
                        if news {
                            self.tell_all();
                        }
                        let items = body["items"].as_array().cloned().unwrap_or_default();
                        tokio::spawn(self.clone().fetch(items));
                    }
                }
                m = said.recv() => {
                    let Ok(m) = m else { continue };
                    if mouth.write_all(&m.frame().expect("small")).await.is_err() { return }
                }
                _ = cut.changed() => return,
            }
        }
    }

    /// The start of each song and its cover.
    async fn fetch(self: Arc<Self>, items: Vec<Value>) {
        if matches!(&*lock(&self.state), s if s.kept_out || s.turned_away) {
            return;
        }
        let held = items.into_iter().map(|item| Held { id: 0, item });
        let links: Vec<_> =
            held.flat_map(|h| [Some(h.url().to_owned()), h.art().map(str::to_owned)]).flatten().collect();
        for link in links {
            let status = get(&link, "GET", &[("Range", "bytes=0-99")]).await.map_or(0, |r| r.status);
            lock(&self.state).fetched.push((link, status));
        }
    }
}

async fn accept(inner: Arc<Inner>, listener: TcpListener) {
    const CERT: &[u8] = include_bytes!("../testdata/cert.der");
    const KEY: &[u8] = include_bytes!("../testdata/key.der");
    #[expect(deprecated, reason = "as in http.rs")]
    let provider = Arc::new(ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(CERT)], PrivatePkcs8KeyDer::from(KEY).into())
        .expect("its certificate");
    let tls = TlsAcceptor::from(Arc::new(config));
    let mut lines = JoinSet::new();
    while let Ok((stream, _)) = listener.accept().await {
        if !lock(&inner.state).refuses {
            lines.spawn(inner.clone().serve(stream, tls.clone()));
        }
    }
}

/// Goes from song to song as they end.
async fn play(inner: Arc<Inner>) {
    loop {
        tokio::time::sleep(Duration::from_millis(5)).await;
        let tell = {
            let mut s = lock(&inner.state);
            let over = s.held.get(s.at).is_some_and(|h| s.now(inner.speed) >= h.length());
            if s.state != "PLAYING" || !over {
                continue;
            }
            if s.one {
                s.begin(0.0, true);
                s.tells_repeats
            } else {
                if s.at + 1 < s.held.len() {
                    s.at += 1;
                    s.begin(0.0, true);
                } else {
                    (s.state, s.why) = ("IDLE", Some("FINISHED"));
                }
                true
            }
        };
        if tell {
            inner.tell_all();
        }
    }
}

/// What came back from an address.
pub struct Got {
    pub status: u16,
    /// Lowercase.
    pub head: String,
    pub body: Vec<u8>,
}

/// Asks as simply as can be, so nothing's followed or tidied on the way. None if it hangs up without a word.
pub async fn get(link: &str, method: &str, headers: &[(&str, &str)]) -> Option<Got> {
    let (host, path) = link.strip_prefix("http://")?.split_once('/')?;
    let mut stream = TcpStream::connect(host).await.ok()?;
    let mut ask = format!("{method} /{path} HTTP/1.1\r\nHost: {host}\r\n");
    for (name, value) in headers {
        ask.push_str(&format!("{name}: {value}\r\n"));
    }
    stream.write_all(format!("{ask}\r\n").as_bytes()).await.ok()?;
    let mut all = vec![];
    // Cut off by a session that's over is an end like any other.
    _ = stream.read_to_end(&mut all).await;
    let end = all.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = String::from_utf8_lossy(&all[..end]).to_lowercase();
    let status = head.split(' ').nth(1)?.parse().ok()?;
    Some(Got { status, head, body: all[end + 4..].to_vec() })
}
