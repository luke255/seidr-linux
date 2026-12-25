use std::cell::{Cell, OnceCell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{glib, graphene, gsk};
use seidr_core::palette::{Argb, Look, TOP_WASH, Wash};

use super::{ArtLook, Theme, Tint, rgba};

/// From the theme to a cover's colours and back. They come a moment after the page, so they settle in rather than snap.
const PAGE_FADE_MS: u32 = 1200;
/// From one cover's to the next's, as long as the pictures take to slide.
const TRACK_FADE_MS: u32 = 1320;

/// How far down the theme's wash goes, and how strong it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ground {
    #[default]
    Page,
    /// A shorter, weaker one, for one of several panes.
    Pane,
}

impl Ground {
    fn size(self) -> (f32, f32) {
        match self {
            Self::Page => (440.0, 1.0),
            // 70% rather than the usual 80%.
            Self::Pane => (360.0, 0.7 / TOP_WASH as f32),
        }
    }
}

/// What's drawn behind a page. Every part can be part-way between two values, so a fade can turn back at any moment.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Backdrop {
    page: Argb,
    top: Argb,
    /// How strong `top` is: 0 for Neutral and high contrast.
    top_strength: f32,
    art_wash: Argb,
    art_foot: Argb,
    /// How far the art's gradient has faded in over the rest.
    shown: f32,
}

impl Backdrop {
    fn of(theme: &Look, art: Option<&Look>) -> Self {
        let (top, top_strength) = match theme.wash {
            Wash::Top(c) => (c, TOP_WASH as f32),
            _ => (theme.scheme.background, 0.0),
        };
        let art = art.map(|a| (a.top(), a.scheme.background));
        let (art_wash, art_foot) = art.unwrap_or((Argb::BLACK, Argb::BLACK));
        Self {
            page: theme.scheme.background,
            top,
            top_strength,
            art_wash,
            art_foot,
            shown: if art.is_some() { 1.0 } else { 0.0 },
        }
    }

    fn lerp(&self, to: &Self, t: f32) -> Self {
        // While there's no art at one end, the other end's fades in or out as it is.
        let (from_art, to_art) = match (self.shown > 0.0, to.shown > 0.0) {
            (true, false) => (self, self),
            (false, true) => (to, to),
            _ => (self, to),
        };
        Self {
            page: self.page.lerp(to.page, t),
            top: self.top.lerp(to.top, t),
            top_strength: self.top_strength + (to.top_strength - self.top_strength) * t,
            art_wash: from_art.art_wash.lerp(to_art.art_wash, t),
            art_foot: from_art.art_foot.lerp(to_art.art_foot, t),
            shown: self.shown + (to.shown - self.shown) * t,
        }
    }

    fn draw(&self, snapshot: &gtk::Snapshot, width: f32, height: f32, ground: Ground) {
        let all = graphene::Rect::new(0.0, 0.0, width, height);
        let down = |to: f32, stops: &[gsk::ColorStop], area: &graphene::Rect| {
            snapshot.append_linear_gradient(
                area,
                &graphene::Point::new(0.0, 0.0),
                &graphene::Point::new(0.0, to),
                stops,
            );
        };
        if self.shown < 1.0 {
            snapshot.append_color(&rgba(self.page, 1.0), &all);
            if self.top_strength > 0.0 {
                let (depth, part) = ground.size();
                let stop =
                    |at, strength: f32| gsk::ColorStop::new(at, rgba(self.top, self.top_strength * part * strength));
                down(
                    depth,
                    &[stop(0.0, 1.0), stop(0.5, 0.3), stop(1.0, 0.0)],
                    &graphene::Rect::new(0.0, 0.0, width, depth.min(height)),
                );
            }
        }
        if self.shown > 0.0 {
            let [top, middle, foot] = art_gradient(self.art_wash, self.art_foot);
            let stop = |at, c| gsk::ColorStop::new(at, rgba(c, self.shown));
            down(height, &[stop(0.0, top), stop(0.5, middle), stop(1.0, foot)], &all);
        }
    }
}

/// A coloured page's three colours: at the top, half way down and at the foot.
pub fn art_gradient(wash: Argb, foot: Argb) -> [Argb; 3] {
    [wash, foot.lerp(wash, 0.6), foot]
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct TintedPage {
        pub child: RefCell<Option<gtk::Widget>>,
        /// Drawn over the page's colours, under everything else.
        pub behind: RefCell<Option<gtk::Widget>>,
        pub ground: Cell<Ground>,
        /// What it's showing, or on its way to.
        pub art: Cell<Option<ArtLook>>,
        pub(super) from: Cell<Option<Backdrop>>,
        pub(super) to: Cell<Option<Backdrop>>,
        pub progress: Cell<f32>,
        pub tint: RefCell<Option<Tint>>,
        pub followers: RefCell<Vec<glib::WeakRef<gtk::Widget>>>,
        /// Another theme than the app's to stand on.
        pub theme: Cell<Option<Look>>,
        pub fade: OnceCell<adw::TimedAnimation>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TintedPage {
        const NAME: &'static str = "SeidrTintedPage";
        type Type = super::TintedPage;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_layout_manager_type::<gtk::BinLayout>();
        }
    }

    impl ObjectImpl for TintedPage {
        fn constructed(&self) {
            self.parent_constructed();
            let page = self.obj();
            page.set_overflow(gtk::Overflow::Hidden);
            Theme::get().connect_changed(&*page, |page| page.snap(page.art()));
            page.snap(None);
        }

        fn dispose(&self) {
            self.tint.take();
            for child in [self.child.take(), self.behind.take()].into_iter().flatten() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for TintedPage {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let page = self.obj();
            page.backdrop().draw(snapshot, page.width() as f32, page.height() as f32, self.ground.get());
            self.parent_snapshot(snapshot);
        }
    }
}

glib::wrapper! {
    /// One page with its colours behind and in it: the app's theme, or a cover's.
    pub struct TintedPage(ObjectSubclass<imp::TintedPage>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl TintedPage {
    pub fn new(child: &impl IsA<gtk::Widget>) -> Self {
        let page: Self = glib::Object::builder().property("hexpand", true).property("vexpand", true).build();
        child.set_parent(&page);
        page.imp().child.replace(Some(child.clone().upcast()));
        page
    }

    pub fn set_behind(&self, behind: &impl IsA<gtk::Widget>) {
        if let Some(before) = self.imp().behind.replace(Some(behind.clone().upcast())) {
            before.unparent();
        }
        behind.insert_after(self, gtk::Widget::NONE);
    }

    pub fn set_ground(&self, ground: Ground) {
        self.imp().ground.set(ground);
        self.queue_draw();
    }

    /// Shows what the page would be under another theme than the app's. Its widgets need a [`Tint`] of the same.
    pub fn preview(&self, theme: Look) {
        self.imp().theme.set(Some(theme));
        self.snap(self.art());
    }

    fn theme(&self) -> Look {
        self.imp().theme.get().unwrap_or_else(|| Theme::get().look())
    }

    pub fn art(&self) -> Option<ArtLook> {
        self.imp().art.get()
    }

    /// Fades to a cover's colours, or with None back to the theme's. At once on a page that isn't on screen yet, or with
    /// the desktop's animations off.
    pub fn show(&self, art: Option<ArtLook>) {
        if art == self.art() {
            return;
        }
        if !self.is_mapped() {
            return self.snap(art);
        }
        let theme = self.theme();
        let imp = self.imp();
        let from_look = imp.tint.borrow().as_ref().and_then(Tint::look).unwrap_or(theme);
        let (from, had) = (self.backdrop(), imp.art.replace(art));
        let to_look = art.map(|a| a.look(theme.mode));
        self.retint(Some(Tint::between(&from_look, &to_look.unwrap_or(theme))));
        imp.from.set(Some(from));
        imp.to.set(Some(Backdrop::of(&theme, to_look.as_ref())));
        let fade = imp.fade.get_or_init(|| {
            let weak = self.downgrade();
            let target = adw::CallbackAnimationTarget::new(move |p| {
                if let Some(page) = weak.upgrade() {
                    page.advance(p as f32);
                }
            });
            adw::TimedAnimation::new(self, 0.0, 1.0, PAGE_FADE_MS, target)
        });
        let between_covers = had.is_some() && art.is_some();
        fade.set_duration(if between_covers { TRACK_FADE_MS } else { PAGE_FADE_MS });
        fade.set_easing(if between_covers { adw::Easing::EaseOutCubic } else { adw::Easing::EaseInOutSine });
        fade.reset();
        self.advance(0.0);
        fade.play();
    }

    /// The same with no fade.
    pub fn snap(&self, art: Option<ArtLook>) {
        let imp = self.imp();
        if let Some(fade) = imp.fade.get() {
            fade.pause();
        }
        let theme = self.theme();
        let look = art.map(|a| a.look(theme.mode));
        imp.art.set(art);
        imp.from.set(None);
        imp.to.set(Some(Backdrop::of(&theme, look.as_ref())));
        imp.progress.set(1.0);
        // With no cover the theme is inherited from the window, so there's nothing to keep.
        self.retint(look.map(|l| Tint::new(&l)));
        if let Some(tint) = &*imp.tint.borrow() {
            tint.set(Some(1.0));
        }
        self.queue_draw();
    }

    /// Colours a bar that's drawn over this page but isn't in it, for as long as it's there. [`Self::unfollow`] when
    /// another page takes its place.
    pub fn follow(&self, bar: &impl IsA<gtk::Widget>) {
        self.imp().followers.borrow_mut().push(bar.upcast_ref().downgrade());
        if let Some(tint) = &*self.imp().tint.borrow() {
            tint.add(bar);
        }
    }

    pub fn unfollow(&self, bar: &impl IsA<gtk::Widget>) {
        self.imp().followers.borrow_mut().retain(|w| w.upgrade().is_some_and(|w| w != *bar.upcast_ref()));
        if let Some(tint) = &*self.imp().tint.borrow() {
            tint.remove(bar);
        }
    }

    /// Its colours now, part-way through a fade too: to blend a bar between two pages during a swipe, with [`Tint`].
    pub fn look(&self) -> Look {
        self.imp().tint.borrow().as_ref().and_then(Tint::look).unwrap_or_else(|| self.theme())
    }

    /// The colour at the foot of the page now, for what covers it there.
    pub fn foot(&self) -> Argb {
        let now = self.backdrop();
        now.page.lerp(now.art_foot, now.shown)
    }

    fn backdrop(&self) -> Backdrop {
        let imp = self.imp();
        let to = imp.to.get().unwrap_or_else(|| Backdrop::of(&self.theme(), None));
        match imp.from.get() {
            Some(from) if imp.progress.get() < 1.0 => from.lerp(&to, imp.progress.get()),
            _ => to,
        }
    }

    /// Every frame of a fade: the wash moves each time, the styles only on a new step.
    fn advance(&self, p: f32) {
        let imp = self.imp();
        imp.progress.set(p);
        if let Some(tint) = &*imp.tint.borrow() {
            tint.set(if p >= 1.0 && self.art().is_none() { None } else { Some(p) });
        }
        self.queue_draw();
    }

    fn retint(&self, tint: Option<Tint>) {
        let imp = self.imp();
        if let Some(tint) = &tint {
            tint.add(self);
            imp.followers.borrow().iter().filter_map(glib::WeakRef::upgrade).for_each(|w| tint.add(&w));
            tint.set(Some(0.0));
        }
        // The old one goes only now, so nothing is without colours in between.
        drop(imp.tint.replace(tint));
    }
}
