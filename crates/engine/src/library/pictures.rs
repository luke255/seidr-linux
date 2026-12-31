//! Which playlists have a picture of their own, which are smart, and what's in the folders: only Navidrome's own API says.

use std::collections::BTreeSet;
use std::sync::Arc;

use seidr_core::folders::{self, Listed};
use seidr_core::server::{Error, native};
use seidr_core::sync::SourceType;
use tokio::sync::watch;

use super::{Library, State, set};
use crate::db::{Db, Prefs, Store, own};
use crate::server::Client;
use crate::session::Who;
use crate::sync_store::Account;

/// Playlist ids, as last listed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pictures {
    /// These show it; the rest are a mosaic of their covers.
    pub own: Arc<BTreeSet<String>>,
    pub smart: Arc<BTreeSet<String>>,
    /// The server takes pictures for playlists (Navidrome 0.61 or later), which is where people's are kept too.
    pub taken: bool,
    /// It's Navidrome, so smart playlists and folders can be made.
    pub native: bool,
    /// What each folder's rules name.
    pub(super) folders: Arc<Listed>,
}

const OWN: &str = "playlist_pictures";
const SMART: &str = "smart_playlists";
const TAKEN: &str = "takes_pictures";
const NATIVE: &str = "navidrome";
const FOLDERS: &str = "playlist_folders";

impl Pictures {
    /// As last seen, so a page opens offline as it was.
    pub(crate) fn kept(who: Option<&Who>, prefs: &Prefs) -> Pictures {
        fn read<T: Default + serde::de::DeserializeOwned>(text: Option<String>) -> Arc<T> {
            Arc::new(text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default())
        }
        let text = |name| who.and_then(|w| prefs.get(Store::Device, &own(name, w)));
        Pictures {
            own: read(text(OWN)),
            smart: read(text(SMART)),
            taken: text(TAKEN).is_some(),
            native: text(NATIVE).is_some(),
            folders: read(text(FOLDERS)),
        }
    }

    /// Whether something else than an edit of its own can change what's in this source: all but ordinary playlists, albums and
    /// loved songs.
    pub(crate) fn may_be_ruled(&self, source: &str) -> bool {
        let playlist = source.strip_prefix(SourceType::Playlist.as_str()).and_then(|s| s.strip_prefix(':'));
        playlist.is_some_and(|id| !self.native || self.smart.contains(id))
    }

    fn keep(&self, who: &Who, prefs: &Prefs) {
        for (name, ids) in [(OWN, &self.own), (SMART, &self.smart)] {
            prefs.set(Store::Device, &own(name, who), serde_json::to_string(&**ids).ok().as_deref());
        }
        prefs.set(Store::Device, &own(FOLDERS, who), serde_json::to_string(&*self.folders).ok().as_deref());
        for (name, on) in [(TAKEN, self.taken), (NATIVE, self.native)] {
            prefs.set(Store::Device, &own(name, who), on.then_some("1"));
        }
    }
}

/// A heart or a play of `who`'s made here is on its way, or there: what goes by rules may have `songs` again (None: any).
pub(crate) fn facts_moved(db: &Db, prefs: &Prefs, who: &Who, songs: Option<&[String]>) {
    let Some(id) = who.id() else { return };
    let seen = Pictures::kept(Some(who), prefs);
    let account = Account::new(db.clone(), &id.id(), id.pool());
    if let Err(e) = account.facts_moved(songs, |source| seen.may_be_ruled(source)) {
        log::warn!("what was taken out here may be out of date: {e}");
    }
}

impl Library {
    pub fn pictures(&self) -> watch::Receiver<Pictures> {
        self.pictures.subscribe()
    }

    /// `who`'s, in use or not.
    pub(crate) fn pictures_of(&self, who: &Who) -> Pictures {
        Pictures::kept(Some(who), &self.p.prefs)
    }

    pub(super) fn publish_pictures(&self, s: &State) {
        set(&self.pictures, s.pictures.clone());
    }

    pub(super) async fn refresh_pictures(&self) -> Result<(), Error> {
        let client = self.client()?;
        match self.list_natively(&client).await {
            Err(Error::NotNavidrome) => {
                self.found(client.who(), |old| Pictures { folders: old.folders.clone(), ..Pictures::default() });
                Ok(())
            }
            asked => asked.map(drop),
        }
    }

    /// Every playlist as Navidrome's own API has it, and what that shows is noted.
    pub(crate) async fn list_natively(&self, client: &Client) -> Result<Vec<native::Playlist>, Error> {
        let all = client.native()?.playlists().await?;
        let ids = |keep: fn(&native::Playlist) -> bool| {
            Arc::new(all.list.iter().filter(|p| keep(p)).map(|p| p.id.clone()).collect())
        };
        let found = Pictures {
            own: ids(|p| p.has_picture),
            smart: ids(|p| p.rules.is_some()),
            taken: all.takes_pictures,
            native: true,
            folders: Arc::new(folders::listed(&all.list)),
        };
        let who = client.who();
        if who.id().is_some() {
            self.p.bus.hooks().iter().for_each(|h| h.rules(who, &all.list));
        }
        self.found(who, |_| found);
        Ok(all.list)
    }

    fn found(&self, who: &Who, new: impl FnOnce(&Pictures) -> Pictures) {
        self.land(who, |s| {
            let new = new(&s.pictures);
            if s.pictures == new {
                return;
            }
            new.keep(who, &self.p.prefs);
            let moved = s.pictures.folders != new.folders || s.pictures.own != new.own;
            s.pictures = new;
            self.publish_pictures(s);
            if moved {
                self.publish_playlists(s);
            }
        });
    }

    /// Makes `jpeg` the playlist's picture, or with None, takes its own off so that the mosaic shows again.
    pub async fn set_picture(&self, playlist: &str, jpeg: Option<&[u8]>) -> Result<(), Error> {
        let client = self.client()?;
        if client.who().login.guest {
            return Err(Error::ReadOnly);
        }
        match jpeg {
            Some(jpeg) => client.native()?.set_picture(playlist, jpeg).await?,
            None => client.native()?.remove_picture(playlist).await?,
        }
        self.land(client.who(), |s| {
            let ids = Arc::make_mut(&mut s.pictures.own);
            if jpeg.is_some() {
                ids.insert(playlist.to_owned())
            } else {
                ids.remove(playlist)
            };
            s.pictures.keep(client.who(), &self.p.prefs);
            self.publish_pictures(s);
            self.publish_playlists(s);
        });
        // Its cover id moves with it: every screen and download follows from that.
        self.p.bus.edited(playlist);
        if let Err(e) = self.refresh_playlists().await {
            log::info!("listing not fetched after a new picture: {e}");
        }
        Ok(())
    }
}
