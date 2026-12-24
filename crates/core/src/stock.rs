//! The built-in playlists' names. What goes in them is worked out elsewhere.

/// They aren't on the server: Loved is the starred songs, the others come from this login's own plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stock {
    Loved,
    /// The most played, ever.
    Anthems,
    /// The most played lately.
    Hot,
    /// Played a lot once, but not for a long while.
    Rediscover,
}

impl Stock {
    pub const ALL: [Stock; 4] = [Stock::Loved, Stock::Anthems, Stock::Hot, Stock::Rediscover];
    /// The ones worked out from plays.
    pub const PLAYED: [Stock; 3] = [Stock::Anthems, Stock::Hot, Stock::Rediscover];

    /// Its name wherever something's kept about it (stars, last played), on every platform: it never changes, and no real
    /// playlist's id looks like it.
    pub fn key(self) -> &'static str {
        match self {
            Stock::Loved => "loved",
            Stock::Anthems => "anthems",
            Stock::Hot => "hot",
            Stock::Rediscover => "rediscover",
        }
    }

    pub fn of(key: &str) -> Option<Stock> {
        Stock::ALL.into_iter().find(|s| s.key() == key)
    }

    /// Its download source.
    pub fn source_id(self) -> &'static str {
        match self {
            Stock::Loved => "starred:starred",
            Stock::Anthems => "stock:anthems",
            Stock::Hot => "stock:hot",
            Stock::Rediscover => "stock:rediscover",
        }
    }
}
