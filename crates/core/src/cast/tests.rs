//! `CastTest` and `CastRelayTest`, ported (by the same names), and `vectors/media/cast-*.json`.

use super::protocol::{self, App, Item};
use super::queue::{self, Plan};
use super::relay::{self, Head, Request, Target};
use super::wire::{CastMessage, Deframer, WireError};
use crate::connect::json::Value;
use crate::connect::proof::*;
use crate::connect::text::hex;

fn message(source: &str, destination: &str, namespace: &str, payload: Option<&str>) -> CastMessage {
    CastMessage {
        source: source.into(),
        destination: destination.into(),
        namespace: namespace.into(),
        payload: payload.map(Into::into),
    }
}

#[test]
fn wire_round_trips() {
    let payload = format!(r#"{{"type":"LOAD","x":"é{}"}}"#, "y".repeat(300));
    let m = message("sender-0", "receiver-0", protocol::MEDIA, Some(&payload));
    let framed = m.frame().unwrap();
    let (len, body) = framed.split_first_chunk().unwrap();
    assert_eq!(u32::from_be_bytes(*len) as usize, body.len());
    assert_eq!(CastMessage::decode(body), Ok(m));
}

#[test]
fn wire_matches_protobuf() {
    // protoc --encode=CastMessage: version 0, "a", "b", "c", STRING, "{}".
    let expected = b"\x08\x00\x12\x01a\x1a\x01b\x22\x01c\x28\x00\x32\x02{}";
    assert_eq!(message("a", "b", "c", Some("{}")).frame().unwrap()[4..], expected[..]);
}

#[test]
fn wire_skips_unknown_and_binary() {
    // Field 7 (payload_binary) and an unknown field 15 varint.
    let mut b = message("s", "d", "n", Some("x")).frame().unwrap().split_off(4);
    b.extend([0x3a, 0x01, 0x05, 0x78, 0x01]);
    assert_eq!(CastMessage::decode(&b).unwrap().payload.as_deref(), Some("x"));
}

#[test]
fn upcoming_stops_at_the_end_or_wraps() {
    let up = |keys: &[&str], i, all| queue::upcoming(keys, i, all, queue::AHEAD).join("");
    let keys = ["a", "b", "c", "d"];
    assert_eq!(up(&keys, 1, false), "cd");
    assert_eq!(up(&keys, 2, false), "d");
    assert_eq!(up(&keys, 2, true), "da");
    assert_eq!(up(&["a", "b"], 0, true), "b");
    assert_eq!(up(&["a"], 0, true), "");
}

fn plan(items: &[(i32, &str)], current: i32, upcoming: &[&str]) -> Option<Plan> {
    let items: Vec<_> = items.iter().map(|(i, k)| (*i, k.to_string())).collect();
    queue::plan(&items, current, upcoming)
}

#[test]
fn plan_keeps_a_matching_preload() {
    let p = plan(&[(1, "a"), (2, "b"), (3, "c")], 2, &["c", "d"]).unwrap();
    assert_eq!((p.remove, p.insert), (vec![1], vec!["d".to_string()]));
}

#[test]
fn plan_replaces_a_changed_tail() {
    let p = plan(&[(2, "b"), (3, "c"), (4, "d")], 2, &["x", "c"]).unwrap();
    assert_eq!((p.remove, p.insert.join("")), (vec![3, 4], "xc".to_string()));
}

#[test]
fn plan_nothing_when_in_step() {
    assert!(plan(&[(2, "b"), (3, "c")], 2, &["c"]).unwrap().is_empty());
}

#[test]
fn plan_needs_the_current_item() {
    assert!(plan(&[(2, "b")], 9, &["c"]).is_none());
}

fn obj(s: &str) -> Value<'_> {
    Value::parse(s).unwrap()
}

#[test]
fn parses_media_status() {
    let s =
        protocol::media_status(&obj(r#"{"type":"MEDIA_STATUS","status":[{"mediaSessionId":3,"playerState":"PLAYING",
            "currentTime":12.5,"currentItemId":7,"media":{"contentId":"song|k","duration":201.3}}],"requestId":0}"#))
        .unwrap()
        .unwrap();
    assert_eq!((s.media_session_id, s.player_state.as_str(), s.current_item_id), (3, "PLAYING", Some(7)));
    assert_eq!((s.content_id.as_deref(), s.duration_s), (Some("song|k"), Some(201.3)));
    assert!(protocol::media_status(&obj(r#"{"type":"MEDIA_STATUS","status":[]}"#)).unwrap().is_none());
}

#[test]
fn parses_receiver_status() {
    let r = protocol::receiver_status(&obj(r#"{"type":"RECEIVER_STATUS","requestId":1,"status":{"applications":[
            {"appId":"CC1AD845","sessionId":"s1","transportId":"t1","displayName":"Default Media Receiver"}],
            "volume":{"level":0.3,"muted":false,"stepInterval":0.05}}}"#))
    .unwrap()
    .unwrap();
    let app = App { app_id: "CC1AD845".into(), session_id: "s1".into(), transport_id: "t1".into() };
    assert_eq!(r.apps, [app]);
    assert_eq!((r.volume, r.step), (Some(0.3), Some(0.05)));
}

#[test]
fn parses_queue_replies() {
    assert_eq!(protocol::item_ids(&obj(r#"{"type":"QUEUE_ITEM_IDS","itemIds":[4,5]}"#)), [4, 5]);
    let items = obj(r#"{"type":"QUEUE_ITEMS","items":[{"itemId":4,"media":{"contentId":"a|1"}}]}"#);
    assert_eq!(protocol::item_keys(&items), [(4, "a|1".to_string())].into());
}

#[test]
fn queue_load_starts_the_first_item_only() {
    let item = Item {
        key: "k1".into(),
        url: "http://s/rest/stream.view?id=1".into(),
        content_type: "audio/flac".into(),
        title: "T".into(),
        artist: "A".into(),
        album: "Al".into(),
        art: None,
        duration_s: 200,
    };
    let load = protocol::queue_load(9, &[item.clone(), Item { key: "k2".into(), ..item }], false, 30.0, false);
    let load: Json = load.to_string().parse().unwrap();
    assert_eq!(load["items"][0]["autoplay"], false);
    assert_eq!(load["items"][0]["startTime"].as_f64(), Some(30.0));
    assert_eq!(load.to_string().matches("startTime").count(), 1);
}

// CastRelayTest

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

#[test]
fn routes_only_with_the_token() {
    let route = |p: &str| relay::route(&p.replace("TOKEN", TOKEN), TOKEN);
    assert_eq!(route("/TOKEN/s/abc"), Some(Target::Song("abc".into())));
    assert_eq!(route("/TOKEN/a/al-1_2?x=1"), Some(Target::Art("al-1_2".into())));
    assert_eq!(route("/TOKEN/s/a+b"), Some(Target::Song("a b".into())));
    for p in ["/wrong/s/abc", "/TOKEN/x/abc", "/TOKEN/s/", "/TOKEN/s/a/b", "/"] {
        assert_eq!(route(p), None, "{p}");
    }
    // What's made here is found again, whatever's in the id.
    let id = "a/b c+é?%";
    assert_eq!(relay::route(&relay::song_path(TOKEN, id), TOKEN), Some(Target::Song(id.into())));
    assert_eq!(relay::route(&relay::art_path(TOKEN, id), TOKEN), Some(Target::Art(id.into())));
}

#[test]
fn ranges() {
    let r = |h: &str| relay::parse_range(h, 100);
    assert_eq!(r("bytes=0-"), Some((0, 99)));
    assert_eq!(r("bytes=10-19"), Some((10, 19)));
    assert_eq!(r("bytes=50-500"), Some((50, 99)));
    assert_eq!(r("bytes=-10"), Some((90, 99)));
    assert_eq!(r("bytes=-500"), Some((0, 99)));
    for h in ["bytes=100-", "bytes=20-10", "bytes=0-1,5-6", "items=0-1"] {
        assert_eq!(r(h), None, "{h}");
    }
    assert_eq!(relay::parse_range("bytes=0-", 0), None);
}

#[test]
fn reads_the_request_head() {
    let head = Head { method: "GET".into(), path: "/t/s/1".into(), range: Some("bytes=5-".into()) };
    let asked = b"GET /t/s/1 HTTP/1.1\r\nHost: x\r\nRange: bytes=5-\r\n\r\nbody";
    assert_eq!(relay::read_head(asked), Request::Head(head));
    // Half of it says nothing yet; Android's test hangs up there.
    assert_eq!(relay::read_head(b"GARBAGE"), Request::More);
    assert_eq!(relay::read_head(b"GARBAGE\r\n\r\n"), Request::Bad);
    let long = format!("GET /{} HTTP/1.1\r\n\r\n", "a".repeat(20_000));
    assert_eq!(relay::read_head(long.as_bytes()), Request::Bad);
}

// The vectors

fn of(v: &Json) -> CastMessage {
    message(text(&v[0]), text(&v[1]), text(&v[2]), v[3].as_str())
}

#[test]
fn vectors_wire() {
    for c in Vectors::of("media/cast-wire.json").cases() {
        let out = &c["out"];
        match text(&c["fn"]) {
            "frame" => {
                let framed = of(&c["message"]).frame().unwrap();
                assert_eq!(hex(&framed), text(out));
                let mut d = Deframer::default();
                let (a, b) = framed.split_at(framed.len() / 2);
                d.feed(a);
                assert_eq!(d.next(), Ok(None));
                d.feed(b);
                assert_eq!(d.next(), Ok(Some(of(&c["back"]))));
                assert_eq!(d.next(), Ok(None));
            }
            "size" => {
                let got = message("", "", "", Some(&"x".repeat(place(&c["payload"])))).frame();
                match out.get("ok") {
                    Some(n) => assert_eq!(got.unwrap().len(), place(n)),
                    None => assert_eq!(got, Err(WireError::TooLarge)),
                }
            }
            "decode" => {
                let got = CastMessage::decode(&bytes(&c["bytes"]));
                match out.get("ok") {
                    Some(m) => assert_eq!(got, Ok(of(m)), "{}", c["name"]),
                    None => {
                        let why =
                            if text(&out["why"]).starts_with("Trunc") { WireError::Truncated } else { WireError::Bad };
                        assert_eq!(got, Err(why), "{}", c["name"]);
                    }
                }
            }
            f => panic!("{f}?"),
        }
    }
}

#[test]
fn vectors_queue() {
    for c in Vectors::of("media/cast-queue.json").cases() {
        let i = &c["in"];
        match text(&c["fn"]) {
            "upcoming" => {
                // Nothing's current: Android has -1, and a later caller here has no index to give.
                let Ok(at) = usize::try_from(long(&i["index"])) else { continue };
                let n = i.get("n").map_or(queue::AHEAD, place);
                assert_eq!(json!(queue::upcoming(&texts(&i["keys"]), at, yes(&i["repeatAll"]), n)), c["out"], "{c}");
            }
            "plan" => {
                let items: Vec<_> =
                    i["items"].as_array().unwrap().iter().map(|p| (int(&p[0]), text(&p[1]).to_string())).collect();
                let got = queue::plan(&items, int(&i["current"]), &texts(&i["upcoming"]));
                let got = got.map_or(Json::Null, |p| json!({"remove": p.remove, "insert": p.insert}));
                assert_eq!(got, c["out"], "{c}");
            }
            f => panic!("{f}?"),
        }
    }
}

fn item(v: &Json) -> Item {
    let s = |k: &str| text(&v[k]).to_string();
    Item {
        key: s("key"),
        url: s("url"),
        content_type: s("contentType"),
        title: s("title"),
        artist: s("artist"),
        album: s("album"),
        art: v["art"].as_str().map(Into::into),
        duration_s: int(&v["durationS"]),
    }
}

fn seconds(v: Option<f64>) -> Json {
    v.map_or(Json::Null, |v| json!(format!("{:016x}", v.to_bits())))
}

/// The bits it was recorded with, as [`seconds`] has them.
fn recorded(v: &Json) -> Json {
    match v {
        Json::Object(o) if o.contains_key("f64") => o["f64"].clone(),
        Json::Object(o) => Json::Object(o.iter().map(|(k, v)| (k.clone(), recorded(v))).collect()),
        v => v.clone(),
    }
}

#[test]
fn vectors_protocol() {
    let v = Vectors::of("media/cast-protocol.json");
    let (song, bare) = (item(&v.shared("items")["song"]), item(&v.shared("items")["bare"]));
    for c in v.cases() {
        let name = text(&c["name"]);
        if c["fn"] == "build" {
            let b = std::slice::from_ref(&bare);
            let got = match name {
                "item(song)" => protocol::item(&song, true, 0.0),
                "item(bare)" => protocol::item(&bare, true, 0.0),
                "item(song, autoplay false, from 61.5 s)" => protocol::item(&song, false, 61.5),
                "queueLoad(1, [song, bare], paused, from 61.5 s)" => {
                    protocol::queue_load(1, &[song.clone(), bare.clone()], false, 61.5, false)
                }
                "queueLoad(2, [bare], playing, from 0, repeat one)" => protocol::queue_load(2, b, true, 0.0, true),
                "queueInsert(3, 7, [bare])" => protocol::queue_insert(3, 7, b),
                "queueRemove(4, 7, [1, 2])" => protocol::queue_remove(4, 7, &[1, 2]),
                "queueRepeat(5, 7, one)" => protocol::queue_repeat(5, 7, true),
                "queueRepeat(5, 7, off)" => protocol::queue_repeat(5, 7, false),
                "queueJump(6, 7, item 2, 0 s)" => protocol::queue_jump(6, 7, 2, 0.0),
                "queueJump(6, 7, item 2, 9.25 s)" => protocol::queue_jump(6, 7, 2, 9.25),
                "queueItemIds(8, 7)" => protocol::queue_item_ids(8, 7),
                "queueItems(9, 7, [1])" => protocol::queue_items(9, 7, &[1]),
                "mediaCommand(PAUSE, 10, 7)" => protocol::media_command("PAUSE", 10, 7),
                "seek(11, 7, 30 s)" => protocol::seek(11, 7, 30.0),
                "setVolume(12, 0.4)" => protocol::set_volume(12, 0.4),
                "setVolume(12, 1.5)" => protocol::set_volume(12, 1.5),
                "launch(13)" => protocol::launch(13, protocol::DEFAULT_RECEIVER),
                "stop(14, app-1)" => protocol::stop(14, "app-1"),
                "type(CONNECT)" => protocol::plain("CONNECT"),
                n => panic!("{n}?"),
            };
            let got: Json = got.to_string().parse().unwrap();
            assert!(has(&got, &c["out"]) && has(&c["out"], &got), "{name}:\n{got}\n{}", c["out"]);
            continue;
        }
        let said = c["in"].to_string();
        let said = Value::parse(&said).unwrap();
        let got = match text(&c["fn"]) {
            "receiverStatus" => protocol::receiver_status(&said).map(|r| {
                r.map_or(Json::Null, |r| {
                    let apps: Vec<_> = r.apps.iter()
                        .map(|a| json!({"appId": a.app_id, "sessionId": a.session_id, "transportId": a.transport_id}))
                        .collect();
                    json!({"apps": apps, "volume": seconds(r.volume), "muted": r.muted, "step": seconds(r.step)})
                })
            }),
            "mediaStatus" => protocol::media_status(&said).map(|m| {
                m.map_or(Json::Null, |m| {
                    json!({
                        "mediaSessionId": m.media_session_id, "playerState": m.player_state, "idleReason": m.idle_reason,
                        "currentTimeS": seconds(Some(m.current_time_s)), "currentItemId": m.current_item_id,
                        "contentId": m.content_id, "durationS": seconds(m.duration_s),
                    })
                })
            }),
            "itemIds" => Ok(json!(protocol::item_ids(&said))),
            "itemKeys" => Ok(json!(protocol::item_keys(&said))),
            f => panic!("{f}?"),
        };
        match c["out"].get("ok") {
            Some(want) => assert_eq!(got.unwrap(), recorded(want), "{name}"),
            None => assert!(got.is_err(), "{name}"),
        }
    }
}
