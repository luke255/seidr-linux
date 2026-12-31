//! OpenSubsonic's JSON, trimmed to what Seiðr uses.

use serde::{Deserialize, Serialize};

use super::{Error, Why, de, same_user};

/// A song. Every field but the id may be missing: servers differ.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Song {
    #[serde(deserialize_with = "de::id")]
    pub id: String,
    #[serde(default, deserialize_with = "de::words")]
    pub title: String,
    #[serde(default, deserialize_with = "de::text")]
    pub album: Option<String>,
    #[serde(default, deserialize_with = "de::text")]
    pub artist: Option<String>,
    #[serde(default, deserialize_with = "de::text")]
    pub display_artist: Option<String>,
    #[serde(default, deserialize_with = "de::text")]
    pub album_id: Option<String>,
    #[serde(default, deserialize_with = "de::text")]
    pub artist_id: Option<String>,
    #[serde(default, deserialize_with = "de::list")]
    pub artists: Vec<ArtistRef>,
    #[serde(default, deserialize_with = "de::text")]
    pub cover_art: Option<String>,
    /// Seconds.
    #[serde(default, deserialize_with = "de::count")]
    pub duration: u32,
    /// Bytes; 0 when the server doesn't say.
    #[serde(default, deserialize_with = "de::count")]
    pub size: u64,
    #[serde(default, deserialize_with = "de::text")]
    pub suffix: Option<String>,
    #[serde(default, deserialize_with = "de::text")]
    pub content_type: Option<String>,
    #[serde(default, deserialize_with = "de::int")]
    pub track: Option<u32>,
    #[serde(default, deserialize_with = "de::int")]
    pub disc_number: Option<u32>,
    #[serde(default, deserialize_with = "de::int")]
    pub year: Option<i32>,
    #[serde(default, deserialize_with = "de::text")]
    pub starred: Option<String>,
    #[serde(default, deserialize_with = "de::int")]
    pub bit_rate: Option<u32>,
    #[serde(default, deserialize_with = "de::int")]
    pub sampling_rate: Option<u32>,
    #[serde(default, deserialize_with = "de::int")]
    pub bit_depth: Option<u32>,
    /// This login's own plays.
    #[serde(default, deserialize_with = "de::int")]
    pub play_count: Option<u64>,
    /// Loudness; missing or empty when the file isn't tagged.
    #[serde(default, deserialize_with = "de::object")]
    pub replay_gain: Option<ReplayGain>,
    /// Kid mode: shows, but isn't approved to play. Never from the server, and never kept.
    #[serde(skip)]
    pub locked: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistRef {
    #[serde(default, deserialize_with = "de::text")]
    pub id: Option<String>,
    #[serde(default, deserialize_with = "de::words")]
    pub name: String,
}

/// In decibels, and peaks as a fraction.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayGain {
    #[serde(default, deserialize_with = "de::decimal")]
    pub track_gain: Option<f64>,
    #[serde(default, deserialize_with = "de::decimal")]
    pub album_gain: Option<f64>,
    #[serde(default, deserialize_with = "de::decimal")]
    pub track_peak: Option<f64>,
    #[serde(default, deserialize_with = "de::decimal")]
    pub album_peak: Option<f64>,
    #[serde(default, deserialize_with = "de::decimal")]
    pub base_gain: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Album {
    #[serde(deserialize_with = "de::id")]
    pub id: String,
    #[serde(default, deserialize_with = "de::words")]
    pub name: String,
    #[serde(default, deserialize_with = "de::text")]
    pub artist: Option<String>,
    #[serde(default, deserialize_with = "de::text")]
    pub display_artist: Option<String>,
    #[serde(default, deserialize_with = "de::text")]
    pub artist_id: Option<String>,
    #[serde(default, deserialize_with = "de::text")]
    pub cover_art: Option<String>,
    #[serde(default, deserialize_with = "de::count")]
    pub song_count: u32,
    #[serde(default, deserialize_with = "de::count")]
    pub duration: u32,
    #[serde(default, deserialize_with = "de::int")]
    pub year: Option<i32>,
    #[serde(default, deserialize_with = "de::text")]
    pub created: Option<String>,
    #[serde(default, deserialize_with = "de::text")]
    pub starred: Option<String>,
    #[serde(default, deserialize_with = "de::texts")]
    pub release_types: Vec<String>,
    #[serde(default, deserialize_with = "de::flag")]
    pub is_compilation: bool,
    /// This login's own plays.
    #[serde(default, deserialize_with = "de::int")]
    pub play_count: Option<u64>,
    #[serde(default, deserialize_with = "de::list")]
    pub song: Vec<Song>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Artist {
    #[serde(deserialize_with = "de::id")]
    pub id: String,
    #[serde(default, deserialize_with = "de::words")]
    pub name: String,
    #[serde(default, deserialize_with = "de::text")]
    pub cover_art: Option<String>,
    #[serde(default, deserialize_with = "de::count")]
    pub album_count: u32,
    #[serde(default, deserialize_with = "de::text")]
    pub starred: Option<String>,
    #[serde(default, deserialize_with = "de::list")]
    pub album: Vec<Album>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Playlist {
    #[serde(deserialize_with = "de::id")]
    pub id: String,
    #[serde(default, deserialize_with = "de::words")]
    pub name: String,
    #[serde(default, deserialize_with = "de::text")]
    pub comment: Option<String>,
    #[serde(default, deserialize_with = "de::text")]
    pub owner: Option<String>,
    #[serde(default, deserialize_with = "de::flag")]
    pub public: bool,
    /// What the server says it holds: a full fetch with another number of songs isn't whole.
    #[serde(default, deserialize_with = "de::count")]
    pub song_count: u32,
    #[serde(default, deserialize_with = "de::count")]
    pub duration: u32,
    #[serde(default, deserialize_with = "de::text")]
    pub created: Option<String>,
    #[serde(default, deserialize_with = "de::text")]
    pub changed: Option<String>,
    #[serde(default, deserialize_with = "de::text")]
    pub cover_art: Option<String>,
    /// A smart playlist of one's own, or anyone else's of any kind.
    #[serde(default, deserialize_with = "de::flag")]
    pub readonly: bool,
    #[serde(default, deserialize_with = "de::list")]
    pub entry: Vec<Song>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Starred {
    #[serde(default, deserialize_with = "de::list")]
    pub song: Vec<Song>,
    #[serde(default, deserialize_with = "de::list")]
    pub album: Vec<Album>,
    #[serde(default, deserialize_with = "de::list")]
    pub artist: Vec<Artist>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    #[serde(default, deserialize_with = "de::list")]
    pub artist: Vec<Artist>,
    #[serde(default, deserialize_with = "de::list")]
    pub album: Vec<Album>,
    #[serde(default, deserialize_with = "de::list")]
    pub song: Vec<Song>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Extension {
    #[serde(default, deserialize_with = "de::words")]
    pub name: String,
    #[serde(default, deserialize_with = "de::list")]
    pub versions: Vec<serde_json::Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructuredLyrics {
    #[serde(default, deserialize_with = "de::text")]
    pub lang: Option<String>,
    #[serde(default, deserialize_with = "de::flag")]
    pub synced: bool,
    /// Milliseconds, from LRC's `[offset:]`.
    #[serde(default, deserialize_with = "de::count")]
    pub offset: i64,
    #[serde(default, deserialize_with = "de::list")]
    pub line: Vec<LyricLine>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricLine {
    /// Milliseconds; only in synced lyrics.
    #[serde(default, deserialize_with = "de::int")]
    pub start: Option<i64>,
    #[serde(default, deserialize_with = "de::words")]
    pub value: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlainLyrics {
    #[serde(default, deserialize_with = "de::text")]
    pub artist: Option<String>,
    #[serde(default, deserialize_with = "de::text")]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "de::text")]
    pub value: Option<String>,
}

/// One of the songs that sound like another, or on the way between two (OpenSubsonic's `sonicSimilarity`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SonicMatch {
    #[serde(default, deserialize_with = "de::object")]
    pub entry: Option<Song>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistInfo {
    #[serde(default, deserialize_with = "de::list")]
    pub similar_artist: Vec<Artist>,
}

/// Navidrome's addresses here are public, signed links to that one album's cover.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumInfo {
    #[serde(default, deserialize_with = "de::text")]
    pub medium_image_url: Option<String>,
    #[serde(default, deserialize_with = "de::text")]
    pub large_image_url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bookmark {
    #[serde(default, deserialize_with = "de::count")]
    pub position: u64,
    #[serde(default, deserialize_with = "de::text")]
    pub comment: Option<String>,
    #[serde(default, deserialize_with = "de::object")]
    pub entry: Option<Song>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    #[serde(default, deserialize_with = "de::words")]
    pub username: String,
    #[serde(default, deserialize_with = "de::flag")]
    pub admin_role: bool,
}

/// `last_scan` (Navidrome's) and `count` move when a scan changes the library.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanStatus {
    #[serde(default, deserialize_with = "de::flag")]
    pub scanning: bool,
    #[serde(default, deserialize_with = "de::int")]
    pub count: Option<u64>,
    #[serde(default, deserialize_with = "de::text")]
    pub last_scan: Option<String>,
}

/// A song someone is playing, `minutes_ago` since their app said so.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NowPlaying {
    #[serde(deserialize_with = "de::id")]
    pub id: String,
    #[serde(default, deserialize_with = "de::words")]
    pub title: String,
    #[serde(default, deserialize_with = "de::text")]
    pub album: Option<String>,
    #[serde(default, deserialize_with = "de::text")]
    pub artist: Option<String>,
    #[serde(default, deserialize_with = "de::text")]
    pub display_artist: Option<String>,
    #[serde(default, deserialize_with = "de::text")]
    pub album_id: Option<String>,
    #[serde(default, deserialize_with = "de::text")]
    pub artist_id: Option<String>,
    #[serde(default, deserialize_with = "de::text")]
    pub cover_art: Option<String>,
    #[serde(default, deserialize_with = "de::count")]
    pub duration: u32,
    #[serde(default, deserialize_with = "de::words")]
    pub username: String,
    #[serde(default, deserialize_with = "de::count")]
    pub minutes_ago: u32,
    #[serde(default, deserialize_with = "de::text")]
    pub player_name: Option<String>,
}
fn artist_line<'a>(display: &'a Option<String>, artist: &'a Option<String>) -> &'a str {
    display.as_deref().filter(|s| !s.trim().is_empty()).or(artist.as_deref()).unwrap_or_default()
}

impl Song {
    pub fn artist_line(&self) -> &str {
        artist_line(&self.display_artist, &self.artist)
    }
}

impl Album {
    pub fn artist_line(&self) -> &str {
        artist_line(&self.display_artist, &self.artist)
    }
}

impl Playlist {
    /// `user`'s own, or the server doesn't say whose.
    pub fn owned_by(&self, user: &str) -> bool {
        self.owner.as_deref().is_none_or(|owner| same_user(owner, user))
    }
}

impl NowPlaying {
    pub fn song(self) -> Song {
        Song {
            id: self.id,
            title: self.title,
            album: self.album,
            artist: self.artist,
            display_artist: self.display_artist,
            album_id: self.album_id,
            artist_id: self.artist_id,
            cover_art: self.cover_art,
            duration: self.duration,
            ..Song::default()
        }
    }
}

/// Everything a reply can hold; each request fills in one of these.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reply {
    #[serde(default, deserialize_with = "de::words")]
    pub status: String,
    #[serde(default, deserialize_with = "de::text")]
    pub version: Option<String>,
    /// The server's name, for the log only: ask what it can do, never what it's called.
    #[serde(default, rename = "type", deserialize_with = "de::text")]
    pub kind: Option<String>,
    #[serde(default, deserialize_with = "de::text")]
    pub server_version: Option<String>,
    #[serde(default, deserialize_with = "de::flag")]
    pub open_subsonic: bool,
    #[serde(default, deserialize_with = "de::object", skip_serializing_if = "Option::is_none")]
    pub error: Option<Refusal>,
    #[serde(default, deserialize_with = "de::list", skip_serializing_if = "Vec::is_empty")]
    pub open_subsonic_extensions: Vec<Extension>,
    #[serde(default, deserialize_with = "de::object", skip_serializing_if = "Option::is_none")]
    pub random_songs: Option<Songs>,
    #[serde(default, deserialize_with = "de::object", skip_serializing_if = "Option::is_none")]
    pub top_songs: Option<Songs>,
    #[serde(default, deserialize_with = "de::object", skip_serializing_if = "Option::is_none")]
    pub playlists: Option<Playlists>,
    #[serde(default, deserialize_with = "de::object", skip_serializing_if = "Option::is_none")]
    pub playlist: Option<Playlist>,
    #[serde(default, deserialize_with = "de::object", skip_serializing_if = "Option::is_none")]
    pub album_list2: Option<Albums>,
    #[serde(default, deserialize_with = "de::object", skip_serializing_if = "Option::is_none")]
    pub album: Option<Album>,
    #[serde(default, deserialize_with = "de::object", skip_serializing_if = "Option::is_none")]
    pub album_info: Option<AlbumInfo>,
    #[serde(default, deserialize_with = "de::object", skip_serializing_if = "Option::is_none")]
    pub artists: Option<Artists>,
    #[serde(default, deserialize_with = "de::object", skip_serializing_if = "Option::is_none")]
    pub artist: Option<Artist>,
    #[serde(default, deserialize_with = "de::object", skip_serializing_if = "Option::is_none")]
    pub starred2: Option<Starred>,
    #[serde(default, deserialize_with = "de::object", skip_serializing_if = "Option::is_none")]
    pub search_result3: Option<SearchResult>,
    #[serde(default, deserialize_with = "de::object", skip_serializing_if = "Option::is_none")]
    pub song: Option<Song>,
    #[serde(default, deserialize_with = "de::object", skip_serializing_if = "Option::is_none")]
    pub lyrics_list: Option<LyricsList>,
    #[serde(default, deserialize_with = "de::object", skip_serializing_if = "Option::is_none")]
    pub lyrics: Option<PlainLyrics>,
    #[serde(default, deserialize_with = "de::object", skip_serializing_if = "Option::is_none")]
    pub bookmarks: Option<Bookmarks>,
    #[serde(default, deserialize_with = "de::object", skip_serializing_if = "Option::is_none")]
    pub user: Option<User>,
    #[serde(default, deserialize_with = "de::object", skip_serializing_if = "Option::is_none")]
    pub scan_status: Option<ScanStatus>,
    #[serde(default, deserialize_with = "de::object", skip_serializing_if = "Option::is_none")]
    pub now_playing: Option<NowPlayingList>,
    #[serde(default, deserialize_with = "de::list", skip_serializing_if = "Vec::is_empty")]
    pub sonic_match: Vec<SonicMatch>,
    #[serde(default, deserialize_with = "de::object", skip_serializing_if = "Option::is_none")]
    pub artist_info2: Option<ArtistInfo>,
}

macro_rules! wrappers {
    ($($name:ident { $field:ident: $of:ty })*) => {$(
        #[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub struct $name {
            #[serde(default, deserialize_with = "de::list")]
            pub $field: Vec<$of>,
        }
    )*};
}

wrappers! {
    Songs { song: Song }
    Playlists { playlist: Playlist }
    Albums { album: Album }
    ArtistIndex { artist: Artist }
    LyricsList { structured_lyrics: StructuredLyrics }
    Bookmarks { bookmark: Bookmark }
    NowPlayingList { entry: NowPlaying }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Artists {
    #[serde(default, deserialize_with = "de::list")]
    pub index: Vec<ArtistIndex>,
    /// Words not to sort by, with spaces between.
    #[serde(default, deserialize_with = "de::text")]
    pub ignored_articles: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Refusal {
    #[serde(default, deserialize_with = "de::count")]
    pub code: i64,
    #[serde(default, deserialize_with = "de::text")]
    pub message: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    #[serde(rename = "subsonic-response")]
    response: Reply,
}

impl Reply {
    /// Reads a reply's body. Anything but a whole reply saying "ok" is an error; only what this returns may be kept.
    pub fn read(body: &[u8]) -> Result<Reply, Error> {
        let Ok(Envelope { response }) = serde_json::from_slice(body) else {
            let page =
                body.iter().find(|b| !b.is_ascii_whitespace() && !matches!(b, 0xEF | 0xBB | 0xBF)) == Some(&b'<');
            return Err(Error::of(if page { Why::WebPage } else { Why::Garbled }));
        };
        if response.status == "ok" {
            return Ok(response);
        }
        // Neither yes nor no isn't a refusal, which would throw a waiting play away.
        if response.status != "failed" && response.error.is_none() {
            return Err(Error::of(Why::Garbled));
        }
        let refusal = response.error.unwrap_or_default();
        Err(Error::Refused { code: refusal.code, message: refusal.message.unwrap_or_else(|| "Server error".into()) })
    }

    /// Something worked out here, to be kept as a reply would be.
    pub fn write(mut self) -> Vec<u8> {
        self.status = "ok".into();
        serde_json::to_vec(&Envelope { response: self }).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(body: &str) -> Result<Reply, Error> {
        Reply::read(format!(r#"{{"subsonic-response":{{{body}}}}}"#).as_bytes())
    }

    #[test]
    fn missing_null_and_unknown_fields_are_defaults() {
        let r = read(
            r#""status":"ok","version":"1.16.1","brandNew":{"a":[1]},"playlist":{"id":"p","name":null,"songCount":null,
            "public":null,"readonly":true,"owner":" Luke","entry":[
              {"id":"1","title":"T","duration":null,"artists":null,"replayGain":{},"surprise":[]},
              {"id":2,"title":1999,"size":"123","year":"2004","duration":61.7,"starred":{},"isDir":false}]}"#,
        )
        .expect("reads");
        let p = r.playlist.expect("playlist");
        assert_eq!((p.name.as_str(), p.song_count, p.public, p.readonly), ("", 0, false, true));
        assert!(p.cover_art.is_none() && p.owned_by("LUKE") && !p.owned_by("lukas"));
        assert_eq!(p.entry[0].replay_gain, Some(ReplayGain::default()));
        let odd = &p.entry[1];
        assert_eq!((odd.id.as_str(), odd.title.as_str(), odd.size, odd.year), ("2", "1999", 123, Some(2004)));
        assert_eq!((odd.duration, &odd.starred), (61, &None));
    }

    #[test]
    fn a_row_without_an_id_fails_the_reply_rather_than_shortening_it() {
        for entry in [r#"{"title":"no id"}"#, r#"{"id":null}"#, r#"{"id":""}"#, "null", "7"] {
            let e = read(&format!(r#""status":"ok","playlist":{{"id":"p","entry":[{{"id":"1"}},{entry}]}}"#));
            assert_eq!(e, Err(Error::of(Why::Garbled)), "{entry}");
        }
    }

    #[test]
    fn empty_lists_come_in_many_shapes() {
        for playlists in ["{}", r#"{"playlist":null}"#, r#"{"playlist":[]}"#, r#"{"playlist":""}"#] {
            let r = read(&format!(r#""status":"ok","playlists":{playlists}"#)).expect(playlists);
            assert_eq!(r.playlists, Some(Playlists::default()), "{playlists}");
        }
        for none in ["", r#","playlists":null"#, r#","playlists":"""#] {
            assert_eq!(read(&format!(r#""status":"ok"{none}"#)).expect(none).playlists, None, "{none}");
        }
        // One on its own, not in a list.
        let r = read(r#""status":"ok","playlists":{"playlist":{"id":"p"}}"#).expect("reads");
        assert_eq!(r.playlists.expect("playlists").playlist.len(), 1);
    }

    #[test]
    fn the_servers_refusals() {
        let not_found =
            read(r#""status":"failed","error":{"code":70,"message":"data not found"}"#).expect_err("refused");
        assert!(not_found.not_found());
        assert_eq!(not_found.to_string(), "data not found");
        let bare = read(r#""status":"failed""#).expect_err("refused");
        assert_eq!(bare, Error::Refused { code: 0, message: "Server error".into() });
    }

    #[test]
    fn what_isnt_a_reply() {
        for page in ["<!DOCTYPE html><html>", "\u{feff} \n<html></html>"] {
            assert_eq!(Reply::read(page.as_bytes()), Err(Error::of(Why::WebPage)));
        }
        // Cut short, though it says it's ok: never to be kept.
        for body in ["", "{}", "nope", r#"{"subsonic-response":{"status":"ok","playlists":{"playlist":[{"id":"1""#] {
            assert_eq!(Reply::read(body.as_bytes()), Err(Error::of(Why::Garbled)), "{body}");
        }
    }

    #[test]
    fn artist_lines() {
        let song = |display: Option<&str>, artist: Option<&str>| Song {
            display_artist: display.map(Into::into),
            artist: artist.map(Into::into),
            ..Song::default()
        };
        assert_eq!(song(Some("A & B"), Some("A")).artist_line(), "A & B");
        assert_eq!(song(Some(" "), Some("A")).artist_line(), "A");
        assert_eq!(song(None, None).artist_line(), "");
    }

    #[test]
    fn something_worked_out_here_reads_back() {
        let songs = vec![Song { id: "1".into(), title: "Å".into(), locked: true, ..Song::default() }];
        let kept = Reply {
            playlist: Some(Playlist { id: "hot".into(), entry: songs, ..Playlist::default() }),
            ..Reply::default()
        };
        let back = Reply::read(&kept.write()).expect("reads").playlist.expect("playlist");
        assert_eq!((back.entry[0].title.as_str(), back.entry[0].locked), ("Å", false));
    }

    #[test]
    fn lyrics_bookmarks_and_the_rest() {
        let r = read(
            r#""status":"ok","openSubsonic":true,"type":"navidrome","serverVersion":"0.66.0",
            "openSubsonicExtensions":[{"name":"transcodeOffset","versions":[1]},{"name":"formPost","versions":null}],
            "lyricsList":{"structuredLyrics":[{"lang":"eng","synced":true,"offset":-100,"line":[{"start":0,"value":"a"},{"value":"b"}]}]},
            "bookmarks":{"bookmark":[{"position":0,"comment":"c","entry":{"id":"s"}}]},
            "scanStatus":{"scanning":false,"count":200,"lastScan":"2026-12-24T10:00:00Z"},
            "nowPlaying":{"entry":[{"id":"s","username":"b","minutesAgo":2,"playerName":"Seidr"}]},
            "albumInfo":{"largeImageUrl":"http://x/y"},"user":{"username":"Luke","adminRole":true}"#,
        )
        .expect("reads");
        let lyrics = &r.lyrics_list.expect("lyrics").structured_lyrics[0];
        assert_eq!((lyrics.offset, lyrics.line[0].start, lyrics.line[1].start), (-100, Some(0), None));
        assert_eq!(r.open_subsonic_extensions[0].name, "transcodeOffset");
        assert_eq!(r.scan_status.expect("scan").count, Some(200));
        assert_eq!(r.now_playing.expect("now").entry[0].clone().song().id, "s");
        assert!(r.user.expect("user").admin_role);
    }
}
