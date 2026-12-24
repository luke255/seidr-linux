//! One queue per person, whichever of their devices they pick up. Each device writes only its own note ([`OwnNote`]), and
//! nobody's in charge: they all read the same notes and come to the same answer.

use super::notes::{Hold, Member, OwnNote};
use super::rules::is_share_list;
use crate::connect::text::{java_order, same_user};
use crate::listening::{GRACE_MS, PAUSED_MS};
use crate::server::model::Playlist;

/// What's carried of a long queue, for [`super::window`]. Everyone's listing has it, so not thousands.
pub const BEFORE: usize = 50;
pub const AFTER: usize = 450;
/// Songs in one op to an own device.
pub const MAX_SET: usize = AFTER;
/// A device showing this queue that's said nothing for this long has gone.
pub const WATCHED_MS: i64 = 3 * 60_000;

/// `user`'s devices' notes in a listing, with the id of the list each is in. Nobody else's count, whatever they say.
pub fn notes(lists: &[Playlist], user: &str) -> Vec<(String, OwnNote)> {
    lists
        .iter()
        .filter(|p| is_share_list(&p.name) && p.owner.as_deref().is_some_and(|o| same_user(o, user)))
        .filter_map(|p| Some((p.id.clone(), OwnNote::from_comment(p.comment.as_deref()?)?)))
        .collect()
}

/// How long a hold counts as live from `now`.
pub fn until(playing: bool, paused_at: i64, now: i64, position_ms: i64, duration_ms: i64) -> i64 {
    if !playing {
        return paused_at.saturating_add(PAUSED_MS);
    }
    let left = if duration_ms > 0 { duration_ms.saturating_sub(position_ms).max(0) } else { PAUSED_MS };
    now.saturating_add(left).saturating_add(GRACE_MS)
}

/// How this device is being used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Where {
    /// Someone's looking at it.
    Screen,
    /// In the car, whatever's pressed is meant for the car. (Not on a computer; kept so the rule is whole.)
    Car,
    Away,
}

/// This device's own queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mine<'a> {
    pub device: &'a str,
    pub chosen: i64,
    pub playing: bool,
    pub at: Where,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Verdict<'n> {
    /// The queue's here, or nowhere.
    Lead,
    /// Show this one's, and control it there.
    Follow(&'n OwnNote),
    /// Have this one's queue here, paused where it's got to, for whoever presses play.
    Copy(&'n OwnNote),
    /// It's elsewhere, and nobody's looking.
    Quiet,
}

/// The one hold that counts: playing before not, then the last chosen.
pub fn best<'n>(notes: impl IntoIterator<Item = &'n OwnNote>, now: i64) -> Option<&'n OwnNote> {
    held(notes, now).map(|(n, _)| n)
}

fn held<'n>(notes: impl IntoIterator<Item = &'n OwnNote>, now: i64) -> Option<(&'n OwnNote, &'n Hold)> {
    let mut best: Option<(&OwnNote, &Hold)> = None;
    for (n, h) in notes.into_iter().filter_map(|n| Some((n, n.hold.as_ref()?))) {
        // The first of two that are equal, as Android keeps.
        let better = best.is_none_or(|(bn, bh)| {
            (h.playing(now), h.chosen)
                .cmp(&(bh.playing(now), bh.chosen))
                .then_with(|| java_order(&n.device, &bn.device))
                .is_gt()
        });
        if better {
            best = Some((n, h));
        }
    }
    best
}

/// What this device does about the others' notes. The same answer everywhere, from the same notes.
pub fn decide<'n>(me: &Mine<'_>, notes: impl IntoIterator<Item = &'n OwnNote>, now: i64) -> Verdict<'n> {
    let Some((best, theirs)) = held(notes.into_iter().filter(|n| n.device != me.device), now) else {
        return Verdict::Lead;
    };
    let lead = if me.playing != theirs.playing(now) {
        me.playing
    } else if me.chosen != theirs.chosen {
        me.chosen > theirs.chosen
    } else if !me.playing {
        // Copied from there, and not played since: the same queue, so it's only a matter of where it can be reached.
        !theirs.live(now)
    } else {
        java_order(me.device, &best.device).is_gt()
    };
    if lead {
        Verdict::Lead
    } else if me.at == Where::Away {
        Verdict::Quiet
    } else if me.at == Where::Car || !theirs.live(now) {
        Verdict::Copy(best)
    } else {
        Verdict::Follow(best)
    }
}

/// The other people in a queue that's moved went with it: the device it's at now (`to`) has them all.
pub fn took(from: &[Member], to: &Hold) -> bool {
    !from.is_empty() && from.iter().all(|m| to.members.iter().any(|t| t.session == m.session))
}
