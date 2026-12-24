//! A small HTTP server on 127.0.0.1 with Range, that can be slow, stall, hang up or convert.
//! It answers `stream.view`, where a song's id is `<mode>/<file>`, and says yes to anything else. Modes: ok | kbps=N | stall=BYTE:MS (stops there once, then goes on) | drop=BYTE (hangs up there,
//! first time only) | idle=MS (hangs up if the client stops reading that long) | norange | 404 | json (a refusal, with a 200).
//! Asked for format=mp3 it converts with ffmpeg as Navidrome does: no length, no Range, `timeOffset=SECONDS`.
use std::{
    collections::HashSet,
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub type Log = Arc<Mutex<Vec<(Instant, String)>>>;
/// Its port, what it was asked for, and whether it hangs up on everybody.
pub fn start(dir: PathBuf) -> (u16, Log, Arc<AtomicBool>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let log = Log::default();
    let (lg, once) = (log.clone(), Arc::new(Mutex::new(HashSet::new())));
    let down = Arc::new(AtomicBool::new(false));
    let off = down.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let (dir, log, once) = (dir.clone(), lg.clone(), once.clone());
            if off.load(Ordering::SeqCst) {
                continue;
            }
            let off = off.clone();
            std::thread::spawn(move || {
                let _ = serve(s.unwrap(), dir, log, once, off);
            });
        }
    });
    (port, log, down)
}
fn serve(
    s: TcpStream,
    dir: PathBuf,
    log: Log,
    once: Arc<Mutex<HashSet<String>>>,
    down: Arc<AtomicBool>,
) -> std::io::Result<()> {
    let mut r = BufReader::new(s.try_clone()?);
    let mut s = s;
    loop {
        let (mut line, mut range) = (String::new(), None);
        if r.read_line(&mut line)? == 0 {
            return Ok(());
        }
        if down.load(Ordering::SeqCst) {
            return Ok(());
        }
        loop {
            let mut h = String::new();
            r.read_line(&mut h)?;
            if h.trim().is_empty() {
                break;
            }
            if let Some(v) = h.to_ascii_lowercase().strip_prefix("range: bytes=") {
                let (a, b) = v.trim().split_once('-').unwrap();
                range = Some((a.parse::<u64>().unwrap_or(0), b.parse::<u64>().ok()));
            }
        }
        let url = url::Url::parse(&format!("http://x{}", line.split(' ').nth(1).unwrap_or("/"))).unwrap();
        let query = |k: &str| url.query_pairs().find(|q| q.0 == k).map(|q| q.1.into_owned());
        let refuse = r#"{"subsonic-response":{"status":"failed","error":{"code":70,"message":"not found"}}}"#;
        let json = |body: &str| {
            format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len())
        };
        if !url.path().ends_with("/stream.view") {
            s.write_all(json(r#"{"subsonic-response":{"status":"ok","version":"1.16.1"}}"#).as_bytes())?;
            continue;
        }
        let path = query("id").unwrap();
        let off = query("timeOffset").unwrap_or("0".into());
        let mp3 = query("format").as_deref() == Some("mp3");
        log.lock().unwrap().push((
            Instant::now(),
            format!("{path}{} {range:?}", if mp3 { format!(" mp3 from {off}") } else { String::new() }),
        ));
        let (mode, file) = path.split_once('/').unwrap_or((&path, ""));
        let (mode, file) = (mode.to_string(), dir.join(file));
        if mode == "json" {
            s.write_all(json(refuse).as_bytes())?;
            continue;
        }
        if mode == "404" || !file.exists() {
            s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")?;
            continue;
        }
        if mp3 {
            let mut c = Command::new("ffmpeg")
                .args(["-v", "error", "-ss", &off, "-i"])
                .arg(&file)
                .args(["-map", "0:a:0", "-b:a", "192k", "-f", "mp3", "-"])
                .stdout(Stdio::piped())
                .stdin(Stdio::null())
                .spawn()?;
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nAccept-Ranges: none\r\nTransfer-Encoding: chunked\r\n\r\n")?;
            let mut b = vec![0; 16384];
            loop {
                let n = c.stdout.as_mut().unwrap().read(&mut b)?;
                let w = s
                    .write_all(format!("{n:x}\r\n").as_bytes())
                    .and_then(|_| s.write_all(&b[..n]))
                    .and_then(|_| s.write_all(b"\r\n"));
                if n == 0 || w.is_err() {
                    let _ = c.kill();
                    let _ = c.wait();
                    w?;
                    break;
                }
            }
            continue;
        }
        let mut f = std::fs::File::open(&file)?;
        let size = f.metadata()?.len();
        let range = if mode == "norange" { None } else { range };
        let (a, b) = range.map_or((0, size - 1), |(a, b)| (a.min(size), b.unwrap_or(size - 1).min(size - 1)));
        f.seek(SeekFrom::Start(a))?;
        let head = if range.is_some() {
            format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {a}-{b}/{size}\r\n")
        } else {
            "HTTP/1.1 200 OK\r\n".into()
        };
        s.write_all(
            format!(
                "{head}Content-Type: audio/flac\r\n{}Content-Length: {}\r\n\r\n",
                if mode == "norange" { "" } else { "Accept-Ranges: bytes\r\n" },
                (b + 1).saturating_sub(a)
            )
            .as_bytes(),
        )?;
        let num = |p: &str| {
            mode.strip_prefix(p).map(|v| {
                let (x, y) = v.split_once(':').unwrap_or((v, "0"));
                (x.parse::<u64>().unwrap(), y.parse::<u64>().unwrap())
            })
        };
        if let Some((ms, _)) = num("idle=") {
            s.set_write_timeout(Some(Duration::from_millis(ms)))?;
        }
        let (mut at, t0) = (a, Instant::now());
        let mut buf = vec![0; 4096];
        while at <= b {
            let mut n = f.read(&mut buf)?.min((b + 1 - at) as usize);
            for (what, (x, ms)) in
                [("stall", num("stall=")), ("drop", num("drop="))].into_iter().filter_map(|(w, v)| v.map(|v| (w, v)))
            {
                if at <= x && x < at + n as u64 && once.lock().unwrap().insert(path.to_string()) {
                    n = (x - at) as usize;
                    s.write_all(&buf[..n])?;
                    at += n as u64;
                    f.seek(SeekFrom::Start(at))?;
                    log.lock().unwrap().push((Instant::now(), format!("{what} at {at}")));
                    if what == "drop" {
                        return s.shutdown(std::net::Shutdown::Both);
                    }
                    std::thread::sleep(Duration::from_millis(ms));
                    n = f.read(&mut buf)?.min((b + 1 - at) as usize);
                }
            }
            if n == 0 {
                break;
            }
            if let Err(e) = s.write_all(&buf[..n]) {
                log.lock().unwrap().push((Instant::now(), format!("client gone at {at}: {e}")));
                return Err(e);
            }
            at += n as u64;
            if let Some((k, _)) = num("kbps=") {
                let due = t0 + Duration::from_secs_f64((at - a) as f64 * 8.0 / (k as f64 * 1000.0));
                std::thread::sleep(due.saturating_duration_since(Instant::now()));
            }
        }
    }
}
