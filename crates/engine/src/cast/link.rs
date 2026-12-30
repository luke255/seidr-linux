//! The line to a Cast device running Google's Default Media Receiver: TLS, the heartbeat, and replies matched to what was
//! asked. What it says otherwise goes to a [`Hears`]. Android's `CastChannel.kt` and `CastLink.kt`.
//!
//! What's asked is sent in the order it's asked in, from any thread and under any lock; only its answer is waited for.

use std::collections::HashMap;
use std::io;
use std::net::IpAddr;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::ring;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use seidr_core::cast::CastMessage;
use seidr_core::cast::protocol::{
    self, App, CONNECTION, DEFAULT_RECEIVER, HEARTBEAT, MEDIA, MediaStatus, PLATFORM, RECEIVER, ReceiverStatus,
};
use seidr_core::cast::wire::Deframer;
use seidr_core::connect::Peer;
use seidr_core::connect::json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio_rustls::TlsConnector;

use crate::connect::address;
use crate::{Pace, Task, Worker, lock};

const DIAL: Duration = Duration::from_secs(3);
const PING: Duration = Duration::from_secs(5);
/// Three missed heartbeats.
const READ: Duration = Duration::from_secs(15);
const ANSWER: Duration = Duration::from_secs(5);
/// A cold receiver can take a while to load.
const LAUNCH: Duration = Duration::from_secs(15);
const STOP: Duration = Duration::from_secs(2);

/// Whoever drives the device.
pub(super) trait Hears: Send + Sync {
    fn receiver(self: Arc<Self>, status: ReceiverStatus);
    /// None: the media session's gone.
    fn media(self: Arc<Self>, status: Option<MediaStatus>);
    /// The line went, and nobody here hung up.
    fn lost(self: Arc<Self>);
}

struct Line {
    out: mpsc::UnboundedSender<CastMessage>,
    /// This computer, on the network that reaches the device.
    here: IpAddr,
    listens: Task<()>,
}

#[derive(Default)]
struct State {
    line: Option<Line>,
    /// Which line it is: an older one's end is nobody's business.
    turn: u32,
    /// The receiver app that's ours, once launched.
    app: Option<App>,
    session: Option<i64>,
    asked: HashMap<i64, oneshot::Sender<String>>,
}

pub(super) struct Link<H: Hears> {
    me: Weak<Link<H>>,
    peer: Peer,
    sender: String,
    ids: AtomicI64,
    state: Mutex<State>,
    ear: Weak<H>,
    work: Worker,
    pace: Pace,
}

/// The answer to something that's been asked, for as long as it's waited for.
pub(super) struct Answer(Option<oneshot::Receiver<String>>, Duration);

impl Answer {
    /// None if it doesn't come, or couldn't be asked.
    pub async fn get(self) -> Option<Value<'static>> {
        let said = tokio::time::timeout(self.1, self.0?).await.ok()?.ok()?;
        Value::parse(&said).ok().map(Value::into_owned)
    }
}

pub(super) fn kind<'v>(v: &'v Value<'_>) -> Option<&'v str> {
    v.get("type").and_then(Value::as_word)
}

fn bad(why: &str) -> io::Error {
    io::Error::other(why)
}

impl<H: Hears + 'static> Link<H> {
    pub fn new(peer: Peer, ear: Weak<H>, work: Worker, pace: Pace) -> Arc<Link<H>> {
        let sender = format!("sender-seidr-{}", crate::random_hex(3));
        let (ids, state) = (AtomicI64::new(1), Mutex::default());
        Arc::new_cyclic(|me| Link { me: me.clone(), peer, sender, ids, state, ear, work, pace })
    }

    /// Connects, and starts the receiver.
    pub async fn open(&self) -> io::Result<()> {
        self.connect().await?;
        let answer = self.request(RECEIVER, PLATFORM, LAUNCH, |n| protocol::launch(n, DEFAULT_RECEIVER)).get().await;
        let answer = answer.ok_or_else(|| bad("no answer to LAUNCH"))?;
        let status = protocol::receiver_status(&answer).ok().flatten();
        let app = status.and_then(|s| s.apps.into_iter().find(|a| a.app_id == DEFAULT_RECEIVER));
        self.attach(app.ok_or_else(|| bad("LAUNCH failed"))?).await;
        Ok(())
    }

    /// After a line that was lost: carries on if what we started is still there.
    pub async fn rejoin(&self) -> bool {
        let Some(mine) = lock(&self.state).app.clone() else { return false };
        if let Err(e) = self.connect().await {
            log::info!("a Cast device can't be reached again: {e}");
            return false;
        }
        let answer = self.request(RECEIVER, PLATFORM, ANSWER, protocol::get_status).get().await;
        let status = answer.and_then(|a| protocol::receiver_status(&a).ok().flatten());
        let app = status.and_then(|s| s.apps.into_iter().find(|a| a.session_id == mine.session_id));
        let Some(app) = app else { return false };
        self.attach(app).await;
        true
    }

    async fn attach(&self, app: App) {
        let to = app.transport_id.clone();
        lock(&self.state).app = Some(app);
        self.say(CONNECTION, &to, &protocol::plain("CONNECT"));
        self.request(MEDIA, &to, ANSWER, protocol::get_status).get().await;
    }

    async fn connect(&self) -> io::Result<()> {
        lock(&self.state).line = None;
        let mut last = bad("no address");
        for host in &self.peer.hosts {
            let Some(to) = address(host, self.peer.port) else { continue };
            let dial = async {
                let tcp = TcpStream::connect(to).await?;
                tcp.set_nodelay(true)?;
                let here = tcp.local_addr()?.ip();
                Ok::<_, io::Error>((TlsConnector::from(tls()).connect(ServerName::from(to.ip()), tcp).await?, here))
            };
            match tokio::time::timeout(DIAL, dial).await {
                Ok(Ok((stream, here))) => {
                    self.attend(stream, here);
                    return Ok(());
                }
                Ok(Err(e)) => last = e,
                Err(_) => last = io::ErrorKind::TimedOut.into(),
            }
        }
        Err(last)
    }

    fn attend(&self, stream: tokio_rustls::client::TlsStream<TcpStream>, here: IpAddr) {
        let (mut ear, mut mouth) = tokio::io::split(stream);
        let (out, mut outbox) = mpsc::unbounded_channel::<CastMessage>();
        let speak = async move {
            while let Some(m) = outbox.recv().await {
                match m.frame() {
                    Ok(frame) => match tokio::time::timeout(READ, mouth.write_all(&frame)).await {
                        Ok(Ok(())) => {}
                        // Whoever listens finds out as well.
                        _ => return,
                    },
                    // It would only be dropped there.
                    Err(e) => log::warn!("not sent to a Cast device: {e}"),
                }
            }
            // It's been hung up on, and the last of what there was to say has gone.
            _ = tokio::time::timeout(STOP, mouth.shutdown()).await;
        };
        let mut state = lock(&self.state);
        state.turn += 1;
        let turn = state.turn;
        let (me, every) = (self.me.clone(), self.pace.of(PING));
        let listen = async move {
            let mut ping = tokio::time::interval(every);
            let hear = async {
                let mut deframer = Deframer::default();
                loop {
                    for m in next(&mut ear, &mut deframer).await? {
                        me.upgrade().ok_or_else(|| bad("over"))?.hear(&m);
                    }
                }
            };
            let beat = async {
                loop {
                    ping.tick().await;
                    let Some(me) = me.upgrade() else { return };
                    me.say(HEARTBEAT, PLATFORM, &protocol::plain("PING"));
                }
            };
            let over: io::Result<()> = tokio::select! { r = hear => r, () = beat => return };
            if let (Some(me), Err(e)) = (me.upgrade(), over) {
                me.is_lost(turn, &e);
            }
        };
        self.work.spawn(speak).detach();
        state.line = Some(Line { out, here, listens: self.work.spawn(listen) });
        drop(state);
        self.say(CONNECTION, PLATFORM, &protocol::plain("CONNECT"));
    }

    fn is_lost(&self, turn: u32, why: &io::Error) {
        {
            let mut state = lock(&self.state);
            if state.turn != turn || state.line.is_none() {
                return;
            }
            state.asked.clear();
            // This is that task, and it has more to do.
            state.line.take().into_iter().for_each(|l| l.listens.detach());
        }
        log::info!("lost a Cast device: {why}");
        if let Some(ear) = self.ear.upgrade() {
            ear.lost();
        }
    }

    fn hear(&self, m: &CastMessage) {
        let Some(said) = &m.payload else { return };
        let Ok(body) = Value::parse(said) else { return };
        let what = kind(&body);
        if m.namespace == HEARTBEAT {
            if what == Some("PING") {
                self.say(HEARTBEAT, &m.source, &protocol::plain("PONG"));
            }
            return;
        }
        let ours = {
            let mut state = lock(&self.state);
            let asked = body.get("requestId").and_then(Value::as_long).and_then(|n| state.asked.remove(&n));
            if let Some(asked) = asked {
                // Whoever asked may have stopped waiting.
                _ = asked.send(said.clone());
            }
            state.app.as_ref().is_some_and(|a| a.transport_id == m.source)
        };
        let Some(ear) = self.ear.upgrade() else { return };
        match (m.namespace.as_str(), what) {
            (RECEIVER, Some("RECEIVER_STATUS")) => {
                if let Ok(Some(status)) = protocol::receiver_status(&body) {
                    ear.receiver(status);
                }
            }
            (MEDIA, Some("MEDIA_STATUS")) => {
                let Ok(status) = protocol::media_status(&body) else { return };
                lock(&self.state).session = status.as_ref().map(|s| s.media_session_id);
                ear.media(status);
            }
            // The receiver app's closed its end: stopped, or replaced by another.
            (CONNECTION, Some("CLOSE")) if ours => ear.receiver(ReceiverStatus::default()),
            _ => {}
        }
    }

    // -- what it's told

    fn say(&self, namespace: &str, to: &str, body: &Value<'_>) -> bool {
        let message = CastMessage {
            source: self.sender.clone(),
            destination: to.into(),
            namespace: namespace.into(),
            payload: Some(body.to_string()),
        };
        lock(&self.state).line.as_ref().is_some_and(|l| l.out.send(message).is_ok())
    }

    fn request(&self, namespace: &str, to: &str, wait: Duration, ask: impl FnOnce(i64) -> Value<'static>) -> Answer {
        let n = self.ids.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut state = lock(&self.state);
            state.asked.retain(|_, a| !a.is_closed());
            state.asked.insert(n, tx);
        }
        let sent = self.say(namespace, to, &ask(n));
        Answer(sent.then_some(rx), wait)
    }

    /// Asks the receiver app.
    pub fn media(&self, ask: impl FnOnce(i64) -> Value<'static>) -> Answer {
        self.media_within(ANSWER, ask)
    }

    pub fn media_within(&self, wait: Duration, ask: impl FnOnce(i64) -> Value<'static>) -> Answer {
        let to = lock(&self.state).app.as_ref().map(|a| a.transport_id.clone());
        match to {
            Some(to) => self.request(MEDIA, &to, wait, ask),
            None => Answer(None, wait),
        }
    }

    /// Asks the device itself.
    pub fn receiver(&self, ask: impl FnOnce(i64) -> Value<'static>) -> Answer {
        self.request(RECEIVER, PLATFORM, ANSWER, ask)
    }

    pub fn session(&self) -> Option<i64> {
        lock(&self.state).session
    }

    /// Whether what we started is among what runs there.
    pub fn is_among(&self, apps: &[App]) -> bool {
        lock(&self.state).app.as_ref().is_none_or(|mine| apps.iter().any(|a| a.session_id == mine.session_id))
    }

    /// This computer's address as the device sees it.
    pub fn here(&self) -> Option<IpAddr> {
        lock(&self.state).line.as_ref().map(|l| l.here)
    }

    /// Whether the line really works: one that has gone can look open for a while.
    pub async fn answers(&self) -> bool {
        self.request(RECEIVER, PLATFORM, ANSWER, protocol::get_status).get().await.is_some()
    }

    /// Stops the receiver, so it goes quiet, and hangs up.
    pub async fn stop(&self) {
        let app = lock(&self.state).app.clone();
        if let Some(app) = app {
            self.request(RECEIVER, PLATFORM, STOP, |n| protocol::stop(n, &app.session_id)).get().await;
        }
        self.hang_up();
    }

    pub fn hang_up(&self) {
        let to = lock(&self.state).app.as_ref().map(|a| a.transport_id.clone());
        if let Some(to) = to {
            self.say(CONNECTION, &to, &protocol::plain("CLOSE"));
        }
        let mut state = lock(&self.state);
        state.asked.clear();
        state.line = None;
    }
}

/// What comes next, at least one message of it. An error, or nothing for a while, is the end.
async fn next(ear: &mut (impl AsyncRead + Unpin), into: &mut Deframer) -> io::Result<Vec<CastMessage>> {
    let mut piece = [0; 8 * 1024];
    let mut all = vec![];
    while all.is_empty() {
        let n = tokio::time::timeout(READ, ear.read(&mut piece)).await??;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        into.feed(&piece[..n]);
        while let Some(m) = into.next().map_err(io::Error::other)? {
            all.push(m);
        }
    }
    Ok(all)
}

fn tls() -> Arc<ClientConfig> {
    #[expect(deprecated, reason = "as in http.rs; a speaker has no post-quantum keys")]
    let provider = Arc::new(ring::default_provider());
    let schemes = provider.signature_verification_algorithms.supported_schemes();
    let builder = ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions();
    let builder = builder.expect("ring has the default versions").dangerous();
    Arc::new(builder.with_custom_certificate_verifier(Arc::new(AnyCertificate(schemes))).with_no_client_auth())
}

/// A Cast device's certificate is its own, signed by nobody who could be checked. So the line's private, but doesn't prove
/// the device is a real one: the most a pretend one gets is what a real one would, links to the songs it's to play.
/// Only ever used here.
#[derive(Debug)]
struct AnyCertificate(Vec<SignatureScheme>);

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    // That it holds the key to a certificate nobody vouches for says nothing, and some of these are too odd to be read.
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.clone()
    }
}

/// A real device, only when `SEIDR_TEST_CAST` names one (`host[:port]`). By itself this asks how it is, which makes no
/// sound. With `SEIDR_TEST_CAST_URL`, audio it can reach, that's played for a few seconds at `SEIDR_TEST_CAST_VOLUME`
/// (0.1 if unsaid). Android's `CastLiveTest.kt`.
#[cfg(test)]
mod live {
    use seidr_core::cast::protocol::Item;

    use super::*;
    use crate::cast::pretend::Pretend;

    #[derive(Default)]
    struct Ear(Mutex<Option<MediaStatus>>);

    impl Hears for Ear {
        fn receiver(self: Arc<Self>, _: ReceiverStatus) {}
        fn media(self: Arc<Self>, status: Option<MediaStatus>) {
            *lock(&self.0) = status;
        }
        fn lost(self: Arc<Self>) {}
    }

    fn link(host: &str, port: i32) -> (Arc<Ear>, Arc<Link<Ear>>) {
        let peer = Peer {
            id: "live".into(),
            name: "live".into(),
            hosts: vec![host.into()],
            port,
            kind: String::new(),
            guest: false,
            cast: true,
            in_use: false,
            old: false,
            forgot: false,
        };
        let (ear, work) = (Arc::new(Ear::default()), Worker::new(tokio::runtime::Handle::current()));
        let link = Link::new(peer, Arc::downgrade(&ear), work, Pace(1));
        (ear, link)
    }

    async fn how_it_is(link: &Link<Ear>) -> ReceiverStatus {
        link.connect().await.expect("a line");
        let said = link.receiver(protocol::get_status).get().await.expect("answered");
        protocol::receiver_status(&said).expect("read").expect("a status")
    }

    async fn plays(ear: &Ear, link: &Link<Ear>, url: &str, volume: f64) {
        link.connect().await.expect("a line");
        // Before anything's heard.
        link.receiver(|n| protocol::set_volume(n, volume)).get().await.expect("turned down");
        link.open().await.expect("launched");
        let item = |key: &str| Item {
            key: key.into(),
            url: url.into(),
            content_type: "audio/flac".into(),
            title: "Seiðr test".into(),
            ..Item::default()
        };
        let items = [item("test|1"), item("test|2")];
        let load = |n| protocol::queue_load(n, &items, true, 0.0, false);
        link.media_within(Duration::from_secs(20), load).get().await;
        let state = lock(&ear.0).as_ref().map(|s| s.player_state.clone());
        let session = link.session();
        let ids = match session {
            Some(s) => link.media(|n| protocol::queue_item_ids(n, s)).get().await.map(|a| protocol::item_ids(&a)),
            None => None,
        };
        tokio::time::sleep(Duration::from_secs(if volume > 0.0 { 4 } else { 0 })).await;
        link.stop().await;
        println!("{state:?}, {ids:?}");
        assert!(matches!(state.as_deref(), Some("PLAYING" | "BUFFERING")), "{state:?}");
        assert_eq!(ids.map(|i| i.len()), Some(2));
    }

    // CON-154
    #[tokio::test]
    #[ignore = "needs a real device: SEIDR_TEST_CAST=host[:port]"]
    async fn a_real_one() {
        let Ok(target) = std::env::var("SEIDR_TEST_CAST") else { return };
        let (host, port) = target.split_once(':').unwrap_or((&target, "8009"));
        let (ear, link) = link(host, port.parse().expect("a port"));
        println!("{:?}", how_it_is(&link).await);
        if let Ok(url) = std::env::var("SEIDR_TEST_CAST_URL") {
            let volume = std::env::var("SEIDR_TEST_CAST_VOLUME").ok().and_then(|v| v.parse().ok());
            plays(&ear, &link, &url, volume.unwrap_or(0.1)).await;
        }
    }

    /// The same on a pretend one, so it's known to work when there's a real one to try.
    #[tokio::test]
    async fn a_pretend_one() {
        let p = Pretend::start(1.0).await;
        let (ear, link) = link("127.0.0.1", p.address.port().into());
        assert_eq!(how_it_is(&link).await.step, Some(0.05));
        assert!(!p.is_running(), "asking launches nothing");
        plays(&ear, &link, "http://127.0.0.1:1/x", 0.0).await;
        assert!(!p.is_running() && p.volume() == 0.0);
    }
}
