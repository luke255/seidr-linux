//! A playlist edit, put to the list as it is on the server now. Subsonic removes by position, which is safe only against
//! a list fetched moments ago, and it can't move a song, so a reorder sends the whole list.

use std::collections::HashMap;

use super::model::PlaylistFetch;
use super::trust::StrictReply;

/// What somebody did to a playlist, kept as they meant it: it's put to the list as it is by the time it's sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    Add {
        song: String,
    },
    Remove {
        song: String,
        /// Where the user saw it, to choose between two of the same.
        hint: Option<i64>,
    },
    Rename {
        name: String,
    },
}

/// Whether `edit` is still to be sent, to a playlist that's called `name` and has `songs` now. An answer can get lost after
/// the server has done as it was asked, so what's returned (how often the song is there, or the name) is kept from before
/// an edit is sent until it's known what came of it; `tried` is that, from last time. None: it has arrived, or somebody's
/// renamed it since.
pub fn still_to_send(edit: &Edit, tried: Option<&str>, name: &str, songs: &[String]) -> Option<String> {
    let copies = |song: &String| songs.iter().filter(|s| *s == song).count();
    let before = || tried.and_then(|t| t.parse::<usize>().ok());
    match edit {
        Edit::Add { song } => {
            Some(copies(song)).filter(|now| before().is_none_or(|before| *now <= before)).map(|n| n.to_string())
        }
        Edit::Remove { song, .. } => {
            Some(copies(song)).filter(|now| before().is_none_or(|before| *now >= before)).map(|n| n.to_string())
        }
        Edit::Rename { name: new } => {
            (name != new && tried.is_none_or(|before| before == name)).then(|| name.to_owned())
        }
    }
}

/// A playlist's songs, in order, fetched just now and all there. Positions worked out from anything less would hit the
/// wrong song, and a song past the cut would look already gone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Whole(Vec<String>);

impl Whole {
    /// None if songs are missing from the reply: ask again later, and keep the edit.
    pub fn of(reply: impl StrictReply<Of = PlaylistFetch>) -> Option<Whole> {
        let p = reply.into_reply();
        (p.tracks.len() == p.song_count).then(|| Whole(p.tracks.into_iter().map(|t| t.id).collect()))
    }

    pub fn songs(&self) -> &[String] {
        &self.0
    }
}

/// Where to remove `song` from: at `hint` (where the user saw it) if it's still there, or else the nearest copy. None when
/// it's already gone.
pub fn remove_index(fresh: &Whole, song: &str, hint: Option<i64>) -> Option<usize> {
    let hint = hint.unwrap_or(0);
    // The first of two as near, so the hint itself always wins.
    let at = fresh.0.iter().enumerate().filter(|(_, s)| *s == song).map(|(i, _)| i);
    at.min_by_key(|i| (*i as i64).saturating_sub(hint).unsigned_abs())
}

/// Undoes an add: the last copy of each, as an add goes on the end. In ascending order.
pub fn undo_add(fresh: &Whole, added: &[String]) -> Vec<usize> {
    let mut left: HashMap<&str, usize> = HashMap::new();
    for a in added {
        *left.entry(a).or_default() += 1;
    }
    let mut out = Vec::new();
    for (i, s) in fresh.0.iter().enumerate().rev() {
        if let Some(n) = left.get_mut(s.as_str()).filter(|n| **n > 0) {
            *n -= 1;
            out.push(i);
        }
    }
    out.reverse();
    out
}

/// One song moved, if the list is still exactly what the user saw. None is a conflict.
pub fn move_song(fresh: &Whole, seen: &[String], from: usize, to: usize) -> Option<Vec<String>> {
    if fresh.0 != seen || from >= seen.len() || to >= seen.len() {
        return None;
    }
    let mut out = seen.to_vec();
    let song = out.remove(from);
    out.insert(to, song);
    Some(out)
}

/// The order to send, if the list is still exactly what the user saw and `desired` has the same songs. None is a conflict.
pub fn reorder(fresh: &Whole, seen: &[String], desired: Vec<String>) -> Option<Vec<String>> {
    (fresh.0 == seen && same_songs(&desired, seen)).then_some(desired)
}

/// Undoes a remove, once the song has been added back on the end: the order to restore, if the list holds exactly the songs
/// it did. None when it's already in place, or something else changed (the song then stays on the end).
pub fn undo_remove(fresh: &Whole, before: Vec<String>) -> Option<Vec<String>> {
    (fresh.0 != before && same_songs(&fresh.0, &before)).then_some(before)
}

fn same_songs(a: &[String], b: &[String]) -> bool {
    let sorted = |l: &[String]| {
        let mut l = l.to_vec();
        l.sort_unstable();
        l
    };
    sorted(a) == sorted(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_that_may_have_arrived_isnt_done_twice() {
        let list = |s: &str| s.chars().map(String::from).collect::<Vec<_>>();
        let add = Edit::Add { song: "a".into() };
        let remove = Edit::Remove { song: "a".into(), hint: None };
        for (edit, tried, now, sent) in [
            (&add, None, "aab", Some("2")),
            // It got there, or it didn't.
            (&add, Some("1"), "aba", None),
            (&add, Some("1"), "abc", Some("1")),
            (&add, Some("2"), "a", Some("1")),
            (&remove, None, "aba", Some("2")),
            (&remove, Some("2"), "ab", None),
            (&remove, Some("2"), "aba", Some("2")),
            (&remove, Some("1"), "bc", None),
        ] {
            assert_eq!(still_to_send(edit, tried, "P", &list(now)).as_deref(), sent, "{edit:?} {tried:?} {now}");
        }
        let rename = Edit::Rename { name: "New".into() };
        for (tried, now, sent) in [
            (None, "Old", Some("Old")),
            (None, "New", None),
            (Some("Old"), "New", None),
            (Some("Old"), "Old", Some("Old")),
            // Somebody has called it something else since, and theirs is the later.
            (Some("Old"), "Theirs", None),
        ] {
            assert_eq!(still_to_send(&rename, tried, now, &[]).as_deref(), sent, "{tried:?} {now}");
        }
    }
}
