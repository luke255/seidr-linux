//! Where a song is, for what moves with it at every frame. The player's own answer is read at a slightly different point in
//! each frame, and that shows as judder: so this goes by the frames, drifts towards the player's, and jumps only when they're
//! far apart, as after a seek.

/// Seconds apart that's a seek.
const FAR: f64 = 0.25;
/// How much of the difference goes at each frame.
const DRIFT: f64 = 0.03;

#[derive(Debug, Default)]
pub struct SongClock(Option<(i64, f64)>);

impl SongClock {
    /// `frame` is the frame's time in microseconds; `player` where the player says it is, in seconds.
    pub fn at(&mut self, frame: i64, player: f64) -> f64 {
        let by_frames = self.0.map(|(was, at)| at + (frame - was) as f64 / 1e6);
        let at = match by_frames {
            Some(at) if (player - at).abs() <= FAR => at + (player - at) * DRIFT,
            _ => player,
        };
        self.0 = Some((frame, at));
        at
    }

    /// It isn't playing: the next one starts afresh.
    pub fn stop(&mut self) {
        self.0 = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_goes_evenly_and_jumps_only_for_a_seek() {
        let mut clock = SongClock::default();
        assert_eq!(clock.at(0, 10.0), 10.0);
        let mut last = 10.0;
        for i in 1..600 {
            // The player's answer wobbles by 20 ms.
            let wobble = if i % 2 == 0 { 0.02 } else { -0.02 };
            let at = clock.at(i * 16_667, 10.0 + i as f64 * 0.016_667 + wobble);
            assert!((at - last - 0.016_667).abs() < 0.002, "{i}");
            last = at;
        }
        assert_eq!(clock.at(600 * 16_667, 95.0), 95.0);
        clock.stop();
        assert_eq!(clock.at(700 * 16_667, 95.1), 95.1);
    }
}
