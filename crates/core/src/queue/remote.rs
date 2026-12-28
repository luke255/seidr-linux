//! Changes that another device asks for, by place rather than by song (Connect's `RemoteOp`). A place that isn't there is
//! ignored or brought within the queue, as Android's player does with one.

use std::collections::HashSet;
use std::sync::Arc;

use super::{Entry, Hid, Queue, hidden};
use crate::connect::{QueueEntry, RemoteOp};
use crate::sound::next::Repeat;

fn place(n: i32) -> Option<usize> {
    usize::try_from(n).ok()
}

fn number(n: usize) -> i32 {
    i32::try_from(n).unwrap_or(i32::MAX)
}

/// What to ask of a device whose queue is `old`, so that it's `new`, one after the other. What it plays, `current`, isn't
/// touched. Songs that only moved together, as one that's dragged does, are asked for as that.
pub fn changes(old: &[Entry], new: &[Entry], current: Option<&str>) -> Vec<RemoteOp> {
    let keys = |all: &[Entry]| all.iter().map(|e| e.key.clone()).collect::<Vec<_>>();
    let (was, is) = (keys(old), keys(new));
    if let Some(op) = moved(&was, &is, current) {
        return vec![op];
    }
    fn text(all: &[String]) -> Vec<&str> {
        all.iter().map(String::as_str).collect()
    }
    let mut ops = vec![];
    for e in hidden::edits(&text(&was), &text(&is), current) {
        if e.from < e.to {
            ops.push(RemoteOp::Remove { from: number(e.from), to: number(e.to) });
        }
        if e.new_from < e.new_to {
            let entries = new[e.new_from..e.new_to].iter().map(|e| QueueEntry::clone(e)).collect();
            ops.push(RemoteOp::Add { index: number(e.from), entries });
        }
    }
    ops
}

/// The one move that makes `is` of `was`, if there is one: what differs between them has changed places as two blocks.
fn moved(was: &[String], is: &[String], current: Option<&str>) -> Option<RemoteOp> {
    if was.len() != is.len() {
        return None;
    }
    let start = was.iter().zip(is).take_while(|(a, b)| a == b).count();
    let end = was.len() - was[start..].iter().rev().zip(is[start..].iter().rev()).take_while(|(a, b)| a == b).count();
    let (a, b) = (was.get(start..end)?, is.get(start..end)?);
    let at = a.iter().position(|k| Some(k) == b.first()).filter(|at| *at > 0)?;
    if a[at..] != b[..a.len() - at] || a[..at] != b[a.len() - at..] {
        return None;
    }
    let (first, second) = (at, a.len() - at);
    let holds = |block: &[String]| block.iter().any(|k| Some(k.as_str()) == current);
    // The shorter one's what was moved, unless it's playing.
    Some(if (first <= second || holds(&a[at..])) && !holds(&a[..at]) {
        RemoteOp::Move { from: number(start), to: number(start + first), new_index: number(start + second) }
    } else {
        RemoteOp::Move { from: number(start + first), to: number(end), new_index: number(start) }
    })
}

impl Queue {
    /// Another device's queue, as it says it is. What's hidden here isn't touched.
    pub fn take_over(&mut self, all: Vec<Entry>, at: i32) {
        self.entries = all;
        self.at = place(at).unwrap_or(0).min(self.entries.len().saturating_sub(1));
    }

    /// Another queue altogether, at `at` or as near as there is. It's in the order it's to be played in, and what's shuffled
    /// is known by each one's `ctx_index`.
    pub fn replace(&mut self, all: Vec<QueueEntry>, at: i32) {
        self.empty();
        self.entries = told_apart(all);
        self.at = place(at).unwrap_or(0).min(self.entries.len().saturating_sub(1));
    }

    /// Puts `more` before the one at `to`, or at the end.
    pub fn insert(&mut self, to: i32, more: Vec<QueueEntry>) {
        let to = place(to).unwrap_or(0).min(self.entries.len());
        if !self.entries.is_empty() && to <= self.at {
            self.at += more.len();
        }
        let more = apart(self.entries.iter().map(|e| e.key.clone()).collect(), more);
        self.entries.splice(to..to, more);
    }

    /// Moves those from `from` up to but not including `to`, to `new` of what's left. False if they aren't there.
    pub fn move_range(&mut self, from: i32, to: i32, new: i32) -> bool {
        let Some((from, to)) = self.range(from, to) else { return false };
        let Some(new) = place(new).filter(|new| *new <= self.entries.len() - (to - from)) else { return false };
        let current = self.current().map(Arc::as_ptr);
        let moved: Vec<Entry> = self.entries.drain(from..to).collect();
        self.entries.splice(new..new, moved);
        if let Some(i) = current.and_then(|c| self.entries.iter().position(|e| Arc::as_ptr(e) == c)) {
            self.at = i;
        }
        from != new && from != to
    }

    /// Takes out those from `from` up to but not including `to`, the current one too if it's among them. None if there's
    /// nothing to take.
    pub fn remove_range(&mut self, from: i32, to: i32) -> Option<Hid> {
        let (from, to) = self.range(from, to).filter(|(from, to)| from < to)?;
        self.entries.drain(from..to);
        if self.at < from {
            return Some(Hid::Others);
        }
        if self.at >= to {
            self.at -= to - from;
            return Some(Hid::Others);
        }
        self.at = from;
        if from < self.entries.len() {
            return Some(Hid::Current);
        }
        if self.repeat == Repeat::All && !self.entries.is_empty() {
            self.at = 0;
            return Some(Hid::Current);
        }
        self.at = self.entries.len().saturating_sub(1);
        Some(Hid::TheRest)
    }

    fn range(&self, from: i32, to: i32) -> Option<(usize, usize)> {
        let (from, to) = (place(from)?, place(to)?);
        (from <= to && to <= self.entries.len()).then_some((from, to))
    }
}

/// Each with a key of its own: the second of two gets its place added.
pub fn told_apart(all: Vec<QueueEntry>) -> Vec<Entry> {
    apart(HashSet::new(), all)
}

/// The same, and none as one that's `seen`.
fn apart(mut seen: HashSet<String>, all: Vec<QueueEntry>) -> Vec<Entry> {
    let mut one = |(i, mut e): (usize, QueueEntry)| {
        if seen.contains(&e.key) {
            // Something may be called that already.
            let free = (i..).map(|n| format!("{}#{n}", e.key)).find(|key| !seen.contains(key));
            e.key = free.unwrap_or_default();
        }
        seen.insert(e.key.clone());
        Arc::new(e)
    };
    all.into_iter().enumerate().map(&mut one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(songs: &str, at: i32) -> Queue {
        let mut q = Queue::default();
        q.replace(entries(songs), at);
        q
    }

    fn entries(songs: &str) -> Vec<QueueEntry> {
        songs.chars().map(|c| QueueEntry::new(format!("{c}|1"), c, c)).collect()
    }

    fn is(q: &Queue) -> (String, Option<&str>) {
        (q.entries().iter().map(|e| e.song_id.as_str()).collect(), q.current().map(|e| e.song_id.as_str()))
    }

    /// Any device that's let in can send what it likes, and a list on screen can't show one twice.
    #[test]
    fn songs_put_in_by_the_same_key_are_told_apart() {
        let mut q = queue("ab", 0);
        q.insert(1, entries("abb"));
        q.insert(i32::MAX, entries("a"));
        q.insert(i32::MIN, entries("b"));
        let keys: HashSet<_> = q.entries().iter().map(|e| e.key.as_str()).collect();
        assert_eq!((is(&q), keys.len()), (("baabbba".to_owned(), Some("a")), 7));
        assert_eq!(q.current().map(|e| e.key.as_str()), Some("a|1"));
    }

    fn carried_out(old: &str, new: &str, current: &str) -> (String, usize) {
        let mut q = queue(old, 0);
        q.moved_to(&format!("{current}|1"));
        let playing = q.current().map(|e| e.key.clone());
        let to = told_apart(entries(new));
        let ops = changes(q.entries(), &to, playing.as_deref());
        for op in &ops {
            match op.clone() {
                RemoteOp::Add { index, entries } => q.insert(index, entries),
                RemoteOp::Remove { from, to } => assert_eq!(q.remove_range(from, to), Some(Hid::Others), "{old} {new}"),
                RemoteOp::Move { from, to, new_index } => assert!(q.move_range(from, to, new_index), "{old} {new}"),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(q.current().map(|e| e.key.clone()), playing, "{old} {new}");
        (q.entries().iter().map(|e| e.song_id.as_str()).collect(), ops.len())
    }

    #[test]
    fn another_device_is_asked_for_what_changed() {
        assert_eq!(carried_out("abcde", "abcde", "b"), ("abcde".into(), 0));
        // One that's dragged, either way, and the one that plays standing still.
        assert_eq!(carried_out("abcdef", "abdefc", "b"), ("abdefc".into(), 1));
        assert_eq!(carried_out("abcdef", "abfcde", "b"), ("abfcde".into(), 1));
        assert_eq!(carried_out("abcd", "bacd", "a"), ("bacd".into(), 1));
        assert_eq!(carried_out("abcd", "bacd", "b"), ("bacd".into(), 1));
        assert_eq!(carried_out("abc", "abxyc", "a"), ("abxyc".into(), 1));
        assert_eq!(carried_out("abcde", "bde", "b"), ("bde".into(), 2));
        for new in ["cfbeda", "ceadbf", "c", "xcy", "fedcba"] {
            assert_eq!(carried_out("abcdef", new, "c").0, new);
        }
    }

    #[test]
    fn a_key_thats_there_twice_is_told_apart() {
        let all = told_apart(entries("aba"));
        assert_eq!(all.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(), ["a|1", "b|1", "a|1#2"]);
    }

    #[test]
    fn a_start_that_isnt_there_is_brought_within() {
        assert_eq!(is(&queue("abc", 9)), ("abc".into(), Some("c")));
        assert_eq!(is(&queue("abc", -4)), ("abc".into(), Some("a")));
        assert_eq!(is(&queue("", 3)), (String::new(), None));
    }

    #[test]
    fn what_plays_stays_when_songs_go_in_and_move() {
        let mut q = queue("abc", 1);
        q.insert(1, entries("xy"));
        assert_eq!(is(&q), ("axybc".into(), Some("b")));
        q.insert(99, entries("z"));
        assert_eq!(is(&q), ("axybcz".into(), Some("b")));
        assert!(q.move_range(3, 5, 0));
        assert_eq!(is(&q), ("bcaxyz".into(), Some("b")));
        assert!(q.move_range(0, 1, 5));
        assert_eq!(is(&q), ("caxyzb".into(), Some("b")));
        for (from, to, new) in [(-1, 2, 0), (3, 2, 0), (0, 7, 0), (0, 2, 5), (0, 1, -1)] {
            assert!(!q.move_range(from, to, new), "{from} {to} {new}");
        }
        assert_eq!(is(&q), ("caxyzb".into(), Some("b")));
    }

    #[test]
    fn taking_out_what_plays_goes_on_to_the_next() {
        let mut q = queue("abcde", 2);
        assert_eq!(q.remove_range(0, 1), Some(Hid::Others));
        assert_eq!(is(&q), ("bcde".into(), Some("c")));
        assert_eq!(q.remove_range(1, 3), Some(Hid::Current));
        assert_eq!(is(&q), ("be".into(), Some("e")));
        assert_eq!(q.remove_range(1, 2), Some(Hid::TheRest));
        assert_eq!(is(&q), ("b".into(), Some("b")));
        assert_eq!(q.remove_range(0, 1), Some(Hid::TheRest));
        assert_eq!(is(&q), (String::new(), None));
        assert_eq!(q.remove_range(0, 1), None);
    }

    #[test]
    fn whatevers_asked_there_is_always_a_place() {
        let mut n = 7u32;
        let mut roll = |m: i32| {
            n = n.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (n >> 8) as i32 % (m + 4) - 2
        };
        let mut q = queue("abcdef", 3);
        for _ in 0..5_000 {
            let len = q.entries().len() as i32;
            match roll(4) {
                0 => q.insert(roll(len), entries("mn")),
                1 => drop(q.move_range(roll(len), roll(len), roll(len))),
                2 => drop(q.remove_range(roll(len), roll(len))),
                3 => q.replace(entries("abcdef"), roll(8)),
                _ => {}
            }
            assert_eq!(q.current().is_some(), !q.is_empty());
        }
    }
}
