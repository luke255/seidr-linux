//! Where a chosen picture sits in the square it's cropped to.

/// `side` is the square's; the picture is drawn at `scale` (square units for each of its pixels) with its middle at `x`, `y`
/// from the square's.
///
/// Along each side, a picture bigger than the square always covers it, and a smaller one stays inside it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PictureFrame {
    pub width: u32,
    pub height: u32,
    pub side: f64,
    pub scale: f64,
    pub x: f64,
    pub y: f64,
}

/// How far in past filling a picture can be zoomed.
const MOST: f64 = 4.0;
/// Let go within this much of filling or fitting (as a ratio), it does so exactly.
const NEAR_SCALE: f64 = 0.06;
/// Let go within this much of the middle (of the side), it's centred.
const NEAR_MIDDLE: f64 = 0.04;

fn near(a: f64, b: f64) -> bool {
    (a / b - 1.0).abs() < NEAR_SCALE
}

impl PictureFrame {
    /// Filling the square, the usual crop for a cover.
    pub fn new(width: u32, height: u32, side: f64) -> PictureFrame {
        PictureFrame { width: width.max(1), height: height.max(1), side, scale: 1.0, x: 0.0, y: 0.0 }.fill()
    }

    fn fill_scale(&self) -> f64 {
        self.side / f64::from(self.width.min(self.height))
    }

    fn fit_scale(&self) -> f64 {
        self.side / f64::from(self.width.max(self.height))
    }

    /// Centred, covering the square, its long side cropped.
    pub fn fill(self) -> PictureFrame {
        PictureFrame { scale: self.fill_scale(), x: 0.0, y: 0.0, ..self }
    }

    /// Centred, all of it showing.
    pub fn fit(self) -> PictureFrame {
        PictureFrame { scale: self.fit_scale(), x: 0.0, y: 0.0, ..self }
    }

    pub fn is_fill(&self) -> bool {
        near(self.scale, self.fill_scale()) && self.x == 0.0 && self.y == 0.0
    }

    pub fn is_fit(&self) -> bool {
        near(self.scale, self.fit_scale()) && self.x == 0.0 && self.y == 0.0
    }

    /// Whether some of the square shows beside it.
    pub fn has_gap(&self) -> bool {
        f64::from(self.width.min(self.height)) * self.scale < self.side - 0.5
    }

    /// Zoomed about a point (from the middle), then moved, and kept in bounds.
    pub fn moved(self, (dx, dy): (f64, f64), zoom: f64, (px, py): (f64, f64)) -> PictureFrame {
        let scale = (self.scale * zoom).clamp(self.fit_scale(), self.fill_scale() * MOST);
        let k = scale / self.scale;
        PictureFrame { scale, x: (self.x - px) * k + px + dx, y: (self.y - py) * k + py + dy, ..self }.bounded()
    }

    fn bounded(self) -> PictureFrame {
        let scale = self.scale.clamp(self.fit_scale(), self.fill_scale() * MOST);
        let clamp = |c: f64, size: u32| {
            let room = (f64::from(size) * scale - self.side).abs() / 2.0;
            c.clamp(-room, room)
        };
        PictureFrame { scale, x: clamp(self.x, self.width), y: clamp(self.y, self.height), ..self }
    }

    /// Where it settles once it's let go of.
    pub fn snapped(self) -> PictureFrame {
        let scale = [self.fill_scale(), self.fit_scale()].into_iter().find(|s| near(self.scale, *s));
        let centre = |c: f64| if c.abs() < self.side * NEAR_MIDDLE { 0.0 } else { c };
        PictureFrame { scale: scale.unwrap_or(self.scale), x: centre(self.x), y: centre(self.y), ..self }.bounded()
    }

    /// The same placement in a square of another size.
    pub fn resized(self, side: f64) -> PictureFrame {
        let k = side / self.side;
        PictureFrame { side, scale: self.scale * k, x: self.x * k, y: self.y * k, ..self }
    }

    /// Part of the way to `to`, from 0 to 1.
    pub fn towards(self, to: PictureFrame, t: f64) -> PictureFrame {
        let mix = |a: f64, b: f64| a + (b - a) * t;
        PictureFrame { scale: mix(self.scale, to.scale), x: mix(self.x, to.x), y: mix(self.y, to.y), ..to }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: (f64, f64) = (0.0, 0.0);

    /// A landscape photo in a 100-unit square.
    fn start() -> PictureFrame {
        PictureFrame::new(1600, 1000, 100.0)
    }

    fn same(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} isn't {b}");
    }

    #[test]
    fn it_starts_centred_and_filling() {
        same(start().scale, 0.1);
        assert!(start().is_fill() && !start().has_gap());
        let fit = start().fit();
        same(fit.scale, 100.0 / 1600.0);
        assert!(fit.is_fit() && fit.has_gap());
    }

    #[test]
    fn it_leaves_no_gap_it_could_cover_and_stays_inside_where_it_cant() {
        // 160 wide, so 30 to spare each side, and none up and down.
        let moved = start().moved((80.0, 20.0), 1.0, HERE);
        assert_eq!((moved.x, moved.y), (30.0, 0.0));
        // 100 by 62.5, so it slides 18.75 up or down but not sideways.
        let moved = start().fit().moved((10.0, -40.0), 1.0, HERE);
        assert_eq!((moved.x, moved.y), (0.0, -18.75));
    }

    #[test]
    fn zooming_has_its_ends_and_keeps_whats_under_the_pointer() {
        same(start().moved(HERE, 0.01, HERE).scale, start().fit().scale);
        same(start().moved(HERE, 100.0, HERE).scale, start().scale * 4.0);
        same(start().moved(HERE, 2.0, (20.0, 0.0)).x, -20.0);
    }

    #[test]
    fn letting_go_snaps_only_when_its_near() {
        let s = start();
        assert!(PictureFrame { scale: s.scale * 1.04, x: 2.0, y: 1.0, ..s }.snapped().is_fill());
        assert!(PictureFrame { scale: s.fit().scale * 1.03, y: 3.0, ..s }.snapped().is_fit());
        let zoomed = s.moved((25.0, 0.0), 1.5, HERE);
        assert_eq!(zoomed.snapped(), zoomed);
        assert!(!zoomed.is_fill());
    }

    #[test]
    fn it_sits_the_same_in_the_picture_thats_sent() {
        let out = start().moved((20.0, 0.0), 1.0, HERE).resized(1200.0);
        same(out.x, 240.0);
        same(out.scale, 1.2);
    }
}
