//! What Seiðr says about its own running, in two files of its own: this run and what came before it. A Flatpak can't read
//! the desktop's log. `Share a log` shows them, with what's private taken out (core's `log_export`); passwords and tokens
//! never get as far as the file.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

pub use log;
use log::{Level, LevelFilter, Log, Metadata, Record};
use seidr_core::log_export::{LINES, hide_secrets, redact};

use crate::{Engine, Task, lock};
use seidr_core::server::Error;

const NOW: &str = "seidr.log";
const BEFORE: &str = "seidr.old.log";
/// A file this big gives way to a new one, and takes the place of the one before it.
const FULL: u64 = 1024 * 1024;
/// How long the server has to say what it is.
const SERVER: Duration = Duration::from_secs(5);

struct Book {
    dir: PathBuf,
    file: Mutex<Option<(File, u64)>>,
}

static BOOK: OnceLock<Book> = OnceLock::new();

impl Book {
    fn open(dir: &Path) -> io::Result<Book> {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        let book = Book { dir: dir.into(), file: Mutex::default() };
        *lock(&book.file) = Some(book.turn_over()?);
        Ok(book)
    }

    /// An empty file; what was said until now is the one before.
    fn turn_over(&self) -> io::Result<(File, u64)> {
        let now = self.dir.join(NOW);
        if fs::metadata(&now).is_ok_and(|m| m.len() > 0) {
            fs::rename(&now, self.dir.join(BEFORE))?;
        }
        Ok((OpenOptions::new().create(true).append(true).mode(0o600).open(now)?, 0))
    }

    fn write(&self, level: Level, from: &str, said: &str) {
        let at = jiff::ZonedDateTime::now().strftime("%m-%d %H:%M:%S%.3f").to_string();
        let letter = level.as_str().get(..1).unwrap_or("?");
        let line = format!("{at} {letter} {from}: {}\n", hide_secrets(said));
        if level <= Level::Warn {
            eprint!("{line}");
        }
        let mut file = lock(&self.file);
        if file.as_ref().is_some_and(|(_, len)| *len > FULL) {
            *file = self.turn_over().ok();
        }
        // With nowhere to write, there's nobody to tell either.
        if let Some((f, len)) = &mut *file
            && f.write_all(line.as_bytes()).is_ok()
        {
            *len = len.saturating_add(line.len().try_into().unwrap_or(u64::MAX));
        }
    }

    /// The last lines of both, oldest first.
    fn read(&self) -> io::Result<String> {
        let one = |name| match fs::read(self.dir.join(name)) {
            Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(e),
        };
        let all = one(BEFORE)? + &one(NOW)?;
        let lines: Vec<_> = all.lines().collect();
        Ok(lines[lines.len().saturating_sub(LINES)..].join("\n"))
    }
}

struct Ears;

impl Log for Ears {
    fn enabled(&self, m: &Metadata<'_>) -> bool {
        m.level() <= if m.target().starts_with("seidr") { Level::Info } else { Level::Warn }
    }

    fn log(&self, r: &Record<'_>) {
        if self.enabled(r.metadata()) {
            say(r.level(), r.target(), &r.args().to_string());
        }
    }

    fn flush(&self) {}
}

/// Begins this run's log in `dir`: what the engine says, and a crash. Once, and only by the app that has the window.
pub fn begin(dir: &Path, version: &str) {
    match Book::open(dir) {
        Ok(book) => {
            if BOOK.set(book).is_err() {
                return;
            }
        }
        Err(e) => return eprintln!("seidr: no log is kept: {e}"),
    }
    if log::set_logger(&Ears).is_ok() {
        log::set_max_level(LevelFilter::Info);
    }
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |why| {
        if let Some(book) = BOOK.get() {
            let trace = std::backtrace::Backtrace::force_capture();
            book.write(Level::Error, "panic", &format!("{why}\n{trace}"));
        }
        usual(why);
    }));
    log::info!("Seiðr {version} starts");
}

/// For what isn't said through `log`: the toolkit's own warnings.
pub fn say(level: Level, from: &str, said: &str) {
    if let Some(book) = BOOK.get() {
        book.write(level, from, said);
    }
}

pub fn gstreamer() -> String {
    let (major, minor, micro, _) = gst::version();
    format!("{major}.{minor}.{micro}")
}

impl Engine {
    /// What `Share a log` shows: `heading` (what this app and computer are), the server, and the log, with everything
    /// private taken out. `known`: more exact words to take out, and what goes in place of each.
    pub fn shared_log(&self, heading: String, known: Vec<(String, &'static str)>) -> Task<String> {
        let accounts = self.accounts.watch().borrow().clone();
        let mut known = known;
        for a in accounts.accounts.iter() {
            known.push((a.url.trim_end_matches('/').into(), "<server>"));
            let host = url::Url::parse(&a.url).ok().and_then(|u| u.host_str().map(str::to_owned));
            known.extend(host.map(|h| (h, "<server>")));
            let who = if a.is_limited() { "<kid>" } else { "<user>" };
            known.push((a.username.clone(), who));
            known.extend(a.spelling.clone().map(|name| (name, who)));
            known.extend(a.kid_of.clone().map(|name| (name, "<user>")));
        }
        let kid = accounts.account_in_use().is_some_and(|a| a.is_limited());
        let kid = if kid { "Kid's login\n" } else { "" };
        let guest = if self.in_use().borrow().visitor.is_some() { "Playing for a guest\n" } else { "" };
        let client = self.clients.now();
        self.spawn(async move {
            let server = match client {
                Err(_) => "not signed in".into(),
                Ok(client) => match tokio::time::timeout(SERVER, client.strict.ping()).await {
                    Ok(Ok(r)) => about(&r),
                    Ok(Err(Error::Refused { code, .. })) => format!("refuses, with code {code}"),
                    _ => "unreachable".into(),
                },
            };
            let log = match BOOK.get().map(Book::read) {
                Some(Ok(log)) => log,
                Some(Err(e)) => format!("Couldn't read the log: {e}"),
                None => "Couldn't read the log: none is kept".into(),
            };
            redact(&format!("{heading}Server: {server}\n{kid}{guest}\n{log}\n"), &known)
        })
    }
}

fn about(r: &seidr_core::server::model::Reply) -> String {
    let or = |word: &Option<String>, other: &str| word.clone().unwrap_or_else(|| other.into());
    let open = if r.open_subsonic { ", OpenSubsonic" } else { "" };
    let (kind, version) = (or(&r.kind, "unknown"), or(&r.server_version, ""));
    format!("{kind} {version} (Subsonic API {}{open})", or(&r.version, "?"))
}

#[cfg(test)]
mod tests {
    use super::*;

    // SET-125
    #[test]
    fn this_run_and_the_last_and_no_more() {
        let dir = tempfile::tempdir().expect("folder");
        let at = dir.path().join("log");
        let first = Book::open(&at).expect("opens");
        first.write(Level::Info, "a", "one https://x.org/rest?u=ann&t=abc");
        let second = Book::open(&at).expect("opens");
        second.write(Level::Info, "a", "two");
        let all = second.read().expect("read");
        assert!(all.contains("one") && all.ends_with("I a: two") && !all.contains("abc") && !all.contains("ann"));
        drop(Book::open(&at).expect("opens"));
        let third = Book::open(&at).expect("opens");
        assert!(third.read().expect("read").contains("two"), "a run that said nothing takes no place");
        for n in 0..LINES + 10 {
            third.write(Level::Info, "a", &format!("line {n} {}", "x".repeat(300)));
        }
        let all = third.read().expect("read");
        assert_eq!(all.lines().count(), LINES);
        assert!(all.ends_with(&"x".repeat(300)) && !all.contains("two"));
        let size: u64 =
            fs::read_dir(&at).expect("there").map(|f| f.expect("one").metadata().expect("size").len()).sum();
        assert!(size < 3 * FULL);
    }
}
