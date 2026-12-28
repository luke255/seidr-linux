//! `SyncedRulesTest`, ported (by the same names), and `vectors/library/synced.json` and `vectors/notes/settings.json`.

use super::secret::OwnSecret;
use super::*;
use crate::connect::keys::fingerprint;
use crate::connect::proof::{Json, Vectors, bytes, has, int, json, long, read as from, text, texts, yes};
use crate::connect::{OwnKeys, discovery};
use crate::server::model::Playlist;
use crate::share::{Ask, KidAnswer, Post, ShareNote, asks, kid_refusal};

fn s(v: &str, at: i64) -> Setting {
    Setting::new(Value::text(v), at)
}

fn off(at: i64) -> Setting {
    Setting::new(Value::NULL, at)
}

fn set<const N: usize>(of: [(&str, Setting); N]) -> Set {
    of.into_iter().map(|(k, v)| (k.into(), v)).collect()
}

fn local(of: &[(&str, &str)]) -> BTreeMap<String, Value<'static>> {
    of.iter().map(|(k, v)| (k.to_string(), Value::text(*v))).collect()
}

fn all(_: &str) -> bool {
    true
}

fn word(of: &Set, name: &str) -> String {
    of[name].value.as_word().unwrap().into()
}

#[test]
fn each_settings_newest_wins_by_itself() {
    let phone = set([("theme", s("red", 10)), ("sort", s("name", 50))]);
    let tv = set([("theme", s("sky", 20)), ("sort", s("recent", 5)), ("grid", s("on", 1))]);
    let want = set([("theme", s("sky", 20)), ("sort", s("name", 50)), ("grid", s("on", 1))]);
    assert_eq!(merge(&phone, &tv), want);
    assert_eq!(merge(&tv, &phone), want);
}

#[test]
fn the_servers_wins_a_tie() {
    assert_eq!(word(&merge(&set([("theme", s("red", 1))]), &set([("theme", s("sky", 1))])), "theme"), "red");
}

#[test]
fn a_change_here_is_newer_than_what_it_replaces_whatever_the_clock_says() {
    let out = note(&set([("theme", s("red", 1_000))]), &local(&[("theme", "sky")]), all, 5, false);
    assert_eq!(out["theme"], s("sky", 1_001));
}

#[test]
fn taking_something_back_is_a_change_too() {
    let out = note(&set([("star.loved", s("2026", 10))]), &BTreeMap::new(), all, 20, false);
    assert_eq!(out["star.loved"], off(20));
    let changed = changes(&local(&[("star.loved", "2026")]), &out, all);
    assert_eq!(changed, [("star.loved".to_string(), None)].into());
}

#[test]
fn nothing_changed_here_means_nothing_to_send() {
    let known = set([("theme", s("red", 10)), ("gone", off(3))]);
    assert_eq!(note(&known, &local(&[("theme", "red")]), all, 99, false), known);
    assert!(changes(&local(&[("theme", "red")]), &known, all).is_empty());
}

#[test]
fn a_devices_old_choices_give_way_to_the_servers() {
    let old = note(&Set::new(), &local(&[("theme", "sky")]), all, 500, true);
    assert_eq!(word(&merge(&set([("theme", s("red", 40))]), &old), "theme"), "red");
    // But they're the answer where it has none.
    assert_eq!(merge(&Set::new(), &old), old);
}

#[test]
fn names_this_device_doesnt_speak_for_are_left_alone() {
    let known = set([("from.the.future", s("x", 10)), ("theme", s("red", 10))]);
    let ours = |n: &str| n != "from.the.future" && n != "theme";
    assert_eq!(note(&known, &local(&[("theme", "sky")]), ours, 20, false), known);
    assert!(changes(&BTreeMap::new(), &known, |_| false).is_empty());
}

#[test]
fn reads_back_what_it_writes() {
    let c = Comment::next(None, set([("theme", s("red", 10)), ("gone", off(3))]), 100);
    assert_eq!(Comment::parse(&c.write()), Some(c));
}

#[test]
fn keeps_two_earlier_versions_and_not_one_for_every_tap() {
    let h = APART_MS;
    let step = |c: Option<&Comment>, v: &str, at, now| Comment::next(c, set([("theme", s(v, at))]), now);
    let themes =
        |c: &Comment| std::iter::once(&c.now).chain(&c.before).map(|d| word(&d.set, "theme")).collect::<String>();
    let mut c = step(None, "a", 1, 0);
    c = step(Some(&c), "b", 2, h);
    c = step(Some(&c), "c", 3, h + 5);
    assert_eq!(themes(&c), "ca");
    c = step(Some(&c), "d", 4, 3 * h);
    c = step(Some(&c), "e", 5, 5 * h);
    assert_eq!(themes(&c), "edc");
}

#[test]
fn a_damaged_version_falls_back_to_the_one_before() {
    let doc = |v| Doc { v: 1, at: 0, set: set([("theme", v)]) };
    let c = Comment { now: doc(s("red", 10)), before: vec![doc(s("sky", 5))] };
    let damaged = c.write().replacen('{', "", 1);
    assert_eq!(word(&read(List::Settings, Some(&damaged)), "theme"), "sky");
    assert_eq!(Comment::parse("hello"), None);
    assert_eq!(Comment::parse(""), None);
}

#[test]
fn a_newer_format_isnt_written_over() {
    assert!(Comment::parse(r#"{"v":2,"at":1,"set":{}}"#).unwrap().too_new());
    assert!(!Comment::parse(r#"{"v":1,"at":1,"set":{}}"#).unwrap().too_new());
}

#[test]
fn a_newer_format_is_known_even_when_it_cant_be_read() {
    let newer = r#"{"v":2,"set":["another","shape"]}"#;
    assert!(from_newer(newer) && from_newer(&format!("{{\"v\":1,\"set\":{{}}}}\n{newer}")));
    assert!(!from_newer("") && !from_newer("hello") && !from_newer(r#"{"v":1,"at":1,"set":{}}"#));
}

#[test]
fn a_profile_list_from_before_settings_has_a_picture() {
    assert!(has_picture(None) && has_picture(Some("")));
    assert!(!has_picture(Some(r#"{"v":1,"at":1,"set":{"theme":{"v":"red","t":4}}}"#)));
    assert!(has_picture(Some(r#"{"v":1,"at":1,"set":{"picture":{"v":true,"t":4}}}"#)));
    assert!(!has_picture(Some(r#"{"v":1,"at":1,"set":{"picture":{"v":false,"t":4}}}"#)));
}

#[test]
fn knows_its_lists_by_name() {
    assert_eq!(List::of(" Seidr: Profile "), Some(List::Profile));
    assert_eq!(List::of("Seidr: Settings"), Some(List::Settings));
    assert_eq!(List::of("Seidr: Listening"), None);
}

fn played(at: i64, of: &[(&str, i64)]) -> Setting {
    Setting::new(plays_value(&of.iter().map(|(k, v)| (k.to_string(), *v)).collect()), at)
}

#[test]
fn what_two_devices_played_is_put_together_play_by_play() {
    let phone = set([(PLAYED, played(50, &[("rock", 10), ("jazz", 40)]))]);
    let tv = set([(PLAYED, played(30, &[("rock", 25), ("folk", 30)]))]);
    let both = merge(&phone, &tv);
    let want = [("jazz", 40), ("folk", 30), ("rock", 25)].map(|(k, v)| (k.to_string(), v)).into();
    assert_eq!(plays(&both[PLAYED].value), want);
    // Either way round it's the same, so they settle.
    assert_eq!(merge(&tv, &phone), both);
    assert_eq!(merge(&tv, &both), both);
}

#[test]
fn only_the_latest_plays_are_kept() {
    let many: BTreeMap<_, _> = (1..=60).map(|n| (format!("p{n}"), n)).collect();
    let kept: std::collections::BTreeSet<_> = plays(&plays_value(&many)).into_values().collect();
    assert_eq!(kept, (21..=60).collect());
}

#[test]
fn playing_something_doesnt_use_up_the_earlier_versions() {
    let with = |theme, plays| set([("theme", theme), (PLAYED, plays)]);
    let was = Comment { now: Doc { v: 1, at: 0, set: with(s("red", 1), played(1, &[("rock", 1)])) }, before: vec![] };
    let same = Comment::next(Some(&was), with(s("red", 1), played(2, &[("rock", 2)])), 2 * APART_MS);
    assert!(same.before.is_empty());
    let changed = Comment::next(Some(&was), with(s("sky", 2), played(2, &[("rock", 2)])), 2 * APART_MS);
    assert_eq!(changed.before.len(), 1);
    assert_eq!(changed.before[0].set, set([("theme", s("red", 1))]));
}

fn value(v: &Json) -> Value<'static> {
    Value::parse(&v.to_string()).unwrap().into_owned()
}

fn a_set(v: &Json) -> Set {
    let of = v.as_object().unwrap();
    of.iter().map(|(k, s)| (k.clone(), Setting::new(value(&s["v"]), long(&s["t"])))).collect()
}

fn doc(v: &Json) -> Doc {
    Doc { v: int(&v["v"]), at: long(&v["at"]), set: a_set(&v["set"]) }
}

fn comment(v: &Json) -> Option<Comment> {
    let before = |v: &Json| v.as_array().unwrap().iter().map(doc).collect();
    (!v.is_null()).then(|| Comment { now: doc(&v["now"]), before: before(&v["before"]) })
}

/// Android's numbers may have been written another way (2.50 for 2.5): the same value is the same.
fn same_set(a: &Set, b: &Set) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|((k, a), (l, b))| {
            let json = |s: &Setting| s.value.to_string().parse::<Json>().unwrap();
            k == l && a.at == b.at && has(&json(a), &json(b)) && has(&json(b), &json(a))
        })
}

#[test]
fn vectors_synced() {
    let v = Vectors::of("library/synced.json");
    let want = json!({"version": VERSION, "keep": KEEP, "apartMs": APART_MS, "inherited": INHERITED});
    assert_eq!(v.shared("consts"), &want);
    for c in v.cases() {
        let (i, out) = (&c["in"], &c["out"]);
        let named = |v: &Json| v.as_object().unwrap().iter().map(|(k, v)| (k.clone(), value(v))).collect();
        let ours = |n: &str| texts(&i["ours"]).contains(&n);
        match text(&c["fn"]) {
            "merge" => assert_eq!(merge(&a_set(&i["first"]), &a_set(&i["second"])), a_set(out), "{c}"),
            "plays" => {
                let many = i.as_object().unwrap().iter().map(|(k, v)| (k.clone(), long(v))).collect();
                let got = plays_value(&many);
                // The latest first, and that's in the order it's written.
                assert_eq!(got.to_string(), out.to_string());
            }
            "next" => {
                let got = Comment::next(comment(&i["was"]).as_ref(), a_set(&i["next"]), long(&i["now"]));
                assert_eq!(Some(got), comment(out), "{c}");
            }
            "note" => {
                let got = note(&a_set(&i["known"]), &named(&i["local"]), ours, long(&i["now"]), yes(&i["firstTime"]));
                assert_eq!(got, a_set(out), "{c}");
            }
            "changes" => {
                let got = changes(&named(&i["local"]), &a_set(&i["target"]), ours);
                let want: BTreeMap<_, _> = out
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(k, v)| (k.clone(), (!v.is_null()).then(|| value(v))))
                    .collect();
                assert_eq!(got, want, "{c}");
            }
            f => panic!("{f}?"),
        }
    }
}

#[test]
fn vectors_settings_notes() {
    for c in Vectors::of("notes/settings.json").cases() {
        let said = c["comment"].as_str();
        match text(&c["fn"]) {
            "encode" => {
                let mut means = comment(&c["means"]).unwrap();
                means.before.truncate(KEEP);
                assert_eq!(Comment::parse(said.unwrap()).as_ref(), Some(&means));
                // The same names in the same lines; their order in each isn't Android's (theirs keeps when it came).
                let lines = |s: &str| s.lines().map(|l| l.parse::<Json>().unwrap()).collect::<Vec<_>>();
                assert_eq!(lines(&means.write()), lines(said.unwrap()), "{}", c["name"]);
            }
            "parse" => {
                let (got, want) = (said.and_then(Comment::parse), comment(&c["out"]));
                match (&got, &want) {
                    (Some(a), Some(b)) => {
                        assert_eq!(
                            (a.now.v, a.now.at, a.before.len()),
                            (b.now.v, b.now.at, b.before.len()),
                            "{}",
                            c["name"]
                        );
                        assert!(same_set(&a.now.set, &b.now.set), "{}: {a:?}", c["name"]);
                        for (a, b) in a.before.iter().zip(&b.before) {
                            assert!((a.v, a.at) == (b.v, b.at) && same_set(&a.set, &b.set), "{}: {a:?}", c["name"]);
                        }
                    }
                    _ => assert_eq!(got, want, "{}", c["name"]),
                }
                assert_eq!(got.is_some_and(|g| g.too_new()), yes(&c["tooNew"]), "{}", c["name"]);
                assert!(same_set(&read(List::Profile, said), &a_set(&c["asProfile"])), "{}", c["name"]);
                assert!(same_set(&read(List::Settings, said), &a_set(&c["asSettings"])), "{}", c["name"]);
                assert_eq!(has_picture(said), yes(&c["hasPicture"]), "{}", c["name"]);
            }
            "hasPicture" => assert_eq!(has_picture(said), yes(&c["out"]), "{}", c["name"]),
            f => panic!("{f}?"),
        }
    }
}

/// A list's settings, as the vectors have them.
fn given(v: &Json) -> Set {
    Comment::parse(&json!({"set": v}).to_string()).unwrap().now.set
}

fn same(got: &Set, want: &Json) -> bool {
    *got == given(want)
}

#[test]
fn vectors_proof() {
    let v = Vectors::of("connect/proof.json");
    assert_eq!(long(v.shared("day")) * 30, devices::RENEW_MS);
    let list = |l: &Json| Playlist {
        name: text(&l["name"]).into(),
        owner: Some(text(&l["owner"]).into()),
        comment: Some(text(&l["comment"]).into()),
        ..Playlist::default()
    };
    let lists: Vec<Playlist> = v.shared("lists").as_array().unwrap().iter().map(list).collect();
    let post = |p: &Json| {
        let ask: Ask = from(&p["ask"]);
        Post { id: String::new(), owner: text(&p["owner"]).into(), note: ShareNote::ask(ask) }
    };
    let posts: Vec<Post> = v.shared("posts").as_array().unwrap().iter().map(post).collect();
    let keys = |name: &str| OwnKeys::recorded(text(v.shared(name)), [0; 32]);
    let (own, lent) = (keys("ownTag"), keys("lentTag"));
    for c in v.cases() {
        let (i, out) = (&c["in"], &c["out"]);
        let right = match text(&c["fn"]) {
            "put" => {
                same(&devices::put(&given(&i["set"]), text(&i["id"]), text(&i["fingerprint"]), long(&i["now"])), out)
            }
            "takeBack" => match devices::take_back(&given(&i["set"]), text(&i["id"]), long(&i["now"])) {
                Some(set) => same(&set, out),
                None => out.is_null(),
            },
            "read" => json!(devices::read(&given(&i["set"]), long(&i["now"]))) == *out,
            "isTheirs" => {
                let key = bytes(&v.shared("identities")[text(&i["key"])]["public"]);
                yes(out) == devices::is_theirs(&lists, text(&i["user"]), i["device"].as_str(), &key, long(&i["now"]))
            }
            "secret" => secret::read(&given(i)).map(|s| crate::share::notes::key_text(&*s)).as_deref() == out.as_str(),
            "secretOf" => {
                let kept = secret::make(&Set::new(), &[1; 32], 1);
                let known = if yes(&i["known"]) { kept } else { Set::new() };
                let got = OwnSecret::of(yes(&i["guestAccount"]), &known, yes(&i["serverCant"]));
                format!("{got:?}").starts_with(text(out))
            }
            "merge" => same(&merge(&given(&i[0]), &given(&i[1])), out),
            "next" => {
                let was = Comment::parse(text(&i["was"])).unwrap();
                Comment::parse(text(out)) == Some(Comment::next(Some(&was), given(&i["set"]), long(&i["now"])))
            }
            "asks" => {
                let owners = from(&i["owners"]);
                let got: Vec<&str> = asks(&posts, text(&i["me"]), &owners).iter().map(|(user, _)| *user).collect();
                got == texts(out)
            }
            "kidRefusal" => {
                let answer = match text(&i["answer"]) {
                    "OK" => KidAnswer::Ok,
                    "TOO_MANY" => KidAnswer::TooMany,
                    _ => KidAnswer::AlreadyThere,
                };
                kid_refusal(answer, yes(&i["turns"])) == out.as_str()
            }
            "advert" => {
                let got = discovery::txt(&discovery::Advert {
                    id: "",
                    name: "",
                    kind: "",
                    own: yes(&i["own"]).then_some(&own),
                    lent: yes(&i["lent"]).then_some(&lent),
                    signed_in: yes(&i["signedIn"]),
                    open: yes(&i["open"]),
                    welcoming: yes(&i["welcoming"]),
                    forgot: i["forgot"] == true,
                });
                json!(got[3..].iter().cloned().collect::<BTreeMap<_, _>>()) == *out
            }
            f => panic!("{f}?"),
        };
        assert!(right, "{c}");
    }
}

#[test]
fn a_new_secret_beats_what_was_there_whatever_the_clock_says() {
    let first = secret::make(&set([("theme", s("red", 5))]), &[1; 32], 100);
    let second = secret::make(&first, &[2; 32], 7);
    assert_eq!((second[secret::NAME].at, &second["theme"]), (101, &s("red", 5)));
    assert_eq!(secret::read(&merge(&first, &second)).unwrap()[..], [2; 32]);
    assert!(!format!("{:?}", OwnSecret::of(false, &first, false)).contains('1'));
}

/// The clocks of two people's devices differ, and a list may say anything.
#[test]
fn a_device_counts_for_three_months_and_no_longer() {
    let key = [7; 91];
    let now = 1_800_000_000_000;
    let put = |at| devices::put(&Set::new(), "tv", &fingerprint(&key), at);
    let is = |set: &Set| {
        let comment = Comment::next(None, set.clone(), now).write();
        let list = Playlist {
            name: names::PROFILE.into(),
            owner: Some("ann".into()),
            comment: Some(comment),
            ..Playlist::default()
        };
        devices::is_theirs(&[list], "Ann", Some("tv"), &key, now)
    };
    assert!(is(&put(now)) && is(&put(now + 60_000)) && is(&put(now - devices::COUNTS_MS + 1)));
    assert!(!is(&put(now - devices::COUNTS_MS)));
    assert!(!is(&devices::take_back(&put(now), "tv", now).unwrap()));
}
