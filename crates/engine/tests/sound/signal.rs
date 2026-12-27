//! The made-up signal: every 16-bit stereo frame says which frame it is, so a capture can be read back exactly.
//! Right: frame number mod 65536, scrambled. Left: a sweep whose low 6 bits are the frame number's next 6 bits.
//! For lossy and resampled files, `tone(t)` is a pair of sweeps known at any time, so a time shift can be measured.
use std::{io::Write, path::Path, process::Command};

pub const WRAP: u64 = 1 << 22;

pub fn tone(t: f64) -> f64 {
    let tau = std::f64::consts::TAU;
    let a = tau * (200.0 * t + (4800.0 / 90.0) * t * t / 2.0);
    let b = tau * (3000.0 * t - (2300.0 / 90.0) * t * t / 2.0);
    0.35 * a.sin() + 0.35 * b.sin()
}
pub fn right(n: u64) -> i16 {
    (((n as u16).wrapping_mul(0x9E3B)) ^ 0x5A5A) as i16
}
pub fn left(n: u64, rate: u32) -> i16 {
    let s = (tone(n as f64 / rate as f64) * 32767.0) as i16;
    (s & !0x3F) | ((n >> 16) & 0x3F) as i16
}
/// Reads a frame's number back out of a 16-bit frame.
pub fn decode(l: i16, r: i16) -> u64 {
    // 0x9E3B's inverse mod 2^16, by Newton's method.
    let mut inv = 0x9E3Bu16;
    for _ in 0..4 {
        inv = inv.wrapping_mul(2u16.wrapping_sub(0x9E3Bu16.wrapping_mul(inv)));
    }
    let low = ((r as u16) ^ 0x5A5A).wrapping_mul(inv) as u64;
    (((l & 0x3F) as u64) << 16) | low
}
/// The exact frame at 16 or 24 bits, as floats the way GStreamer converts them.
pub fn frame(n: u64, rate: u32, bits: u32) -> [f32; 2] {
    let (l, r) = (left(n, rate), right(n));
    if bits == 24 {
        let low = (right(n + 77) as u8) as i32;
        [(((l as i32) << 8) | low) as f32 / 8388608.0, (((r as i32) << 8) | low) as f32 / 8388608.0]
    } else {
        [l as f32 / 32768.0, r as f32 / 32768.0]
    }
}

pub fn wav(path: &Path, rate: u32, ch: u16, bits: u16, frames: u64, mut f: impl FnMut(u64, u16) -> f64) {
    let bytes = (bits / 8) as u32 * ch as u32;
    let len = frames as u32 * bytes;
    let mut o = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    o.write_all(b"RIFF").unwrap();
    o.write_all(&(36 + len).to_le_bytes()).unwrap();
    o.write_all(b"WAVEfmt ").unwrap();
    o.write_all(&16u32.to_le_bytes()).unwrap();
    o.write_all(&1u16.to_le_bytes()).unwrap();
    o.write_all(&ch.to_le_bytes()).unwrap();
    o.write_all(&rate.to_le_bytes()).unwrap();
    o.write_all(&(rate * bytes).to_le_bytes()).unwrap();
    o.write_all(&(bytes as u16).to_le_bytes()).unwrap();
    o.write_all(&bits.to_le_bytes()).unwrap();
    o.write_all(b"data").unwrap();
    o.write_all(&len.to_le_bytes()).unwrap();
    for n in 0..frames {
        for c in 0..ch {
            let v = (f(n, c) * (1u32 << (bits - 1)) as f64).round() as i32;
            o.write_all(&v.to_le_bytes()[..(bits / 8) as usize]).unwrap();
        }
    }
}
fn run(c: &mut Command) {
    let o = c.output().unwrap();
    assert!(o.status.success(), "{:?}: {}", c, String::from_utf8_lossy(&o.stderr));
}

/// Has `make` write `file` unless it's there. It gets its name only once it's whole, as another run may be making or
/// playing the same one, and what's there is kept for good.
pub fn once(dir: &Path, file: &str, make: impl FnOnce(&Path)) {
    let out = dir.join(file);
    if !out.exists() {
        let ours = tempfile::tempdir_in(dir).unwrap();
        let part = ours.path().join(file);
        make(&part);
        std::fs::rename(part, out).unwrap();
    }
}

/// Song lengths in frames at 48 kHz, awkward on purpose. The third is under a second.
pub const SHORT48: [u64; 5] = [3 * 48000 + 137, 48000 + 1001, 33_613, 2 * 48000 + 55, 48000];

/// The exact signal cut into FLACs: `<name>_<i>.flac`. Returns each song's first frame.
pub fn exact(dir: &Path, name: &str, rate: u32, bits: u32, cuts: &[u64]) -> Vec<u64> {
    let (mut at, mut starts) = (0u64, vec![]);
    for (i, c) in cuts.iter().enumerate() {
        let n = c * rate as u64 / 48000;
        starts.push(at);
        once(dir, &format!("{name}_{i}.flac"), |out| {
            let w = out.with_extension("wav");
            wav(&w, rate, 2, bits as u16, n, |k, c| frame(at + k, rate, bits)[c as usize] as f64);
            run(Command::new("flac").args(["-s", "-f", "-5", "-o"]).arg(out).arg(&w));
        });
        at += n;
    }
    starts.push(at);
    starts
}
/// The tone from `from` seconds for `secs`, encoded by ffmpeg with `args`.
pub fn toned(dir: &Path, file: &str, rate: u32, ch: u16, from: f64, secs: f64, args: &[&str]) {
    once(dir, file, |out| {
        let w = out.with_extension("wav");
        wav(&w, rate, ch, 24, (secs * rate as f64).round() as u64, |k, c| {
            if c < 2 { tone(from + k as f64 / rate as f64) } else { 0.0 }
        });
        run(Command::new("ffmpeg").args(["-v", "error", "-y", "-i"]).arg(&w).args(args).arg(out));
    });
}
