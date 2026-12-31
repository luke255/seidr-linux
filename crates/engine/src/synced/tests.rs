//! Several devices of the same person's, one server of playlists. What's merged, and how it's written, is proved in core.

use seidr_core::server::Login;
use seidr_core::sort::{AlbumSort, PlaylistSort, SongOrder, SongSort};
use seidr_core::star::Starrable;
use seidr_core::stock::Stock;
use seidr_core::synced::{has_picture, plays};
use serde_json::{Value as Json, json};

use super::*;
use crate::Engine;
use crate::engine::{Dirs, Setup};
use crate::server::tests::quick;
use crate::testing::{Answer, Asked, FakeKeys, Server, until};

#[derive(Default)]
struct There {
    lists: Vec<Json>,
    made: u32,
    /// As LMS does.
    keeps_nothing: bool,
    /// This many comments won't be written.
    refuses: u32,
}

impl There {
    fn put(&mut self, name: &str, comment: &str) -> String {
        self.made += 1;
        let id = format!("l{}", self.made);
        let public = name == List::Profile.title();
        self.lists
            .push(json!({"id": id, "name": name, "owner": "Ann", "created": id, "public": public, "comment": comment,
                               "coverArt": format!("pl-{id}")}));
        id
    }
}

fn answer(a: &Asked, there: &Mutex<There>) -> Answer {
    let mut t = lock(there);
    let of = |name| a.field(name).unwrap_or_default();
    match a.what() {
        "login" => Answer::json(r#"{"token":"t"}"#),
        "playlist" => Answer::json(r#"[{"id":"p1","name":"x","uploadedImage":""}]"#),
        "image" => Answer::json("{}"),
        "getPlaylists" => Answer::ok(&format!(r#""playlists":{{"playlist":{}}}"#, Json::from(t.lists.clone()))),
        "getPlaylist" => match t.lists.iter().find(|l| l["id"] == *of("id")) {
            Some(l) => Answer::ok(&format!(r#""playlist":{l}"#)),
            None => Answer::refused(70, "Not there"),
        },
        "createPlaylist" => {
            let id = t.put(&of("name"), "");
            Answer::ok(&format!(r#""playlist":{{"id":"{id}","name":"{}"}}"#, of("name")))
        }
        "updatePlaylist" if t.refuses > 0 => {
            t.refuses -= 1;
            Answer::status(500)
        }
        "updatePlaylist" => {
            let keeps = !t.keeps_nothing;
            let list = t.lists.iter_mut().find(|l| l["id"] == *of("playlistId")).expect("one of them");
            list["comment"] = if keeps { of("comment").into() } else { "".into() };
            list["public"] = (of("public") == "true").into();
            Answer::ok("")
        }
        "deletePlaylist" => {
            t.lists.retain(|l| l["id"] != *of("id"));
            Answer::ok("")
        }
        _ => Answer::ok(""),
    }
}

struct World {
    server: Server,
    there: Arc<Mutex<There>>,
}

impl World {
    async fn new() -> World {
        let there = Arc::new(Mutex::new(There::default()));
        let answers = there.clone();
        World { server: Server::start(move |a| answer(a, &answers)).await, there }
    }

    fn comments(&self, list: List) -> Vec<String> {
        let there = lock(&self.there);
        let found = there.lists.iter().filter(|l| l["name"] == list.title());
        found.map(|l| l["comment"].as_str().unwrap_or_default().to_owned()).collect()
    }

    /// What the one list of that kind says.
    fn set(&self, list: List) -> Set {
        self.comments(list).first().and_then(|c| Comment::parse(c)).map(|c| c.now.set).unwrap_or_default()
    }

    /// Without what devices know each other by.
    fn chosen(&self) -> Set {
        let mut set = self.set(List::Settings);
        set.remove(secret::NAME);
        set
    }

    fn word(&self, list: List, name: &str) -> Option<String> {
        self.set(list).get(name).and_then(|s| s.value.as_word().map(str::to_owned))
    }

    fn say(&self, list: List, comment: &str) {
        let mut there = lock(&self.there);
        match there.lists.iter_mut().find(|l| l["name"] == list.title()) {
            Some(l) => l["comment"] = comment.into(),
            None => _ = there.put(list.title(), comment),
        }
    }
}

struct Device {
    e: Engine,
    who: Who,
    dir: tempfile::TempDir,
}

fn start(dir: tempfile::TempDir) -> (Engine, tempfile::TempDir) {
    let dirs = Dirs { data: dir.path().join("data"), cache: dir.path().join("cache") };
    let setup = Setup { limits: quick(), pace: Pace(20), ..Setup::new(dirs, "test", FakeKeys::open()) };
    (Engine::start(setup).expect("starts"), dir)
}

impl Device {
    async fn new(world: &World) -> Device {
        let (e, dir) = start(tempfile::tempdir().expect("folder"));
        e.accounts.sign_in(Login::new(world.server.url(), "ann", "x"), false).await.expect("in");
        let id = e.accounts.watch().borrow().in_use.clone().expect("in use");
        let who = e.accounts.who(&id).expect("ann");
        // Whatever arriving does is over.
        e.accounts.refresh(&who).await;
        let device = Device { e, who, dir };
        // Its key takes a while to work out, and then it says it's one of theirs.
        until("listed", || device.e.synced.device_key(device.id(), device.e.connect.id()).is_some()).await;
        device.sync().await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        device
    }

    fn id(&self) -> &AccountId {
        self.who.id().expect("an account")
    }

    fn key(&self, name: &str) -> String {
        own_by_id(name, self.id())
    }

    fn get(&self, name: &str) -> Option<String> {
        self.e.prefs.get(Store::Portable, &self.key(name))
    }

    fn put(&self, name: &str, value: &str) {
        self.e.prefs.set(Store::Portable, &self.key(name), Some(value));
    }

    async fn sync(&self) {
        self.e.synced.sync(&self.who).await;
    }

    async fn hear(&self) {
        self.e.listing.refresh().await.expect("lists");
    }
}

fn comment(set: &[(&str, Json, i64)]) -> String {
    let set: serde_json::Map<_, _> = set.iter().map(|(n, v, t)| (n.to_string(), json!({"v": v, "t": t}))).collect();
    json!({"v": 1, "at": 1, "set": set}).to_string()
}

const FAR: i64 = 9_000_000_000_000;

// ACC-137, ACC-139, ACC-145, ACC-147, ACC-150, ACC-153 to ACC-167
#[tokio::test(flavor = "multi_thread")]
async fn what_one_device_chooses_the_others_have() {
    let world = World::new().await;
    let (phone, desk) = (Device::new(&world).await, Device::new(&world).await);
    assert!(world.chosen().is_empty() && !world.set(List::Profile).contains_key("theme"), "nobody's chosen anything");

    let title = SongOrder::new(SongSort::Title);
    phone.put("theme", "teal");
    phone.e.choices.set_grid(true);
    phone.e.choices.set_albums(AlbumSort::Year);
    phone.e.choices.set_of("p1", title, SongOrder::FIRST);
    phone.e.library.set_show(seidr_core::shelf::Show { kids: true, ..phone.e.library.show() });
    phone.e.library.set_starred(Starrable::Stock(Stock::Loved), true).await.expect("ours");
    phone.e.plays.record("p1");
    phone.e.synced.watch_wrapped(2025);
    until("it's sent", || world.word(List::Settings, "wrapped.2025").is_some()).await;
    until("the colour too", || world.word(List::Profile, "theme").as_deref() == Some("teal")).await;
    let sent = world.set(List::Settings);
    assert_eq!(sent["hide_kids_playlists"].value.as_word(), Some("false"), "the other way round");
    assert!(!sent.contains_key("hide_bad_playlists"), "not chosen");
    let public: Vec<_> =
        lock(&world.there).lists.iter().map(|l| (l["name"] == "Seidr: Profile") == l["public"]).collect();
    assert_eq!(public, [true, true]);

    let mut news = desk.e.synced.news();
    news.mark_unchanged();
    desk.e.plays.record("p2");
    desk.hear().await;
    until("the desk has it", || desk.e.choices.now().grid).await;
    until("and shows it", || news.has_changed().expect("there") && desk.get("theme").as_deref() == Some("teal")).await;
    let now = desk.e.choices.now();
    assert_eq!((now.albums, now.of("p1")), (AlbumSort::Year, Some(title)));
    assert!(desk.e.library.show().kids && desk.e.synced.watched().contains(&2025));
    assert!(desk.e.library.stars().borrow().iter().any(|s| s.what.id() == "starred:starred"));
    let mut played: Vec<_> = desk.e.plays.of(&desk.who).into_keys().collect();
    played.sort();
    assert_eq!(played, ["p1", "p2"]);

    // Taken back here, and the two change different things before either has heard of the other.
    desk.e.choices.set_of("p1", SongOrder::FIRST, SongOrder::FIRST);
    desk.e.library.set_starred(Starrable::Stock(Stock::Loved), false).await.expect("ours");
    phone.e.choices.set_playlists(PlaylistSort::Name);
    // One may write over the other: the server tells every open app of each, and they list again. That alone puts it right.
    for _ in 0..50 {
        desk.hear().await;
        phone.hear().await;
        let set = world.set(List::Settings);
        if set.contains_key("playlists_sort") && set.get("sort.p1").is_some_and(|s| s.value.is_null()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    phone.sync().await;
    desk.sync().await;
    assert_eq!(phone.e.choices.now().of("p1"), None);
    assert!(phone.e.library.stars().borrow().is_empty());
    assert_eq!(desk.e.choices.now().playlists, PlaylistSort::Name);
    assert_eq!(plays(&world.set(List::Settings)["played"].value).len(), 2);

    // Nothing more to say.
    let writes = world.server.count("updatePlaylist");
    phone.sync().await;
    desk.sync().await;
    assert_eq!(world.server.count("updatePlaylist"), writes);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_of_settings_puts_them_back_everywhere() {
    use seidr_core::synced::backup::{Backup, Here};
    let world = World::new().await;
    let (phone, desk) = (Device::new(&world).await, Device::new(&world).await);
    desk.put("theme", "teal");
    desk.e.choices.set_albums(AlbumSort::Year);
    desk.e.downloads.set_only_unmetered(false);
    desk.e.vis.love("a/b.milk", true);
    until("it's sent", || world.word(List::Settings, "album_sort").is_some()).await;
    let more = Here::from([("keep_awake".to_owned(), Value::bool(true))]);
    let text = desk.e.back_up(more).await.expect("theirs");
    let hers = [desk.e.connect.id().to_owned(), world.word(List::Settings, secret::NAME).expect("a secret")];
    assert!(hers.iter().all(|s| !text.contains(s.as_str())) && !text.contains("ann"), "{text}");
    let file = Backup::read(&text).expect("one");
    assert_eq!(file.on("keep_awake"), Some(true));

    // A colour, an order and a grid later. The grid was still the default.
    desk.put("theme", "pink");
    desk.e.choices.set_albums(AlbumSort::Name);
    desk.e.choices.set_grid(true);
    desk.e.downloads.set_only_unmetered(true);
    desk.e.vis.hide("a/b.milk");
    until("that's sent", || world.word(List::Settings, "library_grid").is_some()).await;
    phone.hear().await;
    until("the phone has it", || phone.e.choices.now().grid).await;

    assert!(desk.e.restore(&file).await);
    let now = desk.e.choices.now();
    assert_eq!((now.albums, now.grid, desk.get("theme").as_deref()), (AlbumSort::Year, false, Some("teal")));
    assert!(!desk.e.downloads.only_unmetered());
    assert!(desk.e.vis.now().loved.contains("a/b.milk") && desk.e.vis.now().hidden.is_empty());
    until("it's sent again", || world.word(List::Profile, "theme").as_deref() == Some("teal")).await;
    until("all of it", || world.set(List::Settings)["library_grid"].value.is_null()).await;
    phone.hear().await;
    until("the phone's go back too", || phone.get("theme").as_deref() == Some("teal")).await;
    // The other list comes after the colour's.
    let phones = || (phone.e.choices.now().albums, phone.e.choices.now().grid);
    until("the rest of the phone's", || phones() == (AlbumSort::Year, false)).await;

    // One for this computer only stays here, and the one for everywhere stays there.
    desk.e.synced.set_theme_here(desk.id(), true).await;
    desk.put("theme", "red");
    let file = Backup::read(&desk.e.back_up(Here::new()).await.expect("theirs")).expect("one");
    desk.e.synced.set_theme_here(desk.id(), false).await;
    assert_eq!(desk.get("theme").as_deref(), Some("teal"));
    assert!(desk.e.restore(&file).await && desk.e.synced.theme_here(desk.id()));
    desk.sync().await;
    assert_eq!(
        (desk.get("theme").as_deref(), world.word(List::Profile, "theme").as_deref()),
        (Some("red"), Some("teal"))
    );
}

/// Each is given each of its values, saved, given every other, and put back. Android's is `SettingsKeptTest`.
#[tokio::test(flavor = "multi_thread")]
async fn every_setting_comes_back_whatever_it_was_and_whatever_its_been_since() {
    use crate::backup::{HERE, HereSetting};
    use seidr_core::synced::backup::{Backup, Here};
    let world = World::new().await;
    let desk = Device::new(&world).await;
    let e = &desk.e;
    let paths = |of: &[&str]| Value::List(of.iter().map(|p| Value::text(format!("{p}.milk"))).collect());
    let values = |name: &str| match name {
        "vis_loved" => vec![paths(&["l/a"]), paths(&["l/a", "l/b"]), paths(&[])],
        "vis_hidden" => vec![paths(&["h/a"]), paths(&["h/a", "h/b"]), paths(&[])],
        "connect_port" => vec![Value::number(47_321), Value::number(0)],
        _ => vec![Value::bool(true), Value::bool(false)],
    };
    let put = |s: &HereSetting, v: &Value<'static>| {
        (s.put)(e, &Backup { at: 1, set: Set::new(), here: [(s.name.to_owned(), v.clone())].into() }, s.name);
    };
    for s in HERE {
        // Before anybody's touched it, too: that's a choice for some.
        let before = (s.get)(e);
        for was in before.clone().into_iter().chain(values(s.name)) {
            if (s.get)(e).as_ref() != Some(&was) {
                put(s, &was);
            }
            assert_eq!((s.get)(e).as_ref(), Some(&was), "{}", s.name);
            let file = Backup::read(&e.back_up(Here::new()).await.expect("theirs")).expect("one");
            for since in values(s.name) {
                put(s, &since);
                assert!(e.restore(&file).await);
                assert_eq!((s.get)(e).as_ref(), Some(&was), "{} was {was:?}, then {since:?}", s.name);
            }
        }
    }

    // Those that follow them. One never chosen is unchosen again.
    let some = |name: &str| match name {
        "theme" => ["red", "teal"].map(Value::text),
        "playlists_sort" => ["name", "updated"].map(Value::text),
        "album_sort" => ["year", "artist"].map(Value::text),
        "artist_sort" => ["albums", "plays"].map(Value::text),
        "playlist_sort_default" => ["title", "album"].map(Value::text),
        _ => [true, false].map(Value::bool),
    };
    let plain = |v: Option<Value<'static>>| v.filter(|v| !v.is_null());
    let theirs = async || Backup::read(&e.back_up(Here::new()).await.expect("theirs")).expect("one").set;
    let names: Vec<_> = theirs().await.into_iter().filter(|(_, s)| s.value.is_null()).map(|(name, _)| name).collect();
    assert_eq!(names.len(), 12, "{names:?}");
    for name in names {
        let [a, b] = some(&name);
        for was in [None, Some(a.clone()), Some(b.clone())] {
            let choose = async |v: &Option<Value<'static>>| {
                let changes = [(name.clone(), v.clone())].into();
                assert!(e.synced.restore(desk.id(), changes, None).await);
            };
            choose(&was).await;
            let file = Backup::read(&e.back_up(Here::new()).await.expect("theirs")).expect("one");
            for since in [&a, &b] {
                choose(&Some(since.clone())).await;
                assert!(e.restore(&file).await);
                assert_eq!(plain(theirs().await.remove(&name).map(|s| s.value)), was, "{name}, then {since:?}");
            }
        }
    }
}

/// Android's tests read the same one.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_from_android_is_put_back_whole() {
    use crate::backup::HERE;
    use seidr_core::synced::backup::{Backup, Here};
    let world = World::new().await;
    let desk = Device::new(&world).await;
    let file = Backup::read(include_str!("../../../../vectors/notes/settings-file.json")).expect("one");
    desk.e.evenly.choose(Some(false));
    desk.e.accounts.set_asks_who(Some(false));
    assert!(desk.e.restore(&file).await);
    for s in HERE {
        assert_eq!((s.get)(&desk.e).as_ref(), file.here.get(s.name), "{}", s.name);
    }
    let now = Backup::read(&desk.e.back_up(Here::new()).await.expect("theirs")).expect("one");
    for (name, s) in &file.set {
        assert_eq!(now.set[name].value, s.value, "{name}");
    }
}

// ACC-139: two at the same moment, and the second writes over the first.
#[tokio::test(flavor = "multi_thread")]
async fn one_written_over_comes_back() {
    let world = World::new().await;
    let desk = Device::new(&world).await;
    desk.e.choices.set_grid(true);
    until("sent", || world.word(List::Settings, "library_grid").is_some()).await;
    world.say(List::Settings, &comment(&[("album_sort", json!("year"), FAR)]));
    desk.hear().await;
    until("both", || world.chosen().len() == 2 && world.set(List::Settings).len() == 3).await;
    assert_eq!(desk.e.choices.now().albums, AlbumSort::Year);
}

// ACC-140, ACC-141, ACC-142, ACC-143, ACC-149
#[tokio::test(flavor = "multi_thread")]
async fn the_servers_win_over_old_choices_and_nothing_newer_is_lost() {
    let world = World::new().await;
    world.say(
        List::Settings,
        &comment(&[
            ("library_grid", json!(true), 5),
            ("lyrics_lookup", json!("yes"), 5),
            ("future.thing", json!({"a": [1]}), 5),
            ("star.future", json!("2027"), 5),
            ("wrapped.soon", json!(true), 5),
        ]),
    );
    let desk = Device::new(&world).await;
    assert!(desk.e.choices.now().grid && !desk.e.choices.now().look_up_lyrics);
    // Chosen before anything was synced.
    desk.e.prefs.set_quietly(Store::Portable, &desk.key("library_grid"), Some("false"));
    desk.e.prefs.set_quietly(Store::Portable, &desk.key("album_sort"), Some("year"));
    desk.e.synced.forget(desk.id()).await;
    desk.sync().await;
    assert!(desk.e.choices.now().grid, "the server's");
    let set = world.set(List::Settings);
    assert_eq!(set["album_sort"].at, 1, "it had none");
    assert_eq!(set["future.thing"].value.to_string(), r#"{"a":[1]}"#);
    assert!(!set["star.future"].value.is_null() && !set["wrapped.soon"].value.is_null());

    // A newer format isn't written, taken from, or deleted.
    for newer in [r#"{"v":2,"at":1,"set":{"library_grid":{"v":false,"t":9000000000000}}}"#, r#"{"v":2,"set":[1]}"#] {
        world.say(List::Settings, newer);
        desk.e.choices.set_artists(seidr_core::sort::ArtistSort::Plays);
        desk.hear().await;
        desk.sync().await;
        assert_eq!(world.comments(List::Settings), [newer]);
        assert!(desk.e.choices.now().grid);
    }
    // And it doesn't keep the other list (ACC-n4 on Android).
    desk.put("theme", "pink");
    desk.sync().await;
    assert_eq!(world.word(List::Profile, "theme").as_deref(), Some("pink"));
}

// ACC-145: a read or a write that fails.
#[tokio::test(flavor = "multi_thread")]
async fn what_cant_be_sent_waits_and_a_failed_read_is_never_written_over() {
    let world = World::new().await;
    let mut desk = Device::new(&world).await;
    desk.e.choices.set_grid(true);
    until("sent", || world.word(List::Settings, "library_grid").is_some()).await;
    let before = world.comments(List::Settings);

    let there = world.there.clone();
    for bad in ["status", "empty", "refused"] {
        let there = there.clone();
        world.server.answer(move |a| match (a.what(), bad) {
            ("getPlaylists", "status") => Answer::status(503),
            ("getPlaylists", "empty") => Answer::ok(""),
            ("getPlaylists", _) => Answer::refused(50, "no"),
            _ => answer(a, &there),
        });
        let writes = world.server.count("updatePlaylist") + world.server.count("createPlaylist");
        desk.e.choices.set_grid(false);
        desk.sync().await;
        assert_eq!(world.server.count("updatePlaylist") + world.server.count("createPlaylist"), writes, "{bad}");
        assert_eq!(world.comments(List::Settings), before);
    }
    // Quit, and started again.
    let Device { e, who, dir } = desk;
    drop(e);
    world.server.answer(move |a| answer(a, &there));
    let (e, dir) = start(dir);
    desk = Device { e, who, dir };
    desk.e.accounts.refresh(&desk.who).await;
    assert_eq!(world.word(List::Settings, "library_grid").as_deref(), Some("false"));

    // A list that was made but not written goes: an empty profile stands for a picture.
    lock(&world.there).lists.retain(|l| l["name"] != List::Profile.title());
    lock(&world.there).refuses = 1;
    desk.put("theme", "red");
    desk.sync().await;
    assert!(world.comments(List::Profile).is_empty());
    desk.sync().await;
    assert_eq!(world.word(List::Profile, "theme").as_deref(), Some("red"));
    assert!(!has_picture(world.comments(List::Profile).first().map(String::as_str)));
}

// ACC-144, ACC-148
#[tokio::test(flavor = "multi_thread")]
async fn two_lists_are_put_together_and_a_damaged_one_mended() {
    let world = World::new().await;
    lock(&world.there).put("Seidr: Settings", &comment(&[("library_grid", json!(true), 5)]));
    lock(&world.there).put(" Seidr: Settings ", &comment(&[("album_sort", json!("year"), 5)]));
    lock(&world.there).put("Seidr: Profile", "");
    lock(&world.there).put("Seidr: Profile", &comment(&[("theme", json!("sky"), 5)]));
    let other = json!({"id": "x", "name": "Seidr: Settings", "owner": "Bob", "created": "0", "public": true,
                       "comment": comment(&[("artist_sort", json!("plays"), 5)])});
    let mut nobodys = other.clone();
    nobodys["owner"] = Json::Null;
    lock(&world.there).lists.extend([other, nobodys]);
    let desk = Device::new(&world).await;
    let mine: Vec<_> =
        lock(&world.there).lists.iter().filter(|l| l["owner"] == "Ann").map(|l| l["id"].clone()).collect();
    assert_eq!(mine, ["l1", "l3", "l4"], "the oldest, and both profiles");
    let set = world.chosen();
    assert_eq!(set.into_keys().collect::<Vec<_>>(), ["album_sort", "library_grid"]);
    assert_eq!(desk.get("theme").as_deref(), Some("sky"));

    let good = world.comments(List::Settings)[0].clone();
    world.say(List::Settings, &good.replacen('{', "", 1));
    desk.sync().await;
    assert_eq!(world.set(List::Settings), Comment::parse(&good).expect("read").now.set);
}

// LIB-232
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_keeps_no_comments_is_left_alone() {
    let world = World::new().await;
    lock(&world.there).keeps_nothing = true;
    let desk = Device::new(&world).await;
    desk.e.choices.set_grid(true);
    until("tried", || world.server.count("updatePlaylist") == 2).await;
    desk.e.choices.set_albums(AlbumSort::Year);
    for _ in 0..3 {
        desk.sync().await;
        desk.hear().await;
    }
    assert_eq!((world.server.count("updatePlaylist"), world.server.count("createPlaylist")), (2, 2));
    assert!(desk.e.choices.now().grid && desk.e.choices.now().albums == AlbumSort::Year);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_emptied_since_is_written_again() {
    let world = World::new().await;
    let desk = Device::new(&world).await;
    desk.e.choices.set_grid(true);
    until("it's sent", || world.word(List::Settings, "library_grid").is_some()).await;
    // It's seen there first.
    tokio::time::sleep(Duration::from_millis(200)).await;
    desk.hear().await;
    world.say(List::Settings, "");
    desk.hear().await;
    until("it's back", || world.word(List::Settings, "library_grid").as_deref() == Some("true")).await;
}

// ACC-151, SET-014
#[tokio::test(flavor = "multi_thread")]
async fn a_colour_only_here() {
    let world = World::new().await;
    let desk = Device::new(&world).await;
    desk.put("theme", "red");
    desk.sync().await;
    desk.e.synced.set_theme_here(desk.id(), true).await;
    desk.put("theme", "pink");
    desk.sync().await;
    assert_eq!(world.word(List::Profile, "theme").as_deref(), Some("red"));
    world.say(List::Profile, &comment(&[("theme", json!("sky"), FAR)]));
    desk.sync().await;
    assert_eq!(desk.get("theme").as_deref(), Some("pink"));
    desk.e.synced.set_theme_here(desk.id(), false).await;
    assert_eq!(desk.get("theme").as_deref(), Some("sky"));
    desk.sync().await;
    assert_eq!(world.set(List::Profile)["theme"].at, FAR, "it wasn't chosen again");
}

// ACC-146
#[tokio::test(flavor = "multi_thread")]
async fn devices_nearby_hear_at_once_and_arent_told_it_back() {
    let world = World::new().await;
    let (phone, desk) = (Device::new(&world).await, Device::new(&world).await);
    // That it's one of theirs, by now.
    phone.e.synced.tell().await;
    let mut said = phone.e.synced.to_say();
    phone.e.synced.tell().await;
    assert!(!said.has_changed().expect("there"));
    phone.put("theme", "teal");
    phone.e.choices.set_grid(true);
    let both = |s: &Said| s["Seidr: Profile"].contains("teal") && s["Seidr: Settings"].contains("library_grid");
    let say = said.wait_for(|s| s.as_ref().is_some_and(|(_, s)| both(s))).await.expect("said").clone();
    let (id, say) = say.expect("something");
    assert_eq!(id, *phone.id());
    desk.e.synced.tell().await;
    let desks = desk.e.synced.to_say();
    desk.e.synced.heard(&say).await;
    assert!(desk.e.choices.now().grid && desk.get("theme").as_deref() == Some("teal"));
    desk.e.synced.tell().await;
    assert!(!desks.has_changed().expect("there"));
    let newer =
        [("Seidr: Settings".to_owned(), r#"{"v":3,"set":{"library_grid":{"v":false,"t":9000000000000}}}"#.to_owned())];
    desk.e.synced.heard(&newer.into()).await;
    assert!(desk.e.choices.now().grid);
}

// ACC-152, and the two that write one comment.
#[tokio::test(flavor = "multi_thread")]
async fn a_picture_and_a_colour_keep_each_other() {
    let world = World::new().await;
    let desk = Device::new(&world).await;
    desk.e.library.pictures().wait_for(|p| p.taken).await.expect("it takes them");
    for (n, colour) in ["red", "sky", "teal", "pink"].into_iter().enumerate() {
        desk.put("theme", colour);
        let has = n % 2 == 0;
        let picture =
            async { if has { desk.e.avatars.set(b"jpeg".to_vec()).await } else { desk.e.avatars.remove().await } };
        let (done, ()) = tokio::join!(picture, desk.sync());
        done.expect("goes up");
        desk.sync().await;
        assert_eq!(world.word(List::Profile, "theme").as_deref(), Some(colour));
        assert_eq!(world.word(List::Profile, "picture").as_deref(), Some(if has { "true" } else { "false" }));
        assert_eq!(world.comments(List::Profile).len(), 1);
    }
    // One that couldn't be said isn't said later.
    lock(&world.there).refuses = 1;
    assert!(desk.e.avatars.set(b"jpeg".to_vec()).await.is_err());
    desk.put("theme", "lime");
    desk.sync().await;
    assert_eq!(world.word(List::Profile, "picture").as_deref(), Some("false"));
}

// ACC-168, ACC-169, SET-105
#[tokio::test(flavor = "multi_thread")]
async fn the_guest_syncs_nothing_and_signing_out_forgets() {
    let world = World::new().await;
    let desk = Device::new(&world).await;
    desk.e.choices.set_shared(true);
    desk.e.choices.searched("abc");
    desk.e.kids.clean_on(false).await;
    desk.sync().await;
    assert!(world.chosen().is_empty());

    let mut login = Login::new(world.server.url(), "guest", "x");
    login.guest = true;
    assert!(desk.e.accounts.save_kid(desk.id(), login).await);
    let guest =
        desk.e.accounts.watch().borrow().accounts.iter().find(|a| a.guest).map(|a| a.id.clone()).expect("there");
    desk.e.accounts.pick(&guest);
    until("the guest", || desk.e.accounts.watch().borrow().in_use.as_ref() == Some(&guest)).await;
    desk.e.choices.set_grid(true);
    let guest = desk.e.accounts.who(&guest).expect("guest");
    desk.e.synced.sync(&guest).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(world.chosen().is_empty(), "{:?}", lock(&world.there).lists);
    assert_eq!(desk.e.synced.secret(guest.id().expect("an account"), true), OwnSecret::None);

    desk.e.accounts.pick(desk.id());
    until("back", || desk.e.accounts.watch().borrow().in_use.as_ref() == Some(desk.id())).await;
    desk.e.choices.set_albums(AlbumSort::Year);
    desk.sync().await;
    let who = desk.who.clone();
    desk.e.accounts.sign_out(desk.id()).await;
    desk.sync().await;
    desk.e.synced.listed(&who, &[]).await;
    assert_eq!(desk.e.synced.secret(desk.id(), false), OwnSecret::Unknown);
    assert!(desk.get("synced_settings").is_none() && desk.get("synced_settings_sent").is_none());
    assert_eq!(world.word(List::Settings, "album_sort").as_deref(), Some("year"));
}

/// What their devices know each other by is the server's: one for all of them, and nobody goes by one it hasn't shown.
#[tokio::test(flavor = "multi_thread")]
async fn an_accounts_devices_have_one_secret() {
    let world = World::new().await;
    let known = |d: &Device| match d.e.synced.secret(d.id(), false) {
        OwnSecret::Kept(secret) => Some(secret),
        _ => None,
    };
    let phone = Device::new(&world).await;
    let first = known(&phone).expect("made");
    assert_eq!(secret::read(&world.set(List::Settings)), Some(first.clone()));
    let desk = Device::new(&world).await;
    assert_eq!(known(&desk), Some(first.clone()));
    // Two made at once: the newer is everybody's.
    let newer = secret::make(&world.set(List::Settings), &[3; 32], FAR);
    world.say(List::Settings, &written(newer));
    let mut changes = phone.e.synced.secrets();
    changes.mark_unchanged();
    for d in [&phone, &desk] {
        d.hear().await;
        until("the newer", || known(d).is_some_and(|s| *s == [3; 32])).await;
    }
    assert!(changes.has_changed().expect("there"));
    // It isn't lost with the list: whoever has it says so again.
    lock(&world.there).lists.clear();
    phone.sync().await;
    assert_eq!(secret::read(&world.set(List::Settings)).map(|s| *s), Some([3; 32]));
}

/// Not known yet is never taken for none, or keeping the server away would do for a key that only needs the password.
#[tokio::test(flavor = "multi_thread")]
async fn only_the_servers_own_answer_says_there_is_no_secret() {
    let world = World::new().await;
    let there = world.there.clone();
    let fails = |what: &'static str, how: fn() -> Answer| {
        let there = there.clone();
        world.server.answer(move |a| match a.what() {
            asked if asked == what => how(),
            // Nor is it seen in all the lists, whoever asks for those.
            "getPlaylists" if what == "getPlaylist" => Answer::ok(r#""playlists":{}"#),
            _ => answer(a, &there),
        });
    };
    fails("createPlaylist", || Answer::status(503));
    let desk = Device::new(&world).await;
    let now = || desk.e.synced.secret(desk.id(), false);
    // It syncs by itself as well. Half-way through, one could write the list as the server was, and read it as it is.
    let between = async || desk.e.synced.turn(desk.id()).await.expect("still in");
    type Way = (&'static str, fn() -> Answer);
    let ways: [Way; 6] = [
        ("getPlaylists", || Answer::status(503)),
        ("getPlaylists", || Answer::refused(50, "no")),
        ("createPlaylist", || Answer::refused(40, "Wrong username or password")),
        ("updatePlaylist", || Answer::status(500)),
        // Written, but not seen there.
        ("getPlaylist", || Answer::status(503)),
        ("getPlaylist", || Answer::refused(70, "Not there")),
    ];
    for (what, how) in ways {
        let turn = between().await;
        fails(what, how);
        lock(&world.there).lists.clear();
        drop(turn);
        desk.sync().await;
        assert_eq!(now(), OwnSecret::Unknown, "{what}");
    }
    // Something went wrong, which may pass; the same ten minutes later is an answer.
    let turn = between().await;
    fails("createPlaylist", || Answer::refused(0, "database is locked"));
    lock(&world.there).lists.clear();
    drop(turn);
    let vague = own_by_id(VAGUE, desk.id());
    let again = async || {
        desk.sync().await;
        now()
    };
    assert_eq!((again().await, again().await), (OwnSecret::Unknown, OwnSecret::Unknown));
    let first: i64 = desk.e.prefs.get(Store::Device, &vague).and_then(|at| at.parse().ok()).expect("noted");
    desk.e.prefs.set_quietly(Store::Device, &vague, Some(&(first - VAGUE_MS).to_string()));
    assert_eq!(again().await, OwnSecret::None);
    desk.e.prefs.set_quietly(Store::Device, &own_by_id(CANT, desk.id()), None);
    // It won't have the list: asked again each time, as it may have been full.
    let turn = between().await;
    fails("createPlaylist", || Answer::refused(50, "no"));
    lock(&world.there).lists.clear();
    drop(turn);
    desk.sync().await;
    assert_eq!(now(), OwnSecret::None);
    // It has it, and loses what's in it: not made again and again.
    lock(&world.there).keeps_nothing = true;
    let there = world.there.clone();
    world.server.answer(move |a| answer(a, &there));
    desk.sync().await;
    assert_eq!(now(), OwnSecret::None);
    lock(&world.there).lists.clear();
    desk.sync().await;
    assert_eq!((now(), world.comments(List::Settings).len()), (OwnSecret::None, 0));
    // Another device got one there after all.
    lock(&world.there).keeps_nothing = false;
    world.say(List::Settings, &written(secret::make(&Set::new(), &[3; 32], 5)));
    desk.sync().await;
    assert!(matches!(now(), OwnSecret::Kept(_)));
}

/// Nor for what was being asked as them: their settings, or whether their picture's another.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_waits_for_no_server() {
    for what in ["settings", "picture"] {
        let world = World::new().await;
        let desk = Device::new(&world).await;
        world.server.answer(|_| Answer::hang());
        let asked = world.server.count("getPlaylists");
        let (synced, avatars, who) = (desk.e.synced.clone(), desk.e.avatars.clone(), desk.who.clone());
        tokio::spawn(async move {
            match what {
                "settings" => synced.sync(&who).await,
                _ => avatars.refresh(&who).await,
            }
        });
        until("it's waiting", || world.server.count("getPlaylists") > asked).await;
        let out = desk.e.accounts.sign_out(desk.id());
        // Before it gives the server up.
        tokio::time::timeout(Duration::from_secs(6), out).await.expect(what);
        assert!(desk.get("theme").is_none());
    }
}

/// Each device's in the list of whoever's signed in on it, for as long as they are.
#[tokio::test(flavor = "multi_thread")]
async fn a_device_is_vouched_for_until_they_sign_out() {
    let world = World::new().await;
    let (phone, desk) = (Device::new(&world).await, Device::new(&world).await);
    let listed = |d: &Device| {
        let all = devices::read(&world.set(List::Profile), now_ms());
        all.get(d.e.connect.id()).cloned()
    };
    until("both", || listed(&phone).is_some() && listed(&desk).is_some()).await;
    phone.hear().await;
    until("heard", || phone.e.synced.device_key(phone.id(), desk.e.connect.id()) == listed(&desk)).await;
    assert!(!has_picture(world.comments(List::Profile).first().map(String::as_str)));
    desk.put("theme", "teal");
    desk.sync().await;
    desk.e.accounts.sign_out(desk.id()).await;
    until("taken back", || listed(&desk).is_none()).await;
    let name = format!("device:{}", desk.e.connect.id());
    assert!(world.set(List::Profile)[&name].value.is_null(), "so the others hear of it");
    assert_eq!(world.word(List::Profile, "theme").as_deref(), Some("teal"));
    phone.hear().await;
    until("heard", || phone.e.synced.device_key(phone.id(), desk.e.connect.id()).is_none()).await;
    assert!(listed(&phone).is_some());
    // They sign in again.
    desk.e.accounts.sign_in(Login::new(world.server.url(), "ann", "x"), false).await.expect("in");
    until("back", || listed(&desk).is_some()).await;
    // A newer format isn't written over.
    let newer = r#"{"v":2,"at":1,"set":{}}"#;
    world.say(List::Profile, newer);
    phone.e.accounts.sign_out(phone.id()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(world.comments(List::Profile), [newer]);
}

// SET-062, SET-071
#[tokio::test(flavor = "multi_thread")]
async fn damaged_orders_arent_all_taken_back() {
    let world = World::new().await;
    let desk = Device::new(&world).await;
    desk.e.choices.set_of("p1", SongOrder::new(SongSort::Title), SongOrder::FIRST);
    desk.sync().await;
    desk.put("playlist_sorts", "{nope");
    desk.sync().await;
    assert_eq!(world.word(List::Settings, "sort.p1").as_deref(), Some("title:asc"));
    assert!(desk.get("playlist_sorts").is_some_and(|s| s.contains("title:asc")));
}

// The names, as Android has them.
#[test]
fn vectors_settings_names() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../vectors/notes/settings-names.json");
    let all: Json = serde_json::from_str(&std::fs::read_to_string(path).expect("there")).expect("reads");
    let id = |user: &str| crate::server::tests::account("http://s", user).id().expect("an account").clone();
    // Android's names and values, as they are here.
    let here = |key: &str, v: &Json| {
        let (name, user) = key.split_once(':').unwrap_or((key, ""));
        let value = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
        (if user.is_empty() { name.to_owned() } else { own_by_id(name, &id(user)) }, value)
    };
    for c in all["cases"].as_array().expect("cases") {
        match c["fn"].as_str().expect("text") {
            "syncs" => {
                let name = c["in"].as_str().expect("text");
                let ours = LISTS.iter().any(|l| is_ours(*l, name));
                assert_eq!(ours && name != PLAYED, c["out"] == true, "{name}");
            }
            what => {
                let prefs = c["in"].get("prefs").filter(|p| p.is_object()).unwrap_or(&all["here"]);
                let db = Db::in_memory().expect("opens");
                let kept = Prefs::new(db.clone());
                for (k, v) in prefs.as_object().expect("names") {
                    let (k, v) = here(k, v);
                    kept.set(Store::Portable, &k, Some(&v));
                }
                if what == "chosen" {
                    let user = id(c["in"]["user"].as_str().expect("text"));
                    let got = db.with(|c| local(&c.transaction()?, &user)).expect("reads");
                    let got: serde_json::Map<_, _> = got
                        .into_iter()
                        .map(|(k, v)| (k, serde_json::from_str(&v.to_string()).expect("json")))
                        .collect();
                    assert_eq!(Json::Object(got), c["out"], "{c}");
                    continue;
                }
                let changes = c["changes"].as_object().expect("names").iter();
                let changes = changes.map(|(k, v)| {
                    (k.clone(), (!v.is_null()).then(|| Value::parse(&v.to_string()).expect("json").into_owned()))
                });
                db.with(|c| {
                    let tx = c.transaction()?;
                    take(&tx, &id("robin"), &changes.collect())?;
                    tx.commit()
                })
                .expect("takes");
                let mut want: BTreeMap<_, _> =
                    prefs.as_object().expect("names").iter().map(|(k, v)| here(k, v)).collect();
                for (k, v) in c["changed"].as_object().expect("names") {
                    let (k, value) = here(k, v);
                    if v.is_null() {
                        want.remove(&k)
                    } else {
                        want.insert(k, value)
                    };
                }
                let read = |c: &mut rusqlite::Connection| {
                    let mut all = c.prepare("SELECT key, value FROM pref")?;
                    all.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<BTreeMap<String, String>, _>>()
                };
                assert_eq!(db.with(read).expect("reads"), want, "{c}");
            }
        }
    }
}

/// Seasons, weeks and what's hidden, the same names as Android has.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_featured_goes_to_the_other_devices() {
    let world = World::new().await;
    let (phone, desk) = (Device::new(&world).await, Device::new(&world).await);
    phone.e.synced.set_season("p1", seidr_core::featured::Season::parse("11-25/12-25"));
    phone.e.synced.feature("p1", true);
    phone.e.synced.hide(&["news:linux".into()], true);
    until("it's sent", || world.word(List::Settings, "hide.news:linux").as_deref() == Some("true")).await;
    until("for all to see", || world.word(List::Profile, "season.p1").as_deref() == Some("11-25/12-25")).await;
    let week = world.word(List::Profile, "featured.p1").and_then(|w| w.parse::<i64>().ok()).expect("a time");
    assert!((week - now_ms() - seidr_core::featured::WEEK_MS).abs() < 60_000);
    assert!(!world.set(List::Settings).keys().any(|n| n.starts_with("season.")), "only in the one list");

    let mut p = Playlist { id: "p1".into(), owner: Some("Ann".into()), public: true, ..Playlist::default() };
    desk.hear().await;
    until("the desk has it", || {
        let features = desk.e.library.features().borrow().clone();
        features.said.until(&p, now_ms()) == Some(week) && features.hidden.contains("news:linux")
    })
    .await;

    // Back after being deleted, and no longer hidden.
    desk.e.synced.restored("p1", "p9");
    desk.e.synced.hide(&["news:linux".into()], false);
    p.id = "p9".into();
    assert!(desk.e.library.features().borrow().said.season(&p).is_some(), "at once");
    until("sent", || world.word(List::Profile, "season.p9").is_some()).await;
    until("taken back", || world.set(List::Settings).get("hide.news:linux").is_some_and(|s| s.value.is_null())).await;
    assert!(world.set(List::Profile)["season.p1"].value.is_null());
}

/// A version that didn't use them kept them all the same: they're theirs, not something taken back here.
#[tokio::test(flavor = "multi_thread")]
async fn what_an_older_version_kept_unused_isnt_taken_back() {
    let world = World::new().await;
    world.say(List::Profile, &comment(&[("season.p1", json!("11-25/12-25"), 5)]));
    world.say(List::Settings, &comment(&[("hide.wrapped:2026", json!(true), 5)]));
    let desk = Device::new(&world).await;
    // As that version left it.
    desk.e.prefs.set_quietly(Store::Portable, &desk.key(FEATURED), None);
    desk.sync().await;
    desk.hear().await;
    let is_there = || {
        world.word(List::Profile, "season.p1").is_some() && world.word(List::Settings, "hide.wrapped:2026").is_some()
    };
    assert!(is_there());
    assert!(desk.e.library.features().borrow().hidden.contains("wrapped:2026"));
    // The first thing it does is a change of its own.
    desk.e.prefs.set_quietly(Store::Portable, &desk.key(FEATURED), None);
    desk.e.synced.set_season("p2", seidr_core::featured::Season::parse("01-01/02-01"));
    until("sent", || world.word(List::Profile, "season.p2").is_some()).await;
    assert!(is_there());
}
