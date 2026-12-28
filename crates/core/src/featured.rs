//! What Home features, and how that's kept: one entry for each thing among a person's synced settings (`synced`), the same on
//! Android (`FeaturedRules` there; the tests are the same cases).
//!
//! In their public list, about their own playlists: [`SEASON`] + id is the part of the year it's for ([`Season`]), and
//! [`FEATURE`] + id is when a week of being featured for everyone ends (ms). An entry only counts for a playlist its owner
//! says it of. Seiðr offers featuring to admins only; the server doesn't tell anyone else who they are, so nothing here
//! can check it.
//!
//! In their private one: [`HIDE`] + what they've hidden. That names the year, or the end of the week, so the next one shows.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashSet};
use std::fmt;

use jiff::civil::Date;

use crate::connect::json::Value;
use crate::faces;
use crate::server::model::Playlist;
use crate::synced::{self, List};
use crate::version::Version;
use crate::wrapped::{Wrapped, is_current};

pub const SEASON: &str = "season.";
pub const FEATURE: &str = "featured.";
pub const HIDE: &str = "hide.";
pub const WEEK_MS: i64 = 7 * 24 * 60 * 60_000;
/// Another device's clock may be ahead.
const SLACK_MS: i64 = 24 * 60 * 60_000;

/// Whether a synced setting is one of these.
pub fn is_one(name: &str) -> bool {
    is_public(name) || name.starts_with(HIDE)
}

/// It goes in the list others can read.
pub fn is_public(name: &str) -> bool {
    name.starts_with(SEASON) || name.starts_with(FEATURE)
}

/// The part of every year a playlist is for, both days included, each a month and a day. It may go over New Year.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Season {
    pub from: (i8, i8),
    pub to: (i8, i8),
}

impl Season {
    pub fn parse(text: &str) -> Option<Season> {
        let (from, to) = text.split_once('/')?;
        let day = |s: &str| {
            let (month, day) = s.split_once('-')?;
            let two =
                |n: &str| if n.len() == 2 && n.bytes().all(|b| b.is_ascii_digit()) { n.parse().ok() } else { None };
            let day = (two(month)?, two(day)?);
            // In a year with a 29 February.
            Date::new(2024, day.0, day.1).ok().map(|_| day)
        };
        Some(Season { from: day(from)?, to: day(to)? })
    }

    /// The year the season `today` falls in began; None out of season.
    pub fn began(self, today: Date) -> Option<i16> {
        let day = (today.month(), today.day());
        if self.from <= self.to {
            (self.from <= day && day <= self.to).then(|| today.year())
        } else if day >= self.from {
            Some(today.year())
        } else {
            (day <= self.to).then(|| today.year() - 1)
        }
    }
}

/// "11-25/12-25", as it's kept.
impl fmt::Display for Season {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{:02}-{:02}/{:02}-{:02}", self.from.0, self.from.1, self.to.0, self.to.1)
    }
}

/// What somebody says of their own playlists, by id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Says {
    pub seasons: BTreeMap<String, Season>,
    /// When each one's week ends.
    pub weeks: BTreeMap<String, i64>,
}

impl Says {
    pub fn of<'a>(entries: impl IntoIterator<Item = (&'a str, &'a Value<'static>)>) -> Says {
        let mut says = Says::default();
        for (name, value) in entries {
            if let Some(id) = name.strip_prefix(SEASON) {
                says.seasons.extend(value.as_word().and_then(Season::parse).map(|s| (id.to_owned(), s)));
            } else if let Some(id) = name.strip_prefix(FEATURE) {
                says.weeks.extend(value.as_long().map(|until| (id.to_owned(), until)));
            }
        }
        says
    }
}

/// What everyone says, by `faces::key` of their name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Said(BTreeMap<String, Says>);

impl Said {
    /// `mine` for `me`, as it's newer here, and what's in the listing for the rest.
    pub fn everyones(all: &[Playlist], me: &str, mine: Says) -> Said {
        let owners = all.iter().filter(|p| List::of(&p.name) == Some(List::Profile)).filter_map(|p| p.owner.as_deref());
        let says = |owner: &str| {
            let set = synced::read(List::Profile, faces::profiles(all, owner).first()?.comment.as_deref());
            Some(Says::of(set.iter().map(|(name, s)| (name.as_str(), &s.value))))
        };
        let mut said: BTreeMap<_, _> = owners.filter_map(|o| Some((faces::key(o), says(o)?))).collect();
        said.insert(faces::key(me), mine);
        Said(said)
    }

    fn by_owner(&self, p: &Playlist) -> Option<&Says> {
        self.0.get(&faces::key(p.owner.as_deref().unwrap_or_default()))
    }

    /// The season `p`'s owner gave it.
    pub fn season(&self, p: &Playlist) -> Option<Season> {
        self.by_owner(p)?.seasons.get(&p.id).copied()
    }

    /// When `p`'s week ends, while it lasts. Never more than a week, whatever it says.
    pub fn until(&self, p: &Playlist, now: i64) -> Option<i64> {
        let until = *self.by_owner(p)?.weeks.get(&p.id)?;
        (p.public && until > now && until <= now + WEEK_MS + SLACK_MS).then_some(until)
    }
}

/// One thing in Home's Featured section.
#[derive(Clone, Debug, PartialEq)]
pub enum Featured {
    /// This season's Wrapped!. `banner`: its story hasn't played yet, so it's the invitation to it.
    Year {
        wrapped: Box<Wrapped>,
        banner: bool,
    },
    /// What Seiðr has to say, all together: the ids of each.
    News(Vec<String>),
    Playlist {
        playlist: Box<Playlist>,
        hides: Vec<String>,
    },
}

impl Featured {
    pub fn key(&self) -> &str {
        match self {
            Featured::Year { .. } => "wrapped",
            Featured::News(_) => "news",
            Featured::Playlist { playlist, .. } => &playlist.id,
        }
    }

    /// What hiding it hides.
    pub fn hides(&self) -> Vec<String> {
        match self {
            Featured::Year { wrapped, .. } => vec![year(wrapped.year)],
            Featured::News(ids) => ids.iter().map(|id| news(id)).collect(),
            Featured::Playlist { hides, .. } => hides.clone(),
        }
    }

    /// Whether it's that playlist.
    pub fn is(&self, playlist: &str) -> bool {
        match self {
            Featured::Year { wrapped, .. } => wrapped.playlist.id == playlist,
            Featured::News(_) => false,
            Featured::Playlist { playlist: p, .. } => p.id == playlist,
        }
    }
}

fn year(year: i16) -> String {
    format!("wrapped:{year}")
}

fn news(id: &str) -> String {
    format!("news:{id}")
}

/// What there may be to show.
pub struct All<'a> {
    pub playlists: &'a [Playlist],
    pub said: &'a Said,
    pub hidden: &'a HashSet<String>,
    /// Theirs, newest first.
    pub wrapped: &'a [Wrapped],
    /// Whether that year's story has played.
    pub played: &'a dyn Fn(i16) -> bool,
    /// The ids of what Seiðr has to say to them.
    pub news: &'a [&'a str],
}

/// What to show, in order: this season's Wrapped!, the news, then the playlists being featured, the newest week first, and
/// those in season.
pub fn items(all: &All, today: Date, now: i64) -> Vec<Featured> {
    let hidden = |what: &String| all.hidden.contains(what);
    let mut out = vec![];
    if let Some(w) = all.wrapped.first()
        && w.stats.finished
        && is_current(w.year, today)
        && !hidden(&year(w.year))
    {
        out.push(Featured::Year { wrapped: Box::new(w.clone()), banner: !(all.played)(w.year) });
    }
    let unread: Vec<String> = all.news.iter().filter(|id| !hidden(&news(id))).map(|id| (*id).to_owned()).collect();
    if !unread.is_empty() {
        out.push(Featured::News(unread));
    }
    let season = |p: &Playlist| Some(format!("season:{}:{}", p.id, all.said.season(p)?.began(today)?));
    let mut weeks: Vec<(&Playlist, i64)> =
        all.playlists.iter().filter_map(|p| Some((p, all.said.until(p, now)?))).collect();
    weeks.sort_by_key(|(_, until)| Reverse(*until));
    let mut shown = HashSet::new();
    for (p, until) in weeks {
        let week = format!("featured:{}:{until}", p.id);
        if !hidden(&week) {
            shown.insert(&p.id);
            // In season as well: hiding it is hiding it.
            let hides = std::iter::once(week).chain(season(p)).collect();
            out.push(Featured::Playlist { playlist: Box::new(p.clone()), hides });
        }
    }
    for p in all.playlists.iter().filter(|p| !shown.contains(&p.id)) {
        if let Some(hide) = season(p).filter(|s| !hidden(s)) {
            out.push(Featured::Playlist { playlist: Box::new(p.clone()), hides: vec![hide] });
        }
    }
    out
}

/// Who's looking, for [`Audience`] to go by.
#[derive(Clone, Debug, Default)]
pub struct Reader {
    pub admin: bool,
    pub kid: bool,
    pub guest: bool,
    /// The version first run on this computer; empty for one from before that was noted.
    pub since: String,
}

/// Who an announcement is for. Everything has to hold; what's left out doesn't matter.
#[derive(Clone, Copy, Debug, Default)]
pub struct Audience {
    pub admins: bool,
    /// Kids are left out unless it's for them too. The guest account always is: it keeps nothing, so would see it for ever.
    pub kids: bool,
    /// Only who had Seiðr before this version ("0.2.0"), not those it's all new to.
    pub had_before: Option<&'static str>,
    /// Old news after this day.
    pub until: Option<Date>,
}

impl Audience {
    pub fn includes(&self, r: &Reader, today: Date) -> bool {
        !r.guest
            && (self.kids || !r.kid)
            && (!self.admins || r.admin)
            && self.had_before.is_none_or(|v| version(&r.since) < version(v))
            && self.until.is_none_or(|until| today <= until)
    }
}

/// A beta counts as the version it's a beta of.
fn version(v: &str) -> (u32, u32, u32) {
    Version::parse(v).map_or((0, 0, 0), |v| (v.major, v.minor, v.patch))
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;
    use crate::wrapped::{Stats, stats};

    const TODAY: Date = date(2026, 12, 10);
    const NOW: i64 = 1_800_000_000_000;
    const DAY: i64 = 24 * 60 * 60_000;

    fn list(id: &str, owner: &str) -> Playlist {
        let owner = Some(owner.to_owned());
        Playlist { id: id.into(), name: id.into(), owner, public: true, ..Playlist::default() }
    }

    fn says(entries: &[(&str, Value<'static>)]) -> Says {
        Says::of(entries.iter().map(|(n, v)| (*n, v)))
    }

    fn said(owner: &str, entries: &[(&str, Value<'static>)]) -> Said {
        Said::everyones(&[], owner, says(entries))
    }

    fn wrapped(year: i16, finished: bool) -> Wrapped {
        let playlist = Playlist { id: format!("w{year}"), ..Playlist::default() };
        let stats: Stats = stats(Some(r#"{"wrapped":1,"minutes":10}"#), year).expect("reads");
        Wrapped { year, playlist, stats: Stats { finished, ..stats } }
    }

    fn hidden(all: &[String]) -> HashSet<String> {
        all.iter().cloned().collect()
    }

    fn lists(playlists: &[Playlist], said: &Said, hidden: &HashSet<String>, today: Date) -> Vec<Featured> {
        items(&All { playlists, said, hidden, wrapped: &[], played: &|_| false, news: &[] }, today, NOW)
    }

    #[test]
    fn a_season_has_both_its_days_in_it() {
        let yule = Season::parse("11-25/12-25").expect("reads");
        assert_eq!(yule.to_string(), "11-25/12-25");
        assert_eq!(yule.began(date(2026, 11, 24)), None);
        assert_eq!(yule.began(date(2026, 11, 25)), Some(2026));
        assert_eq!(yule.began(date(2026, 12, 25)), Some(2026));
        assert_eq!(yule.began(date(2026, 12, 26)), None);
    }

    #[test]
    fn a_season_over_new_year_is_one_season() {
        let winter = Season::parse("12-20/01-06").expect("reads");
        assert_eq!(winter.began(date(2026, 12, 31)), Some(2026));
        assert_eq!(winter.began(date(2027, 1, 6)), Some(2026));
        assert_eq!(winter.began(date(2027, 1, 7)), None);
    }

    #[test]
    fn what_isnt_a_season_is_none() {
        for s in ["", "12-25", "13-01/01-01", "02-30/03-01", "1-1/2-2", "11-25/12-25 ", "+1-01/02-02"] {
            assert_eq!(Season::parse(s), None, "{s}");
        }
        assert_eq!(Season::parse("02-29/03-01").expect("reads").began(date(2027, 3, 1)), Some(2027));
    }

    #[test]
    fn hidden_a_season_is_back_the_next_year() {
        let (all, said) = ([list("yule", "luke")], said("luke", &[("season.yule", Value::text("11-25/12-25"))]));
        let one = lists(&all, &said, &hidden(&[]), TODAY);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].hides(), ["season:yule:2026"]);
        let hidden = hidden(&one[0].hides());
        assert!(lists(&all, &said, &hidden, TODAY).is_empty());
        assert_eq!(lists(&all, &said, &hidden, date(2027, 12, 10)).len(), 1);
        assert!(lists(&all, &said, &HashSet::new(), date(2026, 7, 1)).is_empty());
    }

    #[test]
    fn only_its_owner_says_what_a_playlist_is() {
        let entries = [("season.yule", Value::text("11-25/12-25")), ("featured.yule", Value::number(NOW + DAY))];
        let said = said("mallory", &entries);
        assert!(lists(&[list("yule", "luke")], &said, &hidden(&[]), TODAY).is_empty());
        assert_eq!(lists(&[list("yule", "Mallory")], &said, &hidden(&[]), TODAY).len(), 1);
    }

    #[test]
    fn a_week_of_being_featured_ends_and_is_never_longer() {
        let until = |at: i64, public: bool| {
            let p = Playlist { public, ..list("mix", "luke") };
            lists(&[p], &said("luke", &[("featured.mix", Value::number(at))]), &hidden(&[]), TODAY).len()
        };
        assert_eq!(until(NOW + 7 * DAY, true), 1);
        assert_eq!(until(NOW, true), 0);
        assert_eq!(until(NOW + 30 * DAY, true), 0);
        assert_eq!(until(NOW + DAY, false), 0, "nobody else can open it");
    }

    #[test]
    fn featured_and_in_season_its_there_once_and_hidden_once() {
        let december = || Value::text("12-01/12-31");
        let said = said(
            "luke",
            &[
                ("season.a", december()),
                ("featured.a", Value::number(NOW + DAY)),
                ("season.b", december()),
                ("featured.c", Value::number(NOW + 2 * DAY)),
            ],
        );
        let all = ["a", "b", "c"].map(|id| list(id, "luke"));
        let got = lists(&all, &said, &hidden(&[]), TODAY);
        let keys = |got: &[Featured]| got.iter().map(|f| f.key().to_owned()).collect::<Vec<_>>();
        assert_eq!(keys(&got), ["c", "a", "b"]);
        assert_eq!(got[1].hides(), [format!("featured:a:{}", NOW + DAY), "season:a:2026".into()]);
        assert_eq!(keys(&lists(&all, &said, &hidden(&got[1].hides()), TODAY)), ["c", "b"]);
    }

    #[test]
    fn this_seasons_wrapped_comes_first_until_february() {
        let said = said("luke", &[("featured.a", Value::number(NOW + DAY))]);
        let none = hidden(&[]);
        let get =
            |playlists: &[Playlist], hidden: &HashSet<String>, years: &[Wrapped], seen: bool, news: &[&str], on| {
                items(&All { playlists, said: &said, hidden, wrapped: years, played: &|_| seen, news }, on, NOW)
            };
        let year = [wrapped(2026, true), wrapped(2025, true)];
        let got = get(&[list("a", "luke")], &none, &year, false, &["n"], TODAY);
        assert_eq!(got.iter().map(Featured::key).collect::<Vec<_>>(), ["wrapped", "news", "a"]);
        assert!(matches!(got[0], Featured::Year { banner: true, .. }));
        assert!(matches!(get(&[], &none, &year, true, &[], TODAY)[..], [Featured::Year { banner: false, .. }]));
        assert_eq!(get(&[], &none, &year, false, &[], date(2027, 1, 31)).len(), 1);
        assert_eq!(get(&[], &none, &year, false, &[], date(2027, 2, 1)).len(), 0);
        assert_eq!(get(&[], &hidden(&["wrapped:2026".into()]), &year, false, &[], TODAY).len(), 0);
        assert_eq!(get(&[], &none, &[wrapped(2026, false)], false, &[], TODAY).len(), 0, "still being counted");
        assert_eq!(get(&[], &hidden(&["news:n".into()]), &[], false, &["n"], TODAY).len(), 0);
    }

    #[test]
    fn everyones_come_from_their_profiles_and_ones_own_from_here() {
        let profile = |owner: &str, name: &str| Playlist {
            name: "Seidr: Profile".into(),
            comment: Some(format!(
                r#"{{"v":1,"at":1,"set":{{"{name}":{{"v":"01-01/01-02","t":5}},"theme":{{"v":"red","t":5}}}}}}"#
            )),
            ..list(owner, owner)
        };
        let all = [profile("Alice", "season.a"), profile("luke", "season.b")];
        let mine = [("season.c", Value::text("02-02/02-03")), ("hide.x", Value::text("y"))];
        let got = Said::everyones(&all, "Luke", says(&mine));
        let alice = says(&[("season.a", Value::text("01-01/01-02"))]);
        let me = says(&[("season.c", Value::text("02-02/02-03"))]);
        assert_eq!(got, Said([("alice".to_owned(), alice), ("luke".to_owned(), me)].into()));
    }

    #[test]
    fn an_announcement_is_for_who_it_says() {
        let anyone = Reader::default();
        let (admin, kid) = (Reader { admin: true, ..Reader::default() }, Reader { kid: true, ..Reader::default() });
        let guest = Reader { guest: true, ..Reader::default() };
        let all = Audience::default();
        let has = |a: Audience, r: &Reader| a.includes(r, TODAY);
        assert!(has(all, &anyone) && !has(all, &kid));
        let kids = Audience { kids: true, ..all };
        assert!(has(kids, &kid) && !has(kids, &guest));
        let admins = Audience { admins: true, ..all };
        assert!(has(admins, &admin) && !has(admins, &anyone));
        assert!(has(Audience { until: Some(TODAY), ..all }, &anyone));
        assert!(!has(Audience { until: TODAY.yesterday().ok(), ..all }, &anyone));
        let before = Audience { had_before: Some("0.10.0"), ..all };
        let since = |v: &str| Reader { since: v.into(), ..Reader::default() };
        assert!(has(before, &since("")) && has(before, &since("0.9.1")));
        assert!(
            !has(before, &since("0.10.0-beta.1")) && !has(before, &since("0.10.0")) && !has(before, &since("1.0.0"))
        );
    }
}
