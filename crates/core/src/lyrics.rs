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

impl Lyrics {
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
        let text = lyrics?.value?.replace("\r\n", "\n").replace('\r', "\n");
        let text = text.trim();
        (!text.is_empty()).then(|| Lyrics {
            lines: text.lines().map(|l| Line { start: None, text: l.trim_end().to_owned() }).collect(),
            synced: false,
        })
    }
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
}
