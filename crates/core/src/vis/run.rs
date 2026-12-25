//! Which preset's next: all that aren't hidden, shuffled into one run, with loved ones coming up more often, a way back to
//! the ones before, and whether this computer can draw them at all.

use std::collections::{BTreeSet, VecDeque};

/// How many times as often as the rest a loved one comes up. MilkDrop's own rating would hardly ever bring one back out of
/// nearly ten thousand, and a fixed share would bring round the same few.
const LOVED: usize = 25;
/// How many back it remembers.
const HISTORY: usize = 50;
/// Of the last so many, this many too heavy: this computer can't do 60 a second.
const VERDICTS: usize = 10;
const HEAVY: usize = 6;
pub const LAST_RESORT_FPS: f32 = 30.0;

/// At random: from 0 up to 1.
pub type Random = Box<dyn FnMut() -> f64 + Send>;

pub struct Run {
    presets: Vec<String>,
    /// Just this one, for as long as it's wanted.
    preview: bool,
    random: Random,
    /// The last one from the run itself.
    at: Option<usize>,
    current: Option<String>,
    /// Shown before it, the newest last.
    back: VecDeque<String>,
    /// Stepped back over, the next first.
    ahead: VecDeque<String>,
    /// The current one's been judged, or couldn't be.
    judged: bool,
    /// The current one won't load: nothing to come back to.
    broken: bool,
    verdicts: VecDeque<bool>,
}

impl Run {
    pub fn new(presets: &[String], hidden: &BTreeSet<String>, mut random: Random) -> Run {
        let mut presets: Vec<_> = presets.iter().filter(|p| !hidden.contains(*p)).cloned().collect();
        for i in (1..presets.len()).rev() {
            presets.swap(i, below(&mut random, i + 1));
        }
        Run::of(presets, false, random)
    }

    pub fn preview(preset: &str) -> Run {
        Run::of(vec![preset.to_owned()], true, Box::new(|| 0.0))
    }

    fn of(presets: Vec<String>, preview: bool, random: Random) -> Run {
        let (back, ahead, verdicts) = Default::default();
        Run { presets, preview, random, at: None, current: None, back, ahead, judged: false, broken: false, verdicts }
    }

    pub fn is_preview(&self) -> bool {
        self.preview
    }

    pub fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }

    /// On to the next, which is current from now: the ones it stepped back over first. None: it stays as it is.
    pub fn next(&mut self, loved: &BTreeSet<String>, hidden: &BTreeSet<String>) -> Option<String> {
        while self.ahead.front().is_some_and(|p| hidden.contains(p)) {
            self.ahead.pop_front();
        }
        let next = self.ahead.pop_front().or_else(|| self.pick(loved, hidden))?;
        if let Some(was) = self.leave() {
            self.back.push_back(was);
            if self.back.len() > HISTORY {
                self.back.pop_front();
            }
        }
        self.show(next)
    }

    /// Back to the one before.
    pub fn previous(&mut self, hidden: &BTreeSet<String>) -> Option<String> {
        while self.back.back().is_some_and(|p| hidden.contains(p)) {
            self.back.pop_back();
        }
        let previous = self.back.pop_back()?;
        if let Some(was) = self.leave() {
            self.ahead.push_front(was);
        }
        self.show(previous)
    }

    /// The current one, if it's one to come back to.
    fn leave(&mut self) -> Option<String> {
        let was = self.current.take()?;
        if !self.judged {
            // It ran its course without being too heavy.
            self.verdict(false);
        }
        Some(was).filter(|_| !self.broken)
    }

    fn show(&mut self, preset: String) -> Option<String> {
        (self.judged, self.broken) = (false, false);
        self.current = Some(preset.clone());
        Some(preset)
    }

    fn pick(&mut self, loved: &BTreeSet<String>, hidden: &BTreeSet<String>) -> Option<String> {
        if self.preview {
            return self.presets.first().cloned();
        }
        // Not one that's hidden as too heavy, or no longer in the pack: both go wrong on Android.
        let here: BTreeSet<_> = self.presets.iter().collect();
        let loved: Vec<_> = loved
            .iter()
            .filter(|p| Some(*p) != self.current.as_ref() && !hidden.contains(*p) && here.contains(p))
            .collect();
        if !loved.is_empty() {
            // They're in the run once already.
            let extra = ((LOVED - 1) * loved.len()) as f64;
            if (self.random)() * (extra + self.presets.len() as f64) < extra {
                return Some(loved[below(&mut self.random, loved.len())].clone());
            }
        }
        let n = self.presets.len();
        for _ in 0..n {
            let at = self.at.map_or(0, |at| (at + 1) % n);
            self.at = Some(at);
            // Nor the one that's on, if a loved one's turn in the run comes straight after it was picked.
            if !hidden.contains(&self.presets[at]) && Some(&self.presets[at]) != self.current.as_ref() {
                return Some(self.presets[at].clone());
            }
        }
        None
    }

    /// The current one's been hidden: it isn't one to come back to.
    pub fn hid(&mut self) {
        self.judged = true;
        self.broken = true;
    }

    /// The current one won't load.
    pub fn failed(&mut self) {
        self.hid();
    }

    /// The current one's too heavy even at its plainest. Whether most have been lately.
    pub fn too_heavy(&mut self) -> bool {
        self.verdict(true);
        self.judged = true;
        self.verdicts.len() >= VERDICTS && self.verdicts.iter().filter(|heavy| **heavy).count() >= HEAVY
    }

    /// They're to be judged afresh.
    pub fn forget_verdicts(&mut self) {
        self.verdicts.clear();
    }

    fn verdict(&mut self, heavy: bool) {
        self.verdicts.push_back(heavy);
        if self.verdicts.len() > VERDICTS {
            self.verdicts.pop_front();
        }
    }
}

fn below(random: &mut Random, n: usize) -> usize {
    ((random() * n as f64) as usize).min(n.saturating_sub(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same every time (SplitMix64).
    fn dice() -> Random {
        let mut state = 7u64;
        Box::new(move || {
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
        })
    }

    fn pack(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("{i}.milk")).collect()
    }

    fn set(all: &[&str]) -> BTreeSet<String> {
        all.iter().map(|s| (*s).to_owned()).collect()
    }

    // VIS-030
    #[test]
    fn each_comes_up_once_and_then_the_same_run_again() {
        let none = BTreeSet::new();
        let mut run = Run::new(&pack(20), &set(&["3.milk"]), dice());
        let mut round = || (0..19).filter_map(|_| run.next(&none, &none)).collect::<Vec<_>>();
        let (first, second) = (round(), round());
        assert_eq!(first, second);
        assert_eq!(first.iter().collect::<BTreeSet<_>>().len(), 19);
        assert!(!first.contains(&"3.milk".into()) && first != pack(20)[..19]);
        // One hidden since is passed over.
        assert!((0..40).all(|_| run.next(&none, &set(&["5.milk"])).as_deref() != Some("5.milk")));
    }

    // VIS-031
    #[test]
    fn loved_ones_come_up_25_times_as_often() {
        let (none, loved) = (BTreeSet::new(), set(&["1.milk", "2.milk", "gone.milk"]));
        let mut run = Run::new(&pack(1000), &none, dice());
        let shown: Vec<_> = (0..40_000).filter_map(|_| run.next(&loved, &none)).collect();
        let share = shown.iter().filter(|p| loved.contains(*p)).count() as f64 / shown.len() as f64;
        // 48 / 1048, a little less as the one that's on doesn't count.
        assert!((0.040..0.050).contains(&share), "{share}");
        assert!(shown.windows(2).all(|w| w[0] != w[1]) && !shown.contains(&"gone.milk".into()));
        let shown: Vec<_> = (0..2000).filter_map(|_| run.next(&loved, &set(&["1.milk"]))).collect();
        assert!(!shown.contains(&"1.milk".into()), "too heavy to show, though it's loved");
    }

    // VIS-037
    #[test]
    fn back_and_forward_again() {
        let none = BTreeSet::new();
        let mut run = Run::new(&pack(100), &none, dice());
        assert_eq!(run.previous(&none), None);
        let shown: Vec<_> = (0..4).filter_map(|_| run.next(&none, &none)).collect();
        assert_eq!(run.previous(&none).as_ref(), Some(&shown[2]));
        assert_eq!(run.previous(&none).as_ref(), Some(&shown[1]));
        assert_eq!(run.next(&none, &none).as_ref(), Some(&shown[2]));
        assert_eq!(run.next(&none, &none).as_ref(), Some(&shown[3]));
        // One hidden meanwhile is passed over, and the one just hidden isn't kept.
        run.hid();
        let hidden = set(&[&shown[3], &shown[2]]);
        let fifth = run.next(&none, &hidden);
        assert_eq!(run.previous(&hidden).as_ref(), Some(&shown[1]));
        assert_eq!(run.next(&none, &hidden), fifth);
        // Nor is one that won't load, which sends Back forward again on Android (VIS-n4).
        run.next(&none, &hidden);
        run.failed();
        run.next(&none, &hidden);
        assert_eq!(run.previous(&hidden), fifth);
        for _ in 0..80 {
            run.next(&none, &none);
        }
        assert_eq!(std::iter::from_fn(|| run.previous(&none)).count(), 50);
    }

    // VIS-039, VIS-116
    #[test]
    fn with_everything_hidden_it_stays_and_a_preview_is_alone() {
        let mut run = Run::new(&pack(2), &BTreeSet::new(), dice());
        let first = run.next(&BTreeSet::new(), &BTreeSet::new());
        assert_eq!(run.next(&BTreeSet::new(), &set(&["0.milk", "1.milk"])), None);
        assert_eq!(run.current(), first.as_deref());
        assert_eq!(Run::preview("0.milk").next(&BTreeSet::new(), &set(&["0.milk"])).as_deref(), Some("0.milk"));
    }

    // VIS-058, VIS-036
    #[test]
    fn six_of_ten_too_heavy_is_too_many() {
        let none = BTreeSet::new();
        let mut run = Run::new(&pack(100), &none, dice());
        run.next(&none, &none);
        for i in 0..5 {
            assert!(!run.too_heavy(), "{i}");
            run.next(&none, &none);
        }
        // Ones that ran count for it, and ones that didn't load count for nothing.
        for _ in 0..4 {
            run.next(&none, &none);
            run.failed();
            run.next(&none, &none);
        }
        assert!(run.too_heavy());
        run.forget_verdicts();
        assert!(!run.too_heavy());
    }
}
