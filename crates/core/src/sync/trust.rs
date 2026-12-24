//! What may take a claim away. Everything here that a store or the engine acts on has private fields, and is made only
//! from a [`StrictReply`] that passed the rules. So a claim can't be dropped on the word of a kept copy, an error or a
//! reply with songs missing: there'd be nothing to call the store with.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::model::{AlbumFetch, FetchError, PlaylistFetch, PlaylistInfo, ServerTrack, Source};
use super::planner::{diff_claims, is_trustworthy};

/// A reply that came straight from the server just now.
///
/// **Implemented by the strict client's reply (engine's `Fresh`) and by nothing else, ever**: files are deleted on the
/// strength of it. `scripts/checks/strict-replies.sh` fails if another type does. What screens get (`Seen`, which may be a
/// kept copy) doesn't implement it, so sync and edits won't take one:
///
/// ```
/// # use seidr_core::sync::{StrictReply, PlaylistFetch, edits::Whole};
/// # let list = PlaylistFetch { name: "p".into(), changed: None, song_count: 0, tracks: vec![] };
/// struct Fresh<T>(T);
/// impl<T> StrictReply for Fresh<T> {
///     type Of = T;
///     fn into_reply(self) -> T { self.0 }
/// }
/// Whole::of(Fresh(list)).unwrap();
/// ```
/// ```compile_fail
/// # use seidr_core::sync::{StrictReply, PlaylistFetch, edits::Whole};
/// # let list = PlaylistFetch { name: "p".into(), changed: None, song_count: 0, tracks: vec![] };
/// struct Seen<T>(T);
/// Whole::of(Seen(list)).unwrap();
/// ```
/// Nor a bare value:
/// ```compile_fail
/// # use seidr_core::sync::{StrictReply, PlaylistFetch, edits::Whole};
/// # let list = PlaylistFetch { name: "p".into(), changed: None, song_count: 0, tracks: vec![] };
/// Whole::of(list).unwrap();
/// ```
pub trait StrictReply {
    type Of;
    fn into_reply(self) -> Self::Of;
}

/// Every playlist this login can see, by id.
pub(super) struct Listing(HashMap<String, PlaylistInfo>);

impl Listing {
    pub(super) fn new(reply: impl StrictReply<Of = Vec<PlaylistInfo>>) -> Listing {
        Listing(reply.into_reply().into_iter().map(|p| (p.id.clone(), p)).collect())
    }

    pub(super) fn get(&self, id: &str) -> Option<&PlaylistInfo> {
        self.0.get(id)
    }

    /// Gone if the listing hasn't got it **and** asking for it says so too. One without the other is a server
    /// contradicting itself.
    pub(super) fn gone(&self, source: &Source, asked: &FetchError) -> Option<Gone> {
        let gone = !self.0.contains_key(&source.server_id) && *asked == FetchError::NotFound;
        gone.then(|| Gone(source.id.clone()))
    }
}

/// A source the server no longer has, by two signals. Only this lets the engine take a source away.
#[derive(Debug)]
pub struct Gone(String);

impl Gone {
    /// Album ids don't change, and a hiccup mustn't wipe one: it takes two answers running.
    pub(super) fn album(source: &Source, first: &FetchError, second: &FetchError) -> Option<Gone> {
        (*first == FetchError::NotFound && *second == FetchError::NotFound).then(|| Gone(source.id.clone()))
    }

    pub fn source(&self) -> &str {
        &self.0
    }
}

/// The first fetch came back empty, and there's something to lose: ask again.
#[derive(Debug)]
pub(super) struct EmptyOnce(());

/// The songs a kid may have, for this pass.
#[derive(Debug)]
pub(super) struct TrackGate(HashSet<String>);

impl TrackGate {
    /// None at all, while there are downloads to lose, takes a second fetch ([`TrackGate::empty`]).
    pub(super) fn new(reply: impl StrictReply<Of = HashSet<String>>, claims: usize) -> Result<TrackGate, EmptyOnce> {
        let allowed = reply.into_reply();
        if is_trustworthy(allowed.len(), None, claims, false) { Ok(TrackGate(allowed)) } else { Err(EmptyOnce(())) }
    }

    /// None if the second isn't empty.
    pub(super) fn empty(_: EmptyOnce, second: impl StrictReply<Of = HashSet<String>>) -> Option<TrackGate> {
        second.into_reply().is_empty().then(|| TrackGate(HashSet::new()))
    }

    pub(super) fn allowed(&self) -> &HashSet<String> {
        &self.0
    }

    /// Takes away what `source` claims and the kid may no longer have, fetched in this pass or not.
    pub(super) fn strip(&self, source: &str, claims: &HashSet<String>) -> ClaimChange {
        let remove = claims.difference(&self.0).cloned().collect();
        ClaimChange { source: source.into(), add: BTreeSet::new(), remove }
    }
}

/// What a source claims from now on. Only a [`Trusted`] list or a kid's rules make one:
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

/// What to remember about a source fetched whole, once everything that follows from it has been done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchRecord {
    source: String,
    changed: Option<String>,
    name: String,
    at: i64,
}

impl FetchRecord {
    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn changed(&self) -> Option<&str> {
        self.changed.as_deref()
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn at(&self) -> i64 {
        self.at
    }
}

/// A source's whole list, believed.
#[derive(Debug)]
pub(super) struct Trusted {
    tracks: Vec<ServerTrack>,
    record: FetchRecord,
}

impl Trusted {
    fn new(source: &Source, tracks: Vec<ServerTrack>, now: i64) -> Trusted {
        let record = FetchRecord {
            source: source.id.clone(),
            changed: source.changed.clone(),
            name: source.name.clone(),
            at: now,
        };
        Trusted { tracks, record }
    }

    /// Only the reply's own count is held against it: the listing's can differ, when files are missing on the server. An
    /// empty one needs the listing to say 0 too.
    pub(super) fn playlist(
        source: &Source,
        info: &PlaylistInfo,
        reply: impl StrictReply<Of = PlaylistFetch>,
        claims: usize,
        now: i64,
    ) -> Result<Trusted, String> {
        let got = reply.into_reply();
        let empty = info.song_count == 0 && got.song_count == 0;
        if !is_trustworthy(got.tracks.len(), Some(got.song_count), claims, empty) {
            let (n, of, listed) = (got.tracks.len(), got.song_count, info.song_count);
            return Err(format!("incomplete playlist response ({n} of {of}, listing {listed})"));
        }
        // Empty with nothing to lose is allowed. But if the listing says otherwise, or is of another moment, the timestamp
        // isn't kept, so the next pass asks again rather than in a day.
        let odd = got.tracks.is_empty() && !(empty && got.changed == info.changed);
        let mut t = Trusted::new(source, got.tracks, now);
        t.record.changed = got.changed.or_else(|| info.changed.clone()).filter(|_| !odd);
        t.record.name = got.name;
        Ok(t)
    }

    /// An album with no songs isn't something a server has, so it's never believed.
    pub(super) fn album(
        source: &Source,
        reply: impl StrictReply<Of = AlbumFetch>,
        now: i64,
    ) -> Result<Trusted, String> {
        let got = reply.into_reply();
        if got.tracks.len() != got.song_count {
            return Err("album response incomplete".into());
        }
        if got.tracks.is_empty() {
            return Err("album returned no songs".into());
        }
        Ok(Trusted::new(source, got.tracks, now))
    }

    /// Unloving everything happens, but rarely, so it takes a second fetch ([`Trusted::starred_empty`]).
    pub(super) fn starred(
        source: &Source,
        reply: impl StrictReply<Of = Vec<ServerTrack>>,
        claims: usize,
        now: i64,
    ) -> Result<Trusted, EmptyOnce> {
        let tracks = reply.into_reply();
        if !is_trustworthy(tracks.len(), None, claims, false) {
            return Err(EmptyOnce(()));
        }
        Ok(Trusted::new(source, tracks, now))
    }

    pub(super) fn starred_empty(
        source: &Source,
        _: EmptyOnce,
        second: impl StrictReply<Of = Vec<ServerTrack>>,
        now: i64,
    ) -> Result<Trusted, String> {
        let tracks = second.into_reply();
        if !tracks.is_empty() {
            return Err("loved list came back empty".into());
        }
        Ok(Trusted::new(source, tracks, now))
    }

    /// None when it's empty and there's something to lose: a server that has lost its play counts looks just like
    /// somebody who hasn't listened for a while, and nobody asked for their downloads to go.
    pub(super) fn stock(
        source: &Source,
        reply: impl StrictReply<Of = Vec<ServerTrack>>,
        claims: usize,
        now: i64,
    ) -> Option<Trusted> {
        let tracks = reply.into_reply();
        is_trustworthy(tracks.len(), None, claims, false).then(|| Trusted::new(source, tracks, now))
    }

    /// What follows for what the source claims, the tracks it may, and what to remember. The list was judged whole; only
    /// now are the kid's rules put to it.
    pub(super) fn settle(
        self,
        claims: &HashSet<String>,
        gate: Option<&TrackGate>,
    ) -> (ClaimChange, Vec<ServerTrack>, FetchRecord) {
        let mut tracks = self.tracks;
        tracks.retain(|t| gate.is_none_or(|g| g.0.contains(&t.id)));
        let (add, remove) = diff_claims(tracks.iter().map(|t| t.id.as_str()), claims);
        (ClaimChange { source: self.record.source.clone(), add, remove }, tracks, self.record)
    }
}
