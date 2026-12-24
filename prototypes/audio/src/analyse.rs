//! Reads a capture back into runs of consecutive source frames.
use crate::signal::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind { Silence, Source { from: u64, gain: f32 }, Junk }
#[derive(Clone, Copy, Debug)]
pub struct Run { pub at: usize, pub len: usize, pub kind: Kind }

/// `gains`: every volume the frames may have been multiplied by.
pub fn runs(data: &[f32], rate: u32, bits: u32, gains: &[f32]) -> Vec<Run> {
    let mut out: Vec<Run> = vec![];
    let same = |i: usize, n: u64, g: f32| {
        let f = frame(n, rate, bits);
        (data[2 * i] - f[0] * g).abs() < 2e-7 && (data[2 * i + 1] - f[1] * g).abs() < 2e-7
    };
    let read = |i: usize| -> Option<(u64, f32)> {
        gains.iter().find_map(|&g| {
            let v = |x: f32| { let k = if bits == 24 { (x / g * 8388608.0).round() as i32 >> 8 } else { (x / g * 32768.0).round() as i32 }; k.clamp(-32768, 32767) as i16 };
            let n = decode(v(data[2 * i]), v(data[2 * i + 1]));
            same(i, n, g).then_some((n, g))
        })
    };
    for i in 0..data.len() / 2 {
        if let Some(r) = out.last_mut() {
            let more = match r.kind {
                Kind::Source { from, gain } => same(i, from + r.len as u64, gain),
                Kind::Silence => data[2 * i] == 0.0 && data[2 * i + 1] == 0.0,
                Kind::Junk => false,
            };
            if more { r.len += 1; continue }
        }
        let kind = if data[2 * i] == 0.0 && data[2 * i + 1] == 0.0 { Kind::Silence }
            else if let Some((from, gain)) = read(i) { Kind::Source { from, gain } } else { Kind::Junk };
        match out.last_mut() {
            Some(r) if r.kind == Kind::Junk && kind == Kind::Junk => r.len += 1,
            _ => out.push(Run { at: i, len: 1, kind }),
        }
    }
    out
}
pub fn text(runs: &[Run]) -> String {
    let mut s: Vec<String> = runs.iter().take(14).map(|r| match r.kind {
        Kind::Silence => format!("silence[{}]", r.len),
        Kind::Junk => format!("other[{}]@{}", r.len, r.at),
        Kind::Source { from, gain } => format!("{from}..{}{}", from + r.len as u64, if gain == 1.0 { String::new() } else { format!("x{gain:.3}") }),
    }).collect();
    if runs.len() > 14 { s.push(format!("+{} more", runs.len() - 14)); }
    s.join(" ")
}
/// Runs without the silence before the first sound and after the last.
pub fn trimmed(runs: &[Run]) -> &[Run] {
    let a = runs.iter().position(|r| r.kind != Kind::Silence).unwrap_or(runs.len());
    let b = runs.iter().rposition(|r| r.kind != Kind::Silence).map_or(a, |b| b + 1);
    &runs[a..b]
}
/// Whether the sound is exactly these stretches of source frames with nothing between them but (if allowed) silence.
pub fn is(runs: &[Run], want: &[(u64, u64)], silence: bool) -> bool { off_by(runs, want, silence) == Some(0) }
/// The most frames missing at any one place: None if it's not these stretches at all, or more than 2 are.
pub fn off_by(runs: &[Run], want: &[(u64, u64)], silence: bool) -> Option<u64> {
    let mut got = vec![];
    for r in trimmed(runs) { match r.kind {
        Kind::Source { from, .. } => got.push((from, from + r.len as u64)),
        Kind::Silence if silence => {}
        _ => return None,
    } }
    // Volume changes split a run without breaking it.
    let mut most = 0;
    let mut merge = |v: &[(u64, u64)]| { let mut o: Vec<(u64, u64)> = vec![]; for g in v { match o.last_mut() { Some(l) if (l.1..l.1 + 3).contains(&g.0) => { most = most.max(g.0 - l.1); l.1 = g.1 } _ => o.push(*g) } } o };
    let (got, want) = (merge(&got), merge(want));
    if got.len() != want.len() { return None }
    for (g, w) in got.iter().zip(&want) { most = most.max(g.0.abs_diff(w.0)).max(g.1.abs_diff(w.1)); }
    (most <= 2).then_some(most)
}

/// For tones: how late (in frames, signed) the sound around `at` is against `tone(t0 + (i - i0)/rate)`, and the error left.
pub fn shift(data: &[f32], rate: u32, at: usize, win: usize, expect: f64, span: i64) -> (i64, f64) {
    let r = rate as f64;
    let refs: Vec<f32> = (0..win as i64 + 2 * span).map(|k| tone(expect + (k - span) as f64 / r) as f32).collect();
    let mut best = (0, f64::MAX);
    for s in -span..=span {
        let o = (s + span) as usize;
        let mut e = 0.0f64;
        for i in 0..win { let d = data[2 * (at + i)] - refs[o + i]; e += (d * d) as f64; if e > best.1 { break } }
        if e < best.1 { best = (s, e) }
    }
    (best.0, (best.1 / win as f64).sqrt())
}
pub fn rms(data: &[f32], rate: u32, at: usize, win: usize, expect: f64) -> f64 {
    ((0..win).map(|i| (data[2 * (at + i)] as f64 - tone(expect + i as f64 / rate as f64)).powi(2)).sum::<f64>() / win as f64).sqrt()
}
/// Largest error against the tone, frame by frame, over a stretch.
pub fn worst(data: &[f32], rate: u32, at: usize, len: usize, expect: f64) -> (f32, usize) {
    let mut w = (0.0, at);
    for i in 0..len { let d = (data[2 * (at + i)] - tone(expect + i as f64 / rate as f64) as f32).abs(); if d > w.0 { w = (d, at + i) } }
    w
}
#[cfg(test)]
mod tests {
    use super::*;
    fn sound(n: impl Iterator<Item = u64>) -> Vec<f32> { n.flat_map(|n| frame(n, 48000, 16)).collect() }
    #[test] fn reads_every_frame_back() { for n in (0..WRAP).step_by(7) { assert_eq!(decode(left(n, 48000), right(n)), n); } }
    #[test] fn finds_faults() {
        assert!(is(&runs(&sound(0..5000), 48000, 16, &[1.0]), &[(0, 5000)], false));
        // lost, repeated, silent and altered samples
        assert!(!is(&runs(&sound((0..2000).chain(2001..5000)), 48000, 16, &[1.0]), &[(0, 5000)], false));
        assert!(!is(&runs(&sound((0..2000).chain(1999..5000)), 48000, 16, &[1.0]), &[(0, 5000)], false));
        let mut s = sound(0..5000); s.splice(4000..4000, [0.0, 0.0]);
        assert!(!is(&runs(&s, 48000, 16, &[1.0]), &[(0, 5000)], false));
        let mut s = sound(0..5000); s[4000] += 1.0 / 32768.0;
        assert!(!is(&runs(&s, 48000, 16, &[1.0]), &[(0, 5000)], false));
    }
    #[test] fn finds_a_shift() {
        let d: Vec<f32> = (0..9600).flat_map(|n| [tone(20.0 + (n + 13) as f64 / 48000.0) as f32; 2]).collect();
        assert_eq!(shift(&d, 48000, 0, 4800, 20.0, 2000).0, 13);
    }
}
