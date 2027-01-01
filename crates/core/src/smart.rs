//! A smart playlist's rules, as the editor sees them: groups that match all or any of what's in them, holding rules and
//! further groups, and a sort and a limit.
//!
//! **Whatever isn't understood is kept exactly as it came**, and goes back so: a rule on a field or with a test that isn't
//! known, a key at the top that isn't, and the sort until somebody changes it.

use jiff::ToSpan;
use jiff::civil::Date;
use serde_json::{Map, Value, json};

pub type Object = Map<String, Value>;

/// What a field holds, which decides its tests and how a value's given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldType {
    Text,
    Number,
    Date,
    Bool,
    Playlist,
}

macro_rules! fields {
    ($($name:ident $key:literal $kind:ident,)*) => {
        /// The fields offered, by Navidrome's name, in the picker's order. It takes any name, and one it doesn't know
        /// silently matches nothing, so there's no typing one in.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Field { $($name,)* }

        impl Field {
            pub const ALL: &[Field] = &[$(Field::$name,)*];

            pub fn key(self) -> &'static str {
                match self { $(Field::$name => $key,)* }
            }

            pub fn kind(self) -> FieldType {
                match self { $(Field::$name => FieldType::$kind,)* }
            }
        }
    };
}

fields! {
    Title "title" Text,
    Artist "artist" Text,
    AlbumArtist "albumartist" Text,
    Album "album" Text,
    Genre "genre" Text,
    Year "year" Number,
    OriginalYear "originalyear" Number,
    ReleaseDate "releasedate" Date,
    DateAdded "dateadded" Date,
    DateModified "datemodified" Date,
    LastPlayed "lastplayed" Date,
    PlayCount "playcount" Number,
    Loved "loved" Bool,
    DateLoved "dateloved" Date,
    Rating "rating" Number,
    AlbumRating "albumrating" Number,
    AlbumStarred "albumloved" Bool,
    AlbumPlayCount "albumplaycount" Number,
    ArtistRating "artistrating" Number,
    ArtistStarred "artistloved" Bool,
    ArtistPlayCount "artistplaycount" Number,
    Playlist "id" Playlist,
    Duration "duration" Number,
    TrackNumber "tracknumber" Number,
    DiscNumber "discnumber" Number,
    Compilation "compilation" Bool,
    ReleaseType "releasetype" Text,
    RecordLabel "recordlabel" Text,
    Composer "composer" Text,
    Mood "mood" Text,
    Language "language" Text,
    Bpm "bpm" Number,
    Comment "comment" Text,
    Lyrics "lyrics" Text,
    HasCoverArt "hascoverart" Bool,
    FileType "filetype" Text,
    Codec "codec" Text,
    Bitrate "bitrate" Number,
    SampleRate "samplerate" Number,
    BitDepth "bitdepth" Number,
    FilePath "filepath" Text,
}

impl Field {
    /// Navidrome reads the names in any case ("originalYear").
    pub fn of(name: &str) -> Option<Field> {
        Field::ALL.iter().copied().find(|f| f.key().eq_ignore_ascii_case(name))
    }

    pub fn tests(self) -> impl Iterator<Item = Test> {
        Test::ALL.iter().copied().filter(move |t| self.takes(*t))
    }

    fn takes(self, test: Test) -> bool {
        test.suits(self.kind()) && (test.shape() != Shape::Nothing || self.can_be_missing())
    }

    /// Whether Navidrome can say it's missing. Asked that of any other field, it never fills the playlist at all.
    fn can_be_missing(self) -> bool {
        use Field::*;
        matches!(
            self,
            Artist
                | AlbumArtist
                | Album
                | Genre
                | ReleaseType
                | RecordLabel
                | Composer
                | Mood
                | Language
                | Bpm
                | Comment
                | Lyrics
                | BitDepth
        )
    }

    /// Navidrome keeps the time of these, not just the day, so none ever "is" a day: that matches nothing, and "is not"
    /// everything.
    fn is_timed(self) -> bool {
        matches!(self, Field::DateAdded | Field::DateModified | Field::LastPlayed | Field::DateLoved)
    }

    /// The tests to choose from: those that can work, and `now`, the one a rule has already.
    pub fn offered(self, now: Option<Test>) -> impl Iterator<Item = Test> {
        self.tests().filter(move |t| Some(*t) == now || !self.is_timed() || !matches!(t, Test::Is | Test::IsNot))
    }

    pub fn sortable(self) -> bool {
        self.kind() != FieldType::Playlist
    }
}

/// How a test's value is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    One,
    Range,
    /// How many days.
    Days,
    /// There's none to give: it's written as true.
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Test {
    Is,
    IsNot,
    Contains,
    NotContains,
    StartsWith,
    EndsWith,
    Gt,
    Lt,
    Before,
    After,
    InTheLast,
    NotInTheLast,
    InTheRange,
    InPlaylist,
    NotInPlaylist,
    IsMissing,
    IsPresent,
}

impl Test {
    pub const ALL: &[Test] = &[
        Test::Is,
        Test::IsNot,
        Test::Contains,
        Test::NotContains,
        Test::StartsWith,
        Test::EndsWith,
        Test::Gt,
        Test::Lt,
        Test::Before,
        Test::After,
        Test::InTheLast,
        Test::NotInTheLast,
        Test::InTheRange,
        Test::InPlaylist,
        Test::NotInPlaylist,
        Test::IsMissing,
        Test::IsPresent,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Test::Is => "is",
            Test::IsNot => "isNot",
            Test::Contains => "contains",
            Test::NotContains => "notContains",
            Test::StartsWith => "startsWith",
            Test::EndsWith => "endsWith",
            Test::Gt => "gt",
            Test::Lt => "lt",
            Test::Before => "before",
            Test::After => "after",
            Test::InTheLast => "inTheLast",
            Test::NotInTheLast => "notInTheLast",
            Test::InTheRange => "inTheRange",
            Test::InPlaylist => "inPlaylist",
            Test::NotInPlaylist => "notInPlaylist",
            Test::IsMissing => "isMissing",
            Test::IsPresent => "isPresent",
        }
    }

    /// Exactly as written: Navidrome minds the case of these.
    pub fn of(name: &str) -> Option<Test> {
        Test::ALL.iter().copied().find(|t| t.key() == name)
    }

    pub fn suits(self, kind: FieldType) -> bool {
        use FieldType::{Bool, Date, Number, Playlist, Text};
        match self {
            Test::Is | Test::IsNot => matches!(kind, Text | Number | Date | Bool),
            Test::Contains | Test::NotContains | Test::StartsWith | Test::EndsWith => kind == Text,
            Test::Gt | Test::Lt => kind == Number,
            Test::Before | Test::After | Test::InTheLast | Test::NotInTheLast => kind == Date,
            Test::InTheRange => matches!(kind, Number | Date),
            Test::InPlaylist | Test::NotInPlaylist => kind == Playlist,
            Test::IsMissing | Test::IsPresent => matches!(kind, Text | Number),
        }
    }

    pub fn shape(self) -> Shape {
        match self {
            Test::InTheLast | Test::NotInTheLast => Shape::Days,
            Test::InTheRange => Shape::Range,
            Test::IsMissing | Test::IsPresent => Shape::Nothing,
            _ => Shape::One,
        }
    }
}

/// What a group holds.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Group(Group),
    Rule(Rule),
    /// Anything else, as it came.
    Raw(Value),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// Matches when any of `items` do, or all.
    pub any: bool,
    pub items: Vec<Node>,
}

/// `{test: {field: value}}`, each as written until it's edited.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub test: String,
    pub field: String,
    pub value: Value,
}

impl Rule {
    /// Its field, test and value, if they're known and go together: then it can be shown and changed.
    pub fn read(&self) -> Option<(Field, Test, Given)> {
        let (field, test) = (Field::of(&self.field)?, Test::of(&self.test)?);
        let given = field.takes(test).then(|| Given::read(field.kind(), test, &self.value))??;
        Some((field, test, given))
    }

    /// A new one to start from.
    pub fn starting(field: Field, test: Test, today: Date) -> Rule {
        let one = || match field.kind() {
            FieldType::Text => Given::Text(String::new()),
            FieldType::Number if matches!(field, Field::Year | Field::OriginalYear) => {
                Given::Number(today.year().into())
            }
            FieldType::Number => Given::Number(0.0),
            FieldType::Date => Given::Date(today),
            FieldType::Bool => Given::Bool(true),
            FieldType::Playlist => Given::Playlist(String::new()),
        };
        let given = match test.shape() {
            Shape::One => one(),
            Shape::Days => Given::Days(30),
            Shape::Nothing => Given::Bool(true),
            Shape::Range if field.kind() == FieldType::Date => {
                Given::Range(Box::new(Given::Date(today.saturating_sub(1.year()))), Box::new(one()))
            }
            Shape::Range => Given::Range(Box::new(one()), Box::new(one())),
        };
        Rule { test: test.key().into(), field: field.key().into(), value: given.write() }
    }

    /// The first of a new playlist or group.
    pub fn starter() -> Rule {
        Rule::starting(Field::Artist, Test::Contains, Date::ZERO)
    }

    /// With another test. What's given stays if it still fits, and otherwise starts afresh.
    pub fn with_test(&self, test: Test, today: Date) -> Rule {
        let Some(field) = Field::of(&self.field) else { return self.clone() };
        if Test::of(&self.test).is_some_and(|old| old.shape() == test.shape()) {
            return Rule { test: test.key().into(), ..self.clone() };
        }
        Rule::starting(field, test, today)
    }

    /// It can't be meant: text with nothing in it (which matches everything, or nothing), or a range that ends before it
    /// starts.
    pub fn is_senseless(&self) -> bool {
        match self.read() {
            Some((_, _, Given::Text(text))) => text.is_empty(),
            Some((_, _, Given::Range(from, to))) => match (*from, *to) {
                (Given::Number(from), Given::Number(to)) => from > to,
                (Given::Date(from), Given::Date(to)) => from > to,
                _ => false,
            },
            _ => false,
        }
    }
}

/// What a rule compares with.
#[derive(Clone, Debug, PartialEq)]
pub enum Given {
    Text(String),
    Number(f64),
    Date(Date),
    Days(i32),
    Bool(bool),
    /// By its id.
    Playlist(String),
    Range(Box<Given>, Box<Given>),
}

/// A string, number or yes/no as text.
fn content(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn date(text: &str) -> Option<Date> {
    let day: String = text.trim().chars().take(10).collect();
    let shaped = day.len() == 10
        && day.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() });
    shaped.then(|| day.parse().ok())?
}

impl Given {
    /// None if it isn't what they take.
    pub fn read(kind: FieldType, test: Test, value: &Value) -> Option<Given> {
        match test.shape() {
            Shape::One => Given::one(kind, value),
            // A number, or one in quotes.
            Shape::Days => content(value)?.trim().parse().ok().filter(|days| *days >= 0).map(Given::Days),
            Shape::Range => match value.as_array()?.as_slice() {
                [a, b] => Some(Given::Range(Box::new(Given::one(kind, a)?), Box::new(Given::one(kind, b)?))),
                _ => None,
            },
            // "Is missing: false" is another way to say it's present, which isn't shown as anything.
            Shape::Nothing => Given::one(FieldType::Bool, value).filter(|given| *given == Given::Bool(true)),
        }
    }

    fn one(kind: FieldType, value: &Value) -> Option<Given> {
        match kind {
            FieldType::Text => value.as_str().map(|s| Given::Text(s.into())),
            FieldType::Number => content(value)?.trim().parse().ok().filter(|n: &f64| n.is_finite()).map(Given::Number),
            FieldType::Date => date(&content(value)?).map(Given::Date),
            FieldType::Bool => match content(value)?.to_lowercase().as_str() {
                "true" => Some(Given::Bool(true)),
                "false" => Some(Given::Bool(false)),
                _ => None,
            },
            FieldType::Playlist => value.as_str().filter(|id| !id.is_empty()).map(|id| Given::Playlist(id.into())),
        }
    }

    pub fn write(&self) -> Value {
        match self {
            Given::Text(s) | Given::Playlist(s) => json!(s),
            Given::Number(n) if is_whole(*n) => json!(*n as i64),
            Given::Number(n) => json!(n),
            Given::Date(d) => json!(d.to_string()),
            Given::Days(n) => json!(n),
            Given::Bool(yes) => json!(yes),
            Given::Range(a, b) => json!([a.write(), b.write()]),
        }
    }
}

fn is_whole(n: f64) -> bool {
    n == n.round() && n.abs() < 1e15
}

/// As it's shown and typed: whole without a decimal part.
pub fn number_text(n: f64) -> String {
    if is_whole(n) { format!("{}", n as i64) } else { n.to_string() }
}

/// A number somebody typed, with a comma or a point for decimals. "1,000" could be either of two numbers, so it's neither.
pub fn typed_number(text: &str) -> Option<f64> {
    let text = text.trim().replace(',', ".");
    let (whole, part) = text.split_once('.').unwrap_or((&text, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let bare = whole.strip_prefix(['-', '+']).unwrap_or(whole);
    let unclear = part.len() == 3 && !bare.is_empty() && bare.bytes().any(|b| b != b'0');
    if !digits(bare) || !digits(part) || (bare.is_empty() && part.is_empty()) || unclear {
        return None;
    }
    text.parse().ok().filter(|n: &f64| n.is_finite())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SortKey {
    /// As written.
    pub field: String,
    pub descending: bool,
}

/// Sorts at random. It isn't a field.
pub const RANDOM: &str = "random";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Navidrome refuses one (422).
    EmptyGroup,
    BadLimit,
    BadPercent,
    /// The rule there can't be meant.
    Senseless(Vec<usize>),
}

/// A whole set of rules.
#[derive(Clone, Debug, PartialEq)]
pub struct Criteria {
    pub root: Group,
    pub sort: Option<String>,
    pub limit: Option<i32>,
    /// Every other key at the top.
    pub extra: Object,
}

impl Criteria {
    /// A new playlist's.
    pub fn starter() -> Criteria {
        let root = Group { any: false, items: vec![Node::Rule(Rule::starter())] };
        Criteria { root, sort: None, limit: None, extra: Object::new() }
    }

    /// None if they aren't in the shape Navidrome writes.
    pub fn parse(rules: &Object) -> Option<Criteria> {
        let (key, any) = match (rules.get("all"), rules.get("any")) {
            (Some(_), None) => ("all", false),
            (None, Some(_)) => ("any", true),
            _ => return None,
        };
        let items = rules[key].as_array()?.iter().map(Node::of).collect();
        let limit = rules.get("limit").and_then(Value::as_i64).and_then(|n| n.try_into().ok()).filter(|n| *n > 0);
        let sort = rules.get("sort").and_then(Value::as_str).map(str::to_owned);
        let known = |k: &str| k == key || (k == "sort" && sort.is_some()) || (k == "limit" && limit.is_some());
        let extra = rules.iter().filter(|(k, _)| !known(k)).map(|(k, v)| (k.clone(), v.clone())).collect();
        Some(Criteria { root: Group { any, items }, sort, limit, extra })
    }

    pub fn write(&self) -> Object {
        let mut out = Object::new();
        out.insert(self.root.key().into(), self.root.items_json());
        out.extend(self.sort.as_ref().map(|s| ("sort".into(), json!(s))));
        out.extend(self.limit.map(|n| ("limit".into(), json!(n))));
        out.extend(self.extra.clone());
        out
    }

    /// The sort as Navidrome reads it: `-` is descending, and `order: desc` turns them all round.
    pub fn sort_keys(&self) -> Vec<SortKey> {
        let flip = self.extra.get("order").and_then(content).is_some_and(|o| o.eq_ignore_ascii_case("desc"));
        let keys = self.sort.as_deref().unwrap_or_default().split(',').map(str::trim).filter(|k| !k.is_empty());
        keys.map(|k| SortKey {
            field: k.trim_start_matches(['+', '-']).trim().to_owned(),
            descending: k.starts_with('-') != flip,
        })
        .collect()
    }

    /// Written out in full, so a stray `order` goes, and a sort that couldn't be read.
    pub fn set_sort(&mut self, keys: &[SortKey]) {
        let keys: Vec<_> =
            keys.iter().map(|k| format!("{}{}", if k.descending { '-' } else { '+' }, k.field)).collect();
        self.sort = (!keys.is_empty()).then(|| keys.join(","));
        self.extra.shift_remove("order");
        self.extra.shift_remove("sort");
    }

    pub fn set_limit(&mut self, limit: Option<i32>) {
        self.limit = limit;
        self.extra.shift_remove("limit");
        self.extra.shift_remove("limitPercent");
    }

    /// At most this share of what matches, in percent. It's in `extra`, and `limit` wins over it.
    pub fn percent(&self) -> Option<i32> {
        let percent = self.extra.get("limitPercent").filter(|_| self.limit.is_none())?;
        percent.as_i64()?.try_into().ok()
    }

    pub fn set_percent(&mut self, percent: Option<i32>) {
        self.set_limit(None);
        self.extra.extend(percent.map(|n| ("limitPercent".into(), json!(n))));
    }

    /// Why they can't be saved. What was wrong with them already, as `before`, is nobody's to put right here.
    pub fn problem(&self, before: Option<&Criteria>) -> Option<Problem> {
        if self.root.has_empty() {
            return Some(Problem::EmptyGroup);
        }
        if self.limit.is_some_and(|n| n <= 0) && before.is_none_or(|b| b.limit != self.limit) {
            return Some(Problem::BadLimit);
        }
        if self.percent().is_some_and(|n| !(1..=100).contains(&n))
            && before.is_none_or(|b| b.percent() != self.percent())
        {
            return Some(Problem::BadPercent);
        }
        let mut there = before.map(|b| b.root.senseless()).unwrap_or_default();
        for (path, rule) in self.root.senseless() {
            match there.iter().position(|(_, r)| *r == rule) {
                Some(at) => drop(there.swap_remove(at)),
                None => return Some(Problem::Senseless(path)),
            }
        }
        None
    }
}

impl Node {
    fn of(v: &Value) -> Node {
        Node::known(v).unwrap_or_else(|| Node::Raw(v.clone()))
    }

    fn known(v: &Value) -> Option<Node> {
        let only = |o: &Object| (o.len() == 1).then(|| o.iter().next().map(|(k, v)| (k.clone(), v.clone())))?;
        let (key, inner) = only(v.as_object()?)?;
        if let (true, Value::Array(items)) = (key == "all" || key == "any", &inner) {
            return Some(Node::Group(Group { any: key == "any", items: items.iter().map(Node::of).collect() }));
        }
        let (field, value) = only(inner.as_object()?)?;
        Some(Node::Rule(Rule { test: key, field, value }))
    }

    pub fn write(&self) -> Value {
        match self {
            Node::Group(g) => json!({ g.key(): g.items_json() }),
            Node::Rule(r) => json!({ r.test.as_str(): { r.field.as_str(): r.value } }),
            Node::Raw(v) => v.clone(),
        }
    }
}

/// A node is found by its path: its place in the root, then in that group, and so on.
impl Group {
    fn key(&self) -> &'static str {
        if self.any { "any" } else { "all" }
    }

    fn items_json(&self) -> Value {
        Value::Array(self.items.iter().map(Node::write).collect())
    }

    /// Every rule at any depth, those kept as they came too.
    pub fn count(&self) -> usize {
        self.items.iter().map(|n| if let Node::Group(g) = n { g.count() } else { 1 }).sum()
    }

    /// Every rule at any depth.
    pub fn rules(&self) -> Vec<&Rule> {
        let mut found = vec![];
        for node in &self.items {
            match node {
                Node::Group(g) => found.extend(g.rules()),
                Node::Rule(r) => found.push(r),
                Node::Raw(_) => {}
            }
        }
        found
    }

    fn senseless(&self) -> Vec<(Vec<usize>, &Rule)> {
        let mut found = vec![];
        for (i, node) in self.items.iter().enumerate() {
            match node {
                Node::Group(g) => found.extend(g.senseless().into_iter().map(|(p, r)| ([vec![i], p].concat(), r))),
                Node::Rule(r) if r.is_senseless() => found.push((vec![i], r)),
                _ => {}
            }
        }
        found
    }

    fn has_empty(&self) -> bool {
        self.items.is_empty() || self.items.iter().any(|n| matches!(n, Node::Group(g) if g.has_empty()))
    }

    pub fn group(&self, path: &[usize]) -> Option<&Group> {
        match path.split_first() {
            None => Some(self),
            Some((i, rest)) => match self.items.get(*i)? {
                Node::Group(g) => g.group(rest),
                _ => None,
            },
        }
    }

    fn group_mut(&mut self, path: &[usize]) -> Option<&mut Group> {
        match path.split_first() {
            None => Some(self),
            Some((i, rest)) => match self.items.get_mut(*i)? {
                Node::Group(g) => g.group_mut(rest),
                _ => None,
            },
        }
    }

    /// All or any. What's in it stays.
    pub fn match_any(&mut self, path: &[usize], any: bool) {
        if let Some(g) = self.group_mut(path) {
            g.any = any;
        }
    }

    /// A path to nowhere changes nothing, here and below.
    pub fn replace(&mut self, path: &[usize], node: Node) {
        if let Some((last, parent)) = path.split_last()
            && let Some(old) = self.group_mut(parent).and_then(|g| g.items.get_mut(*last))
        {
            *old = node;
        }
    }

    /// The root can't go.
    pub fn remove(&mut self, path: &[usize]) {
        if let Some((last, parent)) = path.split_last()
            && let Some(group) = self.group_mut(parent).filter(|g| *last < g.items.len())
        {
            group.items.remove(*last);
        }
    }

    /// At the end of the group there.
    pub fn append(&mut self, path: &[usize], node: Node) {
        if let Some(g) = self.group_mut(path) {
            g.items.push(node);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(text: &str) -> Object {
        serde_json::from_str(text).expect("an object")
    }

    fn read(text: &str) -> Criteria {
        Criteria::parse(&obj(text)).expect("rules")
    }

    /// From a real server, as Android's SmartRulesTest has them. What round-trips is in the vectors.
    const NESTED: &str = r#"{"all": [{"inPlaylist": {"id": "aaa"}}, {"any": [{"inTheRange": {"originalYear": [2000, 2009]}}, {"all": [{"inTheRange": {"year": [2000, 2009]}}, {"lt": {"originalYear": 1800}}]}]}], "sort": "+year,+artists"}"#;

    fn rock() -> Node {
        Node::Rule(Rule { test: "is".into(), field: "genre".into(), value: json!("Rock") })
    }

    #[test]
    fn every_real_rule_set_round_trips_exactly() {
        for text in [
            NESTED,
            r#"{"all": [{"is": {"loved": true}}], "sort": "+albumartist"}"#,
            r#"{"all": [{"inTheLast": {"dateadded": "7"}}], "sort": "-dateadded"}"#,
            r#"{"any": [{"notContains": {"filepath": ".flac"}}, {"contains": {"lossysource": ""}}], "sort": "+albumartist,+album"}"#,
            r#"{"any": [{"contains": {"title": "We Want Dinos"}}, {"all": [{"inPlaylist": {"id": "aaa"}}, {"notInPlaylist": {"id": "bbb"}}]}]}"#,
            r#"{"all": [{"gt": {"size": 0.30000000000000004}}], "sort": "+album", "limit": 50, "order": "desc", "limitPercent": 10, "offset": 3}"#,
            r#"{"all": [{"isMissing": {"genre": true}}, {"is": {"title": 5}}, [1, 2], {"a": 1, "b": 2}, null], "limit": "x", "sort": 4}"#,
        ] {
            assert_eq!(read(text).write(), obj(text), "{text}");
        }
    }

    #[test]
    fn unknown_fields_and_tests_are_kept_but_cant_be_edited() {
        let odd = read(
            r#"{"all": [{"contains": {"lossysource": ""}}, {"isMissing": {"title": true}}, {"is": {"title": 5}}, {"gt": {"title": "a"}}, [1, 2]]}"#,
        );
        assert!(odd.root.rules().iter().all(|r| r.read().is_none()));
        assert_eq!(odd.root.rules().len(), 4);
        assert!(matches!(odd.root.items[4], Node::Raw(_)));
        assert_eq!(odd.root.count(), 5);
    }

    #[test]
    fn edits_by_path() {
        let c = read(NESTED);
        let mut root = c.root.clone();
        root.replace(&[1, 1, 0], rock());
        assert_eq!(root.group(&[1, 1]).map(|g| g.items[0].clone()), Some(rock()));
        assert_eq!(root.items[0], c.root.items[0]);
        root.append(&[1, 1], rock());
        assert_eq!(root.group(&[1, 1]).map(|g| g.items.len()), Some(3));
        root.match_any(&[1, 1], true);
        assert_eq!(root.group(&[1, 1]).map(|g| (g.any, g.items.len())), Some((true, 3)));
        root.remove(&[1]);
        assert_eq!(root.items.len(), 1);
        let mut root = c.root.clone();
        root.remove(&[]);
        root.remove(&[7]);
        root.replace(&[0, 1], rock());
        assert_eq!(root, c.root);
        assert_eq!(c.root.count(), 4);
    }

    #[test]
    fn what_cant_be_saved() {
        let c = read(NESTED);
        assert_eq!(c.problem(None), None);
        let mut emptied = c.clone();
        emptied.root.group_mut(&[1, 1]).expect("group").items.clear();
        assert_eq!(emptied.problem(None), Some(Problem::EmptyGroup));
        assert_eq!(Criteria { limit: Some(0), ..c.clone() }.problem(None), Some(Problem::BadLimit));
        // SMT-046: a new one with nothing to look for matches everything.
        assert_eq!(Criteria::starter().problem(None), Some(Problem::Senseless(vec![0])));
        let ranged =
            |range: &str| read(&format!(r#"{{"all": [{{"any": [{{"inTheRange": {range}}}]}}]}}"#)).problem(None);
        let back = Some(Problem::Senseless(vec![0, 0]));
        assert_eq!(ranged(r#"{"year": [2009, 2000]}"#), back);
        assert_eq!(ranged(r#"{"dateadded": ["2026-02-01", "2026-01-01"]}"#), back);
        assert_eq!(ranged(r#"{"year": [2000, 2000]}"#), None);
    }

    #[test]
    fn a_time_is_never_offered_as_a_day() {
        for f in [Field::DateAdded, Field::LastPlayed, Field::DateLoved] {
            assert_eq!(f.offered(None).next(), Some(Test::Before));
            // A rule that has it already keeps it.
            assert_eq!(f.offered(Some(Test::Is)).next(), Some(Test::Is));
        }
        assert_eq!(Field::ReleaseDate.offered(None).next(), Some(Test::Is));
    }

    // SMT-046 and 047
    #[test]
    fn what_was_there_already_doesnt_stop_a_save() {
        let before = read(r#"{"all": [{"contains": {"title": ""}}], "limit": 0}"#);
        let mut now = before.clone();
        now.root.append(&[], rock());
        assert_eq!(now.problem(Some(&before)), None);
        now.root.append(&[], Node::Rule(Rule { test: "contains".into(), field: "title".into(), value: json!("") }));
        assert_eq!(now.problem(Some(&before)), Some(Problem::Senseless(vec![2])));
        let mut now = before.clone();
        now.set_limit(Some(-1));
        assert_eq!(now.problem(Some(&before)), Some(Problem::BadLimit));
        // What couldn't be read gives way to what's chosen.
        let mut odd = read(r#"{"all": [{"is": {"loved": true}}], "limit": "x", "sort": 5}"#);
        odd.set_limit(Some(50));
        odd.set_sort(&[SortKey { field: "title".into(), descending: false }]);
        assert_eq!(odd.write(), obj(r#"{"all": [{"is": {"loved": true}}], "sort": "+title", "limit": 50}"#));
    }

    #[test]
    fn missing_is_asked_only_of_what_can_be() {
        let rule = |text: &str| Node::of(&serde_json::from_str(text).expect("json"));
        for (text, there) in [
            (r#"{"isMissing": {"genre": true}}"#, true),
            (r#"{"isPresent": {"bpm": "true"}}"#, true),
            (r#"{"isMissing": {"genre": false}}"#, false),
            (r#"{"isMissing": {"year": true}}"#, false),
        ] {
            let Node::Rule(r) = rule(text) else { panic!("{text}") };
            assert_eq!(r.read().is_some(), there, "{text}");
        }
        assert_eq!(Field::ALL.iter().filter(|f| f.tests().any(|t| t == Test::IsMissing)).count(), 13);
        let was = Rule { test: "is".into(), field: "genre".into(), value: json!("Rock") };
        assert_eq!(was.with_test(Test::IsMissing, Date::ZERO).value, json!(true));
    }

    #[test]
    fn a_limit_is_songs_or_a_share_of_them() {
        let mut c = read(r#"{"all": [{"is": {"loved": true}}], "limitPercent": 10, "offset": 3}"#);
        assert_eq!((c.limit, c.percent()), (None, Some(10)));
        c.set_limit(Some(50));
        assert_eq!(c.write(), obj(r#"{"all": [{"is": {"loved": true}}], "limit": 50, "offset": 3}"#));
        c.set_percent(Some(25));
        assert_eq!(c.write(), obj(r#"{"all": [{"is": {"loved": true}}], "limitPercent": 25, "offset": 3}"#));
        assert_eq!(c.problem(None), None);
        for n in [0, 101] {
            c.set_percent(Some(n));
            assert_eq!(c.problem(None), Some(Problem::BadPercent));
        }
        c.set_percent(None);
        assert_eq!(c.write(), obj(r#"{"all": [{"is": {"loved": true}}], "offset": 3}"#));
    }

    #[test]
    fn numbers_as_typed() {
        for (text, n) in
            [("1,5", 1.5), (" 2000 ", 2000.0), ("-3", -3.0), ("0.125", 0.125), (".5", 0.5), ("1.2345", 1.2345)]
        {
            assert_eq!(typed_number(text), Some(n), "{text}");
        }
        for text in ["", "abc", "1,000", "1.000", "1,000,000", "NaN", "inf", "1e3", "-", "."] {
            assert_eq!(typed_number(text), None, "{text}");
        }
        assert_eq!((number_text(2000.0), number_text(1.5)), ("2000".into(), "1.5".into()));
    }

    #[test]
    fn every_field_has_tests() {
        assert_eq!(Field::ALL.len(), 41);
        assert!(Field::ALL.iter().all(|f| f.tests().count() > 0));
    }
}
