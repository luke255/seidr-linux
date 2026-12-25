//! `WrappedMakerTest.kt`, against a server with a log of plays.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};

use jiff::Timestamp;
use jiff::civil::date;
use jiff::tz::TimeZone;
use seidr_core::server::Login;
use seidr_core::server::model::Playlist;
use seidr_core::wrapped::{self, UNFINISHED, making};
use serde_json::{Value, json};

use super::Maker;
use crate::lock;
use crate::server::{Client, tests::alice};
use crate::session::Who;
use crate::testing::{Answer, Asked, Server};
use crate::tests::{Rig, rig};

const HOUR: i64 = 3_600_000;

fn at(s: &str) -> i64 {
    s.parse::<Timestamp>().expect("a time").as_millisecond()
}

type Meanwhile = Box<dyn FnOnce(&mut World) + Send>;

struct World {
    lists: Vec<Value>,
    /// None: a server without one.
    log: Option<Vec<(String, i64)>>,
    refuses: u16,
    /// What the songs' own counts come to.
    counted: usize,
    pictures: BTreeMap<String, String>,
    /// The request that fails, by the end of its path.
    broken: Option<&'static str>,
    refuses_picture: Option<(&'static str, u16)>,
    made: u32,
    /// Happens once, at the first look at the log.
    meanwhile: Option<Meanwhile>,
}

fn pl(id: &str, comment: Option<&str>, created: &str) -> Value {
    let name = "Seidr: Wrapped! 2026 (alice)";
    json!({"id": id, "name": name, "owner": "alice", "comment": comment, "created": created, "entry": []})
}

impl World {
    fn plays() -> Vec<(String, i64)> {
        let songs = (1..=8).flat_map(|n| (0..n).map(move |_| format!("s{n}")));
        songs.enumerate().map(|(i, s)| (s, at("2026-03-01T12:00:00Z") + i as i64 * 24 * HOUR)).collect()
    }

    fn answer(&mut self, a: &Asked) -> Answer {
        if self.broken.is_some_and(|b| a.path.ends_with(b)) {
            return Answer::status(500);
        }
        let range = || {
            let n = |name| a.field(name).and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
            (n("_start"), n("_end"))
        };
        let page = |rows: Vec<Value>| {
            let (from, to) = range();
            let total = rows.len().to_string();
            let cut: Vec<_> = rows.into_iter().skip(from).take(to - from).collect();
            Answer::json(json!(cut).to_string()).header("x-total-count", &total)
        };
        let parts: Vec<&str> = a.path.trim_start_matches('/').split('/').collect();
        let index = |lists: &[Value], id: &str| lists.iter().position(|p| p["id"] == id);
        match (a.method.as_str(), parts.as_slice()) {
            (_, ["auth", "login"]) => Answer::json(r#"{"token":"t"}"#),
            (_, ["api", "scrobble"]) => {
                if let Some(f) = self.meanwhile.take() {
                    f(self);
                }
                let Some(log) = &self.log else { return Answer::status(self.refuses) };
                let mut log: Vec<_> = log.iter().enumerate().collect();
                log.sort_by_key(|(_, p)| std::cmp::Reverse(p.1));
                let row = |(n, p): (usize, &(String, i64))| json!({"id": n.to_string(), "mediaFileId": p.0, "submissionTime": p.1 / 1000});
                page(log.into_iter().map(row).collect())
            }
            (_, ["api", "song"]) if a.field("_sort").is_some() => {
                page(vec![json!({"id": "s1", "playCount": self.counted}), json!({"id": "s2", "playCount": 0})])
            }
            (_, ["api", "song"]) => {
                let ids = a.query.iter().filter(|(n, _)| n == "id").map(|(_, id)| id);
                let song = |id: &String| {
                    json!({"id": id, "title": format!("Song {id}"), "artist": "A", "albumId": "al",
                    "album": "Al", "albumArtist": "A", "genre": "Rock", "duration": 240.0})
                };
                Answer::json(json!(ids.map(song).collect::<Vec<_>>()).to_string())
            }
            ("POST", ["api", "playlist"]) => {
                assert_eq!(a.header("content-type"), Some("application/json"));
                let mut new: Value = serde_json::from_slice(&a.body).expect("json");
                assert_eq!((&new["public"], &new["comment"]), (&json!(false), &json!(UNFINISHED)));
                let id = format!("new{}", self.made);
                self.made += 1;
                (new["id"], new["owner"], new["entry"]) = (json!(id), json!("alice"), json!([]));
                new["created"] = json!("2026-12-02T09:00:00Z");
                self.lists.push(new);
                Answer::json(json!({"id": id}).to_string())
            }
            (_, ["api", "playlist", id, "image"]) => {
                if let Some((_, code)) = self.refuses_picture.filter(|(which, _)| which == id) {
                    return Answer::status(code);
                }
                let body = String::from_utf8_lossy(&a.body);
                let drawn = body.lines().find(|l| l.starts_with("cover ")).unwrap_or_default();
                self.pictures.insert((*id).into(), drawn.trim().into());
                Answer::json("{}")
            }
            (_, ["api", "playlist"]) => {
                Answer::json(json!(self.lists.iter().map(|p| self.native(p)).collect::<Vec<_>>()).to_string())
            }
            (_, ["api", "playlist", id]) => match index(&self.lists, id) {
                Some(n) => Answer::json(self.native(&self.lists[n]).to_string()),
                None => Answer::status(404),
            },
            _ => match a.what() {
                "getPlaylists" => Answer::ok(&format!(r#""playlists":{}"#, json!({"playlist": self.lists}))),
                "getPlaylist" => {
                    let n = index(&self.lists, &a.field("id").unwrap_or_default()).expect("there");
                    Answer::ok(&format!(r#""playlist":{}"#, self.lists[n]))
                }
                "updatePlaylist" => {
                    let n = index(&self.lists, &a.field("playlistId").unwrap_or_default()).expect("there");
                    let all = a.query.iter().cloned().chain(a.form());
                    let adds = all.filter(|(n, _)| n == "songIdToAdd").map(|(_, id)| json!({"id": id, "title": id}));
                    self.lists[n]["entry"].as_array_mut().expect("songs").extend(adds);
                    if let Some(c) = a.field("comment") {
                        self.lists[n]["comment"] = json!(c);
                    }
                    Answer::ok("")
                }
                "deletePlaylist" => {
                    let id = a.field("id").unwrap_or_default();
                    self.lists.retain(|p| p["id"] != id.as_str());
                    Answer::ok("")
                }
                "setRating" => Answer::ok(""),
                _ => Answer::status(500),
            },
        }
    }

    fn native(&self, p: &Value) -> Value {
        let picture = self.pictures.get(p["id"].as_str().expect("id"));
        json!({"id": p["id"], "name": p["name"], "ownerName": p["owner"], "comment": p["comment"], "uploadedImage": picture})
    }

    fn ids(&self) -> Vec<&str> {
        self.lists.iter().filter_map(|p| p["id"].as_str()).collect()
    }
}

struct Bench {
    world: Arc<Mutex<World>>,
    server: Server,
    now: Arc<AtomicI64>,
    rig: Rig,
}

/// A device: a maker with notes of its own.
struct Device(Arc<Maker>, Arc<Client>);

impl Device {
    async fn run(&self) -> Result<bool, seidr_core::server::Error> {
        self.0.make(&self.1, "alice").await
    }

    async fn pictures(&self) -> bool {
        self.0.give_covers(&self.1).await.expect("looks")
    }
}

impl Bench {
    async fn new() -> Bench {
        let log = World::plays();
        let world = World {
            lists: vec![],
            counted: log.len(),
            log: Some(log),
            refuses: 404,
            pictures: BTreeMap::new(),
            broken: None,
            refuses_picture: None,
            made: 0,
            meanwhile: None,
        };
        let world = Arc::new(Mutex::new(world));
        let inside = world.clone();
        let server = Server::start(move |a| lock(&inside).answer(a)).await;
        Bench { world, server, now: Arc::new(at("2026-12-02T09:00:10Z").into()), rig: rig() }
    }

    fn w(&self) -> std::sync::MutexGuard<'_, World> {
        lock(&self.world)
    }

    fn device(&self) -> Device {
        self.device_of(alice(&self.server.url()))
    }

    fn device_of(&self, who: Who) -> Device {
        let now = self.now.clone();
        let db = crate::db::Db::in_memory().expect("a database");
        // Whoever's signed in; the guest is too.
        if let Some(id) = who.id() {
            let sql = "INSERT INTO account (id, pool, url, username, guest, locked, last_used) VALUES (?, '', '', '', 0, 0, 0)";
            db.with(|c| c.execute(sql, [id.id()])).expect("an account");
        }
        let maker = Maker {
            prefs: crate::db::Prefs::new(db),
            draw: Some(Arc::new(|year| Box::pin(async move { Some(format!("cover {year}\r\n").into_bytes()) }))),
            now: Box::new(move || now.load(SeqCst)),
            zone: Box::new(|| TimeZone::UTC),
            turn: tokio::sync::Mutex::default(),
        };
        Device(Arc::new(maker), self.rig.engine.clients.of(&who))
    }

    fn hours(&self, n: i64) {
        self.now.fetch_add(n * HOUR, SeqCst);
    }

    fn shown(&self) -> Vec<wrapped::Wrapped> {
        let lists: Vec<Playlist> = serde_json::from_value(json!(self.w().lists)).expect("playlists");
        let extra = wrapped::extras(&lists, "alice");
        lists.iter().filter(|p| !extra.contains(&p.id)).filter_map(|p| wrapped::read(p, date(2026, 12, 3))).collect()
    }

    /// Nothing's asked while `f` runs.
    async fn quietly(&self, f: impl Future<Output = Result<bool, seidr_core::server::Error>>) {
        let before = self.server.asked().len();
        assert_eq!(f.await, Ok(false));
        assert_eq!(self.server.asked().len(), before);
    }
}

fn script() -> String {
    json!({"wrapped": 1, "minutes": 9}).to_string()
}

#[tokio::test]
async fn it_makes_one_once() {
    let b = Bench::new().await;
    let d = b.device();
    assert_eq!(d.run().await, Ok(true));
    let shown = b.shown();
    let [w] = shown.as_slice() else { panic!("{shown:?}") };
    let songs: Vec<_> = w.playlist.entry.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(songs, ["s8", "s7", "s6", "s5", "s4", "s3", "s2", "s1"]);
    assert_eq!((w.stats.from, w.stats.minutes), (Some(date(2026, 3, 1)), Some(144)));
    assert_eq!(b.w().lists[0]["name"], "Seidr: Wrapped! 2026 (alice)");
    assert_eq!(b.server.last("setRating").field("rating").as_deref(), Some("0"));
    b.quietly(d.run()).await;
    b.hours(25);
    assert_eq!(d.run().await, Ok(false));
    assert_eq!(b.w().lists.len(), 1);
    // Deleted, so not wanted.
    b.w().lists.clear();
    b.hours(25);
    assert_eq!(d.run().await, Ok(false));
    assert!(b.w().lists.is_empty());
}

#[tokio::test]
async fn a_scripts_is_left_alone_and_takes_over() {
    let b = Bench::new().await;
    for comment in [Some(script()), None, Some("{".into())] {
        b.w().lists = vec![pl("s", comment.as_deref(), "2026-12-02T10:00:00Z")];
        let before = b.w().lists.clone();
        assert_eq!(b.device().run().await, Ok(false));
        assert_eq!(b.w().lists, before);
    }
    b.w().lists.clear();
    let d = b.device();
    assert_eq!(d.run().await, Ok(true));
    b.w().lists.push(pl("s", Some(&script()), "2026-12-02T10:00:00Z"));
    b.hours(25);
    assert_eq!(d.run().await, Ok(true));
    assert_eq!(b.w().ids(), ["s"]);
}

#[tokio::test]
async fn a_log_that_starts_part_way_through_isnt_enough() {
    let b = Bench::new().await;
    b.w().counted += 1;
    let d = b.device();
    assert_eq!(d.run().await, Ok(false));
    assert!(b.w().lists.is_empty());
    b.hours(500);
    // The year's over: it isn't asked again.
    b.quietly(d.run()).await;
    // The same counts, but the log goes back before the year.
    b.w().log.as_mut().expect("a log").push(("s1".into(), at("2025-06-01T00:00:00Z")));
    assert_eq!(b.device().run().await, Ok(true));
    assert_eq!(b.shown()[0].stats.from, Some(date(2026, 1, 1)));
}

#[tokio::test]
async fn no_log_no_plays_or_the_guest_means_none() {
    let b = Bench::new().await;
    b.w().log = None;
    let d = b.device();
    assert_eq!(d.run().await, Ok(false));
    b.hours(48);
    b.quietly(d.run()).await;
    b.w().log = Some(vec![]);
    assert_eq!(b.device().run().await, Ok(false));
    b.w().log = Some(World::plays());
    let guest = alice(&b.server.url());
    let guest = Who { login: Login { guest: true, ..guest.login.clone() }, ..guest };
    let guest = b.device_of(guest);
    b.quietly(guest.run()).await;
    assert!(!guest.pictures().await);
    b.now.store(at("2026-11-30T12:00:00Z"), SeqCst);
    b.quietly(b.device().run()).await;
    assert!(b.w().lists.is_empty());

    // Refused, which may be a proxy's doing: believed on the third day.
    b.now.store(at("2026-12-10T12:00:00Z"), SeqCst);
    (b.w().log, b.w().refuses) = (None, 403);
    let (d, lucky) = (b.device(), b.device());
    assert_eq!((d.run().await, lucky.run().await), (Ok(false), Ok(false)));
    b.quietly(d.run()).await;
    for _ in 0..2 {
        b.hours(25);
        let asked = b.server.count("scrobble");
        assert_eq!(d.run().await, Ok(false));
        assert_eq!(b.server.count("scrobble"), asked + 1);
    }
    b.hours(48);
    b.quietly(d.run()).await;
    b.w().log = Some(World::plays());
    assert_eq!(lucky.run().await, Ok(true));
}

#[tokio::test]
async fn a_failure_leaves_nothing_behind_and_is_tried_again_later() {
    let b = Bench::new().await;
    let d = b.device();
    for path in
        ["/rest/getPlaylists.view", "/api/scrobble", "/api/song", "/rest/updatePlaylist.view", "/rest/getPlaylist.view"]
    {
        b.w().broken = Some(path);
        assert!(d.run().await.is_err(), "{path}");
        assert!(b.w().lists.is_empty(), "{path}");
        b.w().broken = None;
        b.quietly(d.run()).await;
        b.hours(2);
    }
    assert_eq!(d.run().await, Ok(true));
    assert_eq!(b.shown().len(), 1);
}

#[tokio::test]
async fn two_devices_at_once_end_up_with_one() {
    let b = Bench::new().await;
    let (one, two) = (b.device(), b.device());
    // The other finishes while this one's still counting.
    let theirs = pl("theirs", Some(&script().replace('{', r#"{"by":"seidr","#)), "2026-12-02T09:00:00Z");
    let twin = pl("twin", theirs["comment"].as_str(), "2026-12-02T09:00:01Z");
    b.w().meanwhile = Some(Box::new(move |w| w.lists.push(theirs)));
    assert_eq!(one.run().await, Ok(true));
    assert_eq!(b.w().ids(), ["theirs"]);
    // Both got past the last look.
    b.w().lists.push(twin);
    assert_eq!(b.shown().len(), 1);
    b.hours(25);
    assert_eq!((two.run().await, one.run().await), (Ok(true), Ok(false)));
    assert_eq!(b.w().ids(), ["theirs"]);
}

#[tokio::test]
async fn one_left_half_made_is_replaced_but_not_while_it_may_be_in_hand() {
    let b = Bench::new().await;
    b.w().lists.push(pl("half", Some(UNFINISHED), "2026-12-02T08:30:00Z"));
    b.w().lists.push(pl("when", Some(UNFINISHED), "no date"));
    let d = b.device();
    assert_eq!(d.run().await, Ok(false));
    assert_eq!(b.w().ids(), ["half", "when"]);
    assert!(b.shown().is_empty());
    b.w().lists.pop();
    b.hours(2);
    assert_eq!(d.run().await, Ok(true));
    assert_eq!((b.shown().len(), b.w().ids()), (1, vec!["new0"]));
}

#[tokio::test]
async fn every_one_without_a_picture_gets_its_years_once() {
    let b = Bench::new().await;
    let named = |mut p: Value, name: &str, owner: &str| {
        (p["name"], p["owner"]) = (json!(name), json!(owner));
        p
    };
    let when = "2026-12-02T10:00:00Z";
    let good = script();
    b.w().lists = vec![
        pl("a", Some(&good), when),
        named(pl("b", Some(&good), when), "Seidr: Wrapped! 2007 (alice)", "alice"),
        pl("own", Some(&good), when),
        named(pl("other", Some(&good), when), "Seidr: Wrapped! 2026 (alex)", "alex"),
        pl("broken", Some("{"), when),
        pl("half", Some(UNFINISHED), when),
        named(pl("mix", None, when), "Mix", "alice"),
    ];
    b.w().pictures.insert("own".into(), "theirs".into());
    // The first is refused: the second still arrives.
    b.w().refuses_picture = Some(("a", 503));
    let d = b.device();
    let given = |b: &Bench| b.w().pictures.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>();
    assert!(d.pictures().await);
    assert_eq!(given(&b), ["b: cover 2007", "own: theirs"]);
    b.w().refuses_picture = None;
    let asked = b.server.asked().len();
    assert!(!d.pictures().await);
    assert_eq!(b.server.asked().len(), asked, "not again so soon");
    b.hours(2);
    assert!(d.pictures().await);
    assert_eq!(given(&b), ["a: cover 2026", "b: cover 2007", "own: theirs"]);

    // Taken off on purpose; one that's new since; and one the server won't have, which isn't asked for ever.
    b.w().pictures.remove("a");
    b.w().lists.push(pl("c", Some(&good), when));
    b.w().lists.push(pl("no", Some(&good), when));
    b.w().refuses_picture = Some(("no", 413));
    b.hours(2);
    assert!(d.pictures().await);
    assert_eq!(given(&b), ["b: cover 2007", "c: cover 2026", "own: theirs"]);
    b.hours(2);
    let tries = b.server.count("image");
    assert!(!d.pictures().await);
    assert_eq!(b.server.count("image"), tries);
}

#[test]
fn a_new_ones_fields() {
    let fields = making::unfinished(2026, "Björn");
    assert_eq!(json!(fields), json!({"name": "Seidr: Wrapped! 2026 (Björn)", "comment": UNFINISHED, "public": false}));
}

#[tokio::test]
async fn nothing_is_noted_for_whoever_has_signed_out() {
    let b = Bench::new().await;
    let device = b.device();
    let id = device.1.who().id().expect("alice").clone();
    let noted = || device.0.recall(super::MAKING, &id);
    device.0.note(&id, 2026, super::Verdict::Trying);
    assert!(noted().is_some());
    let gone = "DELETE FROM pref; DELETE FROM account;";
    device.0.prefs.db.with(|c| c.execute_batch(gone)).expect("signed out");
    device.0.note(&id, 2026, super::Verdict::Trying);
    assert!(noted().is_none());
}
