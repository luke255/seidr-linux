//! What's on each page of a story, laid out at one size and scaled to the window. Everything on a page is worked out from
//! the page's own clock, so holding that holds the page.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gtk::{gdk, graphene, gsk, pango, prelude::*};
use seidr_core::{
    server::model::Song,
    wrapped::{
        Page, Stats, Top,
        scene::ease_out,
        year::{CREAM, Look},
    },
};
use seidr_i18n::{number, tr};

use super::{
    card::PERSON,
    dates,
    text::{Art, Piece, Style, Type, column, picture, row},
};
use crate::theme::rgba;

const NOTE: &str = "audio-x-generic-symbolic";
const SIDES: f32 = 28.0;

/// Seconds each page stays. The last one waits.
pub fn seconds(page: Page) -> f32 {
    match page {
        Page::Intro => 4.0,
        Page::Minutes | Page::Album => 6.0,
        Page::Months | Page::Genres | Page::Artists => 7.5,
        Page::Songs | Page::TopSong => 9.0,
        Page::Summary => f32::INFINITY,
    }
}

/// The pictures, as they come: by [`artist_key`], `album`, and each song's id.
pub type Arts = Rc<std::cell::RefCell<HashMap<String, gdk::Paintable>>>;

pub const ALBUM: &str = "album:";

pub fn artist_key(t: &Top) -> String {
    format!("artist:{}:{}", t.id.as_deref().unwrap_or_default(), t.name)
}

pub fn song_key(id: &str) -> String {
    format!("song:{id}")
}

pub struct Pages {
    pub look: Arc<Look>,
    pub stats: Stats,
    pub arts: Arts,
    letters: Type,
}

fn whole(n: i64) -> u64 {
    n.unsigned_abs()
}

fn plays(n: i64) -> String {
    tr!(wrapped_plays, count = whole(n))
}

/// "That's more than N hours", from two on.
fn hours(minutes: i64) -> Option<String> {
    let hours = (minutes - 1) / 60;
    (hours >= 2).then(|| tr!(wrapped_hours, count = whole(hours)))
}

/// The best month: the earliest, if two are as good.
fn best(months: &[(i8, i64)]) -> Option<(i8, i64)> {
    months
        .iter()
        .copied()
        .fold(None, |best, m| if best.is_some_and(|b: (i8, i64)| b.1 >= m.1) { best } else { Some(m) })
}

impl Pages {
    /// `scale`: how much larger than usual the desktop has its text.
    pub fn new(look: Arc<Look>, stats: Stats, arts: Arts, scale: f32) -> Self {
        Self { look, stats, arts, letters: Type::new(scale.clamp(1.0, 1.15)) }
    }

    /// `page` for a place `width` by `height`: what's on it, how much larger it's drawn, and where its middle is.
    pub fn lay_out(&self, page: Page, width: f32, height: f32) -> (Piece, f32) {
        let wide = width > height * 1.2;
        let (w, h) = if wide { (640.0, 400.0) } else { (360.0, 600.0) };
        let fit = (width / w).min(height / h).max(0.4);
        let split = matches!(page, Page::Months | Page::Artists | Page::Album | Page::TopSong);
        let most: f32 = if wide && split { 640.0 } else { 420.0 };
        let inner = most.min(width / fit) - 2.0 * SIDES;
        let piece = self.page(page, inner, wide && split);
        // Longer than there's room for (larger text in a low window): smaller again, never cut.
        let fit = fit.min(height / piece.h.max(1.0));
        (piece, fit)
    }

    fn page(&self, page: Page, w: f32, wide: bool) -> Piece {
        match page {
            Page::Intro => self.intro(w),
            Page::Minutes => self.minutes(w),
            Page::Months => self.months(w, wide),
            Page::Genres => self.genres(w),
            Page::Artists => self.artists(w, wide),
            Page::Album => self.top_one(tr!(wrapped_your_album), &self.stats.top_albums[0], self.art(ALBUM), w, wide),
            Page::Songs => self.countdown(w),
            Page::TopSong => {
                let top = &self.stats.top_songs[0];
                let art = self.art(&song_key(top.id.as_deref().unwrap_or_default()));
                self.top_one(tr!(wrapped_your_song), top, art, w, wide)
            }
            Page::Summary => Piece::space(0.0),
        }
    }

    /// The same in words, for a screen reader.
    pub fn said(&self, page: Page) -> String {
        let s = &self.stats;
        let ranked = |top: &[Top]| {
            let line = |(i, t): (usize, &Top)| {
                let parts = [Some(t.name.clone()), t.artist.clone(), t.plays.map(plays)];
                format!("{}. {}", number(i as u64 + 1), parts.into_iter().flatten().collect::<Vec<_>>().join(", "))
            };
            top.iter().enumerate().map(line).collect::<Vec<_>>()
        };
        let one = |t: &Top| ranked(std::slice::from_ref(t))[0].split_once(". ").map(|(_, t)| t.to_owned());
        let minutes = |n: i64| tr!(wrapped_minutes, count = whole(n));
        let parts: Vec<Option<String>> = match page {
            Page::Intro => vec![
                Some(format!("Wrapped! {}", self.look.year)),
                Some(tr!(wrapped_year_in_music).into()),
                s.from.zip(s.to).map(|(from, to)| dates::range(from, to)),
            ],
            Page::Minutes => vec![s.minutes.map(minutes), s.minutes.and_then(hours)],
            Page::Months => {
                let month = |(m, n)| format!("{}: {}, {}", tr!(wrapped_biggest_month), self.month(m), minutes(n));
                let day = |(d, n)| format!("{}: {}, {}", tr!(wrapped_biggest_day), dates::day(d), minutes(n));
                vec![best(&s.months).map(month), s.top_day.map(day)]
            }
            Page::Genres => [tr!(wrapped_your_genres).to_owned()]
                .into_iter()
                .chain(s.genres.map(|n| tr!(wrapped_genres, count = whole(n))))
                .chain(ranked(&s.top_genres))
                .map(Some)
                .collect(),
            Page::Artists => {
                [tr!(wrapped_your_artists).to_owned()].into_iter().chain(ranked(&s.top_artists)).map(Some).collect()
            }
            Page::Album => vec![Some(tr!(wrapped_your_album).into()), one(&s.top_albums[0])],
            Page::Songs => {
                // Number one has the next page.
                let rest = ranked(&s.top_songs).into_iter().skip(1).rev();
                [tr!(wrapped_your_songs).to_owned()].into_iter().chain(rest).map(Some).collect()
            }
            Page::TopSong => vec![Some(tr!(wrapped_your_song).into()), one(&s.top_songs[0])],
            Page::Summary => vec![Some(format!("Wrapped! {}", self.look.year))],
        };
        parts.into_iter().flatten().collect::<Vec<_>>().join(". ")
    }

    fn art(&self, key: &str) -> Art {
        let (arts, key) = (self.arts.clone(), key.to_owned());
        Rc::new(move || arts.borrow().get(&key).cloned())
    }

    fn month(&self, m: i8) -> String {
        dates::month(self.look.year as i16, m)
    }

    fn loud(&self) -> gdk::RGBA {
        rgba(self.look.loud(), 1.0)
    }

    fn middle(&self, pieces: Vec<Piece>) -> Piece {
        column(pieces, 0.0, true, self.letters.rtl)
    }

    /// One above the other, `gap` apart, or beside it.
    fn halves(&self, wide: bool, gap: f32, first: Piece, second: Piece) -> Piece {
        if wide {
            row(vec![first, second], 36.0, self.letters.rtl)
        } else {
            self.middle(vec![first, Piece::space(gap), second])
        }
    }

    fn half(w: f32, wide: bool) -> f32 {
        if wide { (w - 36.0) / 2.0 } else { w }
    }

    fn title(&self, text: &str, w: f32) -> Piece {
        let style = Style::new(24.0, 29.0, pango::Weight::Heavy, rgba(CREAM, 1.0)).centred().lines(3);
        self.letters.text(text, style, Some(w)).reveal(0.1)
    }

    fn line(&self, text: &str, w: f32, strong: bool) -> Piece {
        let (weight, alpha) = if strong { (pango::Weight::Bold, 1.0) } else { (pango::Weight::Medium, 0.8) };
        let style = Style::new(17.0, 22.0, weight, rgba(CREAM, alpha)).centred().lines(2);
        self.letters.text(text, style, Some(w))
    }

    fn big(&self, text: &str, size: f32, colour: gdk::RGBA, w: f32) -> Piece {
        self.letters.fit(text, Style { colour, ..Style::black(size) }.centred(), w)
    }

    fn intro(&self, w: f32) -> Piece {
        let word = |i: usize, text: &str, size| self.big(text, size, rgba(self.look.lettering[i], 1.0), w);
        let mut pieces = vec![
            word(0, "Wrapped!", 72.0).pop(0.2),
            word(1, &self.look.year.to_string(), 92.0).pop(0.6),
            self.line(tr!(wrapped_year_in_music), w, true).reveal(1.1).top(12.0),
        ];
        if let Some((from, to)) = self.stats.from.zip(self.stats.to) {
            pieces.push(self.line(&dates::range(from, to), w, false).reveal(1.4).top(6.0));
        }
        pieces.push(Piece::space(90.0));
        self.middle(pieces)
    }

    fn minutes(&self, w: f32) -> Piece {
        let minutes = self.stats.minutes.unwrap_or_default();
        let style = Style { colour: self.loud(), ..Style::black(104.0) }.centred();
        // Sized for where it ends up, so it doesn't jump about on the way.
        let size = self.letters.fits(&number(whole(minutes)), style, w);
        let style = Style { size, line: size * 1.15, ..style };
        let layout = self.letters.layout("0", &style);
        layout.set_width((w * pango::SCALE as f32) as i32);
        let tall = layout.extents().1.height() as f32 / pango::SCALE as f32;
        let count = Piece::new(w, tall, move |s, t| {
            let now = (minutes as f64 * f64::from(ease_out((t - 0.5) / 1.8))).round() as i64;
            layout.set_text(&number(whole(now)));
            s.append_layout(&layout, &style.colour);
        });
        let mut pieces =
            vec![self.title(tr!(wrapped_minutes_of_music), w), count.reveal(0.4).pad([0.0, 4.0, 0.0, 4.0])];
        if let Some(hours) = hours(minutes) {
            pieces.push(self.line(&hours, w, false).reveal(2.4).top(10.0));
        }
        pieces.push(Piece::space(110.0));
        self.middle(pieces)
    }

    fn months(&self, w: f32, wide: bool) -> Piece {
        let day = |after: f32, w: f32| {
            let (day, minutes) = self.stats.top_day?;
            let pieces = vec![
                self.line(tr!(wrapped_biggest_day), w, false),
                self.big(&dates::day(day), 34.0, rgba(CREAM, 1.0), w),
                self.line(&tr!(wrapped_minutes, count = whole(minutes)), w, false),
            ];
            Some(self.middle(pieces).reveal(after))
        };
        match best(&self.stats.months) {
            None => day(0.2, w).unwrap_or_else(|| Piece::space(0.0)),
            Some(best) if self.stats.top_day.is_none() => self.best_month(best, if wide { 420.0 } else { w }),
            Some(best) => {
                let half = Self::half(w, wide);
                self.halves(wide, 28.0, self.best_month(best, half), day(1.8, half).expect("there's one"))
            }
        }
    }

    fn best_month(&self, (best, most): (i8, i64), w: f32) -> Piece {
        let all = &self.stats.months;
        let each = (w - 6.0 * (all.len() as f32 - 1.0)) / all.len() as f32;
        let (loud, plain) = (self.loud(), rgba(self.look.accents[0].colour(), 1.0));
        let bars = all.iter().enumerate().map(|(i, &(month, minutes))| {
            let (top, share) = (month == best, minutes as f32 / most as f32);
            let letter =
                Style::new(13.0, 0.0, pango::Weight::Bold, rgba(CREAM, if top { 1.0 } else { 0.75 })).centred();
            let letter = self.letters.text(&dates::letter(self.look.year as i16, month), letter, Some(each));
            let high = 170.0 - 6.0 - letter.h;
            let bar = Piece::new(each, high, move |s, t| {
                let wide = each.min(18.0);
                let h = (high * share * ease_out((t - 0.6 - i as f32 * 0.07) / 0.8)).max(wide / 2.0);
                let bar = graphene::Rect::new((each - wide) / 2.0, high - h, wide, h);
                let shape = gsk::RoundedRect::from_rect(bar, (wide / 2.0).min(h / 2.0));
                s.push_rounded_clip(&shape);
                s.append_color(if top { &loud } else { &plain }, &bar);
                s.pop();
            });
            column(vec![bar, letter], 6.0, true, false)
        });
        let bars = row(bars.collect(), 6.0, self.letters.rtl);
        self.middle(vec![
            self.title(tr!(wrapped_biggest_month), w),
            self.big(&self.month(best), 56.0, self.loud(), w).reveal(0.3),
            self.line(&tr!(wrapped_minutes, count = whole(most)), w, false).reveal(0.5),
            Piece::space(24.0),
            bars,
        ])
    }

    fn rank(&self, n: usize) -> Piece {
        let style = Style::new(20.0, 0.0, pango::Weight::Heavy, rgba(CREAM, 1.0));
        self.letters.text(&number(n as u64), style, Some(30.0))
    }

    fn genres(&self, w: f32) -> Piece {
        let mut pieces = vec![self.title(tr!(wrapped_your_genres), w)];
        if let Some(n) = self.stats.genres {
            pieces.push(self.line(&tr!(wrapped_genres, count = whole(n)), w, false).reveal(0.3).top(4.0));
        }
        pieces.push(Piece::space(24.0));
        let rtl = self.letters.rtl;
        let lines = self.stats.top_genres.iter().enumerate().map(|(i, g)| {
            let (after, size) = (0.6 + i as f32 * 0.35, 30.0 - i as f32 * 2.0);
            let style = Style::new(size, size + 6.0, pango::Weight::Heavy, rgba(self.look.ink, 1.0));
            let room = w - 30.0 - 12.0 - 26.0;
            let name = self.letters.text(&g.name, style, None);
            let name = if name.w > room { self.letters.text(&g.name, style, Some(room)) } else { name };
            let (sides, colour) =
                (if rtl { [26.0, 5.0, 12.0, 5.0] } else { [12.0, 5.0, 26.0, 5.0] }, self.look.bright[i % 4]);
            let name = name.pad(sides);
            let (wide, tall) = (name.w, name.h);
            let ribbon = Piece::new(wide, tall, move |s, t| {
                // It unrolls from its rank.
                let p = ease_out((t - after) / 0.5);
                if p <= 0.0 {
                    return;
                }
                let x = |v: f32| if rtl { wide - v } else { v };
                let path = gsk::PathBuilder::new();
                path.move_to(x(0.0), 0.0);
                path.line_to(x(wide), 0.0);
                path.line_to(x(wide - 12.0), tall / 2.0);
                path.line_to(x(wide), tall);
                path.line_to(x(0.0), tall);
                path.close();
                s.save();
                s.translate(&graphene::Point::new(if rtl { wide * (1.0 - p) } else { 0.0 }, 0.0));
                s.scale(p, 1.0);
                s.append_fill(&path.to_path(), gsk::FillRule::Winding, &rgba(colour, 1.0));
                name.draw(s, t);
                s.restore();
            });
            let line = row(vec![self.rank(i + 1).reveal(after), ribbon], 0.0, rtl);
            // As wide as the page, so they all start from one side.
            let spare = w - line.w;
            line.pad(if rtl { [spare, 0.0, 0.0, 0.0] } else { [0.0, 0.0, spare, 0.0] })
        });
        pieces.push(column(lines.collect(), 12.0, false, rtl));
        self.middle(pieces)
    }

    fn artists(&self, w: f32, wide: bool) -> Piece {
        let (first, rest) = self.stats.top_artists.split_first().expect("a page of them");
        let wide = wide && !rest.is_empty();
        let w = Self::half(w, wide);
        let mut one = vec![
            self.title(tr!(wrapped_your_artists), w),
            picture(self.art(&artist_key(first)), 170.0, 85.0, 16.0, PERSON, self.look.no_picture()).pop(0.3).top(14.0),
            self.big(&first.name, 36.0, self.loud(), w).reveal(0.6).top(10.0),
        ];
        one.extend(first.plays.map(|n| self.line(&plays(n), w, false).reveal(0.8)));
        let one = self.middle(one);
        if rest.is_empty() {
            return one;
        }
        let rows = rest.iter().enumerate().map(|(i, a)| {
            let art = picture(self.art(&artist_key(a)), 46.0, 23.0, 0.0, PERSON, self.look.no_picture());
            let line = self.top_row(i + 2, &a.name, a.plays.map(plays), art, w);
            line.reveal(1.3 + i as f32 * 0.3).pad([0.0, 4.0, 0.0, 4.0])
        });
        self.halves(wide, 14.0, one, column(rows.collect(), 0.0, false, self.letters.rtl))
    }

    fn top_row(&self, rank: usize, name: &str, sub: Option<String>, art: Piece, w: f32) -> Piece {
        let room = w - 30.0 - art.w - 12.0;
        let style = Style::new(17.0, 21.0, pango::Weight::Bold, rgba(CREAM, 1.0));
        let mut words = vec![self.letters.text(name, style, Some(room))];
        if let Some(sub) = sub.filter(|s| !s.is_empty()) {
            let style = Style::new(13.0, 17.0, pango::Weight::Normal, rgba(CREAM, 0.75));
            words.push(self.letters.text(&sub, style, Some(room)));
        }
        let rtl = self.letters.rtl;
        let art = row(vec![self.rank(rank), art], 0.0, rtl);
        row(vec![art, column(words, 0.0, false, rtl)], 12.0, rtl)
    }

    /// The top album or song, with its cover big.
    fn top_one(&self, title: &str, top: &Top, art: Art, w: f32, wide: bool) -> Piece {
        let w = Self::half(w, wide);
        let title = self.title(title, w);
        let cover = picture(art, 240.0, 12.0, 20.0, NOTE, self.look.no_picture()).pop(0.3);
        let mut words = vec![self.big(&top.name, 38.0, self.loud(), w).reveal(0.7)];
        words.extend(top.artist.as_deref().map(|a| self.line(a, w, true).reveal(0.9)));
        words.extend(top.plays.map(|n| self.line(&plays(n), w, false).reveal(1.1).top(4.0)));
        let (first, second) = if wide {
            let spare = (w - cover.w) / 2.0;
            words.insert(0, title.pad([0.0, 0.0, 0.0, 10.0]));
            (cover.pad([spare, 0.0, spare, 0.0]), self.middle(words))
        } else {
            (self.middle(vec![title, cover.top(22.0)]), self.middle(words))
        };
        self.halves(wide, 22.0, first, second)
    }

    /// Five, four, three, two, each a beat apart, towards number one, which has the next page.
    fn countdown(&self, w: f32) -> Piece {
        let (rest, rtl) = (&self.stats.top_songs[1..], self.letters.rtl);
        let mark = Style { colour: rgba(self.look.ink, 1.0), ..Style::black(26.0) }.centred();
        let mark = self.letters.text("?", mark, Some(46.0));
        let loud = self.loud();
        let tile = Piece::new(46.0, 46.0, move |s, _| {
            let all = graphene::Rect::new(0.0, 0.0, 46.0, 46.0);
            s.push_rounded_clip(&gsk::RoundedRect::from_rect(all, 6.0));
            s.append_color(&loud, &all);
            s.pop();
            mark.draw_at(s, 0.0, (46.0 - mark.h) / 2.0, 0.0);
        });
        let tile = Piece::new(46.0, 46.0, move |s, t| {
            s.save();
            tile.about(s, 0.0, 1.0 + 0.08 * (t * 3.0).sin().abs());
            tile.draw(s, t);
            s.restore();
        });
        let mut rows = vec![row(vec![self.rank(1), tile], 0.0, rtl).reveal(0.5 + rest.len() as f32 * 1.2)];
        for (i, s) in rest.iter().enumerate() {
            let sub: Vec<String> = [s.artist.clone(), s.plays.map(plays)].into_iter().flatten().collect();
            let art = picture(
                self.art(&song_key(s.id.as_deref().unwrap_or_default())),
                46.0,
                6.0,
                0.0,
                NOTE,
                self.look.no_picture(),
            );
            let line = self.top_row(i + 2, &s.name, Some(sub.join(" · ")), art, w);
            rows.push(line.reveal(0.5 + (rest.len() - 1 - i) as f32 * 1.2));
        }
        self.middle(vec![self.title(tr!(wrapped_your_songs), w), Piece::space(24.0), column(rows, 14.0, false, rtl)])
    }
}

/// The cover of the first of `songs` that's by them, for one without a picture of their own.
pub fn song_by<'a>(songs: &'a [Song], t: &Top) -> Option<&'a str> {
    let same =
        |s: &&Song| (t.id.is_some() && s.artist_id == t.id) || s.artist_line().to_lowercase() == t.name.to_lowercase();
    songs.iter().find(same)?.cover_art.as_deref()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hours_and_the_best_month() {
        seidr_i18n::in_language("en", || {
            assert_eq!(hours(120), None);
            assert!(hours(21_600).is_some_and(|h| h.contains("359")));
        });
        assert_eq!(best(&[(1, 3), (2, 9), (3, 9)]), Some((2, 9)));
        assert_eq!(best(&[]), None);
    }
}
