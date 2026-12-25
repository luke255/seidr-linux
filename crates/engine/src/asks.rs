//! What this device asks of another that has the queue: by the songs' keys, numbered, and said again until it's done. For
//! somebody else's queue (`sharing`) and for another of this person's own devices (`own`).

use seidr_core::connect::{QueueEntry, RemoteOp};
use seidr_core::queue::Queue;
use seidr_core::share::rules::by_key;
use seidr_core::share::{NumberedOp, ShareOp};

use crate::remote::repeat_of;

/// Asked, and not done yet as far as anybody knows here.
#[derive(Default)]
pub(crate) struct Asked {
    seq: i64,
    pub ops: Vec<NumberedOp>,
}

impl Asked {
    /// Its number.
    pub fn add(&mut self, op: ShareOp) -> i64 {
        // Only the last level counts, unless each press does.
        if matches!(op, ShareOp::Volume { step: 0, .. }) {
            self.ops.retain(|o| !matches!(o.o, ShareOp::Volume { step: 0, .. }));
        }
        self.seq += 1;
        self.ops.push(NumberedOp { n: self.seq, o: op });
        self.seq
    }

    /// Everything up to `ack` is done. Whether there was any.
    pub fn done(&mut self, ack: i64) -> bool {
        let had = self.ops.len();
        self.ops.retain(|o| o.n > ack);
        had != self.ops.len()
    }
}

/// `op` as the other device is asked for it, with the queue as it was `before`: at most `most` songs, and none that's kept
/// `out`. Empty if there's nothing left to ask.
pub(crate) fn said(op: &RemoteOp, before: &Queue, most: usize, out: impl Fn(&str) -> bool) -> Vec<ShareOp> {
    let entries: Vec<QueueEntry> = before.entries().iter().map(|e| QueueEntry::clone(e)).collect();
    let current = before.at().and_then(|at| i32::try_from(at).ok()).unwrap_or(0);
    let Some(mut said) = by_key(op, &entries, current, most) else { return vec![] };
    if let ShareOp::Set { entries, .. } | ShareOp::Add { entries, .. } = &mut said {
        entries.retain(|e| !out(&e.song_id));
        if entries.is_empty() {
            return vec![];
        }
    }
    let mut all = vec![said];
    if let RemoteOp::SetQueue { play, repeat, .. } = op {
        // Which it hasn't room for.
        let repeat = repeat.filter(|r| repeat_of(*r) != Some(before.repeat));
        all.extend(repeat.map(|mode| ShareOp::Repeat { mode }));
        all.extend(play.map(|play| ShareOp::Play { play }));
    }
    all
}
