//! A cover made as small as Android makes it before its colours are read. The rules in `art` were tuned on these pixels,
//! and a different filter moves a cover near a limit to the other side of it.
//!
//! Android decodes the 900 px cover straight to a quarter (or whatever whole step fits), scales that to 224 px, and that
//! to 112 px, both bilinear. How the quarter is made depends on the format, so say which it was ([`Format::of`]).

/// The longer side of the fine sample; the other is half as wide.
const FINE: usize = 224;
pub const SAMPLE_WIDTH: usize = 112;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// Skipped through by averaging blocks of 2, 4 or 8, and picking pixels for the rest of the step.
    Jpeg,
    /// Averaged straight to the size wanted.
    Webp,
    /// PNG and anything else: every so-manieth pixel, with nothing blended.
    Other,
}

impl Format {
    /// From a file's first bytes.
    pub fn of(file: &[u8]) -> Self {
        match file {
            [0xFF, 0xD8, 0xFF, ..] => Self::Jpeg,
            [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Self::Webp,
            _ => Self::Other,
        }
    }
}

/// ARGB samples, ready for `extract`.
pub struct Sample {
    pub small: Vec<u32>,
    pub fine: Vec<u32>,
}

/// `rgba` is a whole picture, 8 bits each and not premultiplied, with no padding between rows. None if it isn't
/// `width` x `height`.
pub fn sample(rgba: &[u8], width: usize, height: usize, format: Format) -> Option<Sample> {
    if width == 0 || height == 0 || rgba.len() != width.checked_mul(height)?.checked_mul(4)? {
        return None;
    }
    let full = Picture { rgba, width, height };
    let scale = (FINE as f64 / width as f64).min(FINE as f64 / height as f64);
    let size = |side: usize| ((side as f64 * scale).round() as usize).max(1);
    let (w, h) = (size(width), size(height));
    let fine = if format == Format::Webp && scale < 1.0 {
        full.averaged(w, h)
    } else {
        let step = (width / w).min(height / h).max(1);
        // The whole-number part a JPEG decoder does by itself.
        let blocks = if format == Format::Jpeg {
            [8, 4, 2].into_iter().find(|b| step.is_multiple_of(*b)).unwrap_or(1)
        } else {
            1
        };
        full.stepped(blocks, step / blocks).scaled(w, h)
    };
    let small = fine.scaled(SAMPLE_WIDTH, (SAMPLE_WIDTH * h / w).max(1));
    Some(Sample { small: small.argb(), fine: fine.argb() })
}

struct Picture<'a> {
    rgba: &'a [u8],
    width: usize,
    height: usize,
}

/// Premultiplied, as Android's bitmaps are.
struct Bitmap {
    px: Vec<[u8; 4]>,
    width: usize,
    height: usize,
}

fn round(v: f32) -> u8 {
    (v + 0.5) as u8
}

impl Picture<'_> {
    fn at(&self, x: usize, y: usize) -> [f32; 4] {
        let i = (y * self.width + x) * 4;
        let a = f32::from(self.rgba[i + 3]);
        let c = |n: usize| f32::from(self.rgba[i + n]) * a / 255.0;
        [c(0), c(1), c(2), a]
    }

    /// Blocks of `block` pixels averaged, then one in every `step` of those.
    fn stepped(&self, block: usize, step: usize) -> Bitmap {
        let (bw, bh) = (self.width.div_ceil(block), self.height.div_ceil(block));
        let (width, height) = ((bw / step).max(1), (bh / step).max(1));
        let mut px = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                let (x0, y0) = ((x * step + step / 2) * block, (y * step + step / 2) * block);
                let mut sum = [0.0; 4];
                let mut n = 0.0;
                for sy in y0..(y0 + block).min(self.height) {
                    for sx in x0..(x0 + block).min(self.width) {
                        let p = self.at(sx, sy);
                        (0..4).for_each(|i| sum[i] += p[i]);
                        n += 1.0;
                    }
                }
                px.push(sum.map(|v| round(v / n)));
            }
        }
        Bitmap { px, width, height }
    }

    /// Each pixel the average of all it covers, part pixels included.
    fn averaged(&self, width: usize, height: usize) -> Bitmap {
        let spans = |from: usize, to: usize| -> Vec<Vec<(usize, f32)>> {
            let ratio = from as f64 / to as f64;
            (0..to)
                .map(|i| {
                    let (a, b) = (i as f64 * ratio, ((i + 1) as f64 * ratio).min(from as f64));
                    let whole = a as usize..(b.ceil() as usize).min(from);
                    whole.map(|s| (s, ((b.min(s as f64 + 1.0) - a.max(s as f64)) / (b - a)) as f32)).collect()
                })
                .collect()
        };
        let (xs, ys) = (spans(self.width, width), spans(self.height, height));
        let mut px = Vec::with_capacity(width * height);
        for ys in &ys {
            for xs in &xs {
                let mut sum = [0.0; 4];
                for (sy, wy) in ys {
                    for (sx, wx) in xs {
                        let p = self.at(*sx, *sy);
                        (0..4).for_each(|i| sum[i] += p[i] * wx * wy);
                    }
                }
                px.push(sum.map(round));
            }
        }
        Bitmap { px, width, height }
    }
}

impl Bitmap {
    /// Bilinear between the four nearest pixels, however far apart they are, as Skia does without mipmaps.
    fn scaled(&self, width: usize, height: usize) -> Self {
        let places = |from: usize, to: usize| -> Vec<(usize, usize, f32)> {
            (0..to)
                .map(|i| {
                    let at = (i as f32 + 0.5) * from as f32 / to as f32 - 0.5;
                    let low = at.floor();
                    let clamp = |v: f32| (v.max(0.0) as usize).min(from - 1);
                    (clamp(low), clamp(low + 1.0), at - low)
                })
                .collect()
        };
        let (xs, ys) = (places(self.width, width), places(self.height, height));
        let mut px = Vec::with_capacity(width * height);
        for (y0, y1, fy) in &ys {
            for (x0, x1, fx) in &xs {
                let at = |x: &usize, y: &usize, i: usize| f32::from(self.px[y * self.width + x][i]);
                px.push([0, 1, 2, 3].map(|i| {
                    let top = at(x0, y0, i) * (1.0 - fx) + at(x1, y0, i) * fx;
                    let bottom = at(x0, y1, i) * (1.0 - fx) + at(x1, y1, i) * fx;
                    round(top * (1.0 - fy) + bottom * fy)
                }));
            }
        }
        Self { px, width, height }
    }

    fn argb(&self) -> Vec<u32> {
        self.px
            .iter()
            .map(|[r, g, b, a]| {
                let c = |v: &u8| if *a == 0 { 0 } else { round((f32::from(*v) * 255.0 / f32::from(*a)).min(255.0)) };
                u32::from_be_bytes([*a, c(r), c(g), c(b)])
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 4]) -> Vec<u8> {
        (0..w * h).flat_map(|i| f(i % w, i / w)).collect()
    }

    #[test]
    fn sizes_are_androids() {
        for (w, h, fine, small) in [
            (900, 900, 224 * 224, 112 * 112),
            (900, 600, 224 * 149, 112 * 74),
            (600, 900, 149 * 224, 112 * 168),
            (90, 90, 224 * 224, 112 * 112),
            (1, 1, 224 * 224, 112 * 112),
            (3000, 1, 224, 112),
        ] {
            for format in [Format::Jpeg, Format::Webp, Format::Other] {
                let s = sample(&picture(w, h, |_, _| [10, 200, 30, 255]), w, h, format).unwrap();
                assert_eq!((s.fine.len(), s.small.len()), (fine, small), "{w}x{h} {format:?}");
                assert!(s.fine.iter().chain(&s.small).all(|p| *p == 0xFF0A_C81E), "{w}x{h} {format:?}");
            }
        }
        assert!(sample(&[0; 12], 2, 2, Format::Jpeg).is_none());
        assert!(sample(&[], 0, 0, Format::Jpeg).is_none());
    }

    #[test]
    fn a_jpeg_is_averaged_and_a_png_picked() {
        // Every fourth column white, from the third: the one a step of 4 lands on.
        let stripes = picture(900, 900, |x, _| if x % 4 == 2 { [255; 4] } else { [0, 0, 0, 255] });
        let middle = |f| sample(&stripes, 900, 900, f).unwrap().small[112 * 56 + 56];
        assert_eq!(middle(Format::Other), 0xFFFF_FFFF);
        assert_eq!(middle(Format::Jpeg), 0xFF40_4040);
        assert_eq!(middle(Format::Webp) >> 24, 0xFF);
        assert!((0x38..0x48).contains(&(middle(Format::Webp) & 0xFF)));
    }

    #[test]
    fn see_through_pixels_keep_their_colour() {
        let half = picture(900, 900, |x, _| if x < 450 { [255, 0, 0, 0] } else { [255, 0, 0, 200] });
        let s = sample(&half, 900, 900, Format::Other).unwrap();
        assert_eq!(s.small[0], 0);
        assert_eq!(s.small[111], 0xC8FF_0000);
    }

    #[test]
    fn formats_by_their_first_bytes() {
        assert_eq!(Format::of(&[0xFF, 0xD8, 0xFF, 0xE0]), Format::Jpeg);
        assert_eq!(Format::of(b"RIFF\0\0\0\0WEBPVP8 "), Format::Webp);
        assert_eq!(Format::of(b"\x89PNG\r\n"), Format::Other);
        assert_eq!(Format::of(b""), Format::Other);
    }
}
