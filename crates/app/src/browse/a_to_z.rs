//! How names compare, for every list that's in order of them.

use std::cmp::Ordering;

use seidr_core::sort_name;
use seidr_i18n::compare_names;

/// How albums, artists and songs go by name: in the reader's language, without "The" and the like.
pub fn titles(a: &str, b: &str) -> Ordering {
    sort_name::titles(a, b, compare_names)
}

/// The same for playlists.
pub fn playlists(a: &str, b: &str) -> Ordering {
    sort_name::playlists(a, b, compare_names)
}
