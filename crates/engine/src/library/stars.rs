//! Loved songs and starred albums, artists and playlists: at once on screen, then on the server.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use seidr_core::kids::KidRules;
use seidr_core::server::model::{Song, Starred};
use seidr_core::server::{Error, Starred as What};
use seidr_core::star::{Star, Starrable, newest_first};
use seidr_core::stock::Stock;
use tokio::sync::{oneshot, watch};

use super::{Library, State, own, rules_for, set};
use crate::bus::LOVED;
use crate::db::{Prefs, Store};
use crate::server::Seen;
use crate::session::Who;
use crate::sync_store::Account;

pub(crate) const STOCK_STARS: &str = "stock_stars";
/// Tries at a list no love landed in the middle of.
const TRIES: u32 = 3;

/// The songs with a filled heart, everywhere.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Loved {
    pub songs: Arc<HashSet<String>>,
    /// When the last was loved, which is where Loved goes among playlists by date.
    pub newest: Option<String>,
}

/// What the server has, and what's on its way to it. Each write lies over the top until it's done, so one that fails
/// leaves the truth, whatever else was going on.
#[derive(Default)]
pub(super) struct Hearts {
    songs: HashSet<String>,
    newest: Option<String>,
    /// Albums and artists.
    stars: Vec<Star>,
    playlists: Vec<Star>,
    /// The built-in playlists', by [`Stock::key`]. Ones this version doesn't know are kept.
    stock: BTreeMap<String, String>,
    writes: Vec<Write>,
    /// How many have finished.
    written: u32,
    /// The last ask that landed, of songs and the like, and of playlists.
    asked: (u64, u64),
}

#[derive(Clone)]
struct Write {
    number: u64,
    what: Thing,
    on: bool,
    at: String,
}

#[derive(Clone)]
enum Thing {
    Song(String),
    Star(Box<Starrable>),
}

fn now() -> String {
    jiff::Timestamp::now().to_string()
}

fn put(all: &mut Vec<Star>, what: &Starrable, on: bool, at: &str) {
    all.retain(|s| s.what.id() != what.id());
    if on {
        all.push(Star { what: what.clone(), at: Some(at.to_owned()) });
    }
}

impl Hearts {
    pub(super) fn of(who: Option<&Who>, prefs: &Prefs) -> Hearts {
        let saved = who.and_then(|w| prefs.get(Store::Portable, &own(STOCK_STARS, w)));
        let stock = saved.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        Hearts { stock, ..Hearts::default() }
    }

    /// The built-in playlists', as they're kept now.
    pub(super) fn stars_from(&mut self, kept: Hearts) {
        self.stock = kept.stock;
    }

    /// From the last-seen copy, unless something newer's here.
    pub(super) fn start_with(&mut self, starred: Starred) {
        if self.asked.0 == 0 {
            self.take(starred);
        }
    }

    fn take(&mut self, mut starred: Starred) {
        newest_first(&mut starred.song, |s| s.starred.as_deref());
        self.newest = starred.song.first().and_then(|s| s.starred.clone());
        self.songs = starred.song.into_iter().map(|s| s.id).collect();
        let albums = starred.album.into_iter().map(|a| Star { at: a.starred.clone(), what: Starrable::Album(a) });
        let artists = starred.artist.into_iter().map(|a| Star { at: a.starred.clone(), what: Starrable::Artist(a) });
        self.stars = albums.chain(artists).collect();
    }

    fn done(&mut self, number: u64, ok: bool) {
        let Some(at) = self.writes.iter().position(|w| w.number == number) else { return };
        let Write { what, on, at, .. } = self.writes.remove(at);
        self.written = self.written.wrapping_add(1);
        match what {
            _ if !ok => {}
            Thing::Song(id) if on => {
                self.songs.insert(id);
                self.newest = Some(at);
            }
            Thing::Song(id) => _ = self.songs.remove(&id),
            Thing::Star(what) => {
                let playlist = matches!(*what, Starrable::Playlist(_));
                put(if playlist { &mut self.playlists } else { &mut self.stars }, &what, on, &at);
            }
        }
    }

    fn loved(&self, rules: Option<&KidRules>) -> Loved {
        let (mut songs, mut newest) = (self.songs.clone(), self.newest.clone());
        for w in &self.writes {
            match &w.what {
                Thing::Song(id) if w.on => {
                    songs.insert(id.clone());
                    newest = Some(w.at.clone());
                }
                Thing::Song(id) => _ = songs.remove(id),
                Thing::Star(_) => {}
            }
        }
        if let Some(rules) = rules {
            songs.retain(|id| rules.visible(id));
        }
        Loved { songs: Arc::new(songs), newest }
    }

    fn stars(&self, rules: Option<&KidRules>) -> Vec<Star> {
        let mut all = [&self.stars[..], &self.playlists].concat();
        for w in &self.writes {
            if let Thing::Star(what) = &w.what {
                put(&mut all, what, w.on, &w.at);
            }
        }
        if let Some(rules) = rules {
            all = all.into_iter().filter_map(|s| shown(s, rules)).collect();
        }
        let stock = self.stock.iter().filter_map(|(key, at)| Some((Stock::of(key)?, at)));
        all.extend(stock.map(|(s, at)| Star { what: Starrable::Stock(s), at: Some(at.clone()) }));
        newest_first(&mut all, |s| s.at.as_deref());
        all
    }
}

fn shown(star: Star, rules: &KidRules) -> Option<Star> {
    let what = match star.what {
        Starrable::Album(a) => Starrable::Album(rules.album(a)?),
        Starrable::Artist(a) => Starrable::Artist(rules.artist(a)?),
        // An id, and the listing says whether there's anything to show for it.
        other @ (Starrable::Playlist(_) | Starrable::Stock(_)) => other,
    };
    Some(Star { what, ..star })
}

impl Library {
    pub(super) fn publish_hearts(&self, s: &State) {
        let rules = s.who.as_ref().and_then(|w| rules_for(w, s));
        set(&self.loved, s.hearts.loved(rules.as_deref()));
        set(&self.stars, Arc::new(s.hearts.stars(rules.as_deref())));
        if s.who.is_none() || s.hearts.asked.1 == 0 {
            set(&self.can_star_playlists, false);
        }
    }

    /// Every heart in the app reads this.
    pub fn loved(&self) -> watch::Receiver<Loved> {
        self.loved.subscribe()
    }

    /// Everything starred but songs, newest first: Home's row.
    pub fn stars(&self) -> watch::Receiver<Arc<Vec<Star>>> {
        self.stars.subscribe()
    }

    /// Navidrome shows a playlist's star, through its own API; Subsonic takes one and never does. False until it's answered.
    pub fn can_star_playlists(&self) -> watch::Receiver<bool> {
        self.can_star_playlists.subscribe()
    }

    /// The songs, last loved first.
    pub async fn loved_songs(&self) -> Result<Seen<Vec<Song>>, Error> {
        let client = self.client()?;
        let who = client.who();
        for n in 1.. {
            let number = self.next_ask();
            let before = self.land(who, |s| s.hearts.written).ok_or(Error::AccountChanged)?;
            let seen = client.screens.starred().await?;
            let landed = self.land(who, |s| {
                // One written while this was on its way may not be in it.
                if s.hearts.written != before && n < TRIES {
                    return false;
                }
                // Nor does the copy on disk take the place of what's come since, or an old answer a newer one's.
                if s.hearts.asked.0 < number && !(seen.kept && s.hearts.asked.0 > 0) {
                    s.hearts.take(seen.clone().into_inner());
                    if !seen.kept {
                        s.hearts.asked.0 = number;
                    }
                    self.publish_hearts(s);
                }
                true
            });
            if landed.ok_or(Error::AccountChanged)? {
                let rules = self.rules(who);
                return Ok(seen.map(|s| {
                    let mut songs = s.song;
                    newest_first(&mut songs, |s| s.starred.as_deref());
                    if let Some(rules) = rules { rules.songs(songs) } else { songs }
                }));
            }
        }
        unreachable!("the last try always lands")
    }

    /// Loves and every star again. True if the loved songs aren't what they were.
    pub async fn refresh_stars(&self) -> bool {
        let before = self.loved.borrow().songs.clone();
        if let Err(e) = self.loved_songs().await {
            log::info!("loves not fetched: {e}");
        }
        let changed = *self.loved.borrow().songs != *before;
        if let Err(e) = self.refresh_playlist_stars().await {
            log::info!("starred playlists not fetched: {e}");
        }
        changed
    }

    async fn refresh_playlist_stars(&self) -> Result<(), Error> {
        let client = self.client()?;
        let number = self.next_ask();
        let found = match client.native() {
            Ok(native) => native.starred_playlists().await,
            Err(e) => Err(e),
        };
        let (can, list) = match found {
            Ok(list) => (true, list),
            Err(Error::NotNavidrome) => (false, vec![]),
            Err(e) => return Err(e),
        };
        self.land(client.who(), |s| {
            if s.hearts.asked.1 < number {
                s.hearts.asked.1 = number;
                s.hearts.playlists =
                    list.into_iter().map(|(id, at)| Star { what: Starrable::Playlist(id), at }).collect();
                self.publish_hearts(s);
                set(&self.can_star_playlists, can);
            }
        });
        Ok(())
    }

    /// Fills or empties a song's heart at once, then tells the server, and puts it back if that fails. It's seen through
    /// even if whoever asked stops waiting. A downloaded Loved follows.
    pub async fn set_loved(self: &Arc<Self>, song: &str, on: bool) -> Result<(), Error> {
        self.write(Thing::Song(song.to_owned()), on).await?;
        self.p.bus.sync_source(LOVED);
        Ok(())
    }

    /// The same for a star. A built-in playlist's is the app's own, so it always works.
    pub async fn set_starred(self: &Arc<Self>, what: Starrable, on: bool) -> Result<(), Error> {
        let Starrable::Stock(stock) = what else { return self.write(Thing::Star(Box::new(what)), on).await };
        let mut s = self.state();
        let who = s.who.clone().ok_or(Error::NotSignedIn)?;
        if who.login.guest {
            return Err(Error::ReadOnly);
        }
        self.p.prefs.edit(Store::Portable, &own(STOCK_STARS, &who), |kept| {
            // Settings sync may have changed what's kept since.
            if let Some(kept) = kept.and_then(|k| serde_json::from_str(k).ok()) {
                s.hearts.stock = kept;
            }
            if on {
                s.hearts.stock.insert(stock.key().to_owned(), now());
            } else {
                s.hearts.stock.remove(stock.key());
            }
            Some(serde_json::to_string(&s.hearts.stock).expect("words only"))
        });
        self.publish_hearts(&s);
        Ok(())
    }

    async fn write(self: &Arc<Self>, what: Thing, on: bool) -> Result<(), Error> {
        let client = self.client()?;
        if client.who().login.guest {
            return Err(Error::ReadOnly);
        }
        let number = self.next_ask();
        let write = Write { number, what: what.clone(), on, at: now() };
        self.land(client.who(), |s| {
            s.hearts.writes.push(write);
            self.publish_hearts(s);
        });
        let (tell, told) = oneshot::channel();
        let this = self.clone();
        let work = async move {
            // Within its turn, so the last one to be sent is the last to say.
            let _turn = this.writing.lock().await;
            this.moves(client.who(), &what, on, false);
            let sent = match &what {
                Thing::Song(id) => client.strict.star(What::Id(id), on).await,
                Thing::Star(star) => match star.on_server() {
                    Some(star) => client.strict.star(star, on).await,
                    None => Ok(()),
                },
            };
            this.land(client.who(), |s| {
                s.hearts.done(number, sent.is_ok());
                this.publish_hearts(s);
            });
            this.moves(client.who(), &what, on, sent.is_ok());
            let _ = tell.send(sent);
        };
        self.p.work.spawn(work).detach();
        told.await.unwrap_or(Err(Error::NotSignedIn))
    }

    /// Before a heart or a star is sent, and after (`sent`: the server has it). A song unloved here is their own doing, so a
    /// sync doesn't ask about it, until it's loved again.
    fn moves(&self, who: &Who, what: &Thing, on: bool, sent: bool) {
        let Some(id) = who.id() else { return };
        let song = match what {
            Thing::Song(song) => Some(std::slice::from_ref(song)),
            // Rules can go by these too, and then it's any song of theirs.
            Thing::Star(star) if matches!(**star, Starrable::Album(_) | Starrable::Artist(_)) => None,
            Thing::Star(_) => return,
        };
        super::pictures::facts_moved(&self.p.db, &self.p.prefs, who, song);
        let account = Account::new(self.p.db.clone(), &id.id(), id.pool());
        let noted = match song {
            Some(song) if on => account.put_in(Some(song), |source| source == LOVED),
            Some(song) if sent => account.took_out(LOVED, song),
            _ => Ok(()),
        };
        if let Err(e) = noted {
            log::warn!("a heart changed here isn't noted: {e}");
        }
    }
}
