//! Fades: a level that moves evenly from 0 to 1 and back, and is squared for the volume, which is how a fade sounds even.

/// Seconds, each of them.
pub const PLAY: f32 = 0.25;
pub const PAUSE: f32 = 0.25;
/// Leaving a song for another, and arriving at it.
pub const LEAVE: f32 = 0.15;
pub const ARRIVE: f32 = 0.2;
/// Too short to be a fade: only so that a cut doesn't click.
pub const CUT: f32 = 0.005;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fade {
    level: f32,
    to: f32,
    /// A whole fade's length: one that starts half-way takes half as long.
    secs: f32,
}

impl Default for Fade {
    /// Silent.
    fn default() -> Fade {
        Fade { level: 0.0, to: 0.0, secs: CUT }
    }
}

impl Fade {
    /// Goes to `to` from wherever it is.
    pub fn go(&mut self, to: f32, secs: f32) {
        self.to = to;
        self.secs = secs;
    }

    /// Starts again from silence.
    pub fn rise(&mut self, secs: f32) {
        *self = Fade { level: 0.0, to: 1.0, secs };
    }

    pub fn silence(&mut self) {
        *self = Fade::default();
    }

    /// It's got to silence, and is staying there.
    pub fn silent(&self) -> bool {
        self.level == 0.0 && self.to == 0.0
    }

    /// Steady.
    pub fn there(&self) -> bool {
        self.level == self.to
    }

    /// The volume of the next frame at `rate`.
    pub fn next(&mut self, rate: u32) -> f32 {
        if self.level != self.to {
            let step = 1.0 / (self.secs * rate as f32).max(1.0);
            self.level =
                if self.level < self.to { (self.level + step).min(self.to) } else { (self.level - step).max(self.to) };
        }
        self.level * self.level
    }
}
