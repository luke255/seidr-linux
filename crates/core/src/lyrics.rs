//! One song's lyrics, ready to show.

use crate::server::model::{PlainLyrics, StructuredLyrics};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lyrics {
    pub lines: Vec<Line>,
    /// Every line has a time, and they're in order of it.
    pub synced: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// Milliseconds, with the file's own offset already applied.
    pub start: Option<i64>,
    pub text: String,
}

/// An intro shorter than this goes without a note.
const MIN_INTRO: i64 = 5_000;
/// The shortest blank line in a file that keeps its note.
const MIN_BLANK: i64 = 4_000;
/// The least silence after a line's (guessed) singing that gets a note.
const MIN_BREAK: i64 = 6_000;

impl Line {
    /// The music goes on without singing: shown as a note.
    pub fn is_note(&self) -> bool {
        self.text.trim().is_empty()
    }

    fn at(&self) -> i64 {
        self.start.unwrap_or(0)
    }

    /// When its singing ends, at a generous guess: near the 75th centile of a real library.
    fn sung_to(&self) -> i64 {
        self.at() + (3_000 + 100 * self.text.trim().chars().count() as i64).min(9_000)
    }
}

impl Lyrics {
    /// The line being sung `at` ms in, if one is. A note that comes first is lit from the very start, even when a timing
    /// nudge puts that below zero.
    pub fn line_at(&self, at: i64) -> Option<usize> {
        if !self.synced {
            return None;
        }
        if self.lines.first().is_some_and(|l| l.is_note() && at < l.at()) {
            return Some(0);
        }
        self.lines.partition_point(|l| l.at() <= at).checked_sub(1)
    }

    /// With a note (a blank line) wherever the music goes on without singing but the file doesn't say so: a long intro, a
    /// long gap after a line, and a long outro if the song's `length` in ms is known. The file's own blank lines stay only
    /// if they're long enough to be read, and several in a row become one.
    pub fn with_breaks(&self, length: Option<i64>) -> Lyrics {
        let length = length.filter(|l| *l > 0);
        let mut out = Vec::with_capacity(self.lines.len() + 4);
        if !self.synced {
            return self.clone();
        }
        let note = |at| Line { start: Some(at), text: String::new() };
        if self.lines.first().is_some_and(|l| !l.is_note() && l.at() >= MIN_INTRO) {
            out.push(note(0));
        }
        for (i, line) in self.lines.iter().enumerate() {
            let after = &self.lines[i + 1..];
            if line.is_note() {
                let until = after.iter().find(|l| !l.is_note()).map(Line::at).or(length);
                if out.last().is_some_and(Line::is_note) || until.is_some_and(|u| u - line.at() < MIN_BLANK) {
                    continue;
                }
                out.push(line.clone());
                continue;
            }
            out.push(line.clone());
            // A blank line next says where the singing stops better than a guess.
            let next = match after.first() {
                Some(next) if next.is_note() => None,
                Some(next) => Some(next.at()),
                None => length,
            };
            if next.is_some_and(|next| next - line.sung_to() >= MIN_BREAK) {
                out.push(note(line.sung_to()));
            }
        }
        Lyrics { lines: out, synced: true }
    }

    /// Nothing to sing `at` ms in, nor for `for_ms` after it. Never known of lyrics without times. For [`Self::with_breaks`].
    pub fn quiet_at(&self, at: i64, for_ms: i64) -> bool {
        if !self.synced {
            return false;
        }
        let now = self.line_at(at);
        now.is_none_or(|i| self.lines[i].is_note())
            && self.lines.get(now.map_or(0, |i| i + 1)).is_none_or(|next| next.at() - at >= for_ms)
    }

    /// Whole seconds, rounded up, until the line after the note at `i`. None if it isn't a note, or nothing follows.
    pub fn countdown(&self, i: usize, at: f64) -> Option<i64> {
        self.lines.get(i).filter(|l| l.is_note())?;
        let next = self.lines.get(i + 1)?.at() as f64;
        Some((((next - at) / 1000.0).ceil() as i64).max(0))
    }

    /// One of the server's sets: the first timed throughout, else the first with any words. None if there's nothing
    /// to show. A positive offset makes lines come sooner, as in LRC.
    pub fn pick(sets: Vec<StructuredLyrics>) -> Option<Lyrics> {
        let timed = |s: &StructuredLyrics| s.synced && s.line.iter().all(|l| l.start.is_some());
        let mut usable: Vec<_> =
            sets.into_iter().filter(|s| s.line.iter().any(|l| !l.value.trim().is_empty())).collect();
        if usable.is_empty() {
            return None;
        }
        let set = usable.swap_remove(usable.iter().position(timed).unwrap_or(0));
        let synced = timed(&set);
        let start = |at: Option<i64>| at.filter(|_| synced).map(|at| at.saturating_sub(set.offset));
        let mut lines: Vec<_> =
            set.line.iter().map(|l| Line { start: start(l.start), text: l.value.trim_end().to_owned() }).collect();
        lines.sort_by_key(|l| l.start);
        Some(Lyrics { lines, synced })
    }

    pub fn plain(lyrics: Option<PlainLyrics>) -> Option<Lyrics> {
        Self::text(&lyrics?.value?)
    }

    /// Without times. None if there's nothing to read.
    pub fn text(text: &str) -> Option<Lyrics> {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let text = text.trim();
        (!text.is_empty()).then(|| Lyrics {
            lines: text.lines().map(|l| Line { start: None, text: l.trim_end().to_owned() }).collect(),
            synced: false,
        })
    }
}

/// 07, 59, then 1:00, 12:05.
pub fn countdown_text(seconds: i64) -> String {
    if seconds > 59 { format!("{}:{:02}", seconds / 60, seconds % 60) } else { format!("{seconds:02}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::model::LyricLine;

    fn set(synced: bool, offset: i64, lines: &[(Option<i64>, &str)]) -> StructuredLyrics {
        let line = lines.iter().map(|(start, v)| LyricLine { start: *start, value: (*v).into() }).collect();
        StructuredLyrics { lang: None, synced, offset, line }
    }

    fn texts(l: &Lyrics) -> Vec<(Option<i64>, &str)> {
        l.lines.iter().map(|l| (l.start, l.text.as_str())).collect()
    }

    #[test]
    fn timed_beats_plain_and_blank_sets_dont_count() {
        let sets = vec![
            set(true, 0, &[(Some(0), " ")]),
            set(false, 0, &[(None, "plain")]),
            set(true, 100, &[(Some(2000), "two "), (Some(1000), "one")]),
        ];
        let l = Lyrics::pick(sets).expect("lyrics");
        assert!(l.synced);
        assert_eq!(texts(&l), [(Some(900), "one"), (Some(1900), "two")]);
    }

    #[test]
    fn a_set_timed_only_in_part_is_plain() {
        let l = Lyrics::pick(vec![set(true, 0, &[(Some(5000), "b"), (None, "a")])]).expect("lyrics");
        assert!(!l.synced);
        assert_eq!(texts(&l), [(None, "b"), (None, "a")]);
    }

    #[test]
    fn nothing_worth_showing() {
        assert_eq!(Lyrics::pick(vec![]), None);
        assert_eq!(Lyrics::pick(vec![set(false, 0, &[(None, "")])]), None);
        assert_eq!(Lyrics::plain(None), None);
        assert_eq!(Lyrics::plain(Some(PlainLyrics { value: Some(" \n".into()), ..PlainLyrics::default() })), None);
    }

    #[test]
    fn plain_lyrics_by_line() {
        let l = Lyrics::plain(Some(PlainLyrics { value: Some("\r\na \r\n\rb\n".into()), ..PlainLyrics::default() }));
        assert_eq!(texts(&l.expect("lyrics")), [(None, "a"), (None, ""), (None, "b")]);
    }

    fn timed(lines: &[(i64, &str)]) -> Lyrics {
        let line = |(start, text): &(i64, &str)| Line { start: Some(*start), text: (*text).into() };
        Lyrics { lines: lines.iter().map(line).collect(), synced: true }
    }

    fn starts(l: &Lyrics) -> Vec<i64> {
        l.lines.iter().map(Line::at).collect()
    }

    #[test]
    fn the_line_being_sung() {
        let l = timed(&[(1000, "a"), (2000, "c"), (3000, "b")]);
        assert_eq!([999, 1000, 2999, 60_000].map(|at| l.line_at(at)), [None, Some(0), Some(1), Some(2)]);
        assert_eq!(Lyrics::text("one").and_then(|l| l.line_at(5000)), None);
    }

    #[test]
    fn notes_go_in_after_a_long_gap() {
        // "short" is sung for about 3.5 s, then 20 s of music.
        let l = timed(&[(6_000, "short"), (26_000, "next")]).with_breaks(None);
        assert_eq!(texts(&l), [(Some(0), ""), (Some(6_000), "short"), (Some(9_500), ""), (Some(26_000), "next")]);
        assert_eq!(timed(&[(1_000, "one"), (5_000, "two"), (14_000, "three")]).with_breaks(None).lines.len(), 3);
    }

    #[test]
    fn the_files_own_blank_lines() {
        let l = timed(&[(1_000, "one"), (4_000, ""), (5_000, ""), (30_000, "two")]).with_breaks(None);
        assert_eq!(starts(&l), [1_000, 4_000, 30_000]);
        // From a real song: a 0.4 s blank between verses, and a 14.8 s one for the break.
        let l = timed(&[(46_860, "verse"), (49_570, ""), (49_960, "chorus"), (81_200, ""), (96_030, "verse two")]);
        assert_eq!(starts(&l.with_breaks(None)), [0, 46_860, 49_960, 81_200, 96_030]);
    }

    #[test]
    fn an_outro_needs_the_songs_length() {
        let l = timed(&[(1_000, "last")]);
        assert_eq!(l.with_breaks(None).lines.len(), 1);
        assert_eq!(starts(&l.with_breaks(Some(60_000))), [1_000, 4_400]);
        let plain = Lyrics::text("a").expect("lyrics");
        assert_eq!(plain.with_breaks(Some(60_000)), plain);
    }

    #[test]
    fn quiet_only_in_a_break_with_time_left() {
        // An intro to 6 s, "short" to 9.5 s, music to 26 s, "last" to 30 s, and 20 s of outro.
        let l = timed(&[(6_000, "short"), (26_000, "last")]).with_breaks(Some(50_000));
        for (at, quiet) in [
            (0, true),
            (4_000, false),
            (7_000, false),
            (10_000, true),
            (23_000, true),
            (23_001, false),
            (27_000, false),
            (40_000, true),
        ] {
            assert_eq!(l.quiet_at(at, 3_000), quiet, "{at}");
        }
        // Too short an intro for a note.
        assert!(timed(&[(4_000, "one")]).quiet_at(500, 3_000));
        assert!(!Lyrics::text("a").expect("lyrics").quiet_at(0, 0));
    }

    #[test]
    fn a_first_note_is_lit_before_zero() {
        let l = timed(&[(10_000, "first")]);
        assert_eq!((l.with_breaks(None).line_at(-2_000), l.line_at(-2_000)), (Some(0), None));
    }

    #[test]
    fn counting_down_to_the_next_line() {
        let l = timed(&[(0, ""), (20_000, "one"), (30_000, "")]);
        assert_eq!([0.0, 100.0, 19_500.0, 20_100.0].map(|at| l.countdown(0, at)), [20, 20, 1, 0].map(Some));
        assert_eq!((l.countdown(1, 0.0), l.countdown(2, 0.0)), (None, None));
        assert_eq!([7, 59, 60, 725].map(countdown_text), ["07", "59", "1:00", "12:05"]);
    }
}
