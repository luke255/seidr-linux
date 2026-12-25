//! Which playlists have a picture of their own, and which are smart: only Navidrome's own API says.

use std::collections::BTreeSet;
use std::sync::Arc;

use seidr_core::server::Error;
use tokio::sync::watch;

use super::{Library, State, set};
use crate::db::{Prefs, Store, own};
use crate::session::Who;

/// Playlist ids.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pictures {
    /// These show it; the rest are a mosaic of their covers.
    pub own: Arc<BTreeSet<String>>,
    pub smart: Arc<BTreeSet<String>>,
    /// The server takes pictures for playlists (Navidrome 0.61 or later), which is where people's are kept too.
    pub taken: bool,
}

const OWN: &str = "playlist_pictures";
const SMART: &str = "smart_playlists";
const TAKEN: &str = "takes_pictures";

impl Pictures {
    /// As last seen, so a page opens offline as it was.
    pub(super) fn of(who: Option<&Who>, prefs: &Prefs) -> Pictures {
        let kept = |name| {
            let ids = who.and_then(|w| prefs.get(Store::Device, &own(name, w)));
            Arc::new(ids.and_then(|ids| serde_json::from_str(&ids).ok()).unwrap_or_default())
        };
        let taken = who.is_some_and(|w| prefs.get(Store::Device, &own(TAKEN, w)).is_some());
        Pictures { own: kept(OWN), smart: kept(SMART), taken }
    }

    fn keep(&self, who: &Who, prefs: &Prefs) {
        for (name, ids) in [(OWN, &self.own), (SMART, &self.smart)] {
            prefs.set(Store::Device, &own(name, who), serde_json::to_string(&**ids).ok().as_deref());
        }
        prefs.set(Store::Device, &own(TAKEN, who), self.taken.then_some("true"));
    }
}

impl Library {
    pub fn pictures(&self) -> watch::Receiver<Pictures> {
        self.pictures.subscribe()
    }

    pub(super) fn publish_pictures(&self, s: &State) {
        set(&self.pictures, s.pictures.clone());
    }

    pub(super) async fn refresh_pictures(&self) -> Result<(), Error> {
        let client = self.client()?;
        let asked = match client.native() {
            Ok(native) => native.playlists().await,
            Err(e) => Err(e),
        };
        let found = match asked {
            Ok(all) => {
                let ids = |keep: fn(&seidr_core::server::native::Playlist) -> bool| {
                    Arc::new(all.list.iter().filter(|p| keep(p)).map(|p| p.id.clone()).collect())
                };
                Pictures { own: ids(|p| p.has_picture), smart: ids(|p| p.rules.is_some()), taken: all.takes_pictures }
            }
            Err(Error::NotNavidrome) => Pictures::default(),
            Err(e) => return Err(e),
        };
        let who = client.who();
        self.land(who, |s| {
            if s.pictures == found {
                return;
            }
            found.keep(who, &self.p.prefs);
            s.pictures = found;
            self.publish_pictures(s);
        });
        Ok(())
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
        });
        // Its cover id moves with it: every screen and download follows from that.
        self.p.bus.edited(playlist);
        if let Err(e) = self.refresh_playlists().await {
            log::info!("listing not fetched after a new picture: {e}");
        }
        Ok(())
    }
}
