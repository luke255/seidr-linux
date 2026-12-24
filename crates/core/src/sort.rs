//! The orders of lists of playlists, albums, artists and songs, and how each is kept. Ties fall through artist, then album,
//! then track. How two names compare is the language's business, so whoever sorts says.

use std::cmp::{Ordering, Reverse};
use std::collections::HashMap;

use jiff::Timestamp;

use crate::server::model::{Album, Artist, Playlist, Song};
use crate::stock::Stock;

/// `seidr_i18n::compare_names`.
pub type Names = fn(&str, &str) -> Ordering;

/// Playlists, the same on Home and in Library.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaylistSort {
    /// Last played first; never-played ones after, A to Z.
    #[default]
    Recent,
    Name,
    /// Last changed on the server.
    Updated,
    /// The server's own order.
    Custom,
}

/// A playlist in a list of them: the server's, or a built-in one.
#[derive(Clone, Debug, PartialEq)]
pub enum Listed {
    Server(Box<Playlist>),
    BuiltIn(Stock),
}

impl Listed {
    /// Unique among both kinds.
    pub fn key(&self) -> &str {
        match self {
            Listed::Server(p) => &p.id,
            Listed::BuiltIn(s) => s.key(),
        }
    }
}

impl PlaylistSort {
    pub const ALL: [Self; 4] = [Self::Recent, Self::Name, Self::Updated, Self::Custom];

    pub fn key(self) -> &'static str {
        match self {
            Self::Recent => "recent",
            Self::Name => "name",
            Self::Updated => "updated",
            Self::Custom => "custom",
        }
    }

    pub fn of(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.key() == key)
    }

    /// With the built-in `stock` put in: first by name or the server's order, else by when each was last played or changed.
    /// `loved` (ISO) is when Loved last did; the others change with every play, so by that they come first.
    pub fn sort(
        self,
        playlists: &[Playlist],
        played: &HashMap<String, i64>,
        stock: &[Stock],
        loved: Option<&str>,
        names: Names,
    ) -> Vec<Listed> {
        let last = |id: &str| played.get(id).copied().unwrap_or(0);
        let when = |p: &Playlist| match self {
            Self::Recent => last(&p.id),
            Self::Updated => millis(p.changed.as_deref()),
            Self::Name | Self::Custom => 0,
        };
        let mut sorted: Vec<&Playlist> = playlists.iter().collect();
        if self != Self::Custom {
            sorted.sort_by(|a, b| when(b).cmp(&when(a)).then_with(|| names(&a.name, &b.name)));
        }
        let built = Stock::ALL.into_iter().filter(|s| stock.contains(s)).map(Listed::BuiltIn);
        let mut all: Vec<Listed> =
            built.chain(sorted.into_iter().cloned().map(|p| Listed::Server(Box::new(p)))).collect();
        let loved = millis(loved);
        // Stable, so the built-in ones come before any level with them, and the rest keep their order.
        all.sort_by_key(|l| {
            Reverse(match (l, self) {
                (Listed::Server(p), _) => when(p),
                (Listed::BuiltIn(Stock::Loved), Self::Recent) => loved.max(last(Stock::Loved.key())),
                (Listed::BuiltIn(s), Self::Recent) => last(s.key()),
                (Listed::BuiltIn(Stock::Loved), Self::Updated) => loved,
                (Listed::BuiltIn(_), Self::Updated) => i64::MAX,
                (Listed::BuiltIn(_), Self::Name | Self::Custom) => 0,
            })
        });
        all
    }
}

fn millis(iso: Option<&str>) -> i64 {
    iso.and_then(|t| t.parse::<Timestamp>().ok()).map_or(0, |t| t.as_millisecond())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlbumSort {
    #[default]
    Name,
    Artist,
    Added,
    Year,
    Plays,
}

impl AlbumSort {
    pub const ALL: [Self; 5] = [Self::Name, Self::Artist, Self::Added, Self::Year, Self::Plays];

    pub fn key(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Artist => "artist",
            Self::Added => "added",
            Self::Year => "year",
            Self::Plays => "plays",
        }
    }

    pub fn of(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.key() == key)
    }

    pub fn sort(self, albums: &mut [Album], names: Names) {
        let artist = |a: &Album, b: &Album| names(a.artist_line(), b.artist_line());
        let name = |a: &Album, b: &Album| names(&a.name, &b.name);
        albums.sort_by(|a, b| {
            let first = match self {
                Self::Name => name(a, b),
                Self::Artist => Ordering::Equal,
                Self::Added => b.created.as_deref().unwrap_or("").cmp(a.created.as_deref().unwrap_or("")),
                Self::Year => b.year.unwrap_or(0).cmp(&a.year.unwrap_or(0)),
                Self::Plays => b.play_count.unwrap_or(0).cmp(&a.play_count.unwrap_or(0)),
            };
            first.then_with(|| artist(a, b)).then_with(|| name(a, b))
        });
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ArtistSort {
    #[default]
    Name,
    Albums,
    Plays,
}

impl ArtistSort {
    pub const ALL: [Self; 3] = [Self::Name, Self::Albums, Self::Plays];

    pub fn key(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Albums => "albums",
            Self::Plays => "plays",
        }
    }

    pub fn of(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.key() == key)
    }

    /// `plays` is from [`artist_plays`]; only `Plays` looks at it.
    pub fn sort(self, artists: &mut [Artist], plays: &HashMap<String, u64>, names: Names) {
        let count = |a: &Artist| match self {
            Self::Name => 0,
            Self::Albums => u64::from(a.album_count),
            Self::Plays => plays.get(&a.id).copied().unwrap_or(0),
        };
        artists.sort_by(|a, b| count(b).cmp(&count(a)).then_with(|| names(&a.name, &b.name)));
    }
}

/// Each album artist's plays: the server counts them by album.
pub fn artist_plays(albums: &[Album]) -> HashMap<String, u64> {
    let mut plays = HashMap::new();
    for a in albums {
        if let Some(artist) = &a.artist_id {
            *plays.entry(artist.clone()).or_default() += a.play_count.unwrap_or(0);
        }
    }
    plays
}

/// A playlist's songs, only to look at: the server's order never changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SongSort {
    #[default]
    Custom,
    Title,
    Artist,
    Album,
    Year,
    Plays,
}

impl SongSort {
    pub const ALL: [Self; 6] = [Self::Custom, Self::Title, Self::Artist, Self::Album, Self::Year, Self::Plays];

    pub fn key(self) -> &'static str {
        match self {
            Self::Custom => "custom",
            Self::Title => "title",
            Self::Artist => "artist",
            Self::Album => "album",
            Self::Year => "year",
            Self::Plays => "plays",
        }
    }

    pub fn of(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.key() == key)
    }
}

/// A [`SongSort`] and which way it goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SongOrder {
    pub sort: SongSort,
    pub descending: bool,
}

impl SongOrder {
    /// For a playlist with none chosen, unless Settings says another.
    pub const FIRST: Self = Self { sort: SongSort::Artist, descending: false };
    /// As the playlist is.
    pub const CUSTOM: Self = Self { sort: SongSort::Custom, descending: false };

    /// Its first way: most played first, all others upwards.
    pub fn new(sort: SongSort) -> Self {
        Self { sort, descending: sort == SongSort::Plays }
    }

    /// `title:asc`.
    pub fn key(self) -> String {
        format!("{}:{}", self.sort.key(), if self.descending { "desc" } else { "asc" })
    }

    /// A bare key is from before orders had a way, when year and plays went downwards.
    pub fn of(key: &str) -> Option<Self> {
        let sort = SongSort::of(key.split(':').next().unwrap_or(key))?;
        let descending = match key {
            k if k.ends_with(":desc") => true,
            k if k.ends_with(":asc") => false,
            _ => matches!(sort, SongSort::Year | SongSort::Plays),
        };
        Some(Self { sort, descending })
    }

    /// Choosing `next`: the other way round if it's this one already.
    pub fn pick(self, next: SongSort) -> Self {
        if next == self.sort { Self { descending: !self.descending, ..self } } else { Self::new(next) }
    }

    /// The songs' places in the playlist, in this order. Only the field itself turns round: ties always go forwards.
    pub fn sort(self, songs: &[Song], names: Names) -> Vec<usize> {
        let mut places: Vec<usize> = (0..songs.len()).collect();
        if self.sort == SongSort::Custom {
            if self.descending {
                places.reverse();
            }
            return places;
        }
        let artist = |a: &Song, b: &Song| names(a.artist_line(), b.artist_line());
        let album = |a: &Song, b: &Song| names(a.album.as_deref().unwrap_or(""), b.album.as_deref().unwrap_or(""));
        let within = |s: &Song| (s.disc_number.unwrap_or(0), s.track.unwrap_or(0));
        places.sort_by(|&a, &b| {
            let (a, b) = (&songs[a], &songs[b]);
            let first = match self.sort {
                SongSort::Custom => Ordering::Equal,
                SongSort::Title => names(&a.title, &b.title),
                SongSort::Artist => artist(a, b),
                SongSort::Album => album(a, b),
                SongSort::Year => a.year.unwrap_or(0).cmp(&b.year.unwrap_or(0)),
                SongSort::Plays => a.play_count.unwrap_or(0).cmp(&b.play_count.unwrap_or(0)),
            };
            let first = if self.descending { first.reverse() } else { first };
            first.then_with(|| artist(a, b)).then_with(|| album(a, b)).then_with(|| within(a).cmp(&within(b)))
        });
        places
    }
}

/// Up to the five most played of `songs` for a shared picture, best first: none if fewer than three have been played.
/// `shows` leaves out what a kid may not see the title of.
pub fn most_played(songs: &[Song], shows: impl Fn(&str) -> bool) -> Vec<&Song> {
    let mut seen = std::collections::HashSet::new();
    let mut top: Vec<&Song> = songs
        .iter()
        .filter(|s| s.play_count.unwrap_or(0) > 0 && !s.title.trim().is_empty() && shows(&s.id) && seen.insert(&s.id))
        .collect();
    top.sort_by_key(|s| Reverse(s.play_count));
    top.truncate(5);
    if top.len() < 3 { vec![] } else { top }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(a: &str, b: &str) -> Ordering {
        a.to_lowercase().cmp(&b.to_lowercase())
    }

    fn playlist(id: &str, name: &str, changed: &str) -> Playlist {
        Playlist { id: id.into(), name: name.into(), changed: Some(changed.into()), ..Playlist::default() }
    }

    fn playlists() -> Vec<Playlist> {
        vec![
            playlist("old", "Zed", "2026-01-01T00:00:00Z"),
            playlist("new", "alpha", "2026-06-01T00:00:00Z"),
            playlist("mid", "Mid", "2024-01-01T00:00:00Z"),
        ]
    }

    fn keys(sort: PlaylistSort, played: &[(&str, &str)], stock: &[Stock], loved: Option<&str>) -> String {
        let played = played.iter().map(|(id, at)| ((*id).to_owned(), millis(Some(at)))).collect();
        let all = sort.sort(&playlists(), &played, stock, loved, names);
        all.iter().map(Listed::key).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn recent_is_last_played_then_the_rest_by_name() {
        assert_eq!(keys(PlaylistSort::Recent, &[("old", "2026-11-01T00:00:00Z")], &[], None), "old new mid");
        assert_eq!(keys(PlaylistSort::Recent, &[], &[], None), "new mid old");
    }

    #[test]
    fn loved_goes_where_its_newest_play_or_love_puts_it() {
        let (last, loved) = (Some("2025-01-01T00:00:00Z"), [Stock::Loved]);
        let played = [("new", "2026-06-01T00:00:00Z"), ("mid", "2024-01-01T00:00:00Z")];
        assert_eq!(keys(PlaylistSort::Recent, &played, &loved, last), "new loved mid old");
        assert_eq!(keys(PlaylistSort::Updated, &[], &loved, last), "new old loved mid");
    }

    #[test]
    fn built_in_ones_head_name_and_custom_in_their_own_order() {
        let some = [Stock::Hot, Stock::Loved, Stock::Anthems];
        assert_eq!(keys(PlaylistSort::Name, &[], &some, None), "loved anthems hot new mid old");
        assert_eq!(keys(PlaylistSort::Custom, &[], &[Stock::Loved], None), "loved old new mid");
    }

    #[test]
    fn those_made_from_plays_go_by_their_own_last_play() {
        let played =
            [("hot", "2026-07-01T00:00:00Z"), ("new", "2026-06-01T00:00:00Z"), ("mid", "2024-01-01T00:00:00Z")];
        let some = [Stock::Loved, Stock::Anthems, Stock::Hot];
        let last = Some("2025-01-01T00:00:00Z");
        assert_eq!(keys(PlaylistSort::Recent, &played, &some, last), "hot new loved mid anthems old");
        assert_eq!(keys(PlaylistSort::Updated, &[], &[Stock::Hot], None), "hot new old mid");
    }

    #[test]
    fn album_ties_go_by_artist_then_album() {
        let album = |id: &str, name: &str, artist: &str, plays| Album {
            id: id.into(),
            name: name.into(),
            artist: Some(artist.into()),
            year: Some(2001),
            play_count: plays,
            ..Album::default()
        };
        let mut albums = [
            album("b2", "Second", "Beta", Some(5)),
            album("a1", "Only", "alpha", Some(5)),
            album("b1", "First", "Beta", None),
        ];
        for (sort, expected) in [
            (AlbumSort::Year, ["a1", "b1", "b2"]),
            (AlbumSort::Plays, ["a1", "b2", "b1"]),
            (AlbumSort::Artist, ["a1", "b1", "b2"]),
            (AlbumSort::Name, ["b1", "a1", "b2"]),
        ] {
            sort.sort(&mut albums, names);
            assert_eq!(albums.each_ref().map(|a| a.id.as_str()), expected, "{sort:?}");
        }
    }

    #[test]
    fn an_artists_plays_are_their_albums() {
        let album =
            |artist: &str, plays| Album { artist_id: Some(artist.into()), play_count: Some(plays), ..Album::default() };
        let plays = artist_plays(&[album("y", 2), album("y", 2), album("x", 3)]);
        let artist = |id: &str| Artist { id: id.into(), name: id.into(), ..Artist::default() };
        let mut artists = [artist("x"), artist("y")];
        ArtistSort::Plays.sort(&mut artists, &plays, names);
        assert_eq!(artists.each_ref().map(|a| a.id.as_str()), ["y", "x"]);
    }

    fn songs() -> Vec<Song> {
        let song = |id: &str, title: &str, artist: &str, album: &str, track, year, plays| Song {
            id: id.into(),
            title: title.into(),
            artist: Some(artist.into()),
            album: Some(album.into()),
            track: Some(track),
            year: Some(year),
            play_count: plays,
            ..Song::default()
        };
        vec![
            song("a", "Zebra", "beta", "Two", 2, 1999, Some(3)),
            song("b", "apple", "Alpha", "One", 1, 2005, Some(9)),
            song("c", "Mango", "beta", "Two", 1, 1999, None),
            song("a", "Zebra", "beta", "Two", 2, 1999, Some(3)),
        ]
    }

    #[test]
    fn songs_in_every_order_both_ways() {
        for (key, expected) in [
            ("custom:asc", [0, 1, 2, 3]),
            ("custom:desc", [3, 2, 1, 0]),
            ("title:asc", [1, 2, 0, 3]),
            ("title:desc", [0, 3, 2, 1]),
            ("artist:asc", [1, 2, 0, 3]),
            // Within an album the tracks stay in order: only the artist turns round.
            ("artist:desc", [2, 0, 3, 1]),
            ("year:asc", [2, 0, 3, 1]),
            ("year:desc", [1, 2, 0, 3]),
            ("plays:desc", [1, 0, 3, 2]),
            ("plays:asc", [2, 0, 3, 1]),
        ] {
            assert_eq!(SongOrder::of(key).expect(key).sort(&songs(), names), expected, "{key}");
        }
    }

    #[test]
    fn choosing_the_same_order_turns_it_round() {
        let title = SongOrder::new(SongSort::Title);
        assert!(!title.descending && title.pick(SongSort::Title).descending);
        assert_eq!(title.pick(SongSort::Title).pick(SongSort::Title), title);
        assert_eq!(title.pick(SongSort::Title).pick(SongSort::Album), SongOrder::new(SongSort::Album));
        assert!(title.pick(SongSort::Plays).descending);
        assert!(!title.pick(SongSort::Plays).pick(SongSort::Plays).descending);
    }

    #[test]
    fn orders_read_back_from_what_is_kept() {
        for sort in SongSort::ALL {
            for descending in [false, true] {
                let order = SongOrder { sort, descending };
                assert_eq!(SongOrder::of(&order.key()), Some(order));
            }
        }
        for (old, now) in [("year", "year:desc"), ("plays", "plays:desc"), ("title", "title:asc")] {
            assert_eq!(SongOrder::of(old).map(SongOrder::key).as_deref(), Some(now));
        }
        assert_eq!(SongOrder::of("shuffle"), None);
        assert!(PlaylistSort::ALL.iter().all(|s| PlaylistSort::of(s.key()) == Some(*s)));
        assert!(AlbumSort::ALL.iter().all(|s| AlbumSort::of(s.key()) == Some(*s)));
        assert!(ArtistSort::ALL.iter().all(|s| ArtistSort::of(s.key()) == Some(*s)));
    }

    #[test]
    fn the_most_played_for_a_picture() {
        let mut list = songs();
        assert!(most_played(&list, |_| true).is_empty(), "two songs aren't a list");
        list[2].play_count = Some(3);
        let ids = |shows: fn(&str) -> bool| most_played(&list, shows).iter().map(|s| s.id.clone()).collect::<String>();
        assert_eq!(ids(|_| true), "bac");
        assert_eq!(ids(|id| id != "b"), "");
    }
}
