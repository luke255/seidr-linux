//! The little web server a Cast device fetches its songs and covers from, while one plays. Android's `CastRelay.kt`; how
//! a request's read and what a path means is `core::cast::relay`'s.
//!
//! It answers only on this session's secret path, and only for the songs in the queue and their covers. Each time it's
//! asked, whoever's in use is gone by: a kid's rules and clean mode hold here as they do for this computer's own player.
//! What isn't downloaded is fetched from the server from here and passed on, so neither its address nor a login ever
//! reaches the device.

use std::collections::HashSet;
use std::io::{self, SeekFrom};
use std::net::IpAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use seidr_core::cast::relay::{self, Head, Request, Target, audio_type, parse_range};
use seidr_core::firewall::cast_ports;
use seidr_core::queue::Entry;
use seidr_core::server::Error;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::task::JoinSet;

use super::Around;
use crate::connect::{bind, random};
use crate::{Task, Worker};

const READ: Duration = Duration::from_secs(30);
const ART: u32 = 600;
/// What's passed on of the server's answer.
const PASSED: [&str; 4] = ["Content-Type", "Content-Length", "Content-Range", "Accept-Ranges"];

/// What may be asked for: the queue's.
#[derive(Default)]
struct Open {
    songs: HashSet<String>,
    covers: HashSet<String>,
}

struct Serves {
    token: String,
    open: RwLock<Open>,
    /// Something on its path has been asked for.
    asked: AtomicBool,
    around: Arc<Around>,
}

/// Dropped, it's gone, with whatever it was sending.
pub(super) struct Relay {
    port: u16,
    serves: Arc<Serves>,
    _listens: Task<()>,
}

impl Relay {
    pub async fn start(around: &Arc<Around>, work: &Worker) -> io::Result<Relay> {
        let listener = bind(around.nearby, cast_ports(around.connect_port).filter(|_| around.nearby))
            .await
            .ok_or_else(|| io::Error::other("no port"))?;
        let port = listener.local_addr()?.port();
        let token = relay::token(random());
        let serves =
            Arc::new(Serves { token, open: RwLock::default(), asked: AtomicBool::new(false), around: around.clone() });
        let me = serves.clone();
        let listens = work.spawn(async move {
            // They end with this.
            let mut calls = JoinSet::new();
            loop {
                tokio::select! {
                    call = listener.accept() => match call {
                        Ok((stream, _)) => drop(calls.spawn(me.clone().serve(stream))),
                        Err(_) => tokio::time::sleep(Duration::from_secs(1)).await,
                    },
                    Some(_) = calls.join_next() => {}
                }
            }
        });
        Ok(Relay { port, serves, _listens: listens })
    }

    /// The device has got through to here.
    pub fn was_asked(&self) -> bool {
        self.serves.asked.load(Ordering::Relaxed)
    }

    /// Nothing but these from now on.
    pub fn only(&self, queue: &[Entry]) {
        let open = Open {
            songs: queue.iter().map(|e| e.song_id.clone()).collect(),
            covers: queue.iter().filter_map(|e| e.cover_art.clone()).collect(),
        };
        *self.serves.open.write().unwrap_or_else(std::sync::PoisonError::into_inner) = open;
    }

    fn link(&self, here: IpAddr, path: &str) -> String {
        match here {
            IpAddr::V4(ip) => format!("http://{ip}:{}{path}", self.port),
            IpAddr::V6(ip) => format!("http://[{ip}]:{}{path}", self.port),
        }
    }

    /// Where a device that knows this computer as `here` finds a song.
    pub fn song(&self, here: IpAddr, id: &str) -> String {
        self.link(here, &relay::song_path(&self.serves.token, id))
    }

    pub fn art(&self, here: IpAddr, id: &str) -> String {
        self.link(here, &relay::art_path(&self.serves.token, id))
    }
}

type Lines<'a> = &'a [(&'a str, String)];

impl Serves {
    async fn serve(self: Arc<Self>, mut to: TcpStream) {
        // The device hangs up at every seek and skip: nothing to report.
        if let Ok(Some(head)) = tokio::time::timeout(READ, read_head(&mut to)).await {
            _ = self.answer(&mut to, &head).await;
            _ = to.shutdown().await;
        }
    }

    async fn answer(&self, to: &mut TcpStream, head: &Head) -> io::Result<()> {
        let only_head = head.method == "HEAD";
        if head.method != "GET" && !only_head {
            return status(to, 405, "Method Not Allowed").await;
        }
        let target = relay::route(&head.path, &self.token);
        if target.is_some() {
            self.asked.store(true, Ordering::Relaxed);
        }
        match target {
            Some(Target::Song(id)) if self.may_have(&id) => self.song(to, &id, head.range.as_deref(), only_head).await,
            Some(Target::Art(id)) if self.shows(&id) => self.art(to, &id, only_head).await,
            _ => status(to, 404, "Not Found").await,
        }
    }

    fn may_have(&self, song: &str) -> bool {
        let open = self.open.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        open.songs.contains(song) && !self.around.queue.keeps_out(song)
    }

    fn shows(&self, cover: &str) -> bool {
        self.open.read().unwrap_or_else(std::sync::PoisonError::into_inner).covers.contains(cover)
    }

    async fn song(&self, to: &mut TcpStream, id: &str, range: Option<&str>, only_head: bool) -> io::Result<()> {
        if let Some(path) = self.around.sound.songs().file(id) {
            return file(to, &path, range, only_head).await;
        }
        let asked = self.around.clients.now().and_then(|c| Ok((c.stream(id)?, c)));
        let Ok((address, client)) = asked else { return status(to, 503, "Service Unavailable").await };
        let headers: Vec<_> = range.map(|r| ("Range", r)).into_iter().collect();
        let mut reply = match client.fetch(&address, &headers).await {
            Ok(reply) => reply,
            Err(e) => {
                log::info!("a song for a Cast device can't be fetched: {e}");
                return status(to, 502, "Bad Gateway").await;
            }
        };
        // Subsonic says no in JSON or XML, with a 200.
        let refused = ["application/json", "application/xml", "text/xml", "text/html"].contains(&&*reply.kind());
        if !reply.is_ok() || refused {
            return match reply.status() {
                416 => status(to, 416, "Range Not Satisfiable").await,
                _ => status(to, 502, "Bad Gateway").await,
            };
        }
        let passed = PASSED.iter().filter_map(|name| Some((*name, reply.header(name)?.to_owned())));
        let passed: Vec<_> = passed.collect();
        let code = reply.status();
        write_head(to, code, if code == 206 { "Partial Content" } else { "OK" }, &passed).await?;
        if only_head {
            return Ok(());
        }
        while let Some(piece) = reply.chunk().await.map_err(|_| io::Error::other("the server's gone"))? {
            to.write_all(&piece).await?;
        }
        Ok(())
    }

    /// Saved ones first, and never one that a kid's rules hide: the library sees to both.
    async fn art(&self, to: &mut TcpStream, id: &str, only_head: bool) -> io::Result<()> {
        let picture = match self.around.library.cover(id, ART).await {
            Ok(picture) => picture,
            Err(Error::Hidden) => return status(to, 404, "Not Found").await,
            Err(Error::NotSignedIn) => return status(to, 503, "Service Unavailable").await,
            Err(_) => return status(to, 502, "Bad Gateway").await,
        };
        let lines =
            [("Content-Type", picture_type(&picture).to_owned()), ("Content-Length", picture.len().to_string())];
        write_head(to, 200, "OK", &lines).await?;
        if only_head { Ok(()) } else { to.write_all(&picture).await }
    }
}

fn picture_type(picture: &[u8]) -> &'static str {
    match picture {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [b'G', b'I', b'F', ..] => "image/gif",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
        _ => "image/jpeg",
    }
}

/// None for what isn't a request: it's hung up on without a word.
async fn read_head(from: &mut TcpStream) -> Option<Head> {
    let (mut heard, mut piece) = (vec![], [0; 2048]);
    loop {
        match relay::read_head(&heard) {
            Request::Head(head) => return Some(head),
            Request::Bad => return None,
            Request::More => {}
        }
        match from.read(&mut piece).await {
            Ok(n) if n > 0 => heard.extend_from_slice(&piece[..n]),
            _ => return None,
        }
    }
}

async fn file(to: &mut TcpStream, path: &Path, range: Option<&str>, only_head: bool) -> io::Result<()> {
    let Ok(mut file) = tokio::fs::File::open(path).await else { return status(to, 404, "Not Found").await };
    let size = file.metadata().await?.len();
    let part = match range.map(|r| parse_range(r, size)) {
        Some(None) => {
            let whole = [("Content-Range", format!("bytes */{size}")), ("Content-Length", "0".into())];
            return write_head(to, 416, "Range Not Satisfiable", &whole).await;
        }
        Some(part) => part,
        None => None,
    };
    let kind = audio_type(path.extension().and_then(|e| e.to_str()).unwrap_or_default());
    let mut lines = vec![("Content-Type", kind.to_owned()), ("Accept-Ranges", "bytes".to_owned())];
    let (from, length) = match part {
        Some((first, last)) => {
            lines.push(("Content-Range", format!("bytes {first}-{last}/{size}")));
            (first, last - first + 1)
        }
        None => (0, size),
    };
    lines.push(("Content-Length", length.to_string()));
    let (code, reason) = if part.is_some() { (206, "Partial Content") } else { (200, "OK") };
    write_head(to, code, reason, &lines).await?;
    if !only_head {
        file.seek(SeekFrom::Start(from)).await?;
        tokio::io::copy(&mut file.take(length), to).await?;
    }
    Ok(())
}

async fn status(to: &mut TcpStream, code: u16, reason: &str) -> io::Result<()> {
    write_head(to, code, reason, &[("Content-Length", "0".to_owned())]).await
}

async fn write_head(to: &mut TcpStream, code: u16, reason: &str, lines: Lines<'_>) -> io::Result<()> {
    let mut head = format!("HTTP/1.1 {code} {reason}\r\n");
    for (name, value) in lines {
        head.extend([name, ": ", value, "\r\n"]);
    }
    head.push_str("Connection: close\r\n\r\n");
    to.write_all(head.as_bytes()).await
}
