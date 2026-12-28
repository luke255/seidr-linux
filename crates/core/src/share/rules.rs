//! A shared queue's rules. Queues here are `[QueueEntry]` with the index playing; any index from another device may be
//! nonsense, and none of these minds.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::notes::{Ask, Member, NO_TURNS, Played, Room, ShareNote, ShareOp};
use crate::connect::message::{QueueEntry, RemoteOp, SEEK_NEXT, SEEK_NEXT_ITEM, SEEK_PREVIOUS, SEEK_PREVIOUS_ITEM};
use crate::connect::text::{same_user, trim, user_key};
pub use crate::names::QUEUE as NAME;
use crate::server::model::Playlist;

/// Songs in one op.
pub const MAX_SET: usize = 200;
/// What a guest sees of the queue: enough to scroll, small enough for a comment.
pub const BEFORE: usize = 10;
pub const AFTER: usize = 80;
/// Songs a kid can have waiting at once.
pub const KID_WAITING: usize = 3;
/// Nothing from the other side for this long: they're gone. Longer than a tunnel.
pub const QUIET_MS: i64 = 8 * 60_000;
/// The same for someone in the queue: they're listening to it, and their phone may well be asleep.
pub const MEMBER_QUIET_MS: i64 = 60 * 60_000;
/// How many plays a [`Room`] tells of: more than fit in [`MEMBER_QUIET_MS`].
pub const PLAYS: usize = 60;

pub fn is_share_list(name: &str) -> bool {
    trim(name) == NAME
}

/// One of these lists, read: whose it is, and what it says.
#[derive(Debug, Clone, PartialEq)]
pub struct Post {
    pub id: String,
    pub owner: String,
    pub note: ShareNote,
}

pub fn posts(lists: &[Playlist]) -> Vec<Post> {
    lists
        .iter()
        .filter(|p| is_share_list(&p.name))
        .filter_map(|p| {
            let note = ShareNote::from_comment(p.comment.as_deref()?)?;
            Some(Post { id: p.id.clone(), owner: trim(p.owner.as_deref()?).into(), note })
        })
        .collect()
}

/// Queues being shared now, by host. One that's gone quiet (their phone died) isn't, nor one that's moved.
pub fn rooms(posts: Vec<Post>, now: i64) -> Vec<(String, Room)> {
    posts
        .into_iter()
        .filter_map(|p| Some((p.owner, p.note.room?)))
        .filter(|(_, r)| r.moved_to.is_none() && now.saturating_sub(r.beat) < QUIET_MS)
        .collect()
}

/// Everyone on the server asking to be in `me`'s queue, or in it: who, and what they say. `owners`: whose each session here
/// is already. Anyone on the server can read an [`Ask`] and put a copy of it in a list of their own, so a session is only
/// ever one person's; one that two people come as before anybody's in is nobody's.
pub fn asks<'p>(posts: &'p [Post], me: &str, owners: &BTreeMap<String, String>) -> Vec<(&'p str, &'p Ask)> {
    let all: Vec<(&str, &Ask)> = posts.iter().filter_map(|p| Some((p.owner.as_str(), p.note.ask.as_ref()?))).collect();
    let is_theirs = |user: &str, session: &str| match owners.get(session) {
        Some(owner) => same_user(owner, user),
        None => !all.iter().any(|(other, a)| a.session == session && !same_user(other, user)),
    };
    let to_me = |(user, a): &&(&str, &Ask)| same_user(&a.to_user, me) && !same_user(user, me);
    all.iter().filter(to_me).filter(|(user, a)| is_theirs(user, &a.session)).copied().collect()
}

/// The plays in `room` that are for `session` to log, and not `logged` yet ([`Played::id`]). Once a person: their first
/// device in does it.
pub fn owed<'r>(room: &'r Room, session: &str, logged: &HashSet<String>) -> Vec<&'r Played> {
    let ok = || room.members.iter().filter(|m| m.ok);
    let Some(me) = ok().find(|m| m.session == session) else { return Vec::new() };
    let first: Option<&Member> = ok().find(|m| same_user(&m.user, &me.user));
    if !first.is_some_and(|m| std::ptr::eq(m, me)) {
        return Vec::new();
    }
    room.played.iter().filter(|p| p.counted >= me.since && !logged.contains(&p.id())).collect()
}

/// The part of `queue` guests see ([`BEFORE`] and [`AFTER`]; an own queue's are `own`'s), and where `index` is in it.
pub fn window(queue: &[QueueEntry], index: usize, before: usize, after: usize) -> (&[QueueEntry], usize) {
    let i = index.min(queue.len().saturating_sub(1));
    let from = i.saturating_sub(before);
    let to = i.saturating_add(after).saturating_add(1).min(queue.len());
    (queue.get(from..to).unwrap_or_default(), i.saturating_sub(from))
}

/// What a remote player asked for ([`RemoteOp`], by place in `queue`, the one it shows), by key. None: nothing to send.
/// `current` is the index playing, `most` how many songs go at once ([`MAX_SET`]; an own device takes `own::MAX_SET`).
pub fn by_key(op: &RemoteOp, queue: &[QueueEntry], current: i32, most: usize) -> Option<ShareOp> {
    let key = |i: i32| queue.get(usize::try_from(i).ok()?).map(|e| e.key.clone());
    let keys = |from: i32, to: i32| -> Vec<String> {
        // Only what's in the queue: a range from elsewhere may go on for ever.
        let from = usize::try_from(from.max(0)).unwrap_or(usize::MAX);
        let to = usize::try_from(to.max(0)).unwrap_or_default().min(queue.len());
        queue.get(from..to).unwrap_or_default().iter().map(|e| e.key.clone()).collect()
    };
    match op {
        RemoteOp::SetQueue { entries, index, position_ms, shuffle, .. } => {
            let from = usize::try_from(*index).unwrap_or_default();
            let entries: Vec<QueueEntry> = entries.iter().skip(from).take(most).cloned().collect();
            (!entries.is_empty()).then_some(ShareOp::Set { entries, position_ms: *position_ms, shuffle: *shuffle })
        }
        RemoteOp::Add { index, entries } => {
            let len = i32::try_from(queue.len()).unwrap_or(i32::MAX);
            let after = key((*index).min(len).saturating_sub(1));
            Some(ShareOp::Add { after, entries: entries.iter().take(most).cloned().collect() })
        }
        RemoteOp::Move { from, to, new_index } => {
            let moved = keys(*from, *to);
            let set: HashSet<&String> = moved.iter().collect();
            let after = usize::try_from(new_index.saturating_sub(1))
                .ok()
                .and_then(|n| queue.iter().filter(|e| !set.contains(&e.key)).nth(n))
                .map(|e| e.key.clone());
            (!moved.is_empty()).then_some(ShareOp::Move { keys: moved, after })
        }
        RemoteOp::Remove { from, to } => {
            Some(keys(*from, *to)).filter(|k| !k.is_empty()).map(|keys| ShareOp::Remove { keys })
        }
        RemoteOp::Seek { command: SEEK_NEXT | SEEK_NEXT_ITEM, .. } => {
            Some(ShareOp::Skip { next: true, from: key(current) })
        }
        RemoteOp::Seek { command: SEEK_PREVIOUS | SEEK_PREVIOUS_ITEM, .. } => {
            Some(ShareOp::Skip { next: false, from: key(current) })
        }
        RemoteOp::Seek { index, position_ms, .. } => {
            Some(ShareOp::Go { key: key(*index).filter(|_| *index != current), position_ms: *position_ms })
        }
        RemoteOp::Play { play } => Some(ShareOp::Play { play: *play }),
        RemoteOp::Repeat { mode } => Some(ShareOp::Repeat { mode: *mode }),
        RemoteOp::Shuffle { on } => Some(ShareOp::Shuffle { on: *on }),
        RemoteOp::Volume { volume, step } => Some(ShareOp::Volume { volume: *volume, step: *step }),
        // The host's player looks after itself, and where it plays is the host's to say.
        RemoteOp::Prepare
        | RemoteOp::Stop
        | RemoteOp::Release { .. }
        | RemoteOp::Private { .. }
        | RemoteOp::Answer { .. }
        | RemoteOp::LetGo { .. } => None,
    }
}

/// Where in `queue` something goes to be after `after`: never into what's been played. If that song's gone, next.
pub fn place_after(queue: &[QueueEntry], current: usize, after: Option<&str>) -> usize {
    let next = current.saturating_add(1);
    let at = match after {
        None => 0,
        Some(key) => queue.iter().position(|e| e.key == key).map_or(next, |i| i.saturating_add(1)),
    };
    at.max(next).min(queue.len())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KidAnswer {
    Ok,
    TooMany,
    AlreadyThere,
}

/// What to tell a kid's device whose song was left out for `answer`, if anything: one that's there already isn't missed.
/// `turns`: their [`Ask::turns`].
pub fn kid_refusal(answer: KidAnswer, turns: bool) -> Option<&'static str> {
    (answer == KidAnswer::TooMany && turns).then_some(NO_TURNS)
}

/// The songs queued by hand, after the current one ("Next in queue").
fn waiting(queue: &[QueueEntry], current: usize) -> impl Iterator<Item = &QueueEntry> {
    queue.iter().skip(current.saturating_add(1)).take_while(|e| e.user)
}

fn is_by(e: &QueueEntry, user: &str) -> bool {
    e.by.as_deref().is_some_and(|by| same_user(by, user))
}

/// Whether `user`, a kid, may add a song now.
pub fn kid_may_add(queue: &[QueueEntry], current: usize, user: &str, song_id: &str) -> KidAnswer {
    if waiting(queue, current).any(|e| e.song_id == song_id) {
        KidAnswer::AlreadyThere
    } else if waiting(queue, current).filter(|e| is_by(e, user)).count() >= KID_WAITING {
        KidAnswer::TooMany
    } else {
        KidAnswer::Ok
    }
}

/// Where `user`'s next song goes in "Next in queue": after everyone has had as many turns as they have, so a kid who adds
/// three doesn't hold up one who adds one later. Songs a grown-up queued keep their place. `kids`: every kid in the queue.
pub fn kid_place(queue: &[QueueEntry], current: usize, user: &str, kids: &[&str]) -> usize {
    let kids: HashSet<String> = kids.iter().map(|k| user_key(k)).collect();
    let mine = waiting(queue, current).filter(|e| is_by(e, user)).count();
    let mut turns: HashMap<String, usize> = HashMap::new();
    let mut at = current.saturating_add(1);
    for e in waiting(queue, current) {
        if let Some(who) = e.by.as_deref().map(user_key).filter(|w| kids.contains(w)) {
            let turn = turns.entry(who).or_default();
            if *turn > mine {
                return at;
            }
            *turn = turn.saturating_add(1);
        }
        at = at.saturating_add(1);
    }
    at.min(queue.len())
}
