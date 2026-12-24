//! Against what Android's own code said (`vectors/palette`, recorded by `generator/run.sh` there).

use super::art::{ArtColours, art_scheme, extract, monochrome_scheme};
use super::choice::Choice;
use super::colour::{Argb, RED_FLOOR, argb_to_lch, lowest_red_over, max_chroma, tone_contrast, vivid_tone};
use super::scheme::{Scheme, Seed};
use super::{FADE_STEPS, fade_step};

const PALETTE: &str = include_str!("../../../../vectors/palette/palette.txt");
const PICTURES: &str = include_str!("../../../../vectors/palette/pictures.txt");
/// A longer list from `generator/run.sh ANDROID pictures 1 20000`, to run instead.
const MORE: &str = "SEIDR_PICTURES";

fn lines(kind: &str) -> impl Iterator<Item = Vec<&str>> {
    let of_kind = PALETTE.lines().map(|l| l.split(' ').collect::<Vec<_>>()).filter(move |l| l[0] == kind);
    of_kind.map(|l| l[1..].to_vec())
}
fn colour(hex: &str) -> Argb {
    Argb(u32::from_str_radix(hex, 16).unwrap())
}
fn number(bits: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(bits, 16).unwrap())
}
fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}
fn roles(s: &Scheme) -> Vec<Argb> {
    s.roles().into_iter().map(|(_, c)| c).collect()
}
fn colours(hex: &[&str]) -> Vec<Argb> {
    hex.iter().map(|h| colour(h)).collect()
}

#[test]
fn the_choices_are_androids_to_the_bit() {
    let recorded: Vec<_> = lines("choice").collect();
    let ours: Vec<_> = Choice::ALL.into_iter().filter(|c| c.hue().is_some()).collect();
    assert_eq!(recorded.len(), ours.len());
    for (line, choice) in recorded.iter().zip(ours) {
        let hue = choice.hue().unwrap();
        assert_eq!((line[0], line[1].parse::<f64>().unwrap()), (choice.key(), hue));
        let scheme = Scheme::dark(Seed { lowest_red: RED_FLOOR, ..Seed::new(hue) });
        assert_eq!(roles(&scheme), colours(&line[2..]), "{}", line[0]);
    }
    let grey = lines("grey").next().unwrap();
    assert_eq!(monochrome_scheme().wash, colour(grey[0]));
    assert_eq!(roles(&monochrome_scheme().scheme), colours(&grey[1..]));
}

#[test]
fn the_maths_is_androids() {
    for l in lines("tone") {
        let hue = l[0].parse::<f64>().unwrap() - 180.0;
        assert_eq!(
            (vivid_tone(hue, 65), vivid_tone(hue, RED_FLOOR)),
            (l[1].parse().unwrap(), l[2].parse().unwrap()),
            "hue {hue}"
        );
        assert!(close(max_chroma(65.0, hue), number(l[3])), "hue {hue}");
    }
    for l in lines("red") {
        let under = l[0].parse::<f64>().unwrap();
        assert_eq!(lowest_red_over(under), l[1].parse::<i32>().unwrap(), "over {under}");
        assert!(close(tone_contrast(65.0, under), number(l[2])), "over {under}");
    }
    for l in lines("lch") {
        let (tone, hue) = (l[0].parse().unwrap(), l[1].parse().unwrap());
        for (chroma, hex) in [3.0, 30.0, 90.0, 140.0].into_iter().zip(&l[2..]) {
            assert_eq!(Argb::lch(tone, chroma, hue), colour(hex), "tone {tone} chroma {chroma} hue {hue}");
        }
    }
    for l in lines("argb") {
        let got = argb_to_lch(colour(l[0]).0);
        // A grey's hue is whatever the last bit of the sums makes it, and nothing uses it.
        let hue = close(got.h, number(l[3])) || got.c < 0.01;
        assert!(close(got.l, number(l[1])) && close(got.c, number(l[2])) && hue, "{}: {got:?}", l[0]);
    }
}

#[test]
fn fades_go_androids_way() {
    let mut furthest = 0;
    for l in lines("lerp") {
        for (t, hex) in [0.0, 1.0 / 12.0, 0.25, 0.5, 0.6, 11.0 / 12.0, 1.0].into_iter().zip(&l[2..]) {
            let (got, want) = (colour(l[0]).lerp(colour(l[1]), t), colour(hex));
            let off = got.channels().iter().zip(want.channels()).map(|(a, b)| a.abs_diff(b)).max().unwrap();
            assert!(off <= 1, "{} to {} at {t}: {got:?}, not {want:?}", l[0], l[1]);
            furthest = furthest.max(off);
        }
    }
    println!("furthest off: {furthest}");
    for l in lines("step") {
        let p = l[0].parse::<f32>().unwrap() / 50.0;
        assert_eq!(fade_step(p).to_bits(), u32::from_str_radix(l[1], 16).unwrap(), "at {p}");
    }
    let art = ArtColours {
        accent_hue: 38.0,
        accent_chroma: 70.0,
        wash_hue: 140.0,
        wash_chroma: 20.0,
        wash_tone: 20.0,
        splash: false,
    };
    let faded = Scheme::dark(Seed::new(268.0)).lerp(&art_scheme(&art).scheme, 5.0 / FADE_STEPS as f32);
    // Android leaves out the roles Now Playing doesn't show; here they all move.
    let skipped = [
        "inverse",
        "secondary",
        "on_secondary",
        "tertiary",
        "on_tertiary",
        "error",
        "on_error",
        "surface_tint",
        "surface_bright",
        "surface_dim",
        "surface_container_low",
    ];
    let line = lines("fade").next().unwrap();
    for ((name, got), want) in faded.roles().into_iter().zip(colours(&line)) {
        if skipped.iter().any(|s| name.starts_with(s)) && !name.ends_with("secondary_container") {
            continue;
        }
        let off = got.channels().iter().zip(want.channels()).map(|(a, b)| a.abs_diff(b)).max().unwrap();
        assert!(off <= 1, "{name}: {got:?}, not {want:?}");
    }
}

/// The generator's made-up picture (`Picture` in `Main.kt`): whole numbers only, so both make the same one.
struct Picture {
    state: i32,
    small: Vec<u32>,
    fine: Vec<u32>,
}

impl Picture {
    fn up_to(&mut self, n: i32) -> i32 {
        let s = &mut self.state;
        *s ^= *s << 13;
        *s ^= ((*s as u32) >> 17) as i32;
        *s ^= *s << 5;
        ((*s as u32) >> 1) as i32 % n
    }

    fn colour(&mut self) -> [i32; 3] {
        let base = self.up_to(256);
        let spread = [4, 40, 110, 256][self.up_to(4) as usize];
        [0; 3].map(|_| (base + self.up_to(spread) - spread / 2).clamp(0, 255))
    }

    fn new(seed: i32) -> Self {
        let mut p = Self { state: seed.wrapping_mul(-1640531527) | 1, small: vec![], fine: vec![] };
        let (a, b) = (p.colour(), p.colour());
        let ground = p.up_to(3);
        let mut fine: Vec<Option<[i32; 3]>> = (0..224 * 224)
            .map(|i| {
                let t = [0, i / 224, i % 224][ground as usize];
                Some([0, 1, 2].map(|c| (a[c] * (224 - t) + b[c] * t) / 224))
            })
            .collect();
        for _ in 0..p.up_to(7) {
            let c = p.colour();
            let (shape, x, y) = (p.up_to(4), p.up_to(224), p.up_to(224));
            let most = if p.up_to(2) == 0 { 20 } else { 120 };
            let r = 1 + p.up_to(most);
            for (i, px) in (0..).zip(&mut fine) {
                let (dx, dy) = (i % 224 - x, i / 224 - y);
                let hit = match shape {
                    0 => dx * dx + dy * dy <= r * r,
                    1 => dx >= 0 && dx < r && dy >= 0 && dy < r * 2,
                    2 => dy >= 0 && dy < r / 4 + 1,
                    _ => dx + dy >= 0 && dx + dy < r / 2,
                };
                if hit {
                    *px = Some(c);
                }
            }
        }
        let noise = p.up_to(4) * 8;
        if noise > 0 {
            for px in fine.iter_mut().flatten() {
                let n = p.up_to(noise) - noise / 2;
                *px = px.map(|v| (v + n).clamp(0, 255));
            }
        }
        if p.up_to(8) == 0 {
            let h = p.up_to(224) as usize;
            fine[..h * 224].fill(None);
        }
        p.fine = fine.iter().map(|px| px.map_or(0, |[r, g, b]| 0xFF00_0000 | (r << 16 | g << 8 | b) as u32)).collect();
        p.small = (0..112 * 112)
            .map(|i| {
                let at = i / 112 * 2 * 224 + i % 112 * 2;
                let four = [at, at + 1, at + 224, at + 225].map(|j| p.fine[j]);
                [24, 16, 8, 0].iter().map(|s| ((four.iter().map(|v| v >> s & 255).sum::<u32>() + 2) / 4) << s).sum()
            })
            .collect();
        p
    }
}

#[test]
fn pictures_give_androids_colours() {
    let (mut splashes, mut greys, mut same_bits) = (0, 0, 0);
    let more = std::env::var(MORE).map(|path| std::fs::read_to_string(path).unwrap());
    let all: Vec<_> = more.as_deref().unwrap_or(PICTURES).lines().collect();
    for line in &all {
        let l: Vec<_> = line.split(' ').collect();
        let p = Picture::new(l[0].parse().unwrap());
        let hash = p.small.iter().fold(1u32, |h, px| h.wrapping_mul(31).wrapping_add(*px));
        assert_eq!(format!("{hash:08x}"), l[1], "picture {} isn't the one Android saw", l[0]);
        let got = extract(&p.small, Some(&p.fine), 112);
        let Some(got) = got else {
            assert_eq!(l[2], "none", "picture {}", l[0]);
            greys += 1;
            continue;
        };
        assert_ne!(l[2], "none", "picture {}: {got:?}", l[0]);
        let ours = [got.accent_hue, got.accent_chroma, got.wash_hue, got.wash_chroma, got.wash_tone];
        let want: Vec<f64> = l[2..7].iter().map(|n| number(n)).collect();
        assert!(ours.iter().zip(&want).all(|(a, b)| close(*a, *b)), "picture {}: {ours:?}, not {want:?}", l[0]);
        assert_eq!(got.splash, l[7] == "splash", "picture {}", l[0]);
        let made = art_scheme(&got);
        assert_eq!((made.wash, made.scheme.primary), (colour(l[8]), colour(l[9])), "picture {}", l[0]);
        splashes += u32::from(got.splash);
        same_bits += u32::from(ours.iter().zip(&want).all(|(a, b)| a.to_bits() == b.to_bits()));
    }
    println!(
        "{} pictures: {greys} black and white, {splashes} splashes, {same_bits} the same to the last bit",
        all.len()
    );
    assert!(all.len() >= 600 && greys > 50 && splashes > 40);
}
