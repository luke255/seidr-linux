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
    let (mut left, mut gone) = (Vec::with_capacity(all.len()), vec![]);
    // Those from here on are still waiting to hear what comes after them.
    let mut waiting = 0;
    for e in all {
        if blocked(&e.song_id) {
            let before = left.last().map(|e: &Entry| e.key.clone());
            gone.push(Hidden { entry: e.clone(), before, after: None });
        } else {
            gone[waiting..].iter_mut().for_each(|h| h.after = Some(e.key.clone()));
            waiting = gone.len();
            left.push(e.clone());
        }
    }
    (!gone.is_empty()).then_some((left, gone))
}

/// `hidden` with `more`. Each is hidden once, however often it was found: one can come back while it's hidden, in a queue
/// returning from another device, and would be put back twice.
pub fn add(hidden: Vec<Hidden>, more: Vec<Hidden>) -> Vec<Hidden> {
    let mut seen: HashSet<String> = more.iter().map(|h| h.entry.key.clone()).collect();
    let mut all: Vec<Hidden> = hidden.into_iter().filter(|h| !seen.contains(&h.entry.key)).collect();
    seen.clear();
    all.extend(more.into_iter().filter(|h| seen.insert(h.entry.key.clone())));
    all.drain(..all.len().saturating_sub(MOST));
    all
}

/// `all` with every hidden entry that isn't `blocked` any more put back: after the one it followed, else before the one it
/// preceded. Those hidden side by side keep their order. One whose neighbours have both gone (another queue's been
/// started) is dropped, blocked or not. One that had none (everything was blocked) only goes back to an empty queue. One
/// that's there already is dropped too. And what stays hidden.
pub fn restore(all: &[Entry], hidden: Vec<Hidden>, blocked: impl Fn(&str) -> bool) -> (Vec<Entry>, Vec<Hidden>) {
    // A chain, so that thousands go back without moving everything after each. Its first link holds both ends.
    let mut entries: Vec<Option<Entry>> = std::iter::once(None).chain(all.iter().cloned().map(Some)).collect();
    let n = entries.len();
    let mut next: Vec<usize> = (0..n).map(|i| (i + 1) % n).collect();
    let mut last: Vec<usize> = (0..n).map(|i| (i + n - 1) % n).collect();
    let mut at: HashMap<String, usize> = all.iter().enumerate().map(|(i, e)| (e.key.clone(), i + 1)).collect();
    let mut seen: HashSet<String> = at.keys().cloned().collect();
    let mut pending: Vec<Hidden> = hidden.into_iter().filter(|h| seen.insert(h.entry.key.clone())).collect();
    // The last put back after each, so those side by side stay in order.
    let mut chain: HashMap<Option<String>, usize> = HashMap::new();
    // Where those that are hidden were, for one whose neighbours stay hidden: it goes by theirs. Only once nothing's left
    // that has one of its own.
    let ends: HashMap<String, (Option<String>, Option<String>)> =
        pending.iter().map(|h| (h.entry.key.clone(), (h.before.clone(), h.after.clone()))).collect();
    let mut further = false;
    loop {
        let waiting = pending.len();
        pending.retain(|h| {
            if blocked(&h.entry.song_id) {
                return true;
            }
            let there = |k: &Option<String>| k.as_ref().and_then(|k| at.get(k)).copied();
            let beyond = |from: &Option<String>, back: bool| {
                let mut k = from.clone();
                for _ in 0..ends.len() {
                    let (before, after) = k.as_ref().and_then(|k| ends.get(k)).filter(|_| further)?;
                    k = if back { before.clone() } else { after.clone() };
                    if let Some(i) = there(&k) {
                        return Some(i);
                    }
                }
                None
            };
            let after = chain.get(&h.before).copied().or_else(|| there(&h.before));
            let follow = match (after, &h.before) {
                (Some(i), _) => i,
                // It was the first: back before the one it preceded, or into a queue with nothing else in it.
                (None, None) if there(&h.after).is_some() || (h.after.is_none() && all.is_empty()) => 0,
                _ => match there(&h.after) {
                    Some(i) => last[i],
                    None => match (beyond(&h.before, true), beyond(&h.after, false)) {
                        (Some(i), _) => i,
                        (None, Some(i)) => last[i],
                        (None, None) => return true,
                    },
                },
            };
            let i = entries.len();
            entries.push(Some(h.entry.clone()));
            let then = next[follow];
            next.push(then);
            last.push(follow);
            (next[follow], last[then]) = (i, i);
            at.insert(h.entry.key.clone(), i);
            chain.insert(h.before.clone(), i);
            false
        });
        if pending.len() < waiting {
            further = false;
        } else if further {
            break;
        } else {
            further = true;
        }
    }
    let mut out = Vec::with_capacity(entries.len());
    let mut i = next[0];
    while i != 0 {
        out.extend(entries[i].take());
        i = next[i];
    }
    // What can still find its place stays: a neighbour's in the queue, or hidden itself.
    let mut live: HashSet<String> = at.into_keys().collect();
    live.extend(pending.iter().map(|h| h.entry.key.clone()));
    let lives = |k: &Option<String>| k.as_ref().is_some_and(|k| live.contains(k));
    pending.retain(|h| {
        let alone = h.before.is_none() && h.after.is_none() && all.is_empty();
        blocked(&h.entry.song_id) && (alone || lives(&h.before) || lives(&h.after))
    });
    (out, pending)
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
