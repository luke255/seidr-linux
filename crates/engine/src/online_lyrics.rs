//! Lyrics from lrclib.net, for songs the server has none for. It's asked only when the user says so, for a song or always:
//! it tells somebody else what's playing. What's found is kept in the cache folder and never sent to the server.

use std::path::PathBuf;
use std::sync::Arc;

use seidr_core::lyrics::Lyrics;
use seidr_core::online_lyrics::{Entry, Song, pick};
use seidr_core::server::{Error, Why};
use serde::de::DeserializeOwned;
use url::Url;

use crate::Worker;
use crate::http::Http;

/// How many songs' are kept.
const MOST: usize = 1000;
pub const SITE: &str = "https://lrclib.net";

pub struct OnlineLyrics {
    http: Arc<Http>,
    folder: PathBuf,
    site: Url,
    work: Worker,
}

impl OnlineLyrics {
    pub(crate) fn new(http: Arc<Http>, folder: PathBuf, site: Url, work: Worker) -> OnlineLyrics {
        OnlineLyrics { http, folder, site, work }
    }

    fn file(&self, song: &Song) -> PathBuf {
        self.folder.join(song.key() + ".json")
    }

    /// What was found before. Asks nobody.
    pub async fn kept(&self, song: &Song) -> Option<Lyrics> {
        let file = self.file(song);
        let text = self.work.blocking(move || std::fs::read(file).ok()).await?;
        serde_json::from_slice::<Entry>(&text).ok()?.lyrics()
    }

    /// Asks. None: it hasn't any.
    pub async fn find(&self, song: &Song) -> Result<Option<Lyrics>, Error> {
        let named = [("track_name", song.title.as_str()), ("artist_name", &song.artist)];
        let length = song.seconds.to_string();
        let exact = [named[0], named[1], ("album_name", song.album.as_str()), ("duration", &length)];
        let mut entry = self.ask::<Entry>("get", &exact).await?.filter(|e| e.lyrics().is_some());
        if entry.is_none() {
            entry = self.ask::<Vec<Entry>>("search", &named).await?.and_then(|all| pick(all, song));
        }
        let Some(entry) = entry else { return Ok(None) };
        let (folder, file, text) = (self.folder.clone(), self.file(song), serde_json::to_vec(&entry));
        let keep = move || {
            std::fs::create_dir_all(&folder)?;
            std::fs::write(file, text?)?;
            let mut all: Vec<_> = std::fs::read_dir(&folder)?
                .flatten()
                .filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path())))
                .collect();
            all.sort_by_key(|(when, _)| std::cmp::Reverse(*when));
            all.iter().skip(MOST).try_for_each(|(_, old)| std::fs::remove_file(old))
        };
        if let Err(e) = self.work.blocking(keep).await {
            log::info!("can't keep lyrics: {e}");
        }
        Ok(entry.lyrics())
    }

    async fn ask<T: DeserializeOwned>(&self, what: &str, fields: &[(&str, &str)]) -> Result<Option<T>, Error> {
        let mut url = self.site.clone();
        url.set_path(&format!("api/{what}"));
        url.query_pairs_mut().extend_pairs(fields);
        let reply = self.http.public(&url).await?;
        match reply.status() {
            404 => return Ok(None),
            _ if !reply.is_ok() => return Err(Error::Http(reply.status())),
            _ => {}
        }
        serde_json::from_slice(&reply.body().await?)
            .map(Some)
            .map_err(|_| Error::OutOfReach { why: Why::Garbled, sent: true })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Answer, FakeKeys, Server};
    use crate::{Dirs, Engine, Setup};

    #[tokio::test]
    async fn an_exact_answer_then_a_search_and_whats_found_is_kept() {
        let mut server = Server::start(|a| match (a.what(), a.field("track_name").as_deref()) {
            ("get", Some("Tide")) => Answer::json(r#"{"trackName":"Tide","syncedLyrics":"[00:01.00]here"}"#),
            ("search", Some("Ebb")) => Answer::json(
                r#"[{"trackName":"Ebb","artistName":"The Gulls","duration":250,"plainLyrics":"live"},
                    {"trackName":"ebb","artistName":"The Gulls","duration":201,"plainLyrics":"there"}]"#,
            ),
            ("search", Some("Broken")) => Answer::json("<html>"),
            ("get", _) => Answer::status(404),
            _ => Answer::json("[]"),
        })
        .await;
        let dir = tempfile::tempdir().expect("folder");
        let dirs = Dirs { data: dir.path().join("data"), cache: dir.path().join("cache") };
        let site = Url::parse(&server.url()).expect("an address");
        let setup = Setup { lyrics_site: site, ..Setup::new(dirs, "1.2", FakeKeys::open()) };
        let engine = Engine::start(setup).expect("starts");
        let song =
            |title: &str| Song { title: title.into(), artist: "The Gulls".into(), album: "A".into(), seconds: 200 };
        let online = engine.online_lyrics.clone();

        assert_eq!(online.kept(&song("Tide")).await, None);
        assert_eq!(server.count("get"), 0, "nobody's asked until somebody says so");
        assert!(online.find(&song("Tide")).await.expect("asked").is_some_and(|l| l.synced));
        assert_eq!((server.count("get"), server.count("search")), (1, 0));
        let asked = server.last("get");
        assert_eq!((asked.header("user-agent"), asked.field("duration").as_deref()), (Some("Seidr/1.2"), Some("200")));
        let found = online.find(&song("Ebb")).await.expect("asked").expect("found");
        assert_eq!(found.lines[0].text, "there");
        assert_eq!(online.find(&song("Other")).await, Ok(None));
        assert!(online.find(&song("Broken")).await.is_err());

        server.down().await;
        assert_eq!(online.kept(&song("Ebb")).await, Some(found));
        assert_eq!(online.kept(&song("Other")).await, None);
        assert!(online.find(&song("Other")).await.is_err());
    }
}
