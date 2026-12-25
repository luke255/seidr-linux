//! What Android's own code gave (`docs/VECTORS.md`): each year's look, to the bit, and a year worked out from its plays.

#![allow(clippy::unwrap_used, reason = "a test: where it stops is what's wrong")]

use std::collections::HashMap;

use jiff::tz::TimeZone;
use seidr_core::palette::Argb;
use seidr_core::server::native::{Play, Track};
use seidr_core::wrapped::{making, year};
use serde_json::{Value, json};

fn file(name: &str) -> Value {
    let path = format!("{}/../../vectors/wrapped/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap()
}

/// If this fails, the code is what's wrong: a year's look must never change.
#[test]
fn every_years_look() {
    let hex = |c: Argb| format!("{:06x}", c.0 & 0xFF_FFFF);
    let all = |c: &[Argb]| c.iter().map(|c| hex(*c)).collect::<Vec<_>>().join(" ");
    let bits = |n: &[f32]| n.iter().map(|n| format!("{:08x}", n.to_bits())).collect::<Vec<_>>().join(" ");
    let cases = file("years.json");
    let cases = cases["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 300);
    for c in cases {
        let l = year::look(c["year"].as_i64().unwrap() as i32);
        let ribbon = |r: &year::Ribbon| {
            let ends = bits(&[r.a[0], r.a[1], r.b[0], r.b[1], r.width]);
            format!("{ends} {} {}", u8::from(r.tail), all(&r.colours))
        };
        let flake = |f: &year::Flake| {
            format!("{} {}", bits(&[f.x, f.y, f.size, f.turn, f.fall, f.spin]), hex(f.colour))
        };
        let mut got = json!({
            "year": l.year,
            "ground": hex(l.ground),
            "card": hex(l.card),
            "ink": hex(l.ink),
            "accents": all(&l.accents.map(year::Accent::colour)),
            "brightWords": all(&l.bright_words),
            "lettering": all(&l.lettering),
            "confetti": format!("{:?}", l.confetti).to_uppercase(),
            "wave": format!("{:?}", l.wave).to_uppercase(),
            "phase": bits(&[l.phase]),
            "pitch": bits(&[l.pitch]),
            "ribbons": l.ribbons.iter().map(ribbon).collect::<Vec<_>>(),
            "flakes": l.flakes.iter().map(flake).collect::<Vec<_>>(),
        });
        for (name, want) in c.as_object().unwrap() {
            let got = got.as_object_mut().unwrap().remove(name);
            assert_eq!(got.as_ref(), Some(want), "{} of {}", name, l.year);
        }
    }
}

fn track(v: &Value) -> Track {
    let some = |v: &Value| v.as_str().map(str::to_owned);
    let words = |v: &Value| text(v).to_owned();
    Track {
        id: words(&v["id"]),
        title: words(&v["title"]),
        artist: words(&v["artist"]),
        artists: v["artists"].as_array().unwrap().iter().map(|a| (some(&a[0]), words(&a[1]))).collect(),
        album_id: some(&v["albumId"]),
        album: words(&v["album"]),
        album_artist: words(&v["albumArtist"]),
        genres: v["genres"].as_array().unwrap().iter().map(words).collect(),
        seconds: f64::from_bits(u64::from_str_radix(text(&v["seconds"]["f64"]), 16).unwrap()),
        missing: v["missing"] == true,
    }
}

#[test]
fn a_year_from_its_plays() {
    let all = file("making.json");
    let tracks: Vec<Track> = all["tracks"].as_array().unwrap().iter().map(track).collect();
    for c in all["cases"].as_array().unwrap() {
        let (given, out) = (&c["in"], &c["out"]);
        match text(&c["fn"]) {
            "yearFor" => assert_eq!(json!(making::year_for(text(given).parse().unwrap())), *out, "{c}"),
            "bounds" => {
                let (year, zone) = (given[0].as_i64().unwrap() as i16, TimeZone::get(text(&given[1])).unwrap());
                assert_eq!(json!([making::start(year, &zone), making::end(year, &zone)]), *out, "{c}");
            }
            "make" => {
                let play = |(n, p): (usize, &Value)| Play {
                    id: n.to_string(),
                    song: text(&p[0]).to_owned(),
                    at: p[1].as_i64().unwrap(),
                };
                let plays: Vec<Play> = given["plays"].as_array().unwrap().iter().enumerate().map(play).collect();
                let known = given["tracks"].as_array().unwrap();
                let known: HashMap<_, _> =
                    tracks.iter().filter(|t| known.contains(&json!(t.id))).map(|t| (t.id.clone(), t.clone())).collect();
                let zone = TimeZone::get(text(&given["zone"])).unwrap();
                let made = making::make(2026, &plays, &known, given["allYear"] == true, &zone);
                assert_eq!(made.is_none(), out.is_null(), "{}", c["name"]);
                let Some(made) = made else { continue };
                assert_eq!(json!(made.songs), out["songs"], "{}", c["name"]);
                // The same text, not only the same JSON: the order of the keys too.
                assert_eq!(made.comment, text(&out["comment"]), "{}", c["name"]);
            }
            other => panic!("nothing here checks {other}"),
        }
    }
}
