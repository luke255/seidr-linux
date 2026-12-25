//! What's accepted as a downloaded song, what its file's called, and how far a batch of them has got. Android's
//! `DownloadRules`, `MusicFiles` and `BatchTracker`, with their tests.

use std::collections::{HashMap, HashSet};

use crate::sync::{Download, DownloadState};

/// What to do with a reply before its body's read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Start {
    /// Keep the body, after what's there already or instead of it.
    Write {
        append: bool,
    },
    /// The part is the whole song already, or longer: throw it away and ask again.
    Restart,
    Fail(String),
}

/// `have`: how much of it was here already, and asked to be gone on from.
pub fn start(status: u16, kind: Option<&str>, have: u64) -> Start {
    match status {
        416 if have > 0 => Start::Restart,
        200..=299 if is_envelope(kind) => Start::Fail("server sent an error, not the file".into()),
        // A sign-in page, or somebody else's error.
        200..=299 if bare(kind).as_deref() == Some("text/html") => Start::Fail("a web page, not the file".into()),
        // 200: it doesn't do ranges, or the file has changed.
        200..=299 => Start::Write { append: status == 206 && have > 0 },
        _ => Start::Fail(format!("HTTP {status}")),
    }
}

fn bare(kind: Option<&str>) -> Option<String> {
    Some(kind?.split(';').next().unwrap_or_default().trim().to_ascii_lowercase())
}

/// The server's own way of saying something, rather than music. Subsonic says no with a 200.
pub fn is_envelope(kind: Option<&str>) -> bool {
    let kind = bare(kind).unwrap_or_default();
    ["application/json", "application/xml", "text/xml"].contains(&kind.as_str())
        || kind.ends_with("+json")
        || kind.ends_with("+xml")
}

/// The reason in it, if there is one.
pub fn envelope_message(body: &str) -> Option<String> {
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(body) {
        return json.pointer("/subsonic-response/error/message")?.as_str().map(String::from);
    }
    let xml = body.split_once("message=\"")?.1.split_once('"')?.0;
    let marks = [("&quot;", "\""), ("&apos;", "'"), ("&#34;", "\""), ("&#39;", "'"), ("&lt;", "<"), ("&gt;", ">")];
    Some(marks.iter().fold(xml.to_owned(), |s, (from, to)| s.replace(from, to)).replace("&amp;", "&"))
}

/// Why a finished file of `length` bytes isn't the song. `total` is what this reply said it would be, `expected` what the
/// list of songs said; 0 is not known.
pub fn finish(expected: u64, total: u64, length: u64) -> Option<String> {
    if total > 0 && length != total {
        Some(format!("incomplete: {length} of {total} bytes"))
    } else if expected > 0 && length != expected {
        Some(format!("got {length} bytes, expected {expected}"))
    } else {
        None
    }
}

/// `text` as part of a file's name.
fn safe(text: &str) -> String {
    text.chars().map(|c| if c.is_ascii_alphanumeric() || "_.-".contains(c) { c } else { '_' }).collect()
}

/// The name for an id's files, without its ending. An id that can't be used as it is gets a few digits of its hash, or
/// two such ids could share a file, and deleting one would take the other.
pub fn stem(id: &str) -> String {
    let safe = safe(id);
    if safe == id && id.len() <= 100 {
        return safe;
    }
    let short: String = safe.chars().take(80).collect();
    format!("{short}~{}", &crate::server::md5(id)[..12])
}

/// The ending of a song's file. Never one that means something else here.
pub fn ending(suffix: &str) -> String {
    let s: String = suffix.chars().filter(char::is_ascii_alphanumeric).take(10).collect::<String>().to_lowercase();
    if s.is_empty() || ["part", "since", "tmp"].contains(&s.as_str()) { "bin".into() } else { s }
}

/// Every ending a song's file may have had: what else to look for when it's deleted. An id can have a dot in it, so
/// "whatever begins with the id" could be another song.
pub const ENDINGS: [&str; 24] = [
    "aac", "aif", "aiff", "alac", "ape", "bin", "dff", "dsf", "flac", "m4a", "m4b", "mka", "mp2", "mp3", "mp4", "mpc",
    "mpeg", "oga", "ogg", "opus", "tta", "wav", "wma", "wv",
];

/// The downloads under way, as one: from the first that waits until none does, those finished meanwhile included.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Batch {
    /// Still to come.
    pub left: usize,
    /// Of its bytes, 0 to 1; of its songs, if nobody knows their size.
    pub done: f64,
}

/// Remembers which songs are in the batch, so its bar never jumps back.
#[derive(Debug, Default)]
pub struct Batches(HashSet<String>);

impl Batches {
    /// `rows`: everything there is, by song. None: nothing's coming.
    pub fn look(&mut self, rows: &HashMap<&str, &Download>) -> Option<Batch> {
        let coming = |d: &Download| matches!(d.state, DownloadState::Queued | DownloadState::Downloading);
        let left = rows.values().filter(|d| coming(d)).count();
        if left == 0 {
            self.0.clear();
            return None;
        }
        self.0.extend(rows.iter().filter(|(_, d)| coming(d)).map(|(id, _)| id.to_string()));
        self.0.retain(|id| rows.get(id.as_str()).is_some_and(|d| d.state != DownloadState::Failed));
        let (mut total, mut have) = (0, 0);
        for d in self.0.iter().filter_map(|id| rows.get(id.as_str())) {
            let size = d.track.size.max(0);
            total += size;
            have += match d.state {
                DownloadState::Done => size,
                DownloadState::Downloading => d.bytes_done.clamp(0, size),
                _ => 0,
            };
        }
        let songs = self.0.len();
        let done = if total > 0 { have as f64 / total as f64 } else { (songs - left) as f64 / songs as f64 };
        Some(Batch { left, done: done.clamp(0.0, 1.0) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::testing::track;

    // --- DownloadRulesTest

    #[test]
    fn media_is_written_and_appended_only_on_a_206_resume() {
        assert_eq!(start(200, Some("audio/flac"), 0), Start::Write { append: false });
        assert_eq!(start(206, Some("audio/flac"), 500), Start::Write { append: true });
        assert_eq!(start(200, Some("audio/flac"), 500), Start::Write { append: false });
        assert_eq!(start(200, None, 0), Start::Write { append: false });
        // Nobody asked for a range.
        assert_eq!(start(206, Some("audio/flac"), 0), Start::Write { append: false });
    }

    #[test]
    fn a_200_error_envelope_is_never_saved_as_a_song() {
        let no = Start::Fail("server sent an error, not the file".into());
        assert_eq!(start(200, Some("application/xml"), 0), no);
        assert_eq!(start(200, Some("Application/JSON; charset=utf-8"), 0), no);
        assert_eq!(start(206, Some("text/xml"), 10), no);
        assert_eq!(start(200, Some("application/problem+json"), 0), no);
        assert!(matches!(start(200, Some("text/html; charset=utf-8"), 0), Start::Fail(_)));
    }

    #[test]
    fn a_416_on_a_resume_restarts_and_other_errors_fail() {
        assert_eq!(start(416, Some("text/plain"), 53294501), Start::Restart);
        assert_eq!(start(416, Some("text/plain"), 0), Start::Fail("HTTP 416".into()));
        assert_eq!(start(500, Some("text/plain"), 10), Start::Fail("HTTP 500".into()));
    }

    #[test]
    fn the_message_is_read_from_either_envelope() {
        let xml = r#"<subsonic-response status="failed"><error code="70" message="data &quot;x&quot; not found"></error></subsonic-response>"#;
        let json = r#"{"subsonic-response":{"status":"failed","error":{"code":70,"message":"data \"x\" not found"}}}"#;
        assert_eq!(envelope_message(xml).as_deref(), Some("data \"x\" not found"));
        assert_eq!(envelope_message(json).as_deref(), Some("data \"x\" not found"));
        assert_eq!(envelope_message("nope"), None);
    }

    #[test]
    fn a_finished_file_must_match_both_sizes() {
        assert_eq!(finish(1000, 1000, 1000), None);
        assert_eq!(finish(0, 0, 1234), None);
        assert_eq!(finish(1000, 1000, 900).as_deref(), Some("incomplete: 900 of 1000 bytes"));
        assert_eq!(finish(1000, 229, 229).as_deref(), Some("got 229 bytes, expected 1000"));
        assert_eq!(finish(1000, 0, 229).as_deref(), Some("got 229 bytes, expected 1000"));
    }

    #[test]
    fn no_two_ids_share_a_file() {
        assert_eq!(stem("4svsSu8UW3XBHtB3ALK03f"), "4svsSu8UW3XBHtB3ALK03f");
        assert_ne!(stem("a:b"), stem("a_b"));
        assert_ne!(stem("a:b"), stem("a/b"));
        assert!(!stem("../../x").contains('/') && stem(&"x".repeat(400)).len() < 120);
        assert_eq!(
            ["flac", "FLAC", "", "x/../y", "part", "b.flac"].map(ending),
            ["flac", "flac", "bin", "xy", "bin", "bflac"]
        );
        assert!(ENDINGS.iter().all(|e| ending(e) == *e));
    }

    // --- BatchTrackerTest

    fn d(id: &str, state: DownloadState, done: i64) -> Download {
        let track = crate::sync::ServerTrack { size: 100, ..track(id) };
        Download { state, bytes_done: done, ..Download::queued(&track, 0) }
    }

    fn look(b: &mut Batches, rows: &[Download]) -> Option<Batch> {
        b.look(&rows.iter().map(|d| (d.track.id.as_str(), d)).collect())
    }

    use DownloadState::{Done, Downloading, Failed, Queued};

    #[test]
    fn idle_is_none() {
        assert_eq!(look(&mut Batches::default(), &[d("a", Done, 0)]), None);
    }

    #[test]
    fn progress_covers_the_whole_batch_not_each_file() {
        let mut b = Batches::default();
        look(&mut b, &["a", "b", "c", "d"].map(|id| d(id, Queued, 0)));
        let now = look(&mut b, &[d("a", Done, 0), d("b", Downloading, 50), d("c", Queued, 0), d("d", Queued, 0)]);
        assert_eq!(now, Some(Batch { left: 3, done: 0.375 }));
        let gap = look(&mut b, &[d("a", Done, 0), d("b", Done, 0), d("c", Queued, 0), d("d", Queued, 0)]);
        assert_eq!(gap.map(|b| b.done), Some(0.5));
    }

    #[test]
    fn finished_downloads_from_earlier_batches_dont_count() {
        let now = look(&mut Batches::default(), &[d("old", Done, 0), d("new", Queued, 0)]);
        assert_eq!(now.map(|b| b.done), Some(0.0));
    }

    #[test]
    fn failed_and_removed_leave_the_batch() {
        let mut b = Batches::default();
        look(&mut b, &["a", "b", "c"].map(|id| d(id, Queued, 0)));
        let now = look(&mut b, &[d("a", Failed, 0), d("c", Downloading, 50)]);
        assert_eq!(now.map(|b| b.done), Some(0.5));
    }

    #[test]
    fn a_new_batch_starts_afresh() {
        let mut b = Batches::default();
        look(&mut b, &[d("a", Queued, 0)]);
        assert_eq!(look(&mut b, &[d("a", Done, 0)]), None);
        assert_eq!(look(&mut b, &[d("a", Done, 0), d("b", Queued, 0)]).map(|b| b.done), Some(0.0));
    }

    #[test]
    fn with_no_sizes_its_songs_that_count() {
        let mut b = Batches::default();
        let none = |id: &str, state| {
            let mut d = d(id, state, 0);
            d.track.size = 0;
            d
        };
        look(&mut b, &[none("a", Queued), none("b", Queued)]);
        assert_eq!(look(&mut b, &[none("a", Done), none("b", Queued)]), Some(Batch { left: 1, done: 0.5 }));
    }
}
