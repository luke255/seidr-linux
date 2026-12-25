//! How far each person has nudged a song's lyrics: ms added to the place in the song, so more shows lines sooner. Subsonic
//! has nowhere for an app's own data, so each is a bookmark on the song (`core::lyrics_offset`) for their other devices to
//! find. What's here is what shows; what the server hasn't had yet goes with the next [`Offsets::sync`].

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::{Arc, Mutex};

use seidr_core::lyrics_offset::{format, parse};
use seidr_core::server::{AccountId, Error};
use tokio::sync::watch;

use crate::accounts::Theirs;
use crate::db::{Prefs, Store, own_by_id};
use crate::server::Clients;
use crate::session::Who;
use crate::{Boxed, Worker, lock};

const VALUES: &str = "lyrics_offsets";
/// The songs whose nudge the server hasn't had.
const DIRTY: &str = "lyrics_offsets_dirty";

type Values = BTreeMap<String, i64>;
type Songs = BTreeSet<String>;

pub struct Offsets {
    prefs: Prefs,
    clients: Arc<Clients>,
    work: Worker,
    /// Moves when one arrives from elsewhere.
    news: watch::Sender<u32>,
    /// Reading and writing what's kept, as one.
    file: Mutex<()>,
    /// One at a time.
    turn: tokio::sync::Mutex<()>,
}

impl Offsets {
    pub(crate) fn new(prefs: Prefs, clients: Arc<Clients>, work: Worker) -> Arc<Offsets> {
        let (news, file, turn) = (watch::Sender::default(), Mutex::default(), tokio::sync::Mutex::default());
        Arc::new(Offsets { prefs, clients, work, news, file, turn })
    }

    pub fn news(&self) -> watch::Receiver<u32> {
        self.news.subscribe()
    }

    fn read<T: Default + serde::de::DeserializeOwned>(&self, name: &str, id: &AccountId) -> T {
        let kept = self.prefs.get(Store::Device, &own_by_id(name, id));
        kept.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default()
    }

    /// `empty`: it isn't kept.
    fn write(&self, name: &str, id: &AccountId, value: &impl serde::Serialize, empty: bool) {
        let json = if empty { None } else { serde_json::to_string(value).ok() };
        self.prefs.set(Store::Device, &own_by_id(name, id), json.as_deref());
    }

    fn write_both(&self, id: &AccountId, values: &Values, dirty: &Songs) {
        self.write(VALUES, id, values, values.is_empty());
        self.write(DIRTY, id, dirty, dirty.is_empty());
    }

    /// Of whoever's in use.
    pub fn get(&self, song: &str) -> i64 {
        let who = self.clients.who_now();
        who.as_ref().and_then(Who::id).map_or(0, |id| self.read::<Values>(VALUES, id).get(song).copied().unwrap_or(0))
    }

    /// Kept at once, and sent.
    pub fn set(self: &Arc<Self>, song: &str, ms: i64) {
        let Some(who) = self.clients.who_now() else { return };
        let Some(id) = who.id() else { return };
        {
            let _one = lock(&self.file);
            let (mut values, mut dirty): (Values, Songs) = (self.read(VALUES, id), self.read(DIRTY, id));
            if values.get(song).copied().unwrap_or(0) == ms && !dirty.contains(song) {
                return;
            }
            put(&mut values, song, ms);
            dirty.insert(song.to_owned());
            self.write_both(id, &values, &dirty);
        }
        let me = self.clone();
        self.work.spawn(async move { me.sync().await }).detach();
    }

    /// Sends what's changed here, then takes everything else from the server. A failure only leaves it for next time.
    pub async fn sync(&self) {
        if let Some(who) = self.clients.who_now() {
            self.sync_for(&who).await;
        }
    }

    /// `who` may not be the one in use.
    pub(crate) async fn sync_for(&self, who: &Who) {
        let _one = self.turn.lock().await;
        if let Some(id) = who.id()
            && let Err(e) = self.pass(who, id).await
        {
            log::info!("lyrics offsets: {e}");
        }
    }

    async fn pass(&self, who: &Who, id: &AccountId) -> Result<(), Error> {
        let client = self.clients.of(who);
        let (mut ours, mut others) = (Values::new(), HashSet::new());
        for mark in client.strict.bookmarks().await?.into_inner() {
            let Some(song) = mark.entry.map(|s| s.id) else { continue };
            let comment = mark.comment.unwrap_or_default();
            match parse(&comment) {
                Some(ms) => drop(ours.insert(song, ms)),
                // With no comment it's a place to go on from, which may be replaced. Any other is somebody's.
                None if !comment.trim().is_empty() => drop(others.insert(song)),
                None => {}
            }
        }
        let waiting: Songs = self.read(DIRTY, id);
        for song in waiting {
            let ms = self.read::<Values>(VALUES, id).get(&song).copied().unwrap_or(0);
            if !others.contains(&song) {
                if ms == 0 && ours.contains_key(&song) {
                    match client.strict.delete_bookmark(&song).await {
                        Err(e) if !e.not_found() => return Err(e),
                        _ => {}
                    }
                } else if ms != 0 && ours.get(&song) != Some(&ms) {
                    client.strict.create_bookmark(&song, 0, &format(ms)).await?;
                }
                put(&mut ours, &song, ms);
            }
            let _one = lock(&self.file);
            let (values, mut dirty): (Values, Songs) = (self.read(VALUES, id), self.read(DIRTY, id));
            // Unless it's been nudged again since.
            if values.get(&song).copied().unwrap_or(0) == ms && dirty.remove(&song) {
                self.write_both(id, &values, &dirty);
            }
        }
        // The server's right about everything not changed here since.
        let _one = lock(&self.file);
        let (was, dirty): (Values, Songs) = (self.read(VALUES, id), self.read(DIRTY, id));
        let mine = |song: &String| dirty.contains(song) || others.contains(song);
        let mut now: Values = ours.into_iter().filter(|(song, _)| !dirty.contains(song)).collect();
        now.extend(was.iter().filter(|(song, _)| mine(song)).map(|(song, ms)| (song.clone(), *ms)));
        if now != was {
            self.write_both(id, &now, &dirty);
            self.news.send_modify(|n| *n = n.wrapping_add(1));
        }
        Ok(())
    }
}

fn put(values: &mut Values, song: &str, ms: i64) {
    if ms == 0 {
        values.remove(song);
    } else {
        values.insert(song.to_owned(), ms);
    }
}

impl Theirs for Offsets {
    fn forget(&self, id: &AccountId) -> Boxed<'_, ()> {
        let _one = lock(&self.file);
        self.write_both(id, &Values::new(), &Songs::new());
        Box::pin(async {})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::tests::alice;
    use crate::testing::{Answer, Server, until};
    use crate::tests::rig;

    /// A server that keeps bookmarks, as song and comment.
    type Marks = Arc<Mutex<BTreeMap<String, String>>>;

    async fn server(marks: &Marks) -> Server {
        let marks = marks.clone();
        Server::start(move |a| {
            let mut marks = lock(&marks);
            let id = a.field("id").unwrap_or_default();
            match a.what() {
                "getBookmarks" => {
                    let one = |(id, c): (&String, &String)| {
                        format!(r#"{{"position":0,"comment":"{c}","entry":{{"id":"{id}","title":"t"}}}}"#)
                    };
                    let all: Vec<_> = marks.iter().map(one).collect();
                    return Answer::ok(&format!(r#""bookmarks":{{"bookmark":[{}]}}"#, all.join(",")));
                }
                "createBookmark" => drop(marks.insert(id, a.field("comment").unwrap_or_default())),
                "deleteBookmark" if marks.remove(&id).is_none() => return Answer::refused(70, "not found"),
                _ => {}
            }
            Answer::ok("")
        })
        .await
    }

    #[tokio::test]
    async fn nudges_go_both_ways_and_other_peoples_bookmarks_stay() {
        let marks: Marks = Arc::default();
        let mark = |song: &str, comment: &str| drop(lock(&marks).insert(song.into(), comment.into()));
        for (song, comment) in [("mine", "mine"), ("place", ""), ("phone", "Seidr lyrics offset: -1200ms")] {
            mark(song, comment);
        }
        let mut server = server(&marks).await;
        let rig = rig();
        rig.engine.sign_in_as(Some(alice(&server.url()))).expect("in");
        let offsets = rig.engine.offsets.clone();
        let news = offsets.news();
        offsets.sync().await;
        assert_eq!((offsets.get("phone"), news.has_changed().expect("there")), (-1200, true));

        for song in ["mine", "place", "new"] {
            offsets.set(song, 650);
        }
        until("sent", || lock(&marks).get("new").is_some_and(|c| c == "Seidr lyrics offset: +650ms")).await;
        offsets.sync().await;
        assert_eq!(lock(&marks)["mine"], "mine");
        assert_eq!(lock(&marks)["place"], "Seidr lyrics offset: +650ms");
        assert_eq!(["mine", "place", "new", "phone"].map(|s| offsets.get(s)), [650, 650, 650, -1200]);

        // Taken away elsewhere, and here.
        lock(&marks).remove("phone");
        offsets.set("new", 0);
        offsets.sync().await;
        assert_eq!((offsets.get("phone"), lock(&marks).contains_key("new")), (0, false));

        // With the server away it waits, and nothing's lost.
        server.down().await;
        offsets.set("place", 100);
        offsets.sync().await;
        assert_eq!(offsets.get("place"), 100);
        server.up().await;
        offsets.sync().await;
        assert_eq!(lock(&marks)["place"], "Seidr lyrics offset: +100ms");

        offsets.forget(&crate::server::tests::alice("x").id().expect("an account").clone()).await;
        assert_eq!(offsets.get("place"), 0);
    }
}
