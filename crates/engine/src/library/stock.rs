//! The built-in playlists made from plays: when they're made, what's kept of them, and who sees them. What goes in them
//! is [`StockMaker`]'s.

use std::sync::Arc;
use std::time::Duration;

use seidr_core::kids::KidRules;
use seidr_core::server::Error;
use seidr_core::server::model::{Playlist, Reply, Song};
use seidr_core::stock::Stock;
use tokio::sync::watch;

use super::{Library, State, StockLists, rules_for, set};
use crate::Boxed;
use crate::clock::boottime;
use crate::server::Client;

/// Plays move them slowly, and opening one makes it again.
const EVERY: Duration = Duration::from_secs(30 * 60);
/// They're kept as if the server had an endpoint for them.
const KEPT: &str = "stock";

/// Works the lists out from somebody's plays.
pub trait StockMaker: Send + Sync {
    /// Starts on `client`'s. What several lists need is fetched once. With `rules`, only what a kid may play goes in, and
    /// a list is filled from further down.
    fn start(&self, client: Arc<Client>, rules: Option<Arc<KidRules>>) -> Box<dyn Making>;
}

pub trait Making: Send {
    /// Best first. [`Error::NotNavidrome`]: this server can't say, so there's no such list.
    fn songs(&mut self, which: Stock) -> Boxed<'_, Result<Vec<Song>, Error>>;
}

/// Those a kid may play: these lists are for playing, not for seeing what's waiting.
fn playable(songs: &Arc<Vec<Song>>, rules: Option<&KidRules>) -> Arc<Vec<Song>> {
    match rules {
        None => songs.clone(),
        Some(rules) => Arc::new(songs.iter().filter(|s| rules.playable(&s.id)).cloned().collect()),
    }
}

impl Library {
    pub(super) fn publish_stock(&self, s: &State) {
        let rules = s.who.as_ref().and_then(|w| rules_for(w, s));
        let shown = s.stock.iter().map(|(which, songs)| (*which, playable(songs, rules.as_deref())));
        set(&self.stock, Arc::new(shown.filter(|(_, songs)| !songs.is_empty()).collect::<StockLists>()));
    }

    /// The ones there's anything in, as last made.
    pub fn stock(&self) -> watch::Receiver<Arc<StockLists>> {
        self.stock.subscribe()
    }

    pub fn set_stock_maker(&self, maker: Arc<dyn StockMaker>) {
        *crate::lock(&self.maker) = Some(maker);
    }

    fn start_making(&self) -> Result<(Arc<Client>, Box<dyn Making>), Error> {
        let client = self.client()?;
        let maker = crate::lock(&self.maker).clone().filter(|_| !client.who().login.guest);
        let rules = self.rules(client.who());
        let making = maker.ok_or(Error::NotNavidrome)?.start(client.clone(), rules);
        Ok((client, making))
    }

    /// For its page: made now, or as last made if the server's out of reach.
    pub async fn stock_songs(&self, which: Stock) -> Result<Arc<Vec<Song>>, Error> {
        let (client, mut making) = self.start_making()?;
        let made = if self.p.status.online() {
            self.make(&client, &mut *making, which).await
        } else {
            Err(Error::OutOfReach { why: seidr_core::server::Why::Connect, sent: false })
        };
        match made {
            Err(e) if e != Error::NotNavidrome => {
                let last = self.land(client.who(), |s| s.stock.get(&which).cloned()).ok_or(Error::AccountChanged)?;
                last.map(|songs| playable(&songs, self.rules(client.who()).as_deref())).ok_or(e)
            }
            made => made,
        }
    }

    /// Makes them again if it's been half an hour. A failure keeps what shows, and the next ask tries again.
    pub async fn refresh_stock(&self) {
        let Ok((client, mut making)) = self.start_making() else { return };
        let (now, every) = (boottime(), self.p.pace.of(EVERY));
        let due = self.p.status.online()
            && self.land(client.who(), |s| {
                let due = s.stocked.is_none_or(|at| now.saturating_sub(at) >= every);
                if due {
                    s.stocked = Some(now);
                }
                due
            }) == Some(true);
        if !due {
            return;
        }
        for which in Stock::PLAYED {
            match self.make(&client, &mut *making, which).await {
                Ok(_) | Err(Error::NotNavidrome) => {}
                Err(e) => {
                    log::info!("{} not made: {e}", which.key());
                    self.land(client.who(), |s| s.stocked = None);
                    return;
                }
            }
        }
    }

    async fn make(&self, client: &Arc<Client>, making: &mut dyn Making, which: Stock) -> Result<Arc<Vec<Song>>, Error> {
        let songs = match making.songs(which).await {
            Ok(songs) => Arc::new(songs),
            Err(e) => {
                if e == Error::NotNavidrome {
                    self.land(client.who(), |s| {
                        s.stock.remove(&which);
                        self.publish_stock(s);
                    });
                }
                return Err(e);
            }
        };
        let landed = self.land(client.who(), |s| {
            s.stock.insert(which, songs.clone());
            self.publish_stock(s);
        });
        landed.ok_or(Error::AccountChanged)?;
        let (theirs, entry) = (client.clone(), songs.clone());
        let keep = move || {
            let song_count = entry.len() as u32;
            let list = Playlist { id: which.key().into(), song_count, entry: entry.to_vec(), ..Playlist::default() };
            theirs.keep_own(KEPT, which.key(), Reply { playlist: Some(list), ..Reply::default() });
        };
        self.p.work.blocking(keep).detach();
        Ok(playable(&songs, self.rules(client.who()).as_deref()))
    }

    pub(super) fn load_kept_stock(&self, client: &Client) {
        if client.who().login.guest {
            return;
        }
        for which in Stock::PLAYED {
            let Some(list) = client.kept_own(KEPT, which.key()).and_then(|r| r.playlist) else { continue };
            self.land(client.who(), |s| {
                s.stock.entry(which).or_insert_with(|| Arc::new(list.entry));
                self.publish_stock(s);
            });
        }
    }
}
