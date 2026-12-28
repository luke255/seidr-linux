use std::sync::Mutex;

use seidr_core::connect::json::Value;
use seidr_core::server::Login;
use seidr_core::synced::{Comment, Setting, THEME, read};

use super::*;
use crate::accounts::Stage;
use crate::engine::{Dirs, Pace, Setup};
use crate::server::tests::quick;
use crate::testing::{Answer, Asked, FakeKeys, Server, until};
use crate::{Engine, lock};

/// A server's profile lists, and what's been put on them.
#[derive(Default)]
struct There {
    /// Id, comment and cover.
    lists: Vec<(String, String, String)>,
    refuses: bool,
    n: u32,
}

fn answer(a: &Asked, there: &Mutex<There>) -> Answer {
    let mut t = lock(there);
    let of = |name| a.field(name).unwrap_or_default();
    match a.what() {
        "login" => Answer::json(r#"{"token":"t"}"#),
        "playlist" => Answer::json(r#"[{"id":"p1","name":"x","uploadedImage":""}]"#),
        "getPlaylists" => {
            let list = |(id, comment, cover): &(String, String, String)| {
                let comment = serde_json::to_string(comment).expect("text");
                format!(
                    r#"{{"id":"{id}","name":"Seidr: Profile","owner":"Ann","created":"{id}","comment":{comment},"coverArt":"{cover}"}}"#
                )
            };
            let lists: Vec<_> = t.lists.iter().map(list).collect();
            Answer::ok(&format!(r#""playlists":{{"playlist":[{}]}}"#, lists.join(",")))
        }
        // Settings sync's own, which has tests of its own.
        "createPlaylist" if of("name") != "Seidr: Profile" => Answer::refused(0, "No"),
        "createPlaylist" => {
            t.lists.push(("new".into(), String::new(), "pl-new".into()));
            Answer::ok(r#""playlist":{"id":"new","name":"Seidr: Profile"}"#)
        }
        "updatePlaylist" => {
            assert_eq!(of("public"), "true");
            let list = t.lists.iter_mut().find(|l| l.0 == of("playlistId")).expect("one of them");
            list.1 = of("comment");
            Answer::ok("")
        }
        "deletePlaylist" => {
            t.lists.retain(|l| l.0 != of("id"));
            Answer::ok("")
        }
        "image" if t.refuses => Answer::status(500),
        "image" => {
            t.n += 1;
            let n = t.n;
            t.lists[0].2 = format!("pl-{n}");
            Answer::json("{}")
        }
        "getCoverArt" if of("id") == "pl-text" => Answer::json("{}"),
        "getCoverArt" => Answer::new(200, "image/jpeg", format!("picture {}", of("id"))),
        _ => Answer::ok(""),
    }
}

fn start(dir: &Path) -> Engine {
    let dirs = Dirs { data: dir.join("data"), cache: dir.join("cache") };
    let setup = Setup { limits: quick(), pace: Pace(50), ..Setup::new(dirs, "test", FakeKeys::open()) };
    Engine::start(setup).expect("starts")
}

fn has(comment: &str) -> bool {
    has_picture(Some(comment))
}

// ACC-020, ACC-062 to ACC-066, ACC-069
#[tokio::test(flavor = "multi_thread")]
async fn a_picture_is_that_of_the_profile_and_kept_here() {
    let there = Arc::new(Mutex::new(There::default()));
    let s = Server::start({
        let there = there.clone();
        move |a| answer(a, &there)
    })
    .await;
    let dir = tempfile::tempdir().expect("folder");
    let e = start(dir.path());
    e.accounts.sign_in(Login::new(s.url(), "ann", "x"), false).await.expect("in");
    let id = e.accounts.watch().borrow().in_use.clone().expect("in use");
    let here = || e.avatars.file(&id).map(|f| std::fs::read_to_string(f).expect("reads"));
    e.library.pictures().wait_for(|p| p.taken).await.expect("it takes them");

    // One that won't go up leaves nothing behind.
    lock(&there).refuses = true;
    assert!(e.avatars.set(b"jpeg".to_vec()).await.is_err());
    assert!(lock(&there).lists.iter().all(|l| !has(&l.1)) && here().is_none());
    lock(&there).refuses = false;
    e.avatars.set(b"jpeg".to_vec()).await.expect("goes up");
    assert_eq!(here().as_deref(), Some("jpeg"));
    assert!(has(&lock(&there).lists[0].1));
    // The same one isn't fetched.
    let who = e.accounts.who(&id).expect("ann");
    e.accounts.refresh(&who).await;
    assert_eq!((s.count("getCoverArt"), here().as_deref()), (0, Some("jpeg")));

    // Changed on a phone, along with a colour; and something that isn't a picture.
    lock(&there).lists[0].2 = "pl-phone".into();
    e.accounts.refresh(&who).await;
    assert_eq!(here().as_deref(), Some("picture pl-phone"));
    lock(&there).lists[0].2 = "pl-text".into();
    e.accounts.refresh(&who).await;
    assert_eq!(here().as_deref(), Some("picture pl-phone"));
    lock(&there).lists[0].2 = "pl-listed".into();
    e.listing.refresh().await.expect("lists");
    until("the listing shows it", || here().as_deref() == Some("picture pl-listed")).await;
    assert_eq!(e.avatars.faces()["ann"].cover.as_deref(), Some("pl-listed"));

    // Removed: the list stays, as does whatever else it says.
    let mut said = Comment::parse(&lock(&there).lists[0].1).expect("reads");
    said.now.set.insert(THEME.into(), Setting::new(Value::text("rose"), 5));
    said.now.set.insert("newer".into(), Setting::new(Value::bool(true), 5));
    lock(&there).lists[0].1 = said.write();
    e.avatars.remove().await.expect("goes");
    let kept = lock(&there).lists[0].1.clone();
    let set = read(List::Profile, Some(&kept));
    assert!(!has(&kept) && set.contains_key("newer") && set.contains_key(THEME) && here().is_none());

    // Somebody signed out leaves none, even if it was on its way.
    e.avatars.set(b"jpeg".to_vec()).await.expect("goes up");
    e.accounts.sign_out(&id).await;
    assert!(here().is_none() && matches!(e.accounts.watch().borrow().stage, Stage::LogIn(_)));
    e.avatars.refresh(&who).await;
    assert!(here().is_none());
}
