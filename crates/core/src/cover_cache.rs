//! Keeps the few covers other programs are given small (Android's `CoverCache`).

use std::collections::BTreeSet;

pub const MOST_FILES: usize = 200;
pub const MOST_BYTES: u64 = 50 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub bytes: u64,
    /// When it was made, on any clock.
    pub modified: u64,
}

/// Which to delete, oldest first, until both limits hold.
pub fn evict(mut entries: Vec<Entry>, most_files: usize, most_bytes: u64) -> BTreeSet<String> {
    entries.sort_by_key(|e| e.modified);
    let (mut count, mut bytes) = (entries.len(), entries.iter().map(|e| e.bytes).sum::<u64>());
    let mut out = BTreeSet::new();
    for e in entries {
        if count <= most_files && bytes <= most_bytes {
            break;
        }
        count -= 1;
        bytes -= e.bytes;
        out.insert(e.name);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn went(entries: &[(&str, u64, u64)], files: usize, bytes: u64) -> Vec<String> {
        let entry = |&(name, bytes, modified): &(&str, u64, u64)| Entry { name: name.into(), bytes, modified };
        evict(entries.iter().map(entry).collect(), files, bytes).into_iter().collect()
    }

    // Android's CoverCacheTest.
    #[test]
    fn within_both_limits_nothing_goes() {
        assert!(went(&[("a", 10, 1), ("b", 10, 2)], 2, 20).is_empty());
    }

    #[test]
    fn too_many_files_oldest_first() {
        assert_eq!(went(&[("new", 1, 30), ("old", 1, 10), ("mid", 1, 20)], 2, 100), ["old"]);
    }

    #[test]
    fn too_many_bytes_oldest_first_until_it_fits() {
        assert_eq!(went(&[("a", 40, 1), ("b", 40, 2), ("c", 40, 3)], 10, 50), ["a", "b"]);
    }
}
