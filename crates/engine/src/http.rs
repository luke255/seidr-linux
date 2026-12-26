//! The two network clients, and the only place that sees `reqwest`: its errors and responses print addresses, and ours
//! have logins in them.

use std::error::Error as StdError;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use bytes::Bytes;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, LOCATION};
use reqwest::{Client, ClientBuilder, Method, Response, StatusCode, redirect};
use rustls::ClientConfig;
use rustls::client::{ResolvesClientCert, Resumption};
use rustls::crypto::ring;
use rustls::sign::CertifiedKey;
use rustls_platform_verifier::BuilderVerifierExt;
use seidr_core::server::{Error, Signed, Tls, Why};
use tokio::sync::watch;
use url::Url;

use crate::lock;

const CONNECT: Duration = Duration::from_secs(8);
/// As OkHttp has it.
const MOST_REDIRECTS: usize = 20;
/// Far more than any reply: a server can't fill the memory.
const MOST: usize = 256 * 1024 * 1024;

/// Which kind of request, which is mostly how long to wait for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum For {
    /// 30 seconds without a byte is too long.
    Screens,
    /// 60 seconds.
    Truth,
    /// 60 seconds, and as it is on the server, never compressed: streams, downloads, events.
    Media,
}

/// How long each waits. Tests shorten it.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub connect: Duration,
    pub screens: Duration,
    pub truth: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits { connect: CONNECT, screens: Duration::from_secs(30), truth: Duration::from_secs(60) }
    }
}

struct Set {
    screens: Client,
    truth: Client,
    media: Client,
    /// As `truth`, for writes, whose redirects are followed by hand.
    writes: Client,
    /// The same for Navidrome's own API, with a page's patience.
    native: Client,
}

pub struct Http {
    agent: String,
    limits: Limits,
    /// What the user's server is shown, and trusted by.
    tls: Mutex<ClientConfig>,
    server: RwLock<Arc<Set>>,
    age: AtomicU64,
    /// Requests wait while there's a certificate still to come from the keyring.
    held: watch::Sender<bool>,
    public: Client,
}

/// A redirect from https to http would put the login, which is in every address, on the wire for anyone to read.
#[derive(Debug)]
struct Downgrade;

impl fmt::Display for Downgrade {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("The server redirects from https to http")
    }
}

impl StdError for Downgrade {}

fn downgrades(from: &Url, to: &Url) -> bool {
    from.scheme() == "https" && to.scheme() != "https"
}

/// The same server still: its host, on the same port or gone from http to https.
fn same_place(from: &Url, to: &Url) -> bool {
    let port = from.port_or_known_default() == to.port_or_known_default();
    from.host_str() == to.host_str() && (port || (from.scheme() == "http" && to.scheme() == "https"))
}

/// Has no certificate, whatever the rest of the settings came with.
#[derive(Debug)]
struct NoCertificate;

impl ResolvesClientCert for NoCertificate {
    fn resolve(&self, _: &[&[u8]], _: &[rustls::SignatureScheme]) -> Option<Arc<CertifiedKey>> {
        None
    }

    fn has_certs(&self) -> bool {
        false
    }
}

fn follow(attempt: redirect::Attempt<'_>) -> redirect::Action {
    if attempt.previous().last().is_some_and(|from| downgrades(from, attempt.url())) {
        attempt.error(Downgrade)
    } else if attempt.previous().len() > MOST_REDIRECTS {
        attempt.error("too many redirects")
    } else {
        attempt.follow()
    }
}

/// Trusts what the system does. No certificate of ours is shown.
pub fn system_tls() -> ClientConfig {
    #[expect(deprecated, reason = "it lacks post-quantum keys, which hardly any home server has; the rest is sound")]
    let provider = Arc::new(ring::default_provider());
    let builder = || {
        let b = ClientConfig::builder_with_provider(provider.clone()).with_safe_default_protocol_versions();
        b.expect("ring has the default versions")
    };
    match builder().with_platform_verifier() {
        Ok(b) => b.with_no_client_auth(),
        Err(e) => {
            // A home server over http still works.
            log::warn!("no certificates to check https by: {e}");
            builder().with_root_certificates(rustls::RootCertStore::empty()).with_no_client_auth()
        }
    }
}

/// `url` is plain http to somewhere on the open internet, where anyone on the way could read the password. A name that
/// can't be found is no reason to worry: signing in will say so.
pub async fn exposed(url: &str) -> bool {
    let Some(url) = Url::parse(url).ok().filter(|u| u.scheme() == "http") else { return false };
    let port = url.port_or_known_default().unwrap_or(80);
    let mut found = match url.host() {
        Some(url::Host::Domain(name)) => match tokio::net::lookup_host((name, port)).await {
            Ok(found) => found.map(|a| a.ip()).collect::<Vec<_>>(),
            Err(_) => return false,
        },
        Some(url::Host::Ipv4(ip)) => vec![ip.into()],
        Some(url::Host::Ipv6(ip)) => vec![ip.into()],
        None => return false,
    }
    .into_iter();
    found.any(|ip| !seidr_core::address::is_private(ip))
}

impl Http {
    /// `agent` is `Seidr/<version>`: some proxies turn away a client with no name.
    pub fn new(agent: String, limits: Limits, tls: ClientConfig) -> Http {
        let mut bare = tls.clone();
        bare.client_auth_cert_resolver = Arc::new(NoCertificate);
        // Nor a session that was begun with one.
        bare.resumption = Resumption::default();
        let public = client(&agent, limits.connect, limits.screens, bare).redirect(redirect::Policy::custom(follow));
        let server = RwLock::new(Arc::new(Set::new(&agent, limits, &tls)));
        Http {
            public: build(public),
            agent,
            limits,
            tls: Mutex::new(tls),
            server,
            age: AtomicU64::default(),
            held: watch::Sender::default(),
        }
    }

    /// Uses `tls` for the user's server from now on ([`crate::client_cert`]). Pass a fresh one, as a session resumed
    /// from an old one would skip the certificate.
    pub fn set_tls(&self, tls: ClientConfig) {
        *lock(&self.tls) = tls;
        self.renew();
    }

    /// Leaves the open connections behind. After a sleep or a change of network they may be dead without knowing it, and
    /// each would cost a whole time limit. What's under way carries on, but [`Http::age`] says it's from before.
    pub fn renew(&self) {
        self.age.fetch_add(1, Ordering::SeqCst);
        let set = Arc::new(Set::new(&self.agent, self.limits, &lock(&self.tls)));
        *self.server.write().unwrap_or_else(std::sync::PoisonError::into_inner) = set;
    }

    /// How many times it's been renewed. A request that fails after that says nothing of the server as it is now.
    pub fn age(&self) -> u64 {
        self.age.load(Ordering::SeqCst)
    }

    pub(crate) fn hold(&self, on: bool) {
        self.held.send_replace(on);
    }

    async fn set(&self) -> Arc<Set> {
        // An error would mean this has gone, and it hasn't.
        let _ = self.held.subscribe().wait_for(|held| !held).await;
        self.server.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    /// Fetches from the user's server.
    pub async fn get(&self, what: For, from: &Signed, headers: &[(&str, &str)]) -> Result<Reply, Error> {
        let set = self.set().await;
        let client = match what {
            For::Screens => &set.screens,
            For::Truth => &set.truth,
            For::Media => &set.media,
        };
        let sent = client.get(from.expose().clone()).headers(header_map(headers)).send().await;
        sent.map(Reply).map_err(|e| trouble(e, true))
    }

    /// Sends something to the user's server. A redirect gets the same request, body and all: the usual way turns a POST
    /// into a GET without its fields, which the server would refuse, and a refused play is thrown away.
    pub async fn send(
        &self,
        method: Method,
        to: &Signed,
        headers: &[(&str, &str)],
        body: Option<(&str, Vec<u8>)>,
    ) -> Result<Reply, Error> {
        by_hand(&self.set().await.writes, (method, to), headers, body, false).await
    }

    /// Asks Navidrome's own API. The password or the token goes with it, in the body or a header, so it's never
    /// repeated to another address: a sign-in page in front of the server redirects there.
    pub async fn native(
        &self,
        method: Method,
        to: &Signed,
        headers: &[(&str, &str)],
        body: Option<(&str, Vec<u8>)>,
    ) -> Result<Reply, Error> {
        let set = self.set().await;
        let client = if method == Method::GET { &set.native } else { &set.writes };
        by_hand(client, (method, to), headers, body, true).await
    }

    /// Anywhere that isn't the user's server: it never shows a certificate, nor sends a login.
    pub async fn public(&self, from: &Url) -> Result<Reply, Error> {
        self.public.get(from.clone()).send().await.map(Reply).map_err(|e| trouble(e, true))
    }
}

/// `stay`: a redirect to somewhere else is an error.
async fn by_hand(
    client: &Client,
    (method, to): (Method, &Signed),
    headers: &[(&str, &str)],
    body: Option<(&str, Vec<u8>)>,
    stay: bool,
) -> Result<Reply, Error> {
    let mut headers = header_map(headers);
    let body = body.map(|(kind, body)| {
        if let Ok(kind) = HeaderValue::from_str(kind) {
            headers.insert(CONTENT_TYPE, kind);
        }
        Bytes::from(body)
    });
    let mut to = to.expose().clone();
    for _ in 0..=MOST_REDIRECTS {
        let mut request = client.request(method.clone(), to.clone()).headers(headers.clone());
        if let Some(body) = &body {
            request = request.body(body.clone());
        }
        let reply = request.send().await.map_err(|e| trouble(e, true))?;
        let next = (reply.status().is_redirection() && reply.status() != StatusCode::NOT_MODIFIED)
            .then(|| reply.headers().get(LOCATION)?.to_str().ok().and_then(|l| to.join(l).ok()))
            .flatten();
        match next {
            None => return Ok(Reply(reply)),
            Some(next) if downgrades(&to, &next) => return Err(out_of_reach(Why::Downgrade, false)),
            // What's there is a page to sign in on, or something else that isn't the server.
            Some(next) if stay && !same_place(&to, &next) => return Err(out_of_reach(Why::WebPage, false)),
            Some(next) => to = next,
        }
    }
    Err(out_of_reach(Why::Broken("too many redirects".into()), false))
}

impl Set {
    fn new(agent: &str, limits: Limits, tls: &ClientConfig) -> Set {
        let make = |wait| client(agent, limits.connect, wait, tls.clone()).redirect(redirect::Policy::custom(follow));
        Set {
            screens: build(make(limits.screens)),
            truth: build(make(limits.truth)),
            media: build(make(limits.truth).no_gzip()),
            writes: build(make(limits.truth).redirect(redirect::Policy::none())),
            native: build(make(limits.screens).redirect(redirect::Policy::none())),
        }
    }
}

fn client(agent: &str, connect: Duration, wait: Duration, mut tls: ClientConfig) -> ClientBuilder {
    tls.alpn_protocols = vec!["h2".into(), "http/1.1".into()];
    // No Referer: it would hand the address we came from, login and all, to wherever a redirect leads.
    Client::builder()
        .user_agent(agent)
        .connect_timeout(connect)
        .read_timeout(wait)
        .referer(false)
        .tls_backend_preconfigured(tls)
}

fn build(b: ClientBuilder) -> Client {
    // It fails only on a header or a TLS version it can't use, and ours are fixed.
    b.build().expect("an HTTP client")
}

fn header_map(headers: &[(&str, &str)]) -> HeaderMap {
    let mut out = HeaderMap::new();
    for (name, value) in headers {
        if let (Ok(name), Ok(mut value)) = (HeaderName::from_bytes(name.as_bytes()), HeaderValue::from_str(value)) {
            value.set_sensitive(true);
            out.append(name, value);
        }
    }
    out
}

fn out_of_reach(why: Why, sent: bool) -> Error {
    Error::OutOfReach { why, sent }
}

fn about(e: &rustls::Error) -> Tls {
    use rustls::AlertDescription as Said;
    match e {
        rustls::Error::InvalidCertificate(_) => Tls::Theirs,
        rustls::Error::AlertReceived(
            Said::CertificateRequired
            | Said::BadCertificate
            | Said::UnsupportedCertificate
            | Said::CertificateRevoked
            | Said::CertificateExpired
            | Said::CertificateUnknown
            | Said::UnknownCA
            | Said::AccessDenied,
        ) => Tls::Ours,
        _ => Tls::Other,
    }
}

/// Ours, and without the address.
fn trouble(e: reqwest::Error, sent: bool) -> Error {
    let sent = sent && !e.is_connect() && !e.is_builder();
    let timeout = e.is_timeout();
    let connect = e.is_connect();
    // The innermost cause says the most, and is never reqwest's own.
    let mut cause = None;
    let mut next = e.source();
    while let Some(now) = next {
        if now.is::<Downgrade>() {
            return out_of_reach(Why::Downgrade, false);
        }
        if let Some(tls) = now.downcast_ref::<rustls::Error>() {
            return out_of_reach(Why::Tls(about(tls), tls.to_string()), sent);
        }
        if !now.is::<reqwest::Error>() {
            cause = Some(now.to_string());
        }
        // What an io::Error wraps isn't its `source`, which goes straight on to that one's.
        let wrapped = now.downcast_ref::<std::io::Error>().and_then(std::io::Error::get_ref);
        next = wrapped.map(|w| w as &(dyn StdError + 'static)).or_else(|| now.source());
    }
    let why = match cause {
        _ if timeout => Why::Timeout,
        _ if connect => Why::Connect,
        Some(cause) => Why::Broken(cause),
        None => Why::Broken("the connection broke".into()),
    };
    out_of_reach(why, sent)
}

/// What came back, its body still to be read.
pub struct Reply(Response);

/// The status alone.
impl fmt::Debug for Reply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Reply({})", self.status())
    }
}

impl Reply {
    pub fn status(&self) -> u16 {
        self.0.status().as_u16()
    }

    pub fn is_ok(&self) -> bool {
        self.0.status().is_success()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.0.headers().get(name)?.to_str().ok()
    }

    /// The type without its parameters, lowercased: `text/html`.
    pub fn kind(&self) -> String {
        let kind = self.header("content-type").unwrap_or_default();
        kind.split(';').next().unwrap_or_default().trim().to_ascii_lowercase()
    }

    pub fn length(&self) -> Option<u64> {
        self.0.content_length()
    }

    /// The next piece, or None at the end.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, Error> {
        self.0.chunk().await.map_err(|e| trouble(e, true))
    }

    /// All of it.
    pub async fn body(self) -> Result<Vec<u8>, Error> {
        let body = self.up_to(MOST + 1).await?;
        if body.len() > MOST { Err(out_of_reach(Why::Garbled, true)) } else { Ok(body) }
    }

    /// At most `most` bytes of it, however few come at once. The rest is never fetched.
    pub async fn up_to(mut self, most: usize) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        while out.len() < most {
            let Some(piece) = self.chunk().await? else { break };
            out.extend_from_slice(&piece[..piece.len().min(most - out.len())]);
        }
        Ok(out)
    }
}
