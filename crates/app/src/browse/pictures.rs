//! Covers from the server, ready to draw. The engine keeps the files; the last few that were drawn are kept here, so
//! scrolling back doesn't show them coming in again. A Wrapped!'s isn't the server's: it's drawn (`wrapped::cover`).

use std::{cell::RefCell, collections::VecDeque, rc::Rc};

use gtk::{gdk, gio, glib, graphene, prelude::*};
use seidr_core::server::Error;

use super::{Held, go};
use crate::{
    backend,
    page::Page,
    theme,
    widgets::{cover::Cover, item::Picture},
    wrapped::cover::{YearCover, year},
};

/// Few sizes, so one picture is seldom fetched twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Row,
    Card,
    Page,
    /// Now Playing's.
    Playing,
    Full,
}

impl Size {
    pub fn px(self) -> u32 {
        match self {
            Size::Row => 120,
            Size::Card if sharp() => 600,
            Size::Card => 300,
            Size::Page => 600,
            Size::Playing if !sharp() => theme::READ_AT,
            Size::Playing | Size::Full => 1600,
        }
    }
}

/// Whether there's a screen with more dots than that.
fn sharp() -> bool {
    let monitors = gdk::Display::default().map(|d| d.monitors());
    monitors.is_some_and(|m| m.iter::<gdk::Monitor>().flatten().any(|m| m.scale() > 1.5))
}

/// How much of them, decoded: about a thousand rows' or two hundred cards'.
const MOST: usize = 64 * 1024 * 1024;

struct Drawn {
    id: String,
    px: u32,
    texture: gdk::Texture,
}

fn weight(t: &gdk::Texture) -> usize {
    t.width() as usize * t.height() as usize * 4
}

thread_local!(static DRAWN: RefCell<VecDeque<Drawn>> = const { RefCell::new(VecDeque::new()) });

/// Somebody else is using the app: the same id on another server is another picture.
pub fn forget() {
    DRAWN.take();
}

fn drawn(id: &str, px: u32) -> Option<gdk::Texture> {
    DRAWN.with_borrow_mut(|all| {
        let it = all.iter().rposition(|d| d.px == px && d.id == id).and_then(|i| all.remove(i))?;
        let texture = it.texture.clone();
        all.push_back(it);
        Some(texture)
    })
}

fn keep(id: &str, px: u32, texture: &gdk::Texture) {
    DRAWN.with_borrow_mut(|all| {
        all.push_back(Drawn { id: id.to_owned(), px, texture: texture.clone() });
        let mut held: usize = all.iter().map(|d| weight(&d.texture)).sum();
        while held > MOST {
            held -= all.pop_front().map_or(held, |d| weight(&d.texture));
        }
    });
}

/// The picture's file, still encoded.
pub async fn file(id: &str, px: u32) -> Result<glib::Bytes, Error> {
    let Ok(engine) = backend::engine() else { return Err(Error::Hidden) };
    let (library, id) = (engine.library.clone(), id.to_owned());
    let bytes = engine.spawn(async move { library.cover(&id, px).await });
    drop(engine);
    Ok(glib::Bytes::from_owned(bytes.await?))
}

async fn fetch(id: &str, px: u32) -> Result<gdk::Texture, Error> {
    let file = file(id, px).await?;
    match gio::spawn_blocking(move || gdk::Texture::from_bytes(&file)).await {
        Ok(Ok(texture)) => {
            keep(id, px, &texture);
            Ok(texture)
        }
        // It'd be no better another time.
        _ => Err(Error::Hidden),
    }
}

/// `get` until it works, trying again each time the server's back within reach. None: there's no such thing.
pub async fn persist<T, F: Future<Output = Result<T, Error>>>(get: impl Fn() -> F) -> Option<T> {
    let mut status = backend::engine().ok()?.status.watch();
    loop {
        let returns = status.borrow_and_update().returns;
        match get().await {
            Ok(got) => return Some(got),
            Err(e) if e.gone() || e == Error::AccountChanged => return None,
            Err(_) => {}
        }
        while status.borrow_and_update().returns == returns {
            status.changed().await.ok()?;
        }
    }
}

/// For an [`Item`](crate::widgets::item::Item).
pub fn of(id: &str, size: Size) -> Picture {
    if let Some(year) = year(id) {
        return Rc::new(move |item| item.set_cover(Some(YearCover::new(year))));
    }
    let id: Rc<str> = id.into();
    Rc::new(move |item| {
        if let Some(texture) = drawn(&id, size.px()) {
            item.set_cover(Some(texture));
            return;
        }
        let (weak, id) = (item.downgrade(), id.clone());
        item.keep_fetching(go(async move {
            let texture = persist(|| fetch(&id, size.px())).await;
            if let (Some(item), Some(texture)) = (weak.upgrade(), texture) {
                item.set_cover(Some(texture));
            }
        }));
    })
}

/// Tells `f` when it's here: at once, if it was drawn lately.
pub fn get(id: &str, size: Size, f: impl FnOnce(Option<gdk::Texture>) + 'static) -> Held {
    let there = drawn(id, size.px());
    let id = id.to_owned();
    go(async move {
        f(match there {
            Some(texture) => Some(texture),
            None => persist(|| fetch(&id, size.px())).await,
        });
    })
}

/// Shows these in `cover`: one, or four in a square. What was there stays until they're in.
pub fn fill(cover: &Cover, ids: &[String], size: Size) -> Held {
    if let Some(year) = ids.first().and_then(|id| year(id)) {
        cover.set_paintable(Some(YearCover::new(year)));
        return go(async {});
    }
    let (cover, ids) = (cover.downgrade(), ids.to_vec());
    go(async move {
        let each = if ids.len() == 4 { Size::Card } else { size };
        let mut textures = vec![];
        for id in &ids {
            let there = drawn(id, each.px());
            let Some(texture) = (match there {
                Some(texture) => Some(texture),
                None => persist(|| fetch(id, each.px())).await,
            }) else {
                continue;
            };
            textures.push(texture);
        }
        if let Some(cover) = cover.upgrade() {
            cover.set_paintable(match textures.len() {
                0 => None,
                4 => four(&textures),
                _ => textures.first().map(|t| t.clone().upcast::<gdk::Paintable>()),
            });
        }
    })
}

/// The page's copy at once, and the largest over it when that's come.
pub fn show_large(cover: &Cover, ids: &[String]) -> Held {
    let page = fill(cover, ids, Size::Page);
    let [id] = ids else { return page };
    if year(id).is_some() {
        return page;
    }
    let (cover, id) = (cover.downgrade(), id.clone());
    go(async move {
        let _page = page;
        let texture = persist(|| fetch(&id, Size::Full.px())).await;
        if let (Some(cover), Some(texture)) = (cover.upgrade(), texture) {
            cover.set_paintable(Some(texture));
        }
    })
}

/// The colours of a cover, given to `page` when they're known.
pub fn colour(page: &Page, id: &str) -> Option<Held> {
    if let Some(look) = theme::cached(id) {
        page.tinted().show(Some(look));
        return None;
    }
    let (page, id) = (page.downgrade(), id.to_owned());
    Some(go(async move {
        let file = persist(|| file(&id, theme::READ_AT)).await;
        let look = match file {
            Some(file) => theme::read_cover(&id, file).await.ok(),
            None => None,
        };
        if let (Some(page), Some(look)) = (page.upgrade(), look) {
            page.tinted().show(Some(look));
        }
    }))
}

fn four(textures: &[gdk::Texture]) -> Option<gdk::Paintable> {
    let snapshot = gtk::Snapshot::new();
    for (i, texture) in textures.iter().enumerate() {
        let (x, y) = ((i % 2) as f32 * 300.0, (i / 2) as f32 * 300.0);
        // Cropped to its square, as anywhere.
        let (w, h) = (texture.width() as f32, texture.height() as f32);
        let scale = 300.0 / w.min(h);
        let (w, h) = (w * scale, h * scale);
        snapshot.push_clip(&graphene::Rect::new(x, y, 300.0, 300.0));
        let at = graphene::Rect::new(x + (300.0 - w) / 2.0, y + (300.0 - h) / 2.0, w, h);
        snapshot.append_scaled_texture(texture, gtk::gsk::ScalingFilter::Trilinear, &at);
        snapshot.pop();
    }
    snapshot.to_paintable(Some(&graphene::Size::new(600.0, 600.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_ones_drawn_are_kept_up_to_a_size() {
        let big = |shade: u8| {
            let pixels = glib::Bytes::from_owned(vec![shade; 1024 * 1024 * 3]);
            gdk::MemoryTexture::new(1024, 1024, gdk::MemoryFormat::R8g8b8, &pixels, 1024 * 3).upcast::<gdk::Texture>()
        };
        for i in 0..20 {
            keep(&i.to_string(), 600, &big(i));
            assert!(drawn("0", 600).is_some(), "it's used all the time");
        }
        assert!(drawn("19", 600).is_some() && drawn("1", 600).is_none() && drawn("19", 300).is_none());
        forget();
        assert!(drawn("0", 600).is_none());
    }
}
