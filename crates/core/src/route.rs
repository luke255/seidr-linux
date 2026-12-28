//! Every page the app can open, and its name in actions, menus, notifications and links between pages: `album:123`.

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tab {
    Home,
    Search,
    Library,
}

impl Tab {
    pub const ALL: [Self; 3] = [Self::Home, Self::Search, Self::Library];

    pub fn name(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Search => "search",
            Self::Library => "library",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tab| tab.name() == name)
    }
}

/// A page that opens on top of a tab's first one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Route {
    Album(String),
    Artist(String),
    Playlist(String),
    /// A built-in playlist, by its key.
    Stock(String),
    /// Earlier versions of a playlist.
    PlaylistHistory(String),
    /// A smart playlist's rules.
    SmartRules(String),
    /// A new smart playlist, starting with this name.
    NewSmart(String),
    DeletedPlaylists,
    Downloads,
    /// The folder with every Wrapped! of theirs.
    Wrapped,
}

impl Route {
    /// `None` for anything that isn't a page: it may come from outside the app.
    pub fn parse(text: &str) -> Option<Self> {
        let (kind, id) = text.split_once(':').unwrap_or((text, ""));
        let id = id.to_owned();
        Some(match kind {
            "new-smart" => Self::NewSmart(id),
            "downloads" if id.is_empty() => Self::Downloads,
            "wrapped" if id.is_empty() => Self::Wrapped,
            "deleted" if id.is_empty() => Self::DeletedPlaylists,
            _ if id.is_empty() => return None,
            "album" => Self::Album(id),
            "artist" => Self::Artist(id),
            "playlist" => Self::Playlist(id),
            "stock" => Self::Stock(id),
            "history" => Self::PlaylistHistory(id),
            "smart" => Self::SmartRules(id),
            _ => return None,
        })
    }
}

impl fmt::Display for Route {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Album(id) => write!(f, "album:{id}"),
            Self::Artist(id) => write!(f, "artist:{id}"),
            Self::Playlist(id) => write!(f, "playlist:{id}"),
            Self::Stock(key) => write!(f, "stock:{key}"),
            Self::PlaylistHistory(id) => write!(f, "history:{id}"),
            Self::SmartRules(id) => write!(f, "smart:{id}"),
            Self::NewSmart(name) => write!(f, "new-smart:{name}"),
            Self::DeletedPlaylists => f.write_str("deleted"),
            Self::Downloads => f.write_str("downloads"),
            Self::Wrapped => f.write_str("wrapped"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_reads_back_from_its_name() {
        for text in [
            "album:a:b",
            "artist:2",
            "playlist:x y",
            "stock:hot",
            "history:1",
            "smart:1",
            "new-smart:",
            "new-smart:Rock: live",
            "deleted",
            "downloads",
            "wrapped",
        ] {
            assert_eq!(Route::parse(text).map(|r| r.to_string()).as_deref(), Some(text));
        }
    }

    #[test]
    fn anything_else_is_no_page() {
        for text in ["", "album", "album:", "settings", "downloads:1", "nothing:1"] {
            assert_eq!(Route::parse(text), None, "{text}");
        }
    }

    #[test]
    fn tabs_have_names() {
        for tab in Tab::ALL {
            assert_eq!(Tab::parse(tab.name()), Some(tab));
        }
        assert_eq!(Tab::parse("album"), None);
    }
}
