//! Now Playing's covers, side by side: dragged, they follow the finger, and the song whose cover comes to rest plays. When
//! the song changes any other way they slide there themselves, a cover at a time however many songs share it, and a further
//! change on the way carries on from where they are. Which covers go past is `seidr_core::art_pages`.

use std::{
    cell::{Cell, OnceCell, RefCell},
    time::{Duration, Instant},
};

use adw::{prelude::*, subclass::prelude::*};
use gtk::{glib, graphene, gsk};
use seidr_core::art_pages::{self, ArtPage, QueuedArt, Slide};

use super::cover::Cover;

type Picture = Box<dyn Fn(Option<&str>, &Cover)>;
type Skip = Box<dyn Fn(&str)>;

/// As long as the colours take (`TintedPage`).
pub const SLIDE_MS: u32 = 1320;
const SPACING: f64 = 24.0;
/// A swipe's song that the player hasn't gone to by then isn't coming.
const GIVEN_UP: Duration = Duration::from_secs(2);

mod imp {
    use super::*;

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub enum Moving {
        #[default]
        No,
        /// To a song that started some other way.
        ByItself,
        /// With a finger, or settling after one.
        BySwipe,
    }

    #[derive(Default)]
    pub struct CoverPager {
        pub queue: RefCell<Vec<QueuedArt>>,
        pub current: Cell<usize>,
        pub pages: RefCell<Vec<(ArtPage, Cover)>>,
        /// Which page is in the middle, and how far towards the next.
        pub at: Cell<f64>,
        pub moving: Cell<Moving>,
        pub animation: RefCell<Option<adw::TimedAnimation>>,
        pub tracker: OnceCell<adw::SwipeTracker>,
        /// The place in the queue a swipe has asked for.
        pub asked: RefCell<Option<(String, Instant)>>,
        pub picture: OnceCell<Picture>,
        pub skip: OnceCell<Skip>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for CoverPager {
        const NAME: &'static str = "SeidrCoverPager";
        type Type = super::CoverPager;
        type ParentType = gtk::Widget;
        type Interfaces = (adw::Swipeable,);

        fn class_init(class: &mut Self::Class) {
            // The title beside it says what's playing, and the buttons skip.
            class.set_accessible_role(gtk::AccessibleRole::Presentation);
        }
    }

    impl ObjectImpl for CoverPager {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_overflow(gtk::Overflow::Hidden);
            let tracker = adw::SwipeTracker::new(&*obj);
            tracker.set_allow_mouse_drag(true);
            tracker.set_reversed(obj.direction() == gtk::TextDirection::Rtl);
            tracker.connect_begin_swipe(glib::clone!(
                #[weak]
                obj,
                move |_| obj.taken()
            ));
            tracker.connect_update_swipe(glib::clone!(
                #[weak]
                obj,
                move |_, to| obj.imp().put(to)
            ));
            tracker.connect_end_swipe(glib::clone!(
                #[weak]
                obj,
                move |_, _, to| obj.settle_at(to)
            ));
            self.tracker.set(tracker).ok();
        }

        fn dispose(&self) {
            self.animation.take();
            for (_, cover) in self.pages.take() {
                cover.unparent();
            }
        }
    }

    impl WidgetImpl for CoverPager {
        fn measure(&self, _: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            (0, for_size.max(0), -1, -1)
        }

        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn size_allocate(&self, width: i32, height: i32, _: i32) {
            let side = width.min(height);
            let step = f64::from(width) + SPACING;
            let way = if self.obj().direction() == gtk::TextDirection::Rtl { -1.0 } else { 1.0 };
            for (i, (_, cover)) in self.pages.borrow().iter().enumerate() {
                let x = (i as f64 - self.at.get()) * step * way;
                let seen = side > 0 && x.abs() < step;
                cover.set_child_visible(seen);
                if seen {
                    // GTK insists on a cover being asked first.
                    cover.measure(gtk::Orientation::Horizontal, -1);
                    let x = x + f64::from(width - side) / 2.0;
                    let to = graphene::Point::new(x as f32, (height - side) as f32 / 2.0);
                    cover.allocate(side, side, -1, Some(gsk::Transform::new().translate(&to)));
                }
            }
        }
    }

    impl SwipeableImpl for CoverPager {
        fn cancel_progress(&self) -> f64 {
            self.at.get().round()
        }

        fn distance(&self) -> f64 {
            f64::from(self.obj().width()) + SPACING
        }

        fn progress(&self) -> f64 {
            self.at.get()
        }

        fn snap_points(&self) -> Vec<f64> {
            (0..self.pages.borrow().len()).map(|i| i as f64).collect()
        }
    }

    impl CoverPager {
        pub fn put(&self, at: f64) {
            self.at.set(at);
            self.obj().queue_allocate();
        }
    }
}

use imp::Moving;

glib::wrapper! {
    pub struct CoverPager(ObjectSubclass<imp::CoverPager>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, adw::Swipeable;
}

impl CoverPager {
    /// `picture` puts a cover (by its id) on a [`Cover`], now or when it's loaded. `skip` plays the song with a key, when
    /// somebody swipes to it.
    pub fn new(picture: impl Fn(Option<&str>, &Cover) + 'static, skip: impl Fn(&str) + 'static) -> Self {
        let pager: Self = glib::Object::new();
        pager.imp().picture.set(Box::new(picture)).ok();
        pager.imp().skip.set(Box::new(skip)).ok();
        pager
    }

    /// The queue changed, or another song started. `at_once`: nobody was looking, so there's nothing to slide.
    pub fn show(&self, queue: Vec<QueuedArt>, current: usize, at_once: bool) {
        let imp = self.imp();
        imp.queue.replace(queue);
        imp.current.set(current);
        // While somebody has hold of it, nothing else moves it.
        if imp.moving.get() == Moving::BySwipe {
            return;
        }
        let there = imp.queue.borrow().get(current).map(|song| song.key.clone());
        let waiting = imp.asked.borrow().as_ref().is_some_and(|(key, _)| Some(key) != there.as_ref());
        if !waiting {
            imp.asked.take();
            self.catch_up(at_once);
        }
    }

    /// Goes to the current song's cover.
    fn catch_up(&self, at_once: bool) {
        let imp = self.imp();
        let (at, moving) = (imp.at.get(), imp.moving.get() != Moving::No);
        let shown = imp.pages.borrow().get(at.round() as usize).map(|(page, _)| page.clone());
        let slide = match shown.filter(|_| !at_once && self.is_mapped()) {
            Some(shown) => art_pages::slide(&imp.queue.borrow(), &shown, imp.current.get(), moving),
            None => Slide::Jump,
        };
        let Slide::Step { pages, from, to } = slide else { return self.rest() };
        // One more either side, for a swipe that takes over on the way.
        let first = from.min(to).saturating_sub(1);
        let last = (from.max(to) + 1).min(pages.len() - 1);
        self.fill(pages[first..=last].to_vec(), (from - first) as f64 + at - at.round());
        imp.moving.set(Moving::ByItself);
        self.animate((to - first) as f64, SLIDE_MS, |pager| pager.rest());
    }

    fn animate(&self, to: f64, ms: u32, then: fn(&Self)) {
        let target = adw::CallbackAnimationTarget::new(glib::clone!(
            #[weak(rename_to = pager)]
            self,
            move |at| pager.imp().put(at)
        ));
        let animation = adw::TimedAnimation::new(self, self.imp().at.get(), to, ms, target);
        animation.set_easing(adw::Easing::EaseOutCubic);
        animation.connect_done(glib::clone!(
            #[weak(rename_to = pager)]
            self,
            move |_| then(&pager)
        ));
        self.stop();
        self.imp().animation.replace(Some(animation.clone()));
        animation.play();
    }

    fn stop(&self) {
        if let Some(animation) = self.imp().animation.take() {
            animation.pause();
        }
    }

    /// The song before, this one and the one after: all a swipe can reach.
    fn rest(&self) {
        let imp = self.imp();
        self.stop();
        imp.moving.set(Moving::No);
        let all = art_pages::track_pages(&imp.queue.borrow());
        let current = imp.current.get().min(all.len().saturating_sub(1));
        let first = current.saturating_sub(1);
        self.fill(all.into_iter().skip(first).take(current + 2 - first).collect(), (current - first) as f64);
    }

    fn fill(&self, pages: Vec<ArtPage>, at: f64) {
        let imp = self.imp();
        if !imp.pages.borrow().iter().map(|(page, _)| page).eq(&pages) {
            let mut old = imp.pages.take();
            let new = pages
                .into_iter()
                .map(|page| {
                    // The covers already up stay, so nothing blinks.
                    let same = |by_key: bool| {
                        old.iter().position(|(p, _)| p.art == page.art && (!by_key || p.key == page.key))
                    };
                    if let Some(i) = same(true).or_else(|| same(false)) {
                        return (page, old.remove(i).1);
                    }
                    let cover = Cover::new(0);
                    cover.add_css_class("big");
                    cover.set_parent(self);
                    if let Some(picture) = imp.picture.get() {
                        picture(page.cover.as_deref(), &cover);
                    }
                    (page, cover)
                })
                .collect();
            for (_, cover) in old {
                cover.unparent();
            }
            imp.pages.replace(new);
        }
        imp.put(at);
    }

    /// Somebody has hold of it.
    fn taken(&self) {
        self.stop();
        self.imp().moving.set(Moving::BySwipe);
    }

    fn settle_at(&self, to: f64) {
        let far = (to - self.imp().at.get()).abs().min(1.0);
        self.animate(to, 150 + (250.0 * far) as u32, Self::came_to_rest);
    }

    fn came_to_rest(&self) {
        let imp = self.imp();
        imp.moving.set(Moving::No);
        let landed = imp.pages.borrow().get(imp.at.get().round() as usize).map(|(page, _)| page.key.clone());
        let here = imp.queue.borrow().get(imp.current.get()).map(|song| song.key.clone());
        let Some(landed) = landed.filter(|key| Some(key) != here.as_ref()) else { return self.catch_up(false) };
        imp.asked.replace(Some((landed.clone(), Instant::now())));
        glib::timeout_add_local_once(
            GIVEN_UP,
            glib::clone!(
                #[weak(rename_to = pager)]
                self,
                move || {
                    let late = pager.imp().asked.borrow_mut().take_if(|(_, when)| when.elapsed() >= GIVEN_UP).is_some();
                    if late && pager.imp().moving.get() == Moving::No {
                        pager.catch_up(false);
                    }
                }
            ),
        );
        if let Some(skip) = imp.skip.get() {
            skip(&landed);
        }
    }
}
