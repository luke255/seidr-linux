//! When each frame's due: deadlines one after another, each met by the first refresh of the screen at it or just short of
//! it. Counted from the last frame instead, every frame waits for a whole number of refreshes: 36 a second on a 72 Hz
//! screen.

/// How much sooner than its deadline a refresh may be, in microseconds: they aren't perfectly even.
const EARLY: i64 = 1_700;
/// Presets put each frame into the next, so any faster and they'd zoom and fade too fast.
const MOST: f32 = 60.0;

/// What to aim for on a screen of `hz`, where the tuner's settled on at most `fps`.
pub fn target(fps: f32, hz: f32) -> f32 {
    let screen = if hz > 0.0 { hz } else { MOST };
    // 59.94 is as good as 60, and not something to be short of.
    if screen > 59.0 { fps.min(MOST) } else { fps.min(screen) }
}

#[derive(Clone, Copy, Debug)]
pub struct Pace {
    next: i64,
    step: i64,
}

impl Pace {
    pub fn new(fps: f32) -> Pace {
        Pace { next: 0, step: step(fps) }
    }

    pub fn set(&mut self, fps: f32) {
        self.step = step(fps);
    }

    /// Whether to draw at the refresh that's at `now`, in microseconds.
    pub fn due(&mut self, now: i64) -> bool {
        if now < self.next - EARLY {
            return false;
        }
        // Far behind, after a stall: on from now, with no catching up.
        self.next = if now - self.next > self.step { now + self.step } else { self.next + self.step };
        true
    }
}

fn step(fps: f32) -> i64 {
    (1e6 / f64::from(fps.max(1.0))) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(hz: f64, fps: f32) -> usize {
        let mut pace = Pace::new(fps);
        (0..(hz * 10.0) as i64).filter(|i| pace.due(1_000_000 + (*i as f64 * 1e6 / hz) as i64)).count() / 10
    }

    #[test]
    fn sixty_a_second_on_any_screen() {
        for hz in [60.0, 72.0, 90.0, 120.0, 144.0, 165.0] {
            assert!((59..=60).contains(&drawn(hz, 60.0)), "{} on {hz} Hz", drawn(hz, 60.0));
        }
        assert_eq!(drawn(60.0, 30.0), 30);
        assert!((49..=50).contains(&drawn(50.0, target(60.0, 50.0))));
        assert_eq!(
            (target(60.0, 144.0), target(30.0, 144.0), target(60.0, 59.94), target(60.0, 0.0)),
            (60.0, 30.0, 60.0, 60.0)
        );
    }

    #[test]
    fn nothing_is_caught_up_after_a_stall() {
        let mut pace = Pace::new(60.0);
        assert!(pace.due(1_000_000) && pace.due(2_000_000));
        assert!(!pace.due(2_010_000));
        assert!(pace.due(2_016_000) && !pace.due(2_020_000));
    }
}
