//! People's pictures. Navidrome has nowhere to keep one, but it keeps pictures for playlists, so each person's is that of
//! their public `Seidr: Profile` playlist: it follows them to their other devices, and other people's can show it. A copy
//! of each account's here is kept as a file, as the picker shows before anybody's in use, or online. Android's
//! `Avatars.kt`.

use std::collections::{BTreeMap, HashSet};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use seidr_core::connect::json::Value;
use seidr_core::faces::{Face, faces, profiles};
use seidr_core::server::model::Playlist;
use seidr_core::server::{AccountId, Error, PlaylistChange};
use seidr_core::synced::{Comment, List, PICTURE, Setting, has_picture, read};
use tokio::sync::{Mutex, watch};

use crate::accounts::Theirs;
use crate::clock::now_ms;
use crate::db::{Prefs, Store, own_by_id};
use crate::listing::Listing;
use crate::server::{Client, Clients, private_dir};
use crate::session::Who;
use crate::{Boxed, Worker};

/// The cover id of the copy here. It changes with the picture.
const COVER: &str = "avatar";
const SIZE: u32 = 600;

pub struct Avatars {
    dir: PathBuf,
    clients: Arc<Clients>,
    listing: Arc<Listing>,
    prefs: Prefs,
    work: Worker,
    /// Moves when one here does.
    news: watch::Sender<u32>,
    /// One change at a time; and who's signed out, whose picture mustn't come back.
    turn: Mutex<HashSet<AccountId>>,
    me: Weak<Avatars>,
}

impl Avatars {
    pub(crate) fn new(
        dir: PathBuf,
        clients: Arc<Clients>,
        listing: Arc<Listing>,
        prefs: Prefs,
        work: Worker,
    ) -> io::Result<Arc<Avatars>> {
        private_dir(&dir)?;
        let (news, turn) = (watch::Sender::default(), Mutex::default());
        Ok(Arc::new_cyclic(|me| Avatars { dir, clients, listing, prefs, work, news, turn, me: me.clone() }))
    }

    pub fn news(&self) -> watch::Receiver<u32> {
        self.news.subscribe()
    }

    /// The picture of an account here, if there's one.
    pub fn file(&self, id: &AccountId) -> Option<PathBuf> {
        Some(self.place(id)).filter(|f| f.metadata().is_ok_and(|m| m.len() > 0))
    }

    /// Everybody on the server with a picture or a colour, by [`seidr_core::faces::key`].
    pub fn faces(&self) -> BTreeMap<String, Face> {
        self.listing.now().map(|l| faces(&l.playlists)).unwrap_or_default()
    }

    fn place(&self, id: &AccountId) -> PathBuf {
        self.dir.join(format!("{}.jpg", id.key()))
    }

    /// Follows what's changed on another device while whoever's in use is.
    pub(crate) async fn run(self: Arc<Self>) {
        let mut listing = self.listing.watch();
        while listing.changed().await.is_ok() {
            let Some(now) = listing.borrow_and_update().clone().filter(|l| !l.kept) else { continue };
            if let Some(id) = now.who.id()
                && !now.who.login.guest
                && let Err(e) = self.catch_up(&now.who, id, &now.playlists).await
            {
                log::info!("a picture not checked: {e}");
            }
        }
    }

    async fn catch_up(&self, who: &Who, id: &AccountId, all: &[Playlist]) -> Result<(), Error> {
        let gone = self.turn.lock().await;
        if gone.contains(id) { Ok(()) } else { self.follow(who, id, all).await }
    }

    /// Has here what's on the server, going by `all` its playlists.
    async fn follow(&self, who: &Who, id: &AccountId, all: &[Playlist]) -> Result<(), Error> {
        let theirs = profiles(all, &who.login.username);
        let there = self.file(id).is_some();
        let Some(list) = theirs.first().filter(|l| has_picture(l.comment.as_deref())) else {
            if there {
                self.drop_copy(id);
            }
            return Ok(());
        };
        let Some(cover) = &list.cover_art else { return Ok(()) };
        if there && self.prefs.get(Store::Device, &own_by_id(COVER, id)).as_ref() == Some(cover) {
            return Ok(());
        }
        let client = self.clients.of(who);
        let reply = client.fetch(&client.cover(cover, SIZE)?, &[]).await?;
        if reply.is_ok() && reply.kind().starts_with("image/") {
            let picture = reply.body().await?;
            self.keep(id, picture, Some(cover.clone())).await;
        }
        Ok(())
    }

    async fn keep(&self, id: &AccountId, picture: Vec<u8>, cover: Option<String>) {
        let place = self.place(id);
        match self.work.blocking(move || write(&place, &picture)).await {
            Ok(()) => {
                self.prefs.set(Store::Device, &own_by_id(COVER, id), cover.as_deref());
                self.news.send_modify(|n| *n = n.wrapping_add(1));
            }
            Err(e) => log::warn!("a picture can't be kept: {e}"),
        }
    }

    fn drop_copy(&self, id: &AccountId) {
        if let Err(e) = std::fs::remove_file(self.place(id))
            && e.kind() != io::ErrorKind::NotFound
        {
            log::warn!("a picture can't be removed: {e}");
        }
        self.prefs.set(Store::Device, &own_by_id(COVER, id), None);
        self.news.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Makes `jpeg` the picture of whoever's in use. It goes on to the end once begun.
    pub fn set(&self, jpeg: Vec<u8>) -> impl Future<Output = Result<(), Error>> + Send + use<> {
        self.change(|me, who, jpeg| async move { me.put(&who, jpeg).await }, jpeg)
    }

    /// Back to an initial, everywhere.
    pub fn remove(&self) -> impl Future<Output = Result<(), Error>> + Send + use<> {
        self.change(|me, who, _| async move { me.take_away(&who).await }, vec![])
    }

    fn change<F: Future<Output = Result<(), Error>> + Send + 'static>(
        &self,
        f: fn(Arc<Avatars>, Who, Vec<u8>) -> F,
        jpeg: Vec<u8>,
    ) -> impl Future<Output = Result<(), Error>> + Send + use<F> {
        let (me, who) = (self.me.upgrade(), self.clients.now().map(|c| c.who().clone()));
        let going = self.work.to_the_end(async move {
            let (Some(me), who) = (me, who?) else { return Ok(()) };
            if who.login.guest {
                return Err(Error::Limited);
            }
            f(me, who, jpeg).await
        });
        async move { going.await.unwrap_or(Ok(())) }
    }

    async fn put(self: Arc<Self>, who: &Who, jpeg: Vec<u8>) -> Result<(), Error> {
        let Some(id) = who.id() else { return Ok(()) };
        let _turn = self.turn.lock().await;
        let client = self.clients.of(who);
        let all = client.strict.playlists().await?.into_inner();
        let found = profiles(&all, &who.login.username).first().map(|p| (*p).clone());
        let list = match &found {
            Some(list) => list.clone(),
            None => {
                let made = client.strict.create_playlist(List::Profile.title(), &[]).await?;
                made.ok_or(Error::Incomplete("no id"))?
            }
        };
        let done = async {
            client.native()?.set_picture(&list.id, &jpeg).await?;
            say(&client, &list, true).await
        };
        if let Err(e) = done.await {
            // Without a picture it would stand for a blank one.
            if found.is_none()
                && let Err(e) = client.strict.delete_playlist(&list.id).await
            {
                log::warn!("a profile made for a picture that failed is left: {e}");
            }
            return Err(e);
        }
        let all = client.strict.playlists().await.map(|l| l.into_inner()).unwrap_or_default();
        let cover = profiles(&all, &who.login.username).first().and_then(|p| p.cover_art.clone());
        self.keep(id, jpeg, cover).await;
        self.look_again();
        Ok(())
    }

    async fn take_away(self: Arc<Self>, who: &Who) -> Result<(), Error> {
        let Some(id) = who.id() else { return Ok(()) };
        let _turn = self.turn.lock().await;
        let client = self.clients.of(who);
        let all = client.strict.playlists().await?.into_inner();
        let mine = profiles(&all, &who.login.username);
        // The playlist stays: it has their colour too.
        if let Some(list) = mine.first() {
            say(&client, list, false).await?;
        }
        for list in mine {
            client.native()?.remove_picture(&list.id).await?;
        }
        self.drop_copy(id);
        self.look_again();
        Ok(())
    }

    fn look_again(&self) {
        let listing = self.listing.clone();
        self.work.spawn(async move { drop(listing.refresh().await) }).detach();
    }
}

/// Writes in the profile whether it has a picture, leaving the rest as it is.
async fn say(client: &Client, list: &Playlist, has: bool) -> Result<(), Error> {
    let was = list.comment.as_deref().and_then(Comment::parse);
    if was.as_ref().is_some_and(Comment::too_new) {
        log::info!("the profile is from a newer version");
        return Ok(());
    }
    let mut set = was.as_ref().map(|c| c.now.set.clone()).unwrap_or_default();
    let past = read(List::Profile, list.comment.as_deref()).get(PICTURE).map_or(0, |p| p.at).saturating_add(1);
    set.insert(PICTURE.into(), Setting::new(Value::bool(has), now_ms().max(past)));
    let comment = Some(Comment::next(was.as_ref(), set, now_ms()).write());
    let change = PlaylistChange { comment, public: Some(List::Profile.public()), ..PlaylistChange::default() };
    client.strict.update_playlist(&list.id, &change).await
}

/// Whole, or as it was.
fn write(to: &Path, bytes: &[u8]) -> io::Result<()> {
    let part = to.with_extension("tmp");
    let mut f = std::fs::File::create(&part)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    std::fs::rename(part, to)
}

impl Theirs for Avatars {
    fn arrive(&self, who: &Who) {
        if let (Some(me), Some(id)) = (self.me.upgrade(), who.id().cloned()) {
            self.work.spawn(async move { _ = me.turn.lock().await.remove(&id) }).detach();
        }
    }

    fn refresh(&self, who: &Who) -> Boxed<'_, ()> {
        let who = who.clone();
        Box::pin(async move {
            let Some(id) = who.id().filter(|_| !who.login.guest) else { return };
            let gone = self.turn.lock().await;
            if gone.contains(id) {
                return;
            }
            let done = match self.clients.of(&who).strict.playlists().await {
                Ok(all) => self.follow(&who, id, &all).await,
                Err(e) => Err(e),
            };
            if let Err(e) = done {
                log::info!("a picture not checked: {e}");
            }
        })
    }

    fn forget(&self, id: &AccountId) -> Boxed<'_, ()> {
        let id = id.clone();
        Box::pin(async move {
            let mut gone = self.turn.lock().await;
            self.drop_copy(&id);
            gone.insert(id);
        })
    }
}

#[cfg(test)]
mod tests;
