//! The visualiser's presets (`pack`), what each person chose for it, and what this computer's learned about drawing them.
//! None of it goes to another device.
//!
//! What's about a person goes by their username alone, on any server, so a guest who plays here gets their own back next
//! time. What draws is `crates/visualiser`.

pub mod pack;

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{mpsc, watch};

use crate::db::{Prefs, Store};
use crate::http::Http;
use crate::session::{InUse, Who};
use crate::sound::{Heard, Player, Sound};
use crate::status::ServerStatus;
use crate::task::{Task, Worker};
use crate::{Pace, lock};
use pack::{Pack, Source};

// A person's, by username.
const INFO: &str = "vis_info";
const STATS: &str = "vis_stats";
const LOVED: &str = "vis_loved";
const HIDDEN: &str = "vis_hidden";
// The computer's.
const WARNED: &str = "vis_warned";
const QUALITY: &str = "vis_quality_first";
const HEAVY: &str = "vis_too_heavy";
const TARGET: &str = "vis_target_fps";
const CARD: &str = "vis_graphics_card";
/// Where it usually is on the ladder, and by preset: one of each for Favour quality off and on, whose ladders differ.
const USUAL: [&str; 2] = ["vis_level", "vis_q_level"];
const LEVELS: [&str; 2] = ["vis_level_of:", "vis_q_level_of:"];
const BEST: f32 = 60.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chosen {
    /// The song in a corner all the time, not just with the controls.
    pub info: bool,
    /// The frame rate and quality in a corner.
    pub stats: bool,
    pub loved: BTreeSet<String>,
    /// By this person.
    pub hidden: BTreeSet<String>,
    /// For this computer, whoever's using it.
    pub too_heavy: BTreeSet<String>,
    pub quality_first: bool,
}

impl Chosen {
    /// None of these shows, whoever hid it.
    pub fn all_hidden(&self) -> BTreeSet<String> {
        self.hidden.union(&self.too_heavy).cloned().collect()
    }
}

/// What the tuner's learned.
#[derive(Default)]
struct Learned {
    target: Option<f32>,
    usual: [usize; 2],
    levels: [HashMap<String, usize>; 2],
}

type Write = Box<dyn FnOnce(&Prefs) + Send>;

pub struct Visualiser {
    pub pack: Arc<Pack>,
    prefs: Prefs,
    in_use: watch::Receiver<InUse>,
    now: watch::Sender<Arc<Chosen>>,
    /// Read when it's first wanted: there can be ten thousand.
    learned: Mutex<Option<Learned>>,
    /// What the thread that draws has to say mustn't keep it waiting for the disk.
    writes: mpsc::UnboundedSender<Write>,
}

/// Whose settings: by the name alone.
fn whose(who: Option<&Who>) -> String {
    who.map(|who| who.login.username.trim().to_lowercase()).unwrap_or_default()
}

impl Visualiser {
    #[allow(clippy::too_many_arguments)] // Once, by the engine.
    pub(crate) fn start(
        data: &Path,
        prefs: Prefs,
        http: Arc<Http>,
        status: Arc<ServerStatus>,
        in_use: watch::Receiver<InUse>,
        work: &Worker,
        pace: Pace,
        source: Source,
    ) -> (Arc<Visualiser>, Task<()>) {
        let root = data.join("milkdrop");
        let pack =
            Pack::new(pack::Parts { root, http, prefs: prefs.clone(), status, work: work.clone(), pace }, source);
        let (writes, mut inbox) = mpsc::unbounded_channel::<Write>();
        let to = prefs.clone();
        let vis = Arc::new(Visualiser {
            pack,
            prefs,
            in_use,
            now: watch::Sender::default(),
            learned: Mutex::default(),
            writes,
        });
        vis.look();
        let (follows, mut who, worker) = (Arc::downgrade(&vis), vis.in_use.clone(), work.clone());
        let going = work.spawn(async move {
            loop {
                tokio::select! {
                    Some(write) = inbox.recv() => {
                        let to = to.clone();
                        worker.blocking(move || write(&to)).await;
                    }
                    changed = who.changed() => {
                        let Some(vis) = follows.upgrade().filter(|_| changed.is_ok()) else { return };
                        vis.look();
                    }
                }
            }
        });
        (vis, going)
    }

    fn own(&self, name: &str) -> String {
        format!("{name}:{}", whose(self.in_use.borrow().now()))
    }

    /// What whoever's in use chose, or nobody.
    fn look(&self) {
        let set = |key: &str| {
            let text = self.prefs.get(Store::Device, key);
            text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
        };
        let on = |key: &str, usual: bool| self.prefs.get(Store::Device, key).map_or(usual, |v| v == "true");
        let chosen = Chosen {
            info: on(&self.own(INFO), true),
            stats: on(&self.own(STATS), cfg!(debug_assertions)),
            loved: set(&self.own(LOVED)),
            hidden: set(&self.own(HIDDEN)),
            too_heavy: set(HEAVY),
            quality_first: on(QUALITY, false),
        };
        self.now.send_if_modified(|now| {
            let news = **now != chosen;
            *now = Arc::new(chosen);
            news
        });
    }

    pub fn watch(&self) -> watch::Receiver<Arc<Chosen>> {
        self.now.subscribe()
    }

    pub fn now(&self) -> Arc<Chosen> {
        self.now.borrow().clone()
    }

    fn change(&self, f: impl FnOnce(&mut Chosen)) -> Arc<Chosen> {
        self.now.send_modify(|now| f(Arc::make_mut(now)));
        self.now()
    }

    fn keep(&self, key: String, all: &BTreeSet<String>) {
        let text = (!all.is_empty()).then(|| serde_json::to_string(all).ok()).flatten();
        self.later(move |prefs| prefs.set(Store::Device, &key, text.as_deref()));
    }

    fn later(&self, write: impl FnOnce(&Prefs) + Send + 'static) {
        let _ = self.writes.send(Box::new(write));
    }

    fn switch(&self, key: &str, on: bool) {
        self.prefs.set(Store::Device, key, Some(crate::choices::word(on)));
    }

    pub fn set_info(&self, on: bool) {
        self.switch(&self.own(INFO), on);
        self.change(|now| now.info = on);
    }

    pub fn set_stats(&self, on: bool) {
        self.switch(&self.own(STATS), on);
        self.change(|now| now.stats = on);
    }

    /// Half the frame rate before any less quality, from the next time it's opened.
    pub fn set_quality_first(&self, on: bool) {
        self.switch(QUALITY, on);
        self.change(|now| now.quality_first = on);
    }

    /// Whether this computer's been told of the flashing.
    pub fn is_warned(&self) -> bool {
        self.prefs.get(Store::Device, WARNED).is_some()
    }

    pub fn set_warned(&self) {
        self.prefs.set(Store::Device, WARNED, Some("true"));
    }

    pub fn love(&self, preset: &str, on: bool) {
        let now = self.change(|now| {
            if on {
                now.loved.insert(preset.to_owned())
            } else {
                now.loved.remove(preset)
            };
        });
        self.keep(self.own(LOVED), &now.loved);
    }

    /// For good, for this person. It isn't loved any more either.
    pub fn hide(&self, preset: &str) {
        let now = self.change(|now| {
            now.hidden.insert(preset.to_owned());
            now.loved.remove(preset);
        });
        self.keep(self.own(HIDDEN), &now.hidden);
        self.keep(self.own(LOVED), &now.loved);
    }

    /// All of theirs at once, from a file of settings. None leaves them as they are.
    pub fn choose(&self, loved: Option<BTreeSet<String>>, hidden: Option<BTreeSet<String>>) {
        let now = self.change(|now| {
            now.loved = loved.unwrap_or_else(|| std::mem::take(&mut now.loved));
            now.hidden = hidden.unwrap_or_else(|| std::mem::take(&mut now.hidden));
        });
        self.keep(self.own(HIDDEN), &now.hidden);
        self.keep(self.own(LOVED), &now.loved);
    }

    /// Whoever hid it. It's judged afresh.
    pub fn unhide(&self, preset: &str) {
        let now = self.change(|now| {
            now.hidden.remove(preset);
            now.too_heavy.remove(preset);
        });
        self.keep(self.own(HIDDEN), &now.hidden);
        self.keep(HEAVY.into(), &now.too_heavy);
        self.with(|learned| learned.levels.iter_mut().for_each(|levels| _ = levels.remove(preset)));
        let keys = LEVELS.map(|of| format!("{of}{preset}"));
        self.later(move |prefs| keys.iter().for_each(|key| prefs.set(Store::Device, key, None)));
    }

    // -- what the tuner's learned

    fn with<T>(&self, f: impl FnOnce(&mut Learned) -> T) -> T {
        let mut learned = lock(&self.learned);
        f(learned.get_or_insert_with(|| {
            let number = |key: &str| self.prefs.get(Store::Device, key).and_then(|v| v.parse::<f32>().ok());
            let levels = |of: &str| {
                let all = self.prefs.starting(Store::Device, of).into_iter();
                all.filter_map(|(key, level)| Some((key[of.len()..].to_owned(), level.parse().ok()?))).collect()
            };
            Learned {
                target: number(TARGET),
                usual: USUAL.map(|key| number(key).map_or(0, |level| level as usize)),
                levels: LEVELS.map(levels),
            }
        }))
    }

    /// The most to aim for: 60 a second, or 30 once this computer's fallen back to it.
    pub fn target(&self) -> f32 {
        self.with(|learned| learned.target).unwrap_or(BEST)
    }

    /// Where on the ladder it usually is.
    pub fn usual(&self, quality_first: bool) -> usize {
        self.with(|learned| learned.usual[usize::from(quality_first)])
    }

    pub fn set_usual(&self, quality_first: bool, level: usize) {
        let which = usize::from(quality_first);
        if self.with(|learned| std::mem::replace(&mut learned.usual[which], level)) != level {
            self.later(move |prefs| prefs.set(Store::Device, USUAL[which], Some(&level.to_string())));
        }
    }

    pub fn level_of(&self, preset: &str, quality_first: bool) -> Option<usize> {
        self.with(|learned| learned.levels[usize::from(quality_first)].get(preset).copied())
    }

    pub fn set_level_of(&self, preset: &str, quality_first: bool, level: usize) {
        let which = usize::from(quality_first);
        if self.with(|learned| learned.levels[which].insert(preset.to_owned(), level)) != Some(level) {
            let key = format!("{}{preset}", LEVELS[which]);
            self.later(move |prefs| prefs.set(Store::Device, &key, Some(&level.to_string())));
        }
    }

    /// Hidden for everyone here: it can't be drawn fast enough even at its plainest.
    pub fn too_heavy(&self, preset: &str) {
        let now = self.change(|now| _ = now.too_heavy.insert(preset.to_owned()));
        self.keep(HEAVY.into(), &now.too_heavy);
    }

    /// `fps` from now on. What was learned at the old rate goes; what somebody hid stays.
    pub fn fall_back(&self, fps: f32) {
        self.forget(Some(fps));
    }

    fn forget(&self, target: Option<f32>) {
        *lock(&self.learned) = Some(Learned { target, ..Learned::default() });
        self.change(|now| now.too_heavy.clear());
        self.later(move |prefs| {
            for of in LEVELS {
                prefs.clear(Store::Device, of);
            }
            for key in USUAL.into_iter().chain([HEAVY]) {
                prefs.set(Store::Device, key, None);
            }
            prefs.set(Store::Device, TARGET, target.map(|fps| fps.to_string()).as_deref());
        });
    }

    /// What it's drawn with: the graphics card and its driver. All that was learned with another is forgotten, the 30 a
    /// second included, which a phone keeps for good as its never changes.
    pub fn drawn_with(&self, card: &str) {
        let before = self.prefs.get(Store::Device, CARD);
        if before.as_deref() == Some(card) {
            return;
        }
        if before.is_some() {
            log::info!("the visualiser learns afresh, on {card}");
            self.forget(None);
        }
        let card = card.to_owned();
        self.later(move |prefs| prefs.set(Store::Device, CARD, Some(&card)));
    }
}

/// What's been heard since the last look, for the picture to follow the speakers and not the decoder.
pub struct Ears {
    sound: Arc<Sound>,
    last: Option<Duration>,
}

impl Ears {
    /// They listen until they're dropped.
    pub fn new(sound: Arc<Sound>) -> Ears {
        sound.tap(true);
        Ears { sound, last: None }
    }

    /// Adds it to `to`, in stereo, and says at what rate, and how much more is ready to be heard.
    pub fn hear(&mut self, to: &mut Vec<f32>) -> (u32, Duration) {
        hear(self.sound.audible(MOST), &mut self.last, to)
    }
}

impl Drop for Ears {
    fn drop(&mut self) {
        self.sound.tap(false);
    }
}

/// A tenth of a second at 192 kHz, as slow as it's ever drawn.
const MOST: usize = 19_200;

fn hear(heard: Option<Heard>, last: &mut Option<Duration>, to: &mut Vec<f32>) -> (u32, Duration) {
    let before = std::mem::replace(last, heard.as_ref().map(|h| h.at));
    let quiet = heard.as_ref().map_or(48_000, |h| h.rate);
    match (heard, before) {
        (Some(heard), Some(before)) if heard.at > before => {
            let frames = ((heard.at - before).as_secs_f64() * f64::from(heard.rate)).round() as usize;
            let from = heard.samples.len().saturating_sub(frames * 2);
            to.extend_from_slice(&heard.samples[from..]);
            (heard.rate, heard.ahead)
        }
        // It went back, for another song.
        (Some(heard), Some(before)) if heard.at < before => (heard.rate, heard.ahead),
        // Paused or stopped: silence, so the picture calms down instead of going over the last beat again.
        (heard, _) => {
            to.resize(to.len() + quiet as usize / 60 * 2, 0.0);
            (quiet, heard.map_or(Duration::ZERO, |h| h.ahead))
        }
    }
}

#[cfg(test)]
mod tests {
    use seidr_core::server::Login;

    use super::*;
    use crate::db::Db;

    struct Desk {
        dir: tempfile::TempDir,
        prefs: Prefs,
        in_use: watch::Sender<InUse>,
    }

    impl Desk {
        fn new() -> Desk {
            let prefs = Prefs::new(Db::in_memory().expect("a database"));
            Desk { dir: tempfile::tempdir().expect("a folder"), prefs, in_use: watch::Sender::default() }
        }

        fn start(&self) -> (Arc<Visualiser>, Task<()>) {
            let http = Http::new("Seidr/1".into(), crate::http::Limits::default(), crate::http::system_tls());
            let work = Worker::new(tokio::runtime::Handle::current());
            let (http, status) = (Arc::new(http), Arc::default());
            Visualiser::start(
                self.dir.path(),
                self.prefs.clone(),
                http,
                status,
                self.in_use.subscribe(),
                &work,
                Pace(1000),
                Source::default(),
            )
        }

        fn sit(&self, name: Option<&str>) {
            let who = |name: &str| Who::visitor(Login::new("http://music.example", name, "pw"));
            self.in_use.send_modify(|now| now.visitor = name.map(who));
        }
    }

    async fn settle() {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    fn set(all: &[&str]) -> BTreeSet<String> {
        all.iter().map(|s| (*s).to_owned()).collect()
    }

    // VIS-118, VIS-120, SET-018, SET-021
    #[tokio::test]
    async fn loved_and_hidden_are_each_persons_own() {
        let desk = Desk::new();
        let (vis, _going) = desk.start();
        assert!(vis.now().info && vis.now().loved.is_empty());
        desk.sit(Some("Björn "));
        settle().await;
        vis.love("a.milk", true);
        vis.love("b.milk", true);
        vis.hide("b.milk");
        vis.set_info(false);
        assert_eq!((vis.now().loved.clone(), vis.now().hidden.clone()), (set(&["a.milk"]), set(&["b.milk"])));
        vis.unhide("b.milk");
        assert_eq!((vis.now().loved.clone(), vis.now().hidden.clone()), (set(&["a.milk"]), set(&[])));
        vis.hide("c.milk");
        settle().await;
        desk.sit(Some("alice"));
        settle().await;
        assert!(vis.now().info && vis.now().loved.is_empty() && vis.now().hidden.is_empty());
        desk.sit(None);
        settle().await;
        vis.love("n.milk", true);
        settle().await;
        // Another start, and the same person as another server spells them.
        let (vis, _going) = desk.start();
        assert_eq!(vis.now().loved, set(&["n.milk"]));
        desk.sit(Some("björn"));
        settle().await;
        assert_eq!((vis.now().loved.clone(), vis.now().hidden.clone()), (set(&["a.milk"]), set(&["c.milk"])));
        assert!(!vis.now().info);
    }

    // VIS-057, VIS-058, VIS-059, VIS-115
    #[tokio::test]
    async fn what_was_learned_lasts_until_the_card_changes() {
        let desk = Desk::new();
        let (vis, _going) = desk.start();
        vis.drawn_with("card 1");
        assert_eq!((vis.target(), vis.usual(false), vis.level_of("a*.milk", false)), (60.0, 0, None));
        vis.set_level_of("a*.milk", false, 4);
        vis.set_level_of("a*.milk", true, 1);
        vis.set_level_of("b.milk", false, 7);
        vis.set_usual(false, 3);
        vis.too_heavy("b.milk");
        vis.hide("c.milk");
        assert_eq!(vis.now().all_hidden(), set(&["b.milk", "c.milk"]));
        settle().await;
        let (vis, _going) = desk.start();
        vis.drawn_with("card 1");
        let of = |vis: &Visualiser| (vis.level_of("a*.milk", false), vis.level_of("a*.milk", true), vis.usual(false));
        assert_eq!((of(&vis), vis.usual(true)), ((Some(4), Some(1), 3), 0));
        assert_eq!(vis.now().too_heavy, set(&["b.milk"]));
        vis.unhide("b.milk");
        assert_eq!((vis.level_of("b.milk", false), vis.now().too_heavy.len()), (None, 0));
        vis.too_heavy("d.milk");
        vis.fall_back(30.0);
        settle().await;
        let (vis, _going) = desk.start();
        assert_eq!((vis.target(), of(&vis), vis.now().too_heavy.len()), (30.0, (None, None, 0), 0));
        assert_eq!(vis.now().hidden, set(&["c.milk"]), "what somebody hid stays");
        vis.drawn_with("card 2");
        assert_eq!(vis.target(), 60.0);
        settle().await;
        assert_eq!(desk.start().0.target(), 60.0);
        assert!(!vis.is_warned());
        vis.set_warned();
        assert!(desk.start().0.is_warned());
    }

    // VIS-062 and on
    #[test]
    fn each_look_hears_whats_new_and_a_pause_is_silence() {
        let (mut last, ahead) = (None, Duration::from_millis(300));
        let mut look = |at: Option<u64>| {
            let samples = (0..4096).flat_map(|i| [i as f32; 2]).collect();
            let heard = at.map(|at| Heard { rate: 48_000, samples, at: Duration::from_millis(at), ahead });
            let mut to = vec![];
            let (rate, _) = hear(heard, &mut last, &mut to);
            assert_eq!(rate, 48_000);
            to
        };
        let silence = vec![0.0; 1600];
        assert_eq!(look(Some(1000)), silence);
        let new = look(Some(1010));
        assert_eq!((new.len(), new[0], new[959]), (960, 3616.0, 4095.0));
        assert_eq!(look(Some(1010)), silence);
        assert_eq!(look(Some(400)), Vec::<f32>::new());
        assert_eq!(look(Some(900)).len(), 8192);
        assert_eq!(look(None), silence);
    }
}
