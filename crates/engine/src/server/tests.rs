//! The client against a server that misbehaves. Each names the rows it's for.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use seidr_core::server::{AccountId, Login, PlaylistChange, Secret, Starred, Tls, md5};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::broadcast;

use super::*;
use crate::http::{Limits, system_tls};
use crate::testing::{Answer, Asked, Server, until};

pub(crate) const LISTS: &str = r#""playlists":{"playlist":[{"id":"p1","name":"One","songCount":2}]}"#;

/// Sooner than real ones, but with room for a busy computer to answer in.
pub(crate) fn quick() -> Limits {
    Limits { connect: Duration::from_secs(5), screens: Duration::from_secs(5), truth: Duration::from_secs(8) }
}

type Say = fn() -> Answer;

pub(crate) struct Set {
    clients: Clients,
    status: Arc<ServerStatus>,
    in_use: watch::Sender<InUse>,
    dir: tempfile::TempDir,
}

impl Set {
    pub(crate) fn new() -> Set {
        Set::with(system_tls())
    }

    fn with(tls: rustls::ClientConfig) -> Set {
        Set::made(tls, quick())
    }

    fn made(tls: rustls::ClientConfig, limits: Limits) -> Set {
        let dir = tempfile::tempdir().expect("folder");
        let in_use = watch::Sender::new(InUse::default());
        let status = Arc::new(ServerStatus::default());
        let http = Arc::new(Http::new("Seidr/test".into(), limits, tls));
        let dirs = (dir.path().join("responses"), dir.path().join("visitors"));
        let clients = Clients::new(http, status.clone(), in_use.subscribe(), dirs, "fixedsalt123".into());
        Set { clients, status, in_use, dir }
    }

    pub(crate) fn sign_in(&self, who: &Who) -> Arc<Client> {
        self.in_use.send_replace(InUse { account: Some(who.clone()), visitor: None });
        self.clients.now().expect("signed in")
    }
}

pub(crate) fn alice(url: &str) -> Who {
    account(url, "alice")
}

pub(crate) fn account(url: &str, name: &str) -> Who {
    Who::account(AccountId::new("main", name), Login::new(url, name, "sesame"))
}

async fn alone(answers: impl Fn(&Asked) -> Answer + Send + Sync + 'static) -> (Server, Set, Arc<Client>) {
    let server = Server::start(answers).await;
    let set = Set::new();
    let client = set.sign_in(&alice(&server.url()));
    (server, set, client)
}

/// Navidrome's sign-in, and `api` for the rest.
fn navidrome(api: impl Fn(&Asked) -> Answer + Send + Sync + 'static) -> impl Fn(&Asked) -> Answer + Send + Sync {
    let n = AtomicU32::new(0);
    move |a| match a.what() {
        "login" => Answer::json(format!(r#"{{"token":"t{}"}}"#, n.fetch_add(1, Ordering::SeqCst) + 1)),
        _ => api(a),
    }
}

// LIB-001, LIB-002
#[tokio::test]
async fn signs_every_request_afresh_under_a_path() {
    let (server, set, _) = alone(|_| Answer::ok(LISTS)).await;
    let client = set.sign_in(&alice(&format!("{}/music/", server.url())));
    client.screens.playlists().await.expect("answers");
    client.strict.playlists().await.expect("answers");
    client.strict.delete_playlist("p1").await.expect("answers");
    let asked = server.asked();
    assert_eq!(asked[0].path, "/music/rest/getPlaylists.view");
    let mut salts = vec![];
    for a in &asked {
        let f = |n: &str| a.query.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone()).expect(n);
        let salt = f("s");
        assert_eq!((salt.len(), f("t")), (16, md5(&format!("sesame{salt}"))));
        assert_eq!([f("u"), f("v"), f("c"), f("f")], ["alice", "1.16.1", "seidr", "json"]);
        assert_eq!(a.header("user-agent"), Some("Seidr/test"));
        assert!(!format!("{a:?}").contains("sesame"));
        salts.push(salt);
    }
    salts.dedup();
    assert_eq!(salts.len(), 3);
}

// LIB-001, LIB-015
#[tokio::test]
async fn with_nobody_signed_in_nothing_is_asked() {
    let set = Set::new();
    assert_eq!(set.clients.now().err(), Some(Error::NotSignedIn));
    assert!(set.status.online());
}

// LIB-003
#[tokio::test]
async fn writes_are_forms_and_as_long_as_they_like() {
    let (server, _set, client) = alone(|_| Answer::ok("")).await;
    let songs: Vec<String> = (0..2000).map(|n| format!("a-long-song-id-{n}")).collect();
    client.strict.replace_songs("p1", &songs).await.expect("done");
    let asked = server.last("createPlaylist");
    assert_eq!(asked.method, "POST");
    assert_eq!(asked.header("content-type"), Some("application/x-www-form-urlencoded"));
    let mut names: Vec<_> = asked.query.iter().map(|(n, _)| n.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["c", "f", "s", "t", "u", "v"]);
    let sent: Vec<_> = asked.form().into_iter().filter(|(n, _)| n == "songId").map(|(_, v)| v).collect();
    assert_eq!(sent, songs);
    let change = PlaylistChange { name: Some("Ålesund & co".into()), ..PlaylistChange::default() };
    client.strict.update_playlist("p1", &change).await.expect("done");
    assert_eq!(server.last("updatePlaylist").field("name").as_deref(), Some("Ålesund & co"));
    client.strict.star(Starred::Id("s1"), true).await.expect("done");
    assert_eq!(server.last("star").field("id").as_deref(), Some("s1"));
}

// LIB-007, LIB-008, LIB-010, LIB-011, SET-104
#[tokio::test]
async fn pages_fall_back_and_sync_never_does() {
    let (mut server, set, client) = alone(|_| Answer::ok(LISTS)).await;
    assert!(!client.screens.playlists().await.expect("answers").kept);
    server.down().await;
    let list = client.screens.playlists().await.expect("kept");
    assert!(list.kept && list[0].name == "One");
    assert!(!set.status.online());
    assert!(client.strict.playlists().await.expect_err("never kept").out_of_reach());
    // What was never seen can't be shown.
    assert!(client.screens.album("a").await.expect_err("nothing").out_of_reach());

    // After a restart it's still there.
    let again = Set {
        clients: Clients::new(
            client.line.http.clone(),
            set.status.clone(),
            set.in_use.subscribe(),
            (set.dir.path().join("responses"), set.dir.path().join("visitors")),
            "x".into(),
        ),
        ..Set::new()
    };
    assert!(again.clients.now().expect("signed in").screens.playlists().await.expect("kept").kept);

    // Known to be offline: at once, without asking.
    server.up().await;
    server.answer(|_| Answer::hang());
    let before = server.count("getPlaylists");
    assert!(client.screens.playlists().await.expect("kept").kept);
    assert_eq!(server.count("getPlaylists"), before);
}

// LIB-011, LIB-015. Android once took a proxy's 502 as the server's no, and threw plays away.
#[tokio::test]
async fn a_proxy_with_no_server_is_out_of_reach_never_a_refusal() {
    let (server, set, client) = alone(|_| Answer::ok(LISTS)).await;
    client.screens.playlists().await.expect("answers");
    for code in [502, 503, 504] {
        set.status.answered();
        server.answer(move |_| Answer::new(code, "text/html", "<html>Bad gateway"));
        assert!(client.screens.playlists().await.expect("kept").kept);
        assert!(!set.status.online());
        set.status.answered();
        let e = client.strict.scrobble("s", 1, true).await.expect_err("not there");
        assert!(e.out_of_reach() && !e.refused_for_good() && e.maybe_done(), "{e:?}");
        assert!(!set.status.online());
    }
    // Any other is the server's own trouble, and shows.
    set.status.failed();
    server.answer(|_| Answer::status(500));
    assert_eq!(client.strict.playlists().await.err(), Some(Error::Http(500)));
    assert!(set.status.online());
    assert_eq!(client.screens.playlists().await.err(), Some(Error::Http(500)));
}

#[tokio::test]
async fn what_isnt_the_servers_reply_is_neither_kept_nor_believed() {
    let (server, set, client) = alone(|_| Answer::ok(LISTS)).await;
    client.screens.playlists().await.expect("answers");
    let doubts = set.status.doubts();
    let odd: [(&str, Say); 3] = [
        ("a hotel's page", || Answer::new(200, "text/html", "<!DOCTYPE html><title>Welcome")),
        ("half a reply", || Answer::json(r#"{"subsonic-response":{"status":"ok","playlists":{"playl"#)),
        ("nothing", || Answer::json("")),
    ];
    for (what, answer) in odd {
        server.answer(move |_| answer());
        let list = client.screens.playlists().await.expect(what);
        assert!(list.kept && list.len() == 1, "{what}");
        assert!(client.strict.playlists().await.expect_err(what).out_of_reach(), "{what}");
        assert!(set.status.online(), "{what}");
    }
    assert!(doubts.has_changed().expect("there"), "a ping settles it");
    assert!(client.strict.ping().await.is_err());
    assert!(!set.status.online());

    // Broken off in the middle.
    set.status.answered();
    server.answer(|_| Answer::ok(LISTS).cut());
    assert!(client.screens.playlists().await.expect("kept").kept);
    assert!(!set.status.online());
}

// LIB-005, LIB-007
#[tokio::test]
async fn an_ok_without_what_was_asked_for_isnt_none() {
    let (_server, set, client) = alone(|_| Answer::ok("")).await;
    assert_eq!(client.strict.playlists().await.err(), Some(Error::Incomplete("getPlaylists")));
    assert_eq!(client.strict.playlist("p").await.err(), Some(Error::Incomplete("getPlaylist")));
    assert_eq!(client.screens.playlists().await.map(|_| ()), Err(Error::Incomplete("getPlaylists")));
    assert!(set.status.online());
}

// LIB-005
#[tokio::test]
async fn the_servers_no_is_passed_on_and_isnt_kept() {
    let (server, set, client) = alone(|_| Answer::refused(70, "Playlist not found")).await;
    assert!(client.screens.playlist("p").await.expect_err("gone").not_found());
    assert!(set.status.online());
    server.answer(|_| Answer::hang_up());
    assert!(client.screens.playlist("p").await.expect_err("nothing kept").out_of_reach());
}

// LIB-009, SET-099
#[tokio::test]
async fn what_one_person_saw_is_never_anothers() {
    let (mut server, set, _) = alone(|a| {
        let name = a.field("u").unwrap_or_default();
        Answer::ok(&format!(r#""playlists":{{"playlist":[{{"id":"p","name":"{name}'s"}}]}}"#))
    })
    .await;
    let url = server.url();
    let (alice, bob) = (alice(&url), account(&url, "bob"));
    for who in [&alice, &bob] {
        set.sign_in(who).screens.playlists().await.expect("answers");
    }
    let visitor = Who::visitor(Login::new(&url, "carol", "x"));
    set.in_use.send_replace(InUse { account: None, visitor: Some(visitor.clone()) });
    set.clients.now().expect("there").screens.playlists().await.expect("answers");
    server.down().await;
    for (who, name) in [(&alice, "alice's"), (&bob, "bob's")] {
        assert_eq!(set.sign_in(who).screens.playlists().await.expect("kept")[0].name, name);
    }
    let kept = |who: &Who| set.dir.path().join("responses").join(who.id().expect("account").key());
    set.clients.forget(&alice);
    set.clients.forget(&visitor);
    assert!(!kept(&alice).exists() && kept(&bob).exists());
    assert_eq!(std::fs::read_dir(set.dir.path().join("visitors")).expect("there").count(), 0);
    assert!(set.sign_in(&alice).screens.playlists().await.is_err());
}

// LIB-012
#[tokio::test]
async fn a_page_that_arrives_after_a_switch_is_thrown_away() {
    let (server, set, client) = alone(|_| Answer::ok(LISTS).after(Duration::from_millis(150))).await;
    let bob = account(&server.url(), "bob");
    let (page, sync, ()) = tokio::join!(client.screens.playlists(), client.strict.playlists(), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        set.sign_in(&bob);
    });
    assert_eq!(page.err(), Some(Error::AccountChanged));
    // Work begun as alice finishes as alice.
    assert_eq!(sync.expect("answers").len(), 1);
    assert!(server.asked().iter().all(|a| a.field("u").as_deref() == Some("alice")));
}

// LIB-012
#[test]
fn twelve_logins_are_kept() {
    let set = Set::new();
    let who = |n: usize| account("http://127.0.0.1:1", &format!("u{n}"));
    let first = set.clients.of(&who(0));
    let second = Arc::downgrade(&set.clients.of(&who(1)));
    (2..12).for_each(|n| drop(set.clients.of(&who(n))));
    assert!(Arc::ptr_eq(&first, &set.clients.of(&who(0))));
    set.clients.of(&who(12));
    assert!(second.upgrade().is_none(), "the one used longest ago went");
    assert!(Arc::ptr_eq(&first, &set.clients.of(&who(0))));
}

// LIB-013
#[tokio::test]
async fn screens_wait_less_than_sync() {
    let server = Server::start(|_| Answer::hang()).await;
    let (screens, truth) = (Duration::from_millis(400), Duration::from_millis(2500));
    let set = Set::made(system_tls(), Limits { screens, truth, ..quick() });
    let client = set.sign_in(&alice(&server.url()));
    let took = |began: std::time::Instant| began.elapsed().as_millis();
    let began = std::time::Instant::now();
    let e = client.screens.playlists().await.expect_err("silent");
    assert!(matches!(e, Error::OutOfReach { why: Why::Timeout, sent: true }), "{e:?}");
    assert!((380..2400).contains(&took(began)), "{}", took(began));
    assert!(!set.status.online());
    let began = std::time::Instant::now();
    client.strict.playlists().await.expect_err("silent");
    assert!(took(began) >= 2480, "{}", took(began));
    drop(server);
    let l = Limits::default();
    assert_eq!([l.connect, l.screens, l.truth].map(|d| d.as_secs()), [8, 30, 60]);
}

// LIB-013
#[tokio::test]
async fn gives_up_soon_on_an_address_that_never_answers() {
    // Its queue is full, so the next caller hears nothing at all, as from a black hole.
    let socket = tokio::net::TcpSocket::new_v4().expect("a socket");
    socket.bind("127.0.0.1:0".parse().expect("address")).expect("a port");
    let full = socket.listen(0).expect("listening");
    let at = full.local_addr().expect("address");
    let mut waiting = vec![];
    while let Ok(Ok(c)) = tokio::time::timeout(Duration::from_millis(100), tokio::net::TcpStream::connect(at)).await {
        waiting.push(c);
    }
    let long = Duration::from_secs(20);
    let limits = Limits { connect: Duration::from_millis(300), screens: long, truth: long };
    let set = Set::made(system_tls(), limits);
    let began = std::time::Instant::now();
    let e = set.sign_in(&alice(&format!("http://{at}"))).strict.scrobble("s", 1, true).await.expect_err("nobody");
    assert!(e.out_of_reach() && !e.maybe_done(), "{e:?}");
    assert!(began.elapsed() < Duration::from_secs(5));
}

// LIB-015
#[tokio::test]
async fn a_cancelled_request_and_another_accounts_say_nothing() {
    let (mut server, set, client) = alone(|_| Answer::ok(LISTS).after(Duration::from_millis(200))).await;
    let status = set.status.watch();
    for _ in 0..10 {
        let _ = tokio::time::timeout(Duration::from_millis(10), client.screens.playlists()).await;
    }
    server.down().await;
    let bob = set.clients.of(&account(&server.url(), "bob"));
    assert!(bob.strict.playlists().await.is_err());
    assert!(set.status.online() && !status.has_changed().expect("there"));
    assert!(client.strict.playlists().await.is_err());
    assert!(!set.status.online());
}

// LIB-014, SET-096
#[tokio::test]
async fn never_follows_https_to_http() {
    let plain = Server::start(|_| Answer::ok(LISTS)).await;
    let secure = tls_that_moves_to(format!("{}/rest/x", plain.url())).await;
    let mut roots = rustls::RootCertStore::empty();
    roots.add(CertificateDer::from_slice(CERT)).expect("a certificate");
    #[expect(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    let set = Set::with(tls);
    let client = set.sign_in(&alice(&secure));
    let downgrade = |e: Error| matches!(e, Error::OutOfReach { why: Why::Downgrade, .. });
    assert!(downgrade(client.strict.playlists().await.expect_err("a read")));
    assert!(downgrade(client.strict.star(Starred::Id("s"), true).await.expect_err("a write")));
    let stream = client.stream("s").expect("address");
    assert!(downgrade(client.fetch(&stream, &[]).await.expect_err("a stream")));
    assert!(plain.asked().is_empty(), "the login never went over http");

    // The certificate is checked: nobody else trusts that one.
    let set = Set::new();
    let e = set.sign_in(&alice(&secure)).strict.playlists().await.expect_err("untrusted");
    assert!(matches!(&e, Error::OutOfReach { why: Why::Tls(Tls::Theirs, _), .. }), "{e:?}");
}

const CERT: &[u8] = include_bytes!("../testdata/cert.der");
/// Only for this test, and worth nothing.
const KEY: &[u8] = include_bytes!("../testdata/key.der");

async fn tls_that_moves_to(to: String) -> String {
    #[expect(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from_slice(CERT)], PrivatePkcs8KeyDer::from(KEY).into())
        .expect("certificate");
    let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let url = format!("https://127.0.0.1:{}", listener.local_addr().expect("address").port());
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let (tls, to) = (tls.clone(), to.clone());
            tokio::spawn(async move {
                let Ok(mut socket) = tls.accept(socket).await else { return };
                let _ = socket.read(&mut [0; 4096]).await;
                let answer =
                    format!("HTTP/1.1 302 X\r\nlocation: {to}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
                let _ = socket.write_all(answer.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    url
}

// LIB-014. A 301 usually turns a POST into an empty GET, which the server refuses, and a refused play is thrown away.
#[tokio::test]
async fn a_moved_write_keeps_its_fields() {
    let new = Server::start(|_| Answer::ok("")).await;
    let to = new.url();
    let (_old, _set, client) = alone(move |a| Answer::moved(301, &format!("{to}{}", a.path))).await;
    client.strict.scrobble("s1", 5, true).await.expect("done");
    let asked = new.last("scrobble");
    assert_eq!((asked.method.as_str(), asked.field("id").as_deref()), ("POST", Some("s1")));
    assert_eq!(asked.header("referer"), None);

    let (_loop, _set, client) = alone(|a| Answer::moved(308, &a.path)).await;
    assert!(client.strict.scrobble("s1", 5, true).await.expect_err("round and round").out_of_reach());
}

// LIB-018, LIB-019, LIB-021, LIB-022
#[tokio::test]
async fn media_addresses() {
    let set = Set::new();
    let client = set.clients.of(&alice("https://music.example/nd"));
    let fields = |s: Result<Signed, Error>| {
        let url = s.expect("address").expose().clone();
        let mut own: Vec<_> =
            url.query_pairs().filter(|(n, _)| !["u", "t", "s", "v", "c", "f"].contains(&&**n)).collect();
        own.sort();
        let own: Vec<_> = own.iter().map(|(n, v)| format!("{n}={v}")).collect();
        format!("{}?{}", url.path(), own.join("&"))
    };
    assert_eq!(fields(client.stream("s")), "/nd/rest/stream.view?format=raw&id=s");
    let low = "/nd/rest/stream.view?format=mp3&id=s&maxBitRate=192";
    assert_eq!(fields(client.converted("s", 192, 0)), low);
    assert_eq!(fields(client.converted("s", 192, 61)), format!("{low}&timeOffset=61"));
    assert_eq!(fields(client.download("s")), "/nd/rest/download.view?id=s");
    let cover = |set: &Set, id| set.clients.of(&alice("https://music.example/nd")).cover(id, 300).expect("address");
    assert_eq!(cover(&set, "al-1").expose(), cover(&Set::new(), "al-1").expose());
    assert!(cover(&set, "al-1").expose().as_str().contains("s=fixedsalt123"));
    // Neither prints itself.
    assert!(!format!("{:?}", client.stream("s")).contains("music.example"));
}

// LIB-018, LIB-015
#[tokio::test]
async fn a_stream_counts_and_its_ranges_are_the_players_to_judge() {
    let (server, set, client) = alone(|a| {
        assert_eq!(a.header("accept-encoding"), None, "the original, as it is");
        Answer::new(206, "audio/flac", "fLaC").header("content-range", "bytes 4-7/8")
    })
    .await;
    set.status.failed();
    let song = client.stream("s").expect("address");
    let reply = client.fetch(&song, &[("range", "bytes=4-")]).await.expect("answers");
    assert_eq!((reply.status(), reply.header("content-range")), (206, Some("bytes 4-7/8")));
    assert_eq!(server.last("stream").header("range"), Some("bytes=4-"));
    assert!(set.status.online());
    assert_eq!(reply.up_to(2).await.expect("reads"), b"fL");
    server.answer(|_| Answer::status(503));
    assert!(client.fetch(&song, &[]).await.expect_err("down").out_of_reach());
    assert!(!set.status.online());
}

// LIB-020, LIB-231
#[tokio::test]
async fn whether_the_server_can_convert() {
    let songs = r#""randomSongs":{"song":[{"id":"m","suffix":"mp3"},{"id":"f","suffix":"flac"}]}"#;
    let with = move |stream: Say| {
        move |a: &Asked| match a.what() {
            "getOpenSubsonicExtensions" => {
                Answer::ok(r#""openSubsonicExtensions":[{"name":"transcodeOffset","versions":[1]}]"#)
            }
            "getRandomSongs" => Answer::ok(songs),
            _ => stream(),
        }
    };
    let (server, _set, client) = alone(with(|| Answer::new(200, "audio/mpeg", "ID3\u{4}rest"))).await;
    assert_eq!(client.can_convert().await, Some(true));
    let asked = server.last("stream");
    assert_eq!((asked.field("id").as_deref(), asked.field("maxBitRate").as_deref()), (Some("f"), Some("128")));
    let cases: [(Say, Option<bool>); 7] = [
        (|| Answer::new(200, "audio/mpeg", [0xFF, 0xFB, 0x90, 0]), Some(true)),
        (|| Answer::new(200, "audio/flac", "fLaC"), Some(false)),
        (|| Answer::refused(0, "no ffmpeg"), Some(false)),
        (|| Answer::status(500), Some(false)),
        (|| Answer::status(502), None),
        (Answer::hang_up, None),
        (Answer::hang, None),
    ];
    for (n, (stream, can)) in cases.into_iter().enumerate() {
        server.answer(with(stream));
        assert_eq!(client.can_convert().await, can, "{n}");
    }
    // gonic: no such extension.
    server.answer(|_| Answer::ok(r#""openSubsonicExtensions":[{"name":"formPost","versions":[1]}]"#));
    assert_eq!(client.can_convert().await, Some(false));
    // Older still: no such call.
    server.answer(|_| Answer::status(404));
    assert_eq!(client.can_convert().await, Some(false));
    server.answer(|_| Answer::status(503));
    assert_eq!(client.can_convert().await, None);
}

// LIB-023, LIB-231
#[tokio::test]
async fn lyrics_are_looked_for_twice_and_remembered() {
    let old = |a: &Asked| match a.what() {
        "getLyricsBySongId" => Answer::status(404),
        _ => Answer::ok(r#""lyrics":{"artist":"A","title":"T","value":"one\ntwo"}"#),
    };
    let (mut server, _set, client) = alone(old).await;
    let found = client.lyrics("s", "A", "T", true).await.expect("answers").expect("some");
    assert_eq!(found.lines.len(), 2);
    assert_eq!(server.last("getLyrics").field("title").as_deref(), Some("T"));
    let before = server.asked().len();
    client.lyrics("s", "A", "T", true).await.expect("remembered").expect("some");
    assert_eq!(client.lyrics("s", "A", "T", false).await.expect("a kid's"), None);
    assert_eq!(client.lyrics("other", "A", "T", false).await.expect("a kid's"), None);
    assert_eq!(server.asked().len(), before);
    // None is an answer too, and asked for once.
    server.answer(|_| Answer::ok(r#""lyricsList":{}"#));
    assert_eq!(client.lyrics("none", "A", "T", true).await.expect("answers"), None);
    assert_eq!(client.lyrics("none", "A", "T", true).await.expect("answers"), None);
    assert_eq!(server.count("getLyricsBySongId"), 2);
    server.down().await;
    assert!(client.lyrics("new", "A", "T", true).await.expect_err("not none").out_of_reach());
}

// LIB-024
#[tokio::test]
async fn one_sign_in_however_many_ask() {
    let (server, _set, client) = alone(|a| match a.what() {
        "login" => Answer::json(r#"{"token":"t"}"#).after(Duration::from_millis(80)),
        _ => Answer::json("[]"),
    })
    .await;
    let nd = client.native().expect("an account");
    let (a, b, c) = tokio::join!(nd.playlists(), nd.starred_playlists(), nd.user("bob"));
    assert!(a.is_ok() && b.is_ok() && c.is_ok());
    assert_eq!(server.count("login"), 1);
    assert_eq!(server.last("user").header("x-nd-authorization"), Some("Bearer t"));
    let sent: serde_json::Value = serde_json::from_slice(&server.last("login").body).expect("JSON");
    assert_eq!(sent, serde_json::json!({"username": "alice", "password": "sesame"}));

    // Those who waited share a failure too; the next to ask tries again.
    let (server, _set, client) = alone(|_| Answer::status(429).after(Duration::from_millis(80))).await;
    let nd = client.native().expect("an account");
    let all = tokio::join!(nd.playlists(), nd.playlists(), nd.playlists());
    assert_eq!([all.0.err(), all.1.err(), all.2.err()], [const { Some(Error::Http(429)) }; 3]);
    assert_eq!(server.count("login"), 1);
    assert!(nd.playlists().await.is_err());
    assert_eq!(server.count("login"), 2);
}

// LIB-024, LIB-231, LIB-232
#[tokio::test]
async fn a_server_that_isnt_navidrome_says_so_quietly() {
    let (server, set, client) = alone(|_| Answer::status(404)).await;
    let nd = client.native().expect("an account");
    assert_eq!(nd.playlists().await.err(), Some(Error::NotNavidrome));
    // LMS's web page answers at any address.
    server.answer(|_| Answer::new(200, "text/html; charset=utf-8", "<!DOCTYPE html>"));
    assert_eq!(nd.starred_playlists().await.err(), Some(Error::NotNavidrome));
    server.answer(|_| Answer::json("{}"));
    assert_eq!(nd.playlists().await.err(), Some(Error::Incomplete("no token")));
    server.answer(|_| Answer::status(503));
    assert!(nd.playlists().await.expect_err("restarting").out_of_reach());
    assert!(set.status.online(), "Subsonic says whether it's there");
    let guest = set.clients.of(&Who::visitor(Login::new(server.url(), "carol", "x")));
    assert_eq!(guest.native().err().map(|_| ()), Some(()));
}

// LIB-231, LIB-232. Written from what Android's notes say of gonic and LMS, not recorded from them.
#[tokio::test]
async fn a_plainer_server_works_with_what_it_has() {
    let gonic = |a: &Asked| match a.what() {
        "getPlaylists" => Answer::ok(
            r#""playlists":{"playlist":[{"id":"pl-1","name":"Mix","owner":"alice","songCount":1,"public":null}]}"#,
        ),
        "getPlaylist" => Answer::ok(
            r#""playlist":{"id":"pl-1","name":"Mix","songCount":1,"duration":9,"entry":[{"id":"tr-1","title":"A","isDir":false,"coverArt":""}]}"#,
        ),
        // Nobody there: no list at all.
        "getStarred2" => Answer::ok(r#""starred2":{}"#),
        "getTopSongs" => Answer::refused(0, "please set a last.fm api key"),
        "updatePlaylist" | "star" => Answer::ok(""),
        _ => Answer::new(404, "text/plain; charset=utf-8", "404 page not found"),
    };
    let (server, set, client) = alone(gonic).await;
    let lists = client.strict.playlists().await.expect("answers");
    // What LMS drops is only missing: whoever reads a note must take that as "not said".
    assert!(lists[0].comment.is_none() && lists[0].changed.is_none() && lists[0].owned_by("Alice"));
    let list = client.strict.playlist("pl-1").await.expect("answers");
    assert_eq!(list.entry.len(), list.song_count as usize);
    assert!(client.screens.starred().await.expect("answers").song.is_empty());
    assert!(client.screens.top_songs("A", 10).await.is_err());
    let change = PlaylistChange { comment: Some("a note".into()), ..PlaylistChange::default() };
    client.strict.update_playlist("pl-1", &change).await.expect("taken, and dropped");
    client.strict.ring("pl-1").await;
    assert_eq!(client.can_convert().await, Some(false));
    assert_eq!(client.native().expect("an account").playlists().await.err(), Some(Error::NotNavidrome));
    assert!(set.status.online());
    assert_eq!(server.count("setRating"), 1);
}

// LIB-025
#[tokio::test]
async fn a_token_that_runs_out_is_replaced_once() {
    let (server, _set, client) = alone(navidrome(|a| match a.header("x-nd-authorization") {
        Some("Bearer t1") => Answer::status(401),
        _ => Answer::json("[]"),
    }))
    .await;
    let nd = client.native().expect("an account");
    nd.playlists().await.expect("the second token does");
    assert_eq!(server.count("login"), 2);
    // An old token refused late doesn't drop the new one.
    nd.forget(&Secret::new("t1"));
    nd.playlists().await.expect("answers");
    assert_eq!(server.count("login"), 2);
    server.answer(navidrome(|_| Answer::status(401)));
    assert_eq!(nd.playlists().await.err(), Some(Error::NativeRefused(401)));
    server.answer(navidrome(|_| Answer::status(403)));
    assert_eq!(nd.playlists().await.err(), Some(Error::NativeRefused(403)));
    server.answer(navidrome(|_| Answer::json("<nope")));
    assert!(nd.playlists().await.is_err());
}

fn plays(range: std::ops::Range<i64>) -> String {
    let rows: Vec<_> =
        range.map(|n| format!(r#"{{"id":"{n}","mediaFileId":"s","submissionTime":{}}}"#, 10_000 - n)).collect();
    format!("[{}]", rows.join(","))
}

// LIB-026, LIB-030
#[tokio::test]
async fn the_whole_play_log_or_nothing() {
    // Two songs are played between the pages, which pushes two rows onto the second.
    let log = |a: &Asked| {
        let (from, to) = (a.field("_start").unwrap_or_default(), a.field("_end").unwrap_or_default());
        assert_eq!([a.field("_sort"), a.field("_order")].map(Option::unwrap), ["submissionTime", "DESC"]);
        let (from, to): (i64, i64) = (from.parse().unwrap(), to.parse().unwrap());
        let late = if from > 0 { 2 } else { 0 };
        let end = (to - late).min(1500);
        Answer::json(plays(from - late..end)).header("X-Total-Count", &(1500 + late).to_string())
    };
    let (server, _set, client) = alone(navidrome(log)).await;
    let nd = client.native().expect("an account");
    let all = nd.plays_since(0).await.expect("whole");
    assert_eq!(all.len(), 1500);
    assert_eq!(all[0].at, 10_000_000, "seconds there, milliseconds here");
    let ids: std::collections::HashSet<_> = all.iter().map(|p| &p.id).collect();
    assert_eq!(ids.len(), 1500);
    server.answer(navidrome(|_| Answer::json(plays(0..999)).header("X-Total-Count", "1500")));
    assert!(matches!(nd.plays_since(0).await, Err(Error::Incomplete(_))), "one short");
    server.answer(navidrome(|_| Answer::json(plays(0..10))));
    assert!(nd.plays_since(0).await.is_err(), "no total");
    // Before 0.59.
    server.answer(navidrome(|_| Answer::status(404)));
    assert_eq!(nd.plays_since(0).await.err(), Some(Error::NativeRefused(404)));
}

// LIB-027, LIB-031, LIB-032
#[tokio::test]
async fn native_writes() {
    let (server, _set, client) = alone(navidrome(|_| Answer::json(r#"{"id":"new"}"#))).await;
    let nd = client.native().expect("an account");
    let fields = |v: serde_json::Value| v.as_object().expect("object").clone();
    let rules = serde_json::json!({"name": "Ny", "rules": {"all": [{"is": {"loved": true}}]}});
    assert_eq!(nd.create_playlist(fields(rules.clone())).await.expect("made"), "new");
    let asked = server.last("playlist");
    assert_eq!((asked.method.as_str(), asked.header("content-type")), ("POST", Some("application/json")));
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&asked.body).expect("JSON"), rules);
    nd.update_playlist("p/1", fields(serde_json::json!({"name": "X"}))).await.expect("done");
    let asked = server.asked().pop().expect("asked");
    assert_eq!((asked.method.as_str(), asked.path.as_str()), ("PUT", "/api/playlist/p%2F1"));
    assert_eq!(
        (asked.body.as_slice(), asked.header("content-type")),
        (br#"{"name":"X"}"#.as_slice(), Some("application/json"))
    );
    nd.set_picture("p1", b"\xFF\xD8jpeg").await.expect("done");
    let asked = server.last("image");
    let body = String::from_utf8_lossy(&asked.body).into_owned();
    assert!(asked.header("content-type").is_some_and(|t| t.starts_with("multipart/form-data; boundary=")));
    assert!(body.contains(r#"name="image"; filename="cover.jpg""#) && body.contains("image/jpeg"), "{body}");
    nd.remove_picture("p1").await.expect("done");
    assert_eq!(server.last("image").method, "DELETE");
    nd.delete_playlist("p1").await.expect("done");
    assert_eq!(server.asked().pop().map(|a| (a.method, a.path)), Some(("DELETE".into(), "/api/playlist/p1".into())));
}

// LIB-033
#[tokio::test]
async fn a_password_is_set_with_everything_else_as_it_was() {
    let user = r#"{"id":"u2","userName":"Gäst","name":"The guest","email":"g@x","isAdmin":false,"libraryIds":[1]}"#;
    let (server, _set, client) = alone(navidrome(move |a| match a.what() {
        "user" => Answer::json(format!(r#"[{{"id":"u1","userName":"root","isAdmin":true}},{user}]"#)),
        _ => Answer::json(user),
    }))
    .await;
    let nd = client.native().expect("an account");
    let guest = nd.user(" gäst ").await.expect("answers").expect("there");
    nd.set_password(&guest, &Secret::new("new")).await.expect("done");
    let sent: serde_json::Value = serde_json::from_slice(&server.last("u2").body).expect("JSON");
    assert_eq!(
        (&sent["password"], &sent["name"], &sent["libraryIds"]),
        (&"new".into(), &"The guest".into(), &serde_json::json!([1]))
    );
    let root = nd.user("ROOT").await.expect("answers").expect("there");
    assert_eq!(nd.set_password(&root, &Secret::new("new")).await.err(), Some(Error::NativeRefused(403)));
    assert_eq!(server.count("u1"), 0);
}

// LIB-008
#[tokio::test]
async fn something_worked_out_here_is_kept_like_a_reply() {
    let (_server, _set, client) = alone(|_| Answer::ok("")).await;
    assert!(client.kept_own("stock", "hot").is_none());
    let list = seidr_core::server::model::Playlist { id: "hot".into(), name: "Hot".into(), ..Default::default() };
    client.keep_own("stock", "hot", Reply { playlist: Some(list), ..Reply::default() });
    assert_eq!(client.kept_own("stock", "hot").and_then(|r| r.playlist).map(|p| p.name).as_deref(), Some("Hot"));
    assert!(client.kept_own("stock", "anthems").is_none());
}

/// Connections left over from before a sleep or a change of network.
#[tokio::test]
async fn renewing_leaves_old_connections_behind() {
    let (server, _set, client) = alone(|_| Answer::ok(LISTS)).await;
    client.strict.playlists().await.expect("answers");
    client.strict.playlists().await.expect("answers");
    assert_eq!(server.connections(), 1);
    client.line.http.renew();
    client.strict.playlists().await.expect("answers");
    assert_eq!(server.connections(), 2);
}

// LIB-022, SET-098
#[tokio::test]
async fn covers_are_kept_by_id_and_size_not_by_address() {
    let (mut server, set, client) =
        alone(|_| Answer::new(200, "image/jpeg", "a picture").after(Duration::from_millis(50))).await;
    let covers = crate::covers::Covers::new(set.dir.path().join("covers"));
    let (a, b) = tokio::join!(covers.get(&client, "al-1", 300), covers.get(&client, "al-1", 300));
    assert_eq!(
        (a.expect("got").as_ref(), b.expect("got").as_ref()),
        (b"a picture".as_slice(), b"a picture".as_slice())
    );
    assert_eq!(server.count("getCoverArt"), 1);
    // Another address, a new password and no server: the same person's covers all the same.
    server.down().await;
    let moved =
        set.sign_in(&Who::account(AccountId::new("main", "alice"), Login::new("http://127.0.0.1:1", "alice", "new")));
    assert!(covers.get(&moved, "al-1", 300).await.is_ok());
    assert!(covers.get(&moved, "al-1", 600).await.is_err());
    // On another server that id is another picture.
    let other = Who::account(AccountId::new("s2", "alice"), Login::new("http://127.0.0.1:1", "alice", "x"));
    assert!(covers.get(&set.sign_in(&other), "al-1", 300).await.is_err());
    // A refusal isn't a picture.
    server.up().await;
    server.answer(|_| Answer::refused(70, "Artwork not found"));
    let client = set.sign_in(&alice(&server.url()));
    assert!(covers.get(&client, "gone", 300).await.expect_err("none").not_found());

    struct Beside(PathBuf);
    impl crate::covers::SavedCovers for Beside {
        fn find(&self, pool: &str, id: &str) -> Option<PathBuf> {
            (pool == "main" && id == "gone").then(|| self.0.clone())
        }
    }
    let file = set.dir.path().join("saved.jpg");
    std::fs::write(&file, "saved").expect("written");
    covers.set_saved(Arc::new(Beside(file)));
    assert_eq!(covers.get(&client, "gone", 300).await.expect("beside a download").as_ref(), b"saved");
}

#[tokio::test]
async fn an_error_never_shows_the_address() {
    let (mut server, set, client) = alone(|_| Answer::status(200)).await;
    let mut all = vec![format!("{client_who:?}", client_who = client.who())];
    server.down().await;
    all.push(format!("{:?}", client.strict.playlists().await));
    let nowhere = set.sign_in(&alice("http://no-such-host.invalid"));
    all.push(format!("{0:?} {0}", nowhere.strict.playlists().await.expect_err("nowhere")));
    let bad = set.sign_in(&alice("not an address"));
    all.push(format!("{:?}", bad.strict.playlists().await));
    for text in all {
        assert!(!["alice", "sesame", "127.0.0.1", "invalid", "t="].iter().any(|s| text.contains(s)), "{text}");
    }
    until("nothing", || true).await;
}

// LIB-034
#[tokio::test]
async fn the_event_streams_ways_of_saying_no() {
    let (tx, _) = broadcast::channel(4);
    let feed = tx.clone();
    let (server, _set, client) = alone(navidrome(move |_| Answer::stream("text/event-stream", feed.subscribe()))).await;
    let mut stream = client.events().events().await.expect("open");
    let asked = server.last("events");
    assert_eq!((asked.path.as_str(), asked.field("jwt").as_deref()), ("/api/events", Some("t1")));
    assert_eq!(asked.header("accept"), Some("text/event-stream"));
    tx.send(b"event: x\n".to_vec()).expect("listening");
    assert_eq!(stream.chunk().await.expect("open").as_deref(), Some(b"event: x\n".as_slice()));
    // Silence is death.
    assert!(stream.chunk().await.expect_err("silent").out_of_reach());
    server.answer(navidrome(|_| Answer::status(401)));
    assert_eq!(client.events().events().await.err(), Some(Error::Http(401)));
    assert_ne!(client.events().token().await.expect("signs in").expose(), "t1x");
    server.answer(navidrome(|_| Answer::status(404)));
    assert_eq!(client.events().events().await.err(), Some(Error::NotNavidrome));
}
