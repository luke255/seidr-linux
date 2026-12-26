//! Words and pictures laid out by hand, for what's drawn at a size of its own and scaled: a story's pages and shared cards.
//! A [`Piece`] is laid out once and drawn at any moment of its page's clock.

use std::rc::Rc;

use gtk::{gdk, graphene, gsk, pango, prelude::*};
use seidr_core::{palette::Argb, wrapped::scene::ease_out};

use crate::theme::rgba;

/// The font's the same whatever the desktop's is, so a picture looks the same whoever shares it.
const FACES: &str = "Adwaita Sans, Cantarell, sans-serif";

pub struct Type {
    context: pango::Context,
    /// How much larger text is than usual.
    scale: f32,
    pub rtl: bool,
}

#[derive(Clone, Copy)]
pub struct Style {
    pub size: f32,
    /// How tall a line is, or 0 for the font's own.
    pub line: f32,
    pub weight: pango::Weight,
    pub colour: gdk::RGBA,
    pub lines: i32,
    pub align: pango::Alignment,
}

impl Style {
    pub fn black(size: f32) -> Self {
        Self::new(size, 0.0, pango::Weight::Heavy, gdk::RGBA::WHITE)
    }

    pub fn new(size: f32, line: f32, weight: pango::Weight, colour: gdk::RGBA) -> Self {
        Self { size, line, weight, colour, lines: 1, align: pango::Alignment::Left }
    }

    pub fn centred(self) -> Self {
        Self { align: pango::Alignment::Center, ..self }
    }

    pub fn lines(self, lines: i32) -> Self {
        Self { lines, ..self }
    }
}

const UNIT: f32 = pango::SCALE as f32;

impl Type {
    pub fn new(scale: f32) -> Self {
        // Its own, so neither the desktop's text size nor its hinting gets in.
        let context = gtk::Label::new(None).create_pango_context();
        context.set_round_glyph_positions(false);
        let rtl = gtk::Widget::default_direction() == gtk::TextDirection::Rtl;
        Self { context, scale, rtl }
    }

    pub fn layout(&self, text: &str, style: &Style) -> pango::Layout {
        let layout = pango::Layout::new(&self.context);
        let mut font = pango::FontDescription::from_string(FACES);
        font.set_weight(style.weight);
        font.set_absolute_size(f64::from(style.size * self.scale * UNIT));
        layout.set_font_description(Some(&font));
        layout.set_text(text);
        let attrs = pango::AttrList::new();
        attrs.insert(pango::AttrFontFeatures::new("tnum=1"));
        if style.line > 0.0 {
            attrs.insert(pango::AttrInt::new_line_height_absolute((style.line * self.scale * UNIT) as i32));
        }
        layout.set_attributes(Some(&attrs));
        layout.set_alignment(style.align);
        layout
    }

    /// Wraps, up to its number of lines, and is cut short after that. With no `width` it's as wide as it needs.
    pub fn text(&self, text: &str, style: Style, width: Option<f32>) -> Piece {
        let layout = self.layout(text, &style);
        if let Some(width) = width {
            layout.set_width((width * UNIT) as i32);
            layout.set_wrap(pango::WrapMode::WordChar);
            layout.set_ellipsize(pango::EllipsizeMode::End);
            layout.set_height(-style.lines);
        }
        let (_, size) = layout.extents();
        let w = width.unwrap_or(size.width() as f32 / UNIT);
        Piece::new(w, size.height() as f32 / UNIT, move |s, _| s.append_layout(&layout, &style.colour))
    }

    /// One line, as big as `style` or whatever fits. Long names stop shrinking somewhere readable and are cut instead.
    pub fn fit(&self, text: &str, style: Style, width: f32) -> Piece {
        let size = self.fits(text, style, width);
        self.text(text, Style { size, line: size * 1.15, lines: 1, ..style }, Some(width))
    }

    /// How big `text` can be. Asked again at each size it comes to: small letters are wider for their height.
    pub fn fits(&self, text: &str, style: Style, width: f32) -> f32 {
        let mut size = style.size;
        for _ in 0..4 {
            let (_, whole) = self.layout(text, &Style { size, ..style }).extents();
            let part = width / (whole.width() as f32 / UNIT + 1.0);
            if part >= 1.0 {
                break;
            }
            size *= part;
        }
        size.max(style.size * 0.45)
    }
}

type Draw = Rc<dyn Fn(&gtk::Snapshot, f32)>;

#[derive(Clone)]
pub struct Piece {
    pub w: f32,
    pub h: f32,
    draw: Draw,
}

impl Piece {
    pub fn new(w: f32, h: f32, draw: impl Fn(&gtk::Snapshot, f32) + 'static) -> Self {
        Self { w, h, draw: Rc::new(draw) }
    }

    pub fn space(h: f32) -> Self {
        Self::new(0.0, h, |_, _| ())
    }

    pub fn draw(&self, s: &gtk::Snapshot, t: f32) {
        (self.draw)(s, t);
    }

    pub fn draw_at(&self, s: &gtk::Snapshot, x: f32, y: f32, t: f32) {
        s.save();
        s.translate(&graphene::Point::new(x, y));
        self.draw(s, t);
        s.restore();
    }

    /// Room around it: left, top, right, bottom.
    pub fn pad(self, [l, t, r, b]: [f32; 4]) -> Self {
        Self::new(self.w + l + r, self.h + t + b, move |s, clock| self.draw_at(s, l, t, clock))
    }

    pub fn top(self, room: f32) -> Self {
        self.pad([0.0, room, 0.0, 0.0])
    }

    /// Comes in `after` seconds into the page: up a little, and out of nothing.
    pub fn reveal(self, after: f32) -> Self {
        Self::new(self.w, self.h, move |s, t| {
            let p = ease_out((t - after) / 0.6);
            if p > 0.0 {
                s.push_opacity(p.into());
                self.draw_at(s, 0.0, (1.0 - p) * 28.0, t);
                s.pop();
            }
        })
    }

    /// The same, popping up from small.
    pub fn pop(self, after: f32) -> Self {
        Self::new(self.w, self.h, move |s, t| {
            let p = ease_out((t - after) / 0.7);
            if p > 0.0 {
                let scale = 0.6 + 0.4 * p;
                s.push_opacity(p.into());
                s.save();
                self.about(s, (1.0 - p) * -12.0, scale);
                self.draw(s, t);
                s.restore();
                s.pop();
            }
        })
    }

    pub fn tilt(self, degrees: f32) -> Self {
        Self::new(self.w, self.h, move |s, t| {
            s.save();
            self.about(s, degrees, 1.0);
            self.draw(s, t);
            s.restore();
        })
    }

    /// Turned and scaled about its middle.
    pub fn about(&self, s: &gtk::Snapshot, degrees: f32, scale: f32) {
        s.translate(&graphene::Point::new(self.w / 2.0, self.h / 2.0));
        s.rotate(degrees);
        s.scale(scale, scale);
        s.translate(&graphene::Point::new(-self.w / 2.0, -self.h / 2.0));
    }
}

/// One above another, `gap` apart; `middle`: centred, else from the start.
pub fn column(pieces: Vec<Piece>, gap: f32, middle: bool, rtl: bool) -> Piece {
    let w = pieces.iter().map(|p| p.w).fold(0.0, f32::max);
    let h = pieces.iter().map(|p| p.h).sum::<f32>() + gap * pieces.len().saturating_sub(1) as f32;
    Piece::new(w, h, move |s, t| {
        let mut y = 0.0;
        for p in &pieces {
            let spare = w - p.w;
            p.draw_at(
                s,
                if middle {
                    spare / 2.0
                } else if rtl {
                    spare
                } else {
                    0.0
                },
                y,
                t,
            );
            y += p.h + gap;
        }
    })
}

/// Side by side, each halfway down.
pub fn row(pieces: Vec<Piece>, gap: f32, rtl: bool) -> Piece {
    let w = pieces.iter().map(|p| p.w).sum::<f32>() + gap * pieces.len().saturating_sub(1) as f32;
    let h = pieces.iter().map(|p| p.h).fold(0.0, f32::max);
    Piece::new(w, h, move |s, t| {
        let mut x = 0.0;
        for p in &pieces {
            p.draw_at(s, if rtl { w - x - p.w } else { x }, (h - p.h) / 2.0, t);
            x += p.w + gap;
        }
    })
}

/// Where a picture will be, once it's here.
pub type Art = Rc<dyn Fn() -> Option<gdk::Paintable>>;

/// A square picture, or `icon` in its place, on `bare`: nothing behind shows through.
pub fn picture(art: Art, side: f32, radius: f32, shadow: f32, icon: &'static str, bare: Argb) -> Piece {
    let all = graphene::Rect::new(0.0, 0.0, side, side);
    let shape = gsk::RoundedRect::from_rect(all, radius);
    Piece::new(side, side, move |s, _| {
        if shadow > 0.0 {
            let dark = gdk::RGBA::new(0.0, 0.0, 0.0, 0.4);
            s.append_outset_shadow(&shape, &dark, 0.0, shadow / 3.0, 0.0, shadow);
        }
        s.push_rounded_clip(&shape);
        match art() {
            Some(art) => {
                let ratio = Some(art.intrinsic_aspect_ratio()).filter(|r| *r > 0.0).unwrap_or(1.0) as f32;
                let (w, h) = if ratio > 1.0 { (side * ratio, side) } else { (side, side / ratio) };
                let place = graphene::Rect::new((side - w) / 2.0, (side - h) / 2.0, w, h);
                match art.downcast_ref::<gdk::Texture>() {
                    Some(texture) => s.append_scaled_texture(texture, gsk::ScalingFilter::Trilinear, &place),
                    None => {
                        s.translate(&graphene::Point::new(place.x(), place.y()));
                        art.snapshot(s, w.into(), h.into());
                    }
                }
            }
            None => {
                s.append_color(&rgba(bare, 1.0), &all);
                sign(s, icon, side / 3.0, (side - side / 3.0) / 2.0, gdk::RGBA::new(1.0, 1.0, 1.0, 0.6));
            }
        }
        s.pop();
    })
}

/// A symbolic icon, `size` across, `at` from the top and the left.
pub fn sign(s: &gtk::Snapshot, icon: &str, size: f32, at: f32, colour: gdk::RGBA) {
    let Some(display) = gdk::Display::default() else { return };
    let icon = gtk::IconTheme::for_display(&display).lookup_icon(
        icon,
        &[],
        size.ceil() as i32,
        2,
        gtk::TextDirection::None,
        gtk::IconLookupFlags::empty(),
    );
    s.save();
    s.translate(&graphene::Point::new(at, at));
    icon.snapshot_symbolic(s, size.into(), size.into(), &[colour]);
    s.restore();
}
