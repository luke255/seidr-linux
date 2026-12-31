//! The visualiser on screen: the picture, what's over it, and what each key, button and finger does.
//!
//! A tap or a click plays and pauses, once it's too late to be the first of two. Two clicks are full screen, as in other
//! players for the desktop, and two taps with a finger the next preset. Held down, or with the right button, the preset's
//! page comes up. Up, down, a swipe and the wheel turn the pages; sideways skips.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, glib};
use seidr_core::{
    palette::Mode,
    vis::{self, Page},
};
use seidr_engine::{Engine, queue::Shown, vis::Chosen};
use seidr_i18n::tr;
use seidr_visualiser::Logo;

use super::{
    card::Card,
    pages::{Dots, Pages, round},
    screen::Screen,
};
use crate::{
    browse::{Held, follow, go, pictures},
    now_playing::{awake::Awake, place::Place},
    theme::{self, ArtLook, Tint},
    window::Window,
};

/// How far a finger or the mouse goes for a swipe, and how little for a tap.
const SWIPE: f64 = 80.0;
const STILL: f64 = 8.0;
/// A finger from nearer than this to the side means the system's own.
const EDGE: f64 = 32.0;
const HOLD: Duration = Duration::from_millis(500);
/// More than anybody holds by accident, on top of that: luke255's logo.
const LONG_HOLD: Duration = Duration::from_millis(3500);
const SIGN: Duration = Duration::from_millis(1200);
const MESSAGE: Duration = Duration::from_millis(3500);
/// Then the pointer goes, and Close with it.
const POINTER: Duration = Duration::from_secs(2);
/// The wheel or the touchpad's quiet for this long: whatever comes next is another go at it.
const QUIET: Duration = Duration::from_millis(250);

/// Something that goes by itself after a while, unless it's asked for again.
#[derive(Default)]
struct Later(Rc<RefCell<Option<glib::SourceId>>>);

impl Later {
    fn set(&self, after: Duration, f: impl FnOnce() + 'static) {
        self.stop();
        let own = self.0.clone();
        self.0.replace(Some(glib::timeout_add_local_once(after, move || {
            own.take();
            f();
        })));
    }

    /// Whether it was still to come.
    fn stop(&self) -> bool {
        self.0.take().map(glib::SourceId::remove).is_some()
    }
}

impl Drop for Later {
    fn drop(&mut self) {
        self.stop();
    }
}

pub struct View {
    pub root: gtk::Overlay,
    window: glib::WeakRef<Window>,
    engine: Rc<Engine>,
    preview: bool,
    screen: Screen,
    pages: Pages,
    place: Rc<Place>,
    card: Card,
    dots: Rc<Dots>,
    stats: gtk::Label,
    message: gtk::Revealer,
    said: gtk::Label,
    sign: gtk::Revealer,
    sign_icon: gtk::Image,
    /// Full screen and Close, there while the pointer moves.
    corner: gtk::Revealer,
    full: gtk::Button,
    tint: RefCell<Option<Tint>>,
    coloured: RefCell<Option<Option<String>>>,
    colouring: RefCell<Option<Held>>,
    page: Cell<Option<Page>>,
    preset: RefCell<Option<String>>,
    chosen: RefCell<std::sync::Arc<Chosen>>,
    shown: RefCell<Shown>,
    /// The playing playlist's own.
    picture: RefCell<Option<String>>,
    /// luke255's logo, from now until it's closed.
    circles: Cell<bool>,
    awake: Awake,
    /// Whether the window was full screen before, and so is again after. One in place of another knows from that.
    was_full: bool,
    size: Cell<(i32, i32)>,
    failed: Cell<bool>,
    pointer: Cell<(f64, f64)>,
    /// Pressed, and not yet moved or held.
    pressed: Cell<bool>,
    /// Down since it was pressed: it repeats by itself, and turns one page.
    key: Cell<Option<gdk::Key>>,
    scrolled: Cell<(f64, Option<Instant>, bool)>,
    tap: Later,
    hold: Later,
    signs: Later,
    messages: Later,
    points: Later,
    going: RefCell<Vec<Held>>,
    handlers: RefCell<Vec<glib::SignalHandlerId>>,
}

fn crossfade(child: &impl IsA<gtk::Widget>) -> gtk::Revealer {
    gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::Crossfade)
        .child(child)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .can_target(false)
        .build()
}

impl View {
    pub fn new(window: &Window, engine: &Rc<Engine>, preview: Option<String>) -> Rc<View> {
        let wake = || {
            // The next frame of the window's shows it.
            glib::MainContext::default().invoke_with_priority(glib::Priority::HIGH, || {
                if let Some(view) = super::current() {
                    view.take();
                }
            });
        };
        let screen = Screen::new(engine, preview.clone(), wake);
        let place = Rc::new(Place::new(window));
        let pages = Pages::new(&place);
        let (card, dots) = (Card::new(), Rc::new(Dots::new()));
        let stats = gtk::Label::builder().halign(gtk::Align::Start).valign(gtk::Align::Start).can_target(false).build();
        stats.set_css_classes(&["caption", "numeric", "edge", "stats"]);
        stats.set_wrap(true);
        stats.set_xalign(0.0);
        let said = gtk::Label::builder().wrap(true).justify(gtk::Justification::Center).build();
        let message = crossfade(&said);
        message.set_margin_top(160);
        let sign_icon = gtk::Image::builder().pixel_size(48).css_classes(["sign"]).build();
        let sign = crossfade(&sign_icon);
        let full = round("view-fullscreen-symbolic", tr!(vis_full_screen));
        let close = round("window-close-symbolic", tr!(vis_close));
        let row = gtk::Box::builder().spacing(6).css_classes(["edge"]).build();
        row.append(&full);
        row.append(&close);
        let corner = crossfade(&row);
        corner.set_halign(gtk::Align::End);
        corner.set_valign(gtk::Align::Start);

        let root = gtk::Overlay::builder().child(&screen.widget).focusable(true).css_classes(["visualiser"]).build();
        root.update_property(&[gtk::accessible::Property::Label(tr!(player_visualiser))]);
        if let Some(preset) = &preview {
            root.add_overlay(&caption(preset));
        } else {
            card.widget.add_css_class("edge");
            for over in [pages.widget.upcast_ref::<gtk::Widget>(), card.widget.upcast_ref(), dots.widget.upcast_ref()] {
                root.add_overlay(over);
            }
        }
        for over in [stats.upcast_ref::<gtk::Widget>(), message.upcast_ref(), sign.upcast_ref(), corner.upcast_ref()] {
            root.add_overlay(over);
        }

        let view = Rc::new(View {
            root,
            window: window.downgrade(),
            engine: engine.clone(),
            preview: preview.is_some(),
            screen,
            pages,
            place,
            card,
            dots,
            stats,
            message,
            said,
            sign,
            sign_icon,
            corner,
            full: full.clone(),
            tint: RefCell::default(),
            coloured: RefCell::default(),
            colouring: RefCell::default(),
            page: Cell::default(),
            preset: RefCell::default(),
            chosen: RefCell::default(),
            shown: RefCell::default(),
            picture: RefCell::default(),
            circles: Cell::default(),
            awake: Awake::default(),
            was_full: super::current().map_or_else(|| window.is_fullscreen(), |view| view.was_full),
            size: Cell::default(),
            failed: Cell::default(),
            pointer: Cell::new((-1.0, -1.0)),
            pressed: Cell::default(),
            key: Cell::default(),
            scrolled: Cell::default(),
            tap: Later::default(),
            hold: Later::default(),
            signs: Later::default(),
            messages: Later::default(),
            points: Later::default(),
            going: RefCell::default(),
            handlers: RefCell::default(),
        });
        full.connect_clicked(view.does(|v| v.toggle_full()));
        close.connect_clicked(view.does(|v| v.close()));
        view.connect_preset_page();
        view.connect_pointer();
        view.connect_keys();
        view.follow_all(window);
        view
    }

    fn does(self: &Rc<Self>, f: fn(&Rc<Self>)) -> impl Fn(&gtk::Button) + 'static {
        let weak = Rc::downgrade(self);
        move |_| {
            if let Some(view) = weak.upgrade() {
                f(&view);
            }
        }
    }

    /// Runs `f` on what's there by then.
    fn later(self: &Rc<Self>, timer: impl Fn(&Self) -> &Later, after: Duration, f: impl FnOnce(&Rc<Self>) + 'static) {
        let weak = Rc::downgrade(self);
        timer(self).set(after, move || {
            if let Some(view) = weak.upgrade() {
                f(&view);
            }
        });
    }

    fn connect_preset_page(self: &Rc<Self>) {
        let page = &self.pages.preset;
        page.hide.connect_clicked(self.does(|v| {
            v.screen.tell(|r| r.hide());
            v.say(tr!(vis_preset_hidden));
        }));
        page.previous.connect_clicked(self.does(|v| v.screen.tell(|r| r.previous())));
        page.next.connect_clicked(self.does(|v| v.screen.tell(|r| r.next())));
        page.heart.connect_clicked(self.does(|v| {
            if let Some(preset) = &*v.preset.borrow() {
                let loved = v.chosen.borrow().loved.contains(preset);
                v.engine.vis.love(preset, !loved);
            }
        }));
    }

    fn follow_all(self: &Rc<Self>, window: &Window) {
        let weak = Rc::downgrade(self);
        self.root.add_tick_callback(move |_, clock| {
            let Some(view) = weak.upgrade() else { return glib::ControlFlow::Break };
            view.tick(clock);
            glib::ControlFlow::Continue
        });
        fn hold<T: Clone + 'static>(
            view: &Rc<View>,
            from: seidr_engine::watch::Receiver<T>,
            f: impl Fn(&Rc<View>, T) + 'static,
        ) {
            let weak: Weak<View> = Rc::downgrade(view);
            let held = follow(from, move |news| {
                if let Some(view) = weak.upgrade() {
                    f(&view, news);
                }
            });
            view.going.borrow_mut().push(held);
        }
        hold(self, self.engine.queue.watch(), |view, shown| view.show(shown));
        hold(self, self.engine.vis.watch(), |view, chosen| {
            view.chosen.replace(chosen);
            view.look();
        });
        hold(self, self.engine.library.pictures(), |view, _| view.look_picture());
        hold(self, self.engine.library.playlists(), |view, _| view.look_picture());
        // Its music, or its settings, were somebody else's.
        let whose = self.engine.in_use().borrow().now().cloned();
        hold(self, self.engine.in_use(), move |view, now| {
            if now.now() != whose.as_ref() {
                view.close();
            }
        });
        let looks = |f: fn(&Rc<Self>)| {
            let weak = Rc::downgrade(self);
            move |_: &Window| {
                if let Some(view) = weak.upgrade() {
                    f(&view);
                }
            }
        };
        *self.handlers.borrow_mut() = vec![
            window.connect_suspended_notify(looks(|v| v.look_awake())),
            // Its release went to another window.
            window.connect_is_active_notify(looks(|v| v.key.set(None))),
            window.connect_fullscreened_notify(looks(|v| v.look_full())),
        ];
        let looks = |f: fn(&Rc<Self>)| {
            let weak = Rc::downgrade(self);
            move |_: &gtk::Overlay| {
                if let Some(view) = weak.upgrade() {
                    f(&view);
                }
            }
        };
        self.root.connect_map(looks(|v| v.look_awake()));
        self.root.connect_unmap(looks(|v| v.look_awake()));
        self.look_full();
        self.move_pointer();
    }

    // -- what it shows

    fn tick(self: &Rc<Self>, clock: &gdk::FrameClock) {
        let size = (self.root.width(), self.root.height());
        if size != self.size.replace(size) {
            self.arrange();
        }
        if self.card.widget.reveals_child() {
            let length = self.shown.borrow().length.unwrap_or(0.0);
            self.card.set_time(self.place.now(), length);
        }
        self.screen.refreshed(clock);
    }

    /// A frame, or news from the thread that draws.
    fn take(self: &Rc<Self>) {
        let Some(told) = self.screen.take() else { return };
        if told.failed && !self.failed.replace(true) {
            if let Some(window) = self.window.upgrade() {
                window.toasts().say(tr!(vis_failed));
            }
            return self.close();
        }
        if self.stats.is_visible() && self.stats.label() != told.stats {
            self.stats.set_label(&told.stats);
        }
        if *self.preset.borrow() != told.preset {
            self.preset.replace(told.preset);
            self.look();
        }
    }

    fn show(self: &Rc<Self>, shown: Shown) {
        self.shown.replace(shown.clone());
        if let (Some(entry), Some(at)) = (shown.queue.current(), shown.queue.at()) {
            self.place.is_at(&entry.key);
            self.card.show(entry, at);
            self.colour(entry.cover_art.clone());
        } else {
            self.place.is_at("");
        }
        self.look_picture();
        self.pages.show(&shown, self.page.get());
        self.look();
    }

    /// What was chosen, the preset or the page has changed.
    fn look(&self) {
        let (chosen, page) = (self.chosen.borrow(), self.page.get());
        let playing = self.shown.borrow().queue.current().is_some();
        self.card.widget.set_reveal_child(!self.preview && playing && Page::has_card(page, chosen.info));
        // Some pages use the top.
        self.stats.set_visible(chosen.stats);
        if page.is_none() {
            self.stats.remove_css_class("away")
        } else {
            self.stats.add_css_class("away")
        }
        if let Some(preset) = &*self.preset.borrow() {
            self.pages.preset.show(preset, chosen.loved.contains(preset));
        }
        self.arrange();
    }

    fn look_picture(self: &Rc<Self>) {
        let pictures = self.engine.library.pictures().borrow().clone();
        let library = &self.engine.library;
        let mut playlists = library.playlists().borrow().as_deref().cloned().unwrap_or_default();
        playlists.extend(library.wrapped().borrow().iter().map(|w| w.playlist.clone()));
        let (kid, shown) = (self.engine.kids.current(), self.shown.borrow().clone());
        // A guest's playlists aren't this login's, whatever they're called.
        let asks = pictures.taken && self.engine.in_use().borrow().visitor.is_none();
        let picture = vis::playlist_picture(
            &shown.queue,
            &library.folders().borrow().pictured(),
            asks,
            &playlists,
            kid.as_deref(),
        );
        self.pages.set_picture(picture.as_deref());
        let gone = picture.is_none();
        self.picture.replace(picture);
        if gone && self.page.get() == Some(Page::Playlist) {
            self.set_page(Some(Page::Track));
        }
    }

    /// The pages keep clear of the card, by as much above as below.
    fn arrange(&self) {
        let (width, height) = self.size.get();
        if width == 0 {
            return;
        }
        let big = width >= 1600 && height >= 900;
        let edge = if big { 48 } else { 24 };
        self.card.set_side(if big { 80 } else { 60 });
        if big {
            self.root.add_css_class("big")
        } else {
            self.root.remove_css_class("big")
        }
        let card = if self.card.widget.reveals_child() { edge * 2 + self.card.height() } else { edge };
        let clear = card.max(64);
        let page = &self.pages.widget;
        page.set_margin_top(clear);
        page.set_margin_bottom(clear);
        page.set_margin_start(edge);
        page.set_margin_end(edge);
        self.pages.arrange((width - edge * 2).max(1), (height - clear * 2).max(1), self.page.get());
    }

    fn turn(self: &Rc<Self>, on: bool) {
        self.set_page(Page::turn(self.page.get(), on, self.picture.borrow().is_some()));
    }

    fn set_page(self: &Rc<Self>, page: Option<Page>) {
        self.hold.stop();
        if self.preview || self.page.replace(page) == page {
            return;
        }
        self.pages.turn(page);
        self.look();
        self.look_logo();
        self.dots.show(page, self.picture.borrow().is_some());
        // The heart's the gentler of the two at the ends.
        let focus = if page == Some(Page::Preset) {
            self.pages.preset.heart.clone().upcast()
        } else {
            self.root.clone().upcast::<gtk::Widget>()
        };
        focus.grab_focus();
    }

    fn look_logo(&self) {
        self.screen.set_logo(match self.page.get() {
            Some(Page::Logo) if self.circles.get() => Logo::Circles,
            Some(Page::Logo) => Logo::Eth,
            _ => Logo::None,
        });
    }

    /// Greys go white, as they'd be lost over a bright preset: only the accent's the cover's.
    fn colour(self: &Rc<Self>, cover: Option<String>) {
        if self.coloured.borrow().as_ref() == Some(&cover) {
            return;
        }
        self.coloured.replace(Some(cover.clone()));
        self.colouring.take();
        let look = cover.as_ref().map_or(Some(ArtLook::GREY), |id| theme::cached(id));
        if let Some(look) = look {
            return self.set_tint(look);
        }
        let Some(id) = cover else { return };
        let weak = Rc::downgrade(self);
        self.colouring.replace(Some(go(async move {
            let file = pictures::persist(|| pictures::file(&id, theme::READ_AT)).await;
            let look = match file {
                Some(file) => theme::read_cover(&id, file).await.unwrap_or(ArtLook::GREY),
                None => ArtLook::GREY,
            };
            if let Some(view) = weak.upgrade() {
                view.set_tint(look);
            }
        })));
    }

    fn set_tint(&self, look: ArtLook) {
        let tint = Tint::new(&look.look(Mode::DARK));
        tint.set(Some(1.0));
        tint.add(&self.pages.widget);
        self.tint.replace(Some(tint));
    }

    fn say(self: &Rc<Self>, words: &str) {
        self.said.set_label(words);
        self.message.set_reveal_child(true);
        self.root.announce(words, gtk::AccessibleAnnouncementPriority::Medium);
        self.later(|v| &v.messages, MESSAGE, |v| v.message.set_reveal_child(false));
    }

    /// Something was done that the picture doesn't show.
    fn flash(self: &Rc<Self>, icon: &str) {
        self.sign_icon.set_icon_name(Some(icon));
        self.sign.set_reveal_child(true);
        self.later(|v| &v.signs, SIGN, |v| v.sign.set_reveal_child(false));
    }

    // -- what it does

    fn act(&self, name: &str) {
        self.root.activate_action(name, None).ok();
    }

    fn play_pause(self: &Rc<Self>) {
        if self.preview {
            return;
        }
        let pausing = self.shown.borrow().playing;
        self.act("win.play-pause");
        self.flash(if pausing { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" });
    }

    fn skip(self: &Rc<Self>, next: bool) {
        if self.preview {
            return;
        }
        self.act(if next { "win.next" } else { "win.previous" });
        // The cover on the song's page slides, which says it.
        if self.page.get() != Some(Page::Track) {
            self.flash(if next { "media-skip-forward-symbolic" } else { "media-skip-backward-symbolic" });
        }
    }

    fn step(self: &Rc<Self>, on: bool) {
        if self.preview {
            return;
        }
        self.screen.tell(|r| if on { r.next() } else { r.previous() });
        // It would cover the preset's name.
        if self.page.get() != Some(Page::Preset) {
            self.flash(if on { "go-next-symbolic" } else { "go-previous-symbolic" });
        }
    }

    /// Held down, with a finger, the mouse or Enter.
    fn held(self: &Rc<Self>) {
        match self.page.get() {
            _ if self.preview => {}
            None => self.set_page(Some(Page::Preset)),
            Some(Page::Logo) => self.later(
                |v| &v.hold,
                LONG_HOLD,
                |view| {
                    view.circles.set(true);
                    view.look_logo();
                },
            ),
            _ => {}
        }
    }

    fn toggle_full(&self) {
        if let Some(window) = self.window.upgrade() {
            window.set_fullscreened(!window.is_fullscreen());
        }
    }

    fn look_full(&self) {
        let full = self.window.upgrade().is_some_and(|w| w.is_fullscreen());
        self.full.set_icon_name(if full { "view-restore-symbolic" } else { "view-fullscreen-symbolic" });
        self.full.set_tooltip_text(Some(if full { tr!(vis_leave_full_screen) } else { tr!(vis_full_screen) }));
    }

    /// In sight, the screen stays on and the music's listened to.
    fn look_awake(&self) {
        let Some(window) = self.window.upgrade() else { return };
        let seen = self.root.is_mapped() && !window.is_suspended();
        self.awake.set(&window, seen);
        self.engine.sound.tap(seen);
    }

    pub fn back(self: &Rc<Self>) -> bool {
        if self.page.get().is_some() {
            self.set_page(None);
            return true;
        }
        if self.window.upgrade().is_some_and(|w| w.is_fullscreen()) && !self.was_full {
            self.toggle_full();
            return true;
        }
        false
    }

    fn close(&self) {
        if let Some(window) = self.window.upgrade() {
            window.close_visualiser();
        }
    }

    // -- by hand

    fn connect_pointer(self: &Rc<Self>) {
        let this = |f: fn(&Rc<Self>, f64, f64)| {
            let weak = Rc::downgrade(self);
            move |x: f64, y: f64| {
                if let Some(view) = weak.upgrade() {
                    f(&view, x, y);
                }
            }
        };
        let moves = gtk::EventControllerMotion::new();
        let moved = this(|view, x, y| {
            // GTK says so as things move under it too.
            if view.pointer.replace((x, y)) != (x, y) {
                view.move_pointer();
            }
        });
        moves.connect_motion(move |_, x, y| moved(x, y));
        self.root.add_controller(moves);

        // One for it all: apart, each would have to know what the others made of the same press.
        let drag = gtk::GestureDrag::builder().button(gdk::BUTTON_PRIMARY).build();
        let begin = this(|view, _, _| {
            view.root.grab_focus();
            view.pressed.set(true);
            view.later(
                |v| &v.hold,
                HOLD,
                |view| {
                    view.pressed.set(false);
                    view.held();
                },
            );
        });
        drag.connect_drag_begin(move |_, x, y| begin(x, y));
        let update = this(|view, x, y| {
            if x.hypot(y) > STILL {
                view.pressed.set(false);
                view.hold.stop();
            }
        });
        drag.connect_drag_update(move |_, x, y| update(x, y));
        let weak = Rc::downgrade(self);
        drag.connect_drag_end(move |drag, x, y| {
            let Some(view) = weak.upgrade() else { return };
            view.hold.stop();
            let finger = drag.device().is_some_and(|d| d.source() == gdk::InputSource::Touchscreen);
            if view.pressed.replace(false) {
                view.tapped(finger);
            } else {
                let from = drag.start_point().map_or(0.0, |p| p.0);
                let edge = finger && !(EDGE..=f64::from(view.root.width()) - EDGE).contains(&from);
                if !edge {
                    view.swiped(x, y);
                }
            }
        });
        let weak = Rc::downgrade(self);
        // A button, or the cover, has taken it.
        drag.connect_cancel(move |_, _| {
            if let Some(view) = weak.upgrade() {
                view.pressed.set(false);
                view.hold.stop();
            }
        });
        self.root.add_controller(drag);

        let right = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let menu = this(|view, _, _| view.menu());
        right.connect_pressed(move |_, _, x, y| menu(x, y));
        self.root.add_controller(right);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let weak = Rc::downgrade(self);
        scroll.connect_scroll(move |scroll, _, by| {
            if let Some(view) = weak.upgrade() {
                view.scroll(by, scroll.unit() == gdk::ScrollUnit::Wheel);
            }
            glib::Propagation::Stop
        });
        self.root.add_controller(scroll);
    }

    fn tapped(self: &Rc<Self>, finger: bool) {
        if self.tap.stop() {
            return if finger { self.step(true) } else { self.toggle_full() };
        }
        let twice = self.root.settings().gtk_double_click_time().clamp(100, 1000) as u64;
        self.later(|v| &v.tap, Duration::from_millis(twice), |view| view.play_pause());
    }

    fn swiped(self: &Rc<Self>, x: f64, y: f64) {
        if x.abs() > y.abs() {
            if x.abs() > SWIPE {
                self.skip((x < 0.0) != (self.root.direction() == gtk::TextDirection::Rtl));
            }
        } else if y.abs() > SWIPE {
            self.turn(y < 0.0);
        }
    }

    /// One page for each click of the wheel, or each go at the touchpad, however long it runs on by itself.
    fn scroll(self: &Rc<Self>, by: f64, wheel: bool) {
        let (so_far, last, turned) = self.scrolled.get();
        let again = last.is_none_or(|last| last.elapsed() > if wheel { QUIET / 3 } else { QUIET });
        let (so_far, turned) = if again { (by, false) } else { (so_far + by, turned) };
        let enough = if wheel { 1.0 } else { 40.0 };
        let turns = !turned && so_far.abs() >= enough;
        self.scrolled.set((so_far, Some(Instant::now()), turned || turns));
        if turns {
            self.turn(so_far > 0.0);
        }
    }

    /// The right button and the Menu key: the preset's page, or away with it.
    fn menu(self: &Rc<Self>) {
        self.set_page(if self.page.get() == Some(Page::Preset) { None } else { Some(Page::Preset) });
    }

    fn move_pointer(self: &Rc<Self>) {
        self.root.set_cursor_from_name(None);
        self.corner.set_can_target(true);
        self.corner.set_reveal_child(true);
        self.later(|v| &v.points, POINTER, Self::rest_pointer);
    }

    fn rest_pointer(self: &Rc<Self>) {
        let over = gtk::StateFlags::PRELIGHT;
        let used = self.corner.state_flags().intersects(over | gtk::StateFlags::FOCUS_WITHIN)
            || (self.page.get() == Some(Page::Preset) && self.pages.preset.widget.state_flags().contains(over));
        if used {
            return self.later(|v| &v.points, POINTER, Self::rest_pointer);
        }
        self.root.set_cursor_from_name(Some("none"));
        self.corner.set_reveal_child(false);
        self.corner.set_can_target(false);
    }

    fn connect_keys(self: &Rc<Self>) {
        let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, held| {
            let mods = held & gtk::accelerator_get_default_mod_mask();
            match weak.upgrade() {
                Some(view) if view.key.get() == Some(key) || view.key(key, mods) => {
                    view.key.set(Some(key));
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        let weak = Rc::downgrade(self);
        keys.connect_key_released(move |_, key, _, _| {
            let Some(view) = weak.upgrade() else { return };
            view.key.take();
            if !is_enter(key) {
                return;
            }
            // Let go before it counted as held.
            view.hold.stop();
            if view.pressed.replace(false) {
                view.play_pause();
            }
        });
        self.root.add_controller(keys);
    }

    /// Whether it's one of its own.
    fn key(self: &Rc<Self>, key: gdk::Key, mods: gdk::ModifierType) -> bool {
        use gdk::Key;
        if mods == gdk::ModifierType::SHIFT_MASK && key == Key::F10 {
            self.menu();
            return true;
        }
        if !mods.is_empty() {
            return false;
        }
        match key {
            // Close and Full screen can be reached, so they show.
            Key::Tab => {
                self.move_pointer();
                return false;
            }
            // There's no music of its own to pause, and the window's own Space would.
            Key::space | Key::KP_Space if self.preview => return !self.on_a_button(),
            _ if self.preview => return false,
            Key::Menu => self.menu(),
            Key::Up | Key::KP_Up | Key::Page_Up | Key::KP_Page_Up => self.turn(true),
            Key::Down | Key::KP_Down | Key::Page_Down | Key::KP_Page_Down => self.turn(false),
            // Between its buttons there, and no further: past the last, the next press would skip the song.
            Key::Left | Key::KP_Left if self.on_a_button() => self.along(gtk::DirectionType::Left),
            Key::Right | Key::KP_Right if self.on_a_button() => self.along(gtk::DirectionType::Right),
            Key::Left | Key::KP_Left => self.skip(self.root.direction() == gtk::TextDirection::Rtl),
            Key::Right | Key::KP_Right => self.skip(self.root.direction() != gtk::TextDirection::Rtl),
            Key::n | Key::N => self.step(true),
            Key::p | Key::P => self.step(false),
            Key::space | Key::KP_Space => self.play_pause(),
            _ if is_enter(key) && !self.on_a_button() => {
                self.pressed.set(true);
                self.later(
                    |v| &v.hold,
                    HOLD,
                    |view| {
                        view.pressed.set(false);
                        view.held();
                    },
                );
            }
            _ => return false,
        }
        true
    }

    fn along(&self, to: gtk::DirectionType) {
        if let Some(row) = self.root.root().and_then(|r| r.focus()).and_then(|button| button.parent()) {
            row.child_focus(to);
        }
    }

    fn on_a_button(&self) -> bool {
        self.root.root().and_then(|r| r.focus()).is_some_and(|f| f.is::<gtk::Button>())
    }
}

fn is_enter(key: gdk::Key) -> bool {
    matches!(key, gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter)
}

/// A preview's: its name, and where it is in the pack.
fn caption(preset: &str) -> gtk::Box {
    let all = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .halign(gtk::Align::Start)
        .valign(gtk::Align::End)
        .can_target(false)
        .css_classes(["edge"])
        .build();
    let folder = vis::folder(preset);
    for (text, class) in [(tr!(vis_preview), "caption"), (vis::name(preset), "title-4"), (&folder, "body")] {
        let line = gtk::Label::builder().label(text).xalign(0.0).wrap(true).css_classes([class]).build();
        line.set_visible(!text.is_empty());
        all.append(&line);
    }
    all
}

impl Drop for View {
    fn drop(&mut self) {
        self.engine.sound.tap(false);
        let Some(window) = self.window.upgrade() else { return };
        self.handlers.take().into_iter().for_each(|handler| window.disconnect(handler));
        self.awake.set(&window, false);
        // As it was before.
        if window.is_fullscreen() != self.was_full {
            window.set_fullscreened(self.was_full);
        }
    }
}
