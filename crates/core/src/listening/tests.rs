//! `ListeningRulesTest`, ported (by the same names), and `vectors/sharing/listening.json` and `vectors/notes/listening.json`.

use super::*;
use crate::connect::proof::*;
use crate::synced;

const NOW: i64 = 1_000_000_000;

fn status(song: &str) -> DeviceStatus {
    DeviceStatus {
        name: "Fold".into(),
        kind: "phone".into(),
        output: None,
        song: Some(song.into()),
        playlist: None,
        state: PLAY.into(),
        position: 5_000,
        at: NOW - 10_000,
        until: NOW + 60_000,
        join: 0,
    }
}

fn said(state: &str, s: DeviceStatus) -> DeviceStatus {
    DeviceStatus { state: state.into(), ..s }
}

fn devices(of: Vec<(&str, DeviceStatus)>) -> StatusList {
    StatusList { v: 1, devices: of.into_iter().map(|(id, s)| (id.into(), s)).collect() }
}

fn list(owner: &str, of: Vec<(&str, DeviceStatus)>) -> Playlist {
    Playlist {
        id: format!("st-{owner}"),
        name: NAME.into(),
        comment: Some(devices(of).to_comment().unwrap()),
        owner: Some(owner.into()),
        public: true,
        ..Playlist::default()
    }
}

fn np(user: &str, song: &str, minutes_ago: u32, player: &str) -> NowPlaying {
    NowPlaying {
        id: song.into(),
        duration: 300,
        username: user.into(),
        minutes_ago,
        player_name: Some(player.into()),
        ..NowPlaying::default()
    }
}

fn songs(got: &[Listener]) -> Vec<&str> {
    got.iter().map(|l| l.song_id.as_str()).collect()
}

fn listener(user: &str, with: &[&str]) -> Listener {
    Listener {
        user: user.into(),
        song_id: format!("s-{user}"),
        device: "Fold".into(),
        device_kind: Some("phone".into()),
        output: None,
        playlist_id: None,
        paused: false,
        position: Some(5_000),
        at: NOW,
        with: with.iter().map(|w| w.to_string()).collect(),
        device_id: None,
        joinable: false,
        reported: None,
    }
}

#[test]
fn comment_round_trips() {
    let output = Some(Output { kind: "speaker".into(), name: Some("Kitchen".into()) });
    let l = devices(vec![("d1", DeviceStatus { playlist: Some("p1".into()), output, ..status("s1") })]);
    assert_eq!(StatusList::from_comment(&l.to_comment().unwrap()), Some(l));
    assert_eq!(StatusList::from_comment("not json"), None);
    assert_eq!(StatusList::from_comment(""), None);
}

#[test]
fn only_the_exact_name_is_a_status_list() {
    assert!(is_status_list("Seidr: Listening") && is_status_list(" Seidr: Listening "));
    assert!(!is_status_list("seidr: listening party"));
}

#[test]
fn playing_and_paused_show_stopped_and_expired_dont() {
    let lists = [
        list("sam", vec![("a", status("s1")), ("b", said(PAUSE, status("s2")))]),
        list("alex", vec![("c", said(STOP, status("s3")))]),
        list("kim", vec![("d", DeviceStatus { until: NOW - 1, ..status("s4") })]),
    ];
    let got = listeners(Some("luke"), &lists, &[], NOW, None);
    assert_eq!(got.iter().map(|l| (l.song_id.as_str(), l.paused)).collect::<Vec<_>>(), [("s1", false), ("s2", true)]);
    assert_eq!(got[0].user, "sam");
}

#[test]
fn leaves_out_me() {
    let lists = [list("luke", vec![("a", status("s1"))])];
    assert!(listeners(Some("Luke"), &lists, &[np("LUKE", "s1", 0, "Feishin")], NOW, None).is_empty());
}

#[test]
fn other_apps_come_from_the_server_until_the_song_must_be_over() {
    let server = [np("sam", "s1", 2, "Feishin"), NowPlaying { duration: 439, ..np("alex", "s9", 29, "Feishin") }];
    let got = listeners(Some("luke"), &[], &server, NOW, None);
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].user.as_str(), got[0].device.as_str()), ("sam", "Feishin"));
    assert!(got[0].is_app() && got[0].position.is_none());
}

#[test]
fn a_status_list_covers_its_users_seidr_reports() {
    // Sam stopped after the server heard of the song: the status says so.
    let stopped = [list("sam", vec![("a", DeviceStatus { at: NOW, ..said(STOP, status("s1")) })])];
    assert!(listeners(Some("luke"), &stopped, &[np("sam", "s1", 1, "seidr")], NOW, None).is_empty());
    // Their other apps still show.
    assert_eq!(listeners(Some("luke"), &stopped, &[np("sam", "s1", 0, "Feishin")], NOW, None).len(), 1);
    // A Seiðr report newer than any status (a guest device playing their login) shows as an app.
    let old = [list("sam", vec![("a", DeviceStatus { at: NOW - 30 * 60_000, ..said(STOP, status("s1")) })])];
    let got = listeners(Some("luke"), &old, &[np("sam", "s1", 0, "seidr")], NOW, None);
    assert!(got.len() == 1 && got[0].is_app());
}

#[test]
fn two_lists_from_one_user_both_count() {
    let lists = [list("sam", vec![("a", status("s1"))]), list("sam", vec![("b", status("s2"))])];
    let got = listeners(Some("luke"), &lists, &[], NOW, None);
    assert_eq!(songs(&got).into_iter().collect::<std::collections::BTreeSet<_>>(), ["s1", "s2"].into());
}

#[test]
fn playing_comes_first_then_newest() {
    let at = |at, s| DeviceStatus { at, ..s };
    let lists = [
        list("a", vec![("1", at(NOW, said(PAUSE, status("s1"))))]),
        list("b", vec![("2", at(NOW - 50_000, status("s2")))]),
        list("c", vec![("3", at(NOW - 1_000, status("s3")))]),
    ];
    assert_eq!(songs(&listeners(None, &lists, &[], NOW, None)), ["s3", "s2", "s1"]);
}

#[test]
fn until_covers_the_rest_of_the_song_or_a_pause() {
    assert_eq!(until(PLAY, NOW, 120_000, 180_000), NOW + 60_000 + GRACE_MS);
    assert_eq!(until(PAUSE, NOW, 0, 180_000), NOW + PAUSED_MS);
    assert_eq!(until(STOP, NOW, 0, 0), NOW);
}

#[test]
fn with_device_replaces_mine_and_drops_long_gone_ones() {
    let gone = |ago, s| DeviceStatus { until: NOW - ago, ..s };
    let old = devices(vec![
        ("me", status("s1")),
        ("other", gone(1, status("s2"))),
        ("ancient", gone(KEEP_MS + 1, status("s3"))),
    ]);
    let mine = status("s9");
    let new = old.with_device("me", Some(mine.clone()), NOW);
    let ids = |l: &StatusList| l.devices.iter().map(|d| d.0.clone()).collect::<Vec<_>>();
    let is = |l: &StatusList, id: &str| l.devices.iter().find(|d| d.0 == id).map(|d| d.1.clone());
    assert_eq!(ids(&new), ["other", "me"]);
    assert_eq!(is(&new, "me").as_ref(), Some(&mine));
    assert_eq!(ids(&old.with_device("me", None, NOW)), ["other"]);
    assert_eq!(ids(&StatusList::default().with_device("me", Some(mine), NOW)), ["me"]);
}

#[test]
fn a_card_each_unless_they_share_a_queue() {
    let got =
        cards(&[listener("Ann", &[]), listener("Bob", &[]), listener("ann", &[]), listener("Cat", &["bob", "Dan"])]);
    assert_eq!(got.iter().map(Card::people).collect::<Vec<_>>(), [vec!["Ann"], vec!["Cat", "bob", "Dan"]]);
    assert_eq!(got[0].all.len(), 2);
}

#[test]
fn position_moves_only_while_playing() {
    let playing = listener("a", &[]);
    assert_eq!(playing.position_at(NOW + 10_000), Some(15_000));
    assert_eq!(Listener { paused: true, ..playing.clone() }.position_at(NOW + 10_000), Some(5_000));
    assert_eq!(Listener { position: None, ..playing }.position_at(NOW), None);
}

#[test]
fn what_someone_else_last_played_on_this_device_isnt_someone_listening() {
    let lists = [list("sam", vec![("a", status("s1")), ("b", status("s2"))])];
    assert_eq!(songs(&listeners(Some("luke"), &lists, &[], NOW, Some("a"))), ["s2"]);
}

#[test]
fn vectors_listening() {
    let v = Vectors::of("sharing/listening.json");
    let want = json!({"pausedMs": PAUSED_MS, "graceMs": GRACE_MS, "keepMs": KEEP_MS, "client": CLIENT});
    assert_eq!(v.shared("consts"), &want);
    let now = long(v.shared("now"));
    for c in v.cases() {
        let (i, out) = (&c["in"], &c["out"]);
        match text(&c["fn"]) {
            "until" => {
                let got = until(text(&i["state"]), now, long(&i["positionMs"]), long(&i["durationMs"]));
                assert_eq!(got, long(out), "{c}");
            }
            "withDevice" => {
                let old: Option<StatusList> = (!i["list"].is_null()).then(|| read(&i["list"]));
                let status = (!i["status"].is_null()).then(|| read(&i["status"]));
                let got = old.unwrap_or_default().with_device(text(&i["device"]), status, now);
                assert_eq!(got, read(out), "{c}");
            }
            "listeners" => {
                let lists: Vec<Playlist> = c["lists"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|l| {
                        let mut l = l.clone();
                        l["id"] = json!("x");
                        serde_json::from_value(l).unwrap()
                    })
                    .collect();
                let server: Vec<NowPlaying> = serde_json::from_value(c["server"].clone()).unwrap();
                let got = listeners(c["me"].as_str(), &lists, &server, now, c["here"].as_str());
                let says: Vec<_> = got
                    .iter()
                    .map(|l| {
                        json!({
                            "user": l.user, "songId": l.song_id, "device": l.device, "deviceKind": l.device_kind,
                            "deviceId": l.device_id, "output": l.output.as_ref().map(|o| json!({"k": o.kind, "n": o.name})),
                            "playlistId": l.playlist_id, "paused": l.paused, "position": l.position,
                            "positionNow": l.position_at(now), "at": l.at, "with": l.with, "joinable": l.joinable,
                        })
                    })
                    .collect();
                assert_eq!(says.len(), out.as_array().unwrap().len(), "{}: {says:?}", c["name"]);
                for (got, want) in says.iter().zip(out.as_array().unwrap()) {
                    assert!(has(want, got) || has(got, want), "{}:\n{got}\n{want}", c["name"]);
                    // Whatever else Android says of one is only the server's own entry.
                    for k in want.as_object().unwrap().keys().filter(|k| got.get(*k).is_none()) {
                        assert!(["isApp", "song", "entry", "title"].contains(&k.as_str()), "{k} in {want}");
                    }
                }
                let cards: Vec<_> = cards(&got)
                    .iter()
                    .map(|c| {
                        let shows: Vec<_> = c.all.iter().map(|l| format!("{}: {}", l.user, l.song_id)).collect();
                        json!({"people": c.people(), "shows": shows})
                    })
                    .collect();
                assert_eq!(json!(cards), c["cards"], "{}", c["name"]);
            }
            f => panic!("{f}?"),
        }
    }
}

#[test]
fn vectors_status_lists() {
    for c in Vectors::of("notes/listening.json").cases() {
        match text(&c["fn"]) {
            "encode" => {
                let means: StatusList = read(&c["means"]);
                assert_eq!(StatusList::from_comment(text(&c["comment"])).as_ref(), Some(&means), "{}", c["name"]);
                let ours = means.to_comment().unwrap();
                assert_eq!(StatusList::from_comment(&ours), Some(means));
                let (ours, theirs) = (ours.parse::<Json>().unwrap(), text(&c["comment"]).parse::<Json>().unwrap());
                assert!(has(&ours, &theirs) && has(&c["means"], &ours), "{ours}, not {theirs}");
            }
            "parse" => {
                let got = c["comment"].as_str().and_then(StatusList::from_comment);
                assert_eq!(got, (!c["out"].is_null()).then(|| read(&c["out"])), "{}", c["name"]);
            }
            f => panic!("{f}?"),
        }
    }
}

/// `KidRules`' own column is for whoever ports those.
#[test]
fn vectors_hidden_lists() {
    for c in Vectors::of("notes/hidden-lists.json").cases() {
        let name = text(&c["in"]);
        let ours = is_status_list(name) || synced::List::of(name).is_some() || share::rules::is_share_list(name);
        assert_eq!(ours, yes(&c["hidden"]), "{name}");
        assert_eq!(crate::names::is_hidden(name), ours, "{name}");
    }
}
