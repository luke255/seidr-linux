//! One request to Subsonic's API, as a value: its endpoint and fields. Paths, fields and defaults are Android's.

use std::fmt;

use url::Url;
use url::form_urlencoded::Serializer;

use super::{Error, Login, Why, md5};

/// Gateway answers meaning the server behind them is down, not that the request failed.
pub const UNAVAILABLE: std::ops::RangeInclusive<u16> = 502..=504;

/// Replies worth keeping for when the server's out of reach. Writes, streams, art, search and what's playing never are.
const KEPT: [&str; 10] = [
    "getPlaylists",
    "getPlaylist",
    "getAlbum",
    "getArtist",
    "getArtists",
    "getAlbumList2",
    "getStarred2",
    "getTopSongs",
    "getLyricsBySongId",
    "getLyrics",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub endpoint: &'static str,
    pub fields: Vec<(&'static str, String)>,
    /// Sent as a POST form (OpenSubsonic's `formPost`), so a long list of songs never makes too long an address.
    pub write: bool,
}

fn get(endpoint: &'static str) -> Call {
    Call { endpoint, fields: vec![], write: false }
}

fn post(endpoint: &'static str) -> Call {
    Call { endpoint, fields: vec![], write: true }
}

impl Call {
    fn with(mut self, name: &'static str, value: impl ToString) -> Call {
        self.fields.push((name, value.to_string()));
        self
    }

    fn maybe(self, name: &'static str, value: Option<impl ToString>) -> Call {
        match value {
            Some(v) => self.with(name, v),
            None => self,
        }
    }

    fn each<T: ToString>(mut self, name: &'static str, values: &[T]) -> Call {
        self.fields.extend(values.iter().map(|v| (name, v.to_string())));
        self
    }

    pub fn ping() -> Call {
        get("ping")
    }

    pub fn extensions() -> Call {
        get("getOpenSubsonicExtensions")
    }

    pub fn random_songs(size: u32) -> Call {
        get("getRandomSongs").with("size", size)
    }

    pub fn user(username: &str) -> Call {
        get("getUser").with("username", username)
    }

    pub fn playlists() -> Call {
        get("getPlaylists")
    }

    pub fn playlist(id: &str) -> Call {
        get("getPlaylist").with("id", id)
    }

    pub fn create_playlist(name: &str, songs: &[String]) -> Call {
        post("createPlaylist").with("name", name).each("songId", songs)
    }

    /// The whole song list, replaced. Only for a reorder: any other edit made this way could undo someone else's.
    pub fn replace_songs(id: &str, songs: &[String]) -> Call {
        post("createPlaylist").with("playlistId", id).each("songId", songs)
    }

    pub fn update_playlist(id: &str, change: &PlaylistChange) -> Call {
        post("updatePlaylist")
            .with("playlistId", id)
            .maybe("name", change.name.as_deref())
            .each("songIdToAdd", &change.add)
            .each("songIndexToRemove", &change.remove)
            .maybe("public", change.public)
            .maybe("comment", change.comment.as_deref())
    }

    pub fn delete_playlist(id: &str) -> Call {
        post("deletePlaylist").with("id", id)
    }

    pub fn artists() -> Call {
        get("getArtists")
    }

    pub fn artist(id: &str) -> Call {
        get("getArtist").with("id", id)
    }

    pub fn album(id: &str) -> Call {
        get("getAlbum").with("id", id)
    }

    pub fn album_info(id: &str) -> Call {
        get("getAlbumInfo2").with("id", id)
    }

    pub fn song(id: &str) -> Call {
        get("getSong").with("id", id)
    }

    pub fn album_list(order: &str, size: u32, offset: u32) -> Call {
        get("getAlbumList2").with("type", order).with("size", size).with("offset", offset)
    }

    pub fn starred() -> Call {
        get("getStarred2")
    }

    pub fn scan_status() -> Call {
        get("getScanStatus")
    }

    pub fn now_playing() -> Call {
        get("getNowPlaying")
    }

    /// Screens ask for 5, 10 and 20; a kid's ask for more and keep that many of what passes.
    pub fn search(query: &str, artists: u32, albums: u32, songs: u32) -> Call {
        get("search3")
            .with("query", query)
            .with("artistCount", artists)
            .with("albumCount", albums)
            .with("songCount", songs)
    }

    /// By the artist's name, not id.
    pub fn top_songs(artist: &str, count: u32) -> Call {
        get("getTopSongs").with("artist", artist).with("count", count)
    }

    pub fn artist_info(id: &str, count: u32) -> Call {
        get("getArtistInfo2").with("id", id).with("count", count)
    }

    /// OpenSubsonic's `sonicSimilarity`, as is the next: only where the server lists it.
    pub fn sonic_similar(id: &str, count: usize) -> Call {
        get("getSonicSimilarTracks").with("id", id).with("count", count)
    }

    pub fn sonic_path(from: &str, to: &str, count: usize) -> Call {
        get("findSonicPath").with("startSongId", from).with("endSongId", to).with("count", count)
    }

    pub fn lyrics_by_song(id: &str) -> Call {
        get("getLyricsBySongId").with("id", id)
    }

    pub fn lyrics(artist: &str, title: &str) -> Call {
        get("getLyrics").with("artist", artist).with("title", title)
    }

    pub fn bookmarks() -> Call {
        get("getBookmarks")
    }

    pub fn create_bookmark(id: &str, position: u64, comment: &str) -> Call {
        post("createBookmark").with("id", id).with("position", position).with("comment", comment)
    }

    pub fn delete_bookmark(id: &str) -> Call {
        post("deleteBookmark").with("id", id)
    }

    /// Songs and playlists go by `id`, albums and artists by fields of their own.
    pub fn star(what: Starred<'_>, on: bool) -> Call {
        let (field, id) = match what {
            Starred::Id(id) => ("id", id),
            Starred::Album(id) => ("albumId", id),
            Starred::Artist(id) => ("artistId", id),
        };
        post(if on { "star" } else { "unstar" }).with(field, id)
    }

    /// `at`: epoch milliseconds. Without `submission` it only says what's playing now.
    pub fn scrobble(id: &str, at: i64, submission: bool) -> Call {
        post("scrobble").with("id", id).with("time", at).with("submission", submission)
    }

    /// Takes a rating that isn't there off one of Seiðr's own lists, which makes the server name it to every open
    /// app. Never anything else: it would take off a rating someone gave.
    pub fn ring(list: &str) -> Call {
        post("setRating").with("id", list).with("rating", 0)
    }

    /// Never counts as a play: [`Call::scrobble`] does that.
    pub fn report_playback(id: &str, position: u64, state: &str) -> Call {
        post("reportPlayback")
            .with("mediaId", id)
            .with("positionMs", position)
            .with("state", state)
            .with("mediaType", "song")
            .with("ignoreScrobble", true)
    }

    /// The original file, never converted.
    pub fn stream(id: &str) -> Call {
        get("stream").with("id", id).with("format", "raw")
    }

    /// An MP3 at a constant `kbps`, from `offset` seconds on. Android asks for an estimated length too, to seek by bytes.
    /// We don't seek that way, and Navidrome cuts the end off to fit the estimate (80 ms of a 45 s song).
    pub fn converted(id: &str, kbps: u32, offset: u64) -> Call {
        get("stream")
            .with("id", id)
            .with("format", "mp3")
            .with("maxBitRate", kbps)
            .maybe("timeOffset", (offset > 0).then_some(offset))
    }

    pub fn download(id: &str) -> Call {
        get("download").with("id", id)
    }

    pub fn cover(id: &str, size: u32) -> Call {
        get("getCoverArt").with("id", id).with("size", size)
    }

    /// Where the last reply to this is kept, or None if it isn't.
    pub fn key(&self) -> Option<String> {
        (!self.write && KEPT.contains(&self.endpoint)).then(|| {
            let fields: Vec<_> = self.fields.iter().map(|(k, v)| (*k, v.as_str())).collect();
            kept_key(self.endpoint, &fields)
        })
    }
}

/// A last-seen reply's key: the endpoint and its fields in order, without who asked. Something worked out here is
/// kept the same way under an endpoint that doesn't exist (`stock`).
pub fn kept_key(endpoint: &str, fields: &[(&str, &str)]) -> String {
    let mut fields = fields.to_vec();
    fields.sort_unstable();
    let fields: Vec<_> = fields.iter().map(|(k, v)| format!("{k}={v}")).collect();
    format!("{endpoint}.view?{}", fields.join("&"))
}

pub enum Starred<'a> {
    /// A song or a playlist: Navidrome finds what an id is.
    Id(&'a str),
    Album(&'a str),
    Artist(&'a str),
}

/// What to change about a playlist; the rest stays.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlaylistChange {
    pub name: Option<String>,
    pub add: Vec<String>,
    /// Places in the list, as it is on the server now.
    pub remove: Vec<usize>,
    pub public: Option<bool>,
    pub comment: Option<String>,
}

/// An address with a login in it. Prints as nothing; [`Signed::expose`] is for what fetches it.
#[derive(Clone, PartialEq, Eq)]
pub struct Signed(Url);

impl Signed {
    pub fn expose(&self) -> &Url {
        &self.0
    }
}

impl fmt::Debug for Signed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Signed(…)")
    }
}

/// The server's own path is kept (`https://host/music` has its API at `/music/rest`).
fn under(server: &str, path: &[&str]) -> Result<Url, Error> {
    let bad = Error::OutOfReach { why: Why::BadAddress, sent: false };
    let mut url = Url::parse(server.trim()).map_err(|_| bad.clone())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(bad);
    }
    url.set_query(None);
    url.set_fragment(None);
    url.path_segments_mut().map_err(|()| bad)?.pop_if_empty().extend(path);
    Ok(url)
}

/// Whether requests can be sent to `server` at all.
pub fn is_address(server: &str) -> bool {
    under(server, &[]).is_ok()
}

/// `%20` for a space, not `+`: every server reads that in an address.
fn query<'a>(fields: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    Serializer::new(String::new()).extend_pairs(fields).finish().replace('+', "%20")
}

/// Where `call` goes as `login`. The login is always here, a write's too; `salt` is new for every request, except
/// for covers.
pub fn address(login: &Login, call: &Call, salt: &str) -> Result<Signed, Error> {
    let mut url = under(&login.url, &["rest", &format!("{}.view", call.endpoint)])?;
    let token = md5(&format!("{}{salt}", login.password.expose()));
    let auth =
        [("u", login.username.as_str()), ("t", &token), ("s", salt), ("v", "1.16.1"), ("c", "seidr"), ("f", "json")];
    let own = call.fields.iter().filter(|_| !call.write).map(|(k, v)| (*k, v.as_str()));
    url.set_query(Some(&query(own.chain(auth))));
    Ok(Signed(url))
}

/// A write's body.
pub fn form(call: &Call) -> String {
    Serializer::new(String::new()).extend_pairs(&call.fields).finish()
}

/// Navidrome's own API: `path` under `/api`, or `/auth/login`. `fields` go in the address.
pub fn native_address(server: &str, path: &[&str], fields: &[(&str, &str)]) -> Result<Signed, Error> {
    let mut url = under(server, path)?;
    if !fields.is_empty() {
        url.set_query(Some(&query(fields.iter().copied())));
    }
    Ok(Signed(url))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login(url: &str) -> Login {
        Login::new(url, "Björn B", "p&ss")
    }

    fn sent(call: &Call) -> String {
        address(&login("https://host"), call, "ab12").expect("address").expose().to_string()
    }

    fn line(call: Call) -> String {
        let fields: Vec<_> = call.fields.iter().map(|(k, v)| format!("{k}={v}")).collect();
        format!("{} {} {}", if call.write { "POST" } else { "GET" }, call.endpoint, fields.join("&")).trim_end().into()
    }

    #[test]
    fn every_request_is_signed() {
        let t = md5("p&ssab12");
        let auth = format!("u=Bj%C3%B6rn%20B&t={t}&s=ab12&v=1.16.1&c=seidr&f=json");
        assert_eq!(sent(&Call::ping()), format!("https://host/rest/ping.view?{auth}"));
        assert_eq!(sent(&Call::playlist("a b+c")), format!("https://host/rest/getPlaylist.view?id=a%20b%2Bc&{auth}"));
        // md5 as in Subsonic's documentation.
        assert_eq!(md5("sesamec19b2d"), "26719a1196d2a940705a59634eb18eab");
    }

    #[test]
    fn a_write_keeps_its_fields_out_of_the_address() {
        let songs: Vec<_> = (0..2000).map(|i| format!("song-{i}")).collect();
        let call = Call::replace_songs("p1", &songs);
        assert_eq!(sent(&call), sent(&Call { endpoint: "createPlaylist", fields: vec![], write: false }));
        let body = form(&call);
        assert!(body.starts_with("playlistId=p1&songId=song-0&songId=song-1&"));
        assert_eq!(body.matches("songId=").count(), 2000);
    }

    #[test]
    fn the_servers_path_is_kept() {
        for (server, rest) in [
            ("https://host", "https://host/rest/ping.view"),
            ("https://host/", "https://host/rest/ping.view"),
            ("https://host/sub", "https://host/sub/rest/ping.view"),
            ("https://host/sub/", "https://host/sub/rest/ping.view"),
            ("http://192.168.1.20:4533/a/b", "http://192.168.1.20:4533/a/b/rest/ping.view"),
            ("HTTPS://Host", "https://host/rest/ping.view"),
        ] {
            let url = address(&login(server), &Call::ping(), "s").expect(server);
            assert_eq!(url.expose().as_str().split('?').next(), Some(rest), "{server}");
        }
        for server in ["https://host/sub", "https://host/sub/"] {
            let url = native_address(server, &["api", "events"], &[("jwt", "a.b")]).expect(server);
            assert_eq!(url.expose().as_str(), "https://host/sub/api/events?jwt=a.b");
        }
        for bad in ["", "host", "mailto:a@b", "ftp://host"] {
            let e = address(&login(bad), &Call::ping(), "s").expect_err(bad);
            assert!(e.out_of_reach() && !e.maybe_done());
        }
    }

    #[test]
    fn signed_addresses_dont_print() {
        let url = address(&login("https://host"), &Call::ping(), "salt").expect("address");
        assert_eq!(format!("{url:?}"), "Signed(…)");
    }

    #[test]
    fn requests_are_androids() {
        let ids = ["a".to_owned(), "b".to_owned()];
        let change = PlaylistChange {
            name: Some("N".into()),
            add: ids.to_vec(),
            remove: vec![3, 1],
            public: Some(false),
            comment: Some(String::new()),
        };
        let all = [
            (Call::ping(), "GET ping"),
            (Call::extensions(), "GET getOpenSubsonicExtensions"),
            (Call::random_songs(10), "GET getRandomSongs size=10"),
            (Call::user("u"), "GET getUser username=u"),
            (Call::playlists(), "GET getPlaylists"),
            (Call::playlist("p"), "GET getPlaylist id=p"),
            (Call::create_playlist("N", &ids), "POST createPlaylist name=N&songId=a&songId=b"),
            (Call::replace_songs("p", &ids), "POST createPlaylist playlistId=p&songId=a&songId=b"),
            (
                Call::update_playlist("p", &change),
                "POST updatePlaylist playlistId=p&name=N&songIdToAdd=a&songIdToAdd=b&songIndexToRemove=3&songIndexToRemove=1&public=false&comment=",
            ),
            (Call::update_playlist("p", &PlaylistChange::default()), "POST updatePlaylist playlistId=p"),
            (Call::delete_playlist("p"), "POST deletePlaylist id=p"),
            (Call::artists(), "GET getArtists"),
            (Call::artist("a"), "GET getArtist id=a"),
            (Call::album("a"), "GET getAlbum id=a"),
            (Call::album_info("a"), "GET getAlbumInfo2 id=a"),
            (Call::song("s"), "GET getSong id=s"),
            (Call::album_list("newest", 20, 0), "GET getAlbumList2 type=newest&size=20&offset=0"),
            (Call::starred(), "GET getStarred2"),
            (Call::scan_status(), "GET getScanStatus"),
            (Call::now_playing(), "GET getNowPlaying"),
            (Call::search("q", 5, 10, 20), "GET search3 query=q&artistCount=5&albumCount=10&songCount=20"),
            (Call::top_songs("A", 10), "GET getTopSongs artist=A&count=10"),
            (Call::artist_info("a", 20), "GET getArtistInfo2 id=a&count=20"),
            (Call::sonic_similar("s", 50), "GET getSonicSimilarTracks id=s&count=50"),
            (Call::sonic_path("s", "t", 25), "GET findSonicPath startSongId=s&endSongId=t&count=25"),
            (Call::lyrics_by_song("s"), "GET getLyricsBySongId id=s"),
            (Call::lyrics("A", "T"), "GET getLyrics artist=A&title=T"),
            (Call::bookmarks(), "GET getBookmarks"),
            (Call::create_bookmark("s", 0, "c"), "POST createBookmark id=s&position=0&comment=c"),
            (Call::delete_bookmark("s"), "POST deleteBookmark id=s"),
            (Call::star(Starred::Id("s"), true), "POST star id=s"),
            (Call::star(Starred::Album("s"), true), "POST star albumId=s"),
            (Call::star(Starred::Artist("s"), false), "POST unstar artistId=s"),
            (Call::scrobble("s", 1700000000000, true), "POST scrobble id=s&time=1700000000000&submission=true"),
            (Call::ring("l"), "POST setRating id=l&rating=0"),
            (
                Call::report_playback("s", 1500, "playing"),
                "POST reportPlayback mediaId=s&positionMs=1500&state=playing&mediaType=song&ignoreScrobble=true",
            ),
            (Call::stream("s"), "GET stream id=s&format=raw"),
            (Call::converted("s", 192, 0), "GET stream id=s&format=mp3&maxBitRate=192"),
            (Call::converted("s", 192, 31), "GET stream id=s&format=mp3&maxBitRate=192&timeOffset=31"),
            (Call::download("s"), "GET download id=s"),
            (Call::cover("c", 300), "GET getCoverArt id=c&size=300"),
        ];
        for (call, expected) in all {
            assert_eq!(line(call), expected);
        }
    }

    #[test]
    fn only_browsing_is_kept() {
        assert_eq!(
            Call::album_list("newest", 20, 0).key().as_deref(),
            Some("getAlbumList2.view?offset=0&size=20&type=newest")
        );
        assert_eq!(Call::playlists().key().as_deref(), Some("getPlaylists.view?"));
        for call in
            [Call::search("q", 5, 10, 20), Call::song("s"), Call::now_playing(), Call::ping(), Call::stream("s")]
        {
            assert_eq!(call.key(), None, "{}", call.endpoint);
        }
        assert_eq!(Call::replace_songs("p", &[]).key(), None);
        assert_eq!(kept_key("stock", &[("id", "hot")]), "stock.view?id=hot");
    }
}
