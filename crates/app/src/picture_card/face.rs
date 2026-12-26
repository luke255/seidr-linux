//! A song's, an album's or a playlist's card.

use gtk::{gdk, graphene, gsk, pango, prelude::*};
use seidr_core::picture_card::{Card, Top};
use seidr_i18n::{number, tr};

use super::Drawn;
use crate::{
    theme::{Argb, Look, Mode, Theme, rgba},
    wrapped::{
        card::foot,
        text::{Art, Piece, Style, Type, column, picture, row, sign},
    },
};

const SIZE: (f32, f32) = (360.0, 560.0);
const EDGE: f32 = 24.0;

/// Loved's heart, in the app's theme as everywhere else.
fn heart(side: f32) -> Piece {
    let scheme = Theme::get().look().scheme;
    let all = graphene::Rect::new(0.0, 0.0, side, side);
    Piece::new(side, side, move |s, _| {
        s.push_rounded_clip(&gsk::RoundedRect::from_rect(all, 12.0));
        let stops =
            [gsk::ColorStop::new(0.0, rgba(scheme.primary, 1.0)), gsk::ColorStop::new(1.0, rgba(scheme.tertiary, 1.0))];
        s.append_linear_gradient(&all, &graphene::Point::zero(), &graphene::Point::new(side, side), &stops);
        sign(s, "seidr-heart-symbolic", side * 0.4, side * 0.3, rgba(scheme.on_primary, 1.0));
        s.pop();
    })
}

struct Face<'a> {
    card: &'a Card,
    letters: Type,
    look: Look,
}

impl Face<'_> {
    fn words(
        &self,
        text: &str,
        (size, line): (f32, f32),
        weight: pango::Weight,
        colour: Argb,
        w: f32,
        lines: i32,
    ) -> Piece {
        self.letters.text(text, Style::new(size, line, weight, rgba(colour, 1.0)).lines(lines), Some(w))
    }

    /// The title, whose it is and the facts: beside the picture if `small`, or under it.
    fn titles(&self, w: f32, small: bool) -> Piece {
        let (c, s) = (self.card, &self.look.scheme);
        let pick = |a: f32, b: f32| if small { a } else { b };
        let (heavy, bold, plain) = (pango::Weight::Heavy, pango::Weight::Bold, pango::Weight::Normal);
        let title = self.words(
            &c.title,
            (pick(20.0, 26.0), pick(24.0, 30.0)),
            heavy,
            s.on_surface,
            w,
            if small { 3 } else { 2 },
        );
        let mut all = vec![title];
        if let Some(line) = &c.line {
            all.push(self.words(line, (pick(15.0, 18.0), pick(19.0, 22.0)), bold, s.primary, w, 1).top(4.0));
        }
        if let Some(facts) = &c.facts {
            all.push(
                self.words(facts, (pick(12.0, 14.0), pick(16.0, 18.0)), plain, s.on_surface_variant, w, 1).top(2.0),
            );
        }
        column(all, 0.0, false, self.letters.rtl)
    }

    /// `plain`: nobody in the list has an artist under their title, so there's room for more of it.
    fn top_line(&self, place: usize, top: &Top, w: f32, plain: bool) -> Piece {
        let s = &self.look.scheme;
        let (size, line, first) = if plain { (19.0, 24.0, 30.0) } else { (17.0, 22.0, 26.0) };
        let room = w - first;
        let mut words = vec![self.words(
            &top.title,
            (size, line),
            pango::Weight::Bold,
            s.on_surface,
            room,
            if plain { 2 } else { 1 },
        )];
        if let Some(artist) = &top.artist {
            words.push(self.words(artist, (13.0, 17.0), pango::Weight::Normal, s.on_surface_variant, room, 1));
        }
        let words = column(words, 0.0, false, self.letters.rtl);
        let rank = self.words(&number(place as u64), (size, line), pango::Weight::Heavy, s.primary, first, 1);
        let under = words.h - rank.h;
        row(vec![rank.pad([0.0, 0.0, 0.0, under]), words], 0.0, self.letters.rtl)
    }
}

/// `art` is what its colours are from: none for a mosaic, Loved, or no picture, which are grey as in Now Playing.
pub fn draw(card: &Card, list: bool, art: Art, look: Look) -> Option<Drawn> {
    debug_assert_eq!(look.mode, Mode::DARK);
    let f = Face { card, letters: Type::new(1.0), look };
    let (rtl, inner) = (f.letters.rtl, SIZE.0 - 2.0 * EDGE);
    let s = gtk::Snapshot::new();
    let all = graphene::Rect::new(0.0, 0.0, SIZE.0, SIZE.1);
    s.push_clip(&all);
    // Darkens towards the foot, where the name sits.
    let top = look.top();
    let stops = [(0.0, top), (1.0, top.lerp(Argb::BLACK, 0.45))].map(|(at, c)| gsk::ColorStop::new(at, rgba(c, 1.0)));
    s.append_linear_gradient(&all, &graphene::Point::zero(), &graphene::Point::new(0.0, SIZE.1), &stops);
    let bare = look.scheme.surface_container_highest;
    let photo = |side: f32| {
        if card.loved { heart(side) } else { picture(art.clone(), side, 12.0, 0.0, "audio-x-generic-symbolic", bare) }
    };
    let bold = |size, line, colour| Style::new(size, line, pango::Weight::Bold, rgba(colour, 1.0));
    let site = bold(12.0, 16.0, look.scheme.on_surface_variant);
    let name = foot(&f.letters, inner, (18.0, rgba(look.scheme.on_surface, 1.0)), site);
    let foot_at = SIZE.1 - EDGE - name.h;
    name.draw_at(&s, EDGE, foot_at, 0.0);
    if list {
        // The same card, its picture and title moved up to make room.
        let plain = card.top.iter().all(|t| t.artist.is_none());
        let side = if plain { 148.0 } else { 132.0 };
        let head = row(vec![photo(side), f.titles(inner - side - 16.0, true)], 16.0, rtl);
        let label = f.letters.text(tr!(share_top_songs), bold(14.0, 18.0, look.scheme.on_surface_variant), Some(inner));
        let lines: Vec<Piece> = card.top.iter().enumerate().map(|(i, t)| f.top_line(i + 1, t, inner, plain)).collect();
        let at = EDGE + head.h + 20.0;
        let room = (foot_at - 16.0 - (at + label.h + 10.0)).min(264.0);
        // Spread over the room there is, up to a point: three shouldn't drift apart.
        let spare = room - lines.iter().map(|l| l.h).sum::<f32>();
        let gap = (spare / (lines.len() as f32 - 1.0).max(1.0)).clamp(0.0, 48.0);
        head.draw_at(&s, EDGE, EDGE, 0.0);
        label.draw_at(&s, EDGE, at, 0.0);
        column(lines, gap, false, rtl).draw_at(&s, EDGE, at + label.h + 10.0, 0.0);
    } else {
        photo(inner).draw_at(&s, EDGE, EDGE, 0.0);
        f.titles(inner, false).draw_at(&s, EDGE, EDGE + inner + 20.0, 0.0);
    }
    s.pop();
    let about = [Some(&card.title), card.line.as_ref(), card.facts.as_ref()];
    let about = about.into_iter().flatten().map(String::as_str).collect::<Vec<_>>().join(", ");
    Some(Drawn { node: s.to_node()?, size: SIZE, radius: 20.0, name: card.name.clone(), about })
}

/// Four in a square. One that didn't come stays dark; with none at all there's no picture.
pub fn mosaic(tiles: &[Option<gdk::Texture>]) -> Option<gdk::Paintable> {
    if tiles.iter().all(Option::is_none) {
        return None;
    }
    let (s, half) = (gtk::Snapshot::new(), 450.0);
    s.append_color(&rgba(Argb(0xFF1E_1E1E), 1.0), &graphene::Rect::new(0.0, 0.0, 2.0 * half, 2.0 * half));
    for (i, tile) in tiles.iter().enumerate().filter_map(|(i, t)| Some((i, t.clone()?))) {
        let art = picture(std::rc::Rc::new(move || Some(tile.clone().upcast())), half, 0.0, 0.0, "", Argb::BLACK);
        art.draw_at(&s, (i % 2) as f32 * half, (i / 2) as f32 * half, 0.0);
    }
    s.to_paintable(None)
}
