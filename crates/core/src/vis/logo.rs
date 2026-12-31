//! How the logos move with the music. [`Beat`] is the bass Seiðr's own swells on. [`LogoMotion`] is luke255's: its red, green
//! and blue circles are the bass, mids and treble, lowest to highest in light as in sound. Each swells and brightens by how
//! loud its band is, on a scale that's the same for every song, and stays where it is. When a quiet passage breaks into a
//! loud one the three fly apart, go once round each other and slam back together, each now with the band of the one before
//! it, clockwise.

use std::f32::consts::PI;

/// The logo's own measures: its circles, and how far their middles are from the white one.
pub const RADIUS: f32 = 231.4;
pub const CENTRE: f32 = 173.6;
const HOME: [[f32; 2]; 3] = [[-150.3, -86.8], [150.3, -86.8], [0.0, CENTRE]];
/// Nothing it draws is further than this from the middle.
pub const REACH: f32 = 700.0;
/// Half its height.
pub const HALF: f32 = 415.0;

/// Each circle's light with nothing in its band.
pub const REST: f32 = 0.55;
const SWELL: f32 = 0.16;
/// How much further out they fly.
const APART: f32 = 150.0;
const DROP_S: f32 = 1.8;
const LANDING_S: f32 = 0.9;
/// Drops are only special if they're rare.
const REST_S: f32 = 15.0;
const SETTLE_S: f32 = 4.0;
const DROP_RATIO: f32 = 1.6;
const SILENCE: f32 = 1e-3;

/// A one-pole low-pass's step, for a cut-off of `hz`: the same sound whatever the file's sample rate.
fn pole(hz: f32, rate: u32) -> f32 {
    1.0 - (-2.0 * PI * hz / rate as f32).exp()
}

fn ease(from: f32, to: f32, dt: f32, over: f32) -> f32 {
    to + (from - to) * (-dt / over).exp()
}

fn smooth(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mono(pcm: &[f32]) -> impl Iterator<Item = f32> {
    pcm.as_chunks::<2>().0.iter().map(|[l, r]| (l + r) * 0.5)
}

/// Jumps on a kick, and fades over a few tenths of a second.
#[derive(Debug)]
pub struct Beat {
    low: f32,
    usual: f32,
    now: f32,
}

impl Default for Beat {
    fn default() -> Beat {
        Beat { low: 0.0, usual: 1e-4, now: 0.0 }
    }
}

impl Beat {
    /// From 0 to 1, after `dt` more seconds, in which these were heard.
    pub fn step(&mut self, pcm: &[f32], rate: u32, dt: f32) -> f32 {
        if pcm.len() >= 2 && rate > 0 {
            let (by, mut sum) = (pole(154.0, rate), 0.0);
            for x in mono(pcm) {
                self.low += (x - self.low) * by;
                sum += self.low * self.low;
            }
            let energy = (sum / (pcm.len() / 2) as f32).sqrt();
            self.usual += (energy - self.usual) * (dt / 2.0).clamp(0.0, 1.0);
            let level = (energy / self.usual.max(1e-4) - 1.1).clamp(0.0, 1.5) / 1.5;
            self.now = self.now.max(level);
        }
        self.now = (self.now - dt * 2.5).max(0.0);
        self.now
    }
}

/// In the logo's own units, about its white middle, y down.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Circle {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    /// From 0 to 1.
    pub light: f32,
}

/// One circle's meter: still up to `from` dB, and full at `to`.
#[derive(Debug)]
struct Band {
    from: f32,
    to: f32,
    level: f32,
    swell: f32,
}

impl Band {
    fn new(from: f32, to: f32) -> Band {
        Band { from, to, level: 0.0, swell: 0.0 }
    }

    fn step(&mut self, dt: f32) {
        let db = 20.0 * self.level.max(1e-6).log10();
        let up = ((db - self.from) / (self.to - self.from)).clamp(0.0, 1.0);
        // Curved, so the loud moments stand out.
        let now = up * up.sqrt();
        self.swell = ease(self.swell, now, dt, if now > self.swell { 0.05 } else { 0.22 });
    }
}

#[derive(Debug)]
pub struct LogoMotion {
    /// Red, green and blue.
    pub circles: [Circle; 3],
    /// How much of the one gradient over all three to draw: it goes as they part.
    pub shade: f32,
    bands: [Band; 3],
    /// Two one-pole filters each, one after the other.
    low: [f32; 2],
    cut: [f32; 2],
    mid: [f32; 2],
    high: [f32; 2],
    // Spotting a drop: how loud it is, its latest peak, and what that's usually been.
    loud: f32,
    peak: f32,
    usual: f32,
    above: f32,
    heard: f32,
    silent: f32,
    rested: f32,
    /// Seconds into one.
    drop: Option<f32>,
    /// How many there have been, of three: circle `i` has band `i` less this.
    turns: usize,
    /// The white it lands in, fading.
    landing: f32,
}

impl Default for LogoMotion {
    fn default() -> LogoMotion {
        let mut motion = LogoMotion {
            circles: [Circle::default(); 3],
            shade: 1.0,
            // From thirty songs of all sorts: each begins a little under its band's usual level, and is full at its loudest
            // twentieth. There's far less of the higher sounds.
            bands: [Band::new(-27.0, -10.0), Band::new(-27.0, -14.0), Band::new(-42.0, -27.0)],
            low: [0.0; 2],
            cut: [0.0; 2],
            mid: [0.0; 2],
            high: [0.0; 2],
            loud: 0.0,
            peak: 0.0,
            usual: 0.0,
            above: 0.0,
            heard: 0.0,
            silent: 0.0,
            rested: REST_S,
            drop: None,
            turns: 0,
            landing: 0.0,
        };
        motion.place();
        motion
    }
}

impl LogoMotion {
    pub fn is_dropping(&self) -> bool {
        self.drop.is_some()
    }

    /// On by `dt` seconds, in which these were heard.
    pub fn step(&mut self, pcm: &[f32], rate: u32, dt: f32) {
        if pcm.len() >= 2 && rate > 0 {
            self.listen(pcm, rate);
        }
        self.bands.iter_mut().for_each(|b| b.step(dt));
        self.landing = (self.landing - dt / LANDING_S).max(0.0);
        if let Some(at) = &mut self.drop {
            *at += dt;
            if *at >= DROP_S {
                self.drop = None;
                self.landing = 1.0;
                self.turns = (self.turns + 1) % 3;
            }
        }
        self.place();
    }

    fn listen(&mut self, pcm: &[f32], rate: u32) {
        let [a_low, a_cut, a_top, a_high] = [150.0, 250.0, 2500.0, 4000.0].map(|hz| pole(hz, rate));
        let (mut all, mut sums) = (0.0, [0.0; 3]);
        for x in mono(pcm) {
            self.low[0] += (x - self.low[0]) * a_low;
            self.low[1] += (self.low[0] - self.low[1]) * a_low;
            self.cut[0] += (x - self.cut[0]) * a_cut;
            let m1 = x - self.cut[0];
            self.cut[1] += (m1 - self.cut[1]) * a_cut;
            let m2 = m1 - self.cut[1];
            self.mid[0] += (m2 - self.mid[0]) * a_top;
            self.mid[1] += (self.mid[0] - self.mid[1]) * a_top;
            self.high[0] += (x - self.high[0]) * a_high;
            let h1 = x - self.high[0];
            self.high[1] += (h1 - self.high[1]) * a_high;
            let h2 = h1 - self.high[1];
            all += x * x;
            for (sum, v) in sums.iter_mut().zip([self.low[1], self.mid[1], h2]) {
                *sum += v * v;
            }
        }
        let frames = (pcm.len() / 2) as f32;
        for (band, sum) in self.bands.iter_mut().zip(sums) {
            band.level = (sum / frames).sqrt();
        }
        self.watch((all / frames).sqrt(), frames / rate as f32);
    }

    /// Whether this is the moment a quiet passage breaks into a loud one.
    fn watch(&mut self, level: f32, dt: f32) {
        self.rested += dt;
        if level < SILENCE {
            self.silent += dt;
            // A breath before it is part of it. A pause isn't, or every Play would be one.
            if self.silent > 1.0 {
                (self.heard, self.loud, self.peak, self.usual, self.above) = (0.0, 0.0, 0.0, 0.0, 0.0);
                return;
            }
        } else {
            self.silent = 0.0;
        }
        self.loud = ease(self.loud, level, dt, 0.15);
        // By its peaks: between a few kicks it's quiet too, and each isn't a drop.
        self.peak = self.loud.max(self.peak * (-dt).exp());
        if self.heard < SETTLE_S {
            self.usual = self.usual.max(self.peak);
        }
        self.heard += dt;
        self.above = if self.loud > self.usual * DROP_RATIO { self.above + dt } else { 0.0 };
        if self.heard > SETTLE_S && self.above > 0.08 && self.rested > REST_S && self.drop.is_none() {
            (self.drop, self.rested, self.above) = (Some(0.0), 0.0, 0.0);
        }
        self.usual = ease(self.usual, self.peak, dt, 3.0);
    }

    fn place(&mut self) {
        // `over`: how far each circle has gone over to its next band.
        let (mut apart, mut turn, mut over) = (0.0, 0.0f32, 0.0);
        if let Some(at) = self.drop {
            let u = (at / DROP_S).clamp(0.0, 1.0);
            // Out in a burst, round, and back faster and faster.
            let back = ((u - 0.6) / 0.4).clamp(0.0, 1.0);
            apart = smooth(u / 0.3) * (1.0 - back * back * back);
            turn = 2.0 * PI * smooth(u);
            over = smooth(u);
        }
        self.shade = 1.0 - apart;
        let (sin, cos) = turn.sin_cos();
        let reach = 1.0 + APART * apart / CENTRE;
        for (i, (circle, home)) in self.circles.iter_mut().zip(HOME).enumerate() {
            let [now, next] = [3, 2].map(|on| self.bands[(i + on - self.turns) % 3].swell);
            let swell = now + (next - now) * over;
            let [x, y] = home.map(|v| v * reach);
            *circle = Circle {
                x: x * cos - y * sin,
                y: x * sin + y * cos,
                radius: RADIUS * (1.0 + SWELL * swell),
                // Eased as its size is: it swells rather than flashes, which hurts some people.
                light: (REST + (1.0 - REST) * swell).max(0.85 * apart).max(self.landing).clamp(0.0, 1.0),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TAU: f64 = std::f64::consts::TAU;

    #[derive(Default)]
    struct Desk {
        motion: LogoMotion,
        at: u64,
    }

    impl Desk {
        /// `sound` is given seconds since the start.
        fn play_at(
            &mut self,
            seconds: f32,
            (rate, fps): (u32, u32),
            sound: impl Fn(f64) -> f64,
            mut each: impl FnMut(&LogoMotion),
        ) {
            for _ in 0..(seconds * fps as f32) as u32 {
                let pcm: Vec<f32> = (0..rate / fps)
                    .flat_map(|_| {
                        let v = sound(self.at as f64 / f64::from(rate)) as f32;
                        self.at += 1;
                        [v, v]
                    })
                    .collect();
                self.motion.step(&pcm, rate, 1.0 / fps as f32);
                each(&self.motion);
            }
        }

        fn play(&mut self, seconds: f32, sound: impl Fn(f64) -> f64) {
            self.play_at(seconds, (48_000, 60), sound, |_| {});
        }

        /// The brightest each circle got.
        fn brightest(&mut self, rate: u32, sound: impl Fn(f64) -> f64) -> [f32; 3] {
            let mut most = [0.0f32; 3];
            self.play_at(4.0, (rate, 60), &sound, |_| {});
            self.play_at(4.0, (rate, 60), &sound, |m| {
                most.iter_mut().zip(m.circles).for_each(|(most, c)| *most = most.max(c.light));
            });
            most
        }
    }

    fn tone(hz: f64, t: f64) -> f64 {
        (TAU * hz * t).sin()
    }

    /// A short burst every half second.
    fn pulse(hz: f64, t: f64) -> f64 {
        tone(hz, t) * (-(t % 0.5) * 14.0).exp()
    }

    // LogoMotionTest
    #[test]
    fn its_a_fixed_meter_whatever_came_before() {
        let (mut loud, mut quiet) = (Desk::default(), Desk::default());
        loud.play(6.0, |t| 0.6 * tone(55.0, t));
        quiet.play(6.0, |t| 0.06 * tone(55.0, t));
        assert!(loud.motion.circles[0].light > quiet.motion.circles[0].light + 0.2);
        loud.play(3.0, |t| 0.15 * tone(55.0, t));
        quiet.play(3.0, |t| 0.15 * tone(55.0, t));
        // Louder than it had been was a drop, so the bass may be another circle's by now.
        let [loud, quiet] = [loud, quiet].map(|d| d.motion.circles.iter().fold(0.0f32, |most, c| most.max(c.light)));
        assert!((loud - quiet).abs() < 0.02);
    }

    #[test]
    fn silence_is_the_plain_logo_still() {
        let mut desk = Desk::default();
        let still = desk.motion.circles;
        desk.play(2.0, |_| 0.0);
        assert_eq!((desk.motion.circles, desk.motion.shade), (still, 1.0));
        assert!((still[0].x.hypot(still[0].y) - CENTRE).abs() < 0.1 && still[0].light == REST);
    }

    #[test]
    fn each_band_lights_its_own_circle_at_any_sample_rate() {
        for rate in [44_100, 48_000, 96_000, 192_000] {
            for (i, hz) in [55.0, 800.0, 8_000.0].into_iter().enumerate() {
                let most = Desk::default().brightest(rate, |t| 0.4 * pulse(hz, t));
                for (j, light) in most.into_iter().enumerate() {
                    let right = if i == j { light > REST + 0.12 } else { light < REST + 0.05 };
                    assert!(right, "{hz} Hz at {rate}: {most:?}");
                }
            }
        }
    }

    #[test]
    fn all_three_at_once_is_white_in_the_middle() {
        let all = |t| 1.2 * pulse(55.0, t) + 0.8 * pulse(800.0, t) + 0.3 * pulse(8_000.0, t);
        let most = Desk::default().brightest(48_000, all);
        assert!(most.iter().all(|light| *light > 0.8), "{most:?}");
    }

    #[test]
    fn a_steady_beat_or_music_after_a_pause_isnt_a_drop() {
        let mut desk = Desk::default();
        let none = |m: &LogoMotion| assert!(!m.is_dropping());
        desk.play_at(20.0, (48_000, 60), |t| 0.5 * pulse(55.0, t), none);
        desk.play_at(3.0, (48_000, 60), |_| 0.0, none);
        desk.play_at(10.0, (48_000, 60), |t| 0.8 * tone(200.0, t), none);
    }

    #[test]
    fn the_circles_stay_where_they_are_however_hard_it_hits() {
        let mut desk = Desk::default();
        let home = desk.motion.circles;
        let sound = |t| 0.5 * pulse(55.0, t) + 0.2 * pulse(8_000.0, t);
        desk.play_at(8.0, (48_000, 60), sound, |m| {
            assert!(m.circles.iter().zip(home).all(|(c, h)| (c.x - h.x).abs() < 0.01 && (c.y - h.y).abs() < 0.01));
        });
    }

    #[test]
    fn quiet_breaking_into_loud_is_one_drop_which_lands_back_in_place() {
        let (mut desk, mut drops, mut was, mut furthest) = (Desk::default(), 0, false, 0.0f32);
        let mut count = |m: &LogoMotion| {
            drops += u32::from(m.is_dropping() && !was);
            was = m.is_dropping();
            furthest = m.circles.iter().fold(furthest, |f, c| f.max(c.x.hypot(c.y) + c.radius));
            drops
        };
        desk.play_at(8.0, (48_000, 60), |t| 0.1 * tone(400.0, t), |m| assert_eq!(count(m), 0));
        let loud = |t| 0.4 * tone(55.0, t) + 0.3 * tone(400.0, t);
        desk.play_at(10.0, (48_000, 60), loud, |m| _ = count(m));
        desk.play_at(4.0, (48_000, 60), |_| 0.0, |m| _ = count(m));
        assert_eq!(drops, 1);
        assert!(furthest > 500.0 && furthest + 5.0 < REACH, "{furthest}");
        let red = desk.motion.circles[0];
        assert!((red.x + 150.3).abs() < 1.0 && (red.y + 86.8).abs() < 1.0);
    }

    #[test]
    fn each_drop_hands_every_circles_band_on_clockwise() {
        let mut desk = Desk::default();
        // Red, green, blue is clockwise: the bass goes from one to the next, and then round again.
        for bass in [0, 1, 2, 0] {
            desk.play(8.0, |t| 0.04 * tone(55.0, t));
            assert!(!desk.motion.is_dropping());
            let mut was = desk.motion.circles;
            desk.play_at(
                12.0,
                (48_000, 60),
                |t| 0.5 * tone(55.0, t),
                |m| {
                    // It goes over smoothly, with no jump in size.
                    assert!(m.circles.iter().zip(was).all(|(c, w)| (c.radius - w.radius).abs() < 12.0));
                    was = m.circles;
                },
            );
            let light = desk.motion.circles.map(|c| c.light);
            assert!((0..3).all(|i| (light[i] > 0.9) == (i == (bass + 1) % 3)), "{bass}: {light:?}");
        }
    }

    #[test]
    fn a_breath_before_the_drop_doesnt_hide_it() {
        let (mut desk, mut dropped) = (Desk::default(), false);
        desk.play(8.0, |t| 0.1 * tone(400.0, t));
        desk.play(0.5, |_| 0.0);
        desk.play_at(1.0, (48_000, 60), |t| 0.5 * tone(55.0, t), |m| dropped |= m.is_dropping());
        assert!(dropped);
    }

    #[test]
    fn it_moves_alike_at_30_and_60_frames_a_second() {
        let (mut fast, mut slow) = (Desk::default(), Desk::default());
        fast.play(6.0, |t| 0.5 * pulse(55.0, t));
        slow.play_at(6.0, (48_000, 30), |t| 0.5 * pulse(55.0, t), |_| {});
        assert!((fast.motion.circles[0].radius - slow.motion.circles[0].radius).abs() < 8.0);
    }

    // VIS-098
    #[test]
    fn the_beat_is_the_bass_and_fades() {
        let hear = |hz: f64, rate: u32| {
            let (mut beat, mut most) = (Beat::default(), 0.0f32);
            for i in 0..240 {
                let from = i * rate as usize / 60;
                let at = |k: usize| 0.5 * pulse(hz, (from + k) as f64 / f64::from(rate)) as f32;
                let pcm: Vec<_> = (0..rate as usize / 60).flat_map(|k| [at(k); 2]).collect();
                let now = beat.step(&pcm, rate, 1.0 / 60.0);
                most = if i > 60 { most.max(now) } else { most };
            }
            (0..24).for_each(|_| _ = beat.step(&[], rate, 1.0 / 60.0));
            assert_eq!(beat.now, 0.0);
            most
        };
        let (at_48, at_192) = (hear(55.0, 48_000), hear(55.0, 192_000));
        assert!(at_48 > 0.7 && (at_48 - at_192).abs() < 0.05, "{at_48} {at_192}");
    }
}
