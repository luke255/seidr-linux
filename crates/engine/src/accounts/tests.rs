//! Accounts with the engine whole, against a server that takes the password `right`.

use std::sync::atomic::AtomicUsize;

use seidr_core::shelf::Show;
use tokio::sync::watch::Receiver;

use super::*;
use crate::Engine;
use crate::db::own_by_id;
use crate::engine::{Dirs, Pace, Setup};
use crate::reports::ON as REPORTS_ON;
use crate::server::tests::quick;
use crate::testing::{Answer, Asked, FakeKeys, Server, until};

const PICKER: Stage = Stage::Picker { can_cancel: false };

struct Rig {
    dir: tempfile::TempDir,
    keys: Arc<FakeKeys>,
    machine: &'static str,
}

impl Rig {
    fn new() -> Rig {
        Rig { dir: tempfile::tempdir().expect("folder"), keys: FakeKeys::open(), machine: "this one" }
    }

    fn start(&self) -> Engine {
        let dirs = Dirs { data: self.dir.path().join("data"), cache: self.dir.path().join("cache") };
        let machine = Some(self.machine.to_owned());
        let setup = Setup { limits: quick(), pace: Pace(50), machine, ..Setup::new(dirs, "test", self.keys.clone()) };
        Engine::start(setup).expect("starts")
    }

    /// The bytes of everything in the data folder.
    fn everything(&self) -> Vec<u8> {
        fn read(dir: &std::path::Path, into: &mut Vec<u8>) {
            for f in std::fs::read_dir(dir).expect("read").flatten() {
                into.extend(f.file_name().as_encoded_bytes());
                if f.path().is_dir() {
                    read(&f.path(), into)
                } else {
                    into.extend(std::fs::read(f.path()).unwrap_or_default())
                }
            }
        }
        let mut all = vec![];
        read(&self.dir.path().join("data"), &mut all);
        all
    }

    fn has(&self, s: &str) -> bool {
        self.everything().windows(s.len()).any(|w| w == s.as_bytes())
    }

    /// The same for one that stands by itself: four digits are sure to be in a time or a key somewhere, now and then.
    fn has_alone(&self, s: &str) -> bool {
        let all = self.everything();
        let ends = |b: Option<&u8>| b.is_none_or(|b| !b.is_ascii_alphanumeric());
        let alone = |at: usize| ends(at.checked_sub(1).and_then(|b| all.get(b))) && ends(all.get(at + s.len()));
        all.windows(s.len()).enumerate().any(|(at, w)| w == s.as_bytes() && alone(at))
    }
}

/// Spells names with a capital. `lists` is its listing.
fn answer(a: &Asked, lists: &str) -> Answer {
    let user = a.field("u").unwrap_or_default();
    let (salt, token) = (a.field("s").unwrap_or_default(), a.field("t").unwrap_or_default());
    match a.what() {
        "getOpenSubsonicExtensions" => {
            Answer::ok(r#""openSubsonicExtensions":[{"name":"apiKeyAuthentication","versions":[1]}]"#)
        }
        "login" => Answer::json(r#"{"token":"t"}"#),
        _ if token != seidr_core::server::md5(&format!("right{salt}")) => {
            Answer::refused(40, "Wrong username or password")
        }
        "getUser" => {
            let mut c = user.trim().chars();
            let name: String = c.next().into_iter().flat_map(char::to_uppercase).chain(c).collect();
            Answer::ok(&format!(r#""user":{{"username":"{name}"}}"#))
        }
        "getPlaylists" => Answer::ok(&format!(r#""playlists":{{"playlist":[{lists}]}}"#)),
        _ => Answer::ok(""),
    }
}

async fn server(lists: &'static str) -> Server {
    Server::start(move |a| answer(a, lists)).await
}

const LISTS: &str = r#"{"id":"p1","name":"Mornings","owner":"ann","songCount":1}"#;

async fn sign_in(e: &Engine, url: &str, name: &str) -> AccountId {
    e.accounts.sign_in(Login::new(url, name, "right"), false).await.expect("signs in");
    e.accounts.watch().borrow().in_use.clone().expect("in use")
}

async fn stage(now: &mut Receiver<Now>, is: Stage) {
    let got = tokio::time::timeout(Duration::from_secs(5), now.wait_for(|n| n.stage == is)).await.is_ok();
    assert!(got, "{:?}, not {is:?}", now.borrow().stage);
}

/// Once everything's saved.
async fn quit(e: Engine) {
    e.accounts.secrets().settled().await;
    drop(e);
}

fn names(now: &Receiver<Now>) -> Vec<String> {
    now.borrow().accounts.iter().map(|a| a.username.clone()).collect()
}

/// A guest or kid of ann's.
fn add_limited(e: &Engine, url: &str, name: &str, guest: bool) -> AccountId {
    let login = Login { kid_of: Some("ann".into()), guest, ..Login::new(url, name, "right") };
    let account = Account::new("main", &login);
    e.accounts.edit(|all| accounts::put(all, account.clone()).clone());
    e.accounts.list.save(&account).expect("saved");
    lock(&e.accounts.passwords).insert(account.id.clone(), login.password);
    account.id
}

/// Notes what it's told, and holds things up for as long as `slow` says.
#[derive(Default)]
struct Joined {
    heard: Mutex<Vec<String>>,
    playing: std::sync::atomic::AtomicBool,
    unsent: AtomicUsize,
    songs: Mutex<Vec<(String, u64)>>,
    slow: Mutex<Duration>,
}

impl Joined {
    fn note(&self, what: &str, id: Option<&AccountId>) {
        lock(&self.heard).push(format!("{what} {}", id.map(AccountId::id).unwrap_or_default()));
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.heard))
    }
}

impl Theirs for Joined {
    fn playing(&self) -> bool {
        self.playing.load(Ordering::SeqCst)
    }
    fn leave(&self, who: &Who) -> Boxed<'_, ()> {
        let id = who.id().cloned();
        Box::pin(async move {
            let slow = *lock(&self.slow);
            tokio::time::sleep(slow).await;
            self.note("leave", id.as_ref());
        })
    }
    fn arrive(&self, who: &Who) {
        self.note("arrive", who.id());
    }
    fn forget(&self, id: &AccountId) -> Boxed<'_, ()> {
        self.note("forget", Some(id));
        Box::pin(async {})
    }
    fn unsent(&self, _: &AccountId) -> usize {
        self.unsent.load(Ordering::SeqCst)
    }
    fn downloads(&self, pool: &str, _: usize) -> Vec<(String, u64)> {
        if pool == "main" { lock(&self.songs).clone() } else { vec![] }
    }
}

// ACC-001, ACC-002, ACC-004, ACC-013, ACC-043, SET-069
#[tokio::test]
async fn accounts_outlast_a_restart() {
    let (rig, s) = (Rig::new(), server("").await);
    let e = rig.start();
    let mut now = e.accounts.watch();
    assert_eq!(now.borrow().stage, Stage::LogIn(Form::default()));
    let ann = sign_in(&e, &format!(" {}/rest/", s.url()), " ann ").await;
    assert_eq!(ann.id(), "main|ann");
    let show = Show { bad: true, ..Show::default() };
    e.library.set_show(show);
    let bob = sign_in(&e, &s.url(), "Bob").await;
    assert_eq!(e.library.show(), Show::default(), "hers, not his");
    // The same person again: in the same place, with no new account.
    assert_eq!(sign_in(&e, &s.url(), "ANN").await, ann);
    assert_eq!(names(&now), ["ANN", "Bob"]);
    now.wait_for(|n| n.accounts.iter().all(|a| a.spelling.is_some())).await.expect("spelled");
    assert_eq!(now.borrow().account(&bob).map(|a| a.name().to_owned()).as_deref(), Some("Bob"));
    quit(e).await;

    let e = rig.start();
    let mut now = e.accounts.watch();
    assert_eq!(names(&now), ["ANN", "Bob"]);
    // Until the keyring says.
    assert!(matches!(now.borrow().stage, Stage::Keyring { shut: false, .. } | Stage::App));
    stage(&mut now, Stage::App).await;
    assert_eq!(now.borrow().in_use, Some(ann));
    assert_eq!(e.library.show(), show);
    assert!(e.client().expect("in").strict.playlists().await.is_ok());
}

// ACC-008, ACC-009, ACC-010, ACC-012, SET-070
#[tokio::test]
async fn one_persons_things_go_before_the_nexts_come() {
    let (rig, s) = (Rig::new(), server(LISTS).await);
    let e = rig.start();
    let (first, second) = (Arc::new(Joined::default()), Arc::new(Joined::default()));
    e.accounts.join(first.clone());
    let ann = sign_in(&e, &s.url(), "ann").await;
    // One that comes late still hears who's here.
    e.accounts.join(second.clone());
    assert_eq!((first.take(), second.take()), (vec!["arrive main|ann".into()], vec!["arrive main|ann".into()]));
    *lock(&first.slow) = Duration::from_millis(60);
    let (mut now, in_use) = (e.accounts.watch(), e.in_use());
    let switching = tokio::spawn({
        let (a, url) = (e.accounts.clone(), s.url());
        async move { a.sign_in(Login::new(url, "bob", "right"), false).await }
    });
    while first.take().is_empty() {
        assert_eq!(in_use.borrow().account.as_ref().and_then(Who::id), Some(&ann), "she's in use until it's all away");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    switching.await.expect("ran").expect("signs in");
    assert_eq!(second.take(), ["leave main|ann", "arrive main|bob"]);
    // The one in use already: nothing's put away.
    let bob = now.borrow().in_use.clone().expect("bob");
    first.take();
    e.accounts.ask();
    e.accounts.pick(&bob);
    stage(&mut now, Stage::App).await;
    assert_eq!(first.take(), [""; 0]);
}

// ACC-032, ACC-033, tvOS's worst: the next person's account opened by itself.
#[tokio::test]
async fn signing_out_asks_who_it_is_next_and_for_their_code() {
    let (rig, s) = (Rig::new(), server(LISTS).await);
    let e = rig.start();
    let joined = Arc::new(Joined::default());
    e.accounts.join(joined.clone());
    let bob = sign_in(&e, &s.url(), "bob").await;
    let ann = sign_in(&e, &s.url(), "ann").await;
    e.client().expect("in").screens.playlists().await.expect("answers");
    e.library.set_show(Show { bad: true, ..Show::default() });
    e.plays.record("p1");
    e.accounts.set_locked(&bob, true);
    let kid = add_limited(&e, &s.url(), "kit", false);
    assert!(rig.has(&ann.key()) && rig.has("main|ann"));
    joined.take();
    let mut now = e.accounts.watch();

    joined.unsent.store(2, Ordering::SeqCst);
    assert_eq!(e.accounts.unsent(&ann), 4, "hers and her kid's");
    e.accounts.sign_out(&ann).await;
    assert_eq!((now.borrow().stage.clone(), now.borrow().in_use.clone()), (PICKER, None));
    assert_eq!(e.client().err(), Some(Error::NotSignedIn));
    assert_eq!(names(&now), ["bob"]);
    assert_eq!(joined.take(), ["leave main|ann", &format!("forget {}", kid.id()), "forget main|ann"]);
    // Nor can Back get past it.
    e.accounts.cancel_asking();
    assert_eq!(now.borrow().stage, PICKER);
    // His face: a code, and nobody's in use until it's given.
    e.accounts.pick(&bob);
    stage(&mut now, Stage::Code { id: bob.clone(), can_cancel: false }).await;
    assert_eq!(e.client().err(), Some(Error::NotSignedIn));
    e.accounts.someone_else();
    assert_eq!(now.borrow().stage, PICKER);
    quit(e).await;

    // Nor after a restart.
    let e = rig.start();
    let mut now = e.accounts.watch();
    assert_eq!(now.borrow().stage, PICKER);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!((now.borrow().stage.clone(), e.client().err()), (PICKER, Some(Error::NotSignedIn)));
    e.accounts.pick(&bob);
    stage(&mut now, Stage::Code { id: bob.clone(), can_cancel: false }).await;
    e.accounts.unlocked(&bob);
    stage(&mut now, Stage::App).await;
    // The last one: the form's empty, and nothing's left behind.
    e.accounts.sign_out(&bob).await;
    assert_eq!(now.borrow().stage, Stage::LogIn(Form::default()));
    quit(e).await;
    let e = rig.start();
    assert_eq!(e.accounts.watch().borrow().stage, Stage::LogIn(Form::default()));
    e.db.with(|c| c.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")).expect("tidied");
    for id in [&ann, &bob, &kid] {
        assert!(!rig.has(&id.key()) && !rig.has(&id.id()), "{}", id.id());
    }
}

// ACC-044
#[tokio::test]
async fn a_guests_password_never_gives_an_unfiltered_account() {
    let (rig, s) = (Rig::new(), server(LISTS).await);
    let e = rig.start();
    let ann = sign_in(&e, &s.url(), "ann").await;
    let guest = add_limited(&e, &s.url(), "guest", true);
    let kid = add_limited(&e, &s.url(), "kit", false);
    // By another address, with nothing yet seen to tell the server by.
    let elsewhere = s.url().replace("127.0.0.1", "localhost");
    for (typed, id) in [("Guest", &guest), (" kit", &kid)] {
        for url in [&s.url(), &elsewhere] {
            let got = e.accounts.sign_in(Login::new(url, typed, "right"), false).await;
            let now = e.accounts.watch().borrow().clone();
            assert_eq!(now.accounts.len(), 3, "nobody new");
            let a = now.account(id).expect("still there");
            assert_eq!((a.kid_of.as_deref(), a.guest), (Some("ann"), id == &guest));
            assert_eq!((got, &now.in_use), (Ok(()), &Some(id.clone())));
            let who = e.in_use().borrow().account.clone().expect("in use");
            assert!(who.login.is_limited(), "goes by the rules");
            assert_eq!(e.client().err(), Some(Error::Limited));
        }
    }
    // The server falls over half-way through telling which it is: it fails, rather than guess.
    sign_in(&e, &s.url(), "ann").await;
    e.accounts.list.0.with(|c| c.execute_batch("DELETE FROM server_address")).expect("forgotten");
    e.accounts.seat.clients.of(&e.accounts.who(&ann).expect("hers")).screens.playlists().await.expect("seen");
    s.answer(|a| if a.what() == "getPlaylists" { Answer::status(500) } else { answer(a, "") });
    let got = e.accounts.sign_in(Login::new(&elsewhere, "guest", "right"), false).await;
    assert!(matches!(got, Err(NotIn::Failed { error: Error::Http(500), .. })), "{got:?}");
    assert_eq!(e.accounts.watch().borrow().accounts.len(), 3);
}

// ACC-005 to ACC-007
#[tokio::test]
async fn a_server_is_known_by_whats_on_it() {
    let (rig, s) = (Rig::new(), server(LISTS).await);
    let e = rig.start();
    let joined = Arc::new(Joined::default());
    e.accounts.join(joined.clone());
    sign_in(&e, &s.url(), "ann").await;
    e.client().expect("in").screens.playlists().await.expect("answers");
    // The same playlist, by another address.
    let other = s.url().replace("127.0.0.1", "localhost");
    assert_eq!(sign_in(&e, &other, "ann").await.pool(), "main");
    assert_eq!(e.accounts.watch().borrow().accounts.len(), 1);
    // Another server: the same id, but not the same playlist.
    let theirs = r#"{"id":"p1","name":"Evenings","songCount":1,"owner":"Ann"},{"id":"p2","name":"Mix","owner":"bob","public":true}"#;
    let second = server(theirs).await;
    assert_eq!(sign_in(&e, &second.url(), "ann").await.id(), "s2|ann");
    // Whose a playlist is goes by the name alone, whatever the server is to us.
    until("listed", || e.library.playlists().borrow().as_ref().is_some_and(|l| l.iter().any(|p| p.id == "p2"))).await;
    let list = e.library.playlists().borrow().clone().expect("listed");
    let others: Vec<_> = list.iter().filter(|p| e.library.is_others(p)).map(|p| p.id.as_str()).collect();
    assert_eq!((list.len(), others), (2, vec!["p2"]));
    // Once there are downloads they decide, by id and size.
    *lock(&joined.songs) = vec![("1".into(), 10), ("2".into(), 20), ("3".into(), 30)];
    let third = Server::start(|a| match a.what() {
        "getSong" => {
            let id = a.field("id").unwrap_or_default();
            Answer::ok(&format!(r#""song":{{"id":"{id}","title":"x","size":{}}}"#, if id == "1" { 10 } else { 99 }))
        }
        _ => answer(a, LISTS),
    });
    let third = third.await;
    assert_eq!(sign_in(&e, &third.url(), "bob").await.id(), "s3|bob", "one of three is chance");
    *lock(&joined.songs) = vec![("1".into(), 10), ("2".into(), 99), ("3".into(), 30)];
    let by_name = third.url().replace("127.0.0.1", "localhost");
    assert_eq!(sign_in(&e, &by_name, "bob").await.id(), "main|bob");
    // A known address needs no telling, even after signing out.
    let asked = second.count("getSong");
    assert_eq!(sign_in(&e, &second.url(), "cat").await.pool(), "s2");
    assert_eq!(second.count("getSong"), asked);
}

// ACC-039 to ACC-041
#[tokio::test]
async fn a_login_thats_no_good_changes_nothing() {
    let (rig, s) = (Rig::new(), server("").await);
    let e = rig.start();
    let got = e.accounts.sign_in(Login::new(s.url(), "ann", "wrong"), false).await;
    let error = Error::Refused { code: 40, message: "Wrong username or password".into() };
    assert_eq!(got, Err(NotIn::Failed { url: s.url(), error, api_key: true }));
    // Out in the open: asked about before anything's sent.
    let got = e.accounts.sign_in(Login::new("http://192.0.2.1:4533", "ann", "right"), false).await;
    assert_eq!(got, Err(NotIn::Exposed));
    let now = e.accounts.watch().borrow().clone();
    assert!(now.accounts.is_empty() && now.stage == Stage::LogIn(Form::default()));
    assert!(!rig.has("ann") && !rig.has("wrong"));
    // Back was pressed while it was trying.
    s.answer(|a| answer(a, "").after(Duration::from_millis(80)));
    let trying = tokio::spawn({
        let (a, url) = (e.accounts.clone(), s.url());
        async move { a.sign_in(Login::new(url, "ann", "right"), false).await }
    });
    until("asked", || s.count("ping") == 2).await;
    e.accounts.someone_else();
    assert_eq!(trying.await.expect("ran"), Err(NotIn::Left));
    assert_eq!((names(&e.accounts.watch()), e.client().err()), (vec![], Some(Error::NotSignedIn)));
}

/// Android's `HiddenListsTest`, and that nothing's kept until they go on.
#[tokio::test]
async fn somebody_new_is_told_of_the_playlists_first() {
    let others = r#"{"id":"1","name":"Mornings","owner":"ann"},{"id":"2","name":"Seidr: Listening","owner":"bob"}"#;
    let (rig, s) = (Rig::new(), server(others).await);
    let e = rig.start();
    let login = |name: &str| Login::new(s.url(), name, "right");
    let told = Told { lists: true, ..Told::default() };
    assert_eq!(e.accounts.sign_in_told(login("ann"), Told::default()).await, Err(NotIn::Lists));
    assert!(names(&e.accounts.watch()).is_empty() && !rig.has("ann"));
    assert_eq!(s.count("createPlaylist"), 0);
    // Not somebody with one of their own there, however it's typed.
    assert_eq!(e.accounts.sign_in_told(login("Bob"), Told::default()).await, Ok(()));
    assert_eq!(e.accounts.sign_in_told(login("ann"), told).await, Ok(()));
    // Nor a kid here: whoever added them was told.
    add_limited(&e, &s.url(), "kit", false);
    assert_eq!(e.accounts.sign_in_told(login("kit"), Told::default()).await, Ok(()));
    // The server can't say.
    s.answer(|a| if a.what() == "getPlaylists" { Answer::status(500) } else { answer(a, "") });
    assert_eq!(e.accounts.sign_in_told(login("cat"), Told::default()).await, Err(NotIn::Lists));
    // A wrong password is only that.
    let wrong = e.accounts.sign_in_told(Login::new(s.url(), "dan", "wrong"), Told::default()).await;
    assert!(matches!(wrong, Err(NotIn::Failed { .. })), "{wrong:?}");
}

// ACC-070 to ACC-074, SET-072
#[tokio::test]
async fn a_locked_keyring_signs_nobody_out() {
    let (rig, s) = (Rig::new(), server(LISTS).await);
    let e = rig.start();
    let bob = sign_in(&e, &s.url(), "bob").await;
    let cat = sign_in(&e, &s.url(), "cat").await;
    let ann = sign_in(&e, &s.url(), "ann").await;
    e.client().expect("in").screens.playlists().await.expect("answers");
    quit(e).await;
    assert!(!rig.has("right"));

    rig.keys.wait();
    let e = rig.start();
    let mut now = e.accounts.watch();
    stage(&mut now, Stage::Keyring { id: ann.clone(), shut: false }).await;
    rig.keys.refuse();
    let shut = Stage::Keyring { id: ann.clone(), shut: true };
    stage(&mut now, shut.clone()).await;
    assert_eq!(names(&now), ["bob", "cat", "ann"]);
    assert!(rig.has(&ann.key()), "what she last saw is still here");
    // The others can't be seen to either, and that's all.
    assert_eq!(e.accounts.who_quietly(&bob).await, None);
    assert_eq!(names(&now), ["bob", "cat", "ann"]);
    // Asked again, and told no again.
    e.accounts.try_keyring();
    until("asked", || rig.keys.asked() >= 3).await;
    stage(&mut now, shut).await;
    // She types it instead. One of the others signs out meanwhile.
    e.accounts.type_password(&ann);
    let form = Form { url: s.url(), username: "ann".into(), back: true, lost: false };
    assert_eq!(now.borrow().stage, Stage::LogIn(form));
    sign_in(&e, &s.url(), "ann").await;
    assert!(*e.accounts.secrets().unprotected().borrow());
    e.accounts.sign_out(&cat).await;
    assert_eq!(now.borrow().stage, Stage::App);
    e.accounts.pick(&bob);
    stage(&mut now, Stage::Keyring { id: bob.clone(), shut: true }).await;
    // Unlocked: he's back.
    rig.keys.give(1);
    e.accounts.try_keyring();
    stage(&mut now, Stage::App).await;
    assert_eq!(now.borrow().in_use, Some(bob));
    assert!(!*e.accounts.secrets().unprotected().borrow() && !rig.has("right"));
    quit(e).await;
    let e = rig.start();
    let mut now = e.accounts.watch();
    stage(&mut now, Stage::App).await;
    assert_eq!(names(&now), ["bob", "ann"]);
    assert_eq!(e.accounts.secrets().get(&login_name(&cat)).await, Ok(None));
}

/// Signed in, and closed at once.
#[tokio::test(flavor = "multi_thread")]
async fn quitting_while_the_keyring_opens_loses_no_password() {
    let (rig, s) = (Rig::new(), server(LISTS).await);
    rig.keys.wait();
    let e = rig.start();
    sign_in(&e, &s.url(), "ann").await;
    let keys = rig.keys.clone();
    let opens = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        keys.give(1);
    });
    tokio::task::block_in_place(|| drop(e));
    opens.join().expect("opened");
    let e = rig.start();
    stage(&mut e.accounts.watch(), Stage::App).await;
}

// ACC-072
#[tokio::test]
async fn a_new_keyring_asks_for_passwords_and_loses_nothing_else() {
    let (rig, s) = (Rig::new(), server(LISTS).await);
    let e = rig.start();
    let ann = sign_in(&e, &s.url(), "ann").await;
    quit(e).await;
    rig.keys.give(2);
    let e = rig.start();
    let mut now = e.accounts.watch();
    let form = Form { url: s.url(), username: "ann".into(), back: false, lost: true };
    stage(&mut now, Stage::LogIn(form)).await;
    assert_eq!(names(&now), ["ann"]);
    assert_eq!(sign_in(&e, &s.url(), "ann").await, ann);
    quit(e).await;
    let e = rig.start();
    stage(&mut e.accounts.watch(), Stage::App).await;
}

// ACC-018 to ACC-020, ACC-023
#[tokio::test]
async fn choosing_somebody() {
    let (rig, s) = (Rig::new(), server("").await);
    let e = rig.start();
    let bob = sign_in(&e, &s.url(), "bob").await;
    let ann = sign_in(&e, &s.url(), "ann").await;
    e.accounts.set_locked(&ann, true);
    e.accounts.set_locked(&bob, true);
    let mut now = e.accounts.watch();
    let names_asked = s.count("getUser");
    // From Switch account: Back returns, and choosing yourself needs no code.
    e.accounts.ask();
    assert_eq!(now.borrow().stage, Stage::Picker { can_cancel: true });
    until("everyone's name", || s.count("getUser") >= names_asked + 2).await;
    e.accounts.pick(&ann);
    stage(&mut now, Stage::App).await;
    e.accounts.ask();
    e.accounts.pick(&bob);
    stage(&mut now, Stage::Code { id: bob.clone(), can_cancel: true }).await;
    assert_eq!(now.borrow().in_use, Some(ann.clone()));
    e.accounts.someone_else();
    e.accounts.cancel_asking();
    assert_eq!(now.borrow().stage, Stage::App);
    // Add account: nobody's in use, and nobody's signed out.
    e.accounts.add();
    let form = Form { url: s.url(), username: String::new(), back: true, lost: false };
    stage(&mut now, Stage::LogIn(form)).await;
    assert_eq!((now.borrow().in_use.clone(), names(&now)), (None, vec!["bob".into(), "ann".into()]));
    e.accounts.someone_else();
    assert_eq!(now.borrow().stage, PICKER);
    assert_eq!(accounts::first_face(&now.borrow().accounts, None).map(|a| a.id.clone()), Some(ann.clone()));
    // Changing one's mind: the last one chosen is who opens.
    e.accounts.set_locked(&ann, false);
    e.accounts.set_locked(&bob, false);
    e.accounts.pick(&ann);
    e.accounts.pick(&bob);
    stage(&mut now, Stage::App).await;
    assert_eq!(now.borrow().in_use, Some(bob));
}

// ACC-027 to ACC-029, SET-044
#[tokio::test]
async fn coming_back_asks_after_five_minutes() {
    let (rig, s) = (Rig::new(), server("").await);
    let e = rig.start();
    let joined = Arc::new(Joined::default());
    e.accounts.join(joined.clone());
    let bob = sign_in(&e, &s.url(), "bob").await;
    let ann = sign_in(&e, &s.url(), "ann").await;
    let mut now = e.accounts.watch();
    let (soon, late) = (Duration::from_secs(299), Duration::from_secs(300));
    e.accounts.back_after(late);
    assert_eq!(now.borrow().stage, Stage::App, "not asked for, and not locked");
    e.accounts.set_asks_who(Some(true));
    joined.playing.store(true, Ordering::SeqCst);
    e.accounts.back_after(late);
    assert_eq!(now.borrow().stage, Stage::App, "the music's still on");
    joined.playing.store(false, Ordering::SeqCst);
    e.accounts.back_after(soon);
    assert_eq!(now.borrow().stage, Stage::App);
    e.accounts.back_after(late);
    assert_eq!(now.borrow().stage, PICKER);
    e.accounts.pick(&ann);
    stage(&mut now, Stage::App).await;

    // Locked: its code, music or not, and however it was left.
    e.accounts.set_asks_who(Some(false));
    e.accounts.set_locked(&ann, true);
    joined.playing.store(true, Ordering::SeqCst);
    let code = Stage::Code { id: ann.clone(), can_cancel: false };
    e.accounts.back_after(late);
    assert_eq!(now.borrow().stage, code);
    assert_eq!(now.borrow().in_use, Some(ann.clone()), "it plays on");
    e.accounts.unlocked(&ann);
    stage(&mut now, Stage::App).await;
    e.accounts.ask();
    e.accounts.back_after(late);
    assert_eq!(now.borrow().stage, code, "a picker that could be put away isn't a way round it");
    e.accounts.unlocked(&ann);
    stage(&mut now, Stage::App).await;
    e.accounts.ask();
    e.accounts.set_locked(&bob, true);
    e.accounts.pick(&bob);
    stage(&mut now, Stage::Code { id: bob, can_cancel: true }).await;
    e.accounts.back_after(late);
    assert_eq!(now.borrow().stage, code);
    // Only a real absence counts.
    e.accounts.unlocked(&ann);
    stage(&mut now, Stage::App).await;
    e.accounts.came();
    e.accounts.went();
    e.accounts.came();
    assert_eq!(now.borrow().stage, Stage::App);
    // SET-029: unless they were done here.
    e.accounts.went();
    e.accounts.done();
    e.accounts.came();
    assert_eq!(now.borrow().stage, code);
    e.accounts.unlocked(&ann);
    stage(&mut now, Stage::App).await;
    e.accounts.went();
    e.accounts.came();
    assert_eq!(now.borrow().stage, Stage::App, "once");
    quit(e).await;

    let e = rig.start();
    let mut now = e.accounts.watch();
    assert_ne!(now.borrow().stage, Stage::App);
    stage(&mut now, code).await;
    e.accounts.set_asks_who(Some(true));
    quit(e).await;
    let e = rig.start();
    assert_eq!(e.accounts.watch().borrow().stage, PICKER);
}

// ACC-022
#[tokio::test]
async fn a_visitor_takes_the_place_of_whoevers_here() {
    let (rig, s) = (Rig::new(), server("").await);
    let e = rig.start();
    let joined = Arc::new(Joined::default());
    e.accounts.join(joined.clone());
    sign_in(&e, &s.url(), "ann").await;
    joined.take();
    let now = e.accounts.watch();
    e.accounts.make_way(Login::new(s.url(), "carol", "right")).await;
    assert_eq!((now.borrow().stage.clone(), now.borrow().in_use.clone()), (Stage::Visitor, None));
    assert_eq!(joined.take(), ["leave main|ann"]);
    assert!(e.in_use().borrow().now().is_some_and(|w| w.kind == crate::session::Kind::Visitor));
    e.accounts.visitor_left().await;
    assert_eq!(now.borrow().stage, PICKER);
    // Not if somebody has begun to type.
    e.accounts.make_way(Login::new(s.url(), "carol", "right")).await;
    e.accounts.add();
    let mut watching = e.accounts.watch();
    watching.wait_for(|n| matches!(n.stage, Stage::LogIn(_))).await.expect("the form");
    e.accounts.visitor_left().await;
    assert!(matches!(now.borrow().stage, Stage::LogIn(_)));
}

// ACC-045
#[tokio::test]
async fn whoever_has_the_bad_lists_reports() {
    let bad = r#"{"id":"b","name":"Bad: Songs","owner":"Ann","public":true}"#;
    let (rig, s) = (Rig::new(), server(bad).await);
    let e = rig.start();
    let on = |id: &AccountId| e.prefs.get(Store::Portable, &own_by_id(REPORTS_ON, id));
    let ann = sign_in(&e, &s.url(), "ann").await;
    until("on", || on(&ann).as_deref() == Some("true")).await;
    let asked = s.count("getPlaylists");
    let bob = sign_in(&e, &s.url(), "bob").await;
    until("looked", || s.count("getPlaylists") > asked).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(on(&bob), None, "they're ann's");
    // Switched off, it stays off, except on signing in.
    e.prefs.set(Store::Portable, &own_by_id(REPORTS_ON, &ann), Some("false"));
    quit(e).await;
    let e = rig.start();
    stage(&mut e.accounts.watch(), Stage::App).await;
    e.accounts.pick(&ann);
    e.accounts.watch().wait_for(|n| n.in_use.as_ref() == Some(&ann)).await.expect("ann");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(e.prefs.get(Store::Portable, &own_by_id(REPORTS_ON, &ann)).as_deref(), Some("false"));
}

// ACC-075, SET-068
#[tokio::test]
async fn a_copied_folder_starts_signed_out_with_the_form_filled_in() {
    let (mut rig, s) = (Rig::new(), server("").await);
    rig.keys.missing();
    let e = rig.start();
    sign_in(&e, &s.url(), "ann").await;
    e.accounts.secrets().unprotected().wait_for(|u| *u).await.expect("kept plain");
    let salt = e.prefs.cover_salt();
    quit(e).await;
    rig.machine = "another";
    let e = rig.start();
    let form = Form { url: s.url(), username: "ann".into(), back: false, lost: false };
    assert_eq!(e.accounts.watch().borrow().stage, Stage::LogIn(form));
    assert_ne!(e.prefs.cover_salt(), salt);
    assert!(!rig.has("right"), "nor is a password that came along");
    quit(e).await;
    // Only the once.
    let e = rig.start();
    sign_in(&e, &s.url(), "ann").await;
    e.accounts.secrets().unprotected().wait_for(|u| *u).await.expect("kept plain");
    quit(e).await;
    let e = rig.start();
    stage(&mut e.accounts.watch(), Stage::App).await;
}

/// ann, signed in and locked with 2580.
async fn locked(rig: &Rig, url: &str) -> (Engine, AccountId) {
    let e = rig.start();
    let ann = sign_in(&e, url, "ann").await;
    assert!(!e.accounts.set_lock(&ann, "258".into()).await);
    assert!(e.accounts.set_lock(&ann, "2580".into()).await);
    e.accounts.back_after(Duration::from_secs(300));
    (e, ann)
}

// ACC-053, ACC-054, ACC-057
#[tokio::test]
async fn a_code_opens_its_account_and_wrong_ones_earn_a_wait() {
    let (rig, s) = (Rig::new(), server("").await);
    let (e, ann) = locked(&rig, &s.url()).await;
    let code = Stage::Code { id: ann.clone(), can_cancel: false };
    let mut now = e.accounts.watch();
    assert_eq!(now.borrow().stage, code);
    assert_eq!(e.accounts.try_code(&ann, "1111".into()).await, Tried::Wrong);
    assert_eq!(e.accounts.try_code(&ann, "2580".into()).await, Tried::In);
    stage(&mut now, Stage::App).await;

    // The right one cleared the count. One that isn't waited for counts all the same.
    e.accounts.back_after(Duration::from_secs(300));
    for _ in 0..4 {
        assert_eq!(e.accounts.try_code(&ann, "1111".into()).await, Tried::Wrong);
    }
    drop(tokio::time::timeout(Duration::from_millis(1), e.accounts.try_code(&ann, "1111".into())).await);
    until("it's counted", || e.accounts.must_wait(&ann).is_some()).await;
    assert_eq!(e.accounts.try_code(&ann, "2580".into()).await, Tried::Wait, "even the right one");
    assert_eq!(e.accounts.try_password(&ann, Secret::new("right")).await, Tried::Wait);
    quit(e).await;
    assert!(!rig.has_alone("2580") && !rig.has("lock:"), "nothing of the code in the clear");

    // It outlasts a restart, and goes on from there.
    let e = rig.start();
    let mut now = e.accounts.watch();
    stage(&mut now, code).await;
    let left = e.accounts.must_wait(&ann).expect("still waiting");
    assert!(left <= Duration::from_secs(30) && left > Duration::from_secs(20), "{left:?}");
    e.prefs.set(Store::Device, &own_by_id("lock_until", &ann), None);
    for _ in 0..4 {
        e.accounts.try_code(&ann, "1111".into()).await;
    }
    assert_eq!(e.accounts.try_code(&ann, "1111".into()).await, Tried::Wait);
    assert!(e.accounts.must_wait(&ann).expect("waits") > Duration::from_secs(50));
    // Signed out, nothing of it's left.
    e.accounts.sign_out(&ann).await;
    assert_eq!(e.accounts.secrets().get(&lock_name(&ann)).await, Ok(None));
    assert_eq!(e.accounts.must_wait(&ann), None);
}

// ACC-049, ACC-055, ACC-056
#[tokio::test]
async fn the_password_takes_a_forgotten_lock_off() {
    let (rig, s) = (Rig::new(), server("").await);
    let (e, ann) = locked(&rig, &s.url()).await;
    let mut now = e.accounts.watch();
    assert_eq!(e.accounts.try_password(&ann, Secret::new("wrong")).await, Tried::Wrong);
    // No answer isn't a wrong password, however often.
    s.answer(|_| Answer::hang_up());
    for _ in 0..6 {
        let tried = e.accounts.try_password(&ann, Secret::new("wrong")).await;
        assert!(matches!(tried, Tried::NoAnswer(_)), "{tried:?}");
    }
    // The one that's saved needs no server.
    assert_eq!(e.accounts.try_password(&ann, Secret::new("right")).await, Tried::In);
    stage(&mut now, Stage::App).await;
    e.accounts.back_after(Duration::from_secs(300));
    assert_eq!(now.borrow().stage, Stage::App, "no lock any more");

    // Changed on the server since: it's asked, and the new one's kept.
    assert!(e.accounts.set_lock(&ann, "0000".into()).await);
    s.answer(|a| {
        let (salt, token) = (a.field("s").unwrap_or_default(), a.field("t").unwrap_or_default());
        if token == seidr_core::server::md5(&format!("newer{salt}")) {
            Answer::ok("")
        } else {
            Answer::refused(40, "no")
        }
    });
    e.accounts.back_after(Duration::from_secs(300));
    // Somebody else's face, and back.
    e.accounts.someone_else();
    stage(&mut now, PICKER).await;
    e.accounts.pick(&ann);
    stage(&mut now, Stage::Code { id: ann.clone(), can_cancel: false }).await;
    assert_eq!(e.accounts.try_password(&ann, Secret::new("newer")).await, Tried::In);
    stage(&mut now, Stage::App).await;
    assert_eq!(e.accounts.who(&ann).expect("in").login.password, Secret::new("newer"));
    // Changed and taken off from Settings.
    assert!(e.accounts.set_lock(&ann, "1111".into()).await && e.accounts.set_lock(&ann, "2222".into()).await);
    e.accounts.back_after(Duration::from_secs(300));
    assert_eq!(e.accounts.try_code(&ann, "1111".into()).await, Tried::Wrong);
    assert_eq!(e.accounts.try_code(&ann, "2222".into()).await, Tried::In);
    stage(&mut now, Stage::App).await;
    e.accounts.remove_lock(&ann).await;
    quit(e).await;
    let e = rig.start();
    stage(&mut e.accounts.watch(), Stage::App).await;
}

#[tokio::test]
async fn a_lock_lost_with_its_keyring_goes_once_the_password_is_typed() {
    let (rig, s) = (Rig::new(), server("").await);
    let (e, ann) = locked(&rig, &s.url()).await;
    quit(e).await;
    rig.keys.give(9);
    let e = rig.start();
    let mut now = e.accounts.watch();
    now.wait_for(|n| matches!(&n.stage, Stage::LogIn(f) if f.lost)).await.expect("asks for the password");
    sign_in(&e, &s.url(), "ann").await;
    until("the lock's gone", || !e.accounts.watch().borrow().account(&ann).expect("listed").locked).await;
}
