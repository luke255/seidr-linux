//! Songs and covers: their addresses, and fetching them.

use seidr_core::server::{Call, Error, Signed, address};

use super::Client;
use crate::http::{For, Reply};

/// More than any cover, even one 3000 pixels across.
const PICTURE: usize = 32 * 1024 * 1024;

impl Client {
    /// The original file, never converted.
    pub fn stream(&self, song: &str) -> Result<Signed, Error> {
        self.line.sign(&Call::stream(song))
    }

    /// An MP3 at `kbps`, from `offset` seconds on: for Save data, on a server that [`Client::can_convert`]. Navidrome sends
    /// an MP3 that's no bigger than that as it is, from the beginning, and says `Accept-Ranges: bytes`.
    pub fn converted(&self, song: &str, kbps: u32, offset: u64) -> Result<Signed, Error> {
        self.line.sign(&Call::converted(song, kbps, offset))
    }

    pub fn download(&self, song: &str) -> Result<Signed, Error> {
        self.line.sign(&Call::download(song))
    }

    /// The same for an id and size every time, restarts included. Keep covers by id and size all the same: a new
    /// password or address changes this.
    pub fn cover(&self, id: &str, size: u32) -> Result<Signed, Error> {
        address(&self.line.who.login, &Call::cover(id, size), &self.line.salt)
    }

    /// Fetches one of the above. Any status but a proxy's 502 to 504 is the caller's to judge (a 206, a 416). A server
    /// that isn't there turns the app offline, as for any request; a stream that breaks later is the caller's to report
    /// ([`crate::status::ServerStatus::failed`]).
    pub async fn fetch(&self, what: &Signed, headers: &[(&str, &str)]) -> Result<Reply, Error> {
        let begun = self.line.http.age();
        let reply = self.line.heard(self.line.http.get(For::Media, what, headers).await, begun)?;
        self.line.answered();
        Ok(reply)
    }

    /// A stream broke or stalled, and asking again didn't help: the server's out of reach.
    pub fn stream_broke(&self) {
        self.line.failed(self.line.http.age());
    }

    /// A song's arriving at a good pace, whatever was thought of the server.
    pub(crate) fn stream_flows(&self) {
        self.line.answered();
    }

    /// A cover's file, however it's encoded. A picture that isn't one is an error, so nothing else is ever kept as one.
    pub(crate) async fn picture(&self, id: &str, size: u32) -> Result<Vec<u8>, Error> {
        let begun = self.line.http.age();
        let reply = self.fetch(&self.cover(id, size)?, &[]).await?;
        if !reply.is_ok() {
            return Err(Error::Http(reply.status()));
        }
        let picture = reply.kind().starts_with("image/");
        let body = reply.up_to(PICTURE + 1).await.inspect_err(|_| self.line.failed(begun))?;
        if picture && !body.is_empty() && body.len() <= PICTURE {
            return Ok(body);
        }
        // Subsonic says no in JSON, with a 200.
        Err(seidr_core::server::model::Reply::read(&body).err().unwrap_or(Error::Incomplete("getCoverArt")))
    }

    /// Whether the server converts to MP3 (Navidrome needs ffmpeg for that) and can start part-way, which seeking
    /// needs. None if it couldn't be told.
    pub async fn can_convert(&self) -> Option<bool> {
        match self.convert_a_song().await {
            Ok(can) => can,
            Err(Error::Refused { .. } | Error::Http(404 | 405 | 410 | 501)) => Some(false),
            Err(_) => None,
        }
    }

    async fn convert_a_song(&self) -> Result<Option<bool>, Error> {
        if !self.strict.extensions().await?.iter().any(|e| e.name == "transcodeOffset") {
            return Ok(Some(false));
        }
        let songs = self.strict.random_songs(10).await.map_err(unsure)?;
        // An MP3 might come back as it is; anything else proves a conversion.
        let mp3 = |s: &str| s.eq_ignore_ascii_case("mp3");
        let song = songs.iter().find(|s| !s.suffix.as_deref().is_some_and(mp3)).or(songs.first());
        let Some(song) = song else { return Ok(None) };
        let reply = self.fetch(&self.converted(&song.id, 128, 0)?, &[]).await?;
        if !reply.is_ok() {
            return Ok(Some(false));
        }
        let head = reply.up_to(3).await?;
        Ok(Some(head == b"ID3" || matches!(head[..], [0xFF, b, _] if b & 0xE0 == 0xE0)))
    }
}

/// Having no songs to try isn't the server saying it can't convert.
fn unsure(e: Error) -> Error {
    if e.out_of_reach() { e } else { Error::Incomplete("getRandomSongs") }
}
