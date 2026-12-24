//! Now Playing's covers, side by side: dragged, it follows the finger and skips to the song it comes to rest on. When the
//! song changes any other way it slides there itself, a cover at a time however many songs share it. Which covers go past is
//! `seidr_core::art_pages`.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use adw::prelude::*;
use gtk::{gdk, glib};
use seidr_core::art_pages::{self, ArtPage, QueuedArt, Slide};

use super::cover::Cover;

type Picture = dyn Fn(Option<&str>, &Cover);

pub struct CoverPager {
    carousel: adw::Carousel,
    queue: RefCell<Vec<QueuedArt>>,
    current: Cell<usize>,
    pages: RefCell<Vec<ArtPage>>,
    /// Which page each child is, and that the pager is moving by itself.
    sliding: Cell<bool>,
    building: Cell<bool>,
    picture: Box<Picture>,
    skip: Box<dyn Fn(usize)>,
}

impl CoverPager {
    /// `picture` puts a cover (by its id) on a [`Cover`], now or when it's loaded. `skip` plays the song at a place in the
    /// queue, when somebody swipes to it.
    pub fn new(picture: impl Fn(Option<&str>, &Cover) + 'static, skip: impl Fn(usize) + 'static) -> Rc<Self> {
        let carousel = adw::Carousel::builder()
            .spacing(24)
            .allow_scroll_wheel(false)
            .reveal_duration(0)
            // The title beside it says what's playing, and the buttons skip.
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        let pager = Rc::new(Self {
            carousel,
            queue: RefCell::default(),
            current: Cell::default(),
            pages: RefCell::default(),
            sliding: Cell::default(),
            building: Cell::default(),
            picture: Box::new(picture),
            skip: Box::new(skip),
        });
        let weak = Rc::downgrade(&pager);
        pager.carousel.connect_page_changed(move |_, at| {
            if let Some(pager) = weak.upgrade() {
                pager.came_to_rest(at as usize);
            }
        });
        pager
    }

    pub fn widget(&self) -> &adw::Carousel {
        &self.carousel
    }

    /// The queue changed, or another song started.
    pub fn show(self: &Rc<Self>, queue: Vec<QueuedArt>, current: usize) {
        let shown = self.shown();
        self.queue.replace(queue);
        let before = self.current.replace(current);
        let slide = shown.map(|shown| art_pages::slide(&self.queue.borrow(), &shown, current));
        match slide {
            Some(Slide::Step { pages, from, to }) if self.carousel.is_mapped() => {
                self.sliding.set(true);
                let (first, last) = (from.min(to), from.max(to));
                self.fill(pages[first..=last].to_vec(), from - first);
                // The pages need their sizes before it can slide between them.
                let weak = Rc::downgrade(self);
                glib::idle_add_local_once(move || {
                    if let Some(pager) = weak.upgrade()
                        && pager.sliding.get()
                    {
                        pager.carousel.scroll_to(&pager.carousel.nth_page((to - first) as u32), true);
                    }
                });
            }
            _ if before == current && !self.pages.borrow().is_empty() && self.at_rest_is_right() => {}
            _ => self.rest(),
        }
    }

    fn shown(&self) -> Option<ArtPage> {
        self.pages.borrow().get(self.carousel.position().round() as usize).cloned()
    }

    fn resting(&self) -> (Vec<ArtPage>, usize) {
        let pages = art_pages::track_pages(&self.queue.borrow());
        let current = self.current.get().min(pages.len().saturating_sub(1));
        let first = current.saturating_sub(1);
        (pages.into_iter().skip(first).take(current + 2 - first).collect(), current - first)
    }

    fn at_rest_is_right(&self) -> bool {
        *self.pages.borrow() == self.resting().0
    }

    /// The song before, this one and the one after: all a swipe can reach.
    fn rest(&self) {
        self.sliding.set(false);
        let (pages, at) = self.resting();
        self.fill(pages, at);
    }

    fn fill(&self, pages: Vec<ArtPage>, at: usize) {
        self.building.set(true);
        // The covers already up keep their pictures, so nothing blinks.
        let pictures: Vec<(String, Option<gdk::Paintable>)> = self
            .pages
            .borrow()
            .iter()
            .zip(0..self.carousel.n_pages())
            .filter_map(|(page, i)| {
                Some((page.art.clone(), self.carousel.nth_page(i).downcast_ref::<Cover>()?.paintable()))
            })
            .collect();
        while self.carousel.n_pages() > 0 {
            self.carousel.remove(&self.carousel.nth_page(0));
        }
        for page in &pages {
            let cover = Cover::new(0);
            cover.set_valign(gtk::Align::Center);
            cover.set_hexpand(true);
            cover.add_css_class("big");
            if let Some((_, picture)) = pictures.iter().find(|(art, picture)| *art == page.art && picture.is_some()) {
                cover.set_paintable(picture.clone());
            } else {
                (self.picture)(page.cover.as_deref(), &cover);
            }
            self.carousel.append(&cover);
        }
        self.pages.replace(pages);
        if self.carousel.n_pages() > at as u32 {
            self.carousel.scroll_to(&self.carousel.nth_page(at as u32), false);
        }
        self.building.set(false);
    }

    fn came_to_rest(&self, at: usize) {
        if self.building.get() {
            return;
        }
        if self.sliding.get() {
            self.rest();
            return;
        }
        let Some(land) = self.pages.borrow().get(at).map(|page| page.land) else { return };
        if land != self.current.replace(land) {
            self.rest();
            (self.skip)(land);
        }
    }
}
