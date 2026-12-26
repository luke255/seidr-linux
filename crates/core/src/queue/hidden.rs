//! Songs taken out of the queue for now: reported as bad, or not approved while a kid or clean mode's here. Each is kept
//! with its neighbours, so it can go back where it was.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::Entry;

/// Kept, the newest first to stay.
pub const MOST: usize = 1000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hidden {
    pub entry: Entry,
    /// The nearest that stayed, before and after it.
    pub before: Option<String>,
    pub after: Option<String>,
}

/// What's left of `all`, and what's hidden. None if nothing is.
pub fn hide(all: &[Entry], blocked: impl Fn(&str) -> bool) -> Option<(Vec<Entry>, Vec<Hidden>)> {
    Some(hide_by(all, |e| blocked(&e.song_id))).filter(|(_, gone)| !gone.is_empty())
}

fn hide_by(all: &[Entry], out: impl Fn(&Entry) -> bool) -> (Vec<Entry>, Vec<Hidden>) {
    let (mut left, mut gone) = (Vec::with_capacity(all.len()), vec![]);
    // Those from here on are still waiting to hear what comes after them.
    let mut waiting = 0;
    for e in all {
        if out(e) {
            let before = left.last().map(|e: &Entry| e.key.clone());
            gone.push(Hidden { entry: e.clone(), before, after: None });
        } else {
            gone[waiting..].iter_mut().for_each(|h: &mut Hidden| h.after = Some(e.key.clone()));
            waiting = gone.len();
            left.push(e.clone());
        }
    }
    (left, gone)
}

/// `hidden` with `more` of the queue `all`, which still has those in it, in its order. Each is hidden once, however often it
/// was found: one can come back while it's hidden, in a queue returning from another device, and would be put back twice.
pub fn add(all: &[Entry], hidden: Vec<Hidden>, more: Vec<Hidden>) -> Vec<Hidden> {
    let mut seen: HashSet<String> = all.iter().chain(more.iter().map(|h| &h.entry)).map(|e| e.key.clone()).collect();
    let hidden: Vec<Hidden> = hidden.into_iter().filter(|h| seen.insert(h.entry.key.clone())).collect();
    let mut out: HashSet<String> = HashSet::new();
    let more: Vec<Hidden> = more.into_iter().filter(|h| out.insert(h.entry.key.clone())).collect();
    let order = place(all, &hidden);
    let placed: HashSet<&str> = order.iter().map(|e| e.key.as_str()).collect();
    // Those with no place just now keep what they know.
    let (known, lost): (Vec<_>, Vec<_>) = hidden.iter().partition(|h| placed.contains(h.entry.key.as_str()));
    out.extend(known.iter().map(|h| h.entry.key.clone()));
    let mut now: Vec<Hidden> = lost.into_iter().cloned().collect();
    now.extend(between(&order, &out));
    now.extend(more.into_iter().filter(|h| !placed.contains(h.entry.key.as_str())));
    now.drain(..now.len().saturating_sub(MOST));
    now
}

/// Drops the queues that were hidden whole before the one that's here now, `all`: they'd come back into it.
pub fn of_this(all: &[Entry], hidden: &mut Vec<Hidden>) {
    if !all.is_empty() {
        hidden.retain(|h| h.before.is_some() || h.after.is_some());
    }
}

/// Those of `order` that are `out`, each with its nearest neighbours that aren't.
fn between(order: &[Entry], out: &HashSet<String>) -> Vec<Hidden> {
    hide_by(order, |e| out.contains(&e.key)).1
}

/// `all` with every hidden entry back where it was, as far as that can be told: after the one it followed, else before the
/// one it preceded. Those hidden side by side keep their order. One whose neighbours have both gone (another queue's been
/// started) has no place. One that had none (everything was hidden) only has one in an empty queue.
fn place(all: &[Entry], hidden: &[Hidden]) -> Vec<Entry> {
    // A chain, so that thousands go back without moving everything after each. Its first link holds both ends.
    let mut entries: Vec<Option<&Entry>> = std::iter::once(None).chain(all.iter().map(Some)).collect();
    let n = entries.len();
    let mut next: Vec<usize> = (0..n).map(|i| (i + 1) % n).collect();
    let mut last: Vec<usize> = (0..n).map(|i| (i + n - 1) % n).collect();
    let mut at: HashMap<&str, usize> = all.iter().enumerate().map(|(i, e)| (e.key.as_str(), i + 1)).collect();
    // The last put back after each, so those side by side stay in order.
    let mut chain: HashMap<Option<&str>, usize> = HashMap::new();
    let mut pending: Vec<&Hidden> = hidden.iter().collect();
    loop {
        let waiting = pending.len();
        pending.retain(|h| {
            let there = |k: &Option<String>| k.as_ref().and_then(|k| at.get(k.as_str())).copied();
            let after = chain.get(&h.before.as_deref()).copied().or_else(|| there(&h.before));
            let follow = match (after, &h.before, there(&h.after)) {
                (Some(i), ..) => i,
                // It was the first: back before the one it preceded, or into a queue with nothing else in it.
                (None, None, Some(_)) => 0,
                (None, None, None) if h.after.is_none() && all.is_empty() => 0,
                (None, _, Some(i)) => last[i],
                (None, _, None) => return true,
            };
            let i = entries.len();
            entries.push(Some(&h.entry));
            let then = next[follow];
            next.push(then);
            last.push(follow);
            (next[follow], last[then]) = (i, i);
            at.insert(&h.entry.key, i);
            chain.insert(h.before.as_deref(), i);
            false
        });
        if pending.len() == waiting {
            break;
        }
    }
    let mut out = Vec::with_capacity(entries.len());
    let mut i = next[0];
    while i != 0 {
        out.extend(entries[i].cloned());
        i = next[i];
    }
    out
}

/// `all` with every hidden entry that isn't `blocked` any more put back in its [`place`], and what stays hidden. One that has
/// no place, or is there already, is dropped.
pub fn restore(all: &[Entry], hidden: Vec<Hidden>, blocked: impl Fn(&str) -> bool) -> (Vec<Entry>, Vec<Hidden>) {
    let mut seen: HashSet<String> = all.iter().map(|e| e.key.clone()).collect();
    let hidden: Vec<Hidden> = hidden.into_iter().filter(|h| seen.insert(h.entry.key.clone())).collect();
    // All of them have a place, whether they go back or not: a neighbour may be hidden too.
    let stay = hidden.iter().filter(|h| blocked(&h.entry.song_id)).map(|h| h.entry.key.clone()).collect::<HashSet<_>>();
    hide_by(&place(all, &hidden), |e| stay.contains(&e.key))
}

/// Swap `from..to` of the old list for `new_from..new_to` of the new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edit {
    pub from: usize,
    pub to: usize,
    pub new_from: usize,
    pub new_to: usize,
}

/// What turns `old` into `new`, for whatever has to be told in ranges (a list on screen, another device). `current` is in
/// both and isn't touched, nor is the first after it that's in both, so there's always something to play next. At most
/// three, the last part first, so each one's numbers are right when it's made.
pub fn edits(old: &[&str], new: &[&str], current: Option<&str>) -> Vec<Edit> {
    let edit = |from: usize, to: usize, new_from: usize, new_to: usize| {
        let same = |a: &[&str], b: &[&str]| a.iter().zip(b).take_while(|(a, b)| a == b).count();
        let start = same(&old[from..to], &new[new_from..new_to]);
        let (a, c) = (from + start, new_from + start);
        let end = old[a..to].iter().rev().zip(new[c..new_to].iter().rev()).take_while(|(a, b)| a == b).count();
        let e = Edit { from: a, to: to - end, new_from: c, new_to: new_to - end };
        (e.from < e.to || e.new_from < e.new_to).then_some(e)
    };
    let find = |l: &[&str]| current.and_then(|c| l.iter().position(|k| *k == c));
    let (Some(o), Some(n)) = (find(old), find(new)) else {
        return edit(0, old.len(), 0, new.len()).into_iter().collect();
    };
    let later: HashMap<&str, usize> = new.iter().enumerate().skip(n + 1).map(|(i, k)| (*k, i)).collect();
    let next = (o + 1..old.len()).find_map(|i| later.get(old[i]).map(|j| (i, *j)));
    let (last, middle) = match next {
        Some((i, j)) => (edit(i + 1, old.len(), j + 1, new.len()), edit(o + 1, i, n + 1, j)),
        None => (None, edit(o + 1, old.len(), n + 1, new.len())),
    };
    [last, middle, edit(0, o, 0, n)].into_iter().flatten().collect()
}
