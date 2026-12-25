//! lrclib.net's replies: which of them is the song, and its lyrics.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::lyrics::{Line, Lyrics};

/// What it's asked with, which is all that's ever sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Song {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub seconds: i64,
}

impl Song {
    /// Names the file its lyrics are kept in.
    pub fn key(&self) -> String {
        let all = [&self.title, &self.artist, &self.album, &self.seconds.to_string()].map(String::as_str).join("\0");
        crate::server::hex(&Sha256::digest(all.to_lowercase())[..16])
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Entry {
    pub track_name: Option<String>,
    pub artist_name: Option<String>,
    pub duration: Option<f64>,
    pub plain_lyrics: Option<String>,
    pub synced_lyrics: Option<String>,
}

/// Another recording is timed differently, and may be sung differently.
const SAME_SECONDS: f64 = 3.0;

impl Entry {
    /// The timed ones, else the plain.
    pub fn lyrics(&self) -> Option<Lyrics> {
        self.synced_lyrics.as_deref().and_then(synced).or_else(|| Lyrics::text(self.plain_lyrics.as_deref()?))
    }

    fn off_by(&self, song: &Song) -> f64 {
        (self.duration.unwrap_or(0.0) - song.seconds as f64).abs()
    }

    fn is(&self, song: &Song) -> bool {
        let name = |s: &str| s.trim().to_lowercase();
        let (title, artist) =
            (name(self.track_name.as_deref().unwrap_or("")), name(self.artist_name.as_deref().unwrap_or("")));
        let wanted = name(&song.artist);
        title == name(&song.title)
            && !artist.is_empty()
            && (artist.contains(&wanted) || wanted.contains(&artist))
            && self.off_by(song) <= SAME_SECONDS
    }
}

/// The same song: its title and artist, and about as long. Timed lyrics first, then the closest in length.
pub fn pick(found: Vec<Entry>, song: &Song) -> Option<Entry> {
    let mut ok: Vec<(bool, f64, Entry)> = found
        .into_iter()
        .filter(|e| e.is(song))
        .filter_map(|e| Some((!e.lyrics()?.synced, e.off_by(song), e)))
        .collect();
    ok.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    ok.into_iter().next().map(|(_, _, e)| e)
}

/// `[1:02.5]` or `[1:02]` at the start, in ms, and what's after it.
fn time(s: &str) -> Option<(i64, &str)> {
    let (tag, rest) = s.strip_prefix('[')?.split_once(']')?;
    let (minutes, seconds) = tag.split_once(':')?;
    let (seconds, part) = seconds.split_once(['.', ':']).map_or((seconds, None), |(s, p)| (s, Some(p)));
    let number = |s: &str| s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse::<i64>().ok())?;
    let part = match part {
        Some(p) => number(&format!("{:0<3}", number(p).map(|_| p)?)[..3])?,
        None => 0,
    };
    let whole = number(minutes)?.checked_mul(60)?.checked_add(number(seconds)?)?.checked_mul(1000)?;
    Some((whole.checked_add(part)?, rest))
}

/// An LRC file's timed lines. None if there are none worth showing.
pub fn synced(lrc: &str) -> Option<Lyrics> {
    let mut lines = vec![];
    for raw in lrc.lines() {
        let (mut starts, mut rest) = (vec![], raw.trim());
        while let Some((start, after)) = time(rest) {
            starts.push(start);
            rest = after;
        }
        lines.extend(starts.into_iter().map(|start| Line { start: Some(start), text: rest.trim().to_owned() }));
    }
    lines.sort_by_key(|l| l.start);
    lines.iter().any(|l| !l.is_note()).then_some(Lyrics { lines, synced: true })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song() -> Song {
        Song { title: "Tide".into(), artist: "The Gulls".into(), album: "Harbour".into(), seconds: 200 }
    }

    fn entry(title: &str, artist: &str, seconds: f64, timed: bool) -> Entry {
        Entry {
            track_name: Some(title.into()),
            artist_name: Some(artist.into()),
            duration: Some(seconds),
            plain_lyrics: (!timed).then(|| "a".into()),
            synced_lyrics: timed.then(|| "[00:01.00]a".into()),
        }
    }

    #[test]
    fn timed_lines_are_read_in_order_however_theyre_written() {
        let l =
            synced("[ar:The Gulls]\n[00:12.50] second\n[00:01.234]first\n[01:00][02:00.5] again\n").expect("lyrics");
        let lines: Vec<_> = l.lines.iter().map(|l| (l.start.expect("timed"), l.text.as_str())).collect();
        assert!(l.synced);
        assert_eq!(lines, [(1_234, "first"), (12_500, "second"), (60_000, "again"), (120_500, "again")]);
    }

    #[test]
    fn nothing_to_sing_is_no_lyrics() {
        assert_eq!(synced("[00:01.00]\n"), None);
        let none: Entry =
            serde_json::from_str(r#"{"instrumental":true,"plainLyrics":null,"syncedLyrics":null}"#).expect("reads");
        assert_eq!(none.lyrics(), None);
        assert_eq!(Entry { plain_lyrics: Some(" ".into()), ..Entry::default() }.lyrics(), None);
        let l = Entry { plain_lyrics: Some("a\n\nb".into()), ..Entry::default() }.lyrics().expect("plain");
        assert_eq!((l.synced, l.lines.len()), (false, 3));
    }

    #[test]
    fn only_the_same_song_will_do_timed_if_there_is_one() {
        let plain = entry("tide", "The Gulls", 200.4, false);
        let timed = entry("Tide", "The Gulls, Guest", 202.0, true);
        let live = entry("Tide", "The Gulls", 260.0, true);
        let other = entry("Tide", "Someone Else", 200.0, true);
        let of = |all: &[&Entry]| pick(all.iter().map(|e| (*e).clone()).collect(), &song());
        assert_eq!(of(&[&other, &live, &plain, &timed]), Some(timed));
        assert_eq!(of(&[&other, &live, &plain]), Some(plain));
        assert_eq!(of(&[&other, &live]), None);
    }

    #[test]
    fn whats_kept_reads_back_under_a_name_of_its_own() {
        let e = entry("Tide", "The Gulls", 200.0, true);
        let text = serde_json::to_string(&e).expect("writes");
        assert_eq!(serde_json::from_str::<Entry>(&text).expect("reads"), e);
        assert_eq!(song().key(), Song { title: "TIDE".into(), ..song() }.key());
        assert_ne!(song().key(), Song { seconds: 201, ..song() }.key());
    }
}
