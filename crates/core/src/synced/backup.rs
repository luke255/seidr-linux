//! A file of somebody's settings (Settings → Back up settings): what follows them between devices, written as in their lists on
//! the server, and this device's own by plain names. Seiðr for Android reads and writes the same file, so a name means the same
//! in both, and one that isn't known is passed over.

use std::collections::{BTreeMap, BTreeSet};

use super::{Doc, PICTURE, PLAYED, Set, devices, plays, plays_value, secret};
use crate::connect::json::Value;
use crate::featured;

const KIND: &str = "settings";
const VERSION: i64 = 1;
/// More than anybody's could be.
pub const MAX_FILE: usize = 4 * 1024 * 1024;

pub type Here = BTreeMap<String, Value<'static>>;

#[derive(Debug, Clone, PartialEq)]
pub struct Backup {
    pub at: i64,
    pub set: Set,
    pub here: Here,
}

/// Never what devices know each other by, nor whether there's a picture: that's in the playlist, not here.
fn kept(name: &str) -> bool {
    name != secret::NAME && name != PICTURE && !devices::is_one(name)
}

/// The playlist a setting is about.
fn about(name: &str) -> Option<&str> {
    ["sort.", featured::SEASON, featured::FEATURE].into_iter().find_map(|of| name.strip_prefix(of))
}

impl Backup {
    pub fn write(&self) -> String {
        let set = self.set.iter().filter(|(name, _)| kept(name)).map(|(n, s)| (n.clone(), s.clone())).collect();
        let doc = Doc { v: 1, at: self.at, set }.write();
        let set = Value::parse(&doc).ok().and_then(|d| d.get("set").cloned()).map(Value::into_owned);
        let here = self.here.iter().map(|(name, v)| (name.clone().into(), v.clone())).collect();
        let all = vec![
            ("seidr".into(), Value::text(KIND)),
            ("v".into(), Value::number(VERSION)),
            ("at".into(), Value::number(self.at)),
            ("set".into(), set.unwrap_or(Value::Map(vec![]))),
            ("here".into(), Value::Map(here)),
        ];
        Value::Map(all).to_string()
    }

    /// None if it isn't one, or is a newer version's.
    pub fn read(text: &str) -> Option<Backup> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let all = Value::parse(text).ok()?;
        let version = all.get("v").map_or(Some(VERSION), Value::as_long)?;
        if all.get("seidr").and_then(Value::as_text) != Some(KIND) || !(1..=VERSION).contains(&version) {
            return None;
        }
        let Doc { at, set, .. } = Doc::parse(text).ok()?;
        let here = all.get("here").and_then(Value::as_map).unwrap_or_default();
        let here = here.iter().map(|(name, v)| (name.to_string(), v.clone().into_owned())).collect();
        Some(Backup { at, set, here })
    }

    /// What to change, as another device's news would be: None is back to the default. `playlists`: those there are, if
    /// that's known.
    pub fn changes(&self, playlists: Option<&BTreeSet<String>>) -> BTreeMap<String, Option<Value<'static>>> {
        let there = |id: &str| playlists.is_none_or(|all| all.contains(id));
        let set = self.set.iter().filter(|(name, _)| kept(name) && about(name).is_none_or(there));
        set.map(|(name, s)| {
            let value = if name == PLAYED {
                plays_value(&plays(&s.value).into_iter().filter(|(id, _)| there(id)).collect())
            } else {
                s.value.clone()
            };
            (name.clone(), Some(value).filter(|v| !v.is_null()))
        })
        .collect()
    }

    pub fn on(&self, name: &str) -> Option<bool> {
        match self.here.get(name)? {
            Value::Bare(b) if b == "true" => Some(true),
            Value::Bare(b) if b == "false" => Some(false),
            _ => None,
        }
    }

    /// It says there was no choice, which isn't the same as not saying.
    pub fn unset(&self, name: &str) -> bool {
        self.here.get(name).is_some_and(Value::is_null)
    }

    pub fn number(&self, name: &str) -> Option<i64> {
        self.here.get(name)?.as_long()
    }

    pub fn texts(&self, name: &str) -> Option<BTreeSet<String>> {
        Some(self.here.get(name)?.as_list()?.iter().filter_map(Value::as_text).map(str::to_owned).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::super::Setting;
    use super::*;

    /// The same one is read in Android's tests.
    const FILE: &str = concat!(
        r#"{"seidr":"settings","v":1,"at":1798761600000,"set":{"advanced_settings":{"v":true,"t":5},"played":{"v":{"p1":10,"gone":20},"t":20},"#,
        r#""sort.gone":{"v":"title","t":3},"sort.p1":{"v":"title","t":3},"theme":{}},"here":{"replay_gain":null,"vis_loved":["a/b.milk"],"wifi_only":false}}"#
    );

    fn names(b: &Backup, playlists: Option<&BTreeSet<String>>) -> String {
        b.changes(playlists).into_keys().collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn it_reads_back_as_it_was_written() {
        let b = Backup::read(FILE).expect("one");
        assert_eq!(b.at, 1_798_761_600_000);
        assert_eq!(Backup::read(&b.write()).as_ref().map(|b| &b.set), Some(&b.set));
        assert!(b.write().contains(r#""theme":{"v":null,"t":0}"#), "{}", b.write());
        assert_eq!((b.on("wifi_only"), b.on("replay_gain"), b.on("a newer one's")), (Some(false), None, None));
        assert_eq!(b.texts("vis_loved"), Some(["a/b.milk".to_owned()].into()));
    }

    #[test]
    fn whats_the_default_in_it_is_put_back_and_playlists_that_are_gone_stay_gone() {
        let b = Backup::read(FILE).expect("one");
        assert_eq!(names(&b, None), "advanced_settings played sort.gone sort.p1 theme");
        assert_eq!(b.changes(None)["theme"], None);
        let there = ["p1".to_owned()].into();
        assert_eq!(names(&b, Some(&there)), "advanced_settings played sort.p1 theme");
        let played = b.changes(Some(&there))["played"].clone().expect("one");
        assert_eq!(plays(&played), [("p1".to_owned(), 10)].into());
    }

    #[test]
    fn what_devices_know_each_other_by_is_never_in_it_nor_taken_from_one() {
        let theme = Set::from([("theme".into(), Setting::new(Value::text("red"), 1))]);
        let mut set = devices::put(&secret::make(&theme, &[7; 32], 1), "d1", &"f".repeat(64), 1);
        set.insert(PICTURE.into(), Setting::new(Value::bool(true), 1));
        assert_eq!(set.len(), 4);
        let b = Backup { at: 1, set, here: Here::new() };
        assert_eq!(names(&b, None), "theme");
        assert_eq!(Backup::read(&b.write()).expect("one").set.len(), 1);
    }

    #[test]
    fn anything_else_isnt_one() {
        let newer = FILE.replace(r#""v":1,"at""#, r#""v":2,"at""#);
        let cut = &FILE[..FILE.len() - 1];
        for text in ["", "{}", "[]", "null", r#"{"v":1,"at":5,"set":{}}"#, &newer, cut] {
            assert_eq!(Backup::read(text), None, "{text}");
        }
    }
}
