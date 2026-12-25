//! A client certificate (mutual TLS), for a server behind a proxy that asks for one. It comes from a .p12 file; its key and
//! chain are kept with the passwords, never the file's own password. Android's `ClientCert.kt`.
//!
//! Only the user's own server is ever shown it, and only if it names no authorities or the one that signed it.

use std::fmt;
use std::sync::{Arc, Mutex, RwLock};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use p12_keystore::{Pkcs12Archive, error::Error as P12};
use rustls::ClientConfig;
use rustls::client::{ResolvesClientCert, Resumption};
use rustls::crypto::ring::sign::any_supported_type;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::sign::CertifiedKey;
use seidr_core::server::Secret;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use url::Url;
use x509_parser::prelude::{FromDer, X509Certificate};

use crate::db::{Prefs, Store};
use crate::http::Http;
use crate::lock;
use crate::secrets::Secrets;
use crate::task::Worker;

/// The secret, and in `Device` the certificate's name, so it's known there's one before the keyring opens.
const NAME: &str = "client_cert";
/// A certificate file is a few kilobytes; anything this big isn't one.
pub const MOST: usize = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unusable {
    Password,
    /// A certificate without its private key.
    NoKey,
    Unreadable,
}

/// What a `seidr-cert:` link offers. Any web page can open one, so it's nothing until somebody agrees.
pub struct Offered {
    /// Whose it is.
    pub name: String,
    parsed: Kept,
}

/// It holds a private key.
impl fmt::Debug for Offered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Offered(…)")
    }
}

/// As it's kept: a PKCS#8 key and the chain, its own certificate first, all in base64.
#[derive(Clone, Serialize, Deserialize)]
struct Kept {
    label: String,
    key: String,
    chain: Vec<String>,
}

/// Ready to show, and who signed each of the chain.
struct Loaded {
    key: Arc<CertifiedKey>,
    issuers: Vec<Vec<u8>>,
}

#[derive(Default)]
struct Shown {
    loaded: RwLock<Option<Arc<Loaded>>>,
    chosen: watch::Sender<Option<String>>,
    wanted: watch::Sender<bool>,
}

/// It asks this at each handshake.
impl fmt::Debug for Shown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Shown(…)")
    }
}

impl ResolvesClientCert for Shown {
    fn resolve(&self, authorities: &[&[u8]], _: &[rustls::SignatureScheme]) -> Option<Arc<CertifiedKey>> {
        let loaded = self.loaded.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        match loaded {
            Some(l) => (authorities.is_empty() || l.issuers.iter().any(|i| authorities.contains(&i.as_slice())))
                .then(|| l.key.clone()),
            None => {
                if self.chosen.borrow().is_none() {
                    self.wanted.send_replace(true);
                }
                None
            }
        }
    }

    fn has_certs(&self) -> bool {
        true
    }
}

pub struct ClientCert {
    shown: Arc<Shown>,
    base: ClientConfig,
    http: Arc<Http>,
    prefs: Prefs,
    secrets: Arc<Secrets>,
    work: Worker,
    /// Everything that failed for want of it tries again.
    changed: Box<dyn Fn() + Send + Sync>,
    /// One change at a time.
    turn: tokio::sync::Mutex<()>,
    /// Offered once: from then on it's for somebody to do by hand.
    asked: Mutex<bool>,
}

fn key_and_chain(kept: &Kept) -> Option<Loaded> {
    let key = PrivatePkcs8KeyDer::from(STANDARD.decode(&kept.key).ok()?);
    let key = any_supported_type(&PrivateKeyDer::Pkcs8(key)).ok()?;
    let chain: Vec<_> = kept.chain.iter().map(|c| STANDARD.decode(c).ok()).collect::<Option<_>>()?;
    let issuers = chain.iter().map(|c| Some(certificate(c)?.issuer().as_raw().to_vec())).collect::<Option<_>>()?;
    let key = CertifiedKey::new(chain.into_iter().map(CertificateDer::from).collect(), key);
    key.keys_match().ok()?;
    Some(Loaded { key: Arc::new(key), issuers })
}

fn certificate(der: &[u8]) -> Option<X509Certificate<'_>> {
    X509Certificate::from_der(der).ok().map(|(_, c)| c)
}

/// What's in a .p12 file. Slow on purpose: deriving its key is.
fn parse(bytes: &[u8], password: &str, file: Option<&str>) -> Result<Kept, Unusable> {
    if bytes.is_empty() || bytes.len() > MOST {
        return Err(Unusable::Unreadable);
    }
    let all = Pkcs12Archive::from_pkcs12(bytes, password).map_err(|e| match e {
        // The last two are what's left of a wrong password in a file with nothing to check it by.
        P12::MacError(_) | P12::UnpadError | P12::Pkcs5Error(_) => Unusable::Password,
        _ => Unusable::Unreadable,
    })?;
    if all.keys.is_empty() {
        return Err(Unusable::NoKey);
    }
    let certs: Vec<&[u8]> = all.certs.iter().map(|c| c.cert.as_der()).collect();
    let found = all.keys.iter().find_map(|k| {
        // Its own is whichever has the same key, whatever the file calls them.
        let own = certs.iter().find(|c| {
            let one =
                Kept { label: String::new(), key: STANDARD.encode(k.key.as_der()), chain: vec![STANDARD.encode(c)] };
            key_and_chain(&one).is_some()
        })?;
        let mut chain = vec![*own];
        while let Some(last) = chain.last().and_then(|c| certificate(c))
            && let Some(next) = certs.iter().find(|c| {
                !chain.contains(c) && certificate(c).is_some_and(|c| c.subject().as_raw() == last.issuer().as_raw())
            })
        {
            chain.push(next);
        }
        let label = certificate(own)
            .and_then(|c| c.subject().iter_common_name().last()?.as_str().ok().map(|n| n.trim().to_owned()))
            .filter(|n| !n.is_empty())
            .or_else(|| file.map(str::to_owned));
        Some(Kept {
            label: label.unwrap_or_else(|| "certificate".into()),
            key: STANDARD.encode(k.key.as_der()),
            chain: chain.into_iter().map(|c| STANDARD.encode(c)).collect(),
        })
    });
    found.ok_or(Unusable::Unreadable)
}

/// The file and password in `seidr-cert://client-cert?p12=<base64url>&password=<password>`.
fn in_link(link: &str) -> Option<(Vec<u8>, String)> {
    // Room for base64, and for what's written as %3D.
    if link.len() > MOST * 2 {
        return None;
    }
    let link = Url::parse(link).ok().filter(|u| (u.scheme(), u.host_str()) == ("seidr-cert", Some("client-cert")))?;
    let get = |name: &str| link.query_pairs().find(|(n, _)| n == name).map(|(_, v)| v.into_owned());
    let file = URL_SAFE_NO_PAD.decode(get("p12")?.trim_end_matches('=')).ok()?;
    Some((file, get("password").unwrap_or_default()))
}

impl ClientCert {
    /// `tls` is what the user's server is trusted by. Requests wait for the certificate if there's one to load.
    pub(crate) fn start(
        http: Arc<Http>,
        base: ClientConfig,
        prefs: Prefs,
        secrets: Arc<Secrets>,
        work: Worker,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Arc<ClientCert> {
        let chosen = prefs.get(Store::Device, NAME);
        let shown = Arc::new(Shown { chosen: watch::Sender::new(chosen.clone()), ..Shown::default() });
        let me = Arc::new(ClientCert {
            shown,
            base,
            http,
            prefs,
            secrets,
            work,
            changed: Box::new(changed),
            turn: tokio::sync::Mutex::default(),
            asked: Mutex::default(),
        });
        me.renew();
        if chosen.is_some() {
            me.http.hold(true);
            let it = me.clone();
            me.work.spawn(async move { it.load().await }).detach();
        }
        me
    }

    /// The name of the certificate in use.
    pub fn chosen(&self) -> watch::Receiver<Option<String>> {
        self.shown.chosen.subscribe()
    }

    /// The server has asked for a certificate, and there's none. True until [`ClientCert::offered`].
    pub fn wanted(&self) -> watch::Receiver<bool> {
        self.shown.wanted.subscribe()
    }

    /// Whether to offer to import one now that it's [`ClientCert::wanted`]: only once until Seiðr's started again.
    pub fn may_offer(&self) -> bool {
        !std::mem::replace(&mut *lock(&self.asked), true) && self.shown.chosen.borrow().is_none()
    }

    /// New settings, as a session resumed from the old ones would go without the certificate, and new connections.
    fn renew(&self) {
        let mut tls = self.base.clone();
        tls.client_auth_cert_resolver = self.shown.clone();
        tls.resumption = Resumption::default();
        self.http.set_tls(tls);
    }

    async fn load(&self) {
        let mut keyring = self.secrets.keyring();
        loop {
            keyring.mark_unchanged();
            let got = self.secrets.get(NAME).await;
            let turn = self.turn.lock().await;
            // Unless another's been chosen meanwhile, or it's been taken away.
            let settled = self.shown.chosen.borrow().is_none() || self.is_loaded();
            if let (false, Ok(kept)) = (settled, &got) {
                let kept = kept.as_ref().and_then(|s| serde_json::from_str::<Kept>(s.expose()).ok());
                match kept.as_ref().and_then(key_and_chain) {
                    Some(loaded) => self.set(Some(loaded)),
                    None => {
                        log::warn!("the client certificate won't load: forgetting it");
                        self.forget().await;
                    }
                }
                self.renew();
                (self.changed)();
            }
            drop(turn);
            self.http.hold(false);
            // If it couldn't be read it's still there, for when the keyring opens.
            if settled || got.is_ok() || keyring.changed().await.is_err() {
                return;
            }
        }
    }

    fn is_loaded(&self) -> bool {
        self.shown.loaded.read().unwrap_or_else(std::sync::PoisonError::into_inner).is_some()
    }

    fn set(&self, to: Option<Loaded>) {
        *self.shown.loaded.write().unwrap_or_else(std::sync::PoisonError::into_inner) = to.map(Arc::new);
    }

    /// Uses the certificate in a .p12 file from now on, in place of any other. Its name.
    pub async fn import(
        self: &Arc<Self>,
        bytes: Vec<u8>,
        password: String,
        file: Option<String>,
    ) -> Result<String, Unusable> {
        let kept = self.work.blocking(move || parse(&bytes, &password, file.as_deref())).await?;
        self.keep(kept).await
    }

    /// Reads a link. Nothing's changed: that's [`ClientCert::accept`].
    pub async fn read_link(&self, link: String) -> Result<Offered, Unusable> {
        let read = self.work.blocking(move || {
            let (file, password) = in_link(&link).ok_or(Unusable::Unreadable)?;
            parse(&file, &password, None)
        });
        read.await.map(|parsed| Offered { name: parsed.label.clone(), parsed })
    }

    pub async fn accept(self: &Arc<Self>, offered: Offered) -> Result<String, Unusable> {
        self.keep(offered.parsed).await
    }

    async fn keep(self: &Arc<Self>, kept: Kept) -> Result<String, Unusable> {
        // As it will be read back, before anything's replaced.
        let text = serde_json::to_string(&kept).map_err(|_| Unusable::Unreadable)?;
        let back = serde_json::from_str(&text).ok().as_ref().and_then(key_and_chain).ok_or(Unusable::Unreadable)?;
        let (me, name) = (self.clone(), kept.label.clone());
        let done = self.work.to_the_end(async move {
            let _turn = me.turn.lock().await;
            me.secrets.put(NAME, &Secret::new(text)).await;
            me.prefs.set(Store::Device, NAME, Some(&kept.label));
            me.set(Some(back));
            me.shown.chosen.send_replace(Some(kept.label));
            me.shown.wanted.send_replace(false);
            me.renew();
            me.http.hold(false);
            (me.changed)();
        });
        done.await;
        Ok(name)
    }

    /// Stops using it, and forgets it.
    pub async fn clear(self: &Arc<Self>) {
        let me = self.clone();
        let done = self.work.to_the_end(async move {
            let _turn = me.turn.lock().await;
            me.forget().await;
            me.renew();
            (me.changed)();
        });
        done.await;
    }

    async fn forget(&self) {
        self.set(None);
        self.prefs.set(Store::Device, NAME, None);
        self.shown.chosen.send_replace(None);
        self.secrets.remove(NAME).await;
    }
}

#[cfg(test)]
mod tests;
