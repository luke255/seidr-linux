//! The playlists' listing: the one copy everything shows, and how the app learns that a playlist changed.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use seidr_core::listing::{changed, out_of_date};
use seidr_core::server::Error;
use seidr_core::server::model::Playlist;
use tokio::sync::{Mutex, watch};

use crate::bus::Bus;
use crate::server::{Client, Clients, Seen};
use crate::session::{InUse, Who};
use crate::task::Worker;

/// Every playlist `who` can see, our own hidden ones included.
#[derive(Clone, Debug)]
pub struct Listed {
    pub who: Who,
    pub playlists: Arc<Vec<Playlist>>,
    /// From the last-seen copy: to show, and nothing else.
    pub kept: bool,
    asked: u64,
}

pub struct Listing {
    clients: Arc<Clients>,
    in_use: watch::Receiver<InUse>,
    bus: Arc<Bus>,
    work: Worker,
    now: watch::Sender<Option<Listed>>,
    asks: AtomicU64,
    /// Held while a page has it looking again.
    looking: Arc<Mutex<()>>,
}

impl Listing {
    pub(crate) fn new(clients: Arc<Clients>, in_use: watch::Receiver<InUse>, bus: Arc<Bus>, work: Worker) -> Listing {
        let now = watch::Sender::new(None);
        Listing { clients, in_use, bus, work, now, asks: AtomicU64::new(1), looking: Arc::default() }
    }

    /// The last one, if there's been one since signing in.
    pub fn now(&self) -> Option<Listed> {
        self.now.borrow().clone()
    }

    pub fn watch(&self) -> watch::Receiver<Option<Listed>> {
        self.now.subscribe()
    }

    /// The name of one of them.
    pub fn name(&self, id: &str) -> Option<String> {
        let now = self.now.borrow();
        now.as_ref()?.playlists.iter().find(|p| p.id == id).map(|p| p.name.clone())
    }

    /// Every listing asked for from now on is [`Self::since`] this.
    pub(crate) fn mark(&self) -> u64 {
        self.asks.load(Ordering::SeqCst)
    }

    pub(crate) fn since(listed: &Listed, mark: u64) -> bool {
        listed.asked >= mark
    }

    /// Fetches it, and announces ([`Bus::edits`]) every playlist that isn't as it was, whatever changed it.
    pub async fn refresh(&self) -> Result<Listed, Error> {
        let client = self.clients.now()?;
        // By when they were asked for: an older reply can arrive after a newer one.
        let asked = self.asks.fetch_add(1, Ordering::SeqCst);
        let list = client.screens.playlists().await?;
        let kept = list.kept;
        let new = Listed { who: client.who().clone(), playlists: Arc::new(list.into_inner()), kept, asked };
        let mut news = vec![];
        let landed = self.now.send_if_modified(|now| {
            // Checked in here, where `clear` can't come between.
            if self.in_use.borrow().now() != Some(&new.who) {
                return false;
            }
            if let Some(old) = now.as_ref() {
                // Nor does the copy kept on disk take the place of what came from the server since.
                if old.asked > asked || (kept && !old.kept) {
                    return false;
                }
                news = changed(&old.playlists, &new.playlists);
            }
            *now = Some(new.clone());
            true
        });
        news.iter().for_each(|id| self.bus.edited(id));
        // A visitor's history is their own devices' to keep, and a copy on disk is nothing new.
        if landed && !kept && new.who.id().is_some() {
            self.bus.hooks().iter().for_each(|h| h.listed(&new.who, &new.playlists));
        }
        Ok(new)
    }

    /// Shows the last-seen copy until there's a listing.
    pub(crate) fn start_with(&self, who: &Who, playlists: Vec<Playlist>) {
        self.now.send_if_modified(|now| {
            let wanted = now.is_none() && self.in_use.borrow().now() == Some(who);
            if wanted {
                *now = Some(Listed { who: who.clone(), playlists: Arc::new(playlists), kept: true, asked: 0 });
            }
            wanted
        });
    }

    /// A playlist to show, whole. If the listing has it otherwise, that's fetched again behind it, so Home's count is
    /// right on going back.
    pub(crate) async fn open_as(self: &Arc<Self>, client: &Client, id: &str) -> Result<Seen<Playlist>, Error> {
        let playlist = client.screens.playlist(id).await?;
        let who = client.who();
        if !playlist.kept && who.id().is_some() && playlist.owned_by(&who.login.username) {
            self.bus.hooks().iter().for_each(|h| h.seen(who, &playlist));
        }
        let stale = !playlist.kept && self.now.borrow().as_ref().is_some_and(|l| out_of_date(&l.playlists, &playlist));
        if stale && let Ok(one) = self.looking.clone().try_lock_owned() {
            let this = self.clone();
            let look = async move {
                let _one = one;
                if let Err(e) = this.refresh().await {
                    log::info!("listing not fetched: {e}");
                }
            };
            self.work.spawn(look).detach();
        }
        Ok(playlist)
    }

    /// Somebody else is in use, or nobody.
    pub(crate) fn clear(&self) {
        self.now.send_replace(None);
    }
}
