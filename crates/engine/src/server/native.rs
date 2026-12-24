//! Navidrome's own API, as one login. It never touches the server's status: a server may not have it, or a proxy may keep
//! it from us, and be reached all the same.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as Lock};

use reqwest::Method;
use seidr_core::server::native::{self as nd, Page, Play, Playlist, Playlists, SongPlays, Track, User};
use seidr_core::server::{Error, Secret, UNAVAILABLE, Why, native_address};
use serde_json::{Map, Value};
use tokio::sync::Mutex;

use super::Line;
use crate::http::{For, Reply};
use crate::{lock, random_hex};

/// Exactly this. With `; charset=utf-8`, Navidrome takes a playlist for an M3U to import.
const JSON: &str = "application/json";
/// Plays asked for at once.
const LOG: usize = 1000;
/// Songs asked for by id at once: they're all in the address.
const IDS: usize = 100;

pub struct Native {
    line: Arc<Line>,
    token: Lock<Option<Secret>>,
    /// Held while signing in, with how the last try ended.
    signing: Mutex<Option<Error>>,
    tries: AtomicU64,
}

struct Ask<'a> {
    method: Method,
    path: &'a [&'a str],
    fields: &'a [(&'a str, &'a str)],
    body: Option<(&'a str, Vec<u8>)>,
}

impl Native {
    pub(super) fn new(line: Arc<Line>) -> Native {
        Native { line, token: Lock::default(), signing: Mutex::default(), tries: AtomicU64::new(0) }
    }

    /// The session's token, signing in if there isn't one: once, however many ask, as Navidrome limits how often. Those
    /// who waited share how it went, a failure too.
    pub(crate) async fn token(&self) -> Result<Secret, Error> {
        let kept = || lock(&self.token).clone();
        if let Some(t) = kept() {
            return Ok(t);
        }
        let before = self.tries.load(Ordering::SeqCst);
        let mut last = self.signing.lock().await;
        if let Some(t) = kept() {
            return Ok(t);
        }
        if self.tries.load(Ordering::SeqCst) != before
            && let Some(e) = last.clone()
        {
            return Err(e);
        }
        let got = self.sign_in().await;
        *last = got.as_ref().err().cloned();
        self.tries.fetch_add(1, Ordering::SeqCst);
        if let Ok(t) = &got {
            *lock(&self.token) = Some(t.clone());
        }
        got
    }

    /// Drops `refused`, unless there's a newer one already.
    pub(crate) fn forget(&self, refused: &Secret) {
        lock(&self.token).take_if(|t| t == refused);
    }

    /// Drops the token: signed out.
    pub(crate) fn sign_out(&self) {
        *lock(&self.token) = None;
    }

    async fn sign_in(&self) -> Result<Secret, Error> {
        let login = &self.line.who.login;
        let to = native_address(&login.url, &["auth", "login"], &[])?;
        let body = nd::sign_in(&login.username, &login.password);
        let reply = self.line.http.send(Method::POST, &to, &[], Some((JSON, body))).await?;
        match reply.status() {
            404 => return Err(Error::NotNavidrome),
            code if UNAVAILABLE.contains(&code) => return Err(proxy(code)),
            code if !reply.is_ok() => return Err(Error::Http(code)),
            // LMS answers any address with its web page. (So may a hotel's Wi-Fi, for a moment: whoever asks finds out
            // again next time.)
            _ if reply.kind().ends_with("/html") => return Err(Error::NotNavidrome),
            _ => {}
        }
        let token = nd::object(&reply.body().await?)?.get("token").and_then(Value::as_str).map(Secret::new);
        token.filter(|t| !t.expose().is_empty()).ok_or(Error::Incomplete("no token"))
    }

    /// The event stream, open. [`Error::NotNavidrome`] if there isn't one.
    pub(crate) async fn events(&self) -> Result<Reply, Error> {
        let token = self.token().await?;
        let to = native_address(&self.line.who.login.url, &["api", "events"], &[("jwt", token.expose())])?;
        let reply = self.line.http.get(For::Media, &to, &[("accept", "text/event-stream")]).await?;
        match reply.status() {
            401 => self.forget(&token),
            404 => return Err(Error::NotNavidrome),
            _ => {}
        }
        if reply.is_ok() { Ok(reply) } else { Err(Error::Http(reply.status())) }
    }

    /// Signs in again once if the token has expired. Gives the total, if the reply has one, and its body.
    async fn ask(&self, ask: Ask<'_>) -> Result<(Option<String>, Vec<u8>), Error> {
        let path: Vec<_> = ["api"].iter().chain(ask.path).copied().collect();
        let to = native_address(&self.line.who.login.url, &path, ask.fields)?;
        for again in [false, true] {
            let token = self.token().await?;
            let bearer = format!("Bearer {}", token.expose());
            let headers = [("x-nd-authorization", bearer.as_str())];
            let http = &self.line.http;
            let reply = if ask.method == Method::GET {
                http.get(For::Screens, &to, &headers).await?
            } else {
                http.send(ask.method.clone(), &to, &headers, ask.body.clone()).await?
            };
            match reply.status() {
                401 if !again => {
                    self.forget(&token);
                    continue;
                }
                code @ 400..500 => return Err(Error::NativeRefused(code)),
                code if UNAVAILABLE.contains(&code) => return Err(proxy(code)),
                code if !reply.is_ok() => return Err(Error::Http(code)),
                _ => {}
            }
            let total = reply.header("x-total-count").map(str::to_owned);
            return Ok((total, reply.body().await?));
        }
        Err(Error::NativeRefused(401))
    }

    async fn get(&self, path: &[&str], fields: &[(&str, &str)]) -> Result<Vec<u8>, Error> {
        Ok(self.ask(Ask { method: Method::GET, path, fields, body: None }).await?.1)
    }

    async fn write(&self, method: Method, path: &[&str], body: Option<Vec<u8>>) -> Result<Vec<u8>, Error> {
        Ok(self.ask(Ask { method, path, fields: &[], body: body.map(|b| (JSON, b)) }).await?.1)
    }

    /// Part of a list, whole or an error.
    async fn page<T>(
        &self,
        list: &str,
        (sort, order): (&str, &str),
        (start, size): (usize, usize),
        row: impl Fn(&Map<String, Value>) -> Option<T>,
    ) -> Result<Page<T>, Error> {
        let (from, to) = (start.to_string(), (start + size).to_string());
        let fields = [("_sort", sort), ("_order", order), ("_start", from.as_str()), ("_end", to.as_str())];
        let (total, body) = self.ask(Ask { method: Method::GET, path: &[list], fields: &fields, body: None }).await?;
        nd::page(&body, total.as_deref(), (start, size), row)
    }

    /// Every playlist this login can see, and whether the server takes pictures for them.
    pub async fn playlists(&self) -> Result<Playlists, Error> {
        nd::playlists(&self.get(&["playlist"], &[]).await?)
    }

    pub async fn playlist(&self, id: &str) -> Result<Playlist, Error> {
        nd::playlist(&nd::object(&self.get(&["playlist", id], &[]).await?)?).ok_or(Error::Incomplete("playlist"))
    }

    /// The playlists this login has starred, by id, with when. That it answers at all means they can be.
    pub async fn starred_playlists(&self) -> Result<Vec<(String, Option<String>)>, Error> {
        nd::starred(&self.get(&["playlist"], &[("starred", "true")]).await?)
    }

    /// Changes just these `fields`; Navidrome keeps the rest.
    pub async fn update_playlist(&self, id: &str, fields: Map<String, Value>) -> Result<(), Error> {
        self.write(Method::PUT, &["playlist", id], Some(json(fields))).await.map(drop)
    }

    /// Makes one from `fields` (`name`, `rules`, `public`…). Its id.
    pub async fn create_playlist(&self, fields: Map<String, Value>) -> Result<String, Error> {
        let made = nd::object(&self.write(Method::POST, &["playlist"], Some(json(fields))).await?)?;
        made.get("id").and_then(Value::as_str).map(str::to_owned).ok_or(Error::Incomplete("no id"))
    }

    pub async fn delete_playlist(&self, id: &str) -> Result<(), Error> {
        self.write(Method::DELETE, &["playlist", id], None).await.map(drop)
    }

    pub async fn set_picture(&self, playlist: &str, jpeg: &[u8]) -> Result<(), Error> {
        let (kind, body) = nd::picture(jpeg, &format!("seidr-{}", random_hex(12)));
        let path = ["playlist", playlist, "image"];
        self.ask(Ask { method: Method::POST, path: &path, fields: &[], body: Some((&kind, body)) }).await.map(drop)
    }

    /// Back to the server's mosaic.
    pub async fn remove_picture(&self, playlist: &str) -> Result<(), Error> {
        self.write(Method::DELETE, &["playlist", playlist, "image"], None).await.map(drop)
    }

    /// Every song by how often this login has played it, most first.
    pub async fn songs_by_plays(&self, start: usize, size: usize) -> Result<Page<SongPlays>, Error> {
        self.page("song", ("play_count", "DESC"), (start, size), nd::song_plays).await
    }

    /// Which of `ids` have lost their files.
    pub async fn missing_songs(&self, ids: &[String]) -> Result<HashSet<String>, Error> {
        let rows = self.by_id(ids, nd::song_plays).await?;
        Ok(rows.into_iter().filter(|s| s.missing).map(|s| s.id).collect())
    }

    /// `ids`' songs, as a year's statistics need them. One the server has forgotten is left out.
    pub async fn tracks(&self, ids: &[String]) -> Result<Vec<Track>, Error> {
        self.by_id(ids, nd::track).await
    }

    async fn by_id<T>(&self, ids: &[String], row: fn(&Map<String, Value>) -> Option<T>) -> Result<Vec<T>, Error> {
        let mut out = Vec::new();
        for ids in ids.chunks(IDS) {
            let end = ids.len().to_string();
            let mut fields = vec![("_start", "0"), ("_end", end.as_str())];
            fields.extend(ids.iter().map(|id| ("id", id.as_str())));
            out.extend(nd::list(&self.get(&["song"], &fields).await?, row)?);
        }
        Ok(out)
    }

    /// This login's own plays, newest first (Navidrome 0.59 or later; [`Error::NativeRefused`] 404 without a log).
    pub async fn plays(&self, start: usize, size: usize) -> Result<Page<Play>, Error> {
        self.page("scrobble", ("submissionTime", "DESC"), (start, size), nd::play).await
    }

    /// Every one since `since` (epoch ms), and maybe some before, newest first. All of them or an error.
    pub async fn plays_since(&self, since: i64) -> Result<Vec<Play>, Error> {
        let (mut out, mut seen) = (Vec::new(), HashSet::new());
        let mut start = 0;
        loop {
            let page = self.plays(start, LOG).await?;
            if !nd::in_order(&page.rows) {
                return Err(Error::Incomplete("plays out of order"));
            }
            start += page.rows.len();
            let reached = page.rows.last().is_none_or(|p| p.at <= since);
            // A song played meanwhile pushes the last page's end onto this one.
            out.extend(page.rows.into_iter().filter(|p| seen.insert(p.id.clone())));
            if reached || start >= page.total {
                return Ok(out);
            }
        }
    }

    /// The first in the log, or None if it's empty.
    pub async fn first_play(&self) -> Result<Option<Play>, Error> {
        match self.plays(0, 1).await?.total {
            0 => Ok(None),
            n => Ok(self.plays(n - 1, 1).await?.rows.pop()),
        }
    }

    /// The user of that name, however it's typed. Admins only.
    pub async fn user(&self, username: &str) -> Result<Option<User>, Error> {
        nd::user(&self.get(&["user"], &[]).await?, username)
    }

    /// Makes an ordinary user. Admins only.
    pub async fn create_user(&self, username: &str, password: &Secret) -> Result<(), Error> {
        self.write(Method::POST, &["user"], Some(nd::new_user(username, password))).await.map(drop)
    }

    /// Admins only, and never for one: refused here, without asking.
    pub async fn set_password(&self, user: &User, password: &Secret) -> Result<(), Error> {
        if user.is_admin {
            return Err(Error::NativeRefused(403));
        }
        let path = ["user", user.id.as_str()];
        let now = nd::object(&self.get(&path, &[]).await?)?;
        // As they are now, not as they were listed.
        if now.get("isAdmin").and_then(Value::as_bool) != Some(false) {
            return Err(Error::NativeRefused(403));
        }
        self.write(Method::PUT, &path, Some(nd::with_password(now, password))).await.map(drop)
    }
}

fn json(fields: Map<String, Value>) -> Vec<u8> {
    Value::Object(fields).to_string().into_bytes()
}

fn proxy(code: u16) -> Error {
    Error::OutOfReach { why: Why::Proxy(code), sent: true }
}
