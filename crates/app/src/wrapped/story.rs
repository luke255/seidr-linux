//! The story: a page at a time, by itself or by a click (the right side goes on, the left third back, holding waits) or the
//! arrow keys. It's made each time it's opened, over everything but Now Playing and the queue, and goes when it's closed.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::{gdk, glib, graphene, gsk, subclass::prelude::*};
use seidr_core::{
    server::model::{Playlist, Song},
    wrapped::{
        Page, Wrapped,
        scene::Scene,
        year::{CREAM, Look, look},
    },
};
use seidr_i18n::tr;

use super::{
    Moving, card,
    pages::{self, ALBUM, Arts, Pages, artist_key, song_by, song_key},
    paint::Backdrop,
    reader,
    text::Piece,
    text_scale,
};
use crate::{
    backend,
    browse::{Held, follow as keep_up, go, pictures},
    now_playing::Awake,
    picture_card::{CardView, Drawn, share_button},
    sheets::Layer,
    theme::rgba,
    window::Window,
};

/// A page's clock long past everything's entrance.
const STILL: f32 = 60.0;
/// The backdrop's, and the pages'.
const CROSS: f32 = 0.35;
const OUT: f32 = 0.15;
const IN: (f32, f32) = (0.1, 0.25);
/// A press this long only waited.
const HELD: i64 = 400_000;
/// The bars along the top, with the room around them.
const BARS: f32 = 23.0;

thread_local! {
    static OPEN: RefCell<Option<Rc<Story>>> = const { RefCell::new(None) };
    static RULES: RefCell<HashMap<String, gtk::CssProvider>> = RefCell::default();
}

/// `body` for `.class`: a year's colours, which are worked out. Once each.
pub fn rule(class: &str, body: &str) {
    RULES.with_borrow_mut(|rules| {
        if rules.contains_key(class) {
            return;
        }
        let provider = gtk::CssProvider::new();
        provider.load_from_string(&format!(".{class} {{ {body} }}"));
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 2,
            );
        }
        rules.insert(class.to_owned(), provider);
    });
}

mod imp {
    use super::*;

    pub struct Show {
        pub look: Arc<Look>,
        pub pages: Vec<Page>,
        pub art: Pages,
        pub scenes: HashMap<Page, Backdrop>,
    }

    /// Every page but what's on the last: the backdrop, the bars and the words.
    #[derive(Default)]
    pub struct Canvas {
        pub show: OnceCell<Show>,
        pub at: Cell<usize>,
        /// Seconds into this page, and into the story.
        pub clock: Cell<f32>,
        pub running: Cell<f32>,
        /// The page it came from, and how long ago.
        pub from: Cell<Option<(usize, f32)>>,
        /// How much of the top is somebody else's.
        pub above: Cell<f32>,
        pub laid: RefCell<HashMap<usize, (i32, i32, Piece, f32)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Canvas {
        const NAME: &'static str = "SeidrStoryCanvas";
        type Type = super::Canvas;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("story-pages");
            class.set_accessible_role(gtk::AccessibleRole::Button);
        }
    }

    impl ObjectImpl for Canvas {}

    impl WidgetImpl for Canvas {
        fn size_allocate(&self, _: i32, _: i32, _: i32) {
            self.laid.take();
        }

        fn snapshot(&self, s: &gtk::Snapshot) {
            let Some(show) = self.show.get() else { return };
            let (w, h) = (self.obj().width() as f32, self.obj().height() as f32);
            let (at, clock, t) = (self.at.get(), self.clock.get(), self.running.get());
            let from = self.from.get();
            let scene = |i: usize, clock: f32| {
                if let Some(scene) = show.pages.get(i).and_then(|p| show.scenes.get(p)) {
                    scene.draw(s, w, h, clock / 1.1, t);
                }
            };
            match from.filter(|(_, since)| *since < CROSS) {
                Some((before, since)) => {
                    s.push_cross_fade((since / CROSS).into());
                    scene(before, STILL);
                    s.pop();
                    scene(at, clock);
                    s.pop();
                }
                None => scene(at, clock),
            }
            self.bars(s, w);
            let faded = |i: usize, clock: f32, alpha: f32| {
                if alpha >= 1.0 {
                    self.words(s, i, clock, w, h);
                } else if alpha > 0.0 {
                    s.push_opacity(alpha.into());
                    self.words(s, i, clock, w, h);
                    s.pop();
                }
            };
            // One on its way out stays as it finished.
            if let Some((before, since)) = from {
                faded(before, STILL, 1.0 - since / OUT);
            }
            faded(at, clock, self.obj().shown());
        }
    }

    impl Canvas {
        /// One bar for each page: past ones full, this one filling.
        fn bars(&self, s: &gtk::Snapshot, w: f32) {
            let Some(show) = self.show.get() else { return };
            let n = show.pages.len();
            let each = (w - 32.0 - 4.0 * (n as f32 - 1.0)) / n as f32;
            let rtl = self.obj().direction() == gtk::TextDirection::Rtl;
            for (i, page) in show.pages.iter().enumerate() {
                let x = 16.0 + i as f32 * (each + 4.0);
                let x = if rtl { w - x - each } else { x };
                let bar = |part: f32, alpha: f32| {
                    let wide = each * part;
                    let place = graphene::Rect::new(if rtl { x + each - wide } else { x }, 10.0, wide, 3.0);
                    s.push_rounded_clip(&gsk::RoundedRect::from_rect(place, 1.5));
                    s.append_color(&rgba(CREAM, alpha), &place);
                    s.pop();
                };
                bar(1.0, 0.3);
                let full = match i.cmp(&self.at.get()) {
                    std::cmp::Ordering::Less => 1.0,
                    std::cmp::Ordering::Equal => (self.clock.get() / pages::seconds(*page)).clamp(0.0, 1.0),
                    std::cmp::Ordering::Greater => 0.0,
                };
                if full > 0.0 {
                    bar(full, 1.0);
                }
            }
        }

        fn words(&self, s: &gtk::Snapshot, i: usize, clock: f32, w: f32, h: f32) {
            let Some(show) = self.show.get() else { return };
            let above = self.above.get();
            let (width, height) = (w, (h - above).max(1.0));
            let size = (width as i32, height as i32);
            let mut laid = self.laid.borrow_mut();
            let ready = laid.get(&i).is_some_and(|(w, h, ..)| (*w, *h) == size);
            if !ready {
                let (piece, fit) = show.art.lay_out(show.pages[i], width, height);
                laid.insert(i, (size.0, size.1, piece, fit));
            }
            let Some((_, _, piece, fit)) = laid.get(&i) else { return };
            s.save();
            s.translate(&graphene::Point::new((width - piece.w * fit) / 2.0, above + (height - piece.h * fit) / 2.0));
            s.scale(*fit, *fit);
            piece.draw(s, clock);
            s.restore();
        }
    }
}

glib::wrapper! {
    pub struct Canvas(ObjectSubclass<imp::Canvas>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Canvas {
    /// How far this page has faded in.
    fn shown(&self) -> f32 {
        match self.imp().from.get() {
            Some((_, since)) => ((since - IN.0) / IN.1).clamp(0.0, 1.0),
            None => 1.0,
        }
    }
}

struct Story {
    window: glib::WeakRef<Window>,
    canvas: Canvas,
    look: Arc<Look>,
    pages: Vec<Page>,
    /// The first of the top songs, whose page has it playing.
    first: Option<String>,
    arts: Arts,
    stats: seidr_core::wrapped::Stats,
    /// The last page: the card, and what to do with it.
    summary: gtk::Box,
    card: CardView,
    wide: Cell<Option<bool>>,
    share: OnceCell<gtk::MenuButton>,
    held: Cell<bool>,
    /// Nothing moves, or nothing turns.
    still: bool,
    reader: Cell<bool>,
    moving: OnceCell<Rc<Moving>>,
    awake: Awake,
    keeps: RefCell<Vec<Held>>,
    suspended: Cell<Option<glib::SignalHandlerId>>,
}

/// Its playlist as fetched. Nothing happens if one's on.
pub fn open(window: &Window, wrapped: &Wrapped, playlist: &Playlist) {
    let Ok(engine) = backend::engine() else { return };
    if OPEN.with_borrow(Option::is_some) {
        return;
    }
    let songs = &playlist.entry;
    let stats = wrapped.stats_for(songs, engine.kids.current().as_deref());
    let (year, pages) = (i32::from(wrapped.year), stats.pages());
    let look = look(year);
    let arts = Arts::default();
    let canvas: Canvas =
        glib::Object::builder().property("focusable", true).property("hexpand", true).property("vexpand", true).build();
    let scenes = pages.iter().map(|&p| {
        let confetti = if p == Page::Summary { 50 } else { 24 };
        (p, Backdrop::new(Scene::of(p), year, confetti))
    });
    let show = imp::Show {
        look: look.clone(),
        scenes: scenes.collect(),
        art: Pages::new(look.clone(), stats.clone(), arts.clone(), text_scale(window)),
        pages: pages.clone(),
    };
    let last = stats.top_songs.last().and_then(|t| t.id.clone());
    let first = stats.top_songs.first().and_then(|t| t.id.clone());
    canvas.imp().show.set(show).ok();

    let summary = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(14).visible(false).build();
    let story = Rc::new(Story {
        window: window.downgrade(),
        canvas,
        look,
        pages,
        first,
        arts,
        stats,
        summary,
        card: CardView::new(),
        wide: Cell::default(),
        share: OnceCell::new(),
        held: Cell::default(),
        still: !adw::is_animations_enabled(window),
        reader: Cell::default(),
        moving: OnceCell::new(),
        awake: Awake::default(),
        keeps: RefCell::default(),
        suspended: Cell::default(),
    });
    let view = story.build(&wrapped.playlist.name, window);
    story.listen();
    story.fetch(songs);
    window.set_sheet(Layer::Story, &view, &story.canvas);
    // What's said shows over the card, not over Share and Done. After the sheet's own, which would come first.
    story.summary.prepend(&window.toasts().over(&story.card));
    story.turn(0);
    story.canvas.imp().from.set(None);
    OPEN.set(Some(story.clone()));
    window.open_sheet(Layer::Story);
    if window.top_sheet().is_none() {
        // There's nowhere for it: somebody's signed out meanwhile.
        return end();
    }
    story.awake.set(window, true);
    // From the last of the top songs, until the first one's page.
    engine.story.open(songs, last.as_deref());
    engine.story.hold(window.is_suspended());
}

/// Once, for each window: a story that's been closed, however that was, ends.
pub fn follow(window: &Window) {
    let weak = window.downgrade();
    window.connect_sheets_changed(move || {
        let open = weak.upgrade().is_some_and(|w| w.is_sheet_open(Layer::Story));
        if !open {
            end();
        }
    });
}

fn end() {
    let Some(story) = OPEN.take() else { return };
    story.keeps.take();
    if let Some(window) = story.window.upgrade() {
        story.awake.set(&window, false);
        if let Some(handler) = story.suspended.take() {
            window.disconnect(handler);
        }
    }
    if let Ok(engine) = backend::engine() {
        engine.story.close();
    }
}

impl Story {
    fn page(&self) -> Page {
        self.pages[self.canvas.imp().at.get()]
    }

    fn build(self: &Rc<Self>, name: &str, window: &Window) -> gtk::Widget {
        let year = format!("story-{}", self.look.year);
        let css = |c: crate::theme::Argb| {
            let [_, r, g, b] = c.channels();
            format!("rgb({r} {g} {b})")
        };
        let (loud, ink, cream) = (css(self.look.loud()), css(self.look.ink), css(CREAM));
        rule(
            &year,
            &format!(
                "background-color: {}; color: {cream}; --accent-bg-color: {loud}; --accent-fg-color: {ink}; \
                 --accent-color: {loud}; --window-fg-color: {cream}; --view-fg-color: {cream}; \
                 --headerbar-fg-color: {cream}; --popover-bg-color: {}; --popover-fg-color: {cream};",
                css(self.look.ground),
                css(self.look.card),
            ),
        );

        let title = gtk::Label::builder()
            .label(name)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["story-title"])
            .build();
        // What's bare of it moves the window.
        let bare = gtk::WindowHandle::builder().child(&title).hexpand(true).build();
        let sound =
            gtk::ToggleButton::builder().css_classes(["flat", "circular"]).tooltip_text(tr!(wrapped_music)).build();
        let close = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text(tr!(common_close))
            .css_classes(["flat", "circular"])
            .build();
        let top = gtk::Box::builder().spacing(6).valign(gtk::Align::Start).css_classes(["story-top"]).build();
        top.append(&bare);
        top.append(&sound);
        top.append(&window.restore_button());
        top.append(&close);

        let done = gtk::Button::builder().label(tr!(common_done)).css_classes(["pill", "story-done"]).build();
        for button in [&close, &done] {
            let window = window.downgrade();
            button.connect_clicked(move |_| {
                if let Some(window) = window.upgrade() {
                    window.close_sheet(Layer::Story);
                }
            });
        }
        let toasts = window.downgrade();
        let say = move |said: &str| {
            if let Some(window) = toasts.upgrade() {
                window.toasts().say(said);
            }
        };
        let share = share_button(&self.card, say, || ());
        share.add_css_class("pill");
        let buttons = adw::WrapBox::builder().child_spacing(12).line_spacing(12).align(0.5).build();
        buttons.append(&share);
        buttons.append(&done);
        self.share.set(share).ok();
        self.summary.append(&buttons);
        self.summary.add_css_class("story-summary");

        let whole = gtk::Overlay::builder().child(&self.canvas).css_classes([year.as_str(), "story"]).build();
        whole.add_overlay(&self.summary);
        whole.add_overlay(&top);
        // For the keyboard and screen readers: with a pointer, the page itself is the button.
        for (icon, label, forward, side) in [
            ("go-previous-symbolic", tr!(player_previous), false, gtk::Align::Start),
            ("go-next-symbolic", tr!(player_next), true, gtk::Align::End),
        ] {
            let turn = gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(label)
                .halign(side)
                .valign(gtk::Align::Center)
                .can_target(false)
                .css_classes(["circular", "story-turn"])
                .build();
            let weak = Rc::downgrade(self);
            turn.connect_clicked(move |_| {
                if let Some(story) = weak.upgrade() {
                    if forward { story.next() } else { story.back() }
                }
            });
            whole.add_overlay(&turn);
        }
        // The pages start under all this.
        let weak = Rc::downgrade(self);
        let measure = move |top: &gtk::Box| {
            if let Some(story) = weak.upgrade() {
                let above = BARS + top.measure(gtk::Orientation::Vertical, -1).1 as f32;
                story.canvas.imp().above.set(above);
                story.summary.set_margin_top(above as i32 + 8);
            }
        };
        measure(&top);
        top.connect_map(measure);
        whole.connect_get_child_position(|_, _| None);

        if let Ok(engine) = backend::engine() {
            let button = sound.downgrade();
            self.keeps.borrow_mut().push(keep_up(engine.story.on(), move |on| {
                if let Some(button) = button.upgrade() {
                    button.set_icon_name(if on { "audio-volume-high-symbolic" } else { "audio-volume-muted-symbolic" });
                    button.set_active(on);
                }
            }));
            sound.connect_clicked(|button| {
                if let Ok(engine) = backend::engine() {
                    engine.story.toggle();
                    // As it turned out: with nothing to play it stays off.
                    button.set_active(*engine.story.on().borrow());
                }
            });
        }
        whole.upcast()
    }

    fn listen(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let moving = Moving::new(&self.canvas, move |seconds| {
            if let Some(story) = weak.upgrade() {
                story.advance(seconds);
            }
        });
        self.moving.set(moving).ok();

        let press = gtk::GestureClick::new();
        let began = Rc::new(Cell::new(0));
        press.connect_pressed(glib::clone!(
            #[weak(rename_to = story)]
            self,
            #[strong]
            began,
            move |_, _, _, _| {
                began.set(glib::monotonic_time());
                story.held.set(true);
                story.canvas.grab_focus();
            }
        ));
        press.connect_released(glib::clone!(
            #[weak(rename_to = story)]
            self,
            move |_, _, x, _| {
                story.held.set(false);
                if glib::monotonic_time() - began.get() < HELD {
                    // The last page stays until it's closed: a click too many shouldn't lose it.
                    if x < f64::from(story.canvas.width()) / 3.0 { story.back() } else { story.forward() }
                }
            }
        ));
        let lets_go = glib::clone!(
            #[weak(rename_to = story)]
            self,
            move || story.held.set(false)
        );
        let cancelled = lets_go.clone();
        press.connect_cancel(move |_, _| cancelled());
        press.connect_unpaired_release(move |_, _, _, _, _| lets_go());
        self.canvas.add_controller(press);

        let keys = gtk::EventControllerKey::new();
        let down = Rc::new(Cell::new(None));
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = story)]
            self,
            #[strong]
            down,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, code, state| {
                if state.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) {
                    return glib::Propagation::Proceed;
                }
                use gdk::Key;
                let does: fn(&Rc<Story>) = match key {
                    Key::Right | Key::KP_Right => Story::forward,
                    Key::Left | Key::KP_Left => Story::back,
                    Key::Return | Key::KP_Enter | Key::ISO_Enter | Key::space => Story::next,
                    _ => return glib::Propagation::Proceed,
                };
                // One that's held down turns one page.
                if down.replace(Some(code)) != Some(code) {
                    does(&story);
                }
                glib::Propagation::Stop
            }
        ));
        keys.connect_key_released(move |_, _, _, _| down.set(None));
        self.canvas.add_controller(keys);

        // Two fingers to the right on a touchpad, as in the pages below.
        let swipe = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::HORIZONTAL);
        let far = Rc::new(Cell::new(0.0));
        let begun = far.clone();
        swipe.connect_scroll_begin(move |_| begun.set(0.0));
        let weak = self.window.clone();
        swipe.connect_scroll(move |swipe, dx, _| {
            let touchpad = swipe.current_event_device().is_some_and(|d| d.source() == gdk::InputSource::Touchpad);
            if touchpad {
                far.set(far.get() + dx);
                if far.get() < -120.0 {
                    far.set(0.0);
                    if let Some(window) = weak.upgrade() {
                        window.close_sheet(Layer::Story);
                    }
                }
            }
            glib::Propagation::Proceed
        });
        self.canvas.add_controller(swipe);

        if let Some(window) = self.window.upgrade() {
            // Out of sight, it waits with its music.
            let handler = window.connect_suspended_notify(|window| {
                if let Ok(engine) = backend::engine() {
                    engine.story.hold(window.is_suspended());
                }
            });
            self.suspended.set(Some(handler));
        }
        let weak = Rc::downgrade(self);
        self.keeps.borrow_mut().push(go(async move {
            let on = reader::is_on().await;
            if let Some(story) = weak.upgrade() {
                story.reader.set(on);
            }
        }));
        // The card's another shape in a wide window.
        let weak = Rc::downgrade(self);
        self.summary.connect_map(move |_| {
            if let Some(story) = weak.upgrade() {
                story.look_at_card(false);
            }
        });
    }

    /// The pages' pictures: a year's numbers only name things.
    fn fetch(self: &Rc<Self>, songs: &[Song]) {
        let (weak, songs) = (Rc::downgrade(self), songs.to_vec());
        let stats = self.stats.clone();
        self.keeps.borrow_mut().push(go(async move {
            let Ok(engine) = backend::engine() else { return };
            let mut wanted: Vec<(String, String)> = vec![];
            for t in &stats.top_songs {
                let song = songs.iter().find(|s| t.id.as_ref() == Some(&s.id));
                if let Some(cover) = song.and_then(|s| s.cover_art.clone()) {
                    wanted.push((song_key(t.id.as_deref().unwrap_or_default()), cover));
                }
            }
            let library = engine.library.clone();
            let artists = engine.spawn(async move { library.artists(false).await }).await.unwrap_or_default();
            for t in &stats.top_artists {
                let same = |name: &str| name.to_lowercase() == t.name.to_lowercase();
                let known = artists.iter().find(|a| t.id.as_ref() == Some(&a.id));
                let known = known.or_else(|| artists.iter().find(|a| same(&a.name)));
                // A kid never gets a picture of them.
                let cover = known.and_then(|a| a.cover_art.as_deref()).or_else(|| song_by(&songs, t));
                wanted.extend(cover.map(|c| (artist_key(t), c.to_owned())));
            }
            if let Some(id) = stats.top_albums.first().and_then(|t| t.id.clone()) {
                let from_song =
                    songs.iter().find(|s| s.album_id.as_ref() == Some(&id)).and_then(|s| s.cover_art.clone());
                let cover = match from_song {
                    Some(cover) => Some(cover),
                    None => {
                        let library = engine.library.clone();
                        let asked = engine.spawn(async move { library.album(&id).await.map(|a| a.into_inner()) });
                        asked.await.ok().and_then(|a| a.cover_art)
                    }
                };
                wanted.extend(cover.map(|c| (ALBUM.to_owned(), c)));
            }
            drop(engine);
            let Some(story) = weak.upgrade() else { return };
            let coming: Vec<Held> = wanted
                .into_iter()
                .map(|(key, cover)| {
                    let weak = weak.clone();
                    pictures::get(&cover, pictures::Size::Page, move |texture| {
                        if let (Some(story), Some(texture)) = (weak.upgrade(), texture) {
                            story.arts.borrow_mut().insert(key, texture.upcast());
                            story.canvas.queue_draw();
                            story.look_at_card(true);
                        }
                    })
                })
                .collect();
            story.keeps.borrow_mut().extend(coming);
        }));
    }

    /// The card for the window's shape, or again: its picture has come.
    fn look_at_card(&self, again: bool) {
        let above = self.canvas.imp().above.get();
        let (w, h) = (self.canvas.width() as f32, self.canvas.height() as f32 - above);
        let wide = w > h * 1.2;
        if (self.wide.get() == Some(wide) && !again) || self.page() != Page::Summary {
            return;
        }
        self.wide.set(Some(wide));
        let art = self.stats.top_artists.first().and_then(|t| self.arts.borrow().get(&artist_key(t)).cloned());
        let node = card::summary(self.look.year, &self.stats, Rc::new(move || art.clone()), wide);
        self.card.set_card(node.map(|node| Drawn {
            node,
            size: card::size(wide),
            radius: 16.0,
            name: format!("Wrapped-{}", self.look.year),
            about: self.canvas.imp().show.get().map(|s| self.said_all(&s.art)).unwrap_or_default(),
        }));
    }

    /// All that's on the card.
    fn said_all(&self, art: &Pages) -> String {
        let of = [Page::Minutes, Page::Artists, Page::Songs, Page::TopSong, Page::Genres];
        let has = of.into_iter().filter(|p| self.pages.contains(p));
        std::iter::once(art.said(Page::Summary)).chain(has.map(|p| art.said(p))).collect::<Vec<_>>().join(". ")
    }

    fn advance(self: &Rc<Self>, seconds: f32) {
        let c = self.canvas.imp();
        c.running.set(c.running.get() + seconds);
        c.from.set(c.from.get().map(|(page, since)| (page, since + seconds)).filter(|(_, since)| *since < CROSS));
        if !self.held.get() {
            c.clock.set(c.clock.get() + seconds);
        }
        self.fade_summary();
        self.look_at_card(false);
        self.canvas.queue_draw();
        if !self.reader.get() && c.clock.get() >= pages::seconds(self.page()) {
            self.forward();
        }
    }

    /// What's on the last page comes and goes as the others do.
    fn fade_summary(&self) {
        let c = self.canvas.imp();
        let here = self.page() == Page::Summary;
        let alpha = if here { self.canvas.shown() } else { 0.0 };
        self.summary.set_visible(here);
        self.summary.set_opacity(alpha.into());
        if !here {
            self.wide.set(None);
        }
        let _ = c;
    }

    fn turn(self: &Rc<Self>, to: usize) {
        if to >= self.pages.len() {
            return;
        }
        let c = self.canvas.imp();
        let before = c.at.replace(to);
        c.from.set((!self.still && before != to).then_some((before, 0.0)));
        c.clock.set(if self.still { STILL } else { 0.0 });
        self.fade_summary();
        self.look_at_card(false);
        self.canvas.queue_draw();
        let page = self.page();
        if let Some(show) = c.show.get() {
            let said = show.art.said(page);
            let name = format!("Wrapped! {}", self.look.year);
            self.canvas.update_property(&[
                gtk::accessible::Property::Label(&name),
                gtk::accessible::Property::Description(&said),
            ]);
            if before != to {
                self.canvas.announce(&said, gtk::AccessibleAnnouncementPriority::Medium);
            }
        }
        if page == Page::TopSong
            && let (Some(first), Ok(engine)) = (&self.first, backend::engine())
        {
            engine.story.skip_to(first);
        }
    }

    fn back(self: &Rc<Self>) {
        if let Some(to) = self.canvas.imp().at.get().checked_sub(1) {
            self.turn(to);
        }
    }

    fn forward(self: &Rc<Self>) {
        self.turn(self.canvas.imp().at.get() + 1);
    }

    /// The same, and out at the end.
    fn next(self: &Rc<Self>) {
        if self.canvas.imp().at.get() + 1 < self.pages.len() {
            self.forward();
        } else if let Some(window) = self.window.upgrade() {
            window.close_sheet(Layer::Story);
        }
    }
}
