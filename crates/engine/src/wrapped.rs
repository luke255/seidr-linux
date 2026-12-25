//! Makes each account's own Wrapped! when nothing else has, from Navidrome's log of plays (0.59 and later), and gives each
//! its year's cover for other apps (`WrappedMaker` on Android). A script's always wins: Seiðr never touches one it didn't
//! make, and takes its own away when there's another. The sums are core's (`wrapped::making`).
//!
//! Several devices may be at it at once, and nothing locks a server, so each looks again just before writing, and any extra
//! goes the next time one of them looks (`wrapped::extras`).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Weak};

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use seidr_core::server::model::Playlist;
use seidr_core::server::native::Track;
use seidr_core::server::{AccountId, Error, PlaylistChange};
use seidr_core::wrapped::{self, making};

use crate::accounts::Accounts;
use crate::bus::Hook;
use crate::db::{Prefs, Store, own_by_id};
use crate::library::Library;
use crate::server::{Client, Native};
use crate::session::Who;
use crate::status::ServerStatus;
use crate::{Boxed, clock};

/// Draws a year's cover as a JPEG. None if it can't be now.
pub type Draw = Arc<dyn Fn(i32) -> Boxed<'static, Option<Vec<u8>>> + Send + Sync>;

const HOUR: i64 = 60 * 60_000;
const DAY: i64 = 24 * HOUR;
/// Songs read at once, by plays.
const PAGE: usize = 500;
/// Days in a row that a log's refused before that's believed: it may be a proxy that says so.
const DOUBTS: u32 = 3;

/// What this computer last concluded for an account: `<year> <verdict> <epoch ms>`. Never synced, and it outlives signing
/// out: one that was deleted stays deleted.
const MAKING: &str = "wrapped_maker";
/// When it last looked for covers to give, and which playlists have had one: `<epoch ms> <id> <id>…`.
const COVERS: &str = "wrapped_covers";

/// What's known about a year.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Trying,
    /// The log's been refused on so many days.
    Doubt(u32),
    There,
    /// There won't be one from here.
    Never,
}

impl Verdict {
    fn read(word: &str) -> Option<Verdict> {
        Some(match word {
            "trying" => Verdict::Trying,
            "there" => Verdict::There,
            "never" => Verdict::Never,
            doubt => Verdict::Doubt(doubt.strip_prefix("doubt")?.parse().ok()?),
        })
    }

    fn write(self) -> String {
        match self {
            Verdict::Trying => "trying".into(),
            Verdict::There => "there".into(),
            Verdict::Never => "never".into(),
            Verdict::Doubt(n) => format!("doubt{n}"),
        }
    }

    /// How long before it looks again.
    fn rest(self) -> i64 {
        if self == Verdict::Trying { HOUR } else { DAY }
    }
}

pub struct Maker {
    prefs: Prefs,
    draw: Option<Draw>,
    now: Box<dyn Fn() -> i64 + Send + Sync>,
    zone: Box<dyn Fn() -> TimeZone + Send + Sync>,
    /// One at a time: two passes may end together.
    turn: tokio::sync::Mutex<()>,
}

impl Maker {
    pub(crate) fn new(prefs: Prefs, draw: Option<Draw>) -> Arc<Maker> {
        let (now, zone) = (Box::new(clock::now_ms), Box::new(TimeZone::system));
        Arc::new(Maker { prefs, draw, now, zone, turn: tokio::sync::Mutex::default() })
    }

    fn today(&self) -> Date {
        let now = Timestamp::from_millisecond((self.now)()).unwrap_or(Timestamp::UNIX_EPOCH);
        (self.zone)().to_datetime(now).date()
    }

    fn recall(&self, name: &str, id: &AccountId) -> Option<String> {
        self.prefs.get(Store::Device, &own_by_id(name, id))
    }

    fn note(&self, id: &AccountId, year: i16, verdict: Verdict) {
        let text = format!("{year} {} {}", verdict.write(), (self.now)());
        self.prefs.set(Store::Device, &own_by_id(MAKING, id), Some(&text));
    }

    /// Looks after `client`'s own, making it if it's time. True when the server's playlists changed. `name` is them as
    /// the server spells it.
    async fn make(&self, client: &Client, name: &str) -> Result<bool, Error> {
        let (who, Some(id)) = (client.who(), client.who().id()) else { return Ok(false) };
        // The guest account changes nothing.
        let Some(year) = making::year_for(self.today()).filter(|_| !who.login.guest) else { return Ok(false) };
        let last = self.recall(MAKING, id).and_then(|text| {
            let mut words = text.split(' ');
            let same = words.next()?.parse() == Ok(year);
            Some((Verdict::read(words.next()?)?, words.next()?.parse::<i64>().ok()?)).filter(|_| same)
        });
        let verdict = last.map_or(Verdict::Trying, |l| l.0);
        // A clock put back doesn't stop it for good.
        let soon = |(verdict, at): (Verdict, i64)| (0..verdict.rest()).contains(&((self.now)() - at));
        if verdict == Verdict::Never || last.is_some_and(soon) {
            return Ok(false);
        }
        // Noted first, so a server that fails part-way isn't asked for a year of plays on every sync.
        self.note(id, year, verdict);

        let tidied = self.tidy(client).await?;
        match self.present(client, year).await? {
            // Another device is making it: look again later, in case it doesn't finish.
            Some(there) if wrapped::is_unfinished(&there) => return Ok(tidied),
            None if verdict != Verdict::There => {}
            // Once there's been one, a missing one was deleted on purpose.
            _ => {
                self.note(id, year, Verdict::There);
                return Ok(tidied);
            }
        }
        let made = match self.work_out(client, year).await {
            Err(Error::NotNavidrome | Error::NativeRefused(403)) => {
                let doubts = if let Verdict::Doubt(n) = verdict { n + 1 } else { 1 };
                self.note(id, year, if doubts < DOUBTS { Verdict::Doubt(doubts) } else { Verdict::Never });
                return Ok(tidied);
            }
            // No log on this server.
            Err(Error::NativeRefused(404)) => None,
            made => made?,
        };
        let Some(made) = made else {
            // The year has closed, so the answer won't change.
            self.note(id, year, Verdict::Never);
            return Ok(tidied);
        };
        match self.present(client, year).await? {
            Some(there) if wrapped::is_unfinished(&there) => return Ok(tidied),
            Some(_) => {}
            None => self.write(client, year, name, &made).await?,
        }
        self.note(id, year, Verdict::There);
        self.tidy(client).await?;
        Ok(true)
    }

    async fn listing(client: &Client) -> Result<Vec<Playlist>, Error> {
        client.strict.playlists().await.map(crate::server::Fresh::into_inner)
    }

    /// `year`'s, whoever made it, or one another device is part-way through. A script's counts before its stats read, too.
    async fn present(&self, client: &Client, year: i16) -> Result<Option<Playlist>, Error> {
        let me = &client.who().login.username;
        let list = Self::listing(client).await?;
        let theirs = list.into_iter().filter(|p| wrapped::year_of(p, me) == Some(year));
        let going = theirs.filter(|p| !(wrapped::is_unfinished(p) && self.is_abandoned(p)));
        Ok(going.min_by_key(wrapped::is_unfinished))
    }

    /// Unless it's known when it was begun, it isn't.
    fn is_abandoned(&self, p: &Playlist) -> bool {
        let at = p.created.as_deref().and_then(|c| c.parse::<Timestamp>().ok());
        at.is_some_and(|at| (self.now)() - at.as_millisecond() > HOUR)
    }

    /// Takes away what Seiðr made and nobody needs. Only ever its own.
    async fn tidy(&self, client: &Client) -> Result<bool, Error> {
        let list = Self::listing(client).await?;
        let extra = wrapped::extras(&list, &client.who().login.username);
        let goes = |p: &&Playlist| extra.contains(&p.id) && (!wrapped::is_unfinished(p) || self.is_abandoned(p));
        let mut any = false;
        for p in list.iter().filter(goes) {
            delete(client, &p.id).await?;
            any = true;
        }
        Ok(any)
    }

    /// None when the log doesn't cover the year, or there's too little in it.
    async fn work_out(&self, client: &Client, year: i16) -> Result<Option<making::Made>, Error> {
        let (nd, zone) = (client.native()?, (self.zone)());
        let (start, end) = (making::start(year, &zone), making::end(year, &zone));
        let Some(first) = nd.first_play().await? else { return Ok(None) };
        let all_year = first.at < start;
        if !all_year && !holds_every_play(nd).await? {
            return Ok(None);
        }
        let plays = nd.plays_since(start).await?;
        let counted = plays.iter().filter(|p| (start..end).contains(&p.at));
        let songs: Vec<String> = counted.map(|p| p.song.clone()).collect::<BTreeSet<_>>().into_iter().collect();
        let tracks: HashMap<String, Track> =
            nd.tracks(&songs).await?.into_iter().map(|t| (t.id.clone(), t)).collect();
        Ok(making::make(year, &plays, &tracks, all_year, &zone))
    }

    /// The stats go on last: until then it's marked as unfinished, and nothing shows it.
    async fn write(&self, client: &Client, year: i16, name: &str, made: &making::Made) -> Result<(), Error> {
        let id = client.native()?.create_playlist(making::unfinished(year, name)).await?;
        let filled = async {
            let add = PlaylistChange { add: made.songs.clone(), ..PlaylistChange::default() };
            client.strict.update_playlist(&id, &add).await?;
            let got = client.strict.playlist(&id).await?.into_inner();
            if !got.entry.iter().map(|s| &s.id).eq(&made.songs) {
                log::warn!("the server kept {} of {} songs", got.entry.len(), made.songs.len());
                return Err(Error::Incomplete("playlist"));
            }
            let finish = PlaylistChange { comment: Some(made.comment.clone()), ..PlaylistChange::default() };
            client.strict.update_playlist(&id, &finish).await
        };
        if let Err(e) = filled.await {
            // If this fails too, its mark keeps it hidden, and it goes once it's an hour old.
            delete(client, &id).await.ok();
            return Err(e);
        }
        client.strict.ring(&id).await;
        Ok(())
    }

    /// Gives each of `client`'s own, whoever made it, its year's cover on the server, for other apps. Never over a picture
    /// it already has, and once each from here, so one that's taken off stays off. True when any changed.
    async fn give_covers(&self, client: &Client) -> Result<bool, Error> {
        let (who, Some(id), Some(draw)) = (client.who(), client.who().id(), &self.draw) else { return Ok(false) };
        if who.login.guest {
            return Ok(false);
        }
        let last = self.recall(COVERS, id).unwrap_or_default();
        let mut words = last.split(' ');
        let at = words.next().and_then(|at| at.parse::<i64>().ok());
        if at.is_some_and(|at| (0..HOUR).contains(&((self.now)() - at))) {
            return Ok(false);
        }
        let mut done: Vec<String> = words.map(str::to_owned).collect();
        let note = |done: &[String]| {
            let words: Vec<_> = std::iter::once((self.now)().to_string()).chain(done.iter().cloned()).collect();
            self.prefs.set(Store::Device, &own_by_id(COVERS, id), Some(&words.join(" ")));
        };
        note(&done);

        let nd = client.native()?;
        let all = match nd.playlists().await {
            Err(Error::NotNavidrome) => return Ok(false),
            all => all?,
        };
        let me = &who.login.username;
        let bare = |p: &&seidr_core::server::native::Playlist| {
            !p.has_picture && !done.contains(&p.id) && wrapped::display_name(&p.name) != p.name
        };
        let bare: HashSet<String> = all.list.iter().filter(bare).map(|p| p.id.clone()).collect();
        if !all.takes_pictures || bare.is_empty() {
            return Ok(false);
        }
        let list = Self::listing(client).await?;
        let (extra, today) = (wrapped::extras(&list, me), self.today());
        let mut any = false;
        for p in list.iter().filter(|p| bare.contains(&p.id) && !extra.contains(&p.id)) {
            let Some(year) = wrapped::year_of(p, me).filter(|_| wrapped::read(p, today).is_some()) else { continue };
            // One that won't go mustn't stop the rest.
            match give(nd, p, i32::from(year), draw).await {
                Ok(given) => any |= given,
                Err(e @ Error::NativeRefused(code)) if !matches!(code, 401 | 408 | 429) => {
                    log::info!("the server won't take {year}'s cover: {e}");
                }
                Err(e) => {
                    log::info!("{year}'s cover will be tried again: {e}");
                    continue;
                }
            }
            done.push(p.id.clone());
            note(&done);
        }
        Ok(any)
    }
}

/// False if it's had a picture since it was listed.
async fn give(nd: &Native, p: &Playlist, year: i32, draw: &Draw) -> Result<bool, Error> {
    let Some(jpeg) = draw(year).await else { return Err(Error::Incomplete("no picture drawn")) };
    if nd.playlist(&p.id).await?.has_picture {
        return Ok(false);
    }
    nd.set_picture(&p.id, &jpeg).await.map(|()| true)
}

async fn delete(client: &Client, id: &str) -> Result<(), Error> {
    match client.strict.delete_playlist(id).await {
        // Another device got there first.
        Err(e) if e.not_found() => Ok(()),
        done => done,
    }
}

/// The log starts with this login's first ever play, not part-way through: it has at least as many as the songs' own
/// counts, which go back further than the log on a server that got one later.
async fn holds_every_play(nd: &Native) -> Result<bool, Error> {
    let (mut counted, mut read) = (0, 0);
    loop {
        let page = nd.songs_by_plays(read, PAGE).await?;
        counted += page.rows.iter().map(|s| s.plays).sum::<u64>();
        read += page.rows.len();
        if read >= page.total || page.rows.last().is_none_or(|s| s.plays == 0) {
            break;
        }
    }
    // After them, so a play meanwhile can only add to the log.
    Ok(nd.plays(0, 1).await?.total as u64 >= counted)
}

/// After each pass, for whoever it was for.
pub(crate) struct AfterSync {
    pub maker: Arc<Maker>,
    pub accounts: Weak<Accounts>,
    pub library: Weak<Library>,
    pub status: Arc<ServerStatus>,
}

impl AfterSync {
    fn name(&self, who: &Who) -> String {
        let account = who.id().and_then(|id| self.accounts.upgrade()?.account(id));
        account.map_or_else(|| who.login.username.clone(), |a| a.name().to_owned())
    }
}

impl Hook for AfterSync {
    fn after_sync<'a>(&'a self, client: &'a Arc<Client>, now: bool) -> Boxed<'a, ()> {
        Box::pin(async move {
            if self.status.now().metered {
                return;
            }
            let _one = self.maker.turn.lock().await;
            let said = |what: &str, done: Result<bool, Error>| {
                done.unwrap_or_else(|e| {
                    log::warn!("{what}: {e}");
                    false
                })
            };
            let made = said("couldn't make a Wrapped!", self.maker.make(client, &self.name(client.who())).await);
            let given = said("couldn't give a Wrapped! its cover", self.maker.give_covers(client).await);
            if (made || given)
                && now
                && let Some(library) = self.library.upgrade()
                && let Err(e) = library.refresh_playlists().await
            {
                log::info!("the new Wrapped! shows later: {e}");
            }
        })
    }
}

#[cfg(test)]
mod tests;
