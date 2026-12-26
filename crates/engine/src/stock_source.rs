//! Works out Anthems, Hot and Rediscover from somebody's plays, for screens and sync alike. Navidrome only: its own API
//! ranks songs by this login's plays, and since 0.59 has a log of them all, which Hot needs. The rules are core's.
//!
//! **An error rather than a list it isn't sure of**, as sync deletes by what it says. [`Error::NotNavidrome`]: this server
//! can't say, so there's no such list.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use seidr_core::kids::KidRules;
use seidr_core::server::Error;
use seidr_core::server::model::Song;
use seidr_core::stock::{self, HOT_MS, Played, SIZE, Stock};

use crate::bus::Hook;
use crate::clock::now_ms;
use crate::library::{Making, StockMaker};
use crate::server::{Client, Fresh};
use crate::session::Who;
use crate::{Boxed, lock};

/// A song is half a kilobyte on the wire, and the top few hundred usually settle it.
const PAGE: usize = 200;

type Details = Arc<Mutex<(Option<Who>, HashMap<String, Song>)>>;

/// The maker for screens. It asks for a song's details once, until the music changes or somebody else is in use.
#[derive(Default)]
pub(crate) struct StockSource {
    known: Details,
}

impl StockMaker for StockSource {
    fn start(&self, client: Arc<Client>, rules: Option<Arc<KidRules>>) -> Box<dyn Making> {
        let mut known = lock(&self.known);
        if known.0.as_ref() != Some(client.who()) {
            *known = (Some(client.who().clone()), HashMap::new());
        }
        Box::new(ForScreens { client, rules, known: self.known.clone(), read: Ranking::default() })
    }
}

impl Hook for StockSource {
    fn music(&self) {
        lock(&self.known).1.clear();
    }
}

struct ForScreens {
    client: Arc<Client>,
    rules: Option<Arc<KidRules>>,
    known: Details,
    read: Ranking,
}

impl Making for ForScreens {
    fn songs(&mut self, which: Stock) -> Boxed<'_, Result<Vec<Song>, Error>> {
        Box::pin(async move {
            let rules = self.rules.clone();
            let allowed = |id: &str| rules.as_ref().is_none_or(|r| r.playable(id));
            let known = lock(&self.known).1.clone();
            let songs = songs(&self.client, &mut self.read, which, &allowed, &known).await?;
            let mut kept = lock(&self.known);
            if kept.0.as_ref() == Some(self.client.who()) {
                kept.1.extend(songs.iter().map(|s| (s.id.clone(), s.clone())));
            }
            Ok(songs)
        })
    }
}

/// For sync: all of it asked for now. `allowed`: only these (a kid's), and it's filled from further down.
pub(crate) async fn fresh(
    client: &Client,
    which: Stock,
    allowed: Option<&HashSet<String>>,
) -> Result<Fresh<Vec<Song>>, Error> {
    let allowed = |id: &str| allowed.is_none_or(|a| a.contains(id));
    let songs = songs(client, &mut Ranking::default(), which, &allowed, &HashMap::new()).await?;
    Ok(Fresh::from_whole(songs))
}

/// Songs by plays, most first, as far down as anyone has needed.
#[derive(Default)]
struct Ranking {
    songs: Vec<Played>,
    seen: HashSet<String>,
    read: usize,
    whole: bool,
}

type Allowed<'a> = &'a (dyn Fn(&str) -> bool + Send + Sync);

async fn songs(
    client: &Client,
    read: &mut Ranking,
    which: Stock,
    allowed: Allowed<'_>,
    known: &HashMap<String, Song>,
) -> Result<Vec<Song>, Error> {
    let now = now_ms();
    let ranked = match which {
        // Not worked out from plays.
        Stock::Loved => return Err(Error::NotNavidrome),
        Stock::Hot => {
            let log = client.native()?.plays_since(now - HOT_MS).await.map_err(|e| match e {
                // Before 0.59 there was no log.
                Error::NativeRefused(404 | 403) => Error::NotNavidrome,
                e => e,
            })?;
            stock::hot(&log, now).into_iter().filter(|p| allowed(&p.song)).collect()
        }
        Stock::Anthems | Stock::Rediscover => read.top(client, which, allowed, now).await?,
    };
    // The first there still are, as every other list has them.
    let (mut out, mut rest) = (Vec::new(), ranked.into_iter().map(|p| p.song));
    while out.len() < SIZE {
        let mut next: Vec<_> = rest.by_ref().take(SIZE - out.len()).collect();
        if next.is_empty() {
            break;
        }
        if which == Stock::Hot {
            // The log remembers songs whose files have gone. The ranking says so itself.
            let missing = client.native()?.missing_songs(&next).await?;
            next.retain(|id| !missing.contains(id));
        }
        out.extend(details(client, &next, known).await?);
    }
    Ok(out)
}

impl Ranking {
    async fn top(
        &mut self,
        client: &Client,
        which: Stock,
        allowed: Allowed<'_>,
        now: i64,
    ) -> Result<Vec<Played>, Error> {
        loop {
            let fits = |p: &&Played| which.fits(p, now) && allowed(&p.song);
            let mut found: Vec<_> = self.songs.iter().filter(fits).cloned().collect();
            if self.whole || self.songs.last().is_some_and(|last| which.settled(&found, last.plays)) {
                stock::rank(&mut found);
                return Ok(found);
            }
            let page = client.native()?.songs_by_plays(self.read, PAGE).await?;
            self.read += page.rows.len();
            let lowest = page.rows.last().map_or(0, |s| s.plays);
            // Missing files can't play. (They still count towards the page.)
            for s in page.rows.into_iter().filter(|s| !s.missing) {
                // A server that ignored the order would pass off any songs as the top ones.
                if self.songs.last().is_some_and(|last| s.plays > last.plays) {
                    return Err(Error::Incomplete("songs out of order"));
                }
                // A play meanwhile can push a song onto the next page as well.
                if self.seen.insert(s.id.clone()) {
                    self.songs.push(Played { song: s.id, plays: s.plays, last: s.last });
                }
            }
            self.whole = self.read >= page.total || lowest == 0;
        }
    }
}

/// `ids`' songs, in order, without those the server has said twice that it hasn't got.
async fn details(client: &Client, ids: &[String], known: &HashMap<String, Song>) -> Result<Vec<Song>, Error> {
    let next = Mutex::new(ids.iter().enumerate());
    let some = || async {
        let mut found = Vec::new();
        loop {
            let one = lock(&next).next();
            let Some((n, id)) = one else { return Ok::<_, Error>(found) };
            let song = match known.get(id) {
                Some(song) => Some(song.clone()),
                None => ask(client, id).await?,
            };
            found.extend(song.map(|s| (n, s)));
        }
    };
    // Five at a time.
    let (a, b, c, d, e) = tokio::try_join!(some(), some(), some(), some(), some())?;
    let mut all: Vec<_> = [a, b, c, d, e].into_iter().flatten().collect();
    all.sort_by_key(|(n, _)| *n);
    Ok(all.into_iter().map(|(_, song)| song).collect())
}

async fn ask(client: &Client, id: &str) -> Result<Option<Song>, Error> {
    for _ in 0..2 {
        match client.strict.song(id).await {
            Ok(song) => return Ok(Some(song.into_inner())),
            Err(e) if e.not_found() => {}
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::server::tests::{Set, alice};
    use crate::testing::{Answer, Asked, Server};

    const DAY: i64 = 24 * 60 * 60 * 1000;

    #[derive(Clone)]
    struct Heard {
        id: String,
        plays: i64,
        days: i64,
        missing: bool,
    }

    fn heard(id: impl ToString, plays: i64, days: i64) -> Heard {
        Heard { id: id.to_string(), plays, days, missing: false }
    }

    #[derive(Clone, Default)]
    struct World {
        songs: Vec<Heard>,
        /// Song and days ago, newest first. None: an older Navidrome.
        log: Option<Vec<(String, i64)>>,
        /// The Subsonic side has forgotten it.
        gone: &'static str,
        /// Left off the end of each page, its total still counting them.
        dropped: usize,
        other: Option<(u16, &'static str)>,
    }

    impl World {
        fn answer(&self, a: &Asked) -> Answer {
            let one = |name: &str| a.field(name).unwrap_or_default();
            let page = |rows: Vec<serde_json::Value>| {
                let (from, to): (usize, usize) = (one("_start").parse().expect("n"), one("_end").parse().expect("n"));
                let part: Vec<_> = rows.iter().skip(from).take(to - from).collect();
                let part = &part[..part.len().saturating_sub(self.dropped)];
                Answer::json(json!(part).to_string()).header("X-Total-Count", &rows.len().to_string())
            };
            // One now for every answer, or a log made as a second passes is out of order.
            static NOW: std::sync::LazyLock<i64> = std::sync::LazyLock::new(now_ms);
            let at = |days: i64| *NOW - days * DAY;
            let row = |s: &Heard| {
                let last = jiff::Timestamp::from_millisecond(at(s.days)).expect("a time").to_string();
                json!({"id": s.id, "playCount": s.plays, "missing": s.missing, "playDate": last})
            };
            let ids: Vec<_> =
                a.query.iter().cloned().chain(a.form()).filter(|(n, _)| n == "id").map(|(_, id)| id).collect();
            if a.path.starts_with("/auth/login") {
                let (status, body) = self.other.unwrap_or((200, r#"{"token":"t"}"#));
                return Answer::new(status, if body.starts_with('<') { "text/html" } else { "application/json" }, body);
            }
            if a.path.starts_with("/api/song") {
                let songs = self.songs.iter();
                return if ids.is_empty() {
                    page(songs.map(row).collect())
                } else {
                    Answer::json(json!(songs.filter(|s| ids.contains(&s.id)).map(row).collect::<Vec<_>>()).to_string())
                };
            }
            if a.path.starts_with("/api/scrobble") {
                let Some(log) = &self.log else { return Answer::status(404) };
                let row = |(n, (id, days)): (usize, &(String, i64))| json!({"id": n, "mediaFileId": id, "submissionTime": at(*days) / 1000});
                return page(log.iter().enumerate().map(row).collect());
            }
            match ids.first() {
                Some(id) if id == self.gone => Answer::refused(70, "no"),
                Some(id) => Answer::ok(&format!(r#""song":{{"id":"{id}","title":"Song {id}","size":9}}"#)),
                None => Answer::ok(""),
            }
        }
    }

    async fn serve(world: World) -> (Server, Set, Arc<Client>) {
        let (server, set) = (Server::start(move |a| world.answer(a)).await, Set::new());
        let client = set.sign_in(&alice(&server.url()));
        (server, set, client)
    }

    async fn get(world: &World, which: Stock) -> Result<String, Error> {
        let (_server, _set, client) = serve(world.clone()).await;
        fresh(&client, which, None).await.map(|s| ids(&s))
    }

    fn ids(songs: &[Song]) -> String {
        songs.iter().map(|s| s.id.as_str()).collect::<Vec<_>>().join(" ")
    }

    fn named(ids: impl Iterator<Item = i64>) -> String {
        ids.map(|i| format!("s{i}")).collect::<Vec<_>>().join(" ")
    }

    // SMT-065, SMT-068
    #[tokio::test]
    async fn anthems_are_the_top_fifty() {
        let world =
            World { songs: (1..=300).map(|i| heard(format!("s{i}"), 400 - i, 1)).collect(), ..World::default() };
        let (server, _set, client) = serve(world).await;
        assert_eq!(ids(&fresh(&client, Stock::Anthems, None).await.expect("made")), named(1..=50));
        assert_eq!(server.count("song"), 1, "the first page settles it");
        // A kid's fills up from further down.
        let some: HashSet<_> = (1..=60).map(|i| format!("s{}", i * 4)).collect();
        assert_eq!(
            ids(&fresh(&client, Stock::Anthems, Some(&some)).await.expect("made")),
            named((1..=50).map(|i| i * 4))
        );

        // For a screen, their details are asked for once.
        let (maker, asked) = (StockSource::default(), server.count("getSong"));
        for _ in 0..2 {
            assert_eq!(maker.start(client.clone(), None).songs(Stock::Anthems).await.expect("made").len(), 50);
            assert_eq!(server.count("getSong"), asked + 50);
        }
        maker.music();
        maker.start(client.clone(), None).songs(Stock::Anthems).await.expect("made");
        assert_eq!(server.count("getSong"), asked + 100);
    }

    #[tokio::test]
    async fn a_song_whose_file_has_gone_is_passed_over() {
        let b = Heard { missing: true, ..heard("b", 8, 1) };
        let songs = vec![heard("a", 9, 1), b, heard("c", 7, 1), heard("d", 6, 1), heard("never", 0, 1)];
        let (server, _set, client) = serve(World { songs, gone: "c", ..World::default() }).await;
        assert_eq!(ids(&fresh(&client, Stock::Anthems, None).await.expect("made")), "a d");
        assert_eq!(server.count("getSong"), 4, "asked twice before it's believed");
    }

    // SMT-070
    #[tokio::test]
    async fn rediscover_reads_on_past_whats_still_played() {
        let mut songs: Vec<_> = (1..=250).map(|i| heard(format!("s{i}"), 600 - i, 3)).collect();
        songs.extend([heard("old", 40, 300), heard("older", 30, 900), heard("few", 4, 900)]);
        assert_eq!(get(&World { songs, ..World::default() }, Stock::Rediscover).await.expect("made"), "old older");
    }

    // SMT-069
    #[tokio::test]
    async fn hot_comes_from_the_log_and_no_further_back_than_three_months() {
        let log = (0..3000).map(|i| (format!("s{}", i % 60), i / 12)).collect();
        let (server, _set, client) = serve(World { log: Some(log), ..World::default() }).await;
        assert_eq!(fresh(&client, Stock::Hot, None).await.expect("made").len(), 50);
        assert!(server.count("scrobble") <= 2, "{}", server.count("scrobble"));
        let log = [("a", 1), ("b", 2), ("lost", 3), ("lost", 4), ("b", 5), ("a", 100)];
        let lost = Heard { missing: true, ..heard("lost", 2, 3) };
        let world = World {
            log: Some(log.map(|(id, days)| (id.to_owned(), days)).into()),
            songs: vec![heard("a", 2, 1), heard("b", 2, 2), lost],
            ..World::default()
        };
        assert_eq!(get(&world, Stock::Hot).await.expect("made"), "b");
    }

    // SMT-072
    #[tokio::test]
    async fn a_server_that_cant_say_has_no_such_list() {
        let older = World { songs: vec![heard("a", 9, 300)], ..World::default() };
        assert_eq!(get(&older, Stock::Hot).await, Err(Error::NotNavidrome));
        assert_eq!(get(&older, Stock::Anthems).await.expect("made"), "a");
        assert_eq!(get(&older, Stock::Rediscover).await.expect("made"), "a");
        for other in [(404, ""), (200, "<!DOCTYPE html><html></html>")] {
            for which in Stock::PLAYED {
                let world = World { other: Some(other), ..older.clone() };
                assert_eq!(get(&world, which).await, Err(Error::NotNavidrome), "{other:?}");
            }
        }
    }

    #[tokio::test]
    async fn a_short_or_jumbled_answer_is_an_error_and_never_a_list() {
        let log = vec![("a".to_owned(), 1), ("a".to_owned(), 2)];
        let world = World { songs: vec![heard("a", 9, 1), heard("b", 8, 1)], log: Some(log), ..World::default() };
        let mut jumbled = world.clone();
        jumbled.songs.reverse();
        jumbled.log.as_mut().expect("one").reverse();
        for world in [World { dropped: 1, ..world }, jumbled] {
            for which in Stock::PLAYED {
                assert!(matches!(get(&world, which).await, Err(Error::Incomplete(_))), "{which:?}");
            }
        }
    }
}
