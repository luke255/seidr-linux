//! What Android's own code gave (`docs/VECTORS.md`): what a kid sees, and which playlists are a Wrapped!.

#![allow(clippy::unwrap_used, reason = "a test: where it stops is what's wrong")]

use jiff::civil::Date;
use seidr_core::kids::{KidRules, KidSong, trusted};
use seidr_core::server::model::{Album, Artist, Playlist, Song};
use seidr_core::server::native::Play;
use seidr_core::smart::{self, Criteria, Field, FieldType, Given, Group, Node, Rule, Shape, Test};
use seidr_core::stock::{self, Played, Stock};
use seidr_core::wrapped::{self, Stats, Top, Wrapped};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn file(name: &str) -> Value {
    let path = format!("{}/../../vectors/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn of<T: DeserializeOwned>(v: &Value) -> T {
    serde_json::from_value(v.clone()).unwrap()
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap()
}

/// `locked` is never read from a reply, so it's put back by hand, songs in lists included.
fn lock(songs: &mut [Song], from: &Value) {
    for (s, v) in songs.iter_mut().zip(from.as_array().into_iter().flatten()) {
        s.locked = v["locked"] == true;
    }
}

fn song(v: &Value) -> Option<Song> {
    let mut s = (!v.is_null()).then(|| of::<Song>(v))?;
    lock(std::slice::from_mut(&mut s), &json!([v]));
    Some(s)
}

#[test]
fn what_a_kid_sees() {
    let all = file("library/kids.json");
    let r = KidRules::new(of(&all["lists"]));
    for c in all["cases"].as_array().unwrap() {
        let (given, out) = (&c["in"], &c["out"]);
        match text(&c["fn"]) {
            "song" => {
                assert_eq!(r.song(of(given)), song(out), "{c}");
                assert_eq!(Some(r.heard(&of(given))), song(&c["heard"]), "{c}");
                assert_eq!(r.playable(text(&given["id"])), c["playable"] == true, "{c}");
            }
            "album" => {
                let mut want = (!out.is_null()).then(|| of::<Album>(out));
                want.iter_mut().for_each(|a| lock(&mut a.song, &out["song"]));
                assert_eq!(r.album(of(given)), want, "{c}");
            }
            "artist" => assert_eq!(r.artist(of(given)), (!out.is_null()).then(|| of::<Artist>(out)), "{c}"),
            "playlist" => {
                let mut want = (!out.is_null()).then(|| of::<Playlist>(out));
                want.iter_mut().for_each(|p| lock(&mut p.entry, &out["entry"]));
                assert_eq!(r.playlist(of(given)), want, "{c}");
            }
            "artistPlayable" => assert_eq!(json!(r.artist_playable(text(given))), *out, "{c}"),
            "albumArtShows" => assert_eq!(json!(r.album_art_shows(text(given))), *out, "{c}"),
            "coverAllowed" => assert_eq!(json!(r.cover_allowed(text(given))), *out, "{c}"),
            "trusted" => {
                let (p, name, owner) = (of(&given["playlist"]), text(&given["name"]), text(&given["owner"]));
                assert_eq!(json!(trusted(&p, name, owner)), *out, "{c}");
            }
            "kidSong" => assert_eq!(KidSong::from(&of::<Song>(given)), of(out), "{c}"),
            "nothing approved" => {
                let none = KidRules::default();
                let ids: Vec<String> = of(given);
                let shown = ids.iter().filter(|id| none.song(Song { id: (*id).clone(), ..Song::default() }).is_some());
                assert_eq!(json!(shown.count()), c["songs"]);
                assert_eq!(json!(none.cover_allowed("mf-ok")), c["cover"]);
            }
            other => panic!("{other}: a new kind of case"),
        }
    }
}

fn tops(v: &[Top]) -> Value {
    v.iter().map(|t| json!({"id": t.id, "name": t.name, "artist": t.artist, "plays": t.plays})).collect()
}

fn stats(s: Option<Stats>, year: i16) -> Value {
    let Some(s) = s else { return Value::Null };
    let pages = |p: &wrapped::Page| match p {
        wrapped::Page::TopSong => "TOP_SONG".into(),
        p => format!("{p:?}").to_uppercase(),
    };
    json!({
        "from": s.from.map(|d| d.to_string()), "to": s.to.map(|d| d.to_string()), "final": s.finished,
        "minutes": s.minutes, "genres": s.genres,
        "topSongs": tops(&s.top_songs), "topArtists": tops(&s.top_artists),
        "topAlbums": tops(&s.top_albums), "topGenres": tops(&s.top_genres),
        "months": s.months.iter().map(|(m, n)| json!([format!("{year}-{m:02}"), n])).collect::<Vec<_>>(),
        "topDay": s.top_day.map(|(d, n)| json!([d.to_string(), n])),
        "pages": s.pages().iter().map(pages).collect::<Vec<_>>(),
    })
}

fn rows(v: &Value) -> Vec<Top> {
    let words = |v: &Value| v.as_str().map(str::to_owned);
    let row = |t: &Value| Top {
        id: words(&t["id"]),
        name: text(&t["name"]).into(),
        artist: words(&t["artist"]),
        plays: t["plays"].as_i64(),
    };
    v.as_array().unwrap().iter().map(row).collect()
}

#[test]
fn which_playlists_are_a_wrapped() {
    let all = file("wrapped/stats.json");
    let today: Date = text(&all["today"]).parse().unwrap();
    for c in all["cases"].as_array().unwrap() {
        let (given, out) = (&c["in"], &c["out"]);
        match text(&c["fn"]) {
            "read" => {
                let got = wrapped::read(&of(given), today).map(|w| json!({"year": w.year, "name": w.playlist.name}));
                assert_eq!(got.unwrap_or_default(), *out, "{c}");
            }
            "displayName" => assert_eq!(wrapped::display_name(text(given)), text(out), "{c}"),
            "stats" => assert_eq!(stats(wrapped::stats(given.as_str(), 2026), 2026), *out, "{c}"),
            "size" => {
                let size: usize = text(&c["name"]).split(' ').next().unwrap().parse().unwrap();
                let around = text(&c["comment"]);
                let comment = around.replace('…', &"x".repeat(size - (around.chars().count() - 1)));
                assert_eq!(comment.len(), size);
                assert_eq!(json!(wrapped::stats(Some(&comment), 2026).is_some()), c["read"], "{size}");
            }
            "extras" => {
                let mut got: Vec<_> =
                    wrapped::extras(&of::<Vec<_>>(&given["lists"]), text(&given["user"])).into_iter().collect();
                got.sort();
                let mut want: Vec<String> = of(out);
                want.sort();
                assert_eq!(got, want, "{c}");
            }
            "isCurrent" => {
                let year = i16::try_from(given[0].as_i64().unwrap()).unwrap();
                assert_eq!(json!(wrapped::is_current(year, text(&given[1]).parse().unwrap())), *out, "{c}");
            }
            "statsFor" => {
                let year = Wrapped { year: 2026, playlist: Playlist::default(), stats: given_stats(given) };
                let kid = text(&c["name"]).starts_with("a kid's").then(|| {
                    KidRules::new(of(&json!({
                        "approved": [{"id": "s1", "albumId": "al", "artistIds": ["a"]}],
                        "titles": [{"id": "s2", "albumId": "al2", "artistIds": ["a2"]}],
                    })))
                });
                let songs = c.get("songs").map(of::<Vec<[String; 3]>>).unwrap_or_default();
                let songs: Vec<_> = songs
                    .into_iter()
                    .map(|[id, title, artist]| Song { id, title, artist: Some(artist), ..Song::default() })
                    .collect();
                assert_eq!(stats(Some(year.stats_for(&songs, kid.as_ref())), 2026), *out, "{c}");
            }
            other => panic!("{other}: a new kind of case"),
        }
    }
}

fn given_stats(v: &Value) -> Stats {
    Stats {
        from: None,
        to: None,
        finished: true,
        minutes: None,
        genres: None,
        top_songs: rows(&v["topSongs"]),
        top_artists: rows(&v["topArtists"]),
        top_albums: rows(&v["topAlbums"]),
        top_genres: rows(&v["topGenres"]),
        months: vec![],
        top_day: None,
    }
}

fn played(v: &Value) -> Played {
    Played { song: text(&v[0]).into(), plays: v[1].as_u64().unwrap(), last: v[2].as_i64() }
}

// SMT-065, SMT-068 to SMT-070
#[test]
fn what_goes_in_the_built_in_playlists() {
    let all = file("library/stock.json");
    let now = all["now"].as_i64().unwrap();
    let lists: Vec<_> =
        all["lists"].as_array().unwrap().iter().map(|l| (text(&l["key"]), text(&l["sourceId"]))).collect();
    assert_eq!(lists, Stock::ALL.map(|s| (s.key(), s.source_id())));
    assert_eq!(all["consts"], json!({"size": stock::SIZE, "hotMs": stock::HOT_MS, "restMs": stock::REST_MS}));
    for c in all["cases"].as_array().unwrap() {
        let (given, out) = (&c["in"], &c["out"]);
        let which = || Stock::of(text(&given["list"])).unwrap();
        match text(&c["fn"]) {
            "fits" => assert_eq!(json!(which().fits(&played(&given["song"]), now)), *out, "{c}"),
            "rank" => {
                let mut songs: Vec<_> = given.as_array().unwrap().iter().map(played).collect();
                stock::rank(&mut songs);
                assert_eq!(json!(songs.iter().map(|p| &p.song).collect::<Vec<_>>()), *out, "{c}");
            }
            "settled" => {
                let plays = given["plays"].as_array().unwrap().iter();
                let found: Vec<_> = plays.map(|n| played(&json!(["x", n, null]))).collect();
                assert_eq!(json!(which().settled(&found, given["lowest"].as_u64().unwrap())), *out, "{c}");
            }
            "hot" => {
                let log = given.as_array().unwrap().iter();
                let log: Vec<_> = log
                    .map(|p| Play { id: String::new(), song: text(&p[0]).into(), at: p[1].as_i64().unwrap() })
                    .collect();
                let hot: Vec<_> = stock::hot(&log, now).iter().map(|p| json!([p.song, p.plays, p.last])).collect();
                assert_eq!(json!(hot), *out, "{c}");
            }
            other => panic!("{other}: a new kind of case"),
        }
    }
}

fn given(v: &Given) -> Value {
    match v {
        Given::Text(text) => json!({ "is": "Text", "text": text }),
        Given::Number(n) => json!({ "is": "Number", "n": format!("{:016x}", n.to_bits()) }),
        Given::Date(d) => json!({ "is": "Date", "date": d.to_string() }),
        Given::Days(n) => json!({ "is": "Days", "days": n }),
        Given::Bool(yes) => json!({ "is": "Bool", "yes": yes }),
        Given::Playlist(id) => json!({ "is": "PlaylistRef", "id": id }),
        Given::Range(a, b) => json!({ "is": "Range", "from": given(a), "to": given(b) }),
    }
}

/// The vectors have a number's bits beside how it looks.
fn bits(v: &Value) -> Value {
    match v {
        Value::Object(o) if o.contains_key("f64") => o["f64"].clone(),
        Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), bits(v))).collect(),
        _ => v.clone(),
    }
}

fn parsed(v: &Value) -> Value {
    serde_json::from_str(text(v)).unwrap()
}

fn rule(v: &Value) -> Rule {
    let root = Criteria::parse(json!({ "all": [v] }).as_object().unwrap()).unwrap().root;
    root.rules()[0].clone()
}

fn path(v: &Value) -> Vec<usize> {
    of(v)
}

fn node(root: &Group, path: &[usize]) -> Value {
    let Some((last, parent)) = path.split_last() else { return Node::Group(root.clone()).write() };
    root.group(parent).and_then(|g| g.items.get(*last)).map_or(Value::Null, Node::write)
}

#[test]
fn smart_rules() {
    let all = file("library/smart-rules.json");
    for (f, v) in Field::ALL.iter().zip(all["fields"].as_array().unwrap()) {
        let kind = match f.kind() {
            FieldType::Text => "TEXT",
            FieldType::Number => "NUMBER",
            FieldType::Date => "DATE",
            FieldType::Bool => "BOOL",
            FieldType::Playlist => "PLAYLIST",
        };
        let tests: Vec<_> = f.tests().map(Test::key).collect();
        assert_eq!(json!({ "key": f.key(), "type": kind, "ops": tests, "sortable": f.sortable() }), *v);
    }
    assert_eq!(Field::ALL.len(), all["fields"].as_array().unwrap().len());
    let shapes = Test::ALL.iter().map(|t| {
        let shape = match t.shape() {
            Shape::One => "ONE",
            Shape::Range => "RANGE",
            Shape::Days => "DAYS",
            Shape::Nothing => "NONE",
        };
        json!({ "key": t.key(), "shape": shape })
    });
    assert_eq!(json!(shapes.collect::<Vec<_>>()), all["ops"]);
    let tree = Criteria::parse(all["tree"].as_object().unwrap()).unwrap().root;
    for c in all["cases"].as_array().unwrap() {
        match text(&c["fn"]) {
            "parse" => {
                let got = Criteria::parse(parsed(&c["json"]).as_object().unwrap());
                let Some(got) = got else {
                    assert!(c["back"].is_null(), "{c}");
                    continue;
                };
                assert_eq!(Value::Object(got.write()), parsed(&c["back"]), "{c}");
                let extra: Vec<_> = got.extra.keys().collect();
                assert_eq!(
                    json!([got.root.any, got.sort, got.limit, extra, got.root.count()]),
                    json!([c["any"], c["sort"], c["limit"], c["extra"], c["ruleCount"]]),
                    "{c}"
                );
                let problem = match got.problem(None) {
                    Some(smart::Problem::EmptyGroup) => json!("EMPTY_GROUP"),
                    Some(smart::Problem::BadLimit) => json!("BAD_LIMIT"),
                    Some(smart::Problem::BadPercent) => json!("BAD_PERCENT"),
                    Some(smart::Problem::Senseless(_)) => panic!("{c}"),
                    None => Value::Null,
                };
                assert_eq!(problem, c["problem"], "{c}");
                for row in c["rows"].as_array().unwrap().iter().filter(|r| r["is"] == "rule") {
                    let at = path(&row["path"]);
                    let (last, parent) = at.split_last().unwrap();
                    let Node::Rule(rule) = &got.root.group(parent).unwrap().items[*last] else { panic!("{c}") };
                    let read = rule.read();
                    assert_eq!(read.is_some(), row["understood"] == true, "{row}");
                    if let Some((field, test, value)) = read {
                        assert_eq!((field.key(), test.key()), (text(&row["field"]), text(&row["op"])));
                        assert_eq!(given(&value), bits(&row["value"]), "{row}");
                    }
                }
            }
            "value" => {
                // What only Java takes for a number.
                if ["\"5d\"", "\"0x10p0\""].contains(&text(&c["json"])) {
                    continue;
                }
                let (field, test) = (Field::of(text(&c["field"])).unwrap(), Test::of(text(&c["op"])).unwrap());
                let got = Given::read(field.kind(), test, &parsed(&c["json"]));
                assert_eq!(got.as_ref().map_or(Value::Null, given), bits(&c["out"]), "{c}");
                if let Some(got) = got {
                    assert_eq!(got.write(), parsed(&c["written"]), "{c}");
                }
            }
            "sortKeys" => {
                let mut rules = json!({ "all": [], "sort": c["sort"] });
                if !c["order"].is_null() {
                    rules["order"] = c["order"].clone();
                }
                let mut got = Criteria::parse(rules.as_object().unwrap()).unwrap();
                let keys = got.sort_keys();
                let said: Vec<_> =
                    keys.iter().map(|k| json!({ "field": k.field, "descending": k.descending })).collect();
                assert_eq!(json!(said), c["out"], "{c}");
                got.set_sort(&keys);
                assert_eq!(Value::Object(got.write()), parsed(&c["written"]), "{c}");
            }
            "default" => {
                let given = &c["in"];
                let (field, test) = (Field::of(text(&given["field"])).unwrap(), Test::of(text(&given["op"])).unwrap());
                let got = Rule::starting(field, test, text(&given["today"]).parse().unwrap());
                assert_eq!(Node::Rule(got).write(), parsed(&c["out"]), "{c}");
            }
            "changeOp" => {
                let (from, test) = (rule(&parsed(&c["in"]["rule"])), Test::of(text(&c["in"]["op"])).unwrap());
                assert_eq!(
                    Node::Rule(from.with_test(test, "2024-02-29".parse().unwrap())).write(),
                    parsed(&c["out"]),
                    "{c}"
                );
            }
            "edit" => {
                let (at, x) = (path(&c["path"]), Node::Rule(rule(&json!({ "is": { "title": "x" } }))));
                assert_eq!(node(&tree, &at), c["at"], "{c}");
                let after = |f: &dyn Fn(&mut Group)| {
                    let mut root = tree.clone();
                    f(&mut root);
                    Node::Group(root).write()
                };
                assert_eq!(after(&|g| g.replace(&at, x.clone())), c["replace"], "{c}");
                assert_eq!(after(&|g| g.remove(&at)), c["remove"], "{c}");
                assert_eq!(after(&|g| g.append(&at, x.clone())), c["append"], "{c}");
            }
            other => panic!("{other}"),
        }
    }
}
