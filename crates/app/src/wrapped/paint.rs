//! Ribbons, confetti and waveforms, as a year has them. Everything's a [`gtk::Snapshot`], so the same drawing is on screen,
//! on a shared card and in the still that other apps show.

use std::f32::consts::{PI, TAU};

use gtk::{gdk, graphene, gsk, prelude::*};
use seidr_core::{
    palette::Argb,
    wrapped::{
        scene::{Bit, Scene, Strip, ease_out},
        year::{Confetti, Look, NONE, SIDE, Wave},
    },
};

use super::text::{Style, Type};
use crate::theme::rgba;

fn point(p: [f32; 2]) -> graphene::Point {
    graphene::Point::new(p[0], p[1])
}

fn along(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    [0, 1].map(|k| a[k] + (b[k] - a[k]) * t)
}

/// Evenly from the first colour to the last.
fn even(colours: &[Argb], alpha: impl Fn(f32) -> f32) -> Vec<gsk::ColorStop> {
    let last = colours.len().max(2) as f32 - 1.0;
    let stop = |(i, c): (usize, &Argb)| {
        let at = i as f32 / last;
        gsk::ColorStop::new(at, rgba(*c, alpha(at)))
    };
    colours.iter().enumerate().map(stop).collect()
}

/// `path` in colours that go from `a` to `b`.
fn fill(s: &gtk::Snapshot, path: &gsk::Path, stops: &[gsk::ColorStop], a: [f32; 2], b: [f32; 2]) {
    let Some(area) = path.bounds() else { return };
    s.push_fill(path, gsk::FillRule::Winding);
    s.append_linear_gradient(&area, &point(a), &point(b), stops);
    s.pop();
}

/// A strip from `a` to `b`, with a notch cut in that end for a `tail`.
fn ribbon(s: &gtk::Snapshot, a: [f32; 2], b: [f32; 2], width: f32, tail: bool, stops: &[gsk::ColorStop]) {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let long = dx.hypot(dy).max(0.01);
    let (dx, dy) = (dx / long, dy / long);
    let (nx, ny) = (-dy * width / 2.0, dx * width / 2.0);
    let path = gsk::PathBuilder::new();
    path.move_to(a[0] - nx, a[1] - ny);
    path.line_to(b[0] - nx, b[1] - ny);
    if tail {
        path.line_to(b[0] - dx * width * 0.4, b[1] - dy * width * 0.4);
    }
    path.line_to(b[0] + nx, b[1] + ny);
    path.line_to(a[0] + nx, a[1] + ny);
    path.close();
    fill(s, &path.to_path(), stops, a, b);
}

/// One of the year's pieces, 1 from its middle to its corners.
fn piece(kind: Confetti) -> gsk::Path {
    let path = gsk::PathBuilder::new();
    let points = |count: usize, far: fn(usize) -> f32| {
        for i in 0..count {
            let (a, r) = (i as f32 * TAU / count as f32, far(i));
            let (x, y) = (a.cos() * r, a.sin() * r);
            if i == 0 { path.move_to(x, y) } else { path.line_to(x, y) }
        }
        path.close();
    };
    let middle = graphene::Point::zero();
    match kind {
        Confetti::Triangles => points(3, |_| 1.0),
        Confetti::Discs => path.add_circle(&middle, 0.7),
        Confetti::Strips => path.add_rect(&graphene::Rect::new(-0.35, -1.0, 0.7, 2.0)),
        Confetti::Rings => {
            path.add_circle(&middle, 0.87);
            path.add_circle(&middle, 0.53);
        }
        Confetti::Stars => points(8, |i| if i % 2 == 0 { 1.15 } else { 0.4 }),
    }
    path.to_path()
}

/// `r` big, narrowed by `flip` as it tumbles, then turned by `angle`.
fn throw(s: &gtk::Snapshot, piece: &gsk::Path, at: [f32; 2], r: f32, angle: f32, flip: f32, colour: gdk::RGBA) {
    if r <= 0.0 || colour.alpha() <= 0.0 {
        return;
    }
    s.save();
    s.translate(&point(at));
    s.rotate(angle * 180.0 / PI);
    s.scale(flip * r, r);
    s.append_fill(piece, gsk::FillRule::EvenOdd, &colour);
    s.restore();
}

/// The year's kind of waveform from `from` to `to`, up to `tall` high about `y`, fading out over `spill` at each end.
/// `unit` is its scale: a bar is 6 wide, and 11.8 from the next.
struct WaveAt {
    from: f32,
    to: f32,
    y: f32,
    tall: f32,
    unit: f32,
    spill: f32,
}

fn wave(s: &gtk::Snapshot, look: &Look, at: &WaveAt, t: f32) {
    let WaveAt { from, to, y, tall, unit, spill } = *at;
    let step = 11.8 * unit;
    let height = |i: f32| (tall * look.swell(i) * (0.7 + 0.3 * (t * 3.1 + i * 0.9).sin())).max(6.0 * unit);
    let columns = |apart: f32| (from / apart).ceil() as i32..=(to / apart) as i32;
    let colours = &look.wave_colours;
    let mut stops = even(colours, |_| 1.0);
    if spill > 0.0 {
        let whole = to - from;
        let inside = |at: f32| (spill + (whole - 2.0 * spill) * at) / whole;
        stops = stops.iter().map(|s| gsk::ColorStop::new(inside(s.offset()), *s.color())).collect();
        stops.insert(0, gsk::ColorStop::new(0.0, rgba(colours[0], 0.0)));
        stops.push(gsk::ColorStop::new(1.0, rgba(colours[colours.len() - 1], 0.0)));
    }
    let path = gsk::PathBuilder::new();
    match look.wave {
        Wave::Bars => {
            for i in columns(step) {
                let h = height(i as f32);
                let bar = graphene::Rect::new(i as f32 * step - 3.0 * unit, y - h / 2.0, 6.0 * unit, h);
                path.add_rounded_rect(&gsk::RoundedRect::from_rect(bar, 3.0 * unit));
            }
        }
        Wave::Dots => {
            let apart = 16.0 * unit;
            for i in columns(apart) {
                let up = (height(i as f32 * 1.35) / 2.0 / (14.0 * unit)).round() as i32;
                for j in -up..=up {
                    path.add_circle(&point([i as f32 * apart, y + j as f32 * 14.0 * unit]), 4.2 * unit);
                }
            }
        }
        Wave::Lines => {
            for share in [1.0, 0.5, -0.5, -1.0] {
                let mut x = from;
                while x <= to + 5.0 * unit {
                    let ripple = 0.85 + 0.15 * (t * 2.0 + x / unit * 0.03).sin();
                    let up = tall / 2.0 * look.swell(x / step) * ripple * share;
                    if x == from {
                        path.move_to(x, y + up)
                    } else {
                        path.line_to(x, y + up)
                    }
                    x += 5.0 * unit;
                }
            }
            let area = graphene::Rect::new(from, y - tall, to - from, tall * 2.0);
            s.push_stroke(&path.to_path(), &gsk::Stroke::new(5.0 * unit));
            s.append_linear_gradient(&area, &point([from, 0.0]), &point([to, 0.0]), &stops);
            return s.pop();
        }
    }
    fill(s, &path.to_path(), &stops, [from, 0.0], [to, 0.0]);
}

/// A year's cover, on a 600-unit square.
pub struct Cover {
    look: std::sync::Arc<Look>,
    /// "Wrapped!", and the year unless it's the folder's.
    words: Vec<(gtk::pango::Layout, f32, f32)>,
    piece: gsk::Path,
}

const SQUARE: f32 = SIDE as f32;

impl Cover {
    pub fn new(year: i32, letters: &Type) -> Self {
        let look = seidr_core::wrapped::year::look(year);
        let word = |text: &str| {
            let layout = letters.layout(text, &Style::black(100.0));
            let (_, line) = layout.extents();
            let unit = gtk::pango::SCALE as f32;
            (layout, line.width() as f32 / unit, line.height() as f32 / unit)
        };
        let number = (year != NONE).then(|| word(&year.to_string()));
        Self { words: std::iter::once(word("Wrapped!")).chain(number).collect(), piece: piece(look.confetti), look }
    }

    /// `side` across, `t` seconds in. `spill`: with no ground, and whatever would run off an edge fades away instead, up to
    /// this far beyond the square.
    pub fn draw(&self, s: &gtk::Snapshot, side: f32, t: f32, spill: Option<f32>) {
        let scale = side / SQUARE;
        let square = graphene::Rect::new(0.0, 0.0, SQUARE, SQUARE);
        s.save();
        s.scale(scale, scale);
        if spill.is_none() {
            s.push_clip(&square);
            s.append_color(&rgba(self.look.ground, 1.0), &square);
        }
        self.contents(s, t, spill);
        if spill.is_none() {
            s.pop();
        }
        s.restore();
    }

    fn contents(&self, s: &gtk::Snapshot, t: f32, spill: Option<f32>) {
        let look = &*self.look;
        let out = spill.unwrap_or(0.0);
        let across = WaveAt { from: -out, to: SQUARE + out, y: 318.0, tall: 120.0, unit: 1.0, spill: out };
        wave(s, look, &across, t);
        for (i, r) in look.ribbons.iter().enumerate() {
            // Further out at the sides, as above and below are the page's bar and buttons.
            let part = match spill {
                Some(spill) => r.inside(spill.min(60.0)),
                None => Some((0.0, 1.0)),
            };
            let Some((from, to)) = part else { continue };
            let (a, b) = r.at(i, t, (from, to));
            let fades = |at: f32| {
                let begins = if from > 0.0 { at / 0.4 } else { 1.0 };
                let ends = if to < 1.0 { (1.0 - at) / 0.4 } else { 1.0 };
                begins.min(ends).min(1.0)
            };
            ribbon(s, a, b, r.width, r.tail && to == 1.0, &even(&r.colours, fades));
        }
        for f in &look.flakes {
            let y = (f.y + 30.0 + t * f.fall) % (SQUARE + 60.0) - 30.0;
            // In and out gently, for when there's no edge to hide it.
            let alpha = (y.min(SQUARE - y) / 40.0).clamp(0.0, 1.0);
            let flip = 0.45 + 0.55 * (t * f.spin * 1.3 + f.turn).cos().abs();
            throw(s, &self.piece, [f.x, y], f.size, f.turn + t * f.spin, flip, rgba(f.colour, alpha));
        }
        for (i, ((layout, w, h), (y, wide))) in self.words.iter().zip([(120.0, 486.0), (466.0, 262.0)]).enumerate() {
            // That wide whatever the font.
            let scale = wide / w.max(1.0);
            s.save();
            s.translate(&point([(SQUARE - wide) / 2.0, y - h * scale / 2.0]));
            s.scale(scale, scale);
            s.append_layout(layout, &rgba(look.lettering[i], 1.0));
            s.restore();
        }
    }
}

/// What's behind a page, the banner or a card.
pub struct Backdrop {
    pub scene: Scene,
    look: std::sync::Arc<Look>,
    strips: Vec<(Strip, Vec<gsk::ColorStop>)>,
    bits: Vec<Bit>,
    piece: gsk::Path,
}

impl Backdrop {
    pub fn new(scene: Scene, year: i32, confetti: usize) -> Self {
        let look = seidr_core::wrapped::year::look(year);
        let strips = scene.strips(&look).into_iter().map(|s| {
            let stops = even(&s.colours, |_| 1.0);
            (s, stops)
        });
        Self { scene, strips: strips.collect(), bits: scene.confetti(confetti), piece: piece(look.confetti), look }
    }

    /// `shown` is how far the ribbons have come in, and `t` seconds keep the rest moving.
    pub fn draw(&self, s: &gtk::Snapshot, width: f32, height: f32, shown: f32, t: f32) {
        let (look, size) = (&*self.look, [width, height]);
        let all = graphene::Rect::new(0.0, 0.0, width, height);
        s.push_clip(&all);
        s.append_color(&rgba(if self.scene.on_card() { look.card } else { look.ground }, 1.0), &all);
        if let Some(down) = self.scene.wave(width, height) {
            let tall = 70.0 * ease_out(shown);
            let across = WaveAt { from: 0.0, to: width, y: down * height, tall, unit: 0.92, spill: 0.0 };
            wave(s, look, &across, t);
        }
        for (strip, stops) in &self.strips {
            // The longest delay still finishes as `shown` reaches 1.
            let p = ease_out(shown * 1.3 - strip.delay);
            if p <= 0.0 {
                continue;
            }
            let end = |of: [f32; 2]| [0, 1].map(|k| strip.corner[k] * size[k] + of[k]);
            let (a, full) = (end(strip.from), end(strip.to));
            // Its colours belong to its whole length.
            let (b, cut) = (along(a, full, p), p.min(1.0));
            let part: Vec<_> =
                stops.iter().map(|s| gsk::ColorStop::new((s.offset() / cut).min(1.0), *s.color())).collect();
            ribbon(s, a, b, strip.width, strip.tail, if cut < 1.0 { &part } else { stops });
        }
        let falls = self.scene.falls_in();
        for b in &self.bits {
            let h = height * falls[1] + 40.0;
            let (x, y) = (b.x * width * falls[0], (b.y * h + t * b.fall) % h - 20.0);
            let flip = 0.35 + 0.65 * (t * b.spin * 1.7 + b.turn).cos().abs();
            let colour = rgba(look.bright[b.colour], self.scene.plain(x / width, y / height));
            throw(s, &self.piece, [x, y], b.size * shown.clamp(0.0, 1.0), b.turn + t * b.spin, flip, colour);
        }
        s.pop();
    }
}

/// A picture of `node`, `width` by `height` units of it at `scale` pixels each. No window needed.
pub fn render(node: &gsk::RenderNode, width: i32, height: i32, scale: i32) -> Option<gdk::Texture> {
    let (w, h) = (width * scale, height * scale);
    let mut surface = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, w, h).ok()?;
    {
        let cr = gtk::cairo::Context::new(&surface).ok()?;
        cr.scale(scale.into(), scale.into());
        node.draw(&cr);
    }
    let stride = surface.stride() as usize;
    let bytes = gtk::glib::Bytes::from_owned(surface.data().ok()?.to_vec());
    let format = if cfg!(target_endian = "little") {
        gdk::MemoryFormat::B8g8r8a8Premultiplied
    } else {
        gdk::MemoryFormat::A8r8g8b8Premultiplied
    };
    Some(gdk::MemoryTexture::new(w, h, format, &bytes, stride).upcast())
}
