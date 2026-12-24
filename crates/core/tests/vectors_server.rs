//! What Android's own code gave (`docs/VECTORS.md`), for lyrics from the server and the names of hidden playlists.

#![allow(clippy::unwrap_used, reason = "a test: where it stops is what's wrong")]

use seidr_core::lyrics::Lyrics;
use seidr_core::names;
use seidr_core::server::model::{PlainLyrics, Reply};
use serde_json::{Value, json};

fn cases(file: &str) -> Vec<Value> {
    let path = format!("{}/../../vectors/{file}", env!("CARGO_MANIFEST_DIR"));
    let file: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    file["cases"].as_array().unwrap().clone()
}

fn out(l: Option<Lyrics>) -> Value {
    l.map_or(
        Value::Null,
        |l| json!({"synced": l.synced, "lines": l.lines.iter().map(|l| json!([l.start, l.text])).collect::<Vec<_>>()}),
    )
}

fn set(s: &Value) -> Value {
    let lines = s["lines"].as_array().unwrap().iter();
    let line: Vec<_> = lines.map(|l| json!({"start": l[0], "value": l[1]})).collect();
    json!({"synced": s["synced"], "offset": s["offset"], "line": line})
}

#[test]
fn lyrics_as_android_reads_them() {
    let mut checked = 0;
    for case in cases("media/lyrics.json") {
        let got = match case["fn"].as_str().unwrap() {
            "from" => {
                let sets: Vec<_> = case["in"].as_array().unwrap().iter().map(set).collect();
                let reply = json!({"subsonic-response": {"status": "ok", "lyricsList": {"structuredLyrics": sets}}});
                Lyrics::pick(Reply::read(reply.to_string().as_bytes()).unwrap().lyrics_list.unwrap().structured_lyrics)
            }
            "fromPlain" => {
                let value = case["in"].as_str().map(str::to_owned);
                Lyrics::plain(Some(PlainLyrics { value, ..PlainLyrics::default() }))
            }
            // The lyrics pane's, in the player.
            "withBreaks" | "sungMs" | "at" => continue,
            other => panic!("{other}: a new kind of case"),
        };
        assert_eq!(out(got), case["out"], "{case}");
        checked += 1;
    }
    assert_eq!(checked, 11);
}

#[test]
fn hidden_playlists() {
    for case in cases("notes/hidden-lists.json") {
        assert_eq!(Value::Bool(names::is_hidden(case["in"].as_str().unwrap())), case["hidden"], "{case}");
    }
}
