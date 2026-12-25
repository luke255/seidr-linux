//! Holds the visualiser at its frame rate by trading quality for it as it goes, on a ladder ([`LEVELS`]): a finer mesh than
//! usual, for a computer with room to spare; then blends between presets, which draw two at once; then the size it's drawn
//! at; then the mesh again.
//!
//! Every half second it looks at the frame rate there was. Short of it, it drops at once to the level that rate predicts, if
//! cost follows the number of pixels. Steady, it tries one level up, and a try that costs frames is taken back and is as far
//! as this preset goes, so each stutters at most once for each level. A drop that gains next to nothing means the pixels
//! aren't what costs (a preset's own sums can be): the quality comes back and stays, at whatever rate that gives. A new
//! preset starts where the last ones settled.
//!
//! Favour quality first halves the frame rate, with everything else as it was, and only then goes down the ladder.
//!
//! Linux's own: [`Autotune::cost`]. A graphics card does one thing at a time, so a preset that takes four frames to draw one
//! holds up the whole desktop. Two of those in a row are enough: it doesn't wait for the half second.

use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
    /// Of the full size, each way.
    pub scale: f32,
    pub mesh: u32,
    /// Blends from one preset to the next, rather than cutting.
    pub blends: bool,
}

impl Level {
    pub fn mesh_high(&self) -> u32 {
        self.mesh * 3 / 4
    }
}

const fn level(scale: f32, mesh: u32, blends: bool) -> Level {
    Level { scale, mesh, blends }
}

/// The best first.
pub const LEVELS: [Level; 12] = [
    level(1.0, 64, true),
    level(1.0, 48, true),
    level(1.0, 32, true),
    level(1.0, 32, false),
    level(0.85, 32, false),
    level(0.72, 32, false),
    level(0.6, 32, false),
    level(0.5, 32, false),
    level(0.42, 24, false),
    level(0.35, 24, false),
    level(0.3, 16, false),
    level(0.25, 16, false),
];

/// A quality, held at a frame rate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rung {
    pub level: Level,
    pub fps: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    None,
    Level,
    TooHeavy,
}

const MS: u64 = 1_000_000;
const WINDOW: u64 = 500 * MS;
const SETTLE: u64 = 400 * MS;
/// The first moments cost more: shaders compile, and everything over it is laid out.
const STARTUP: u64 = 1500 * MS;
const PROBE_WAIT: u64 = 1500 * MS;
const PROBE_TRIAL: u64 = 1500 * MS;
/// Long enough to have found its level.
const OUTCOME: u64 = 10_000 * MS;
const SETTLED: usize = 9;
const HEAVY: u64 = 4000 * MS;
const HALVES_FROM: f32 = 31.0;
/// A frame that takes this many times what it may is one that holds up everything else.
const FAR_OVER: f32 = 1.5;

/// The ladder, the best rung first.
pub fn ladder(target: f32, quality_first: bool) -> Vec<Rung> {
    let at = |fps: f32| LEVELS.map(|level| Rung { level, fps });
    if !quality_first || target <= HALVES_FROM {
        return at(target).to_vec();
    }
    std::iter::once(Rung { level: LEVELS[0], fps: target }).chain(at(target / 2.0)).collect()
}

/// Told of each frame as it's drawn, in ns on any clock that only goes forward.
pub struct Autotune {
    start: usize,
    target: f32,
    quality_first: bool,
    ladder: Vec<Rung>,
    level: usize,
    fps: f32,
    /// What the last change went by.
    basis: f32,
    last: Option<u64>,
    window: Option<u64>,
    frames: u32,
    settle_until: u64,
    good_since: u64,
    /// As far up as this preset may try.
    ceiling: usize,
    /// While a level's on trial, the one it was tried from, and since when.
    probe: Option<(usize, u64)>,
    bottom_since: Option<u64>,
    /// In a row that were a little short: one alone is a hitch.
    mildly_short: u32,
    preset_since: u64,
    heavy: bool,
    /// What the last drop left, and the rate there, until it's proved itself.
    dropped: Option<(usize, f32)>,
    /// Dropping doesn't help this preset.
    stuck: bool,
    /// Where the last ones ended up, the newest last.
    settled: VecDeque<usize>,
    /// Frames in a row that took far too long.
    slow: u32,
}

impl Autotune {
    pub fn new(start: usize, target: f32, quality_first: bool) -> Autotune {
        let ladder = ladder(target, quality_first);
        Autotune {
            start,
            target,
            quality_first,
            level: start.min(ladder.len() - 1),
            ladder,
            fps: 0.0,
            basis: 0.0,
            last: None,
            window: None,
            frames: 0,
            settle_until: 0,
            good_since: 0,
            ceiling: 0,
            probe: None,
            bottom_since: None,
            mildly_short: 0,
            preset_since: 0,
            heavy: false,
            dropped: None,
            stuck: false,
            settled: VecDeque::new(),
            slow: 0,
        }
    }

    pub fn is_quality_first(&self) -> bool {
        self.quality_first
    }

    /// The best it's to hold.
    pub fn target(&self) -> f32 {
        self.target
    }

    /// Which rung it's on.
    pub fn level(&self) -> usize {
        self.level
    }

    pub fn now(&self) -> Level {
        self.ladder[self.level].level
    }

    /// The frame rate to keep to now: the target, or half of it.
    pub fn pace(&self) -> f32 {
        self.ladder[self.level].fps
    }

    /// Evened out over about a quarter of a second, to show.
    pub fn fps(&self) -> f32 {
        self.fps
    }

    pub fn basis(&self) -> f32 {
        self.basis
    }

    /// Starts one at the level it's `known` to run at, else where this computer usually is, not where the last one, which
    /// may have been heavy, left off. Whether that's another level.
    pub fn preset_changed(&mut self, now: u64, known: Option<usize>) -> bool {
        if let Some(at) = self.outcome(now) {
            self.settled.push_back(at);
            if self.settled.len() > SETTLED {
                self.settled.pop_front();
            }
        }
        let next = known.unwrap_or_else(|| self.usual()).min(self.ladder.len() - 1);
        let changed = next != self.level;
        self.level = next;
        self.preset_since = now;
        self.heavy = false;
        self.afresh(now);
        changed
    }

    /// Another frame rate to hold: everything's judged afresh, from the top.
    pub fn retarget(&mut self, target: f32, now: u64) {
        self.target = target;
        self.ladder = ladder(target, self.quality_first);
        (self.start, self.level) = (0, 0);
        self.settled.clear();
        self.afresh(now);
    }

    fn afresh(&mut self, now: u64) {
        self.dropped = None;
        self.stuck = false;
        self.probe = None;
        self.ceiling = 0;
        self.bottom_since = None;
        self.settle(now);
    }

    /// A frame was drawn.
    pub fn frame(&mut self, now: u64) -> Change {
        match self.last {
            Some(last) => {
                let since = now.saturating_sub(last).clamp(1, 500 * MS) as f32;
                let instant = 1e9 / since;
                let share = (since / 250e6).min(1.0);
                self.fps = if self.fps == 0.0 { instant } else { self.fps + (instant - self.fps) * share };
            }
            None => self.settle_until = self.settle_until.max(now + STARTUP),
        }
        self.last = Some(now);
        if now < self.settle_until {
            return Change::None;
        }
        let Some(window) = self.window else {
            (self.window, self.frames) = (Some(now), 0);
            return Change::None;
        };
        self.frames += 1;
        let elapsed = now - window;
        if elapsed < WINDOW {
            return Change::None;
        }
        let fps = (f64::from(self.frames) * 1e9 / elapsed as f64) as f32;
        (self.window, self.frames) = (Some(now), 0);
        let target = self.pace();
        // A frame missed now and then is fine.
        let short = fps < target * 0.94;

        if let Some((from, since)) = self.probe {
            if short {
                self.ceiling = from;
                self.level = from;
                self.probe = None;
                return self.changed(now, fps);
            }
            if now - since >= PROBE_TRIAL {
                self.probe = None;
            }
            return Change::None;
        }
        if short {
            self.good_since = now;
            // A little short counts once it lasts, and far too short at once.
            if fps >= target * 0.85 {
                self.mildly_short += 1;
                if self.mildly_short < 2 {
                    return Change::None;
                }
            }
            return self.drop(now, fps);
        }
        self.mildly_short = 0;
        self.dropped = None;
        self.bottom_since = None;
        if self.level > self.ceiling && now - self.good_since >= PROBE_WAIT {
            self.probe = Some((self.level, now));
            self.level -= 1;
            return self.changed(now, fps);
        }
        Change::None
    }

    fn drop(&mut self, now: u64, fps: f32) -> Change {
        let target = self.pace();
        if let Some((from, before)) = self.dropped
            && fps < before * 1.08
        {
            self.level = from;
            self.dropped = None;
            self.stuck = true;
            return self.changed(now, fps);
        }
        if self.stuck || self.level == self.ladder.len() - 1 {
            // Nothing left to give. A few seconds more before it's called too heavy.
            let since = *self.bottom_since.get_or_insert(now);
            if fps < target * 0.75 && now - since >= HEAVY {
                self.heavy = true;
                return Change::TooHeavy;
            }
            return Change::None;
        }
        if self.ladder[self.level + 1].fps < target {
            // Half the frames, and nothing else yet. It can't be judged as a drop in quality is: there are fewer either way.
            self.level += 1;
            self.dropped = None;
            return self.changed(now, fps);
        }
        self.dropped = Some((self.level, fps));
        self.level = self.fit(fps).max(self.level + 1);
        self.changed(now, fps)
    }

    /// It was out of sight for a while, which says nothing of how fast it draws.
    pub fn resumed(&mut self, now: u64) {
        self.settle(now);
        self.last = None;
        self.bottom_since = None;
        self.probe = self.probe.map(|(from, _)| (from, now));
    }

    /// How long the frame took to draw, in seconds, after [`Self::frame`]. Two in a row that would hold up the desktop make
    /// it drop at once.
    pub fn cost(&mut self, now: u64, took: f32) -> Change {
        self.slow = if took > FAR_OVER / self.pace() { self.slow + 1 } else { 0 };
        // Below, only time can tell.
        if self.slow < 2 || self.stuck || self.level == self.ladder.len() - 1 || self.dropped.is_some() {
            return Change::None;
        }
        self.slow = 0;
        if let Some((from, _)) = self.probe.take() {
            self.ceiling = from;
            self.level = from;
            return self.changed(now, 1.0 / took);
        }
        self.drop(now, 1.0 / took)
    }

    /// The best rung that should hold its rate, if cost follows the number of pixels.
    fn fit(&self, fps: f32) -> usize {
        let cost = 1.0 / f64::from(fps);
        let scale = f64::from(self.now().scale);
        let fits = |rung: &Rung| {
            let by = f64::from(rung.level.scale) / scale;
            // A blend draws two.
            let share = if rung.level.blends { 0.5 } else { 1.0 };
            cost * by * by <= share * 0.9 / f64::from(rung.fps)
        };
        self.ladder.iter().position(fits).unwrap_or(self.ladder.len() - 1)
    }

    /// Where this computer usually is: the median of where the last presets ended up, so that neither those too heavy for it
    /// nor the odd one that costs a lot count for much. Before any have, where it began.
    pub fn usual(&self) -> usize {
        let mut all: Vec<_> = self.settled.iter().copied().collect();
        all.extend(self.last.and_then(|last| self.outcome(last)));
        all.sort_unstable();
        all.get(all.len() / 2).copied().unwrap_or(self.start)
    }

    /// Where this one ended up, if it's run long enough to say.
    fn outcome(&self, now: u64) -> Option<usize> {
        let long = !self.heavy && now.saturating_sub(self.preset_since) >= OUTCOME;
        long.then(|| self.probe.map_or(self.level, |(from, _)| from))
    }

    fn changed(&mut self, now: u64, fps: f32) -> Change {
        self.basis = fps;
        self.settle(now);
        Change::Level
    }

    fn settle(&mut self, now: u64) {
        self.mildly_short = 0;
        self.settle_until = now + SETTLE;
        self.window = None;
        self.good_since = now;
        self.slow = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: u64 = 16_666_667;
    const LAST: usize = LEVELS.len() - 1;

    /// `seconds` of frames on a graphics card that takes `gpu` ms for a frame at a level, and `cpu` ms of sums that don't
    /// depend on it. The two overlap from frame to frame.
    fn run(tune: &mut Autotune, seconds: f64, cpu: f64, gpu: impl Fn(Level) -> f64) -> Vec<(u64, Change)> {
        let (mut now, mut changes) = (1u64, vec![]);
        while (now as f64) < seconds * 1e9 {
            let cost = gpu(tune.now()).max(cpu);
            now += ((1e9 / f64::from(tune.pace())) as u64).max((cost * 1e6) as u64);
            let change = tune.frame(now);
            if change != Change::None {
                changes.push((now, change));
            }
        }
        changes
    }

    /// 60 ms at full size, by the number of pixels, and a little that isn't.
    fn slow_gpu(l: Level) -> f64 {
        60.0 * f64::from(l.scale * l.scale) + 3.0
    }

    fn at(scale: f32) -> usize {
        LEVELS.iter().position(|l| l.scale == scale).expect("a level")
    }

    // AutotuneTest
    #[test]
    fn settles_on_the_best_level_that_holds_60() {
        let mut tune = Autotune::new(0, 60.0, false);
        run(&mut tune, 60.0, 0.0, slow_gpu);
        // 0.42 takes about 13.6 ms, and 0.5 takes 18.
        assert_eq!((tune.now().scale, tune.usual()), (0.42, at(0.42)));
    }

    #[test]
    fn gets_there_within_a_couple_of_seconds() {
        let mut tune = Autotune::new(0, 60.0, false);
        run(&mut tune, 2.5, 0.0, slow_gpu);
        assert!(tune.now().scale <= 0.42, "at {}", tune.now().scale);
    }

    #[test]
    fn stays_at_full_quality_when_it_keeps_up() {
        let mut tune = Autotune::new(0, 60.0, false);
        assert_eq!(run(&mut tune, 30.0, 0.0, |_| 6.0), []);
        assert_eq!(tune.level(), 0);
    }

    #[test]
    fn stops_blending_when_theres_no_room_for_two_presets() {
        let mut tune = Autotune::new(0, 60.0, false);
        run(&mut tune, 30.0, 0.0, |l| if l.blends { 18.0 } else { 12.0 } * f64::from(l.scale * l.scale));
        assert_eq!(Some(tune.level()), LEVELS.iter().position(|l| !l.blends));
    }

    #[test]
    fn climbs_back_up_after_a_heavy_preset() {
        let mut tune = Autotune::new(LAST, 60.0, false);
        run(&mut tune, 60.0, 0.0, |l| 6.0 * f64::from(l.scale * l.scale) + 1.0);
        assert_eq!(tune.level(), 0);
    }

    #[test]
    fn climbs_when_the_cost_is_mostly_sums() {
        let mut tune = Autotune::new(LAST, 60.0, false);
        run(&mut tune, 40.0, 12.0, |l| 30.0 * f64::from(l.scale * l.scale));
        // The sharpest that fits: 15.6 ms, while the sums take 12.
        assert_eq!(tune.now().scale, 0.72);
    }

    #[test]
    fn one_hitch_is_no_reason_to_drop() {
        let mut tune = Autotune::new(0, 60.0, false);
        let mut now = 1;
        for i in 0..600 {
            now += if i == 300 { 70 * MS } else { FRAME };
            assert_eq!(tune.frame(now), Change::None);
            assert_eq!(tune.cost(now, if i == 300 { 0.07 } else { 0.005 }), Change::None);
        }
        assert_eq!(tune.level(), 0);
    }

    #[test]
    fn time_out_of_sight_isnt_slowness() {
        let mut tune = Autotune::new(0, 60.0, false);
        let mut now = 1;
        for i in 0..1200 {
            if i % 300 == 299 {
                now += 5000 * MS;
                tune.resumed(now);
            }
            now += FRAME;
            assert_eq!(tune.frame(now), Change::None);
        }
    }

    #[test]
    fn a_preset_seen_before_starts_at_its_level() {
        let mut tune = Autotune::new(0, 60.0, false);
        assert!(tune.preset_changed(1, Some(5)));
        assert_eq!(tune.level(), 5);
        // Another, with nothing settled yet: where it began.
        assert!(tune.preset_changed(2, None));
        assert_eq!(tune.level(), 0);
    }

    #[test]
    fn a_heavy_preset_doesnt_drag_the_next_one_down() {
        let mut tune = Autotune::new(0, 60.0, false);
        let changes = run(&mut tune, 12.0, 0.0, |_| 40.0);
        assert!(changes.iter().any(|c| c.1 == Change::TooHeavy));
        tune.preset_changed(13_000 * MS, None);
        assert_eq!(tune.level(), 0);
    }

    #[test]
    fn keeps_its_size_when_the_sums_are_whats_slow() {
        // 50 a second at any size.
        let mut tune = Autotune::new(3, 60.0, false);
        let changes = run(&mut tune, 20.0, 20.0, |_| 4.0);
        assert_eq!(tune.level(), 3);
        assert!(changes.iter().all(|c| c.1 != Change::TooHeavy));
    }

    #[test]
    fn a_new_preset_starts_where_the_last_ones_settled() {
        let mut tune = Autotune::new(0, 60.0, false);
        run(&mut tune, 20.0, 0.0, slow_gpu);
        assert_eq!(tune.level(), at(0.42));
        tune.preset_changed(21_000 * MS, None);
        assert_eq!(tune.level(), at(0.42));
    }

    #[test]
    fn a_step_up_that_failed_isnt_tried_again_for_the_same_preset() {
        let mut tune = Autotune::new(at(0.42), 60.0, false);
        let changes = run(&mut tune, 60.0, 0.0, slow_gpu);
        assert_eq!((tune.level(), changes.len()), (at(0.42), 2));
    }

    #[test]
    fn says_when_nothing_can_save_a_preset_but_not_at_once() {
        let mut tune = Autotune::new(LAST, 60.0, false);
        let changes = run(&mut tune, 10.0, 0.0, |_| 40.0);
        let heavy = changes.iter().find(|c| c.1 == Change::TooHeavy);
        assert!(heavy.is_some_and(|c| c.0 > 4000 * MS));
    }

    #[test]
    fn quality_first_stays_at_60_when_it_keeps_up() {
        let mut tune = Autotune::new(0, 60.0, true);
        assert_eq!(run(&mut tune, 30.0, 0.0, |_| 6.0), []);
        assert_eq!((tune.level(), tune.pace()), (0, 60.0));
    }

    #[test]
    fn quality_first_halves_the_frame_rate_before_anything_else() {
        let mut tune = Autotune::new(0, 60.0, true);
        let changes = run(&mut tune, 30.0, 0.0, |l| 20.0 * f64::from(l.scale * l.scale));
        // Down to 30, and one try back up at 60, which fails.
        assert_eq!((tune.pace(), tune.now(), changes.len()), (30.0, LEVELS[0], 3));
    }

    #[test]
    fn quality_first_keeps_more_than_holding_60_would() {
        let mut tune = Autotune::new(0, 60.0, true);
        run(&mut tune, 60.0, 0.0, slow_gpu);
        // At 30, 0.72 takes about 34 ms, which is close enough.
        assert_eq!((tune.pace(), tune.now().scale), (30.0, 0.72));
    }

    #[test]
    fn quality_first_leaves_slow_sums_their_quality_at_30() {
        let mut tune = Autotune::new(0, 60.0, true);
        let changes = run(&mut tune, 20.0, 20.0, |_| 4.0);
        assert_eq!((tune.pace(), tune.now()), (30.0, LEVELS[0]));
        assert!(changes.iter().all(|c| c.1 != Change::TooHeavy));
    }

    #[test]
    fn quality_first_has_nothing_to_halve_at_30() {
        assert_eq!(ladder(30.0, true), LEVELS.map(|level| Rung { level, fps: 30.0 }));
        assert_eq!(ladder(60.0, true).len(), LEVELS.len() + 1);
    }

    // Linux's own: docs/prototypes/projectm.md, "GPU-heavy".
    #[test]
    fn a_preset_that_holds_up_the_desktop_drops_after_two_frames() {
        let mut tune = Autotune::new(0, 60.0, false);
        let cost = |l: Level| 0.067 * l.scale * l.scale;
        let (mut now, mut slow) = (1u64, 0);
        for _ in 0..1200 {
            let took = cost(tune.now());
            slow += u32::from(took > 0.025);
            now += FRAME.max((took * 1e9) as u64);
            tune.frame(now);
            tune.cost(now, took);
        }
        assert!(slow <= 4, "{slow} slow frames");
        // 16.75 ms, which is near enough.
        assert_eq!(tune.now().scale, 0.5);
        // Sums that are slow at any size get their quality back, and keep it.
        let mut tune = Autotune::new(3, 60.0, false);
        for _ in 0..400 {
            now += 40 * MS;
            tune.frame(now);
            tune.cost(now, 0.04);
        }
        assert_eq!(tune.level(), 3);
    }
}
