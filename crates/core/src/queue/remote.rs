//! Changes that another device asks for, by place rather than by song (Connect's `RemoteOp`). A place that isn't there is
//! ignored or brought within the queue, as Android's player does with one.

use std::sync::Arc;

use super::{Entry, Hid, Queue};
use crate::connect::QueueEntry;
use crate::sound::next::Repeat;

fn place(n: i32) -> Option<usize> {
    usize::try_from(n).ok()
}

impl Queue {
    /// Another queue altogether, at `at` or as near as there is. It's in the order it's to be played in, and what's shuffled
    /// is known by each one's `ctx_index`.
    pub fn replace(&mut self, all: Vec<QueueEntry>, at: i32) {
        self.empty();
        self.entries = all.into_iter().map(Arc::new).collect();
        self.at = place(at).unwrap_or(0).min(self.entries.len().saturating_sub(1));
    }

    /// Puts `more` before the one at `to`, or at the end.
    pub fn insert(&mut self, to: i32, more: Vec<QueueEntry>) {
        let to = place(to).unwrap_or(0).min(self.entries.len());
        if !self.entries.is_empty() && to <= self.at {
            self.at += more.len();
        }
        self.entries.splice(to..to, more.into_iter().map(Arc::new));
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
