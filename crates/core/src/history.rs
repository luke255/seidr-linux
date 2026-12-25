//! Playlists' earlier versions: which are kept, for how long, and how one differs from another.

use std::collections::HashMap;

use jiff::civil::Date;

use crate::kids::is_kids_list;
use crate::names::{is_bad_list, is_hidden};
use crate::server::model::Playlist;
use crate::wrapped;

/// Of each playlist.
pub const KEEP: u32 = 30;
pub const MAX_AGE_MS: i64 = 90 * 24 * 60 * 60 * 1000;

/// Whether its songs are. A smart one's come from its rules, and those are kept instead.
pub fn keeps(p: &Playlist, today: Date) -> bool {
    !p.readonly && keeps_rules(&p.name) && wrapped::read(p, today).is_none() && !wrapped::is_ours(p)
}

/// Never the lists Seiðr keeps for itself.
pub fn keeps_rules(name: &str) -> bool {
    !is_bad_list(name) && !is_kids_list(name) && !is_hidden(name)
}

/// How many songs a version has that aren't there `now`, and how many are there that it hasn't. Each copy counts.
pub fn diff(version: &[String], now: &[String]) -> (usize, usize) {
    let mut left = HashMap::<&String, usize>::new();
    now.iter().for_each(|id| *left.entry(id).or_default() += 1);
    let mut missing = 0;
    for id in version {
        match left.get_mut(id).filter(|n| **n > 0) {
            Some(n) => *n -= 1,
            None => missing += 1,
        }
    }
    (missing, left.values().sum())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_copy_counts() {
        let ids = |s: &str| s.chars().map(String::from).collect::<Vec<_>>();
        assert_eq!(diff(&ids("aab"), &ids("ac")), (2, 1));
        assert_eq!(diff(&ids("ab"), &ids("ba")), (0, 0));
    }

    #[test]
    fn whats_left_out() {
        let p = |name: &str, readonly| Playlist { name: name.into(), readonly, ..Playlist::default() };
        let today = jiff::civil::date(2026, 12, 25);
        assert!(keeps(&p("Mix", false), today));
        assert!(!keeps(&p("Mix", true), today));
        for name in ["bad: Songs", "Seidr: Kids Approved", "Seidr: Queue"] {
            assert!(!keeps(&p(name, false), today) && !keeps_rules(name), "{name}");
        }
        let year = Playlist {
            owner: Some("robin".into()),
            comment: Some(r#"{"by":"seidr","wrapped":1,"minutes":5}"#.into()),
            ..p(&wrapped::name_for(2026, "robin"), false)
        };
        assert!(!keeps(&year, today));
    }
}
