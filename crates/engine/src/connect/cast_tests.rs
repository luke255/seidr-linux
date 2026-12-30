//! Playing on a Cast device: a pretend one (`cast::pretend`), on this computer only.

use std::path::PathBuf;

use seidr_core::connect::discovery::Found;
use seidr_core::connect::message::{SPEAKER, SPEAKER_GROUP, TV};
use seidr_core::queue::Context;
use seidr_core::server::model::Song;
use seidr_core::sound::next::Repeat;

use super::away::Moved;
use super::away_tests::{current, from, long, queued, sounds, timed};
use super::tests::Device;
use super::*;
use crate::Engine;
use crate::cast::pretend::{Pretend, get};
use crate::kids::tests::{Rig, choose, from_server, kit};
use crate::sound::{News, Songs, Steps};
use crate::testing::{Answer, Server, until};

const SPEAKS: (&str, &str) = ("Nest Mini", "2052");

fn sees(e: &Engine, p: &Pretend, name: &str) -> Peer {
    e.connect.meet_speaker(p.found(name, name, SPEAKS));
    let id = format!("cast:{name}");
    e.connect.devices().borrow().iter().find(|p| p.id == id).cloned().expect("listed")
}

async fn casts(e: &Engine, p: &Pretend) -> Peer {
    until("known whose it is", || e.connect.posture.borrow().is_someones()).await;
    let peer = sees(e, p, "Kitchen");
    assert_eq!(e.connect.play_on(Some(peer.clone())).await, Moved::Done);
    peer
}

/// The same just after somebody's come in: until the lists they go by have been read there's nothing to send.
async fn casts_soon(e: &Engine, p: &Pretend) {
    until("known whose it is", || e.connect.posture.borrow().is_someones()).await;
    let peer = sees(e, p, "Kitchen");
    let sent = async { while e.connect.play_on(Some(peer.clone())).await != Moved::Done {} };
    tokio::time::timeout(Duration::from_secs(30), sent).await.expect("sent");
}

/// A server, one that's signed in with `queue` playing, and a speaker whose songs go by `speed` times as fast.
async fn speaker(queue: &str, speed: f64) -> (Server, Device, Pretend) {
    let server = Server::start(long).await;
    let a = timed("a");
    a.sign_in(&server.url(), "ann").await;
    assert!(a.queue.start(&from(queue), Some(0), &Context::default(), Some(false)));
    until("playing", || a.queue.shown().playing).await;
    (server, a, Pretend::start(speed).await)
}

/// Its ids for the songs it holds have been asked for, and heard.
async fn knows(p: &Pretend) {
    until("its ids are known", || !p.asked("QUEUE_GET_ITEMS").is_empty()).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
}

/// The songs whose playing was sent as over.
fn plays(server: &Server) -> String {
    let sent = server.asked().into_iter().filter(|a| a.what() == "scrobble");
    sent.filter(|a| a.field("submission").as_deref() == Some("true")).filter_map(|a| a.field("id")).collect()
}

// CON-123, CON-127, CON-128, CON-129, CON-130, CON-136, CON-138, CON-142, CON-144
#[tokio::test(flavor = "multi_thread")]
async fn it_plays_there_from_where_it_was_and_comes_back() {
    let (server, a, p) = speaker("vwxyz", 1.0).await;
    a.queue.seek(10.0);
    until("there", || a.queue.spot().is_some_and(|s| s.at >= 10.0)).await;
    let peer = casts(&a, &p).await;
    assert_eq!(a.connect.plays_on().borrow().as_ref(), Some(&peer));
    until("only there", || p.state() == "PLAYING" && !sounds(&a) && a.queue.shown().playing).await;
    assert!(p.place() >= 9.9 && a.queue.spot().expect("one").at >= 9.9);
    assert_eq!((p.songs().as_str(), queued(&a).as_str()), ("vwx", "vwxyz"));
    let load = &p.asked("QUEUE_LOAD")[0];
    assert!(load["items"][0]["startTime"].as_f64().expect("one") >= 9.9 && load["items"][1].get("startTime").is_none());
    assert_eq!(load["items"][0]["media"]["contentType"], "audio/flac");
    assert_eq!((&load["repeatMode"], &load["items"][0]["preloadTime"]), (&"REPEAT_OFF".into(), &20.into()));
    until("fetched", || p.fetched().len() >= 3).await;
    assert!(p.fetched().iter().all(|(_, status)| *status == 200), "{:?}", p.fetched());

    // One it holds is gone to there; any other's loaded.
    knows(&p).await;
    a.queue.next();
    until("the next", || p.songs().starts_with('w') && current(&a) == "w").await;
    until("topped up", || p.songs() == "wxy" && p.held().len() == 3).await;
    assert_eq!(p.asked("QUEUE_LOAD").len(), 1);
    let keys: Vec<_> = a.queue.shown().queue.entries().iter().map(|e| e.key.clone()).collect();
    a.queue.play_at(&keys[4]);
    until("loaded", || p.songs() == "z").await;
    assert_eq!(p.asked("QUEUE_LOAD").len(), 2);
    a.queue.play_at(&keys[0]);
    until("back at the first", || p.songs() == "vwx" && p.state() == "PLAYING").await;

    // Edits, with the song that's next kept there if it still fits.
    a.queue.shift(&keys[4], Some(&keys[2]));
    until("moved", || p.songs() == "vwz").await;
    a.queue.remove(&keys[1]);
    until("removed", || p.songs() == "vzx").await;
    a.queue.set_shuffle(true);
    until("in another order, by the same rule", || {
        let shown: String = queued(&a).chars().skip_while(|c| *c != 'v').take(3).collect();
        p.songs() == shown
    })
    .await;
    a.queue.set_shuffle(false);
    a.queue.pause();
    until("paused", || p.state() == "PAUSED").await;
    a.queue.seek(20.0);
    until("there", || (p.place() - 20.0).abs() < 0.1).await;
    a.queue.play();
    until("and not", || p.state() == "PLAYING").await;

    // Neither the server nor a login is ever told, whatever's been sent.
    let heard = p.heard();
    for secret in [server.url().trim_start_matches("http://"), "ann", "right", "rest/", "t=", "s="] {
        assert!(!heard.contains(secret), "{secret}");
    }
    let link = p.held()[0].url().to_owned();
    assert_eq!(get(&link, "GET", &[]).await.map(|g| g.status), Some(200));

    assert_eq!(a.connect.play_on(None).await, Moved::Done);
    until("here again", || sounds(&a) && a.connect.plays_on().borrow().is_none()).await;
    assert!(a.queue.spot().expect("one").at >= 19.9 && current(&a) == "v");
    until("it's stopped there", || !p.is_running()).await;
    assert!(get(&link, "GET", &[]).await.is_none(), "nobody's there any more");
}

// CON-123
#[tokio::test(flavor = "multi_thread")]
async fn one_that_cant_be_reached_changes_nothing() {
    let (_server, a, p) = speaker("xyz", 1.0).await;
    p.refuses(true);
    until("known whose it is", || a.connect.posture.borrow().is_someones()).await;
    let peer = sees(&a, &p, "Kitchen");
    let said = a.connect.play_on(Some(peer)).await;
    assert_eq!(said, Moved::Not(Some("CantCast { device: \"Kitchen\" }".into())));
    assert!(a.connect.plays_on().borrow().is_none() && a.connect.connecting().borrow().is_none());
    until("still playing here", || sounds(&a)).await;
}

// CON-127, CON-131: it arrives paused, and follows what's pressed there.
#[tokio::test(flavor = "multi_thread")]
async fn it_follows_the_speaker() {
    let (_server, a, p) = speaker("xyz", 1.0).await;
    a.queue.pause();
    until("paused", || !a.queue.shown().playing).await;
    casts(&a, &p).await;
    until("paused there too", || p.state() == "PAUSED" && !a.queue.shown().waiting).await;
    let load = &p.asked("QUEUE_LOAD")[0]["items"];
    assert_eq!((&load[0]["autoplay"], &load[1]["autoplay"]), (&false.into(), &true.into()));
    a.queue.play();
    until("both", || p.state() == "PLAYING" && a.queue.shown().playing).await;
    // For a moment what's asked for here counts for more.
    p.press(false);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(a.queue.shown().playing);
    p.press(true);
    tokio::time::sleep(Duration::from_millis(2600)).await;
    p.press(false);
    until("paused here", || !a.queue.shown().playing).await;
    p.press(true);
    until("and not", || a.queue.shown().playing).await;
    p.press_next();
    until("the next one", || current(&a) == "y").await;
    until("topped up", || p.songs() == "yz").await;
    p.turn_to(0.8, false);
    until("louder", || a.queue.shown().steps == Some(Steps { level: 16, max: 20, only: false })).await;
    p.turn_to(0.8, true);
    until("muted", || a.queue.shown().steps.is_some_and(|s| s.level == 0)).await;
    p.turn_to(0.5, false);
    until("and not", || a.queue.shown().steps.is_some_and(|s| s.level == 10)).await;
    a.queue.player().press_volume(true);
    until("a step", || (p.volume() - 0.55).abs() < 0.001).await;
    a.queue.player().set_volume(0.2);
    until("set", || (p.volume() - 0.2).abs() < 0.001 && a.queue.shown().steps.is_some_and(|s| s.level == 4)).await;
}

// CON-126, CON-125
#[tokio::test(flavor = "multi_thread")]
async fn taken_or_lost_the_queue_is_here_paused() {
    let (_server, a, p) = speaker("xyz", 1.0).await;
    casts(&a, &p).await;
    a.queue.next();
    until("there", || p.songs().starts_with('y') && p.state() == "PLAYING").await;
    a.queue.seek(12.0);
    until("further on", || p.place() >= 12.0).await;
    // A line that's dropped is only that.
    p.cut();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(a.queue.shown().playing && a.connect.plays_on().borrow().is_some());
    a.queue.pause();
    until("driven again", || p.state() == "PAUSED").await;
    assert_eq!(p.asked("LAUNCH").len(), 1);
    a.queue.play();
    until("playing", || p.state() == "PLAYING").await;
    p.is_taken();
    until("told", || *a.connect.messages().borrow() == "CastTaken { device: \"Kitchen\" }").await;
    let here = a.queue.shown();
    assert!(!here.playing && a.connect.plays_on().borrow().is_none() && !sounds(&a));
    assert_eq!((queued(&a).as_str(), current(&a).as_str()), ("xyz", "y"));
    until("there", || a.queue.spot().is_some_and(|s| s.at >= 11.9)).await;

    casts(&a, &p).await;
    a.queue.play();
    until("playing", || p.state() == "PLAYING").await;
    p.refuses(true);
    p.cut();
    until("told", || *a.connect.messages().borrow() == "LostConnection { device: \"Kitchen\" }").await;
    assert!(!a.queue.shown().playing && current(&a) == "y");
}

// CON-131, CON-132, CON-133, CON-139
#[tokio::test(flavor = "multi_thread")]
async fn songs_go_by_and_each_playing_counts() {
    let (server, a, p) = speaker("xy", 60.0).await;
    a.queue.pause();
    until("paused", || !a.queue.shown().playing).await;
    let mut news = a.queue.news();
    casts(&a, &p).await;
    a.queue.play();
    // 30 seconds each, in half of one. Counting goes by this computer's own clock, so a song's half is 15 real seconds.
    until("the second", || current(&a) == "y").await;
    until("the end", || !a.queue.shown().playing && p.state() == "IDLE").await;
    let mut said = vec![];
    while let Ok(n) = news.try_recv() {
        said.push(n);
    }
    let started = |n: &News| if let News::Started { song, .. } = n { Some(song.clone()) } else { None };
    assert_eq!(said.iter().filter_map(started).collect::<String>(), "xy");
    assert_eq!(said.last(), Some(&News::Ended));
    // Play starts the last one again.
    a.queue.play();
    until("again", || p.songs() == "y" && p.state() == "PLAYING").await;
    a.queue.set_repeat(Repeat::All);
    until("round again", || p.songs() == "x").await;
    until("and again", || current(&a) == "y").await;
    a.queue.set_repeat(Repeat::One);
    until("asked", || p.asked("QUEUE_UPDATE").iter().any(|u| u["repeatMode"] == "REPEAT_SINGLE")).await;
    until("what's playing is said", || {
        let now = server.asked().into_iter().filter(|a| a.what() == "scrobble");
        now.filter(|a| a.field("submission").as_deref() == Some("false")).count() >= 4
    })
    .await;
}

/// Songs of a second or two, so half of one is heard soon.
fn short(ids: &str) -> Vec<Song> {
    let mut all = from(ids);
    all.iter_mut().for_each(|s| s.duration = 1);
    all
}

// CON-139, CON-n1 in android-bugs.md
#[tokio::test(flavor = "multi_thread")]
async fn each_round_of_one_song_is_a_play() {
    for quiet in [false, true] {
        let (server, a, p) = speaker("x", 1.0).await;
        a.queue.pause();
        a.queue.set_repeat(Repeat::One);
        if quiet {
            p.keeps_repeats_quiet();
        }
        assert!(a.queue.start(&short("q"), Some(0), &Context::default(), Some(false)));
        casts(&a, &p).await;
        until("three rounds", || plays(&server).len() >= 3).await;
        assert_eq!(plays(&server).trim_matches('q'), "");
        assert_eq!(p.asked("QUEUE_LOAD").len(), 1);
        // Paused before half of it, it isn't one.
        a.queue.pause();
    }
}

// CON-134, CON-135
#[tokio::test(flavor = "multi_thread")]
async fn what_it_cant_play_is_passed_over_but_not_for_ever() {
    let (_server, a, p) = speaker("abcdefgh", 1.0).await;
    p.cant_play(&["b"]);
    casts(&a, &p).await;
    a.queue.next();
    until("past it", || current(&a) == "c" && p.state() == "PLAYING").await;
    assert_eq!(*a.connect.messages().borrow(), "CantPlay { device: \"Kitchen\", song: \"b\" }");
    a.connect.say(&Say::NotSignedIn);
    p.cant_play(&["b", "c", "d", "e", "f", "g", "h"]);
    a.queue.next();
    until("given up", || !a.queue.shown().playing).await;
    assert_eq!(current(&a), "h");
    assert_eq!(*a.connect.messages().borrow(), "NotSignedIn", "it's said once");
    let loads = p.asked("QUEUE_LOAD").len();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(p.asked("QUEUE_LOAD").len(), loads);
    p.cant_play(&[]);
    a.queue.play();
    until("tried again", || p.state() == "PLAYING" && a.queue.shown().playing).await;
    // No answer at all isn't a no: it's asked how things are.
    p.is_mute(true);
    let asked = p.asked("GET_STATUS").len();
    let keys: Vec<_> = a.queue.shown().queue.entries().iter().map(|e| e.key.clone()).collect();
    a.queue.play_at(&keys[0]);
    until("shown as on its way", || a.queue.shown().waiting && current(&a) == "a").await;
    until("asked", || p.asked("GET_STATUS").len() > asked).await;
    assert!(a.queue.shown().playing);
}

/// What's in the relay's way: which songs may play, and which are files here.
struct Rules {
    file: Option<PathBuf>,
    no: Mutex<String>,
}

impl Songs for Rules {
    fn file(&self, song: &str) -> Option<PathBuf> {
        self.file.clone().filter(|_| song == "x")
    }

    fn allowed(&self, song: &str) -> bool {
        !lock(&self.no).contains(song)
    }
}

// CON-144 to CON-152, PLY-061: what's given out, and to whom
#[tokio::test(flavor = "multi_thread")]
async fn the_relay_gives_only_whats_in_the_queue() {
    let (mut server, a, p) = speaker("xyz", 1.0).await;
    casts(&a, &p).await;
    until("playing", || p.state() == "PLAYING").await;
    let dir = tempfile::tempdir().expect("folder");
    let file = dir.path().join("x.mp3");
    std::fs::write(&file, b"0123456789").expect("written");
    let rules = Arc::new(Rules { file: Some(file), no: Mutex::default() });
    a.connect.p.sound.set_songs(rules.clone());
    server.answer(|a| match a.what() {
        "stream" if a.field("id").as_deref() == Some("z") => Answer::refused(70, "Not found"),
        "stream" if a.header("range") == Some("bytes=5-") => {
            let part = Answer::new(206, "audio/flac", b"56789".to_vec());
            part.header("Content-Range", "bytes 5-9/10").header("Accept-Ranges", "bytes").header("X-Server", "secret")
        }
        "stream" if a.header("range") == Some("bytes=99-") => Answer::status(416),
        "getCoverArt" => Answer::new(200, "image/png", b"\x89PNG picture".to_vec()),
        _ => long(a),
    });
    let held = p.held();
    let (x, y, z) = (held[0].url().to_owned(), held[1].url().to_owned(), held[2].url().to_owned());
    let (base, _) = x.rsplit_once("/s/").expect("a link");
    let status = |link: String| async move { get(&link, "GET", &[]).await.map(|g| g.status) };

    // A file.
    let whole = get(&x, "GET", &[]).await.expect("answered");
    assert_eq!((whole.status, whole.body.as_slice()), (200, &b"0123456789"[..]));
    assert!(whole.head.contains("content-type: audio/mpeg") && whole.head.contains("connection: close"));
    let part = get(&x, "GET", &[("Range", "bytes=-3")]).await.expect("answered");
    assert_eq!((part.status, part.body.as_slice()), (206, &b"789"[..]));
    assert!(part.head.contains("content-range: bytes 7-9/10") && part.head.contains("content-length: 3"));
    assert_eq!(get(&x, "GET", &[("Range", "bytes=20-")]).await.expect("answered").status, 416);
    let head = get(&x, "HEAD", &[]).await.expect("answered");
    assert!(head.status == 200 && head.head.contains("content-length: 10") && head.body.is_empty());
    assert_eq!(get(&x, "POST", &[]).await.expect("answered").status, 405);
    assert!(get(&x, "GET /x", &[("X", &"x".repeat(20_000))]).await.is_none());

    // Passed on.
    let part = get(&y, "GET", &[("Range", "bytes=5-")]).await.expect("answered");
    assert_eq!((part.status, part.body.as_slice()), (206, &b"56789"[..]));
    assert!(part.head.contains("content-range: bytes 5-9/10") && !part.head.contains("secret"));
    assert_eq!(get(&y, "GET", &[("Range", "bytes=99-")]).await.expect("answered").status, 416);
    let no = get(&z, "GET", &[]).await.expect("answered");
    assert_eq!((no.status, no.body.len()), (502, 0), "the server's no isn't a song");

    // Only these, by this path.
    for other in [format!("{base}/s/w"), format!("{base}/a/mf-w"), format!("{base}/s/"), base.to_owned()] {
        assert_eq!(status(other).await, Some(404));
    }
    let port = base.rsplit_once('/').expect("a secret").0;
    assert_eq!(status(format!("{port}/{}/s/x", "0".repeat(32))).await, Some(404));
    // Not once it's taken out, reported, or not allowed any more.
    let keys: Vec<_> = a.queue.shown().queue.entries().iter().map(|e| e.key.clone()).collect();
    a.queue.remove(&keys[1]);
    assert_eq!(status(y).await, Some(404));
    *lock(&rules.no) = "x".into();
    assert_eq!(status(x).await, Some(404), "before the queue's even been told");
    a.queue.rules_changed();
    until("on to what may play", || queued(&a) == "z").await;
    server.down().await;
    assert_eq!(status(z).await, Some(502));
}

// PLY-061: what's reported here never gets there, and goes from there.
#[tokio::test(flavor = "multi_thread")]
async fn a_reported_song_is_never_sent() {
    let (_server, a, p) = speaker("vwxyz", 1.0).await;
    let here = timed("here");
    here.sign_in(&_server.url(), "ann").await;
    assert!(here.queue.start(&from("vwxyz"), Some(0), &Context::default(), Some(false)));
    let report = |songs: &'static str| {
        let blocked: Option<crate::queue::Blocked> = Some(Arc::new(move |s: &str| songs.contains(s)));
        a.queue.set_blocked(blocked.clone());
        here.queue.set_blocked(blocked);
    };
    report("w");
    casts(&a, &p).await;
    until("without it", || p.songs() == "vxy").await;
    report("vy");
    until("past the one that played", || p.songs() == "wxz" && current(&a) == "w").await;
    assert_eq!(queued(&a), "wxz");
    report("vwxyz");
    until("nothing left", || p.state() == "IDLE" && queued(&a).is_empty()).await;
    report("");
    assert_eq!((queued(&a).len(), queued(&a)), (5, queued(&here)), "as it'd be here");
}

// ACC-110, CON-148, CON-153: a kid's list and clean mode
#[tokio::test(flavor = "multi_thread")]
async fn a_kids_speaker_has_only_whats_approved() {
    let r = Rig::new().await;
    let e = kit(&r).await;
    let p = Pretend::start(1.0).await;
    // Paused, as this server's songs aren't any that this computer could play.
    e.queue.add(&from_server("axbc"));
    until("what's approved is known", || e.queue.handed().is_some_and(|h| h.entries.len() == 3)).await;
    casts_soon(&e, &p).await;
    until("only those", || p.songs() == "abc").await;
    let link = |kind: &str, id: &str| {
        let held = p.held()[0].url().to_owned();
        format!("{}/{kind}/{id}", held.rsplit_once("/s/").expect("a link").0)
    };
    let status = |link: String| async move { get(&link, "GET", &[]).await.map(|g| g.status) };
    assert_eq!(status(link("s", "a")).await, Some(200));
    assert_eq!(status(link("a", "mf-a_1")).await, Some(200));
    for no in [link("s", "x"), link("a", "mf-x_1"), link("a", "mf-v_1")] {
        assert_eq!(status(no).await, Some(404));
    }
    // One that's taken off the list goes at once, from there and from here.
    let (b, art) = (link("s", "b"), link("a", "mf-b_1"));
    lock(&r.world).lists.get_mut("ok").expect("there").songs = vec!["a".into(), "c".into()];
    e.kids.refresh_of(&e.connect.p.clients.now().expect("kit")).await.expect("fetched");
    until("gone", || p.songs() == "ac").await;
    assert_eq!((status(b).await, status(art).await), (Some(404), Some(404)));
    // Somebody else is in: it's quiet, and its songs are nobody's.
    let a = link("s", "a");
    choose(&e, "ann").await;
    until("quiet", || !p.is_running()).await;
    assert!(status(a).await.is_none() && e.connect.plays_on().borrow().is_none());

    lock(&r.world).lists.get_mut("ok").expect("there").songs = vec!["a".into(), "b".into()];
    e.queue.add(&from_server("axb"));
    casts_soon(&e, &p).await;
    until("a grown-up's", || p.songs() == "axb").await;
    let x = link("s", "x");
    assert_eq!(status(x.clone()).await, Some(200));
    assert!(e.kids.clean_on(false).await);
    until("clean", || p.songs() == "ab").await;
    assert_eq!(status(x).await, Some(404));
}

// A second load of the same song, before the first has been heard of: what's said of the first isn't about the second.
#[tokio::test(flavor = "multi_thread")]
async fn a_seek_while_its_loading_is_never_undone() {
    let (_server, a, p) = speaker("xyz", 1.0).await;
    casts(&a, &p).await;
    until("there", || p.state() == "PLAYING").await;
    for (song, to) in [("y", 17.0), ("z", 23.0)] {
        a.queue.next();
        a.queue.seek(to);
        let mut heard = 0;
        until("from there", || {
            let at = a.queue.spot().map(|s| s.at);
            assert!(at.is_some_and(|at| at >= to), "{song} at {at:?}");
            // For a while longer: that's when the first one's answer comes.
            heard +=
                u32::from(p.songs().starts_with(song) && p.place() >= to && a.queue.player().now().borrow().playing);
            heard > 30
        })
        .await;
    }
}

// CON-138: quitting
#[tokio::test(flavor = "multi_thread")]
async fn quitting_stops_it_and_keeps_the_place() {
    let (_server, a, p) = speaker("xyz", 1.0).await;
    casts(&a, &p).await;
    a.queue.next();
    until("on to y", || p.songs().starts_with('y') && p.state() == "PLAYING").await;
    a.queue.seek(17.0);
    until("further on", || p.place() >= 17.0).await;
    let a = a.restarts("a").await;
    assert!(!p.is_running(), "it was waited for");
    until("back", || queued(&a) == "xyz").await;
    until("there", || a.queue.spot().is_some_and(|s| s.at >= 16.9)).await;
    assert!(current(&a) == "y" && !a.queue.shown().playing);
    assert!(a.connect.plays_on().borrow().is_none());
    // Straight after a skip, it's the next one that's kept.
    casts(&a, &p).await;
    until("there again", || p.songs().starts_with('y')).await;
    a.queue.next();
    let a = a.restarts("a").await;
    until("back", || queued(&a) == "xyz").await;
    assert_eq!(current(&a), "z");
}

// CON-127, CON-047, CON-n2 in android-bugs.md: between speakers and other Seiðrs
#[tokio::test(flavor = "multi_thread")]
async fn from_a_seidr_to_a_speaker_to_another_and_back() {
    let (_server, a, p) = speaker("xyz", 1.0).await;
    let (b, q) = (timed("b"), Pretend::start(1.0).await);
    let to_b = a.sees(&b).await;
    assert_eq!(a.connect.play_on(Some(to_b.clone())).await, Moved::Done);
    until("there", || sounds(&b)).await;
    a.queue.next();
    until("the next", || current(&b) == "y").await;
    casts(&a, &p).await;
    b.left().await;
    until("on the speaker", || p.state() == "PLAYING" && p.songs() == "yz" && !sounds(&b)).await;
    let other = sees(&a, &q, "Bedroom");
    assert_eq!(a.connect.play_on(Some(other)).await, Moved::Done);
    until("on the other", || q.state() == "PLAYING" && q.songs() == "yz" && !p.is_running()).await;
    a.queue.set_shuffle(true);
    let order = queued(&a);
    assert_eq!(a.connect.play_on(Some(to_b)).await, Moved::Done);
    until("on a Seiðr", || sounds(&b) && !q.is_running() && !sounds(&a)).await;
    assert_eq!((queued(&b), current(&b).as_str(), b.queue.shown().queue.shuffle), (order, "y", true));
    assert_eq!(a.connect.play_on(None).await, Moved::Done);
    until("and here", || sounds(&a) && !sounds(&b)).await;
}

// CON-157: it can't stop at the very end there.
#[tokio::test(flavor = "multi_thread")]
async fn it_pauses_as_the_next_song_begins() {
    let (_server, a, p) = speaker("xyz", 1.0).await;
    casts(&a, &p).await;
    until("playing", || p.state() == "PLAYING").await;
    a.queue.player().pause_at_end(true);
    p.press_next();
    until("not by somebody's Next", || current(&a) == "y").await;
    a.queue.seek(29.0);
    until("paused", || current(&a) == "z" && p.state() == "PAUSED" && !a.queue.shown().playing).await;
}

// CON-031, CON-038, CON-109, CON-120, CON-121
#[tokio::test(flavor = "multi_thread")]
async fn each_device_is_listed_once() {
    let server = Server::start(long).await;
    let (a, b, p) = (timed("a"), timed("b"), Pretend::start(1.0).await);
    let ids = |a: &Device| a.connect.devices().borrow().iter().map(|p| p.id.clone()).collect::<Vec<_>>();
    a.connect.meet_speaker(p.found("1", "Kitchen", SPEAKS));
    assert!(ids(&a).is_empty(), "nobody's signed in");
    a.sign_in(&server.url(), "ann").await;
    a.connect.meet_speaker(p.found("2", "Everywhere", ("Google Cast Group", "2052")));
    a.connect.meet_speaker(p.found("3", "Den", ("Chromecast", "4101")));
    a.connect.meet_speaker(p.found("4", " ", SPEAKS));
    // This computer's own receiver, at the port they all have.
    a.connect.meet_speaker(Found { port: 8009, ..p.found("5", "Itself", SPEAKS) });
    let peer = a.sees(&b).await;
    assert_eq!(ids(&a), [peer.id.as_str(), "cast:3", "cast:2", "cast:1"]);
    let kinds: Vec<_> = a.connect.devices().borrow().iter().skip(1).map(|p| p.kind.clone()).collect();
    assert_eq!(kinds, [TV, SPEAKER_GROUP, SPEAKER]);
    a.accounts.sign_out(&crate::kids::tests::id("ann")).await;
    until("nobody's now", || ids(&a).is_empty()).await;
}

// Behind a firewall: it takes the load, and that's the last that's heard.
#[tokio::test(flavor = "multi_thread")]
async fn one_that_cant_get_in_is_given_up_on() {
    let (_server, a, p) = speaker("vwxyz", 1.0).await;
    let mut blocked = a.connect.blocked();
    p.is_kept_out(true);
    let peer = casts(&a, &p).await;
    until("given up on", || a.connect.plays_on().borrow().is_none()).await;
    until("said why", || *blocked.borrow_and_update() == Some(Blocked::Speaker(peer.clone()))).await;
    assert_eq!((queued(&a).as_str(), a.queue.shown().playing), ("vwxyz", false), "it's all here, paused");
    a.connect.blocked_shown();
    assert_eq!(*a.connect.blocked().borrow(), None);
    // Let in, it goes on as any other.
    p.is_kept_out(false);
    casts(&a, &p).await;
    a.queue.play();
    until("there", || p.state() == "PLAYING").await;
    // Once it's come, a song that's long on its way isn't a firewall's doing.
    until("fetched", || !p.fetched().is_empty()).await;
    p.is_mute(true);
    a.queue.play_at(&a.queue.shown().queue.entries()[4].key);
    tokio::time::sleep(Duration::from_secs(7)).await;
    assert_eq!(a.connect.plays_on().borrow().as_ref(), Some(&peer));
    assert_eq!(*a.connect.blocked().borrow(), None);
}

// Fedora's firewall says no rather than nothing, and a real one said at once that it couldn't play.
#[tokio::test(flavor = "multi_thread")]
async fn one_thats_turned_away_isnt_taken_for_songs_it_cant_play() {
    let (_server, a, p) = speaker("vwxyz", 1.0).await;
    let blocked = a.connect.blocked();
    p.is_turned_away(true);
    let peer = casts(&a, &p).await;
    until("given up on", || *blocked.borrow() == Some(Blocked::Speaker(peer.clone()))).await;
    assert_eq!((queued(&a).as_str(), current(&a).as_str()), ("vwxyz", "v"), "nothing was passed over");
    assert_eq!(*a.connect.messages().borrow(), "", "nor said of a song");
}

/// Nothing came because there was nothing to come for.
#[tokio::test(flavor = "multi_thread")]
async fn a_firewall_is_blamed_only_with_a_song_to_fetch() {
    let (_server, a, p) = speaker("xyz", 1.0).await;
    let blocked = a.connect.blocked();
    p.is_kept_out(true);
    let peer = casts(&a, &p).await;
    a.queue.set_blocked(Some(Arc::new(|s: &str| "xyz".contains(s))));
    assert_eq!(queued(&a), "");
    tokio::time::sleep(Duration::from_secs(7)).await;
    assert_eq!((a.connect.plays_on().borrow().as_ref(), blocked.borrow().as_ref()), (Some(&peer), None));
    // The next song is waited for as the first was.
    assert!(a.queue.start(&from("vw"), Some(0), &Context::default(), Some(false)));
    until("given up on", || *blocked.borrow() == Some(Blocked::Speaker(peer.clone()))).await;
}

/// It couldn't come while the line was gone, so it has all of the time again.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_line_isnt_a_firewall() {
    let (_server, a, p) = speaker("xyz", 1.0).await;
    let blocked = a.connect.blocked();
    p.is_kept_out(true);
    let peer = casts(&a, &p).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    p.cut();
    let cut = std::time::Instant::now();
    until("given up on", || *blocked.borrow() == Some(Blocked::Speaker(peer.clone()))).await;
    assert!(cut.elapsed() >= Duration::from_secs(5), "{:?}", cut.elapsed());
}
