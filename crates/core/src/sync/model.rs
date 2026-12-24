use std::fmt;

/// What a source is. Kept in the database as text, so one from a newer Seiðr reads as [`SourceType::Unknown`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SourceType {
    Playlist,
    Album,
    /// Loved songs. There's only one, so its id is fixed: [`STARRED_ID`].
    Starred,
    /// A built-in playlist worked out from plays; its server id is its key (`hot`).
    Stock,
    /// Never synced, and what it claims stays claimed.
    Unknown(String),
}

pub const STARRED_ID: &str = "starred:starred";

impl SourceType {
    pub fn as_str(&self) -> &str {
        match self {
            SourceType::Playlist => "playlist",
            SourceType::Album => "album",
            SourceType::Starred => "starred",
            SourceType::Stock => "stock",
            SourceType::Unknown(s) => s,
        }
    }

    pub fn of(s: &str) -> SourceType {
        match s {
            "playlist" => SourceType::Playlist,
            "album" => SourceType::Album,
            "starred" => SourceType::Starred,
            "stock" => SourceType::Stock,
            other => SourceType::Unknown(other.into()),
        }
    }

    pub fn source_id(&self, server_id: &str) -> String {
        format!("{}:{server_id}", self.as_str())
    }
}

/// Something one person switched Download on for. Whose it is, and on which server, is the store's to know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub id: String,
    pub kind: SourceType,
    pub server_id: String,
    pub name: String,
    /// The playlist's own timestamp at the last whole fetch; None for the rest.
    pub changed: Option<String>,
    pub enabled: bool,
    /// When that was (epoch milliseconds), or 0.
    pub last_full_fetch: i64,
    pub cover_art: Option<String>,
}

impl Source {
    pub fn new(kind: SourceType, server_id: &str, name: &str) -> Source {
        Source {
            id: kind.source_id(server_id),
            kind,
            server_id: server_id.into(),
            name: name.into(),
            changed: None,
            enabled: true,
            last_full_fetch: 0,
            cover_art: None,
        }
    }
}

/// A song as the server has it. Decisions use the id, size and suffix; the rest is for the Downloads page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerTrack {
    pub id: String,
    /// 0 when the server doesn't say.
    pub size: i64,
    pub suffix: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_id: Option<String>,
    pub artist_id: Option<String>,
    pub cover_art: Option<String>,
    pub duration: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DownloadState {
    Queued,
    Downloading,
    Done,
    Failed,
}

impl DownloadState {
    pub fn as_str(self) -> &'static str {
        match self {
            DownloadState::Queued => "queued",
            DownloadState::Downloading => "downloading",
            DownloadState::Done => "done",
            DownloadState::Failed => "failed",
        }
    }

    pub fn of(s: &str) -> Option<DownloadState> {
        [Self::Queued, Self::Downloading, Self::Done, Self::Failed].into_iter().find(|d| d.as_str() == s)
    }
}

/// A song's file here, or on its way: one per server, however many people want it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Download {
    pub state: DownloadState,
    /// Once it's done; while it's being downloaded again, where the version before is.
    pub path: Option<String>,
    pub bytes_done: i64,
    pub error: Option<String>,
    pub updated_at: i64,
    /// As the server had it when this was queued: the size and suffix are what the file must turn out to be.
    pub track: ServerTrack,
}

impl Download {
    pub fn queued(track: &ServerTrack, now: i64) -> Download {
        let track = track.clone();
        Download { state: DownloadState::Queued, path: None, bytes_done: 0, error: None, updated_at: now, track }
    }
}

/// A playlist in the cheap listing of them all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistInfo {
    pub id: String,
    pub changed: Option<String>,
    pub song_count: usize,
    pub cover_art: Option<String>,
}

/// A whole playlist: its songs, and how many the server says there are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistFetch {
    pub name: String,
    pub changed: Option<String>,
    pub song_count: usize,
    pub tracks: Vec<ServerTrack>,
}

/// A whole album, the same way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlbumFetch {
    pub song_count: usize,
    pub tracks: Vec<ServerTrack>,
}

/// Why something couldn't be fetched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchError {
    /// The server itself says there's no such thing: Subsonic's code 70, **and nothing else** (not HTTP 404).
    NotFound,
    /// Anything else, for the report. It never changes a claim.
    Failed(String),
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FetchError::NotFound => f.write_str("not found"),
            FetchError::Failed(why) => f.write_str(why),
        }
    }
}

/// The database failed. The pass stops there, before deleting anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreError(pub String);

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StoreError {}
