//! The speaker holds only a short window of Seiðr's queue: the current song and the next [`AHEAD`], so it can preload. A
//! whole playlist wouldn't fit in a message, and the queue stays Seiðr's.

pub const AHEAD: usize = 2;

/// The keys that should follow `index`: the next `n`, going round under repeat-all, but never back to `index` itself.
pub fn upcoming<'k>(keys: &[&'k str], index: usize, repeat_all: bool, n: usize) -> Vec<&'k str> {
    let Some(after) = keys.get(index.saturating_add(1)..).filter(|_| index < keys.len()) else { return Vec::new() };
    let round = keys.iter().take(if repeat_all { index } else { 0 });
    after.iter().chain(round).take(n).copied().collect()
}

/// What to send so the speaker's queue reads current, then what's upcoming.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// Its item ids.
    pub remove: Vec<i32>,
    /// Keys, at the end.
    pub insert: Vec<String>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.remove.is_empty() && self.insert.is_empty()
    }
}

/// `items` is the speaker's queue in order (item id, key), with `current` playing. Items before it go; the ones after it
/// are kept as far as they're already right, so a preloaded next song survives, and the rest is replaced. None when the
/// current item isn't there: then the window has to be loaded afresh.
pub fn plan(items: &[(i32, String)], current: i32, upcoming: &[&str]) -> Option<Plan> {
    let c = items.iter().position(|(id, _)| *id == current)?;
    let (before, rest) = items.split_at_checked(c)?;
    let after = rest.get(1..).unwrap_or_default();
    let same = after.iter().zip(upcoming).take_while(|((_, key), want)| key == *want).count();
    Some(Plan {
        remove: before.iter().chain(after.iter().skip(same)).map(|(id, _)| *id).collect(),
        insert: upcoming.iter().skip(same).map(|k| (*k).to_owned()).collect(),
    })
}
