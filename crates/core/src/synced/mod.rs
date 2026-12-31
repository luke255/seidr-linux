//! Settings that follow a person between their devices, as JSON in the comments of two hidden playlists ([`List`]). Each
//! carries the time it was chosen and the newest wins, one by one, so two devices changing different things both get their
//! way. A name this version doesn't know is kept as it is: a newer one put it there. The answers proved against are
//! `vectors/library/synced.json` and `vectors/notes/settings.json`.
//!
//! One pass, for each list: [`note`] what's changed on this device into the last known [`Set`]; [`read`] the server's
//! comment; [`merge`] the two (the server's first); [`changes`] says what this device must take; and if the result isn't
//! what the server has, write [`Comment::next`], unless it's [`Comment::too_new`]. Straight to a device on the same Wi-Fi
//! goes a [`Comment`] with nothing before it (`connect::Message::Synced`).
//!
//! The comment is a line for each version, the current one first and up to [`KEEP`] earlier ones after it, each readable by
//! itself: if one is damaged the next is used.

#![cfg_attr(
    not(test),
    deny(
        clippy::arithmetic_side_effects,
        clippy::as_conversions,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic,
        clippy::string_slice,
        clippy::unreachable,
        clippy::unwrap_used
    )
)]

pub mod backup;
pub mod devices;
pub mod secret;

use std::collections::{BTreeMap, BTreeSet};

use crate::connect::json::{self, Value};
use crate::connect::text::{is_blank, java_order, trim};
use crate::names;

pub const VERSION: i32 = 1;
/// How many earlier versions are kept.
pub const KEEP: usize = 2;
/// Changes closer together than this count as one, so trying out colours doesn't use up the earlier versions.
pub const APART_MS: i64 = 60 * 60_000;
/// When something was chosen before settings were synced: older than any real choice.
pub const INHERITED: i64 = 1;

/// In [`List::Profile`]: whether the playlist has a picture.
pub const PICTURE: &str = "picture";
/// In [`List::Profile`]: the colour.
pub const THEME: &str = "theme";
/// In [`List::Settings`]: when each playlist was last played, an object, put together play by play.
pub const PLAYED: &str = "played";
const PLAYS: usize = 40;

/// The two lists each person's settings are kept in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    /// What others may see: the picture (it's this playlist's own) and colour.
    Profile,
    /// Everything else.
    Settings,
}

impl List {
    pub fn title(self) -> &'static str {
        match self {
            List::Profile => names::PROFILE,
            List::Settings => names::SETTINGS,
        }
    }

    pub fn public(self) -> bool {
        self == List::Profile
    }

    pub fn of(name: &str) -> Option<List> {
        [List::Profile, List::Settings].into_iter().find(|l| l.title() == trim(name))
    }
}

/// One setting: its value (null: taken back, so it's the default again) and when it was chosen.
#[derive(Debug, Clone)]
pub struct Setting {
    pub value: Value<'static>,
    pub at: i64,
}

impl PartialEq for Setting {
    fn eq(&self, other: &Setting) -> bool {
        self.at == other.at && self.value.same(&other.value)
    }
}

impl Setting {
    pub fn new(value: Value<'static>, at: i64) -> Setting {
        Setting { value, at }
    }
}

/// Settings by name.
pub type Set = BTreeMap<String, Setting>;

/// One version of someone's settings.
#[derive(Debug, Clone, PartialEq)]
pub struct Doc {
    pub v: i32,
    pub at: i64,
    pub set: Set,
}

impl Doc {
    fn parse(line: &str) -> Result<Doc, json::Error> {
        let doc = Value::parse(line)?;
        // Missing takes the default; there but wrong (or null) spoils the version.
        let number = |of: &Value<'_>, key: &str, default: i64| of.get(key).map_or(Ok(default), json::from_value);
        // Whether it's an object at all.
        json::from_value::<BTreeMap<String, json::Skip>>(&doc)?;
        let mut set = Set::new();
        if let Some(all) = doc.get("set") {
            json::from_value::<BTreeMap<String, BTreeMap<String, json::Skip>>>(all)?;
            for (name, s) in all.as_map().unwrap_or_default() {
                let value = s.get("v").cloned().map_or(Value::NULL, Value::into_owned);
                set.insert(name.to_string(), Setting { value, at: number(s, "t", 0)? });
            }
        }
        Ok(Doc { v: doc.get("v").map_or(Ok(VERSION), json::from_value)?, at: number(&doc, "at", 0)?, set })
    }

    fn write(&self) -> String {
        let set = self.set.iter().map(|(name, s)| {
            (name.clone().into(), Value::Map(vec![("v".into(), s.value.clone()), ("t".into(), Value::number(s.at))]))
        });
        let doc = vec![
            ("v".into(), Value::number(self.v.into())),
            ("at".into(), Value::number(self.at)),
            ("set".into(), Value::Map(set.collect())),
        ];
        Value::Map(doc).to_string()
    }
}

/// A list's comment, read: the settings now, and the versions before, newest first.
#[derive(Debug, Clone, PartialEq)]
pub struct Comment {
    pub now: Doc,
    pub before: Vec<Doc>,
}

impl Comment {
    pub fn parse(comment: &str) -> Option<Comment> {
        // As Kotlin splits lines: a carriage return ends one too.
        let mut docs = comment.split(['\n', '\r']).filter(|l| !is_blank(l)).filter_map(|l| Doc::parse(l).ok());
        Some(Comment { now: docs.next()?, before: docs.collect() })
    }

    /// A version this app is too old to write over.
    pub fn too_new(&self) -> bool {
        std::iter::once(&self.now).chain(&self.before).any(|d| d.v > VERSION)
    }

    pub fn write(&self) -> String {
        let docs: Vec<String> =
            std::iter::once(&self.now).chain(self.before.iter().take(KEEP)).map(Doc::write).collect();
        docs.join("\n")
    }

    /// What to write for `set`, keeping what was there.
    pub fn next(was: Option<&Comment>, set: Set, now: i64) -> Comment {
        let mut before = was.map(|w| w.before.clone()).unwrap_or_default();
        if let Some(was) = was {
            let recent = before.first().is_some_and(|b| (0..APART_MS).contains(&now.saturating_sub(b.at)));
            let chosen = chosen(&was.now.set);
            if !recent && !chosen.is_empty() && chosen != self::chosen(&set) {
                // The time a kept version carries is when it was put aside.
                before.insert(0, Doc { v: was.now.v, at: now, set: chosen });
            }
        }
        before.truncate(KEEP);
        Comment { now: Doc { v: VERSION, at: now, set }, before }
    }
}

/// Without what isn't a choice anyone would want back: what's been played, and what their devices know each other by.
fn chosen(set: &Set) -> Set {
    let is_choice = |name: &str| name != PLAYED && name != secret::NAME && !devices::is_one(name);
    set.iter().filter(|(name, _)| is_choice(name)).map(|(name, s)| (name.clone(), s.clone())).collect()
}

/// Whether any version in `comment` is from a newer Seiðr, even one whose settings this one can't read: then it's not to be
/// written over, and nothing's taken from it.
pub fn from_newer(comment: &str) -> bool {
    let newer =
        |line: &str| Value::parse(line).is_ok_and(|d| d.get("v").and_then(Value::as_long) > Some(VERSION.into()));
    comment.split(['\n', '\r']).any(newer)
}

/// Both together, the newer of each; `first`'s when they're from the same moment.
pub fn merge(first: &Set, second: &Set) -> Set {
    let mut out = first.clone();
    for (name, s) in second {
        if first.get(name).is_none_or(|f| s.at > f.at) {
            out.insert(name.clone(), s.clone());
        }
    }
    if let (Some(a), Some(b)) = (first.get(PLAYED), second.get(PLAYED)) {
        let mut all = plays(&a.value);
        for (id, at) in plays(&b.value) {
            let last = all.entry(id).or_insert(at);
            *last = at.max(*last);
        }
        out.insert(PLAYED.into(), Setting { value: plays_value(&all), at: a.at.max(b.at) });
    }
    out
}

/// [`PLAYED`]'s value: the latest 40 of `plays`, playlist to when.
pub fn plays_value(plays: &BTreeMap<String, i64>) -> Value<'static> {
    let mut all: Vec<(&String, i64)> = plays.iter().map(|(id, at)| (id, *at)).collect();
    all.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| java_order(a.0, b.0)));
    Value::Map(all.into_iter().take(PLAYS).map(|(id, at)| (id.clone().into(), Value::number(at))).collect())
}

/// What [`PLAYED`]'s value says, leaving out what isn't a time.
pub fn plays(value: &Value<'_>) -> BTreeMap<String, i64> {
    value.as_map().unwrap_or_default().iter().filter_map(|(id, at)| Some((id.to_string(), at.as_long()?))).collect()
}

/// `known` brought up to date with what this device has now (`local`: only what's been chosen). Whatever differs was
/// changed here, at `now`. `ours` says which names this device speaks for; the rest are left alone. `first_time`: nothing's
/// been synced here before, so `local`'s are old choices that give way to the server's.
pub fn note(
    known: &Set,
    local: &BTreeMap<String, Value<'static>>,
    ours: impl Fn(&str) -> bool,
    now: i64,
    first_time: bool,
) -> Set {
    let mut out = known.clone();
    let names: BTreeSet<&String> = known.keys().chain(local.keys()).collect();
    for name in names.into_iter().filter(|n| ours(n)) {
        let have = local.get(name).unwrap_or(&Value::NULL);
        let was = known.get(name);
        if was.map_or(&Value::NULL, |w| &w.value).same(have) {
            continue;
        }
        // Past what it replaces, even if this device's clock is behind.
        let past = was.map_or(0, |w| w.at).saturating_add(1);
        out.insert(
            name.clone(),
            Setting { value: have.clone(), at: if first_time { INHERITED } else { now.max(past) } },
        );
    }
    out
}

/// What this device must change to match `target`: name to new value, None for back to the default.
pub fn changes(
    local: &BTreeMap<String, Value<'static>>,
    target: &Set,
    ours: impl Fn(&str) -> bool,
) -> BTreeMap<String, Option<Value<'static>>> {
    target
        .iter()
        .filter(|(name, s)| ours(name) && !local.get(*name).unwrap_or(&Value::NULL).same(&s.value))
        .map(|(name, s)| (name.clone(), Some(s.value.clone()).filter(|v| !v.is_null())))
        .collect()
}

/// A list's settings from its comment. A profile list from before there were settings was made for its picture.
pub fn read(list: List, comment: Option<&str>) -> Set {
    match comment.and_then(Comment::parse) {
        Some(c) => c.now.set,
        None if list == List::Profile => Set::from([(PICTURE.into(), Setting::new(Value::bool(true), INHERITED))]),
        None => Set::new(),
    }
}

/// Whether someone's profile list has a picture, by its comment.
pub fn has_picture(comment: Option<&str>) -> bool {
    let set = read(List::Profile, comment);
    set.get(PICTURE).and_then(|p| p.value.as_word()).is_some_and(|w| w.eq_ignore_ascii_case("true"))
}

#[cfg(test)]
mod tests;
