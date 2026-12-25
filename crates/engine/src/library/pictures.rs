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
            for (name, ids) in [(OWN, &found.own), (SMART, &found.smart)] {
                let ids = serde_json::to_string(&**ids).ok();
                self.p.prefs.set(Store::Device, &own(name, who), ids.as_deref());
            }
            self.p.prefs.set(Store::Device, &own(TAKEN, who), found.taken.then_some("true"));
            s.pictures = found;
            self.publish_pictures(s);
        });
        Ok(())
    }
}
