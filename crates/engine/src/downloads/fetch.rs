//! One song, from the server to a part beside where it'll go. What it makes isn't a download until the commit has looked at
//! who wants it (`mod.rs`).

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use seidr_core::downloads::{Start, envelope_message, finish, is_envelope, start};
use seidr_core::server::Error;
use seidr_core::sync::Download;

use super::folders::{is_full, note};
use crate::server::Client;

/// How often progress is told.
const TELL: Duration = Duration::from_millis(400);
/// Written to the disk this much at a time.
const PIECE: usize = 512 * 1024;

#[derive(Debug)]
pub(super) enum Broke {
    /// Told to stop. What's here so far is kept.
    Stopped,
    /// No room.
    Full,
    /// Nobody answered, or not to the end. What's here so far is kept.
    Away(Error),
    /// The server answered, and this is what's wrong.
    Failed(String),
    /// All of it came, this long, and it isn't the length the list said.
    Size(u64, String),
}

/// What a part is of: the reply's validator, and the size and format the list gave.
struct Note {
    version: String,
    of: String,
}

impl Note {
    fn read(part: &Path) -> Option<Note> {
        let text = fs::read_to_string(note(part)).ok()?;
        let (version, of) = text.split_once('\n')?;
        Some(Note { version: version.into(), of: of.into() })
    }

    fn write(&self, part: &Path) -> io::Result<()> {
        fs::write(note(part), format!("{}\n{}", self.version, self.of))
    }
}

fn of(row: &Download) -> String {
    format!("{} {}", row.track.size, row.track.suffix.to_lowercase())
}

fn failed(e: io::Error) -> Broke {
    if is_full(&e) { Broke::Full } else { Broke::Failed(e.to_string()) }
}

/// On a thread that may wait, and seen through whoever stops asking: a write left behind would land in the next try's part.
async fn on_disk<T: Send + 'static>(f: impl FnOnce() -> io::Result<T> + Send + 'static) -> Result<T, Broke> {
    match tokio::task::spawn_blocking(f).await {
        Ok(done) => done.map_err(failed),
        Err(_) => Err(Broke::Stopped),
    }
}

fn discard(part: &Path) {
    let _ = fs::remove_file(part);
    let _ = fs::remove_file(note(part));
}

/// How much is here to go on from, and of which version. Nothing is, unless it's certain to be the same file: a part of
/// another version, or of nobody knows which, would make a song of two halves.
fn begun(part: &Path, row: &Download) -> (u64, String) {
    let have = fs::metadata(part).map_or(0, |m| m.len());
    match Note::read(part) {
        Some(n) if have > 0 && n.of == of(row) && !n.version.is_empty() => (have, n.version),
        _ => (0, String::new()),
    }
}

/// Fetches `row` into `part`, going on from what's there. `odd`: the length it had last time, if that wasn't the list's.
/// The same again is what the server really has, whatever its list says, and fetching it for ever won't change that.
/// `stop` ends it between pieces, never in the middle of one.
pub(super) async fn fetch(
    client: &Client,
    row: &Download,
    part: PathBuf,
    odd: Option<u64>,
    stop: impl Future<Output = ()>,
    mut tell: impl FnMut(u64),
) -> Result<u64, Broke> {
    let mut stop = std::pin::pin!(stop);
    let expected = u64::try_from(row.track.size).unwrap_or(0);
    let address = client.download(&row.track.id).map_err(|e| Broke::Failed(e.to_string()))?;
    let mut again = false;
    let (mut reply, have, append) = loop {
        let (have, version) = begun(&part, row);
        let range = format!("bytes={have}-");
        let headers = [("Range", range.as_str()), ("If-Range", version.as_str())];
        let asked = client.fetch(&address, if have > 0 { &headers } else { &[] });
        let reply = tokio::select! {
            r = asked => r,
            () = &mut stop => return Err(Broke::Stopped),
        };
        let reply = reply.map_err(|e| if e.out_of_reach() { Broke::Away(e) } else { Broke::Failed(e.to_string()) })?;
        let kind = reply.header("content-type").map(String::from);
        let elsewhere = || {
            let range =
                reply.header("content-range").and_then(|r| r.strip_prefix("bytes ")?.split('-').next()?.parse().ok());
            range.is_some_and(|from: u64| from != have)
        };
        match start(reply.status(), kind.as_deref(), have) {
            Start::Write { append } if !(append && elsewhere()) => break (reply, have, append),
            Start::Write { .. } | Start::Restart if !again => {
                discard(&part);
                again = true;
            }
            Start::Write { .. } | Start::Restart => {
                return Err(Broke::Failed("the server's mixed up about ranges".into()));
            }
            Start::Fail(why) if is_envelope(kind.as_deref()) => {
                discard(&part);
                let body = reply.up_to(64 * 1024).await.unwrap_or_default();
                return Err(Broke::Failed(envelope_message(&String::from_utf8_lossy(&body)).unwrap_or(why)));
            }
            Start::Fail(why) => return Err(Broke::Failed(why)),
        }
    };

    let music = ["audio/", "video/", "application/ogg", "application/octet-stream"];
    let sounds = reply.kind().is_empty() || music.iter().any(|k| reply.kind().starts_with(k));
    let mut written = if append { have } else { 0 };
    let total = reply.length().map_or(0, |n| written + n);
    let version = ["etag", "last-modified"].iter().find_map(|h| reply.header(h)).unwrap_or_default().to_owned();
    let (path, of) = (part.clone(), of(row));
    let mut file = on_disk(move || {
        if append {
            return File::options().append(true).open(&path);
        }
        // Emptied first: what's there must never pass for the version the note's about to name.
        let file = File::create(&path)?;
        Note { version, of }.write(&path)?;
        Ok(file)
    })
    .await?;

    let mut told = Instant::now();
    let mut waiting: Vec<u8> = Vec::with_capacity(PIECE);
    let ended = loop {
        let piece = tokio::select! {
            p = reply.chunk() => p,
            () = &mut stop => break Err(Broke::Stopped),
        };
        match piece {
            Ok(Some(p)) => waiting.extend_from_slice(&p),
            Ok(None) => break Ok(()),
            Err(e) => break Err(Broke::Away(e)),
        }
        if waiting.len() >= PIECE {
            written += waiting.len() as u64;
            file = write(file, std::mem::replace(&mut waiting, Vec::with_capacity(PIECE))).await?;
        }
        if told.elapsed() >= TELL {
            told = Instant::now();
            tell(written + waiting.len() as u64);
        }
    };
    // What came before it broke needn't come again.
    let file = write(file, waiting).await?;
    ended?;
    let length = on_disk(move || {
        file.sync_all()?;
        Ok(file.metadata()?.len())
    })
    .await?;
    let Some(why) = finish(expected, total, length) else { return Ok(length) };
    let whole = total > 0 && length == total;
    if whole && sounds && odd == Some(length) {
        log::warn!("{}: {why}, twice, so that's what it is", row.track.id);
        return Ok(length);
    }
    // One that's only short can be gone on with.
    if (total > 0 && length >= total) || (expected > 0 && length >= expected) {
        discard(&part);
    }
    Err(if whole { Broke::Size(length, why) } else { Broke::Failed(why) })
}

async fn write(mut file: File, piece: Vec<u8>) -> Result<File, Broke> {
    on_disk(move || {
        file.write_all(&piece)?;
        Ok(file)
    })
    .await
}
