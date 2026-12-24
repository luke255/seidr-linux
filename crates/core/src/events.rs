//! Navidrome's event stream: reading it, and what each event means. They're hints: all any of them does is make Seiðr
//! look again.

use serde_json::{Map, Value};

use crate::names;

/// Longer than any event Navidrome sends (one names each song a scan touched).
const MOST: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub name: String,
    pub data: String,
}

/// Server-sent events, a piece at a time however they're cut up.
#[derive(Default)]
pub struct Reader {
    line: Vec<u8>,
    name: Option<String>,
    data: String,
}

/// An event that never ends: the stream isn't what it should be.
#[derive(Debug, PartialEq, Eq)]
pub struct TooLong;

impl Reader {
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<Event>, TooLong> {
        let mut out = vec![];
        let mut rest = bytes;
        while let Some(end) = rest.iter().position(|b| *b == b'\n') {
            self.line.extend_from_slice(&rest[..end]);
            rest = &rest[end + 1..];
            out.extend(self.end_line());
            if self.data.len() > MOST {
                return Err(TooLong);
            }
        }
        self.line.extend_from_slice(rest);
        if self.line.len() > MOST { Err(TooLong) } else { Ok(out) }
    }

    fn end_line(&mut self) -> Option<Event> {
        let line = std::mem::take(&mut self.line);
        let line = String::from_utf8_lossy(&line);
        let line = line.strip_suffix('\r').unwrap_or(&line);
        if line.is_empty() {
            let data = std::mem::take(&mut self.data);
            return self.name.take().map(|name| Event { name, data });
        }
        if let Some(name) = line.strip_prefix("event:") {
            self.name = Some(name.trim().to_owned());
        } else if let Some(data) = line.strip_prefix("data:") {
            self.data.push_str(data.trim());
        }
        None
    }
}

/// What an event asks for, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum News {
    /// A sync pass.
    Sync,
    /// The music changed: forget it, and load pages again.
    Music,
    /// The playlists' listing, again.
    Listing,
    /// One of our own lists (or one not seen yet, which may be) has something new to say.
    Ours,
    /// These playlists changed.
    Playlists(Vec<String>),
    /// Loves, stars or plays may have; they come in bursts.
    Stars,
    /// Someone started, paused or stopped, in any app.
    NowPlaying,
}

/// `scanning`: whether a scan was under way, carried from one event to the next. `name`: a playlist's, from the last
/// listing.
pub fn digest(event: &Event, scanning: &mut bool, name: impl Fn(&str) -> Option<String>) -> Vec<News> {
    let Ok(Value::Object(data)) = serde_json::from_str(&event.data) else { return vec![] };
    match event.name.as_str() {
        "refreshResource" => refresh(&data, name),
        "nowPlayingCount" => vec![News::NowPlaying],
        "scanStatus" => {
            let Some(now) = data.get("scanning").and_then(Value::as_bool) else { return vec![] };
            // A finished scan can change albums and smart playlists, which send nothing of their own.
            let ended = std::mem::replace(scanning, now) && !now;
            if ended { vec![News::Sync, News::Music] } else { vec![] }
        }
        _ => vec![],
    }
}

fn refresh(data: &Map<String, Value>, name: impl Fn(&str) -> Option<String>) -> Vec<News> {
    if data.contains_key("*") {
        return vec![News::Sync, News::Music, News::Listing];
    }
    let ids = |key: &str| -> Vec<String> {
        let list = data.get(key).and_then(Value::as_array);
        list.into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
    };
    let (mut ours, mut known, mut unknown) = (false, vec![], false);
    for id in ids("playlist") {
        match name(&id) {
            Some(n) if names::is_hidden(&n) => ours = true,
            Some(_) => known.push(id),
            // A new one may be ours too, so look first: the listing announces a real one itself.
            None => unknown = true,
        }
    }
    let mut news = vec![];
    if ours || (unknown && known.is_empty()) {
        news.push(News::Ours);
    }
    let music = ["song", "album", "artist"].iter().any(|k| !ids(k).is_empty());
    // Loves and stars made elsewhere, and plays and ratings, which look the same.
    let stars = music || !known.is_empty();
    if !known.is_empty() {
        news.extend([News::Playlists(known), News::Listing]);
    }
    if stars {
        news.push(News::Stars);
    }
    news
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(chunks: &[&[u8]]) -> Vec<Event> {
        let mut r = Reader::default();
        chunks.iter().flat_map(|c| r.feed(c).expect("fits")).collect()
    }

    fn event(name: &str, data: &str) -> Event {
        Event { name: name.into(), data: data.into() }
    }

    #[test]
    fn reads_events_however_theyre_cut() {
        let stream = "retry: 1000\r\nid: 1\r\nevent: keepAlive\r\ndata: {}\r\n\r\n: hello\nevent:a\ndata: {\"x\":\ndata: \"å\"}\n\nevent: half\ndata: 1\n";
        let expected = [event("keepAlive", "{}"), event("a", "{\"x\":\"å\"}")];
        assert_eq!(read(&[stream.as_bytes()]), expected);
        let bytes: Vec<_> = stream.as_bytes().chunks(1).collect();
        assert_eq!(read(&bytes), expected);
        // Data without a name is nobody's.
        assert_eq!(read(&[b"data: 1\n\nevent: b\n\n"]), [event("b", "")]);
    }

    #[test]
    fn an_endless_event_is_given_up() {
        let mut r = Reader::default();
        let chunk = vec![b'x'; 1024 * 1024];
        assert!((0..8).any(|_| r.feed(&chunk) == Err(TooLong)));
        let mut r = Reader::default();
        let line = [b"data: ".as_slice(), &chunk, b"\n"].concat();
        assert!((0..8).any(|_| r.feed(&line) == Err(TooLong)));
    }

    fn news(data: &str) -> Vec<News> {
        let name = |id: &str| match id {
            "p1" | "p2" => Some(id.to_uppercase()),
            "ours" => Some(names::LISTENING.to_owned()),
            _ => None,
        };
        digest(&event("refreshResource", data), &mut false, name)
    }

    #[test]
    fn everything_changed() {
        assert_eq!(news(r#"{"*":"*"}"#), [News::Sync, News::Music, News::Listing]);
    }

    #[test]
    fn our_own_lists_reload_nothing() {
        assert_eq!(news(r#"{"playlist":["ours"]}"#), [News::Ours]);
        // One not in the listing may be ours too.
        assert_eq!(news(r#"{"playlist":["new"]}"#), [News::Ours]);
    }

    #[test]
    fn a_playlist_changed() {
        let known = News::Playlists(vec!["p1".into(), "p2".into()]);
        assert_eq!(news(r#"{"playlist":["p1","p2"]}"#), [known, News::Listing, News::Stars]);
        // With one of ours, both are heard; a new one beside a known one waits for the listing.
        let known = News::Playlists(vec!["p1".into()]);
        assert_eq!(news(r#"{"playlist":["ours","p1"]}"#), [News::Ours, known.clone(), News::Listing, News::Stars]);
        assert_eq!(news(r#"{"playlist":["new","p1"]}"#), [known, News::Listing, News::Stars]);
    }

    #[test]
    fn loves_and_plays() {
        for data in [r#"{"song":["s"]}"#, r#"{"album":["a"],"artist":["b"]}"#] {
            assert_eq!(news(data), [News::Stars]);
        }
        assert_eq!(news(r#"{"song":["s"],"playlist":["ours"]}"#), [News::Ours, News::Stars]);
    }

    #[test]
    fn only_a_scan_that_ends_is_news() {
        let mut scanning = false;
        let mut say = |on: bool| {
            digest(&event("scanStatus", &format!(r#"{{"scanning":{on},"count":3}}"#)), &mut scanning, |_| None)
        };
        assert_eq!(say(false), []);
        assert_eq!(say(true), []);
        assert_eq!(say(true), []);
        assert_eq!(say(false), [News::Sync, News::Music]);
        assert_eq!(say(false), []);
    }

    #[test]
    fn someone_started_and_nonsense() {
        let digest = |name: &str, data: &str| digest(&event(name, data), &mut false, |_| None);
        assert_eq!(digest("nowPlayingCount", r#"{"count":2}"#), [News::NowPlaying]);
        for (name, data) in [
            ("keepAlive", "{}"),
            ("serverStart", r#"{"version":"0.66.0"}"#),
            ("refreshResource", "nope"),
            ("refreshResource", "[]"),
            ("refreshResource", "{}"),
            ("refreshResource", r#"{"playlist":"p1","song":[1]}"#),
            ("scanStatus", "{}"),
        ] {
            assert_eq!(digest(name, data), [], "{name} {data}");
        }
    }
}
