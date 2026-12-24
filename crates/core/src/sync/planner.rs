//! What to download and what to delete, with nothing to look at but what's passed in.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::model::{Download, ServerTrack};

/// What to claim and what to let go of, for a source whose whole list is `server`. Twice in a playlist is one claim.
pub(super) fn diff_claims<'a>(
    server: impl IntoIterator<Item = &'a str>,
    claims: &HashSet<String>,
) -> (BTreeSet<String>, BTreeSet<String>) {
    let server: HashSet<&str> = server.into_iter().collect();
    let add = server.iter().filter(|t| !claims.contains(**t)).map(|t| t.to_string()).collect();
    let remove = claims.iter().filter(|t| !server.contains(t.as_str())).cloned().collect();
    (add, remove)
}

/// Whether a fetch may take claims away. If the server gives a count, the list has exactly that many. If it's empty and
/// there's something to lose, a second signal agrees (`empty_confirmed`).
pub(super) fn is_trustworthy(fetched: usize, reported: Option<usize>, claims: usize, empty_confirmed: bool) -> bool {
    reported.is_none_or(|n| n == fetched) && (fetched > 0 || claims == 0 || empty_confirmed)
}

/// A file nobody wants, and which isn't playing. Only [`plan_files`] makes one, and nothing deletes a file without one:
///
/// ```compile_fail,E0451
/// let file = seidr_core::sync::Doomed { pool: "main".into(), track: "song".into(), path: None };
/// ```
#[derive(Debug, PartialEq, Eq)]
pub struct Doomed {
    pool: String,
    track: String,
    path: Option<String>,
}

impl Doomed {
    pub fn pool(&self) -> &str {
        &self.pool
    }

    pub fn track(&self) -> &str {
        &self.track
    }

    /// Where the row says the file is. There may be a part-finished one as well.
    pub fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }
}

#[derive(Debug, Default)]
pub(super) struct FilePlan {
    /// Claimed, with no row yet: to download, in the order they came.
    pub(super) queue: Vec<ServerTrack>,
    /// The server's isn't the one we have, or were about to fetch.
    pub(super) redownload: Vec<ServerTrack>,
    pub(super) delete: Vec<Doomed>,
    /// Nobody wants it, but it's playing: a later pass takes it.
    pub(super) deferred: Vec<String>,
}

/// `claimed`: by anyone in the pool. `known`: what this pass fetched whole; a song not in it is left as it is.
pub(super) fn plan_files(
    pool: &str,
    claimed: &HashSet<String>,
    rows: &[Download],
    known: &[ServerTrack],
    playing: &HashSet<String>,
) -> FilePlan {
    let here: HashSet<&str> = rows.iter().map(|r| r.track.id.as_str()).collect();
    let server: HashMap<&str, &ServerTrack> = known.iter().map(|t| (t.id.as_str(), t)).collect();
    let mut plan = FilePlan::default();
    for row in rows {
        let id = &row.track.id;
        if claimed.contains(id) {
            if let Some(s) = server.get(id.as_str())
                && ((s.size > 0 && s.size != row.track.size) || !same_suffix(&s.suffix, &row.track.suffix))
            {
                plan.redownload.push((*s).clone());
            }
        } else if playing.contains(id) {
            plan.deferred.push(id.clone());
        } else {
            plan.delete.push(Doomed { pool: pool.into(), track: id.clone(), path: row.path.clone() });
        }
    }
    let mut queued = HashSet::new();
    let new = known.iter().filter(|t| claimed.contains(&t.id) && !here.contains(t.id.as_str()));
    plan.queue = new.filter(|t| queued.insert(t.id.as_str())).map(|t| server[t.id.as_str()].clone()).collect();
    plan
}

fn same_suffix(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}
