//! Works out a year's Wrapped! from the server's log of plays (`WrappedMaking` on Android), as `docs/wrapped-playlists.md`
//! there has it. It covers 1 January to 30 November, like a script's would, so it's made once and never changes.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::Hash;

use jiff::Timestamp;
use jiff::civil::{Date, date};
use jiff::tz::TimeZone;
use serde_json::{Map, Value, json};

use super::{BY, TOP, UNFINISHED, VERSION, name_for};
use crate::server::native::{Play, Track};
use crate::stock::{Played, rank};

/// Songs in the playlist.
pub const SONGS: usize = 100;
/// Fewer plays than this isn't a year worth telling.
pub const LEAST_PLAYS: usize = 25;
const DAY: i64 = 24 * 60;
/// Names that stand for no artist in particular.
const NOBODY: [&str; 2] = ["[Unknown Artist]", "Various Artists"];

/// What to put in the playlist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Made {
    pub songs: Vec<String>,
    pub comment: String,
}

/// The year to make one for `today`, or None out of season (2 December to the end of January, while it's current).
pub fn year_for(today: Date) -> Option<i16> {
    match (today.month(), today.day()) {
        (12, 2..) => Some(today.year()),
        (1, _) => Some(today.year() - 1),
        _ => None,
    }
}

/// What the playlist is made with: private, and marked as unfinished until its songs are in it.
pub fn unfinished(year: i16, user: &str) -> Map<String, Value> {
    let fields = [("name", json!(name_for(year, user))), ("comment", json!(UNFINISHED)), ("public", json!(false))];
    fields.map(|(k, v)| (k.to_owned(), v)).into_iter().collect()
}

pub fn start(year: i16, zone: &TimeZone) -> i64 {
    midnight(date(year, 1, 1), zone)
}

/// The first moment that's too late to count.
pub fn end(year: i16, zone: &TimeZone) -> i64 {
    midnight(date(year, 12, 1), zone)
}

/// Where a zone skips midnight, the first moment after it.
fn midnight(day: Date, zone: &TimeZone) -> i64 {
    zone.to_ambiguous_timestamp(day.at(0, 0, 0, 0)).compatible().map_or(i64::MAX, Timestamp::as_millisecond)
}

/// `plays` as a Wrapped!, or None when there's too little to tell. `all_year`: the log goes back before the year;
/// otherwise it starts with their first ever play. Plays of songs the server has forgotten (not in `tracks`) can't be
/// counted.
pub fn make(
    year: i16,
    plays: &[Play],
    tracks: &HashMap<String, Track>,
    all_year: bool,
    zone: &TimeZone,
) -> Option<Made> {
    let within = start(year, zone)..end(year, zone);
    let plays: Vec<&Play> = plays.iter().filter(|p| within.contains(&p.at)).collect();
    let counted: Vec<(Date, &Track)> = plays
        .iter()
        .filter_map(|p| Some((zone.to_datetime(Timestamp::from_millisecond(p.at).ok()?).date(), tracks.get(&p.song)?)))
        .collect();
    if counted.len() < LEAST_PLAYS {
        return None;
    }

    let mut heard = HashMap::<&str, (u64, i64)>::new();
    for p in plays.iter().filter(|p| tracks.get(&p.song).is_some_and(|t| !t.missing)) {
        let (n, last) = heard.entry(&p.song).or_insert((0, p.at));
        (*n, *last) = (*n + 1, p.at.max(*last));
    }
    let played = heard.into_iter().map(|(song, (plays, last))| Played { song: song.into(), plays, last: Some(last) });
    let mut songs: Vec<Played> = played.collect();
    rank(&mut songs);
    songs.truncate(SONGS);
    if songs.len() < TOP {
        return None;
    }

    let genres = top(&counted, |t| t.genres.iter().collect(), |g| (*g).clone());
    let artists = top(
        &counted,
        |t| t.artists.iter().filter(|(_, name)| !NOBODY.contains(&name.as_str())).collect(),
        // As Kotlin writes a pair: what's in it decides between equals, and every device must agree.
        |(id, name)| format!("({}, {name})", id.as_deref().unwrap_or("null")),
    );
    let albums = top(&counted, |t| t.album_id.iter().collect(), |id| (*id).clone());

    let mut days = BTreeMap::<Date, Vec<&Track>>::new();
    let mut months: [Vec<&Track>; 12] = Default::default();
    for (day, t) in &counted {
        days.entry(*day).or_default().push(t);
        months[day.month() as usize - 1].push(t);
    }
    // The first of the longest.
    let longest = days.iter().map(|(day, all)| (*day, minutes(all))).reduce(|a, b| if b.1 > a.1 { b } else { a })?;
    let first = if all_year { date(year, 1, 1) } else { *days.keys().next()? };

    let song = |s: &Played| {
        let t = &tracks[&s.song];
        json!({"id": t.id, "title": t.title, "artist": t.artist, "plays": s.plays})
    };
    let artist = |((id, name), _, n): &(&(Option<String>, String), &Track, u64)| match id {
        Some(id) => json!({"id": id, "name": name, "plays": n}),
        None => json!({"name": name, "plays": n}),
    };
    let everything: Vec<&Track> = counted.iter().map(|(_, t)| *t).collect();
    let stats = json!({
        "wrapped": VERSION,
        "by": BY,
        "from": first.to_string(),
        "to": date(year, 11, 30).to_string(),
        "final": true,
        "minutes": minutes(&everything),
        "genres": genres.len(),
        "topSongs": songs.iter().take(TOP).map(song).collect::<Vec<_>>(),
        "topArtists": artists.iter().take(TOP).map(artist).collect::<Vec<_>>(),
        "topAlbums": albums.iter().take(TOP).map(|(id, t, n)| {
            json!({"id": id, "name": t.album, "artist": t.album_artist, "plays": n})
        }).collect::<Vec<_>>(),
        "topGenres": genres.iter().take(TOP).map(|(g, _, n)| json!({"name": g, "plays": n})).collect::<Vec<_>>(),
        "months": months.iter().map(|all| minutes(all)).collect::<Vec<_>>(),
        // Songs skipped count in full, so a day can come to more than there is in one, which no Seiðr would show.
        "topDay": {"date": longest.0.to_string(), "minutes": longest.1.min(DAY)},
    });
    Some(Made { songs: songs.into_iter().map(|s| s.song).collect(), comment: stats.to_string() })
}

/// The most played of whatever `of` says a song has: its key, the first song with it, and the plays. Between equals the
/// first in the alphabet of `name`, so every device says the same.
fn top<'a, K: Hash + Eq + Copy>(
    counted: &[(Date, &'a Track)],
    of: impl Fn(&'a Track) -> Vec<K>,
    name: impl Fn(&K) -> String,
) -> Vec<(K, &'a Track, u64)> {
    let mut found: HashMap<K, (&Track, u64)> = HashMap::new();
    for (_, t) in counted {
        for key in of(t).into_iter().collect::<HashSet<_>>() {
            found.entry(key).or_insert((*t, 0)).1 += 1;
        }
    }
    // By UTF-16's units, as Kotlin compares text.
    let units = |k: &K| name(k).encode_utf16().collect::<Vec<_>>();
    let mut out: Vec<_> = found.into_iter().map(|(k, (t, n))| (units(&k), (k, t, n))).collect();
    out.sort_by(|(a, (.., n)), (b, (.., m))| m.cmp(n).then_with(|| a.cmp(b)));
    out.into_iter().map(|(_, one)| one).collect()
}

/// Every play its song's whole length, rounded once.
fn minutes(all: &[&Track]) -> i64 {
    (all.iter().map(|t| t.seconds).sum::<f64>() / 60.0).round() as i64
}
