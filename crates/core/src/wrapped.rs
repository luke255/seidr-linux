//! Wrapped! playlists: a year's top songs, best first, made by Seiðr or some outside tool, and named
//! `Seidr: Wrapped! 2026 (user)` with the numbers as JSON in the comment.
//!
//! The name alone does nothing. Only a playlist owned by the user it names, for a year that has begun, with stats that
//! read, is a Wrapped!; anything else stays an ordinary playlist, so nothing's ever hidden or locked by mistake. In the
//! stats each field stands alone: a bad one is dropped, and its page with it.

pub mod making;
pub mod scene;
pub mod year;

use std::collections::{BTreeMap, HashMap, HashSet};

use jiff::civil::Date;
use serde_json::{Map, Value};

use crate::kids::KidRules;
use crate::server::model::{Playlist, Song};
use crate::server::same_user;

const VERSION: i64 = 1;
/// The stats' `by` when Seiðr made them.
pub const BY: &str = "seidr";
/// Rows in a top list.
pub const TOP: usize = 5;
/// In UTF-16's units, as Android counts.
const MAX_COMMENT: usize = 64 * 1024;
const MAX_TEXT: usize = 200;
const MAX_COUNT: f64 = 1_000_000_000.0;
/// The comment of one Seiðr is still making.
pub const UNFINISHED: &str = r#"{"by":"seidr"}"#;

/// One line of a top list. `plays` is None when the stats don't say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Top {
    pub id: Option<String>,
    pub name: String,
    pub artist: Option<String>,
    pub plays: Option<i64>,
}

/// A year in numbers. Anything missing or unreadable is None or empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stats {
    pub from: Option<Date>,
    pub to: Option<Date>,
    pub finished: bool,
    pub minutes: Option<i64>,
    pub genres: Option<i64>,
    pub top_songs: Vec<Top>,
    pub top_artists: Vec<Top>,
    pub top_albums: Vec<Top>,
    pub top_genres: Vec<Top>,
    /// Minutes listened by month (1 to 12), over the months the stats cover; empty unless two or more have any.
    pub months: Vec<(i8, i64)>,
    pub top_day: Option<(Date, i64)>,
}

/// One of the user's own years: its playlist, with the name shown here, and its stats.
#[derive(Clone, Debug, PartialEq)]
pub struct Wrapped {
    pub year: i16,
    pub playlist: Playlist,
    pub stats: Stats,
}

/// The story's pages, in order. One without its numbers is left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    Intro,
    Minutes,
    Months,
    Genres,
    Artists,
    Album,
    Songs,
    TopSong,
    Summary,
}

/// What the app calls `year`'s. Not translated: it's the feature's name.
pub fn title(year: i16) -> String {
    format!("Wrapped! {year}")
}

pub fn name_for(year: i16, user: &str) -> String {
    format!("Seidr: Wrapped! {year} ({user})")
}

/// The year and the user in the name, if it's one of these.
fn parts(name: &str) -> Option<(i16, &str)> {
    let (year, user) = name.trim().strip_prefix("Seidr: Wrapped! ")?.split_at_checked(4)?;
    let user = user.strip_prefix(" (")?.strip_suffix(')')?;
    let ok = year.bytes().all(|b| b.is_ascii_digit()) && !user.is_empty() && !user.contains(['\n', '\r']);
    ok.then(|| year.parse().ok()).flatten().map(|year| (year, user))
}

/// `name` as shown.
pub fn display_name(name: &str) -> String {
    parts(name).map_or_else(|| name.to_owned(), |(year, _)| title(year))
}

/// `p` as a Wrapped!, or None if it isn't one.
pub fn read(p: &Playlist, today: Date) -> Option<Wrapped> {
    let (year, user) = parts(&p.name)?;
    if year < 1900 || year > today.year() || !p.owned_by(user) {
        return None;
    }
    let stats = stats(p.comment.as_deref(), year)?;
    Some(Wrapped { year, playlist: Playlist { name: title(year), ..p.clone() }, stats })
}

/// The year `p` is named for, if it's named as `user`'s own; its stats needn't read.
pub fn year_of(p: &Playlist, user: &str) -> Option<i16> {
    parts(&p.name).filter(|(_, named)| p.owned_by(user) && same_user(named, user)).map(|(year, _)| year)
}

/// Seiðr made it, not a script: named as one, and its comment says so.
pub fn is_ours(p: &Playlist) -> bool {
    let by = || parsed(p.comment.as_deref()).is_some_and(|o| text(o.get("by")).as_deref() == Some(BY));
    parts(&p.name).is_some() && by()
}

pub fn is_unfinished(p: &Playlist) -> bool {
    let started = |o: Map<String, Value>| o.get("wrapped").is_some_and(|w| !w.is_null());
    is_ours(p) && !parsed(p.comment.as_deref()).is_some_and(started)
}

/// `user`'s that Seiðr made and shouldn't show: unfinished ones, any for a year a script has done, and all but the first
/// of several (two devices may each have made one). Never a script's.
pub fn extras(list: &[Playlist], user: &str) -> HashSet<String> {
    let mut years: BTreeMap<i16, Vec<&Playlist>> = BTreeMap::new();
    for p in list {
        if let Some(year) = year_of(p, user) {
            years.entry(year).or_default().push(p);
        }
    }
    let mut out = HashSet::new();
    for (year, all) in years {
        let (ours, theirs): (Vec<_>, Vec<_>) = all.into_iter().partition(|p| is_ours(p));
        let (unfinished, done): (Vec<_>, Vec<_>) = ours.into_iter().partition(|p| is_unfinished(p));
        let theirs = theirs.iter().any(|p| stats(p.comment.as_deref(), year).is_some());
        let first = done.iter().min_by_key(|p| (p.created.as_deref().unwrap_or_default(), &p.id));
        let keep = first.filter(|_| !theirs).map(|p| p.id.clone());
        let extra = unfinished.iter().chain(done.iter().filter(|p| Some(&p.id) != keep.as_ref()));
        out.extend(extra.map(|p| p.id.clone()));
    }
    out
}

/// Current until the end of the January after; then it's only in the folder of them all.
pub fn is_current(year: i16, today: Date) -> bool {
    (today.year(), today.month()) <= (year + 1, 1)
}

/// The folder's id, which no playlist on the server has.
pub const FOLDER: &str = "wrapped";
/// Like the feature's name, not translated.
pub const FOLDER_NAME: &str = "Wrapped";

/// The folder all of them are in. Only Seiðr's: on the server a playlist in a folder is named with its path, and these are
/// known by their names. Its `song_count` is how many are in it. `list`: the user's own; None if there are none.
pub fn folder(list: &[Wrapped]) -> Option<Playlist> {
    let first = list.first()?;
    Some(Playlist {
        id: FOLDER.into(),
        name: FOLDER_NAME.into(),
        owner: first.playlist.owner.clone(),
        readonly: true,
        song_count: u32::try_from(list.len()).unwrap_or(u32::MAX),
        changed: list.iter().filter_map(|w| w.playlist.changed.clone()).max(),
        ..Playlist::default()
    })
}

/// `last` played, with the folder as recent as the latest of `list`.
pub fn last_played(mut last: HashMap<String, i64>, list: &[Wrapped]) -> HashMap<String, i64> {
    if let Some(at) = list.iter().filter_map(|w| last.get(&w.playlist.id).copied()).max() {
        last.insert(FOLDER.into(), at);
    }
    last
}

fn parsed(comment: Option<&str>) -> Option<Map<String, Value>> {
    let comment = comment?.trim();
    let small = comment.len() <= MAX_COMMENT || comment.encode_utf16().count() <= MAX_COMMENT;
    if !small || !comment.starts_with('{') {
        return None;
    }
    if let Ok(Value::Object(o)) = serde_json::from_str(comment) { Some(o) } else { None }
}

/// The comment's stats, or None if there's nothing in it to show.
pub fn stats(comment: Option<&str>, year: i16) -> Option<Stats> {
    let o = parsed(comment)?;
    if count(o.get("wrapped")) != Some(VERSION) {
        return None;
    }
    let (mut from, mut to) = (date(o.get("from"), year), date(o.get("to"), year));
    if from.zip(to).is_some_and(|(from, to)| to < from) {
        (from, to) = (None, None);
    }
    let some = |name: &str| count(o.get(name)).filter(|n| *n > 0);
    let top_day = o
        .get("topDay")
        .and_then(Value::as_object)
        .and_then(|d| date(d.get("date"), year).zip(count(d.get("minutes")).filter(|m| (1..=24 * 60).contains(m))));
    let s = Stats {
        from,
        to,
        // One sent as text still counts.
        finished: match o.get("final") {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => !s.eq_ignore_ascii_case("false"),
            _ => true,
        },
        minutes: some("minutes"),
        genres: some("genres"),
        top_songs: top(o.get("topSongs"), "title"),
        top_artists: top(o.get("topArtists"), "name"),
        top_albums: top(o.get("topAlbums"), "name"),
        top_genres: top(o.get("topGenres"), "name"),
        months: months(o.get("months"), from, to),
        top_day,
    };
    s.pages().iter().any(|p| !matches!(p, Page::Intro | Page::Summary)).then_some(s)
}

impl Wrapped {
    /// The stats for the playlist's `songs` and, signed in as a kid, their rules: only what's approved is named. With no
    /// top songs given, they're the playlist's first, since it's in order.
    pub fn stats_for(&self, songs: &[Song], kid: Option<&KidRules>) -> Stats {
        let mut s = self.stats.clone();
        if s.top_songs.is_empty() {
            let artist = |s: &Song| Some(s.artist_line().to_owned()).filter(|a| !a.is_empty());
            let row = |s: &Song| Top { id: Some(s.id.clone()), name: s.title.clone(), artist: artist(s), plays: None };
            s.top_songs = songs.iter().take(TOP).map(row).collect();
        }
        if let Some(kid) = kid {
            s.top_songs.retain(|t| t.id.as_deref().is_some_and(|id| kid.playable(id)));
            s.top_artists.retain(|t| t.id.as_deref().is_some_and(|id| kid.artist_playable(id)));
            s.top_albums.retain(|t| t.id.as_deref().is_some_and(|id| kid.album_shows(id)));
        }
        s
    }
}

impl Stats {
    pub fn pages(&self) -> Vec<Page> {
        [
            (Page::Intro, true),
            (Page::Minutes, self.minutes.is_some()),
            (Page::Months, !self.months.is_empty() || self.top_day.is_some()),
            (Page::Genres, !self.top_genres.is_empty()),
            (Page::Artists, !self.top_artists.is_empty()),
            (Page::Album, !self.top_albums.is_empty()),
            // The countdown to number one; alone, number one is enough.
            (Page::Songs, self.top_songs.len() > 1),
            (Page::TopSong, !self.top_songs.is_empty()),
            (Page::Summary, true),
        ]
        .into_iter()
        .filter_map(|(page, has)| has.then_some(page))
        .collect()
    }
}

/// Twelve numbers, cut to the months the stats cover.
fn months(v: Option<&Value>, from: Option<Date>, to: Option<Date>) -> Vec<(i8, i64)> {
    let all: Option<Vec<i64>> =
        v.and_then(Value::as_array).filter(|a| a.len() == 12).and_then(|a| a.iter().map(|n| count(Some(n))).collect());
    let shown = from.map_or(1, Date::month)..=to.map_or(12, Date::month);
    let cut: Vec<_> = (1..).zip(all.unwrap_or_default()).filter(|(m, _)| shown.contains(m)).collect();
    if cut.iter().filter(|(_, n)| *n > 0).count() >= 2 { cut } else { vec![] }
}

fn top(v: Option<&Value>, name: &str) -> Vec<Top> {
    let row = |e: &Value| {
        let o = e.as_object()?;
        let plays = count(o.get("plays")).filter(|n| *n > 0);
        Some(Top { id: text(o.get("id")), name: text(o.get(name))?, artist: text(o.get("artist")), plays })
    };
    v.and_then(Value::as_array).into_iter().flatten().filter_map(row).take(TOP).collect()
}

fn text(v: Option<&Value>) -> Option<String> {
    let s = match v? {
        Value::String(s) => s.clone(),
        v @ (Value::Number(_) | Value::Bool(_)) => v.to_string(),
        _ => return None,
    };
    let mut clean = String::with_capacity(s.len().min(MAX_TEXT));
    for c in s.chars() {
        if !c.is_ascii_control() {
            clean.push(c);
        } else if !clean.ends_with('\0') {
            // A run of them is one space.
            clean.push('\0');
        }
    }
    let clean = clean.replace('\0', " ");
    let mut units = 0;
    let short: String = clean
        .trim()
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= MAX_TEXT
        })
        .collect();
    Some(short).filter(|s| !s.is_empty())
}

/// A whole number, zero or more. One sent as text or with decimals still counts.
fn count(v: Option<&Value>) -> Option<i64> {
    let n: f64 = match v? {
        Value::Number(n) => n.as_f64()?,
        // Java, which every other Seiðr reads these with, lets a number end in a letter for its type.
        Value::String(s) => {
            let s = s.trim();
            s.strip_suffix(['d', 'D', 'f', 'F']).unwrap_or(s).parse().ok()?
        }
        _ => return None,
    };
    (0.0..=MAX_COUNT).contains(&n).then_some(n as i64)
}

/// `2026-05-31`, in `year`.
fn date(v: Option<&Value>, year: i16) -> Option<Date> {
    let s = text(v)?;
    let written = s.len() == 10
        && s.bytes().enumerate().all(|(n, b)| if n == 4 || n == 7 { b == b'-' } else { b.is_ascii_digit() });
    s.parse::<Date>().ok().filter(|d| written && d.year() == year)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn year(year: i16) -> Wrapped {
        let playlist = Playlist { id: format!("w{year}"), owner: Some("alice".into()), ..Playlist::default() };
        let stats = stats(Some(r#"{"wrapped":1,"minutes":5}"#), year).unwrap();
        Wrapped { year, playlist, stats }
    }

    #[test]
    fn the_folder_of_every_year() {
        assert_eq!(folder(&[]), None);
        let all = [year(2026), year(2025)];
        let made = folder(&all).unwrap();
        assert_eq!(
            (made.id.as_str(), made.name.as_str(), made.song_count, made.readonly),
            (FOLDER, FOLDER_NAME, 2, true)
        );
        let last = last_played(HashMap::from([("w2025".into(), 7), ("w2026".into(), 5), ("x".into(), 9)]), &all);
        assert_eq!((last[FOLDER], last["x"], last.len()), (7, 9, 4));
        assert!(last_played(HashMap::new(), &all).is_empty());
    }
}
