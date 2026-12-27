//! Whether a pass may take away what it wants to (SYN-190). A server whose music isn't mounted, or that was put in again
//! empty, gives the same wrong answer however often it's asked. So a pass that would take most of somebody's downloads
//! takes none of them, and asks.
//!
//! [`ClaimChange`] and [`Gone`] are made only here, so no claim goes, and so no file, without having passed [`judge`].

use std::collections::{BTreeSet, HashMap, HashSet};

use super::trust::{Proposal, Vanished};

/// Fewer than this are never asked about.
const MANY: usize = 50;
pub(super) const DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Delete,
    Keep,
}

/// What a pass would have taken away, and hasn't. Kept until it's been answered, or the server has them again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub songs: BTreeSet<String>,
    /// The names of the playlists and albums they'd go from.
    pub from: Vec<String>,
    /// Epoch milliseconds.
    pub since: i64,
    /// And when that was. None: it's to be asked.
    pub answer: Option<(Answer, i64)>,
}

/// What a source claims from now on. Only [`judge`] makes one:
///
/// ```compile_fail,E0451
/// use seidr_core::sync::ClaimChange;
/// let wipe = ClaimChange { source: "playlist:p".into(), add: [].into(), remove: ["song".into()].into() };
/// ```
#[derive(Debug)]
pub struct ClaimChange {
    source: String,
    add: BTreeSet<String>,
    remove: BTreeSet<String>,
}

impl ClaimChange {
    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn add(&self) -> &BTreeSet<String> {
        &self.add
    }

    pub fn remove(&self) -> &BTreeSet<String> {
        &self.remove
    }

    pub fn is_empty(&self) -> bool {
        self.add.is_empty() && self.remove.is_empty()
    }
}

/// A source the server no longer has, by two signals. Only this lets the engine take a source away.
#[derive(Debug)]
pub struct Gone(String);

impl Gone {
    pub fn source(&self) -> &str {
        &self.0
    }
}

/// What a pass would like to do, going by replies that were believed.
#[derive(Debug)]
pub(super) enum Wanted {
    Change(Proposal),
    Gone(Vanished),
}

impl Wanted {
    pub(super) fn source(&self) -> &str {
        match self {
            Wanted::Change(p) => &p.source,
            Wanted::Gone(v) => &v.0,
        }
    }
}

/// How things are for the person whose pass it is.
pub(super) struct Theirs {
    /// What each of their sources claims, those switched off for now too.
    pub(super) claims: HashMap<String, HashSet<String>>,
    pub(super) names: HashMap<String, String>,
    /// Songs whose file is here, on this server.
    pub(super) here: HashSet<String>,
    /// By source: songs they took out of it on this computer themselves.
    pub(super) by_hand: HashMap<String, HashSet<String>>,
    /// What passes took from them in the last day without asking.
    pub(super) lately: HashSet<String>,
    pub(super) held: Option<Held>,
    /// Sources that couldn't be fetched: what's held of theirs may still be missing.
    pub(super) failed: HashSet<String>,
    /// A kid's or the guest's: it waits a day instead.
    pub(super) nobody_to_ask: bool,
    pub(super) now: i64,
}

#[derive(Debug, Default)]
pub(super) struct Verdict {
    pub(super) changes: Vec<ClaimChange>,
    pub(super) gone: Vec<Gone>,
    /// Sources that keep something they should have lost: to be fetched whole again next time.
    pub(super) waiting: HashSet<String>,
    pub(super) held: Option<Held>,
    /// Songs that go now, unasked: they count towards the next question.
    pub(super) lost: BTreeSet<String>,
}

pub(super) fn judge(wanted: Vec<Wanted>, theirs: &Theirs) -> Verdict {
    let t = theirs;
    let none = HashSet::new();
    let claims = |source: &str| t.claims.get(source).unwrap_or(&none);
    let by_hand = |source: &str, song: &str| t.by_hand.get(source).is_some_and(|s| s.contains(song));

    // What nothing of theirs would claim any more, though the file's here, and which they didn't see to themselves.
    let mut after = t.claims.clone();
    let mut taken: HashSet<&str> = HashSet::new();
    for w in &wanted {
        match w {
            Wanted::Change(p) => {
                taken.extend(p.remove.iter().filter(|s| !by_hand(&p.source, s)).map(String::as_str));
                let has = after.entry(p.source.clone()).or_default();
                has.retain(|s| !p.remove.contains(s));
                has.extend(p.add.iter().cloned());
            }
            Wanted::Gone(v) => {
                taken.extend(claims(&v.0).iter().map(String::as_str));
                after.remove(&v.0);
            }
        }
    }
    // What they took out of a source is on its way out of it, so it doesn't make up for another's loss.
    let still = after.iter().flat_map(|(source, songs)| songs.iter().filter(|s| !by_hand(source, s)));
    let still: HashSet<&String> = still.collect();
    let mine: HashSet<&String> = t.claims.values().flatten().filter(|s| t.here.contains(*s)).collect();
    let losing: BTreeSet<String> =
        mine.iter().filter(|s| !still.contains(**s) && taken.contains(s.as_str())).map(|s| s.to_string()).collect();
    let lately = t.lately.iter().filter(|s| !mine.contains(s)).count();
    // One list lost those, and another that they were taken out of is only now letting go of them.
    let late = t.lately.iter().filter(|s| mine.contains(s) && !still.contains(s) && !losing.contains(*s)).count();
    let going = losing.len() + lately + late;
    let most = going >= MANY && going * 2 > mine.len() + lately;

    let mut verdict = Verdict::default();
    // With a source missing from the count, what's held is held on to, but for songs that have turned up.
    let unsure = !t.failed.is_empty();
    let there: HashSet<&String> = after.iter().filter(|(id, _)| !t.failed.contains(*id)).flat_map(|(_, s)| s).collect();
    let held = t.held.clone().and_then(|mut h| {
        h.songs.retain(|s| !there.contains(s));
        (!h.songs.is_empty() && (unsure || (most && !losing.is_empty()))).then_some(h)
    });
    let kept_back = held.as_ref().is_some_and(|h| losing.iter().any(|s| h.songs.contains(s)));
    let hold = if losing.is_empty() || !(most || kept_back) {
        verdict.held = held;
        false
    } else {
        let mut now = question(&losing, held.as_ref(), t, unsure);
        now.from = from(&wanted, &now.songs, t);
        let may =
            if t.nobody_to_ask { now.since <= t.now - DAY_MS } else { matches!(now.answer, Some((Answer::Delete, _))) };
        // While something's unsure the rest of what was agreed to may still have to go.
        if !may || unsure {
            verdict.held = Some(now);
        }
        !may
    };
    if !hold && !(most || kept_back) {
        verdict.lost = losing;
    }

    for w in wanted {
        match w {
            Wanted::Change(p) => {
                let mut remove = p.remove;
                if hold {
                    let had = remove.len();
                    // One with no file here has nothing to lose.
                    remove.retain(|s| by_hand(&p.source, s) || !t.here.contains(s));
                    if remove.len() != had {
                        verdict.waiting.insert(p.source.clone());
                    }
                }
                verdict.changes.push(ClaimChange { source: p.source, add: p.add, remove });
            }
            Wanted::Gone(v) if hold => {
                verdict.waiting.insert(v.0);
            }
            Wanted::Gone(v) => verdict.gone.push(Gone(v.0)),
        }
    }
    verdict
}

/// The question as it is now, with the answer it's had if that still holds.
fn question(losing: &BTreeSet<String>, before: Option<&Held>, t: &Theirs, unsure: bool) -> Held {
    let Some(before) = before else { return Held { songs: losing.clone(), since: t.now, ..Held::default() } };
    let same = if unsure { losing.is_subset(&before.songs) } else { *losing == before.songs };
    let songs = if unsure { losing | &before.songs } else { losing.clone() };
    // Fewer than were agreed to, or waited for, are agreed to. A clock that has been put back starts the wait again.
    let covered = losing.is_subset(&before.songs);
    let since = if covered && before.since <= t.now { before.since } else { t.now };
    let answer = before.answer.filter(|(answer, at)| match answer {
        Answer::Delete => covered,
        Answer::Keep => same && (0..DAY_MS).contains(&(t.now - at)),
    });
    Held { songs, from: vec![], since, answer }
}

fn from(wanted: &[Wanted], songs: &BTreeSet<String>, t: &Theirs) -> Vec<String> {
    let loses = |w: &&Wanted| match w {
        Wanted::Change(p) => p.remove.iter().any(|s| songs.contains(s)),
        Wanted::Gone(v) => t.claims.get(&v.0).is_some_and(|c| c.iter().any(|s| songs.contains(s))),
    };
    let names: Vec<String> = wanted.iter().filter(loses).filter_map(|w| t.names.get(w.source()).cloned()).collect();
    // Those that couldn't be asked this time are still among them.
    let before =
        t.held.iter().filter(|_| !t.failed.is_empty()).flat_map(|h| &h.from).filter(|n| !names.contains(n)).cloned();
    let before: Vec<_> = before.collect();
    names.into_iter().chain(before).collect()
}
