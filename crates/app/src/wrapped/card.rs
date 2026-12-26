//! The year on one card, which is also the picture that's shared.

use gtk::{gdk, graphene, gsk, pango, prelude::*};
use seidr_core::{
    picture_card::SITE,
    wrapped::{
        Stats, Top,
        scene::Scene,
        year::{CREAM, Look, look},
    },
};
use seidr_i18n::{number, tr};

use super::{
    paint::Backdrop,
    text::{Art, Piece, Style, Type, column, picture, row},
};
use crate::theme::rgba;

const LONG: f32 = 640.0;
const SHORT: f32 = 360.0;
const EDGE: f32 = 24.0;
pub const PERSON: &str = "avatar-default-symbolic";
/// The name's own yellow, the same every year.
const BRAND: gdk::RGBA = gdk::RGBA::new(1.0, 201.0 / 255.0, 60.0 / 255.0, 1.0);

pub fn size(wide: bool) -> (f32, f32) {
    if wide { (LONG, SHORT) } else { (SHORT, LONG) }
}

/// "Seiðr" as it's written on the icon.
pub fn wordmark(height: f32, colour: gdk::RGBA) -> Piece {
    const SIZE: (f32, f32) = (340.3, 100.0);
    let path = gsk::Path::parse(include_str!("wordmark.path")).expect("it's ours");
    let scale = height / SIZE.1;
    Piece::new(SIZE.0 * scale, height, move |s, _| {
        s.save();
        s.scale(scale, scale);
        s.append_fill(&path, gsk::FillRule::Winding, &colour);
        s.restore();
    })
}

/// The name at one end and where to find it at the other.
pub fn foot(letters: &Type, width: f32, name: (f32, gdk::RGBA), site: Style) -> Piece {
    let (name, site) = (wordmark(name.0, name.1), letters.text(SITE, site, None));
    let gap = width - name.w - site.w;
    row(vec![name, site], gap, letters.rtl)
}

struct Card<'a> {
    letters: &'a Type,
    look: &'a Look,
}

impl Card<'_> {
    fn label(&self, text: &str, width: f32) -> Piece {
        self.letters.text(text, Style::new(12.0, 16.0, pango::Weight::Normal, rgba(CREAM, 0.75)), Some(width))
    }

    fn top(&self, label: &str, top: &[Top], width: f32) -> Piece {
        let mut lines = vec![self.label(label, width), Piece::space(4.0)];
        for (i, t) in top.iter().enumerate() {
            let rank = rgba(self.look.bright_words[i % 4], 1.0);
            let rank = Style::new(14.0, 20.0, pango::Weight::Heavy, rank);
            let name = Style::new(14.0, 20.0, pango::Weight::Bold, rgba(CREAM, 1.0));
            let pieces = vec![
                self.letters.text(&number(i as u64 + 1), rank, Some(16.0)),
                self.letters.text(&t.name, name, Some(width - 16.0)),
            ];
            lines.push(row(pieces, 0.0, self.letters.rtl));
        }
        column(lines, 0.0, false, self.letters.rtl)
    }

    fn fact(&self, label: &str, value: &str, colour: gdk::RGBA, width: f32) -> Piece {
        let value = self.letters.fit(value, Style { colour, ..Style::black(26.0) }, width);
        column(vec![self.label(label, width), value], 0.0, false, self.letters.rtl)
    }

    /// The columns and the big numbers, spread over `height`.
    fn numbers(&self, stats: &Stats, width: f32, height: f32) -> Piece {
        let side_by_side = |parts: Vec<Box<dyn Fn(f32) -> Piece + '_>>| {
            let n = parts.len() as f32;
            let each = (width - 16.0 * (n - 1.0)) / n;
            let mut pieces: Vec<Piece> = parts.iter().map(|part| part(each)).collect();
            // Both from the top.
            let h = pieces.iter().map(|p| p.h).fold(0.0, f32::max);
            pieces = pieces
                .into_iter()
                .map(|p| {
                    let room = h - p.h;
                    p.pad([0.0, 0.0, 0.0, room])
                })
                .collect();
            row(pieces, 16.0, self.letters.rtl)
        };
        let mut rows = vec![];
        let mut parts: Vec<Box<dyn Fn(f32) -> Piece + '_>> = vec![];
        if !stats.top_artists.is_empty() {
            parts.push(Box::new(|w| self.top(tr!(wrapped_top_artists), &stats.top_artists, w)));
        }
        if !stats.top_songs.is_empty() {
            parts.push(Box::new(|w| self.top(tr!(wrapped_top_songs), &stats.top_songs, w)));
        }
        if !parts.is_empty() {
            rows.push(side_by_side(parts));
        }
        let mut parts: Vec<Box<dyn Fn(f32) -> Piece + '_>> = vec![];
        if let Some(minutes) = stats.minutes {
            let loud = rgba(self.look.loud(), 1.0);
            let minutes = number(minutes.unsigned_abs());
            parts.push(Box::new(move |w| self.fact(tr!(wrapped_minutes_label), &minutes, loud, w)));
        }
        if let Some(genre) = stats.top_genres.first() {
            let colour = rgba(self.look.bright_words[1], 1.0);
            parts.push(Box::new(move |w| self.fact(tr!(wrapped_top_genre), &genre.name, colour, w)));
        }
        if !parts.is_empty() {
            rows.push(side_by_side(parts));
        }
        let gap = (height - rows.iter().map(|r| r.h).sum::<f32>()) / (rows.len() as f32 + 1.0);
        column(rows, gap.max(0.0), false, self.letters.rtl).top(gap.max(0.0))
    }
}

/// `art` is the top artist's picture. Nothing on it moves.
pub fn summary(year: i32, stats: &Stats, art: Art, wide: bool) -> Option<gsk::RenderNode> {
    let (letters, look) = (Type::new(1.0), look(year));
    let card = Card { letters: &letters, look: &look };
    let (w, h) = size(wide);
    let s = gtk::Snapshot::new();
    let scene = if wide { Scene::CardWide } else { Scene::Card };
    Backdrop::new(scene, year, 12).draw(&s, w, h, 1.0, 0.0);
    let title = |i: usize| Style { line: 40.0, colour: rgba(look.lettering[i], 1.0), ..Style::black(38.0) };
    let (one, two) = (letters.text("Wrapped!", title(0), None), letters.text(&year.to_string(), title(1), None));
    let heading = column(vec![one, two], 0.0, false, letters.rtl);
    let photo = |side| picture(art.clone(), side, 10.0, 0.0, PERSON, look.no_picture()).tilt(-3.0);
    let site = Style::new(13.0, 16.0, pango::Weight::Bold, rgba(CREAM, 1.0));
    // As it would be read: the other way round where that's from the right.
    let start = |x: f32, piece: &Piece| if letters.rtl { w - x - piece.w } else { x };
    let put = |piece: Piece, x: f32, y: f32| piece.draw_at(&s, start(x, &piece), y, 0.0);
    if wide {
        let side = 200.0;
        let below = EDGE + heading.h + 14.0;
        put(heading, EDGE, EDGE);
        put(photo(168.0), EDGE, below);
        let foot = foot(&letters, side, (20.0, BRAND), site);
        let y = h - EDGE - foot.h;
        put(foot, EDGE, y);
        let x = EDGE + side + 28.0;
        put(card.numbers(stats, w - EDGE - x, h - 2.0 * EDGE), x, EDGE);
    } else {
        let inner = w - 2.0 * EDGE;
        let below = EDGE + heading.h + 18.0;
        put(heading, EDGE, EDGE);
        put(photo(190.0), (w - 190.0) / 2.0, below);
        let foot = foot(&letters, inner, (20.0, BRAND), site);
        let (top, end) = (below + 190.0, h - EDGE - foot.h);
        put(foot, EDGE, end);
        put(card.numbers(stats, inner, end - top), EDGE, top);
    }
    // Its edges, whatever's drawn: a picture's exactly this big.
    let whole = gtk::Snapshot::new();
    whole.push_clip(&graphene::Rect::new(0.0, 0.0, w, h));
    whole.append_node(s.to_node()?);
    whole.pop();
    whole.to_node()
}
