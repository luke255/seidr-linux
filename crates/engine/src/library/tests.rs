//! The library against a fake server.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use seidr_core::kids::{HIDDEN_TITLE, KidLists, KidRules, KidSong};
use seidr_core::server::model::{Playlist, Song};
use seidr_core::server::{Error, Login};
use seidr_core::shelf::Show;
use seidr_core::star::Starrable;
use seidr_core::stock::Stock;
use serde_json::{Value, json};

use super::{Making, StockMaker};
use crate::bus::{Change, Hook, LOVED, SyncAsk};
use crate::db::{Store, own};
use crate::server::Client;
use crate::server::tests::{account, alice};
use crate::session::Who;
use crate::testing::{Answer, Asked, Server, until};
use crate::tests::{Rig, a_moment, all, rig, start};
use crate::{Boxed, Engine, lock};

fn song(id: &str) -> Value {
    json!({"id": id, "title": format!("Title {id}"), "albumId": format!("al-{id}"), "artistId": format!("ar-{id}"),
           "coverArt": format!("mf-{id}")})
}

fn list(name: &str, songs: &[&str], changed: &str) -> Value {
    json!({"id": name, "name": name, "owner": "alice", "changed": changed, "songCount": songs.len(),
           "entry": songs.iter().map(|s| song(s)).collect::<Vec<_>>()})
}

/// What a server has: every playlist, and what's starred.
#[derive(Clone)]
struct World {
    lists: Vec<Value>,
    starred: Value,
}

impl World {
    fn new() -> World {
        let loved = |id: &str, at: &str| {
            let mut s = song(id);
            s["starred"] = json!(at);
            s
        };
        World {
            lists: vec![list("One", &["ok", "x"], "1"), list("Two", &["title"], "1")],
            starred: json!({
                "song": [loved("ok", "2026-01-02T00:00:00.000Z"), loved("x", "2026-01-01T23:59:59.999999Z")],
                "album": [{"id": "al-ok", "name": "A", "starred": "2026-01-03T00:00:00Z"}, {"id": "al-x", "name": "X"}],
                "artist": [{"id": "ar-ok", "name": "B", "coverArt": "ar-ok"}, {"id": "ar-x", "name": "X"}],
            }),
        }
    }

    fn answer(&self, a: &Asked) -> Answer {
        let (id, songs) = (a.field("id").unwrap_or_default(), [song("ok"), song("title"), song("x")]);
        let albums = [json!({"id": "al-ok", "name": "A"}), json!({"id": "al-x", "name": "X"})];
        let artists = [json!({"id": "ar-ok", "name": "B", "coverArt": "c"}), json!({"id": "ar-x", "name": "X"})];
        let reply = match a.what() {
            "login" => return Answer::json(r#"{"token":"t"}"#),
            // Navidrome's own: the starred ones.
            "playlist" => {
                return Answer::json(
                    r#"[{"id":"One","starred":true,"starredAt":"2026-05-01T00:00:00.123456789Z",
                    "uploadedImage":"a.jpg","rules":{"all":[]}}]"#,
                )
                .header("X-Total-Count", "1");
            }
            "getPlaylists" => {
                let bare = self.lists.iter().map(|l| {
                    let mut l = l.clone();
                    l.as_object_mut().expect("a list").remove("entry");
                    l
                });
                json!({"playlists": {"playlist": bare.collect::<Vec<_>>()}})
            }
            "getPlaylist" => match self.lists.iter().find(|l| l["id"] == id) {
                Some(l) => json!({"playlist": l}),
                None => return Answer::refused(70, "gone"),
            },
            "getStarred2" => json!({"starred2": self.starred}),
            "getAlbum" => json!({"album": {"id": id, "name": "A", "coverArt": "al-ok", "song": songs}}),
            "getArtist" => json!({"artist": {"id": id, "name": "B", "coverArt": "c", "album": albums}}),
            "getArtists" => json!({"artists": {"index": [{"artist": [artists[0]]}, {"artist": [artists[1]]}]}}),
            "getAlbumList2" => json!({"albumList2": {"album": albums}}),
            "search3" => json!({"searchResult3": {"artist": artists, "album": albums, "song": songs}}),
            "getTopSongs" => json!({"topSongs": {"song": songs}}),
            "getSong" => json!({"song": song(&id)}),
            "getLyricsBySongId" => {
                json!({"lyricsList": {"structuredLyrics": [{"synced": false, "line": [{"value": "la"}]}]}})
            }
            "getCoverArt" => return Answer::new(200, "image/jpeg", "picture"),
            _ => json!({}),
        };
        let reply = reply.to_string();
        Answer::ok(&reply[1..reply.len() - 1])
    }
}

async fn serve(world: World) -> Server {
    Server::start(move |a| world.answer(a)).await
}

/// Signed in, with everything it starts by fetching here.
async fn settled(server: &Server) -> Rig {
    let rig = rig();
    rig.engine.sign_in_as(Some(alice(&server.url()))).expect("in");
    settle(&rig.engine).await;
    rig
}

async fn settle(e: &Engine) {
    until("filled", || *e.library.can_star_playlists().borrow()).await;
    e.library.refresh_playlists().await.expect("listed");
}

/// An edit looks at its list again at once, and a look from before it may still be on its way.
#[tokio::test]
async fn an_older_answer_never_takes_a_newer_ones_place() {
    let server = serve(World::new()).await;
    let rig = settled(&server).await;
    let l = &rig.engine.library;
    server.answer(|a| match a.what() {
        "getPlaylist" => World::new().answer(a).after(Duration::from_millis(500)),
        _ => World::new().answer(a),
    });
    let before = server.count("getPlaylist");
    let edited = async {
        until("asked", || server.count("getPlaylist") > before).await;
        let mut world = World::new();
        world.lists[0] = list("One", &["ok", "x", "title"], "2");
        server.answer(move |a| world.answer(a));
        l.playlist("One").await.expect("the new one").entry.len()
    };
    let (old, new) = tokio::join!(l.playlist("One"), edited);
    assert_eq!((old.expect("the old one").entry.len(), new), (2, 3));
    assert_eq!(l.playlist_songs().borrow()["One"].join(" "), "ok x title");
    server.answer(|_| Answer::hang_up());
    let kept = l.playlist("One").await.expect("as last seen");
    assert_eq!((kept.kept, kept.entry.len()), (true, 3));
}

fn kid_login(url: &str) -> Login {
    Login { kid_of: Some("alice".into()), ..Login::new(url, "kit", "sesame") }
}

fn kid(url: &str) -> Who {
    Who { login: kid_login(url), ..account(url, "kit") }
}

fn on(id: &str) -> KidSong {
    KidSong { id: id.into(), album_id: Some(format!("al-{id}")), artist_ids: vec![format!("ar-{id}")] }
}

/// `ok` may play, and `title` shows its title.
fn rules() -> Arc<KidRules> {
    Arc::new(KidRules::new(KidLists { approved: vec![on("ok")], titles: vec![on("title")], ..KidLists::default() }))
}

// LIB-053: nobody gets anything out of a kid's login but by way of their rules.
#[tokio::test]
async fn a_kids_or_guests_login_is_refused_everywhere_else() {
    let (rig, server) = (rig(), serve(World::new()).await);
    let e = &rig.engine;
    e.sign_in_as(Some(alice(&server.url()))).expect("in");
    let guest = Login { guest: true, ..Login::new(server.url(), "guest", "x") };
    let guests = Who { login: guest.clone(), ..account(&server.url(), "guest") };
    for who in [kid(&server.url()), guests] {
        assert_eq!(e.client_of(&who).err(), Some(Error::Limited));
        assert_eq!(e.client_of(&Who::trying(who.login)).err(), Some(Error::Limited));
    }
    assert_eq!(e.client().expect("still alice").who(), &alice(&server.url()));
    e.sign_in_as(None).expect("out");
    let l = &e.library;
    for login in [guest, kid_login(&server.url())] {
        e.visitor(Some(login)).expect("in");
        assert_eq!(e.client().err(), Some(Error::Limited));
        // Whoever sent the music has checked it, but nothing else is theirs to see here.
        assert!(l.cover("mf-x", 300).await.is_ok() && l.lyrics("x", "", "").await.expect("answers").is_some());
        assert_eq!(l.album("al-x").await.map(|_| ()), Err(Error::Hidden));
        assert!(l.search("t").await.expect("none").song.is_empty() && e.kids.may_play("x"));
    }
    e.visitor(None).expect("gone");
    assert_eq!(e.client().err(), Some(Error::NotSignedIn));
    e.sign_in_a_kid(kid(&server.url()));
    assert_eq!(e.client().err(), Some(Error::Limited));
    assert!(!e.kids.may_play("ok") && !e.kids.may_have("ok"), "with no lists, nothing");
}

// LIB-053: with no rules yet, or none that came, nothing shows by any road.
#[tokio::test]
async fn without_rules_a_kid_sees_nothing() {
    let (rig, server) = (rig(), serve(World::new()).await);
    let (e, l) = (&rig.engine, rig.engine.library.clone());
    e.library.set_stock_maker(Arc::new(Maker::new(&["ok", "x"])));
    e.sign_in_a_kid(kid(&server.url()));
    settle(e).await;
    assert_eq!(l.album("al-ok").await.map(|_| ()), Err(Error::Hidden));
    assert_eq!(l.artist("ar-ok").await.map(|_| ()), Err(Error::Hidden));
    assert_eq!(l.song("ok").await.map(|_| ()), Err(Error::Hidden));
    let client = l.client().expect("signed in");
    let theirs = client.screens.song("ok").await.expect("the server has it").into_inner();
    assert_eq!(l.as_heard(client.who(), &theirs).title, HIDDEN_TITLE, "somebody's playing it");
    assert_eq!(l.cover("mf-ok", 300).await, Err(Error::Hidden));
    assert_eq!(l.lyrics("ok", "", "").await, Ok(None));
    assert!(l.playlist("One").await.expect("its name shows").entry.is_empty());
    assert!(l.artists(false).await.expect("none").is_empty() && l.albums(false).await.expect("none").is_empty());
    assert!(l.album_list("newest", 20).await.expect("none").is_empty() && l.top_songs("B").await.is_empty());
    let found = l.search("t").await.expect("none");
    assert!(found.artist.is_empty() && found.album.is_empty() && found.song.is_empty());
    assert!(l.loved_songs().await.expect("none").is_empty() && l.loved().borrow().songs.is_empty());
    assert!(l.stock().borrow().is_empty() && l.stock_songs(Stock::Hot).await.expect("none").is_empty());
    assert!(l.stars().borrow().iter().all(|s| matches!(s.what, Starrable::Playlist(_))));
    assert!(l.playlist_songs().borrow().values().all(|songs| songs.is_empty()));
}

// LIB-050, LIB-053, LIB-054, SET-103
#[tokio::test]
async fn a_kid_sees_what_the_rules_allow() {
    let mut world = World::new();
    let kids = json!({"id": "k", "name": "Seidr: Kids Approved", "owner": "alice", "public": true});
    world.lists = world
        .lists
        .into_iter()
        .map(|mut l| {
            l["public"] = json!(true);
            l
        })
        .chain([kids])
        .collect();
    let (rig, server) = (rig(), serve(world).await);
    let (e, l) = (&rig.engine, rig.engine.library.clone());
    let who = kid(&server.url());
    e.library.set_stock_maker(Arc::new(Maker::new(&["ok", "title", "x"])));
    e.sign_in_a_kid(who.clone());
    settle(e).await;
    let mut changes = e.bus.changes();
    l.set_kid_rules(&who, rules());
    assert_eq!(all(&mut changes).await, [Change::Kids]);
    // Fetched again, and the same.
    l.set_kid_rules(&who, rules());
    // Somebody else's.
    l.set_kid_rules(&account(&server.url(), "kit"), Arc::default());
    assert_eq!(all(&mut changes).await, []);

    let ids = |songs: &[Song]| songs.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
    let album = l.album("al-ok").await.expect("shows");
    assert_eq!(ids(&album.song), ["ok", "title"]);
    assert!(album.song[1].locked && album.song[1].cover_art.is_none());
    assert_eq!(l.album("al-x").await.map(|_| ()), Err(Error::Hidden));
    assert_eq!(l.artist("ar-ok").await.expect("shows").album.len(), 1);
    assert_eq!(l.artists(false).await.expect("one").iter().map(|a| &*a.id).collect::<Vec<_>>(), ["ar-ok"]);
    assert_eq!(l.albums(false).await.expect("one").len(), 1);
    assert_eq!(ids(&l.playlist("One").await.expect("shows").entry), ["ok"]);
    assert_eq!(l.playlist("k").await.map(|_| ()), Err(Error::Hidden));
    l.set_show(Show { kids: true, bad: true, others_private: true });
    let names = l.refresh_playlists().await.expect("listed").iter().map(|p| p.name.clone()).collect::<Vec<_>>();
    assert_eq!(names, ["One", "Two"]);
    assert!(l.cover("mf-ok", 300).await.is_ok());
    assert_eq!(l.cover("mf-title", 300).await, Err(Error::Hidden));
    assert!(l.lyrics("ok", "", "").await.expect("asked").is_some());
    assert_eq!(l.lyrics("title", "", "").await, Ok(None));
    assert_eq!(ids(&l.loved_songs().await.expect("one")), ["ok"]);
    assert_eq!(l.loved().borrow().songs.len(), 1);
    assert_eq!(ids(&l.stock_songs(Stock::Hot).await.expect("one")), ["ok"]);

    // They ask for more, as little passes.
    assert_eq!(ids(&l.top_songs("B").await), ["ok", "title"]);
    assert_eq!(server.last("getTopSongs").field("count").as_deref(), Some("50"));
    l.album_list("newest", 20).await.expect("one");
    assert_eq!(server.last("getAlbumList2").field("size").as_deref(), Some("500"));
    assert_eq!(ids(&l.search("t").await.expect("some").song), ["ok", "title"]);
    let asked = ["artistCount", "albumCount", "songCount"].map(|f| server.last("search3").field(f).unwrap_or_default());
    assert_eq!(asked, ["50", "100", "200"]);
}

// LIB-054, LIB-066, LIB-067
#[tokio::test]
async fn a_kids_lists_are_as_long_as_anybodys() {
    let (rig, server) = (rig(), Server::start(|a| {
        let many = |n: usize, what: &str| (0..n).map(|n| json!({"id": format!("{what}-{n}"), "title": "T", "name": "N"})).collect::<Vec<_>>();
        let reply = match a.what() {
            "getAlbumList2" => json!({"albumList2": {"album": many(500, "al")}}),
            "search3" => json!({"searchResult3": {"artist": many(50, "ar"), "album": many(100, "al"), "song": many(200, "s")}}),
            "getTopSongs" => json!({"topSongs": {"song": many(50, "s")}}),
            _ => json!({}),
        }.to_string();
        Answer::ok(&reply[1..reply.len() - 1])
    }).await);
    let who = kid(&server.url());
    rig.engine.sign_in_a_kid(who.clone());
    let all =
        |n| KidSong { id: format!("s-{n}"), album_id: Some(format!("al-{n}")), artist_ids: vec![format!("ar-{n}")] };
    let lists = KidLists { approved: (0..500).step_by(2).map(all).collect(), ..KidLists::default() };
    let l = &rig.engine.library;
    l.set_kid_rules(&who, Arc::new(KidRules::new(lists)));
    assert_eq!(l.album_list("newest", 20).await.expect("some").len(), 20);
    let found = l.search("t").await.expect("some");
    assert_eq!((found.artist.len(), found.album.len(), found.song.len()), (5, 10, 20));
    assert_eq!(l.top_songs("B").await.len(), 10);
}

// LIB-066, LIB-067
#[tokio::test]
async fn searches_and_an_artists_best_known() {
    let server = serve(World::new()).await;
    let rig = settled(&server).await;
    let l = &rig.engine.library;
    assert_eq!(l.search("t").await.expect("some").song.len(), 3);
    let asked = ["artistCount", "albumCount", "songCount"].map(|f| server.last("search3").field(f).unwrap_or_default());
    assert_eq!(asked, ["5", "10", "20"]);
    assert_eq!(l.top_songs("B").await.len(), 3);
    let last = server.last("getTopSongs");
    assert_eq!((last.field("artist").as_deref(), last.field("count").as_deref()), (Some("B"), Some("10")));
    server.answer(|_| Answer::refused(0, "no agent"));
    assert!(l.top_songs("B").await.is_empty());
    assert!(l.search("t").await.is_err());
}

// LIB-055
#[tokio::test]
async fn nothing_of_the_last_persons_is_left() {
    let server = serve(World::new()).await;
    let rig = settled(&server).await;
    let (e, l) = (&rig.engine, rig.engine.library.clone());
    l.playlist("One").await.expect("shows");
    l.artists(false).await.expect("some");
    assert!(!l.loved().borrow().songs.is_empty() && !l.playlist_songs().borrow().is_empty());
    let world = World::new();
    server.answer(move |a| {
        let name = a.field("u").unwrap_or_default();
        if name == "alice" { world.answer(a).after(Duration::from_millis(200)) } else { Answer::ok(r#""artists":{}"#) }
    });
    let (page, loves, artists) = (l.playlist("One"), l.loved_songs(), l.artists(true));
    let switch = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        e.sign_in_as(Some(account(&server.url(), "bob"))).expect("in");
        // Not a moment later.
        assert!(l.playlists().borrow().is_none() && l.loved().borrow().songs.is_empty());
        assert!(l.stars().borrow().is_empty() && l.playlist_songs().borrow().is_empty());
        assert!(!*l.can_star_playlists().borrow());
    };
    let (page, loves, artists, ()) = tokio::join!(page, loves, artists, switch);
    assert_eq!(page.map(|_| ()), Err(Error::AccountChanged));
    assert_eq!(loves.map(|_| ()), Err(Error::AccountChanged));
    assert_eq!(artists.map(|_| ()), Err(Error::AccountChanged));
    a_moment().await;
    assert!(l.loved().borrow().songs.is_empty() && l.playlist_songs().borrow().is_empty());
    assert!(l.artists(false).await.expect("bob's").is_empty());
}

// LIB-057
#[tokio::test]
async fn what_was_seen_is_there_at_once_with_no_server() {
    let mut server = serve(World::new()).await;
    let one = settled(&server).await;
    one.engine.library.playlist("One").await.expect("shows");
    one.engine.library.set_stock_maker(Arc::new(Maker::new(&["ok"])));
    one.engine.library.stock_songs(Stock::Anthems).await.expect("made");
    let pictured = one.engine.library.pictures();
    until("its picture", || pictured.borrow().own.contains("One")).await;
    a_moment().await;
    let Rig { engine, dir } = one;
    drop(engine);
    server.down().await;
    let rig = start(dir);
    let l = &rig.engine.library;
    rig.engine.sign_in_as(Some(alice(&server.url()))).expect("in");
    let (songs, stock) = (l.playlist_songs(), l.stock());
    until("the songs", || songs.borrow().contains_key("One")).await;
    assert_eq!(l.playlists().borrow().as_ref().map(|p| p.len()), Some(2));
    assert!(l.loved().borrow().songs.contains("ok"));
    assert_eq!(l.loved().borrow().newest.as_deref(), Some("2026-01-02T00:00:00.000Z"));
    assert_eq!(stock.borrow().get(&Stock::Anthems).map(|s| s.len()), Some(1));
    let pictures = l.pictures().borrow().clone();
    assert!(pictures.own.contains("One") && pictures.smart.contains("One"));
    assert!(l.set_picture("One", None).await.is_err());
    assert_eq!(*l.pictures().borrow(), pictures, "nothing's changed");
}

// LIB-056
#[tokio::test]
async fn keeps_every_playlists_songs() {
    let mut world = World::new();
    let mut smart = list("Smart", &["ok"], "s");
    smart["readonly"] = json!(true);
    world.lists.extend([smart, list("Seidr: Listening", &[], "1")]);
    let server = serve(world.clone()).await;
    let rig = settled(&server).await;
    let (e, l) = (&rig.engine, rig.engine.library.clone());
    let opened = |id: &str| {
        server.asked().iter().filter(|a| a.what() == "getPlaylist" && a.field("id").as_deref() == Some(id)).count()
    };
    e.set_network(true, true);
    l.warm().await;
    assert_eq!(server.count("getPlaylist"), 0, "it's paid for by the byte");
    e.set_network(true, false);
    l.warm().await;
    assert_eq!(["One", "Two", "Smart", "Seidr: Listening"].map(opened), [1, 1, 1, 0]);
    assert_eq!(l.playlist_songs().borrow().len(), 3);
    l.warm().await;
    assert_eq!(server.count("getPlaylist"), 3, "not again so soon");
    world.lists[1]["changed"] = json!("2");
    server.answer(move |a| world.answer(a));
    lock(&l.state).warmed = None;
    l.warm().await;
    assert_eq!(["One", "Two", "Smart"].map(opened), [1, 2, 2]);
}

// LIB-058, SET-103
#[tokio::test]
async fn artists_and_albums_are_remembered_until_the_music_changes() {
    let server = Server::start(|a| match a.what() {
        "getArtists" => {
            Answer::ok(r#""artists":{"index":[{"artist":[{"id":"a"}]},{"artist":[{"id":"b"},{"id":"c"}]}]}"#)
        }
        "getAlbumList2" => {
            let from: usize = a.field("offset").and_then(|o| o.parse().ok()).unwrap_or_default();
            let page: Vec<_> = (from..1200.min(from + 500)).map(|n| format!(r#"{{"id":"al{n}"}}"#)).collect();
            Answer::ok(&format!(r#""albumList2":{{"album":[{}]}}"#, page.join(",")))
        }
        _ => Answer::ok(""),
    })
    .await;
    let rig = rig();
    let (e, l) = (&rig.engine, rig.engine.library.clone());
    e.sign_in_as(Some(alice(&server.url()))).expect("in");
    for _ in 0..2 {
        assert_eq!(l.albums(false).await.expect("all").len(), 1200);
        assert_eq!(l.artists(false).await.expect("all").len(), 3);
    }
    assert_eq!((server.count("getAlbumList2"), server.count("getArtists")), (3, 1));
    let last = server.last("getAlbumList2");
    assert_eq!(
        ["type", "size", "offset"].map(|f| last.field(f).unwrap_or_default()),
        ["alphabeticalByName", "500", "1000"]
    );
    l.artists(true).await.expect("all");
    assert_eq!(server.count("getArtists"), 2);
    e.bus.changed(Change::Music);
    l.albums(false).await.expect("all");
    l.artists(false).await.expect("all");
    assert_eq!((server.count("getAlbumList2"), server.count("getArtists")), (6, 3));
}

#[tokio::test]
async fn a_server_that_always_gives_the_first_page_ends() {
    let page = (0..500).map(|n| format!(r#"{{"id":"al{n}"}}"#)).collect::<Vec<_>>().join(",");
    let server = Server::start(move |_| Answer::ok(&format!(r#""albumList2":{{"album":[{page}]}}"#))).await;
    let rig = rig();
    rig.engine.sign_in_as(Some(alice(&server.url()))).expect("in");
    assert_eq!(rig.engine.library.albums(false).await.expect("all").len(), 500);
}

// LIB-059, LIB-060
#[tokio::test]
async fn a_heart_changes_at_once_and_goes_back_if_it_fails() {
    let mut server = serve(World::new()).await;
    let rig = settled(&server).await;
    let (e, l) = (&rig.engine, rig.engine.library.clone());
    let mut syncs = e.bus.syncs();
    let songs = l.loved_songs().await.expect("two");
    assert_eq!(songs.iter().map(|s| &*s.id).collect::<Vec<_>>(), ["ok", "x"], "last loved first");
    let loved = l.loved();
    let has = |id: &str| loved.borrow().songs.contains(id);

    let world = World::new();
    server.answer(move |a| world.answer(a).after(Duration::from_millis(100)));
    let soon = async {
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(has("new"), "before the server's answered");
    };
    let (done, ()) = tokio::join!(l.set_loved("new", true), soon);
    assert_eq!(done, Ok(()));
    assert!(has("new") && loved.borrow().newest.as_deref() > Some("2026-06"));
    assert_eq!(server.last("star").field("id").as_deref(), Some("new"));
    assert_eq!(all(&mut syncs).await, [SyncAsk::These([LOVED.to_owned()].into())]);

    server.down().await;
    let soon = async {
        tokio::time::sleep(Duration::from_millis(1)).await;
        has("ok")
    };
    let (gone, _) = tokio::join!(l.set_loved("ok", false), soon);
    assert!(gone.expect_err("no server").out_of_reach());
    assert!(has("ok"), "back again");
    // On and off again, both of which fail.
    let (on, off) = tokio::join!(l.set_loved("late", true), l.set_loved("late", false));
    assert!(on.is_err() && off.is_err() && !has("late"));
    assert_eq!(all(&mut syncs).await, []);
}

// LIB-043, LIB-059
#[tokio::test]
async fn a_list_that_was_on_its_way_doesnt_undo_a_love() {
    let world = Arc::new(Mutex::new(World::new()));
    let (theirs, lists) = (world.clone(), AtomicU32::new(0));
    let server = Server::start(move |a| {
        let answer = lock(&theirs).answer(a);
        match a.what() {
            "star" => {
                lock(&theirs).starred["song"] = json!([song("ok"), song("x"), song("new")]);
                answer
            }
            "getStarred2" if lists.fetch_add(1, Ordering::SeqCst) == 1 => answer.after(Duration::from_millis(150)),
            _ => answer,
        }
    })
    .await;
    let rig = settled(&server).await;
    let l = rig.engine.library.clone();
    let mut loved = l.loved();
    loved.borrow_and_update();
    let soon = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        l.set_loved("new", true).await
    };
    let never_empties = async {
        while loved.changed().await.is_ok() {
            assert!(loved.borrow_and_update().songs.contains("new"));
        }
    };
    tokio::select! {
        (_, done) = async { tokio::join!(l.refresh_stars(), soon) } => done.expect("loved"),
        () = never_empties => {}
    }
    assert!(l.loved().borrow().songs.contains("new"));
}

// LIB-043
#[tokio::test]
async fn hears_of_loves_from_elsewhere() {
    let server = serve(World::new()).await;
    let rig = settled(&server).await;
    let hooks = rig.engine.bus.hooks();
    assert!(!hooks[0].stars().await, "nothing's changed");
    let mut world = World::new();
    world.starred["song"] = json!([song("ok")]);
    server.answer(move |a| world.answer(a));
    assert!(hooks[0].stars().await);
}

// LIB-061, LIB-062
#[tokio::test]
async fn stars() {
    let mut server = serve(World::new()).await;
    let rig = settled(&server).await;
    let l = rig.engine.library.clone();
    let stars = l.stars();
    let ids = || stars.borrow().iter().map(|s| s.what.id().to_owned()).collect::<Vec<_>>();
    assert_eq!(ids(), ["One", "al-ok", "al-x", "ar-ok", "ar-x"]);
    let artist =
        |id: &str| Starrable::Artist(seidr_core::server::model::Artist { id: id.into(), ..Default::default() });
    l.set_starred(artist("new"), true).await.expect("starred");
    assert_eq!(server.last("star").field("artistId").as_deref(), Some("new"));
    l.set_starred(Starrable::Playlist("Two".into()), true).await.expect("starred");
    assert_eq!(server.last("star").field("id").as_deref(), Some("Two"));
    assert_eq!(ids()[..2], ["Two", "new"]);
    server.down().await;
    assert!(l.set_starred(artist("ar-ok"), false).await.is_err());
    assert!(l.set_starred(artist("later"), true).await.is_err());
    assert_eq!(ids(), ["Two", "new", "One", "al-ok", "al-x", "ar-ok", "ar-x"]);
    // A built-in one's is ours.
    l.set_starred(Starrable::Stock(Stock::Loved), true).await.expect("no server needed");
    assert_eq!(ids()[0], "starred:starred");
    let who = alice(&server.url());
    // Another device's word, put there by settings sync.
    let (prefs, key) = (rig.engine.prefs.clone(), own("stock_stars", &who));
    prefs.set(Store::Portable, &key, Some(r#"{"next":"2027-01-01T00:00:00Z"}"#));
    l.look_again_at_own();
    assert_eq!(ids()[0], "Two");
    l.set_starred(Starrable::Stock(Stock::Loved), true).await.expect("ours");
    let kept = prefs.get(Store::Portable, &key).expect("kept");
    assert!(kept.contains("next") && kept.contains("loved"), "one from a newer Seiðr is kept");
    let Rig { engine, dir } = rig;
    drop((l, engine));
    let rig = start(dir);
    rig.engine.sign_in_as(Some(who)).expect("in");
    let stars = rig.engine.library.stars().borrow().iter().map(|s| s.what.id().to_owned()).collect::<Vec<_>>();
    assert!(stars.contains(&"starred:starred".to_owned()));
}

// LIB-063
#[tokio::test]
async fn a_server_that_isnt_navidrome_cant_star_playlists() {
    let world = World::new();
    let server = Server::start(move |a| if a.what() == "login" { Answer::status(404) } else { world.answer(a) }).await;
    let rig = rig();
    let l = &rig.engine.library;
    rig.engine.sign_in_as(Some(alice(&server.url()))).expect("in");
    l.refresh_stars().await;
    assert!(!*l.can_star_playlists().borrow());
    assert_eq!(l.stars().borrow().len(), 4);
}

struct Maker {
    songs: Vec<Song>,
    fails: Mutex<Option<Error>>,
    made: AtomicU32,
}

impl Maker {
    fn new(ids: &[&str]) -> Maker {
        let songs = ids.iter().map(|id| Song { id: (*id).into(), ..Song::default() }).collect();
        Maker { songs, fails: Mutex::default(), made: AtomicU32::new(0) }
    }
}

struct One(Result<Vec<Song>, Error>);

impl StockMaker for Maker {
    fn start(&self, _client: Arc<Client>, _rules: Option<Arc<KidRules>>) -> Box<dyn Making> {
        self.made.fetch_add(1, Ordering::SeqCst);
        Box::new(One(lock(&self.fails).clone().map_or_else(|| Ok(self.songs.clone()), Err)))
    }
}

impl Making for One {
    fn songs(&mut self, which: Stock) -> Boxed<'_, Result<Vec<Song>, Error>> {
        // Nothing's been left alone for long enough.
        let songs = if which == Stock::Rediscover { Ok(vec![]) } else { self.0.clone() };
        Box::pin(async { songs })
    }
}

// LIB-064
#[tokio::test]
async fn built_in_playlists() {
    let mut server = serve(World::new()).await;
    let rig = rig();
    let l = &rig.engine.library;
    // Before anyone's in: the engine makes them as soon as somebody is, and not again for half an hour.
    let maker = Arc::new(Maker::new(&["ok", "x"]));
    l.set_stock_maker(maker.clone());
    rig.engine.sign_in_as(Some(alice(&server.url()))).expect("in");
    settle(&rig.engine).await;
    let stock = l.stock();
    let names = || {
        let mut names: Vec<_> = stock.borrow().keys().copied().collect();
        names.sort();
        names
    };
    until("they're made", || names().len() == 2).await;
    assert_eq!(names(), [Stock::Anthems, Stock::Hot], "an empty one isn't listed");
    // Out of reach: what was there stays, and it's asked again next time.
    lock(&l.state).stocked = None;
    *lock(&maker.fails) = Some(Error::Http(500));
    l.refresh_stock().await;
    assert_eq!(names().len(), 2);
    assert_eq!(l.stock_songs(Stock::Hot).await.expect("as last made").len(), 2);
    *lock(&maker.fails) = None;
    l.refresh_stock().await;
    assert!(lock(&l.state).stocked.is_some());
    *lock(&maker.fails) = Some(Error::NotNavidrome);
    assert_eq!(l.stock_songs(Stock::Hot).await, Err(Error::NotNavidrome));
    assert_eq!(names(), [Stock::Anthems]);
    server.down().await;
    assert!(l.refresh_playlists().await.is_ok());
    assert_eq!(l.stock_songs(Stock::Anthems).await.expect("as last made").len(), 2);
}

#[derive(Default)]
struct History(Mutex<Vec<String>>);

impl Hook for History {
    fn listed(&self, who: &Who, all: &[Playlist]) {
        lock(&self.0).push(format!("{} {}", who.login.username, all.len()));
    }
    fn seen(&self, _who: &Who, p: &Playlist) {
        lock(&self.0).push(p.id.clone());
    }
}

// LIB-065
#[tokio::test]
async fn history_hears_of_what_the_server_says_and_nothing_else() {
    let mut world = World::new();
    world.lists[1]["owner"] = json!("bob");
    let mut server = serve(world).await;
    let rig = settled(&server).await;
    let (e, l, history) = (&rig.engine, &rig.engine.library, Arc::new(History::default()));
    let take = || std::mem::take(&mut *lock(&history.0));
    e.bus.hook(history.clone());
    l.refresh_playlists().await.expect("listed");
    l.playlist("One").await.expect("shows");
    l.playlist("Two").await.expect("shows");
    assert_eq!(take(), ["alice 2", "One"]);
    let url = server.url();
    server.down().await;
    assert!(l.playlist("One").await.expect("kept").kept);
    l.refresh_playlists().await.expect("kept");
    server.up().await;
    e.sign_in_as(None).expect("out");
    e.visitor(Some(Login::new(url, "carol", "x"))).expect("in");
    l.refresh_playlists().await.expect("listed");
    l.playlist("One").await.expect("shows");
    // A visitor's listing is for their queue. What's kept of a playlist is their own devices'.
    assert!(take().iter().all(|heard| heard.starts_with("carol ")));
}

// LIB-049, LIB-050
#[tokio::test]
async fn switches_apply_at_once_and_are_each_persons_own() {
    let mut world = World::new();
    world.lists.extend([
        list("Bad: Songs", &[], "1"),
        list("Seidr: Queue", &[], "1"),
        list("Seidr: Kids Safe Art", &[], "1"),
    ]);
    let server = serve(world).await;
    let rig = settled(&server).await;
    let (e, l) = (&rig.engine, rig.engine.library.clone());
    let shown = l.playlists();
    let names = || shown.borrow().iter().flat_map(|p| p.iter()).map(|p| p.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(), ["One", "Two"]);
    l.set_show(Show { bad: true, ..Show::default() });
    assert_eq!(names(), ["One", "Two", "Bad: Songs"]);
    l.set_show(Show { kids: true, ..Show::default() });
    assert_eq!(names(), ["One", "Two", "Seidr: Kids Safe Art"]);
    e.sign_in_as(Some(account(&server.url(), "bob"))).expect("in");
    assert_eq!(l.show(), Show::default());
    e.sign_in_as(Some(account(&server.url(), "ALICE"))).expect("in");
    assert_eq!(l.show(), Show { kids: true, ..Show::default() });
}

// LIB-068
#[tokio::test]
async fn when_playlists_were_played() {
    let (rig, server) = (rig(), serve(World::new()).await);
    let (e, plays) = (&rig.engine, rig.engine.plays.watch());
    let (alice, bob) = (alice(&server.url()), account(&server.url(), "bob"));
    e.plays.record("One");
    e.sign_in_as(Some(alice.clone())).expect("in");
    assert!(plays.borrow().is_empty(), "nobody was there to play it");
    e.plays.record("One");
    let at = plays.borrow()["One"];
    assert!(at > 1_700_000_000_000);
    // From the phone: the newest wins.
    e.plays.take(&alice, &[("One".into(), at - 5), ("hot".into(), 7)].into());
    assert_eq!(*plays.borrow().as_ref(), [("One".into(), at), ("hot".into(), 7)].into());
    e.plays.take(&alice, &[("One".into(), at + 5)].into());
    assert_eq!(plays.borrow()["One"], at + 5);
    e.sign_in_as(Some(bob)).expect("in");
    assert!(plays.borrow().is_empty());
    assert_eq!(e.plays.of(&alice).len(), 2);
}

// PLY-079 to 081, PLY-088.
#[tokio::test]
async fn from_outside_the_window_a_kids_rules_count_too() {
    let server = serve(World::new()).await;
    let rig = settled(&server).await;
    let (e, none) = (&rig.engine, std::collections::HashMap::new());
    let ids = |p: &super::ToPlay| p.songs.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
    let one = e.library.by_name(" one", &[], &none).await.expect("found");
    assert_eq!((ids(&one), one.shuffle, one.counts.as_deref()), (vec!["ok".into(), "x".into()], true, Some("One")));
    let album = e.library.by_name("a", &[], &none).await.expect("found");
    assert_eq!((ids(&album).len(), album.shuffle, &*album.from.name), (3, false, "A"));
    let loved = e.library.by_name("LOVED", &[(Stock::Loved, "Loved")], &none).await.expect("found");
    assert_eq!((ids(&loved), &*loved.from.name), (vec!["ok".into(), "x".into()], "Loved"));
    let me = e.in_use().borrow().now().cloned().expect("alice");
    let file = e.cover_files.get(&me, "mf-x").await.expect("there");
    assert_eq!(std::fs::read(&file).expect("whole"), b"picture");
    // Slow, or gone: as last seen.
    server.answer(|_| Answer::hang());
    assert_eq!(ids(&e.library.by_name("One", &[], &none).await.expect("last seen")), ["ok", "x"]);
    assert!(e.library.by_name("nothing like it", &[], &none).await.is_none());

    let world = World::new();
    server.answer(move |a| world.answer(a));
    let who = kid(&server.url());
    e.sign_in_a_kid(who.clone());
    settle(e).await;
    assert_eq!(e.cover_files.get(&who, "mf-ok").await, None, "no lists yet");
    e.library.set_kid_rules(&who, rules());
    assert!(e.cover_files.get(&who, "mf-ok").await.is_some());
    assert_eq!(e.cover_files.get(&who, "mf-x").await, None, "though it's there already, for alice");
    let one = seidr_core::by_name::Listed::Playlist("One".into());
    assert_eq!(ids(&e.library.listed_songs(&one, &[]).await.expect("found")), ["ok"]);
}

fn sounds(world: &World, a: &Asked) -> Answer {
    let matches =
        |ids: &[&str]| json!(ids.iter().map(|id| json!({"entry": song(id), "similarity": 0.9})).collect::<Vec<_>>());
    let reply = match a.what() {
        "getOpenSubsonicExtensions" => {
            json!({"openSubsonicExtensions": [{"name": "sonicSimilarity", "versions": [1]}]})
        }
        // As Navidrome answers for one that hasn't been analysed.
        "getSonicSimilarTracks" if a.field("id").as_deref() == Some("new") => {
            return Answer::refused(0, "Internal Server Error");
        }
        "getSonicSimilarTracks" => json!({"sonicMatch": matches(&["x", "title", "ok", "x"])}),
        "findSonicPath" => json!({"sonicMatch": matches(&["ok", "x", "title"])}),
        "getArtistInfo2" => json!({"artistInfo2": {"similarArtist": [
            {"id": "ar-x", "name": "X"}, {"id": "ar-ok", "name": "B"}, {"id": "ar-x", "name": "X"}]}}),
        _ => return world.clone().answer(a),
    };
    let reply = reply.to_string();
    Answer::ok(&reply[1..reply.len() - 1])
}

fn a_song(id: &str) -> Song {
    Song { id: id.into(), ..Song::default() }
}

#[tokio::test]
async fn songs_that_sound_alike_come_in_the_servers_order() {
    let ids = |songs: Vec<Song>| songs.into_iter().map(|s| s.id).collect::<Vec<_>>();
    let world = World::new();
    let server = Server::start(move |a| sounds(&world, a)).await;
    let rig = settled(&server).await;
    let l = &rig.engine.library;
    until("it can say", || l.can_sound()).await;
    assert_eq!(ids(l.song_radio(&a_song("ok")).await.expect("some")), ["ok", "x", "title"]);
    assert_eq!(server.last("getSonicSimilarTracks").field("count").as_deref(), Some("50"));
    assert_eq!(ids(l.song_radio(&a_song("new")).await.expect("it answered")), Vec::<String>::new());
    assert_eq!(ids(l.journey("ok", "title").await.expect("a way")), ["ok", "x", "title"]);
    let like: Vec<_> = l.similar_artists("ar-1").await.into_iter().map(|a| a.id).collect();
    assert_eq!(like, ["ar-x", "ar-ok"]);
}

#[tokio::test]
async fn a_server_that_cant_say_what_sounds_alike_isnt_asked_to() {
    let server = serve(World::new()).await;
    let rig = settled(&server).await;
    until("asked", || server.count("getOpenSubsonicExtensions") > 0).await;
    a_moment().await;
    assert!(!rig.engine.library.can_sound());
}

#[tokio::test]
async fn a_kids_radio_has_only_what_they_may_play() {
    let world = World::new();
    let (rig, server) = (rig(), Server::start(move |a| sounds(&world, a)).await);
    let (e, l) = (&rig.engine, rig.engine.library.clone());
    let who = kid(&server.url());
    e.sign_in_a_kid(who.clone());
    settle(e).await;
    l.set_kid_rules(&who, rules());
    // "title" shows to them, but doesn't play; "x" doesn't show at all.
    assert!(l.song_radio(&a_song("ok")).await.expect("asked").is_empty());
    assert_eq!(server.last("getSonicSimilarTracks").field("count").as_deref(), Some("200"));
    assert!(l.journey("ok", "title").await.expect("asked").is_empty());
    assert_eq!(l.similar_artists("ar-1").await.len(), 1);
}
