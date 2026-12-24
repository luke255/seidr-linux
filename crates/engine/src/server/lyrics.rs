//! A song's lyrics from the server, remembered so reopening them doesn't ask again.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use seidr_core::lyrics::Lyrics;
use seidr_core::server::Error;

use super::Client;
use crate::lock;

const MOST: usize = 50;

/// None: the server hasn't got any.
pub type FoundLyrics = Option<Arc<Lyrics>>;

/// The last few asked about, "none" included; the latest at the back.
#[derive(Default)]
pub(super) struct Memory(Mutex<VecDeque<(String, FoundLyrics)>>);

impl Memory {
    fn get(&self, song: &str) -> Option<FoundLyrics> {
        let mut all = lock(&self.0);
        let at = all.iter().position(|(s, _)| s == song)?;
        let found = all.remove(at)?;
        all.push_back(found);
        all.back().map(|(_, l)| l.clone())
    }

    fn put(&self, song: &str, lyrics: FoundLyrics) {
        let mut all = lock(&self.0);
        all.retain(|(s, _)| s != song);
        all.push_back((song.to_owned(), lyrics));
        if all.len() > MOST {
            all.pop_front();
        }
    }
}

impl Client {
    /// An error if the server's out of reach and nothing's kept, which isn't the same as having none. `allowed`: a kid
    /// gets lyrics only with songs they may play.
    pub async fn lyrics(&self, song: &str, artist: &str, title: &str, allowed: bool) -> Result<FoundLyrics, Error> {
        if !allowed {
            return Ok(None);
        }
        if let Some(known) = self.lyrics.get(song) {
            return Ok(known);
        }
        let found = match self.screens.lyrics_by_song(song).await {
            Ok(sets) => Lyrics::pick(sets.into_inner().structured_lyrics),
            // A server without the songLyrics extension answers with an error of one kind or the other.
            Err(Error::Refused { .. } | Error::Http(_)) => {
                Lyrics::plain(self.screens.plain_lyrics(artist, title).await?.into_inner())
            }
            Err(e) => return Err(e),
        };
        let found = found.map(Arc::new);
        self.lyrics.put(song, found.clone());
        Ok(found)
    }
}
