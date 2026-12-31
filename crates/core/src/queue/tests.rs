use std::collections::HashSet;
use std::sync::Arc;

use super::hidden::{self, Edit, Hidden};
use super::*;

/// The same for the same seed.
fn dice(seed: u64) -> impl FnMut(usize) -> usize {
    let mut s = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
    move |n| {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s % n as u64) as usize
    }
}

fn songs(n: usize) -> Vec<Song> {
    (0..n).map(|i| serde_json::from_str(&format!(r#"{{"id":"s{i}","title":"{i}"}}"#)).expect("a song")).collect()
}

struct Rig {
    q: Queue,
    keys: Keys,
}

impl Rig {
    fn new() -> Rig {
        Rig { q: Queue::default(), keys: Keys::new(1) }
    }

    fn play(&mut self, n: usize, first: Option<usize>, shuffle: Option<bool>) -> &mut Rig {
        let from = Context { name: "Album".into(), ..Context::default() };
        let all = self.keys.context(&songs(n), &from);
        assert!(self.q.start(all, first, shuffle, &mut dice(n as u64)));
        self
    }

    /// Adds songs called a, b, c.
    fn add(&mut self, names: &str) -> &mut Rig {
        let songs: Vec<Song> = names
            .chars()
            .map(|c| serde_json::from_str(&format!(r#"{{"id":"{c}","title":"{c}"}}"#)).expect("a song"))
            .collect();
        let added = self.keys.added(&songs, None);
        self.q.add(added);
        self
    }

    fn go(&mut self, song: &str) -> &mut Rig {
        let key = self.key(song);
        assert!(self.q.moved_to(&key));
        self
    }

    fn key(&self, song: &str) -> String {
        self.q.entries().iter().find(|e| e.song_id == song).expect("it's there").key.clone()
    }

    fn shuffle(&mut self, on: bool, fresh: bool) -> &mut Rig {
        self.q.set_shuffle(on, fresh, &mut dice(7));
        self
    }

    /// The songs, with the current one in brackets, and the album's as numbers.
    fn says(&self) -> String {
        let one = |(i, e): (usize, &Entry)| {
            let id = e.song_id.trim_start_matches('s');
            if Some(i) == self.q.at() { format!("[{id}]") } else { id.to_owned() }
        };
        self.q.entries().iter().enumerate().map(one).collect::<Vec<_>>().join(" ")
    }
}

#[test]
fn whats_added_plays_before_the_album_goes_on() {
    let mut r = Rig::new();
    r.play(5, Some(2), None).add("ab").add("c");
    assert_eq!(r.says(), "0 1 [2] a b c 3 4");
    assert_eq!((r.q.added(), r.q.context().and_then(|e| e.ctx_name.as_deref())), (3..6, Some("Album")));
    // The same song twice has two places.
    r.add("a");
    let keys: HashSet<_> = r.q.entries().iter().map(|e| e.key.clone()).collect();
    assert_eq!((keys.len(), song_of(&r.key("a"))), (9, "a"));
    assert!(r.q.clear_added() && !r.q.clear_added());
    assert_eq!(r.says(), "0 1 [2] 3 4");
}

#[test]
fn new_music_keeps_whats_been_added() {
    let mut r = Rig::new();
    r.play(5, Some(2), None).add("ab").go("a").play(6, Some(4), None);
    assert_eq!(r.says(), "0 1 2 3 [4] b 5");
    assert!(!r.q.start(vec![], None, Some(true), &mut dice(1)) && !r.q.shuffle, "nothing to play changes nothing");
    r.play(3, None, None);
    assert_eq!(r.says(), "[0] b 1 2");
}

#[test]
fn whats_playing_plays_on_into_what_begins_with_it() {
    let radio = |r: &mut Rig| {
        let from = Context { name: "Radio".into(), ..Context::default() };
        let mut like = songs(9).split_off(3);
        like.swap(0, 2);
        r.keys.context(&like, &from)
    };
    let mut r = Rig::new();
    r.play(9, Some(5), Some(true)).add("ab");
    let (key, all) = (r.key("s5"), radio(&mut r));
    assert!(r.q.carry_on(&all) && !r.q.shuffle);
    assert_eq!((r.says(), r.key("s5")), ("[5] a b 4 3 6 7 8".into(), key));
    assert_eq!(r.q.context().and_then(|e| e.ctx_name.as_deref()), Some("Radio"));
    // Shuffled and back, it's in the server's order again.
    r.shuffle(true, false).shuffle(false, false);
    assert_eq!(r.says(), "[5] a b 4 3 6 7 8");
    // One that was added by hand can begin it too.
    let mut r = Rig::new();
    r.play(4, Some(1), None).add("a").add("b").go("a");
    let mut all = radio(&mut r);
    all[0].song_id = "a".into();
    assert!(r.q.carry_on(&all));
    assert_eq!(r.says(), "[a] b 4 3 6 7 8");
    r.shuffle(true, false).shuffle(false, false);
    assert_eq!(r.says(), "[a] b 4 3 6 7 8");
    // Another song's playing.
    let all = radio(&mut r);
    assert!(!r.q.carry_on(&all));
    assert_eq!(r.says(), "[a] b 4 3 6 7 8");
}

#[test]
fn added_to_an_empty_queue_they_are_the_queue() {
    let mut r = Rig::new();
    r.add("ab");
    assert_eq!(r.says(), "[a] b");
    assert!(r.q.context().is_none());
}

#[test]
fn shuffled_the_chosen_song_is_first_and_nothings_earlier() {
    let mut r = Rig::new();
    r.play(20, Some(5), Some(true)).add("a");
    assert!(r.says().starts_with("[5] a ") && r.q.entries().len() == 21 && r.q.shuffle);
    // With none chosen it's any of them.
    let mut firsts = HashSet::new();
    for seed in 0..50 {
        let all = r.keys.context(&songs(20), &Context::default());
        r.q.start(all, None, Some(true), &mut dice(seed));
        firsts.insert(r.q.current().expect("one").song_id.clone());
    }
    assert!(firsts.len() > 8, "{firsts:?}");
    // Every song's there once, whatever the order.
    assert_eq!(r.q.songs().len(), 21);
    // A click leaves shuffle as it was, and Play switches it off.
    r.play(3, Some(1), None);
    assert!(r.q.shuffle && r.says().starts_with("[1]"));
    r.play(3, None, Some(false));
    assert!(!r.q.shuffle && r.says().starts_with("[0]"));
}

#[test]
fn shuffle_deals_the_whole_album_after_the_current_song() {
    let mut r = Rig::new();
    r.play(12, Some(5), None).add("ab").go("a").go("s6").add("c").shuffle(true, false);
    // a and b have played, and go. 0 to 5 are among what's coming.
    assert!(r.says().starts_with("[6] c "), "{}", r.says());
    assert_eq!((r.q.entries().len(), r.q.at()), (13, Some(0)));
    r.shuffle(false, false);
    assert_eq!(r.says(), "0 1 2 3 4 5 [6] c 7 8 9 10 11");
}

#[test]
fn shuffle_off_goes_on_from_the_next_of_the_album() {
    let mut r = Rig::new();
    r.play(6, Some(2), None).add("ab").go("a").shuffle(true, false);
    let next = r.q.context().expect("one").ctx_index;
    r.shuffle(false, false);
    // One that was added is playing: from the album's next song, whichever that was.
    let want: Vec<_> = (0..next).chain([-1, -1]).chain(next..6).collect();
    assert_eq!(r.q.entries().iter().map(|e| e.ctx_index).collect::<Vec<_>>(), want);
    // With none left after it, the whole album's next.
    let mut r = Rig::new();
    r.play(3, Some(2), None).add("a").go("a").shuffle(true, false);
    r.q.entries.truncate(1);
    r.shuffle(false, false);
    assert_eq!(r.says(), "[a]");
    let mut r = Rig::new();
    r.play(3, Some(2), None).add("a").go("a").shuffle(false, false);
    assert_eq!(r.says(), "[a] 0 1 2");
}

#[test]
fn shuffled_again_its_the_same_order() {
    let mut r = Rig::new();
    r.play(12, Some(3), Some(true));
    let dealt = r.says();
    r.shuffle(false, false);
    assert_eq!(r.says(), "0 1 2 [3] 4 5 6 7 8 9 10 11");
    r.shuffle(true, false);
    assert_eq!(r.says(), dealt);
    // Moved on meanwhile, it's the same order around another song.
    r.shuffle(false, false).go("s7").shuffle(true, false);
    assert_eq!(r.says().replace(['[', ']'], ""), dealt.replace(['[', ']'], ""));
    assert_eq!(r.q.current().expect("one").song_id, "s7");
    // One taken out, it's another.
    r.shuffle(false, false);
    let key = r.key("s9");
    r.q.remove(&key);
    r.shuffle(true, false);
    assert_eq!(r.q.at(), Some(0));
    // Asked for a new one, it's new, and shuffle's on.
    let (before, mut other) = (r.says(), dice(99));
    r.q.set_shuffle(true, true, &mut other);
    assert!(r.says() != before && r.q.shuffle && r.q.current().expect("one").song_id == "s7");
}

#[test]
fn moving_and_taking_out_leave_the_current_song() {
    let mut r = Rig::new();
    r.play(5, Some(2), None);
    let k = |r: &Rig, s: &str| r.key(s);
    let (a, b, c, d) = (k(&r, "s0"), k(&r, "s1"), k(&r, "s2"), k(&r, "s4"));
    assert!(r.q.shift(&d, Some(&a)));
    assert_eq!(r.says(), "4 0 1 [2] 3");
    assert!(r.q.shift(&a, None));
    assert_eq!(r.says(), "4 1 [2] 3 0");
    assert!(r.q.shift(&c, Some(&d)));
    assert_eq!(r.says(), "[2] 4 1 3 0");
    assert!(!r.q.shift(&c, Some(&c)) && !r.q.shift("gone", Some(&c)));
    assert!(!r.q.remove(&c) && r.q.remove(&b) && !r.q.remove(&b));
    assert!(r.q.shift(&d, Some(&c)) && r.q.remove(&d));
    assert_eq!(r.says(), "[2] 3 0");
}

#[test]
fn previous_and_repeat() {
    let mut r = Rig::new();
    r.play(3, Some(1), None);
    let back = |r: &Rig, at| r.q.previous(at).map(|e| e.song_id.clone());
    assert_eq!((back(&r, 3.0), back(&r, 3.1)), (Some("s0".into()), None));
    r.go("s0");
    assert_eq!(back(&r, 0.0), None);
    r.q.cycle_repeat();
    assert_eq!((r.q.repeat, back(&r, 0.0)), (Repeat::All, Some("s2".into())));
    r.go("s2");
    assert!(r.q.has_next());
    r.q.cycle_repeat();
    assert_eq!((r.q.repeat, r.q.has_next()), (Repeat::One, false));
    r.q.cycle_repeat();
    assert_eq!(r.q.repeat, Repeat::Off);
    // One song on repeat all goes back to its own start.
    r.play(1, None, None).q.repeat = Repeat::All;
    assert_eq!(back(&r, 0.0), None);
}

#[test]
fn hiding_moves_on_and_putting_back_undoes_it() {
    let mut r = Rig::new();
    r.play(6, Some(2), None).add("a");
    let whole = r.says();
    let odd = |s: &str| matches!(s, "s1" | "s3");
    assert_eq!(r.q.hide(odd), Some(Hid::Others));
    assert_eq!((r.says().as_str(), r.q.hide(odd)), ("0 [2] a 4 5", None));
    assert!(r.q.unhide(|_| false) && !r.q.unhide(|_| false));
    assert_eq!(r.says(), whole);
    // The current one goes: the next one's current.
    assert_eq!(r.q.hide(|s| matches!(s, "s2" | "a" | "s0")), Some(Hid::Current));
    assert_eq!(r.says(), "1 [3] 4 5");
    r.q.unhide(|_| false);
    assert_eq!(r.says(), "0 1 2 a [3] 4 5");
    // Nothing after it.
    r.go("s4");
    assert_eq!(r.q.hide(|s| matches!(s, "s4" | "s5")), Some(Hid::TheRest));
    assert_eq!(r.says(), "0 1 2 a [3]");
    // All of it, and back.
    assert_eq!(r.q.hide(|_| true), Some(Hid::TheRest));
    assert!(r.q.is_empty() && r.q.at().is_none() && r.q.current().is_none());
    assert!(r.q.unhide(|_| false));
    assert_eq!(r.q.entries().len(), 7);
}

#[test]
fn a_saved_queue_comes_back_as_it_was() {
    let mut r = Rig::new();
    r.play(6, Some(2), Some(true)).add("a").q.hide(|s| s == "s4");
    r.q.repeat = Repeat::All;
    let text = serde_json::to_string(&r.q.saved()).expect("json");
    let read = || serde_json::from_str::<Saved>(&text).expect("read");
    let place = r.q.place_at(12.5);
    let (back, at) = Queue::restored(read(), place.clone());
    assert_eq!((back.saved(), at), (r.q.saved(), 12.5));
    // The place moves on with the songs, without the queue being written again.
    let key = back.entries()[3].key.clone();
    let (later, at) = Queue::restored(read(), Some(Place { index: 3, key: key.clone(), at: 4.0 }));
    assert_eq!((later.at(), at), (Some(3), 4.0));
    // From another queue, or nonsense, it doesn't count.
    for p in [Place { index: 2, key, at: 4.0 }, Place { index: 99, key: "x".into(), at: 1.0 }] {
        assert_eq!(Queue::restored(read(), Some(p)).1, 0.0);
    }
    // An entry that's there twice is there once.
    let mut twice = r.q.saved();
    twice.entries.extend(twice.entries.clone());
    twice.index = twice.entries.len() - 1;
    let (once, _) = Queue::restored(twice, None);
    assert_eq!((once.entries().len(), once.at()), (6, Some(5)));
    assert_eq!(Queue::restored(Saved::default(), place), (Queue::default(), 0.0));
}

// Android's HiddenQueueTest, from here on.

fn e(song: &str) -> Entry {
    Arc::new(QueueEntry::new(format!("{song}|0"), song, song))
}

fn list(songs: &str) -> Vec<Entry> {
    songs.split_whitespace().map(e).collect()
}

fn hide(songs: &str, bad: &str) -> (Vec<Entry>, Vec<Hidden>) {
    hidden::hide(&list(songs), |s| bad.contains(s)).unwrap_or_else(|| (list(songs), vec![]))
}

fn back(all: &[Entry], hidden: &[Hidden], bad: &str) -> (String, Vec<Hidden>) {
    let (all, hidden) = hidden::restore(all, hidden.to_vec(), |s| bad.contains(s));
    (all.iter().map(|e| e.song_id.as_str()).collect::<Vec<_>>().join(" "), hidden)
}

#[test]
fn hides_bad_songs_with_their_neighbours() {
    let (left, gone) = hide("a x b y z c", "xyz");
    assert_eq!(left, list("a b c"));
    let sides: Vec<_> = gone.iter().map(|h| (h.before.as_deref(), h.after.as_deref())).collect();
    let (a, b, c) = (Some("a|0"), Some("b|0"), Some("c|0"));
    assert_eq!(sides, [(a, b), (b, c), (b, c)]);
}

#[test]
fn fixed_songs_go_back_in_order() {
    let (left, gone) = hide("a x y b", "xy");
    assert_eq!(back(&left, &gone, ""), ("a x y b".into(), vec![]));
    // One at a time.
    let (first, rest) = hidden::restore(&left, gone, |s| s == "x");
    assert_eq!(first, list("a y b"));
    assert_eq!(back(&first, &rest, "").0, "a x y b");
}

#[test]
fn falls_back_to_the_next_neighbour() {
    let (left, gone) = hide("a x b", "x");
    assert_eq!(back(&left[1..], &gone, "").0, "x b");
    let (left, gone) = hide("x y a", "xy");
    assert_eq!(back(&left, &gone, "").0, "x y a");
}

/// As [`hide`], on a queue that's lost some already.
fn hide_more(left: &[Entry], gone: Vec<Hidden>, bad: &str) -> (Vec<Entry>, Vec<Hidden>) {
    let (now, more) = hidden::hide(left, |s| bad.contains(s)).expect("hidden");
    (now, hidden::add(left, gone, more))
}

#[test]
fn one_whose_neighbour_is_hidden_too_still_goes_back() {
    for (first, then) in [("a", "b"), ("d", "c"), ("b", "c"), ("c", "b")] {
        let (left, gone) = hide("a b c d", first);
        let (left, gone) = hide_more(&left, gone, then);
        let (now, rest) = back(&left, &gone, then);
        let without: Vec<_> = "a b c d".split(' ').filter(|s| *s != then).collect();
        assert_eq!((now.as_str(), rest.len()), (without.join(" ").as_str(), 1), "{first}, {then}");
        assert_eq!(back(&list(&now), &rest, "").0, "a b c d", "{first}, {then}");
    }
}

/// A queue of its own, as [`super::Queue`] hides and puts back.
fn queue_of(songs: &str) -> Queue {
    Queue { entries: list(songs), ..Queue::default() }
}

fn shows(q: &Queue) -> String {
    q.entries().iter().map(|e| e.song_id.as_str()).collect::<Vec<_>>().join(" ")
}

#[test]
fn a_queue_hidden_whole_doesnt_come_back_into_a_later_one() {
    let mut q = queue_of("a b");
    q.hide(|_| true);
    assert_eq!((shows(&q).as_str(), q.hidden().len()), ("", 2));
    // Still there while nothing's taken its place.
    q.hide(|_| true);
    assert_eq!(q.hidden().len(), 2);
    // Another is started, and that's hidden whole too.
    q.entries = list("x y");
    q.hide(|_| true);
    assert!(q.unhide(|_| false));
    assert_eq!(shows(&q), "x y");
}

#[test]
fn a_queue_hidden_whole_comes_back_a_piece_at_a_time() {
    let mut q = queue_of("a b c");
    q.hide(|_| true);
    for (bad, now) in [("ac", "b"), ("c", "a b"), ("", "a b c")] {
        q.unhide(|s| bad.contains(s));
        q.hide(|s| bad.contains(s));
        assert_eq!(shows(&q), now);
    }
}

#[test]
fn any_order_of_hiding_and_fixing_ends_up_as_it_was() {
    // The same numbers every time.
    let mut seed = 3_u64;
    let mut random = |n: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % n
    };
    for round in 0..2_000 {
        let songs: Vec<String> = (0..=random(7)).map(|i| format!("s{i}")).collect();
        let mut q = queue_of(&songs.join(" "));
        let mut bad = HashSet::new();
        for _ in 0..3 {
            bad.extend(songs.iter().filter(|_| random(3) == 0).cloned());
            q.hide(|s| bad.contains(s));
        }
        // A few at a time, then all.
        while !bad.is_empty() {
            let mut left: Vec<String> = bad.drain().collect();
            left.sort();
            bad = left.into_iter().filter(|_| random(2) == 0).collect();
            q.unhide(|s| bad.contains(s));
            let there: Vec<&str> = songs.iter().map(String::as_str).filter(|s| !bad.contains(*s)).collect();
            assert_eq!(shows(&q), there.join(" "), "{round}");
            q.hide(|s| bad.contains(s));
        }
    }
}

#[test]
fn a_replaced_queue_drops_the_old_hidden_songs() {
    let (_, gone) = hide("a x b", "x");
    assert_eq!(back(&list("p q"), &gone, ""), ("p q".into(), vec![]));
    assert_eq!(back(&list("p q"), &gone, "x"), ("p q".into(), vec![]));
}

#[test]
fn still_bad_stays_hidden() {
    let (left, gone) = hide("a x b", "x");
    assert_eq!(back(&left, &gone, "x"), ("a b".into(), gone));
}

#[test]
fn a_wholly_bad_queue_only_returns_to_an_empty_one() {
    let (left, gone) = hide("x", "x");
    assert_eq!(back(&left, &gone, "").0, "x");
    assert_eq!(back(&list("p"), &gone, "").0, "p");
}

#[test]
fn one_that_came_back_while_hidden_is_put_back_once() {
    let all = "a x b y c";
    let (left, gone) = hide(all, "xy");
    let twice = hidden::add(&list(all), gone.clone(), hide(all, "xy").1);
    assert_eq!((twice.len(), back(&left, &twice, "").0.as_str()), (2, all));
    assert_eq!(back(&list(all), &gone, "").0, all);
    assert_eq!(back(&left, &[gone.clone(), gone].concat(), "").0, all);
}

#[test]
fn only_so_many_are_kept_the_newest() {
    let many = |from: usize, n| -> Vec<Hidden> {
        (from..from + n).map(|i| Hidden { entry: e(&format!("s{i}")), before: None, after: None }).collect()
    };
    let all = hidden::add(&[], many(0, 900), many(900, 300));
    assert_eq!((all.len(), all[0].entry.song_id.as_str()), (hidden::MOST, "s200"));
}

fn run(old: &[&str], new: &[&str], current: Option<&str>) {
    let mut q = old.to_vec();
    let edits = hidden::edits(old, new, current);
    assert!(edits.len() <= 3);
    let next = current.and_then(|c| {
        let at = old.iter().position(|k| *k == c)?;
        old[at + 1..].iter().find(|k| new.contains(k))
    });
    for Edit { from, to, new_from, new_to } in edits {
        assert!(!q[from..to].iter().any(|k| Some(*k) == current || Some(k) == next));
        q.splice(from..to, new[new_from..new_to].iter().copied());
    }
    assert_eq!(q, new);
}

#[test]
fn any_number_of_songs_takes_three_edits() {
    let mut below = dice(7);
    for _ in 0..500 {
        let all: Vec<String> = (0..below(60)).map(|i| format!("s{i}")).collect();
        let all: Vec<&str> = all.iter().map(String::as_str).collect();
        let some: Vec<&str> = all.iter().copied().filter(|_| below(3) > 0).collect();
        let current = if some.is_empty() { None } else { Some(some[below(some.len())]) };
        run(&all, &some, current);
        run(&some, &all, current);
    }
    assert!(hidden::edits(&["a", "b"], &["a", "b"], Some("a")).is_empty());
    let later = Edit { from: 3, to: 4, new_from: 3, new_to: 3 };
    assert_eq!(hidden::edits(&["a", "b", "c", "x", "d"], &["a", "b", "c", "d"], Some("b")), [later]);
}

/// Clean mode on and off again, whatever's hidden, never loses or moves a song.
#[test]
fn hidden_and_put_back_its_the_same_queue() {
    let mut below = dice(3);
    for n in 1..80 {
        let mut r = Rig::new();
        r.play(n, Some(below(n)), None);
        let whole = r.q.entries().to_vec();
        let bad: HashSet<usize> = (0..n).filter(|_| below(2) == 0).collect();
        let bad = |s: &str| bad.contains(&s[1..].parse().expect("a number"));
        let current = r.q.current().cloned().filter(|c| !bad(&c.song_id));
        r.q.hide(bad);
        assert!(current.is_none() || r.q.current() == current.as_ref());
        r.q.unhide(|_| false);
        assert_eq!(r.q.entries(), whole);
    }
}
