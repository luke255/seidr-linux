//! Who has an account on this computer, and who's asked to choose. Android's `Profiles.kt` and the rules in `Accounts.kt`.
//!
//! **The list never holds a password** ([`Account`]): it's in ordinary storage, so a keyring that's locked, broken or
//! missing can't make anybody look signed out. What's listed is signed in, whatever became of the password.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::time::Duration;

use crate::server::{AccountId, Login, Secret, same_user};

/// Away this long, and a locked account asks for its code again; with Ask who's listening on, so does the picker.
pub const AWAY: Duration = Duration::from_secs(5 * 60);
/// Downloads looked for on a server that may be one already known.
pub const SAMPLE: usize = 5;
/// The colour with nobody in use.
pub const NOBODYS_THEME: &str = "red";

/// One of this computer's accounts, all but its password.
#[derive(Clone, PartialEq, Eq)]
pub struct Account {
    pub id: AccountId,
    pub url: String,
    /// As typed, which is what signs in.
    pub username: String,
    /// A kid's or the guest's: the grown-up it's under.
    pub kid_of: Option<String>,
    pub guest: bool,
    /// Has a code here. The code itself is in the keyring; that there's one has to be known without it.
    pub locked: bool,
    /// ms since 1970.
    pub last_used: i64,
    /// The server's own spelling of the name, once learnt. Only for show.
    pub spelling: Option<String>,
}

/// Names and addresses are private: nothing's printed.
impl fmt::Debug for Account {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Account(…)")
    }
}

impl Account {
    pub fn new(pool: &str, login: &Login) -> Account {
        Account {
            id: AccountId::new(pool, &login.username),
            url: login.url.clone(),
            username: login.username.clone(),
            kid_of: login.kid_of.clone(),
            guest: login.guest,
            locked: false,
            last_used: 0,
            spelling: None,
        }
    }

    /// What screens call them.
    pub fn name(&self) -> &str {
        self.spelling.as_deref().unwrap_or(&self.username)
    }

    pub fn login(&self, password: Secret) -> Login {
        Login {
            url: self.url.clone(),
            username: self.username.clone(),
            password,
            kid_of: self.kid_of.clone(),
            guest: self.guest,
        }
    }

    /// Sees only what a grown-up's lists allow.
    pub fn is_limited(&self) -> bool {
        self.kid_of.is_some() || self.guest
    }

    /// The server spelled the name `spelling`. Kept only if it is that name.
    pub fn spelled(&self, spelling: &str) -> Option<String> {
        let spelling = spelling.trim();
        same_user(spelling, &self.username).then(|| spelling.to_owned())
    }

    /// The address without what everybody's has.
    pub fn server(&self) -> &str {
        without_scheme(&self.url)
    }
}

pub fn without_scheme(url: &str) -> &str {
    url.split_once("://").map_or(url, |(_, rest)| rest).trim_end_matches('/')
}

/// Adds `new`, or changes the same person's in place. **A kid's or the guest's stays one**, however it's signed in again:
/// typing its password mustn't be a way round the rules. So do its lock and what's known of it.
pub fn put(all: &mut Vec<Account>, new: Account) -> &Account {
    let at = match all.iter().position(|a| a.id == new.id) {
        Some(at) => {
            let was = &all[at];
            all[at] = Account {
                kid_of: new.kid_of.or_else(|| was.kid_of.clone()),
                guest: new.guest || was.guest,
                locked: was.locked,
                last_used: was.last_used.max(new.last_used),
                spelling: new.spelling.or_else(|| was.spelling.clone()),
                ..new
            };
            at
        }
        None => {
            all.push(new);
            all.len() - 1
        }
    };
    &all[at]
}

/// Those who sign out with `who`: a grown-up's kids and guest on the same server. A kid takes nobody.
pub fn under<'a>(all: &'a [Account], who: &Account) -> Vec<&'a Account> {
    let theirs = |a: &&Account| {
        a.id != who.id
            && a.id.pool() == who.id.pool()
            && a.kid_of.as_deref().is_some_and(|k| same_user(k, &who.username))
    };
    if who.kid_of.is_some() { vec![] } else { all.iter().filter(theirs).collect() }
}

/// As the picker has them: grown-ups, kids, then the guest, each in the order they were added.
pub fn shown(all: &[Account]) -> Vec<&Account> {
    let mut shown: Vec<_> = all.iter().collect();
    shown.sort_by_key(|a| if a.guest { 2 } else { u8::from(a.kid_of.is_some()) });
    shown
}

/// Whose face has the keyboard when the picker opens: whoever's in use, else the last one who was.
pub fn first_face<'a>(all: &'a [Account], in_use: Option<&AccountId>) -> Option<&'a Account> {
    let shown = shown(all);
    let now = in_use.and_then(|id| shown.iter().find(|a| a.id == *id));
    // The first of those used equally lately, as they're shown.
    now.or_else(|| shown.iter().rev().max_by_key(|a| a.last_used)).copied()
}

// -- which server

/// An address, however it's written.
pub fn url_key(url: &str) -> String {
    url.trim().trim_end_matches('/').to_lowercase()
}

pub fn pool_by_url<'a>(known: &'a BTreeMap<String, String>, url: &str) -> Option<&'a str> {
    known.get(&url_key(url)).map(String::as_str)
}

/// `main`, then `s2`, `s3`…: the first nobody has.
pub fn new_pool(used: &BTreeSet<String>) -> String {
    let names = std::iter::once("main".to_owned()).chain((2..).map(|n| format!("s{n}")));
    names.into_iter().find(|n| !used.contains(n)).unwrap_or_default()
}

/// Whether enough of a sample was found for it to be the same server.
pub fn same_server(asked: usize, found: usize) -> bool {
    asked > 0 && found * 2 > asked
}

/// The address as it's used: a scheme (`http` unless it says), no `/` at the end, and no `/rest`.
pub fn normalise_url(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    let scheme = url.split_once("://").map(|(scheme, _)| scheme.to_lowercase());
    let url = match scheme.as_deref() {
        Some(s @ ("http" | "https")) => format!("{s}{}", &url[s.len()..]),
        _ => format!("http://{url}"),
    };
    let url = url.trim_end_matches('/');
    url.strip_suffix("/rest").unwrap_or(url).trim_end_matches('/').to_owned()
}

// -- who's asked

/// How things are as the window comes up.
#[derive(Clone, Copy, Debug, Default)]
pub struct Coming {
    /// The picker, the login form or a code is up already.
    pub asking: bool,
    /// Another device is playing here.
    pub visitor: bool,
    /// None: Seiðr has only just started.
    pub away: Option<Duration>,
    /// Leaving paused the music (Play in the background is off), which counts as having been away long enough.
    pub ended: bool,
    pub accounts: usize,
    /// Somebody's in use, and whether their account is locked.
    pub in_use: Option<bool>,
    pub playing: bool,
    /// Ask who's listening.
    pub ask_who: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opens {
    AsItWas,
    /// Nobody's signed in here.
    SignedOut,
    /// Who's listening, which can't be put away.
    Picker,
    /// The code of whoever's in use.
    Code,
    /// Whoever was in use last, straight away.
    App,
}

/// What the window opens on.
pub fn opens(now: Coming) -> Opens {
    let back_soon = now.away.is_some_and(|away| away < AWAY) && !now.ended;
    if now.asking || now.visitor || back_soon {
        return Opens::AsItWas;
    }
    let choose = now.ask_who && now.accounts > 1;
    match now.in_use {
        _ if now.accounts == 0 => Opens::SignedOut,
        None => Opens::Picker,
        // Even while it plays: the music goes on, but what's on screen is theirs.
        Some(true) if choose => Opens::Picker,
        Some(true) => Opens::Code,
        Some(false) if now.playing => Opens::App,
        Some(false) if choose => Opens::Picker,
        Some(false) => Opens::App,
    }
}

/// What shows once somebody has signed out and been forgotten. **Never the next person's account**: whoever's there now
/// has to say who they are, and give their code.
pub fn after_signing_out(left: usize, in_use: bool) -> Opens {
    match (left, in_use) {
        (0, _) => Opens::SignedOut,
        (_, false) => Opens::Picker,
        (_, true) => Opens::AsItWas,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(name: &str, kid_of: Option<&str>, guest: bool, pool: &str) -> Account {
        let mut login = Login::new("http://music", name, "pw");
        (login.kid_of, login.guest) = (kid_of.map(str::to_owned), guest);
        Account::new(pool, &login)
    }

    fn p(name: &str) -> Account {
        of(name, None, false, "main")
    }

    fn kid(name: &str, of_: &str) -> Account {
        of(name, Some(of_), false, "main")
    }

    fn names(all: &[&Account]) -> Vec<String> {
        all.iter().map(|a| a.username.clone()).collect()
    }

    // Android's ProfilesTest, down to `most_of_a_sample_has_to_be_there`.
    #[test]
    fn the_same_person_at_another_address_is_the_same_account() {
        let mut all = vec![p("Luke"), p("sam")];
        put(&mut all, Account { url: "http://elsewhere".into(), ..p("luke ") });
        assert_eq!(all.iter().map(|a| a.url.as_str()).collect::<Vec<_>>(), ["http://elsewhere", "http://music"]);
    }

    #[test]
    fn the_servers_spelling_is_only_for_show() {
        let luke = p("luke");
        let spelled = Account { spelling: luke.spelled(" Luke "), ..luke.clone() };
        assert_eq!((luke.name(), spelled.name()), ("luke", "Luke"));
        assert_eq!(luke.id, spelled.id);
        assert_eq!(luke.login(Secret::new("x")), spelled.login(Secret::new("x")));
        assert_eq!(luke.spelled("lukas"), None);
    }

    #[test]
    fn the_same_name_on_another_server_is_someone_else() {
        let mut all = vec![p("luke")];
        put(&mut all, of("luke", None, false, "s2"));
        assert_eq!(all.len(), 2);
        assert_ne!(all[0].id.key(), all[1].id.key());
    }

    #[test]
    fn a_grown_ups_kids_and_guest_are_theirs_alone() {
        let guest = of("Guest", Some("LUKE"), true, "main");
        let elsewhere = of("elsewhere", Some("luke"), false, "s2");
        let all = [p("Luke"), p("Sam"), kid("jake", "luke"), guest, kid("mia", "sam"), elsewhere];
        assert_eq!(names(&under(&all, &all[0])), ["jake", "Guest"]);
        assert_eq!(names(&under(&all, &all[2])), [""; 0]);
    }

    #[test]
    fn grown_ups_come_first_and_the_guest_last() {
        let all = [of("Guest", Some("luke"), true, "main"), kid("jake", "luke"), p("luke"), p("sam")];
        assert_eq!(names(&shown(&all)), ["luke", "sam", "jake", "Guest"]);
    }

    #[test]
    fn a_server_is_known_by_its_address_however_its_written() {
        let known = [(url_key("http://Music.lan:4533/"), "main".to_owned())].into();
        assert_eq!(pool_by_url(&known, "http://music.lan:4533"), Some("main"));
        assert_eq!(pool_by_url(&known, "https://music.example"), None);
    }

    #[test]
    fn a_new_server_gets_a_pool_nobody_has() {
        let used = |all: &[&str]| all.iter().map(|s| (*s).to_owned()).collect::<BTreeSet<_>>();
        assert_eq!(new_pool(&used(&[])), "main");
        assert_eq!(new_pool(&used(&["main"])), "s2");
        assert_eq!(new_pool(&used(&["main", "s2"])), "s3");
    }

    #[test]
    fn most_of_a_sample_has_to_be_there() {
        assert!(!same_server(0, 0) && !same_server(5, 2) && !same_server(4, 2));
        assert!(same_server(1, 1) && same_server(5, 3));
    }

    #[test]
    fn typing_a_guests_password_doesnt_make_it_a_grown_up() {
        for was in [of("Guest", Some("luke"), true, "main"), kid("Guest", "luke")] {
            let mut all = vec![Account { locked: true, last_used: 7, ..was.clone() }];
            let now = put(&mut all, p("guest")).clone();
            assert_eq!((now.kid_of.as_deref(), now.guest), (Some("luke"), was.guest));
            assert!(now.is_limited() && now.login(Secret::new("x")).is_limited());
            assert!(now.locked && now.last_used == 7);
        }
    }

    #[test]
    fn the_picker_starts_on_whoever_was_last() {
        let used = |name, at| Account { last_used: at, ..p(name) };
        let all = [used("ann", 1), used("bob", 3), used("cat", 2)];
        assert_eq!(first_face(&all, None).map(Account::name), Some("bob"));
        assert_eq!(first_face(&all, Some(&all[2].id)).map(Account::name), Some("cat"));
        // Signed out, or gone since.
        assert_eq!(first_face(&all, Some(&p("dan").id)).map(Account::name), Some("bob"));
        assert_eq!(first_face(&[used("ann", 0), used("bob", 0)], None).map(Account::name), Some("ann"));
        assert!(first_face(&[], None).is_none());
    }

    #[test]
    fn an_address_works_as_its_typed() {
        for (typed, is) in [
            (" 192.168.1.20:4533 ", "http://192.168.1.20:4533"),
            ("https://x/", "https://x"),
            ("https://x/rest", "https://x"),
            ("https://x/rest/", "https://x"),
            ("https://x/music//", "https://x/music"),
            ("HTTP://Music.lan", "http://Music.lan"),
            ("HttpS://x/rest", "https://x"),
            ("ftp://x", "http://ftp://x"),
            ("ünï://x", "http://ünï://x"),
            ("", "http:"),
        ] {
            assert_eq!(normalise_url(typed), is, "{typed}");
        }
        assert_eq!(without_scheme("https://music.example.com/"), "music.example.com");
    }

    const LONG: Option<Duration> = Some(AWAY);

    #[test]
    fn what_the_window_opens_on() {
        let one = Coming { accounts: 1, in_use: Some(false), ..Coming::default() };
        let two = Coming { accounts: 2, ask_who: true, ..one };
        let locked = |c: Coming| Coming { in_use: Some(true), ..c };
        let nobody = |c: Coming| Coming { in_use: None, ..c };
        let playing = |c: Coming| Coming { playing: true, ..c };
        for (now, opens_on) in [
            (Coming::default(), Opens::SignedOut),
            (one, Opens::App),
            // With one account there's nobody to choose between.
            (Coming { ask_who: true, ..one }, Opens::App),
            (nobody(one), Opens::Picker),
            (nobody(Coming { ask_who: false, ..two }), Opens::Picker),
            (two, Opens::Picker),
            (playing(two), Opens::App),
            (Coming { ask_who: false, ..two }, Opens::App),
            (locked(one), Opens::Code),
            (locked(playing(one)), Opens::Code),
            (locked(playing(two)), Opens::Picker),
            (locked(Coming { ask_who: false, ..two }), Opens::Code),
            (Coming { asking: true, ..locked(one) }, Opens::AsItWas),
            (Coming { visitor: true, ..nobody(two) }, Opens::AsItWas),
            (Coming { away: LONG, ..locked(one) }, Opens::Code),
            (Coming { away: Some(Duration::from_secs(299)), ..locked(two) }, Opens::AsItWas),
            (Coming { away: Some(Duration::ZERO), ended: true, ..two }, Opens::Picker),
        ] {
            assert_eq!(opens(now), opens_on, "{now:?}");
        }
    }

    #[test]
    fn signing_out_never_opens_the_next_persons_account() {
        assert_eq!(after_signing_out(1, false), Opens::Picker);
        assert_eq!(after_signing_out(3, false), Opens::Picker);
        assert_eq!(after_signing_out(0, false), Opens::SignedOut);
        // Somebody else went, from a list: whoever's in use stays.
        assert_eq!(after_signing_out(2, true), Opens::AsItWas);
    }
}
