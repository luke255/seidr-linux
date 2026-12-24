//! The volume of a device others play on, as they see and change it. Usually it's level for level. One that plays through
//! a receiver over HDMI may ignore levels and only take presses up and down (Android TV over ARC; a PC's HDMI output, if
//! its sound server says so): then a level that's asked for becomes one press that way, paced so the receiver keeps up.
//!
//! [`VolumeRules::shown`] is what others are told, [`VolumeRules::ask`] what to do about what they ask, and
//! [`StepPacer`] when to send each press. Times are any steady clock's, in ms.

/// Told to others when the real level can't be known: the middle, so there's room to ask for either way.
pub const STAND_IN: i32 = 50;
pub const STAND_IN_MAX: i32 = 100;
const SETTLE_MS: i64 = 3_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Arc,
    Hdmi,
    Other,
}

/// What the sound comes out of. `kind` is whatever tells one output from another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Output {
    pub kind: i32,
    pub link: Link,
}

/// `steps_only`: a level can't be set, only nudged, and `level` may be a stand-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shown {
    pub level: i32,
    pub max: i32,
    pub steps_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Level(i32),
    Step { up: bool },
    None,
}

#[derive(Debug, Clone)]
pub struct VolumeRules {
    followed: bool,
    learned: bool,
    output: Option<Output>,
    since: i64,
    last: i32,
    /// The level has moved by itself on this output, so it's the receiver's own.
    follows: bool,
    /// This HDMI output ignored a level, so it only takes steps.
    deaf: bool,
}

impl VolumeRules {
    /// `followed`: this device's receiver has reported its level before, so it's believed from the start.
    pub fn new(followed: bool) -> VolumeRules {
        VolumeRules { followed, learned: false, output: None, since: 0, last: -1, follows: false, deaf: false }
    }

    /// True once, when a receiver is first seen reporting its level: remember it for next time.
    pub fn learned(&mut self) -> bool {
        std::mem::take(&mut self.learned)
    }

    fn steps_only(&self, o: Output) -> bool {
        o.link == Link::Arc || (self.output == Some(o) && self.deaf)
    }

    pub fn shown(&mut self, o: Output, level: i32, max: i32, now: i64) -> Shown {
        if self.output != Some(o) {
            let follows = self.followed && o.link == Link::Arc;
            *self = VolumeRules { output: Some(o), since: now, last: -1, follows, deaf: false, ..*self };
        }
        if !self.steps_only(o) {
            return Shown { level, max, steps_only: false };
        }
        // Each output has a level of its own, and the two are read apart: a change just after a switch means nothing.
        if now.saturating_sub(self.since) >= SETTLE_MS && level != self.last && self.last >= 0 && !self.follows {
            self.follows = true;
            if o.link == Link::Arc {
                self.followed = true;
                self.learned = true;
            }
        }
        self.last = level;
        if self.follows {
            Shown { level, max, steps_only: true }
        } else {
            Shown { level: STAND_IN, max: STAND_IN_MAX, steps_only: true }
        }
    }

    /// What to do about someone asking for `asked`, or for a press one way or the other (`pressed`), having been told
    /// `told`. Android 1.16 and earlier send just a level even for a press; a step too few beats a receiver at full blast.
    pub fn ask(&self, o: Output, asked: i32, pressed: i32, told: i32, level: i32, max: i32) -> Action {
        if self.steps_only(o) {
            if pressed != 0 {
                Action::Step { up: pressed > 0 }
            } else if asked > told || (asked == told && asked >= max) {
                Action::Step { up: true }
            } else if asked < told || asked <= 0 {
                Action::Step { up: false }
            } else {
                Action::None
            }
        } else if o.link == Link::Hdmi && asked == level && (asked >= max || asked <= 0) {
            // Already at an end, for all we know: it may be an output that only takes steps.
            Action::Step { up: asked > 0 }
        } else {
            Action::Level(asked.min(max).max(0))
        }
    }

    /// After setting `asked`, with the level `before` and `after`: the press to send instead (true: up) if an HDMI output
    /// ignored it.
    pub fn did_set(&mut self, o: Output, asked: i32, before: i32, after: i32) -> Option<bool> {
        if o.link != Link::Hdmi || asked == before || after != before {
            return None;
        }
        if self.output == Some(o) {
            self.deaf = true;
            self.last = after;
        }
        Some(asked > before)
    }
}

/// Measured with a real receiver: at this gap it stops with the presses; at 120 ms it ran on for a second.
pub const GAP_MS: i64 = 200;
/// Its answer is in by now.
pub const ANSWER_MS: i64 = 350;

/// Presses for a receiver, as fast as it keeps up with and no faster. While a key's held only its latest press waits, so
/// the volume stops when the key's let go.
#[derive(Debug, Clone)]
pub struct StepPacer {
    waiting: Option<bool>,
    last: i64,
    settled: i32,
}

impl Default for StepPacer {
    fn default() -> StepPacer {
        StepPacer { waiting: None, last: -ANSWER_MS, settled: 0 }
    }
}

impl StepPacer {
    /// A press at `now`. How long until [`StepPacer::take`]; None if that's already coming.
    pub fn press(&mut self, up: bool, now: i64) -> Option<i64> {
        let coming = self.waiting.replace(up).is_some();
        (!coming).then(|| self.last.saturating_add(GAP_MS).saturating_sub(now).clamp(0, GAP_MS))
    }

    /// Time to send one: which way. `level` is the system's, just before.
    pub fn take(&mut self, level: i32, now: i64) -> Option<bool> {
        let up = self.waiting.take()?;
        self.settled = level;
        self.last = now;
        Some(up)
    }

    /// The receiver's level, as far as it's known, when the system says `level`: until it's answered, the last that had
    /// settled.
    pub fn level(&self, level: i32, now: i64) -> i32 {
        if now.saturating_sub(self.last) < ANSWER_MS { self.settled } else { level }
    }
}
