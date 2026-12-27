//! Any run of edits here, and then a server that loses its music: it's always asked about.
//!
//! What they took out is still being worked out, some of the time, when there's another edit or a sync.
//!
//! `SEIDR_SEED=7` runs that one only, and says what it does.

use seidr_core::sync::Source;

use super::*;
use crate::sound::Songs;
use crate::sync_store::Version;

/// How many songs there are.
const MUSIC: u32 = 110;
/// What `seidr_core::sync` asks from.
const MANY: usize = 50;
const NOT_LOVED: &str = r#"{"all": [{"is": {"loved": false}}]}"#;
/// How late the server may be, and a bit.
const LATE: Duration = Duration::from_millis(130);

/// `SplitMix64`.
struct Dice(u64);

impl Dice {
    fn roll(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.roll() % u64::try_from(n.max(1)).expect("small")).expect("small")
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    fn pick<T: Clone>(&mut self, all: &[T]) -> Option<T> {
        all.get(self.below(all.len())).cloned()
    }

    fn some<T: Clone>(&mut self, all: &[T], most: usize) -> Vec<T> {
        let n = 1 + self.below(most);
        let mut all = all.to_vec();
        let mut some = Vec::new();
        while some.len() < n && !all.is_empty() {
            some.push(all.swap_remove(self.below(all.len())));
        }
        some
    }
}

fn text(songs: &[char]) -> Vec<String> {
    songs.iter().map(char::to_string).collect()
}

struct Run {
    rig: Rig,
    e: Engine,
    dice: Dice,
    music: Vec<char>,
    /// No smart playlists, and nothing cut off: then all that's taken out here is known, so nobody's asked before the loss.
    calm: bool,
    removed: Option<(String, String, Vec<String>)>,
    added: Option<(String, Vec<String>)>,
    deleted: Option<Deleted>,
}

impl Run {
    async fn new(seed: u64) -> Run {
        let mut dice = Dice(seed);
        let calm = seed.is_multiple_of(2);
        let music: Vec<char> = (0..MUSIC).filter_map(|n| char::from_u32(0x4e00 + n)).collect();
        let mut start = lists();
        for (id, most) in [("alt", 100), ("pop", 60), ("gym", 80)] {
            start.get_mut(id).expect("there").songs = dice.some(&music, most).into_iter().collect();
        }
        if !calm {
            let smart = List { name: "Decades - Smart".into(), rules: Some(object(LOVED_ONES)), ..List::default() };
            start.insert("s".into(), smart);
            start.get_mut("d").expect("there").rules = Some(rules_of(&ids(&["90", "pop", "s"])));
        }
        let rig = Rig::new(start).await;
        {
            let mut w = rig.world();
            w.music = music.iter().copied().collect();
            w.loved = dice.some(&music, 80).into_iter().collect();
            w.slack = [0, 20, 60][dice.below(3)];
            (w.works_out, w.lag) = (true, Duration::from_millis(100));
        }
        let e = rig.signed_in().await;
        until("folders", || !e.library.folders().borrow().is_empty()).await;
        let mut run = Run { rig, e, dice, music, calm, removed: None, added: None, deleted: None };
        let mut any = false;
        for id in ["d", "90", "alt", "pop", "gym", "s"] {
            if run.rig.world().lists.contains_key(id) && (run.dice.one_in(3) || (id == "gym" && !any)) {
                any = true;
                assert!(run.e.downloads.switch(&Source::new(SourceType::Playlist, id, id), true));
            }
        }
        if !calm && run.dice.one_in(2) {
            assert!(run.e.downloads.switch(&Source::new(SourceType::Starred, "starred", "Loved"), true));
        }
        run.pass().await;
        run
    }

    fn account(&self) -> Account {
        let who = who(&self.e);
        let id = who.id().expect("one");
        Account::new(self.e.db.clone(), &id.id(), id.pool())
    }

    /// Its ids: ordinary ones, folders, and the smart one.
    fn lists(&self, kind: &str) -> Vec<String> {
        let w = self.rig.world();
        let is = |l: &List| match (&l.rules, seidr_core::folders::children(&native(l))) {
            (None, _) => "plain",
            (_, Some(_)) => "folder",
            _ => "smart",
        };
        w.lists.iter().filter(|(_, l)| kind.contains(is(l))).map(|(id, _)| id.clone()).collect()
    }

    /// A whole pass, and what it brings.
    async fn pass(&self) {
        let mut s = self.e.downloads.syncing();
        until("quiet", || !s.borrow().running).await;
        let last = s.borrow_and_update().last;
        self.e.downloads.sync_now();
        let done = s.wait_for(|s| !s.running && s.last != last);
        tokio::time::timeout(Duration::from_secs(10), done).await.expect("a pass").expect("going");
        until("all here", || {
            let s = self.e.downloads.shown();
            s.queued == 0 && s.batch.is_none()
        })
        .await;
    }

    /// The app has heard what there is by now, or it goes by what it knows, as it may.
    async fn heard(&self) {
        for _ in 0..30 {
            let there: BTreeSet<_> = self.rig.world().lists.keys().cloned().collect();
            if shown(&self.e).iter().map(|p| p.id.clone()).collect::<BTreeSet<_>>() == there {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// One thing somebody may do. What it was.
    async fn edit(&mut self) -> String {
        let (editor, music) = (self.e.editor.clone(), self.music.clone());
        let (plain, folders) = (self.lists("plain"), self.lists("folder"));
        let list = self.dice.pick(&plain).unwrap_or_default();
        let any = self.lists("plain folder smart");
        match self.dice.below(if self.calm { 13 } else { 18 }) {
            0 | 1 => {
                let songs = text(&self.dice.some(&music, 40));
                let done = editor.add(&list, &songs).await;
                self.added = Some((list.clone(), songs.clone()));
                format!("add {} to {list}: {done:?}", songs.concat())
            }
            2 | 3 => {
                let mut said = format!("remove from {list}:");
                for _ in 0..=self.dice.below(4) {
                    let songs: Vec<char> =
                        self.rig.world().lists.get(&list).map_or(vec![], |l| l.songs.chars().collect());
                    let at = self.dice.below(songs.len());
                    let Some(song) = songs.get(at).map(char::to_string) else { break };
                    let (done, before) = editor.remove(&list, &song, at).await;
                    said += &format!(" {song} {done:?}");
                    self.removed = before.map(|b| (list.clone(), song, b)).or(self.removed.take());
                }
                said
            }
            4 => {
                let Some((list, song, before)) = self.removed.take() else { return "nothing".into() };
                let done = editor.undo_remove(&list, song.clone(), before).await;
                format!("undo removing {song} from {list}: {done:?}")
            }
            5 => {
                let Some((list, songs)) = self.added.take() else { return "nothing".into() };
                format!("undo adding to {list}: {:?}", editor.undo_add(&list, songs).await)
            }
            6 => {
                let list = self.dice.pick(&self.lists("plain smart")).unwrap_or_default();
                let done = editor.delete(&list).await;
                let said = format!("delete {list}: {:?}", done.as_ref().map(|d| d.is_some()));
                self.deleted = done.ok().flatten().or(self.deleted.take());
                said
            }
            7 => {
                let Some(it) = self.deleted.take() else { return "nothing".into() };
                let id = it.id.clone();
                format!("undelete {id}: {:?}", editor.undelete(it).await)
            }
            8 | 9 => {
                let some = self.dice.some(&any, 2);
                let into = if self.dice.one_in(3) { None } else { self.dice.pick(&folders) };
                format!("move {some:?} to {into:?}: {:?}", editor.move_to(some.clone(), into.clone()).await)
            }
            10 if self.dice.one_in(2) => {
                let folder = self.dice.pick(&folders).unwrap_or_default();
                format!("delete folder {folder}: {:?}", editor.delete_folder(&folder).await)
            }
            10 => {
                // Only of ordinary ones: the app never offers to put a folder in itself.
                let (some, into) = (self.dice.some(&plain, 2), self.dice.pick(&folders));
                let done = editor.create_folder("New", some.clone(), true, into.clone()).await;
                format!("folder of {some:?} in {into:?}: {done:?}")
            }
            11 => {
                let songs = text(&self.dice.some(&music, 90));
                let made = editor.create("New", songs).await;
                let into = self.dice.pick(&folders);
                let moved = match &made {
                    Ok(id) => editor.move_to(vec![id.clone()], into.clone()).await,
                    Err(_) => Outcome::Queued,
                };
                format!("create {made:?}, into {into:?}: {moved:?}")
            }
            12 => {
                let seen: Vec<char> = self.rig.world().lists.get(&list).map_or(vec![], |l| l.songs.chars().collect());
                let mut wanted = seen.clone();
                wanted.reverse();
                format!("reorder {list}: {:?}", editor.reorder(&list, text(&seen), text(&wanted)).await)
            }
            13 | 14 => {
                let Some(smart) = self.dice.pick(&self.lists("smart")) else { return "nothing".into() };
                let Ok(seen) = editor.rules(&smart).await else { return "nothing".into() };
                let versions: Vec<Version> = self.e.history.versions(&who(&self.e), &smart);
                if let Some(v) = self.dice.pick(&versions).filter(|_| self.dice.one_in(3)) {
                    return format!("restore {smart}: {:?}", editor.restore_rules(&smart, &v).await);
                }
                let new = object(if seen.rules == object(LOVED_ONES) { NOT_LOVED } else { LOVED_ONES });
                format!("rules of {smart}: {:?}", editor.save_rules(&smart, seen.rules, new, None).await)
            }
            15 | 16 => {
                let mut said = "hearts:".to_owned();
                for song in self.dice.some(&music, 5) {
                    let on = !self.rig.world().loved.contains(&song);
                    said += &format!(" {song} {on} {:?}", self.e.library.set_loved(&song.to_string(), on).await);
                }
                said
            }
            _ => {
                let gone = self.e.history.deleted(&who(&self.e));
                let Some(v) = self.dice.pick(&gone) else { return "nothing".into() };
                format!("bring back {}: {:?}", v.playlist, editor.bring_back(&v, "Back".into()).await)
            }
        }
    }

    /// What's noted is gone from there, and by what was done here.
    fn check(&self, after: &str) {
        let account = self.account();
        let w = self.rig.world();
        let now = w.all_now();
        for s in account.sources().expect("reads") {
            let noted: BTreeSet<_> = account.by_hand(&s.id).expect("reads").iter().flat_map(|s| s.chars()).collect();
            let has = now.get(&s.id).cloned().unwrap_or_default();
            let wrong: String = noted.intersection(&has).collect();
            assert!(wrong.is_empty(), "{} still has {wrong}, after {after}", s.id);
            let took = w.took.get(&s.id).cloned().unwrap_or_default();
            let wrong: String = noted.difference(&took).collect();
            assert!(wrong.is_empty(), "nothing here took {wrong} from {}, after {after}", s.id);
        }
    }

    /// These are gone from the server, by nobody's doing here.
    fn lose(&self, songs: &BTreeSet<char>) {
        let mut w = self.rig.world();
        w.music.retain(|s| !songs.contains(s));
        w.loved.retain(|s| !songs.contains(s));
        w.lists.values_mut().filter(|l| l.rules.is_none()).for_each(|l| l.songs.retain(|s| !songs.contains(&s)));
    }

    /// Something, on a line that may be bad, or with no line at all.
    async fn step(&mut self) -> String {
        self.heard().await;
        if self.dice.one_in(6) {
            self.pass().await;
        }
        if self.dice.one_in(8) {
            // Not much, and nothing here had to do with it.
            settled(&self.e).await;
            let few = self.dice.some(&self.music, 2);
            self.lose(&few.iter().copied().collect());
            tokio::time::sleep(LATE).await;
        }
        if self.dice.one_in(3) {
            // It's under way when the edit's made.
            self.e.downloads.sync_now();
            tokio::time::sleep(Duration::from_millis(self.dice.roll() % 30)).await;
        }
        let away = self.dice.one_in(6);
        if away {
            // What can't be asked for isn't noted, and then it does ask.
            settled(&self.e).await;
            self.rig.world().left = 0;
            self.e.set_network(true, false);
            until("out of reach", || !self.e.status.online()).await;
        } else if !self.calm && self.dice.one_in(3) {
            let n = self.dice.below(14);
            let mut w = self.rig.world();
            if self.dice.one_in(2) { w.mute = Some(n) } else { w.left = n }
        }
        let mut said = self.edit().await;
        if away {
            said = format!("away, {said}, {}", self.edit().await);
        }
        self.rig.world().mute = None;
        self.rig.back(&self.e).await;
        if self.dice.one_in(2) {
            settled(&self.e).await;
        }
        said
    }

    /// Whether there was enough to lose.
    async fn whole(mut self, seed: u64, aloud: bool) -> bool {
        for n in 0..14 {
            let said = self.step().await;
            if aloud {
                println!("{n}: {said}");
            }
            self.check(&format!("{said} (seed {seed}, step {n})"));
        }
        settled(&self.e).await;
        self.check(&format!("all of it (seed {seed})"));
        let account = self.account();
        let sources = || -> Vec<_> { account.sources().expect("reads").into_iter().map(|s| s.id).collect() };
        let held = |e: &Engine| e.downloads.shown().held.as_ref().map(|h| h.songs.clone());
        // Straight after the last edit sometimes, and with all of it seen at others.
        let seen = self.dice.one_in(2);
        for _ in 0..if seen { 3 } else { 0 } {
            tokio::time::sleep(LATE).await;
            self.pass().await;
        }
        assert!(!seen || !self.calm || held(&self.e).is_none(), "asked for nothing (seed {seed})");
        let keep: BTreeSet<char> = self.dice.some(&self.music, 5).into_iter().collect();
        let lost: BTreeSet<char> = {
            // Those a pass hasn't seen there yet aren't its to lose.
            let now = self.rig.world().all_now();
            let known = |s: &String| -> BTreeSet<char> {
                let claims = account.claims(s).expect("reads");
                claims.iter().flat_map(|c| c.chars()).filter(|c| now.get(s).is_some_and(|n| n.contains(c))).collect()
            };
            let has: BTreeSet<char> = sources().iter().flat_map(known).collect();
            let here = |s: &&char| self.e.downloads.file(&s.to_string()).is_some();
            has.iter().filter(here).filter(|s| !keep.contains(s)).copied().collect()
        };
        let here = self.music.iter().filter(|s| self.e.downloads.file(&s.to_string()).is_some()).count();
        let few = |n: usize| n < MANY || n * 2 <= here;
        if few(lost.len()) {
            return false;
        }
        self.lose(&self.music.iter().filter(|s| !keep.contains(s)).copied().collect());
        for _ in 0..4 {
            tokio::time::sleep(LATE).await;
            self.pass().await;
        }
        let asked: BTreeSet<char> = held(&self.e).unwrap_or_default().iter().flat_map(|s| s.chars()).collect();
        // As few as it doesn't ask about may go first, from a list that isn't late. They count towards the question. What a note
        // excuses doesn't, and none of this is.
        let first: BTreeSet<char> = account.lost_since(0).expect("reads").iter().flat_map(|s| s.chars()).collect();
        let excused: String = lost.iter().filter(|s| !asked.contains(s) && !first.contains(s)).collect();
        let (n, all) = (excused.chars().count(), lost.len());
        assert!(excused.is_empty(), "{n} of {all} went unasked: {excused} (seed {seed})");
        assert!(!asked.is_empty() && few(lost.difference(&asked).count()), "not asked (seed {seed})");
        let here = |s: &&char| self.e.downloads.file(&s.to_string()).is_some();
        assert!(asked.intersection(&lost).all(|s| here(&s)), "they're gone (seed {seed})");
        true
    }
}

async fn runs(seeds: std::ops::Range<u64>) {
    let one = std::env::var("SEIDR_SEED").ok().and_then(|s| s.parse::<u64>().ok());
    if let Some(seed) = one {
        if seeds.contains(&seed) || seeds.start == 0 && seed >= 24 {
            println!("enough: {}", Run::new(seed).await.whole(seed, true).await);
        }
        return;
    }
    let mut enough = false;
    for seed in seeds {
        enough |= Run::new(seed).await.whole(seed, false).await;
    }
    assert!(enough, "none had something to lose");
}

// SYN-190
#[tokio::test]
async fn after_any_edits_a_loss_is_asked_about() {
    runs(0..6).await;
}

#[tokio::test]
async fn after_any_edits_a_loss_is_asked_about_2() {
    runs(6..12).await;
}

#[tokio::test]
async fn after_any_edits_a_loss_is_asked_about_3() {
    runs(12..18).await;
}

#[tokio::test]
async fn after_any_edits_a_loss_is_asked_about_4() {
    runs(18..24).await;
}
