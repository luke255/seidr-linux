//! `LockResetTest`, ported, and `vectors/connect/locks.json`.

use super::*;
use crate::connect::Message;
use crate::connect::proof::{Json, Vectors, bytes, read, text, texts, yes};
use crate::server::Login;

fn account(pool: &str, username: &str, kid_of: Option<&str>, guest: bool) -> Account {
    let login = Login { kid_of: kid_of.map(Into::into), guest, ..Login::new("http://nd", username, "") };
    Account::new(pool, &login)
}

fn profile(v: &Json) -> Account {
    account(text(&v["pool"]), text(&v["username"]), v["kidOf"].as_str(), yes(&v["guest"]))
}

#[test]
fn vectors_locks() {
    let v = Vectors::of("connect/locks.json");
    let list = |l: &Json| Playlist {
        name: text(&l["name"]).into(),
        owner: Some(text(&l["owner"]).into()),
        comment: Some(text(&l["comment"]).into()),
        ..Playlist::default()
    };
    let lists: Vec<Playlist> = v.shared("lists").as_array().unwrap().iter().map(list).collect();
    let now = v.shared("now").as_i64().unwrap();
    let key = |name: &Json| bytes(&v.shared("keys")[text(name)]);
    for c in v.cases() {
        let (i, out) = (&c["in"], &c["out"]);
        let right = match text(&c["fn"]) {
            "mayOpen" => yes(out) == may_open(&profile(&i["locked"]), text(&i["user"]), &key(&i["key"]), &lists, now),
            "mayAllow" => {
                let me = Some(&i["me"]).filter(|m| !m.is_null()).map(profile);
                let said = match may_allow(me.as_ref(), yes(&i["asking"]), yes(&i["anyones"])) {
                    May::Yes => "YES",
                    May::No => "NO",
                    May::Password => "PASSWORD",
                };
                said == text(out)
            }
            "anyones" => yes(out) == anyones(yes(&i["asksByItself"]), i["choice"].as_bool()),
            "isKnown" => yes(out) == is_known(&lists, &key(i), now),
            "isWhere" => {
                let (account, me) = (text(&i["account"]), text(&i["me"]));
                yes(out) == is_where(&lists, account, me, text(&i["device"]), &key(&i["key"]), now)
            }
            "who" => {
                let here: Vec<Account> = i["here"].as_array().unwrap().iter().map(profile).collect();
                who(&profile(&i["locked"]), &here) == texts(out)
            }
            f => panic!("{f}?"),
        };
        assert!(right, "{c}");
    }
    for call in v.shared("calls").as_object().unwrap().values() {
        for m in call.as_array().unwrap() {
            assert!(matches!(
                read(&m["message"]),
                Message::Vouch { .. }
                    | Message::Locked { .. }
                    | Message::Unlock
                    | Message::SignedIn { .. }
                    | Message::Ended { .. }
            ));
        }
    }
}

#[test]
fn a_kid_signed_in_by_themselves_has_no_grown_up() {
    let blank = account("main", "kit", Some(" "), false);
    assert_eq!(who(&blank, &[]), ["kit"]);
    assert!(!may_open(&blank, " ", &[1], &[], 0));
}
