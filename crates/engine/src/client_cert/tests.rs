//! With files made by `openssl pkcs12 -export` (`client`: AES and SHA-256; `-legacy`: RC2, 3DES and SHA-1), password `secret`.

use rustls::RootCertStore;
use rustls::crypto::ring;
use rustls::server::WebPkiClientVerifier;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;
use crate::engine::{Dirs, Pace, Setup};
use crate::server::tests::quick;
use crate::testing::{FakeKeys, until};
use crate::{Engine, session::Who};

const NOW: &[u8] = include_bytes!("../testdata/client.p12");
const LEGACY: &[u8] = include_bytes!("../testdata/client-legacy.p12");
const NO_KEY: &[u8] = include_bytes!("../testdata/client-nokey.p12");
const OPEN: &[u8] = include_bytes!("../testdata/client-open.p12");
const AUTHORITY: &[u8] = include_bytes!("../testdata/client-ca.der");
const SERVER: &[u8] = include_bytes!("../testdata/cert.der");
const SERVER_KEY: &[u8] = include_bytes!("../testdata/key.der");

// ACC-079, ACC-080
#[test]
fn both_kinds_of_file_open_and_what_goes_wrong_is_told_apart() {
    let read = |bytes, password, file| parse(bytes, password, file).map(|k| (k.label, k.chain.len()));
    assert_eq!(read(NOW, "secret", Some("x.p12")), Ok(("ann, laptop".into(), 2)));
    // No common name: the file's.
    assert_eq!(read(LEGACY, "secret", Some("x.p12")), Ok(("x.p12".into(), 1)));
    assert_eq!(read(LEGACY, "secret", None), Ok(("certificate".into(), 1)));
    assert_eq!(read(OPEN, "", None), Ok(("ann, laptop".into(), 1)));
    for file in [NOW, LEGACY, NO_KEY] {
        for wrong in ["", "Secret"] {
            assert_eq!(read(file, wrong, None), Err(Unusable::Password));
        }
    }
    assert_eq!(read(NO_KEY, "secret", None), Err(Unusable::NoKey));
    let big = vec![0x30; MOST + 1];
    for junk in [&b""[..], b"\xff\xd8\xff\xe0\0\x10JFIF", &NOW[..200], AUTHORITY, &big] {
        assert_eq!(read(junk, "secret", None), Err(Unusable::Unreadable));
    }
}

// ACC-085
#[test]
fn a_link_has_the_file_and_its_password() {
    let link = |p12: &str| format!("seidr-cert://client-cert?p12={p12}&password=se%26cret");
    let file = URL_SAFE_NO_PAD.encode(NOW);
    assert_eq!(in_link(&link(&file)), Some((NOW.to_vec(), "se&cret".into())));
    assert!(in_link(&format!("seidr-cert://client-cert?p12={file}")).is_some_and(|(_, p)| p.is_empty()));
    for bad in [
        "seidr-cert://client-cert",
        "https://client-cert/?p12=AAAA",
        "seidr-cert://other?p12=AAAA",
        &link("***"),
        "",
        &link(&"A".repeat(MOST * 2)),
    ] {
        assert!(in_link(bad).is_none(), "{}", &bad[..bad.len().min(60)]);
    }
}

/// Lets in only whoever has a certificate `authority` signed. The names of those who came, `None` for one without.
async fn server(authority: &'static [u8]) -> (String, Arc<Mutex<Vec<bool>>>) {
    #[expect(deprecated)]
    let provider = Arc::new(ring::default_provider());
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_slice(authority)).expect("an authority");
    let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_client_cert_verifier(verifier.allow_unauthenticated().build().expect("a verifier"))
        .with_single_cert(vec![CertificateDer::from_slice(SERVER)], PrivatePkcs8KeyDer::from(SERVER_KEY).into())
        .expect("a certificate");
    let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let url = format!("https://127.0.0.1:{}", listener.local_addr().expect("address").port());
    let came = Arc::new(Mutex::new(vec![]));
    let seen = came.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let Ok(mut s) = tls.accept(socket).await else { continue };
            let _ = s.read(&mut [0; 4096]).await;
            let known = s.get_ref().1.peer_certificates().is_some();
            lock(&seen).push(known);
            let body = r#"{"subsonic-response":{"status":"ok","version":"1.16.1"}}"#;
            let status = if known { 200 } else { 403 };
            let answer = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = s.write_all(answer.as_bytes()).await;
            let _ = s.shutdown().await;
        }
    });
    (url, came)
}

fn start(dir: &std::path::Path, keys: &Arc<FakeKeys>) -> Engine {
    #[expect(deprecated)]
    let provider = Arc::new(ring::default_provider());
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_slice(SERVER)).expect("trusted");
    let tls = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    let dirs = Dirs { data: dir.join("data"), cache: dir.join("cache") };
    let setup = Setup { limits: quick(), pace: Pace(50), tls, ..Setup::new(dirs, "test", keys.clone()) };
    Engine::start(setup).expect("starts")
}

async fn pings(e: &Engine, url: &str) -> bool {
    let who = Who::trying(seidr_core::server::Login::new(url, "ann", "x"));
    e.clients.of(&who).strict.ping().await.is_ok()
}

// ACC-076, ACC-077, ACC-081 to ACC-084
#[tokio::test(flavor = "multi_thread")]
async fn the_server_that_asks_is_shown_it_and_nobody_else() {
    let (dir, keys) = (tempfile::tempdir().expect("folder"), FakeKeys::open());
    let ((ours, came), (theirs, strangers)) = (server(AUTHORITY).await, server(SERVER).await);
    let e = start(dir.path(), &keys);
    let cert = e.client_cert.clone();
    assert!(!*cert.wanted().borrow());
    assert!(!pings(&e, &ours).await);
    assert!(*cert.wanted().borrow() && cert.may_offer() && !cert.may_offer(), "offered once");

    // A link does nothing until it's agreed to, and tells nothing of itself.
    let link = format!("seidr-cert://client-cert?p12={}&password=secret", URL_SAFE_NO_PAD.encode(NOW));
    let offered = e.client_cert.read_link(link).await.expect("reads");
    assert_eq!((offered.name.as_str(), format!("{offered:?}").as_str()), ("ann, laptop", "Offered(…)"));
    assert!(cert.chosen().borrow().is_none() && !pings(&e, &ours).await);
    let mut syncs = e.bus.syncs();
    assert_eq!(cert.accept(offered).await.as_deref(), Ok("ann, laptop"));
    assert!(tokio::time::timeout(std::time::Duration::from_secs(10), syncs.next()).await.is_ok(), "it syncs");
    assert!(!*cert.wanted().borrow());
    // At once, on connections of its own.
    lock(&came).clear();
    assert!(pings(&e, &ours).await && pings(&e, &ours).await);
    e.http.public(&ours.parse().expect("address")).await.expect("answers");
    assert_eq!(*lock(&came), [true, true, false], "the public client has none");
    // One that names another authority isn't shown it, and that isn't wanting one.
    assert!(!pings(&e, &theirs).await);
    assert_eq!(*lock(&strangers), [false]);
    assert!(!*cert.wanted().borrow());
    // A file that's no good leaves it as it was.
    let bad = cert.import(LEGACY.to_vec(), "wrong".into(), None).await;
    assert_eq!((bad, cert.chosen().borrow().as_deref()), (Err(Unusable::Password), Some("ann, laptop")));

    // Kept, but for the file's password; and a request made before the keyring opens waits for it.
    e.accounts.secrets().settled().await;
    drop((cert, e));
    keys.wait();
    let e = start(dir.path(), &keys);
    assert_eq!(e.client_cert.chosen().borrow().as_deref(), Some("ann, laptop"));
    let (e, first) = (Arc::new(e), ours.clone());
    let ping = tokio::spawn({
        let e = e.clone();
        async move { pings(&e, &first).await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(!ping.is_finished());
    keys.give(1);
    assert!(ping.await.expect("ran"));

    // Stopped.
    e.client_cert.clear().await;
    assert!(!pings(&e, &ours).await && *e.client_cert.wanted().borrow());
    assert_eq!(e.accounts.secrets().get(NAME).await, Ok(None));
}

// ACC-081: a keyring that's shut keeps it; one that's been replaced has lost it.
#[tokio::test(flavor = "multi_thread")]
async fn its_only_forgotten_when_its_gone() {
    let (dir, keys) = (tempfile::tempdir().expect("folder"), FakeKeys::open());
    let (url, _) = server(AUTHORITY).await;
    let e = start(dir.path(), &keys);
    e.client_cert.import(NOW.to_vec(), "secret".into(), None).await.expect("imports");
    e.accounts.secrets().settled().await;
    drop(e);
    keys.refuse();
    let e = start(dir.path(), &keys);
    assert!(!pings(&e, &url).await, "it isn't there to show");
    assert!(e.client_cert.chosen().borrow().is_some() && !*e.client_cert.wanted().borrow());
    keys.give(1);
    e.accounts.secrets().clone().try_again().await;
    until("it's back", || e.client_cert.is_loaded()).await;
    assert!(pings(&e, &url).await);
    drop(e);
    keys.give(2);
    let e = start(dir.path(), &keys);
    let mut chosen = e.client_cert.chosen();
    chosen.wait_for(Option::is_none).await.expect("forgotten");
}
