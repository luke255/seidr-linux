//! Where a picture sits in the square it's framed in. Android's `PictureFrame.kt`.
//!
//! A picture never leaves a gap it could cover, and never pokes out of the frame where it doesn't cover it: along each
//! side, one bigger than the frame keeps it covered, and a smaller one stays inside it.

/// How far in past filling a picture can be zoomed.
const MAX_ZOOM: f64 = 4.0;
/// Within this much of filling or fitting (as a ratio), a let-go snaps to it.
const SNAP_SCALE: f64 = 0.06;
/// Within this much of the middle (of the side), a let-go centres.
const SNAP_CENTRE: f64 = 0.04;

/// A picture in a square of side `side`, drawn at `scale` (frame units per picture pixel) with its centre `x`, `y` from
/// the frame's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PictureFrame {
    pub width: f64,
    pub height: f64,
    pub side: f64,
    pub scale: f64,
    pub x: f64,
    pub y: f64,
}

fn near(a: f64, b: f64) -> bool {
    (a / b - 1.0).abs() < SNAP_SCALE
}

impl PictureFrame {
    /// First filling the frame, the usual crop for a cover. No side may be nothing.
    pub fn new(width: u32, height: u32, side: f64) -> Self {
        let (width, height) = (f64::from(width.max(1)), f64::from(height.max(1)));
        Self { width, height, side: side.max(1.0), scale: 1.0, x: 0.0, y: 0.0 }.fill()
    }

    /// Covering the whole square, cropping the long side.
    fn fill_scale(&self) -> f64 {
        self.side / self.width.min(self.height)
    }

    /// The whole picture, with a gap along the long side.
    fn fit_scale(&self) -> f64 {
        self.side / self.width.max(self.height)
    }

    /// Centred, covering the frame.
    pub fn fill(self) -> Self {
        Self { scale: self.fill_scale(), x: 0.0, y: 0.0, ..self }
    }

    /// Centred, all of it showing.
    pub fn fit(self) -> Self {
        Self { scale: self.fit_scale(), x: 0.0, y: 0.0, ..self }
    }

    pub fn is_fill(&self) -> bool {
        near(self.scale, self.fill_scale()) && self.x == 0.0 && self.y == 0.0
    }

    pub fn is_fit(&self) -> bool {
        near(self.scale, self.fit_scale()) && self.x == 0.0 && self.y == 0.0
    }

    /// Zoomed about a point `at` from the frame's centre, and moved `by`, then kept in bounds.
    pub fn moved(self, by: (f64, f64), zoom: f64, at: (f64, f64)) -> Self {
        let scale = (self.scale * zoom).clamp(self.fit_scale(), self.fill_scale() * MAX_ZOOM);
        let k = scale / self.scale;
        Self { scale, x: (self.x - at.0) * k + at.0 + by.0, y: (self.y - at.1) * k + at.1 + by.1, ..self }.bounded()
    }

    fn bounded(self) -> Self {
        let within = |at: f64, size: f64| {
            let room = (size - self.side).abs() / 2.0;
            at.clamp(-room, room)
        };
        let scale = self.scale.clamp(self.fit_scale(), self.fill_scale() * MAX_ZOOM);
        Self { scale, x: within(self.x, self.width * scale), y: within(self.y, self.height * scale), ..self }
    }

    /// Where a let-go settles: close to filling or fitting, exactly that; close to the middle, centred.
    pub fn snapped(self) -> Self {
        let scale = [self.fill_scale(), self.fit_scale()].into_iter().find(|s| near(self.scale, *s));
        let centre = |at: f64| if at.abs() < self.side * SNAP_CENTRE { 0.0 } else { at };
        Self { scale: scale.unwrap_or(self.scale), x: centre(self.x), y: centre(self.y), ..self }.bounded()
    }

    /// The same placement in a square of another size.
    pub fn resized(self, side: f64) -> Self {
        let k = side / self.side;
        Self { side, scale: self.scale * k, x: self.x * k, y: self.y * k, ..self }
    }

    /// Part of the way to `to`.
    pub fn towards(self, to: Self, t: f64) -> Self {
        let mix = |a: f64, b: f64| a + (b - a) * t;
        Self { scale: mix(self.scale, to.scale), x: mix(self.x, to.x), y: mix(self.y, to.y), ..to }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: (f64, f64) = (0.0, 0.0);

    /// A landscape photo in a 100-unit frame.
    fn start() -> PictureFrame {
        PictureFrame::new(1600, 1000, 100.0)
    }

    fn same(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a}, not {b}");
    }

    #[test]
    fn starts_filling_and_fit_shows_all_of_it() {
        same(start().scale, 0.1);
        assert!(start().is_fill() && !start().is_fit());
        same(start().fit().scale, 100.0 / 1600.0);
        assert!(start().fit().is_fit());
    }

    #[test]
    fn a_picture_that_covers_the_frame_cant_leave_a_gap_and_a_smaller_one_stays_inside() {
        // 160 wide, so 30 to spare each side, none up and down.
        let moved = start().moved((80.0, 20.0), 1.0, HERE);
        same(moved.x, 30.0);
        same(moved.y, 0.0);
        // 100 x 62.5, so it can slide 18.75 up or down but not sideways.
        let moved = start().fit().moved((10.0, -40.0), 1.0, HERE);
        same(moved.x, 0.0);
        same(moved.y, -18.75);
    }

    #[test]
    fn zoom_has_its_limits_and_keeps_the_point_under_the_fingers_still() {
        same(start().moved(HERE, 0.01, HERE).scale, start().fit_scale());
        same(start().moved(HERE, 100.0, HERE).scale, start().fill_scale() * 4.0);
        // What's at +20 stays there: the centre moves to -20.
        same(start().moved(HERE, 2.0, (20.0, 0.0)).x, -20.0);
    }

    #[test]
    fn letting_go_snaps_only_when_its_near() {
        let near_fill = PictureFrame { scale: start().scale * 1.04, x: 2.0, y: 1.0, ..start() };
        assert!(near_fill.snapped().is_fill());
        let fit = start().fit();
        assert!(PictureFrame { scale: fit.scale * 1.03, y: 3.0, ..fit }.snapped().is_fit());
        let zoomed = start().moved((25.0, 0.0), 1.5, HERE);
        assert_eq!(zoomed.snapped(), zoomed);
        assert!(!zoomed.is_fill());
    }

    #[test]
    fn it_scales_to_the_output_size_with_the_same_placement() {
        let out = start().moved((20.0, 0.0), 1.0, HERE).resized(1200.0);
        same(out.x, 240.0);
        same(out.scale, 1.2);
        same(start().towards(start().fit(), 0.5).scale, (0.1 + 0.0625) / 2.0);
    }

    #[test]
    fn a_sliver_or_a_dot_is_no_trouble() {
        for (w, h) in [(0, 0), (1, 1), (1, 20_000)] {
            let f = PictureFrame::new(w, h, 300.0).moved((1e9, -1e9), 3.0, (5.0, 5.0)).snapped();
            assert!(f.scale.is_finite() && f.x.is_finite() && f.y.is_finite());
        }
    }
}
