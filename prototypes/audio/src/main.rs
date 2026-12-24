//! audioproto all [part of a case name]      every case on every design, several at once
//! audioproto <own|playbin3|concat> <case>   one case, one line: design, case, verdict, what was measured
use audioproto::{analyse::{self, Kind}, capsink::*, own::Own, server, signal::*, stock::Stock, *};
use gst::prelude::*;
use std::{path::PathBuf, process::{Command, Stdio}, time::{Duration, Instant}};

const CASES: &[&str] = &["join48", "join44", "join96_24", "seek1", "seek3", "seek10", "seek_twice", "pause1", "pause_across", "pause_seek", "late2", "late05", "late01", "late_none", "short",
    "http", "http_seek3", "http_slow", "http_norange", "http_drop", "http_stall6", "http_stall14", "http_stall_next", "http_idle", "stall_skip", "missing", "mixed", "join44on48", "slow_first", "skip_rate",
    "mp3", "mp3_lame", "mp3_seek", "opus", "m4a", "ogg", "skip", "skip_http", "gain", "heard", "offset", "nap", "tap", "unplug", "unplug_other"];
const DESIGNS: &[&str] = &["own", "playbin3", "concat"];

struct T { dir: PathBuf, port: u16, log: server::Log, cap: Shared, p: Box<dyn Player>, own: Option<Own>, card: Option<pwcard::Card>, sink: gst::Element, note: Vec<String>, ok: bool, near: bool }
impl T {
    fn new(design: &str, caps48: bool) -> T {
        let dir = PathBuf::from(std::env::var("AUDIO_FILES").unwrap_or("target/files".into())).canonicalize().unwrap();
        let (port, log) = server::start(dir.clone());
        let (s, mut cap) = CapSink::new();
        let mut s: gst::Element = s.upcast();
        let mut card = None;
        if let Ok(k) = std::env::var("SINK") {
            let c = pwcard::Card::new(&format!("proto_{}_{}", design, std::process::id()));
            s = gst::ElementFactory::make(&k).build().unwrap();
            s.set_property(if k == "pulsesink" { "device" } else { "target-object" }, &c.name);
            cap = c.cap.clone(); card = Some(c);
        }
        let sink = s.clone();
        if caps48 {
            // A card that only does 48 kHz
            let b = gst::Bin::new();
            let f = gst::ElementFactory::make("capsfilter").property("caps", gst::Caps::builder("audio/x-raw").field("rate", 48000i32).build()).build().unwrap();
            b.add_many([&f, &s]).unwrap(); f.link(&s).unwrap();
            b.add_pad(&gst::GhostPad::with_target(&f.static_pad("sink").unwrap()).unwrap()).unwrap();
            s = b.upcast();
        }
        let mut own = None;
        let p: Box<dyn Player> = match design {
            "own" => { let o = Own::new(&s, 0.1, if caps48 { Some(48000) } else { None }); own = Some(o.clone()); Box::new(o) }
            d => Box::new(Stock::new(&s, d == "concat")),
        };
        T { dir, port, log, cap, p, own, card, sink, note: vec![], ok: true, near: false }
    }
    fn file(&self, id: u32, name: &str) -> Song { Song { id, uri: format!("file://{}/{name}", self.dir.display()), gain: 1.0, ..Song::default() } }
    fn http(&self, id: u32, mode: &str, name: &str) -> Song { Song { id, uri: format!("http://127.0.0.1:{}/{mode}/{name}", self.port), gain: 1.0, reopen: mode == "mp3", length: None } }
    fn say(&mut self, s: impl Into<String>) { self.note.push(s.into()); }
    fn must(&mut self, ok: bool, s: impl Into<String>) { let s = s.into(); if !ok { self.ok = false; } self.note.push(format!("{}{s}", if ok { "" } else { "FAIL " })); }
    /// Waits until this song is heard at (or past) this position.
    fn until(&mut self, id: u32, pos: f64) -> bool {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(40) {
            if self.p.heard().is_some_and(|h| h.0 == id && h.1 >= pos) { return true }
            std::thread::sleep(Duration::from_millis(2));
        }
        let h = self.p.heard();
        self.must(false, format!("never heard song {id} at {pos:.2} (now {h:?})"));
        false
    }
    fn wait(&self, s: f64) { std::thread::sleep(Duration::from_secs_f64(s)); }
    /// Waits for the end of the queue and returns what was heard.
    fn end(&mut self, secs: u64) -> Capture {
        let t = Instant::now();
        while !self.p.events().iter().any(|e| e.1 == Event::End) {
            if t.elapsed() > Duration::from_secs(secs) { let h = self.p.heard(); self.must(false, format!("never ended (heard {h:?})")); break }
            std::thread::sleep(Duration::from_millis(20));
        }
        self.wait(0.4);
        self.cap.lock().unwrap().clone()
    }
    /// The whole capture must be these source stretches, sample for sample.
    fn exact(&mut self, c: &Capture, bits: u32, want: &[(u64, u64)], silence: bool) {
        let r = analyse::runs(&c.data, c.rate(), bits, &[1.0]);
        let o = analyse::off_by(&r, want, silence);
        self.near |= o.is_some_and(|o| o > 0);
        self.must(o.is_some(), format!("{}{}", analyse::text(&r), match o { Some(o) if o > 0 => format!(" ({o} frame missing at a join or the start)"), _ => String::new() }));
    }
    /// Across fades: no source frame missing or twice between the exact stretches, and no jump in volume.
    fn faded(&mut self, c: &Capture, want: &[(u64, u64)]) { self.faded_at(c, 16, want) }
    fn faded_at(&mut self, c: &Capture, bits: u32, want: &[(u64, u64)]) {
        let rate = c.rate();
        let r = analyse::runs(&c.data, rate, bits, &[1.0]);
        let sounds = |i: usize| c.data[2 * i] != 0.0 || c.data[2 * i + 1] != 0.0;
        let mut last: Option<(usize, u64)> = None;
        let (mut got, mut step): (Vec<(u64, u64)>, f32) = (vec![], 0.0);
        for x in &r {
            let Kind::Source { from, .. } = x.kind else { continue };
            if x.len < 200 { continue }
            let to = from + x.len as u64;
            if let Some((end, n)) = last && x.at > end {
                // The longest silence splits the fade down from the fade up.
                let (mut quiet, mut i) = ((x.at, x.at), end);
                while i < x.at { let a = i; while i < x.at && !sounds(i) { i += 1 } if i - a > quiet.1 - quiet.0 { quiet = (a, i); } i += 1; }
                let (down, up) = if quiet.1 - quiet.0 > 20 { ((end, quiet.0), (quiet.1, x.at)) } else {
                    // Straight from one song into the next: the volume is lowest at the change.
                    let k = want.iter().filter(|w| w.0 > n && from >= w.0).map(|w| x.at - (from - w.0) as usize).find(|k| *k > end && *k < x.at);
                    if let Some(k) = k { quiet = (k, k); }
                    k.map_or(((end, x.at), (x.at, x.at)), |k| ((end, k), (k, x.at)))
                };
                let miss = from as i64 - n as i64 - (down.1 - down.0) as i64 - (up.1 - up.0) as i64;
                let vol = |i: usize, n: u64| { let f = frame(n, rate, bits); (f[1].abs() > 0.05).then(|| c.data[2 * i + 1] / f[1]) };
                let mut worst = |v: Vec<f32>| step = step.max(v.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max));
                worst(std::iter::once(1.0).chain((down.0..down.1).filter_map(|i| vol(i, n + (i - down.0) as u64))).chain((down.1 < x.at).then_some(0.0)).collect());
                worst((down.1 < x.at).then_some(0.0).into_iter().chain((up.0..up.1).filter_map(|i| vol(i, from - (x.at - i) as u64))).chain(std::iter::once(1.0)).collect());
                let ms = |r: (usize, usize)| (r.1 - r.0) as f64 * 1e3 / rate as f64;
                self.say(format!("down {:.0} ms, silent {:.0}, up {:.0}, frames missing {miss}", ms(down), ms(quiet), ms(up)));
                // A frame or two at volume zero can't be told from silence.
                if (0..3).contains(&miss) { got.last_mut().unwrap().1 = to } else { got.push((from - (up.1 - up.0) as u64, to)); got.iter_mut().rev().nth(1).unwrap().1 += (down.1 - down.0) as u64; }
            } else { match got.last_mut() { Some(g) if g.1 == from => g.1 = to, _ => got.push((from, to)) } }
            last = Some((x.at + x.len, to));
        }
        self.must(step < 0.03, format!("largest volume step {step:.4}"));
        let near = got.len() == want.len() && got.iter().zip(want).all(|(g, w)| g.0.abs_diff(w.0) < 600 && g.1.abs_diff(w.1) < rate as u64 / 2);
        self.must(near, format!("heard {got:?}"));
    }
    /// Tones: how far out of place the sound is just before and just after each join, and the worst error across it.
    fn tones(&mut self, c: &Capture, joins: &[f64], end: f64, limit: f32) {
        let r = c.rate() as f64;
        let fs = c.data.as_chunks::<2>().0;
        let Some(first) = fs.iter().position(|f| f[0].abs() > 1e-4) else { return self.must(false, "nothing heard") };
        let len = fs.iter().rposition(|f| f[0].abs() > 1e-4).unwrap() + 1 - first;
        self.say(format!("{len} frames heard of {:.0} at {} Hz", end * r, c.rate()));
        let (win, near) = ((r * 0.04) as usize, (r * 0.01) as i64);
        let mut off = 0i64;
        // Resampling can put everything a fraction of a frame out: measure that once, away from the joins.
        let mid = first + (joins[0] * 0.5 * r) as usize;
        let (whole, _) = analyse::shift(&c.data, c.rate(), mid, win, (mid - first) as f64 / r, 3000);
        let part = (-20..=20).map(|k| whole as f64 + k as f64 / 20.0).min_by(|x, y| { let e = |s: f64| analyse::rms(&c.data, c.rate(), mid, win, (mid - first) as f64 / r + s / r); e(*x).total_cmp(&e(*y)) }).unwrap() / r;
        off -= whole;
        let part = part - whole as f64 / r;
        for j in joins {
            let j = &(j + part);
            // Where the join should be in the capture, given what earlier ones lost or added
            let at = first as i64 + (j * r).round() as i64 + off;
            if at + 9000 > fs.len() as i64 { self.must(false, format!("join {j:.2}: capture too short")); break }
            let (a, ea) = analyse::shift(&c.data, c.rate(), (at - near - win as i64) as usize, win, j - (near + win as i64) as f64 / r, 3000);
            let e0 = at - a;
            let (b, eb) = analyse::shift(&c.data, c.rate(), (e0 + 4000) as usize, win, j + 4000.0 / r, 6000);
            let w = analyse::worst(&c.data, c.rate(), (e0 - near) as usize, near as usize * 2, j - near as f64 / r);
            let base = analyse::worst(&c.data, c.rate(), (e0 - 12 * near) as usize, near as usize * 10, j - 12.0 * near as f64 / r);
            // b > 0: the sound is ahead of where it should be, so frames were lost; b < 0: frames were added
            self.must((if limit == 0.1 { b == 0 } else { b.abs() <= 1 }) && w.0 < limit, format!("join at {j:.2} s: {:+} frames (rms {ea:.4} before, {eb:.4} after), worst error {:.4} at {:+} (usual {:.4})", -b, w.0, w.1 as i64 - e0, base.0));
            off = e0 - b - first as i64 - (j * r).round() as i64;
        }
    }
    fn events(&self, t0: Instant) -> String {
        self.p.events().iter().map(|(t, e)| format!("{:.2}:{e:?}", t.saturating_duration_since(t0).as_secs_f64())).collect::<Vec<_>>().join(" ")
    }
}
fn ms(a: Instant, b: Instant) -> f64 { if a > b { (a - b).as_secs_f64() * 1e3 } else { -(b - a).as_secs_f64() * 1e3 } }

fn files(dir: &std::path::Path) {
    exact(dir, "l48", 48000, 16); exact(dir, "l44", 44100, 16); exact(dir, "l96", 96000, 24);
    let big = dir.join("big.flac");
    if !big.exists() { let w = dir.join("big.wav"); wav(&w, 96000, 2, 24, 38 * 96000, |k, c| frame(k, 96000, 24)[c as usize] as f64); assert!(Command::new("flac").args(["-s", "-f", "-o"]).arg(&big).arg(&w).status().unwrap().success()); std::fs::remove_file(w).unwrap(); }
    let flac: &[&str] = &[];
    for (i, (r, ch)) in [(48000, 2), (44100, 2), (96000, 2), (44100, 1), (48000, 6), (48000, 2)].into_iter().enumerate() { toned(dir, &format!("mix_{i}.flac"), r, ch, i as f64 * 4.0, 4.0, flac); }
    let parts = [(0.0, 5.0), (5.0, 2.5), (7.5, 5.0)];
    let e: [(&str, &[&str], u32); 5] = [("mp3", &["-b:a", "256k"], 44100), ("opus", &["-c:a", "libopus", "-b:a", "192k"], 48000), ("m4a", &["-c:a", "aac", "-b:a", "256k"], 44100), ("ogg", &["-c:a", "libvorbis", "-q:a", "8"], 44100), ("flac", &[], 44100)];
    for (x, a, r) in e { for (i, (from, n)) in parts.into_iter().enumerate() { toned(dir, &format!("t_{i}.{x}"), r, 2, from, n, a); } }
    for i in 0..3 { let o = dir.join(format!("lame_{i}.mp3")); if !o.exists() { let w = dir.join(format!("lame_{i}.wav"));
        assert!(Command::new("ffmpeg").args(["-v", "error", "-y", "-i"]).arg(dir.join(format!("t_{i}.flac"))).args(["-c:a", "pcm_s16le"]).arg(&w).status().unwrap().success());
        assert!(Command::new("lame").args(["--quiet", "-b", "256"]).arg(&w).arg(&o).status().unwrap().success()); std::fs::remove_file(w).unwrap(); } }
    toned(dir, "long.flac", 44100, 2, 0.0, 20.0, flac); toned(dir, "after.flac", 44100, 2, 20.0, 4.0, flac);
}

fn case(design: &str, name: &str) -> (&'static str, Vec<String>) {
    let mut t = T::new(design, name == "join44on48");
    let s: Vec<u64> = std::iter::once(0).chain(CUT48.iter().scan(0, |a, c| { *a += c; Some(*a) })).collect();
    let fr = |x: f64| (x * 48000.0).round() as u64;
    let len0 = CUT48[0] as f64 / 48000.0;
    let l48 = |t: &T, i: usize| t.file(i as u32 + 1, &format!("l48_{i}.flac"));
    // Capture frame minus source frame, from the first exact stretch
    let base_of = |c: &Capture| analyse::runs(&c.data, 48000, 16, &[1.0]).iter().find_map(|r| if let Kind::Source { from, .. } = r.kind && r.len > 480 { Some(r.at as i64 - from as i64) } else { None }).unwrap_or(0);
    let t0 = Instant::now();
    match name {
        "join48" | "join44" | "join96_24" => {
            let (set, rate, bits) = match name { "join48" => ("l48", 48000, 16), "join44" => ("l44", 44100, 16), _ => ("l96", 96000, 24) };
            t.p.play((0..5).map(|i| t.file(i + 1, &format!("{set}_{i}.flac"))).collect(), 0.0);
            let c = t.end(60);
            t.exact(&c, bits, &[(0, CUT48.iter().map(|c| c * rate / 48000).sum())], false);
        }
        "short" => {
            t.p.play([2, 1, 2, 2, 4].iter().enumerate().map(|(k, i)| Song { id: k as u32 + 1, ..l48(&t, *i) }).collect(), 0.0);
            let c = t.end(30);
            let w: Vec<_> = [2, 1, 2, 2, 4].iter().map(|i| (s[*i], s[*i + 1])).collect();
            t.exact(&c, 16, &w, false);
        }
        "seek1" | "seek3" | "seek10" | "http_seek3" | "seek_twice" => {
            let x = match name { "seek1" => 1.0, "seek10" => 10.0, _ => 3.0 };
            let h = name.starts_with("http");
            t.p.play((0..3).map(|i| if h { t.http(i + 1, "ok", &format!("l48_{i}.flac")) } else { l48(&t, i as usize) }).collect(), 0.0);
            t.until(1, 1.5);
            let mut to = len0 - x;
            let at = Instant::now();
            t.p.seek(to);
            // Once the next song is certainly lined up, go back again.
            if name == "seek_twice" { t.until(1, len0 - 1.0); to = len0 - 6.0; t.p.seek(to); }
            let c = t.end(40);
            let r = analyse::runs(&c.data, 48000, 16, &[1.0]);
            t.say(analyse::text(&r));
            // The last jump must land on the asked frame (5 ms of it may be faded), then run to the end unbroken.
            let mut l = (0, 0, 0);
            for r in &r { if let Kind::Source { from, .. } = r.kind && r.len > 480 { if r.at > 480 && (l.1..l.1 + 3).contains(&from) { if from > l.1 { t.near = true; } l.1 = from + r.len as u64; } else { l = (from, from + r.len as u64, r.at); } } }
            t.must(l.0.abs_diff(fr(to)) <= 260 && l.1 == s[3], format!("after the seek {}..{} (asked {}, end {})", l.0, l.1, fr(to), s[3]));
            if name != "seek_twice" && let Some(w) = c.heard_at(l.2) { t.say(format!("heard {:.0} ms after asking", ms(w, at))); }
        }
        "pause1" | "pause_across" | "pause_seek" => {
            t.p.play((0..3).map(|i| l48(&t, i)).collect(), len0 - 4.0);
            t.until(1, if name == "pause_across" { len0 - 0.25 } else { len0 - 1.0 });
            t.p.pause(); t.wait(1.2);
            if name == "pause_seek" { t.p.seek(len0 - 2.0); t.wait(0.3); }
            t.p.resume();
            let c = t.end(30);
            if name == "pause_seek" { t.faded(&c, &[(fr(len0 - 4.0), fr(len0 - 0.8)), (fr(len0 - 2.0), s[3])]); } else { t.faded(&c, &[(fr(len0 - 4.0), s[3])]); }
        }
        "late2" | "late05" | "late01" | "late_none" => {
            let x = match name { "late05" => 0.5, "late01" => 0.15, _ => 2.0 };
            t.p.play(vec![l48(&t, 0), l48(&t, 1)], len0 - 6.0);
            t.until(1, len0 - x);
            t.p.set_next(if name == "late_none" { vec![] } else { vec![l48(&t, 3)] });
            let c = t.end(30);
            let mut w = vec![(fr(len0 - 6.0), s[1])];
            if name != "late_none" { w.push((s[3], s[4])); }
            t.exact(&c, 16, &w, false);
        }
        "http" | "http_slow" | "http_norange" | "http_drop" | "http_stall6" | "http_stall14" | "http_stall_next" => {
            let m = match name {
                "http" => ["ok"; 3], "http_norange" => ["norange"; 3], "http_slow" => ["kbps=2200"; 3],
                "http_drop" => ["drop=900000", "drop=200000", "ok"],
                "http_stall6" => ["stall=600000:6000", "ok", "ok"], "http_stall14" => ["stall=600000:14000", "ok", "ok"],
                _ => ["ok", "stall=100000:3000", "ok"],
            };
            t.p.play((0..3).map(|i| t.http(i as u32 + 1, m[i], &format!("l48_{i}.flac"))).collect(), 0.0);
            let c = t.end(60);
            if name == "http_stall14" || name == "http_stall6" { t.faded(&c, &[(0, s[3])]); } else { t.exact(&c, 16, &[(0, s[3])], false); }
            let e = t.events(t0); t.say(e);
        }
        "http_idle" => {
            // Paused with its buffer full, the server hangs up after 2 s. Play goes on from where it was.
            t.p.play(vec![t.http(1, "idle=2000", "big.flac")], 0.0);
            t.until(1, 4.0); t.p.pause(); t.wait(6.0); t.p.resume();
            let c = t.end(60);
            t.faded_at(&c, 24, &[(0, 38 * 96000)]);
            let l: Vec<_> = t.log.lock().unwrap().iter().map(|l| l.1.clone()).collect(); t.say(format!("{l:?}"));
            let e = t.events(t0); t.say(e);
        }
        // The first song takes 4 s to arrive, or a skip goes to another rate: the output must end up at that song's rate, with none of it lost.
        "slow_first" | "skip_rate" => {
            if name == "slow_first" { t.p.play(vec![t.http(1, "stall=0:4000", "l44_4.flac")], 0.0); }
            else { t.p.play(vec![l48(&t, 0), t.file(2, "l44_4.flac")], 0.0); t.until(1, 2.0); t.p.skip(); }
            let c = t.end(30);
            let (at, rate) = *c.opens.last().unwrap();
            let r = analyse::runs(&c.data[at * 2..], rate, 16, &[1.0]);
            let (a, z): (u64, u64) = (CUT48[..4].iter().map(|c| c * 44100 / 48000).sum(), CUT48.iter().map(|c| c * 44100 / 48000).sum());
            // Counted back from the end, so that a fade in still shows a lost frame
            let first = c.data[at * 2..].as_chunks::<2>().0.iter().position(|f| f[1] != 0.0).unwrap_or(0) as i64;
            let last = r.iter().rev().find_map(|r| if let Kind::Source { from, .. } = r.kind { Some((r.at as i64, from as i64, from + r.len as u64)) } else { None }).unwrap_or((0, 0, 0));
            let lost = (last.1 - a as i64) - (last.0 - first);
            t.must(rate == 44100 && last.2 == z && lost.abs() < 3, format!("device opened {:?}; {lost} frames lost at the start; ends {} of {z}; {}", c.opens, last.2, analyse::text(&r)));
        }
        "stall_skip" => {
            t.p.play(vec![t.http(1, "stall=600000:60000", "l48_0.flac"), l48(&t, 3)], 0.0);
            // The stall rule, at 2 s here instead of 10
            let mut since = None;
            while since.is_none() && t0.elapsed().as_secs() < 25 {
                if let Some((at, Event::Buffering(true))) = t.p.events().into_iter().rev().find(|e| matches!(e.1, Event::Buffering(_))) && at.elapsed().as_secs_f64() > 2.0 { since = Some(at); }
                t.wait(0.01);
            }
            t.must(since.is_some(), "stall noticed");
            let at = Instant::now();
            t.p.skip();
            let took = at.elapsed().as_secs_f64();
            let heard = t.until(4, 0.5);
            let c = t.cap.lock().unwrap().clone();
            let r = analyse::runs(&c.data, 48000, 16, &[1.0]);
            t.must(heard, format!("skip() took {took:.2} s; {}", analyse::text(&r)));
            if let (Some(since), Some(x)) = (since, r.iter().rev().find(|x| x.at > 4800 && x.kind == Kind::Silence && x.len > 9600)) && let Some(q) = c.heard_at(x.at) { t.say(format!("reported {:+.0} ms from when sound stopped", ms(since, q))); }
            let e = t.events(t0); t.say(e);
        }
        "missing" => {
            t.p.play(vec![l48(&t, 1), t.http(9, "404", "x.flac"), l48(&t, 2), l48(&t, 4)], 0.0);
            let c = t.end(15);
            t.exact(&c, 16, &[(s[1], s[3]), (s[4], s[5])], false);
            let e = t.events(t0); t.say(e);
        }
        "mixed" => {
            t.p.play((0..6).map(|i| t.file(i + 1, &format!("mix_{i}.flac"))).collect(), 0.0);
            let c = t.end(40);
            let mut at = 0;
            let mut sil = vec![];
            for f in c.data.as_chunks::<2>().0.chunk_by(|a, b| (a[0] == 0.0) == (b[0] == 0.0)) { if f[0][0] == 0.0 && f.len() > 40 && at > 48000 { sil.push((at, f.len())); } at += f.len(); }
            t.say(format!("device opened (frame, rate) {:?}; silences (frame, length) {sil:?}", c.opens));
            if c.opens.len() == 1 { t.tones(&c, &[4.0, 8.0, 12.0], 24.0, 0.2); } else { t.must(false, "device reopened between songs"); }
        }
        // The device only does 48 kHz: 44.1 kHz songs must still join without a mark.
        "join44on48" => { t.p.play((0..3).map(|i| t.file(i + 1, &format!("t_{i}.flac"))).collect(), 0.0); let c = t.end(30); t.tones(&c, &[5.0, 7.5], 12.5, 0.01); }
        "mp3" | "mp3_lame" | "opus" | "m4a" | "ogg" => { t.p.play((0..3).map(|i| t.file(i + 1, &if name == "mp3_lame" { format!("lame_{i}.mp3") } else { format!("t_{i}.{name}") })).collect(), 0.0); let c = t.end(30); t.tones(&c, &[5.0, 7.5], 12.5, 0.1); }
        "mp3_seek" => {
            t.p.play((0..3).map(|i| t.file(i + 1, &format!("t_{i}.mp3"))).collect(), 0.0);
            t.until(1, 1.0); t.p.seek(4.0);
            let c = t.end(30);
            // Lined up from the end of the last song
            let last = c.data.as_chunks::<2>().0.iter().rposition(|f| f[0].abs() > 1e-4).unwrap() as f64 + 1.0;
            let at = |x: f64| analyse::shift(&c.data, 44100, (last - (12.5 - x) * 44100.0) as usize, 2205, x, 6000);
            let (a, b, d) = (at(4.8), at(5.1), at(7.7));
            t.must((b.0 - a.0).abs() <= 1 && (d.0 - b.0).abs() <= 1 && a.1 < 0.05, format!("after seeking to 1 s before a join: {:+} and {:+} frames at the two joins (rms {:.4}/{:.4}/{:.4})", a.0 - b.0, b.0 - d.0, a.1, b.1, d.1));
        }
        "skip" | "skip_http" => {
            let h = name == "skip_http";
            t.p.play([0u32, 3, 4].iter().map(|i| if h { t.http(*i + 1, "ok", &format!("l48_{i}.flac")) } else { l48(&t, *i as usize) }).collect(), 0.0);
            t.until(1, 3.0);
            let at = Instant::now(); t.p.skip();
            t.until(4, 1.0);
            let c = t.cap.lock().unwrap().clone();
            t.faded(&c, &[(0, fr(3.2)), (s[3], s[3] + fr(1.0))]);
            let r = analyse::runs(&c.data, 48000, 16, &[1.0]);
            if let Some((a, n)) = r.iter().find_map(|r| if let Kind::Source { from, .. } = r.kind && from >= s[3] && r.len > 400 { Some((r.at, from)) } else { None }) && let Some(w) = c.heard_at(a - (n - s[3]) as usize) {
                let st = a - (n - s[3]) as usize;
                // How loud the old song still was just before it was replaced
                let b = base_of(&c);
                let v = (st - 40..st - 2).filter_map(|i| { let f = frame((i as i64 - b) as u64, 48000, 16); (f[1].abs() > 0.1).then(|| c.data[2 * i + 1] / f[1]) }).fold(0.0, f32::max);
                t.say(format!("next song starts {:.0} ms after the press; the old one was at volume {v:.2} just before", ms(w, at)));
            }
        }
        "gain" => {
            let (a, b) = (0.5f32, 0.8f32);
            t.p.play(vec![Song { gain: a, ..l48(&t, 0) }, Song { gain: b, ..l48(&t, 1) }, l48(&t, 2)], len0 - 3.0);
            let c = t.end(30);
            let r = analyse::runs(&c.data, 48000, 16, &[1.0, a, b]);
            let o = analyse::off_by(&r, &[(fr(len0 - 3.0), s[3])], false); t.near |= o.is_some_and(|o| o > 0); t.must(o.is_some(), analyse::text(&r));
            let at: Vec<u64> = analyse::trimmed(&r).iter().skip(1).filter_map(|r| if let Kind::Source { from, .. } = r.kind { Some(from) } else { None }).collect();
            t.must(at.len() == 2 && at[0].abs_diff(s[1]) < 2 && at[1].abs_diff(s[2]) < 2, format!("volume changes at {at:?}, joins at {:?}", [s[1], s[2]]));
        }
        "heard" => {
            t.p.play((0..4).map(|i| l48(&t, i)).collect(), len0 - 5.0);
            let mut seen = vec![];
            for _ in 0..500 { t.wait(0.02); let a = Instant::now(); if let Some(h) = t.p.heard() { seen.push((a, h)); } }
            let c = t.cap.lock().unwrap().clone();
            let base = base_of(&c);
            // Position said against what the card was playing at that moment
            let mut err: Vec<f64> = seen.iter().filter_map(|(a, h)| { let n = c.frame_at(*a) as i64 - base; let said = s[h.0 as usize - 1] as f64 + h.1 * 48000.0; (n > fr(len0 - 4.5) as i64).then(|| (said - n as f64) / 48.0) }).collect();
            err.sort_by(f64::total_cmp);
            let (m, lo, hi) = (err[err.len() / 2], err[err.len() / 50], err[err.len() - 1 - err.len() / 50]);
            t.must(lo > -40.0 && hi < 40.0, format!("position error median {m:+.0} ms, 2nd-98th percentile {lo:+.0}..{hi:+.0}, worst {:+.0}..{:+.0}", err[0], err[err.len() - 1]));
            for i in [2u32, 3, 4] {
                let j = c.heard_at((s[i as usize - 1] as i64 + base) as usize).unwrap();
                match t.p.events().iter().find(|e| e.1 == Event::Heard(i)) { Some(e) => { let d = ms(e.0, j); t.must(d.abs() < 60.0, format!("song {i} announced {d:+.0} ms from its first sound")) }, None => t.must(false, format!("song {i} never announced")) }
            }
        }
        "offset" => {
            t.p.play(vec![Song { length: Some(20.0), ..t.http(1, "mp3", "long.flac") }, t.file(2, "after.flac")], 0.0);
            t.until(1, 2.0);
            let at = Instant::now(); t.p.seek(15.0);
            t.wait(0.3); t.until(1, 16.0);
            let (h, now) = (t.p.heard().unwrap(), Instant::now());
            t.wait(0.5);
            let c = t.cap.lock().unwrap().clone();
            let (d, e) = analyse::shift(&c.data, c.rate(), c.frame_at(now), 4410, h.1, 4410);
            t.must(e < 0.05 && d.abs() < 2000, format!("at {:.2} s the position is out by {:+.0} ms (rms {e:.4})", h.1, -d as f64 / 44.1));
            let c = t.end(20);
            let fs = c.data.as_chunks::<2>().0;
            let after = c.frame_at(at);
            let sil = fs[after..].iter().position(|f| f[0].abs() < 1e-5 && f[1].abs() < 1e-5).unwrap_or(0) + after;
            let back = fs[sil..].iter().position(|f| f[0].abs() > 1e-3).unwrap_or(0) + sil;
            if let Some(b) = c.heard_at(back) { t.say(format!("new sound {:.0} ms after asking", ms(b, at))); }
            let join = fs.iter().rposition(|f| f[0].abs() > 1e-4).unwrap() + 1 - 4 * 44100;
            let a = analyse::shift(&c.data, 44100, join - 6615, 2205, 20.0 - 0.15, 6000); let b = analyse::shift(&c.data, 44100, join + 2205, 2205, 20.05, 6000);
            t.must((b.0 - a.0).abs() <= 1, format!("join after it: {:+} frames (rms {:.4}/{:.4})", a.0 - b.0, a.1, b.1));
            let l: Vec<_> = t.log.lock().unwrap().iter().map(|l| l.1.clone()).collect(); t.say(format!("{l:?}"));
        }
        // The output goes away mid-song and comes back. `_other`: another output exists for the sound to move to.
        "unplug" | "unplug_other" => {
            if t.card.is_none() { return ("n/a", vec![]) }
            let other = (name == "unplug_other").then(|| pwcard::Card::new(&format!("other_{}", std::process::id())));
            t.p.play(vec![l48(&t, 0), l48(&t, 1), l48(&t, 2)], 0.0);
            t.until(1, 2.0);
            let dev = |t: &T| if t.sink.has_property("current-device") { t.sink.property::<Option<String>>("current-device") } else { None };
            let mut said = vec![(0.0, format!("{:?}", dev(&t)))];
            let at = Instant::now();
            t.card.as_mut().unwrap().unplug();
            let bus = t.own.as_ref().map(|o| o.output().bus().unwrap());
            let (mut pos, mut back) = (vec![], false);
            while at.elapsed().as_secs_f64() < 6.0 {
                t.wait(0.02);
                let x = at.elapsed().as_secs_f64();
                let d = format!("{:?}", dev(&t));
                if said.last().unwrap().1 != d { said.push((x, d)); }
                if let Some(m) = bus.as_ref().and_then(|b| b.pop_filtered(&[gst::MessageType::Error, gst::MessageType::Warning])) { said.push((x, format!("{:?}", m.view()).chars().take(200).collect())); }
                if pos.len() < (x * 2.0) as usize { pos.push(t.p.heard().map(|h| (h.1 * 100.0).round() / 100.0)); }
                if !back && x > 3.0 { back = true; let c = t.card.take().unwrap(); let n = c.name.clone(); t.card = Some(pwcard::Card::with(&n, c.cap.clone())); }
            }
            for (x, d) in said { t.say(format!("{:.0} ms: {d}", x * 1e3)); }
            t.say(format!("position every half second {pos:?}; plugged back in at 3 s"));
            let c = t.cap.lock().unwrap().clone();
            let r = analyse::runs(&c.data, 48000, 16, &[1.0]); t.say(format!("on this output: {}", analyse::text(&r)));
            if let Some(o) = other { let c = o.cap.lock().unwrap().clone(); let r = analyse::runs(&c.data, 48000, 16, &[1.0]); t.say(format!("on the other: {}", analyse::text(&r))); }
        }
        "nap" => {
            let Some(o) = t.own.clone() else { return ("n/a", vec![]) };
            t.p.play((0..3).map(|i| l48(&t, i)).collect(), len0 - 3.0);
            t.until(1, len0 - 2.0); o.nap(500);
            let c = t.end(30);
            t.exact(&c, 16, &[(fr(len0 - 3.0), s[3])], true);
        }
        "tap" => {
            t.p.play((0..3).map(|i| l48(&t, i)).collect(), len0 - 5.0);
            t.until(1, len0 - 4.0);
            let (mut a, mut b, mut seen) = (vec![], vec![], vec![]);
            for _ in 0..200 {
                t.wait(0.02);
                let x = t.p.ahead(); a.push(x.0); b.push(x.1);
                if let Some(o) = &t.own { let now = Instant::now(); if let Some((_, d, _)) = o.audible(800) && let [.., l, r] = d[..] { seen.push((now, decode((l * 32768.0).round() as i16, (r * 32768.0).round() as i16))); } }
            }
            let mm = |v: &mut Vec<f64>| { v.sort_by(f64::total_cmp); format!("{:.0} ms (from {:.0} to {:.0})", v[v.len() / 2] * 1e3, v[0] * 1e3, v[v.len() - 1] * 1e3) };
            let (x, y) = (mm(&mut a), mm(&mut b));
            t.say(format!("written ahead of the ear {x}; decoded ahead {y}"));
            if t.own.is_some() {
                let c = t.cap.lock().unwrap().clone();
                let base = base_of(&c);
                t.say(format!("{} looks", seen.len()));
                let mut e: Vec<f64> = seen.iter().map(|(at, n)| (*n as f64 - (c.frame_at(*at) as i64 - base) as f64) / 48.0).collect();
                e.sort_by(f64::total_cmp);
                t.must(e[0] > -40.0 && e[e.len() - 1] < 40.0, format!("the tap's newest frame against the ear: median {:+.0} ms, {:+.0}..{:+.0}", e[e.len() / 2], e[0], e[e.len() - 1]));
            }
        }
        _ => t.must(false, "no such case"),
    }
    t.p.stop();
    (if !t.ok { "FAIL" } else if t.near { "near" } else { "ok" }, t.note)
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let dir = PathBuf::from(std::env::var("AUDIO_FILES").unwrap_or("target/files".into()));
    std::fs::create_dir_all(&dir).unwrap();
    files(&dir);
    if a.len() == 2 && a[0] != "all" {
        gst::init().unwrap();
        let (ok, note) = case(&a[0], &a[1]);
        println!("{}\t{}\t{}\t{}", a[0], a[1], ok, note.join(" | "));
        std::process::exit((ok == "FAIL") as i32);
    }
    let part = a.get(1).cloned().unwrap_or_default();
    let jobs: Vec<(&str, &str)> = CASES.iter().filter(|c| c.contains(&part)).flat_map(|c| DESIGNS.iter().map(move |d| (*d, *c))).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let me = std::env::current_exe().unwrap();
    std::thread::scope(|s| for _ in 0..4 { s.spawn(|| while let Some((d, c)) = jobs.get(next.fetch_add(1, std::sync::atomic::Ordering::SeqCst)) {
        let o = Command::new("timeout").arg("100").arg(&me).args([d, c]).stdin(Stdio::null()).output().unwrap();
        let line = String::from_utf8_lossy(&o.stdout).trim().to_string();
        let err: Vec<String> = String::from_utf8_lossy(&o.stderr).lines().filter(|l| l.starts_with("  ") || l.contains("panicked")).take(4).map(|l| l.trim().into()).collect();
        println!("{}{}", if line.is_empty() { format!("{d}\t{c}\tCRASH\t{:?}", o.status.code()) } else { line }, if err.is_empty() { String::new() } else { format!(" | stderr: {}", err.join("; ")) });
    }); });
}
