//! The rules of the relay: a small HTTP server on this device that speakers fetch songs and covers from, so no login and
//! no address of the server's ever reaches one. What may be served (songs in the queue, a kid's and clean mode's rules) is
//! the caller's to check, after [`route`].

use subtle::ConstantTimeEq;

use crate::connect::text::hex;

/// Of a request's head. A longer one is dropped without an answer.
const MAX_HEAD: usize = 16 * 1024;

/// A new one for each casting session, from fresh random bytes.
pub fn token(random: [u8; 16]) -> String {
    hex(&random)
}

pub fn song_path(token: &str, song_id: &str) -> String {
    format!("/{token}/s/{}", encode(song_id))
}

pub fn art_path(token: &str, cover_id: &str) -> String {
    format!("/{token}/a/{}", encode(cover_id))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    /// Anything but GET and HEAD is a 405.
    pub method: String,
    pub path: String,
    pub range: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// The rest hasn't come yet.
    More,
    /// Hang up without a word.
    Bad,
    Head(Head),
}

/// Reads a request from all that's come so far.
pub fn read_head(heard: &[u8]) -> Request {
    let mut lines: Vec<String> = Vec::new();
    let mut read: usize = 0;
    for line in heard.split_inclusive(|b| *b == b'\n') {
        read = read.saturating_add(line.len());
        if read > MAX_HEAD {
            return Request::Bad;
        }
        let Some(line) = line.strip_suffix(b"\n") else { return Request::More };
        let line: String = line.iter().map(|b| char::from(*b)).collect();
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            return head(&lines).map_or(Request::Bad, Request::Head);
        }
        lines.push(line.to_owned());
    }
    Request::More
}

fn head(lines: &[String]) -> Option<Head> {
    let mut parts = lines.first()?.split(' ');
    let (method, path, _) = (parts.next()?, parts.next()?, parts.next()?);
    let range = lines.iter().skip(1).filter_map(|l| l.split_once(':')).find(|(k, _)| k.eq_ignore_ascii_case("range"));
    Some(Head { method: method.into(), path: path.into(), range: range.map(|(_, v)| v.trim().into()) })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Song(String),
    Art(String),
}

/// What a path asks for, if its secret is right; else a 404.
pub fn route(path: &str, token: &str) -> Option<Target> {
    let mut parts = path.split('?').next()?.trim_start_matches('/').split('/');
    let (secret, kind, id, None) = (parts.next()?, parts.next()?, parts.next()?, parts.next()) else { return None };
    if !bool::from(secret.as_bytes().ct_eq(token.as_bytes())) {
        return None;
    }
    let id = decode(id).filter(|i| !i.is_empty())?;
    match kind {
        "s" => Some(Target::Song(id)),
        "a" => Some(Target::Art(id)),
        _ => None,
    }
}

/// One `bytes=` range over `size` bytes, as first and last; None when it can't be met (a 416).
pub fn parse_range(header: &str, size: u64) -> Option<(u64, u64)> {
    let last = size.checked_sub(1)?;
    let (from, to) = header.trim().strip_prefix("bytes=").filter(|s| !s.contains(','))?.split_once('-')?;
    let (from, to) = if from.trim().is_empty() {
        let n = to.trim().parse::<u64>().ok().filter(|n| *n > 0)?;
        (size.saturating_sub(n), last)
    } else {
        (from.trim().parse().ok()?, to.trim().parse::<u64>().map_or(last, |t| t.min(last)))
    };
    (from <= to && from <= last).then_some((from, to))
}

/// A downloaded song's type, by its file's extension.
pub fn audio_type(extension: &str) -> &'static str {
    match extension.to_ascii_lowercase().as_str() {
        "flac" => "audio/flac",
        "mp3" => "audio/mpeg",
        "m4a" | "mp4" | "aac" | "alac" => "audio/mp4",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        _ => "application/octet-stream",
    }
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' | b'_' => out.push(char::from(b)),
            _ => {
                out.push('%');
                out.push_str(&hex(&[b]).to_ascii_uppercase());
            }
        }
    }
    out
}

fn decode(s: &str) -> Option<String> {
    let mut out = Vec::new();
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'%' => {
                let mut digit = || char::from(bytes.next()?).to_digit(16).and_then(|d| u8::try_from(d).ok());
                digit()? << 4 | digit()?
            }
            b'+' => b' ',
            b => b,
        });
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}
