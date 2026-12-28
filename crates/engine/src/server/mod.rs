//! The user's server: a [`Client`] for each login. Which half of it to ask matters: [`Strict`] for anything that decides
//! something, [`Screens`] for what's only shown.

mod lyrics;
mod media;
mod native;
mod screens;
mod store;
mod strict;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};

pub use lyrics::FoundLyrics;
pub use native::Native;
pub use screens::{Screens, Seen};
use seidr_core::server::{AccountId, Call, Error, Signed, UNAVAILABLE, Why, address, form, kept_key, model::Reply};
use store::Store;
pub(crate) use store::private_dir;
pub use strict::{Fresh, Strict};
use tokio::sync::watch;

use crate::http::{For, Http};
use crate::session::{InUse, Kind, Who};
use crate::status::ServerStatus;
use crate::{lock, random_hex};

/// Few people share a computer, and each login costs little, so this many are kept.
const MOST: usize = 12;

pub struct Clients {
    http: Arc<Http>,
    status: Arc<ServerStatus>,
    in_use: watch::Receiver<InUse>,
    responses: PathBuf,
    visitors: PathBuf,
    salt: String,
    /// Oldest first.
    recent: Mutex<Vec<Arc<Client>>>,
    /// Every client still at work, those no longer in `recent` too: signing out shuts what they keep things in.
    going: Mutex<Vec<(Who, Weak<Store>)>>,
}

impl Clients {
    pub(crate) fn new(
        http: Arc<Http>,
        status: Arc<ServerStatus>,
        in_use: watch::Receiver<InUse>,
        (responses, visitors): (PathBuf, PathBuf),
        salt: String,
    ) -> Clients {
        Clients { http, status, in_use, responses, visitors, salt, recent: Mutex::default(), going: Mutex::default() }
    }

    /// `who`'s, whoever's in use: for work that must finish as the login it began with.
    pub fn of(&self, who: &Who) -> Arc<Client> {
        let mut recent = lock(&self.recent);
        if let Some(at) = recent.iter().position(|c| c.line.who == *who) {
            let found = recent.remove(at);
            recent.push(found.clone());
            return found;
        }
        let store = match who.id() {
            Some(id) => Store::new(self.responses.join(id.key()), false),
            None => Store::new(self.visitors.join(random_hex(8)), true),
        };
        let line = Arc::new(Line {
            who: who.clone(),
            http: self.http.clone(),
            status: self.status.clone(),
            in_use: self.in_use.clone(),
            salt: self.salt.clone(),
        });
        let store = Arc::new(store);
        let mut going = lock(&self.going);
        going.retain(|(_, s)| s.strong_count() > 0);
        going.push((who.clone(), Arc::downgrade(&store)));
        drop(going);
        let made = Arc::new(Client::new(line, store));
        recent.push(made.clone());
        if recent.len() > MOST {
            recent.remove(0);
        }
        made
    }

    pub(crate) fn who_now(&self) -> Option<Who> {
        self.in_use.borrow().now().cloned()
    }

    /// Whoever's in use. Something made of several requests asks once and keeps it.
    pub fn now(&self) -> Result<Arc<Client>, Error> {
        let who = self.in_use.borrow().now().cloned().ok_or(Error::NotSignedIn)?;
        Ok(self.of(&who))
    }

    /// What an account last heard in answer to `call`, whether or not it can sign in just now.
    pub(crate) fn last_seen(&self, id: &AccountId, call: &Call) -> Option<Reply> {
        Reply::read(&Store::new(self.responses.join(id.key()), false).get(&call.key()?)?).ok()
    }

    /// Drops what's kept for anybody not in `here`: Seiðr was stopped while they were signing out.
    pub(crate) fn sweep(&self, here: &HashSet<String>) {
        for folder in std::fs::read_dir(&self.responses).into_iter().flatten().flatten() {
            if !folder.file_name().to_str().is_some_and(|name| here.contains(name)) {
                Store::new(folder.path(), false).close();
            }
        }
    }

    /// Signed out: what they last saw goes too.
    pub(crate) fn forget(&self, who: &Who) {
        // Held till its store is shut.
        let _one = self.of(who);
        // However they've signed in: an old password's client is theirs too.
        let theirs = |w: &Who| *w == *who || (who.id().is_some() && w.id() == who.id());
        lock(&self.recent).retain(|c| !theirs(&c.line.who));
        let stores: Vec<_> =
            lock(&self.going).iter().filter(|(w, _)| theirs(w)).filter_map(|(_, s)| s.upgrade()).collect();
        stores.iter().for_each(|s| s.close());
    }
}

/// Everything that talks to the server as one login, whoever's in use since.
pub struct Client {
    line: Arc<Line>,
    store: Arc<Store>,
    pub strict: Strict,
    pub screens: Screens,
    native: Native,
    lyrics: lyrics::Memory,
}

impl Client {
    fn new(line: Arc<Line>, store: Arc<Store>) -> Client {
        Client {
            strict: Strict::new(line.clone()),
            screens: Screens::new(line.clone(), store.clone()),
            native: Native::new(line.clone()),
            lyrics: lyrics::Memory::default(),
            line,
            store,
        }
    }

    pub fn who(&self) -> &Who {
        &self.line.who
    }

    /// Navidrome's own API. [`Error::NotNavidrome`] for a visitor, whose login is only for playing.
    pub fn native(&self) -> Result<&Native, Error> {
        if self.line.who.kind == Kind::Visitor { Err(Error::NotNavidrome) } else { Ok(&self.native) }
    }

    /// The token for the event stream, which a visitor's music needs too (someone may join its queue).
    pub(crate) fn events(&self) -> &Native {
        &self.native
    }

    /// The last reply to `call`, without the network. For showing only.
    pub fn kept(&self, call: &Call) -> Option<Reply> {
        self.kept_at(&call.key()?)
    }

    pub fn has_kept(&self, call: &Call) -> bool {
        call.key().is_some_and(|k| self.store.has(&k))
    }

    /// Keeps something worked out here as if the server had said it, for [`Client::kept_own`]. Waits on the disk.
    pub fn keep_own(&self, name: &str, id: &str, reply: Reply) {
        if let Err(e) = self.store.put(&kept_key(name, &[("id", id)]), &reply.write(), self.store.ask()) {
            log::warn!("{name} not kept: {e}");
        }
    }

    pub fn kept_own(&self, name: &str, id: &str) -> Option<Reply> {
        self.kept_at(&kept_key(name, &[("id", id)]))
    }

    fn kept_at(&self, key: &str) -> Option<Reply> {
        Reply::read(&self.store.get(key)?).ok()
    }
}

/// One login's way to the server: signs each request, and tells the status what it saw.
pub(crate) struct Line {
    pub who: Who,
    pub http: Arc<Http>,
    status: Arc<ServerStatus>,
    in_use: watch::Receiver<InUse>,
    salt: String,
}

impl Line {
    /// This login is the one in use.
    fn is_now(&self) -> bool {
        self.in_use.borrow().now() == Some(&self.who)
    }

    /// Another account's requests go on in the background, maybe to another server: they say nothing about this one's.
    fn answered(&self) {
        if self.is_now() {
            self.status.answered();
        }
    }

    /// `begun`: how old [`Http`] was when it was asked. What was under way when the computer slept or changed network fails
    /// later, when the server may have answered since.
    fn failed(&self, begun: u64) {
        if self.is_now() && begun == self.http.age() {
            self.status.failed();
        }
    }

    /// `call`'s address, signed afresh.
    fn sign(&self, call: &Call) -> Result<Signed, Error> {
        address(&self.who.login, call, &random_hex(8))
    }

    /// A cancelled request never gets as far as saying anything about the server: it's dropped where it waits.
    async fn ask(&self, call: &Call, what: For) -> Result<(Reply, Vec<u8>), Error> {
        let to = self.sign(call)?;
        let begun = self.http.age();
        let reply = if call.write {
            let kind = "application/x-www-form-urlencoded";
            self.http.send(reqwest::Method::POST, &to, &[], Some((kind, form(call).into_bytes()))).await
        } else {
            self.http.get(what, &to, &[]).await
        };
        let reply = self.heard(reply, begun)?;
        if !reply.is_ok() {
            return Err(Error::Http(reply.status()));
        }
        let body = reply.body().await.inspect_err(|_| self.failed(begun))?;
        let read = Reply::read(&body);
        match &read {
            // Something answered, but was it the server? A ping is how that's settled.
            Err(e) if e.out_of_reach() && call.endpoint == "ping" => self.failed(begun),
            Err(e) if e.out_of_reach() => {
                if self.is_now() {
                    self.status.doubt();
                }
            }
            _ => self.answered(),
        }
        read.map(|r| (r, body))
    }

    /// Sorts "there's nobody there" from an answer, and tells the status about the first and any answer that's plainly
    /// the server's.
    fn heard(&self, reply: Result<crate::http::Reply, Error>, begun: u64) -> Result<crate::http::Reply, Error> {
        let reply = reply.inspect_err(|_| self.failed(begun))?;
        if UNAVAILABLE.contains(&reply.status()) {
            self.failed(begun);
            return Err(Error::OutOfReach { why: Why::Proxy(reply.status()), sent: true });
        }
        if !reply.is_ok() {
            self.answered();
        }
        Ok(reply)
    }
}

#[cfg(test)]
pub(crate) mod tests;
