//! Lyrics that follow the song: the line being sung is a third of the way down, and they glide rather than step. Moved by
//! hand they stay put, and follow again a few seconds after. `core::lyrics_path` says where they should be.

use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::Rc,
};

use adw::{prelude::*, subclass::prelude::*};
use gtk::{gdk, glib, graphene, gsk};
use seidr_core::{
    lyrics::{Lyrics, countdown_text},
    lyrics_path::{BAND, LyricsPath, SMOOTHING},
    song_clock::SongClock,
};

use super::{place::Place, pulse::Pulse};

/// Left alone for this long, they follow again. All in microseconds.
const HOLD: i64 = 3_000_000;
const GLIDE: i64 = 500_000;
const LONG_GLIDE: i64 = 750_000;
/// How much fades out at the top and the bottom.
const EDGE: f32 = 32.0;

/// On the way back to where they should be.
#[derive(Clone, Copy)]
struct Glide {
    from: f64,
    began: i64,
    takes: i64,
}

mod imp {
    use super::*;

    #[derive(glib::Properties)]
    #[properties(wrapper_type = super::Lines)]
    pub struct Lines {
        #[property(get, set = Self::set_across, override_interface = gtk::Scrollable, nullable)]
        pub hadjustment: RefCell<Option<gtk::Adjustment>>,
        #[property(get, set = Self::set_down, override_interface = gtk::Scrollable, nullable)]
        pub vadjustment: RefCell<Option<gtk::Adjustment>>,
        #[property(get, set, override_interface = gtk::Scrollable, builder(gtk::ScrollablePolicy::Minimum))]
        pub hscroll_policy: Cell<gtk::ScrollablePolicy>,
        #[property(get, set, override_interface = gtk::Scrollable, builder(gtk::ScrollablePolicy::Minimum))]
        pub vscroll_policy: Cell<gtk::ScrollablePolicy>,
        pub watching: RefCell<Option<glib::SignalHandlerId>>,
        pub lyrics: RefCell<Rc<Lyrics>>,
        pub lines: RefCell<Vec<gtk::Button>>,
        /// Each line's top, and the end of the last, for the width they were measured at.
        pub tops: RefCell<Vec<i32>>,
        pub measured: Cell<i32>,
        pub path: RefCell<Option<LyricsPath>>,
        pub(super) glide: Cell<Option<Glide>>,
        pub placed: Cell<bool>,
        pub active: Cell<Option<usize>>,
        pub counted: Cell<Option<i64>>,
        /// When they were last moved by hand, and whether a finger's on them.
        pub hand: Cell<Option<i64>>,
        pub held: Cell<bool>,
        /// They're being moved from here.
        pub ours: Cell<bool>,
        pub clock: RefCell<SongClock>,
        pub playing: Cell<bool>,
        /// How far the timing's nudged, in ms.
        pub nudge: Cell<i64>,
        /// Off, they only follow.
        pub interactive: Cell<bool>,
        pub place: OnceCell<Rc<Place>>,
        pub pulse: OnceCell<Rc<Pulse>>,
    }

    impl Default for Lines {
        fn default() -> Self {
            Self {
                hadjustment: RefCell::default(),
                vadjustment: RefCell::default(),
                hscroll_policy: Cell::new(gtk::ScrollablePolicy::Minimum),
                vscroll_policy: Cell::new(gtk::ScrollablePolicy::Minimum),
                watching: RefCell::default(),
                lyrics: RefCell::new(Rc::new(Lyrics { lines: vec![], synced: false })),
                lines: RefCell::default(),
                tops: RefCell::default(),
                measured: Cell::new(-1),
                path: RefCell::default(),
                glide: Cell::default(),
                placed: Cell::default(),
                active: Cell::default(),
                counted: Cell::default(),
                hand: Cell::default(),
                held: Cell::default(),
                ours: Cell::default(),
                clock: RefCell::default(),
                playing: Cell::default(),
                nudge: Cell::default(),
                interactive: Cell::new(true),
                place: OnceCell::default(),
                pulse: OnceCell::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Lines {
        const NAME: &'static str = "SeidrLyrics";
        type Type = super::Lines;
        type ParentType = gtk::Widget;
        type Interfaces = (gtk::Scrollable,);

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("lyrics");
            class.set_accessible_role(gtk::AccessibleRole::Group);
        }
    }

    #[glib::derived_properties]
    impl ObjectImpl for Lines {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().set_overflow(gtk::Overflow::Hidden);
            self.obj().listen();
        }

        fn dispose(&self) {
            self.set_down(None);
            for line in self.lines.take() {
                line.unparent();
            }
        }
    }

    impl ScrollableImpl for Lines {}

    impl WidgetImpl for Lines {
        fn measure(&self, _: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            (0, 400, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _: i32) {
            self.measure_lines(width);
            let synced = self.lyrics.borrow().synced;
            // So that the first and the last can both be at the mark.
            let (above, below) = if synced { (height / 3, height * 2 / 3) } else { (16, 16) };
            let tops = self.tops.borrow();
            let whole = above + tops.last().copied().unwrap_or(0) + below;
            let Some(down) = self.vadjustment.borrow().clone() else { return };
            let ours = self.ours.replace(true);
            let (page, whole) = (f64::from(height), f64::from(whole.max(height)));
            down.configure(down.value().min(whole - page), 0.0, whole, page * 0.1, page * 0.9, page);
            self.ours.set(ours);
            for (line, at) in self.lines.borrow().iter().zip(tops.windows(2)) {
                let y = f64::from(above + at[0]) - down.value();
                let tall = at[1] - at[0];
                let seen = y + f64::from(tall) > 0.0 && y < page;
                // One with the keyboard stays, or it'd lose it.
                line.set_child_visible(seen || line.has_focus());
                if line.is_child_visible() {
                    let to = gsk::Transform::new().translate(&graphene::Point::new(0.0, y as f32));
                    line.allocate(width, tall, -1, Some(to));
                }
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let (width, height) = (self.obj().width() as f32, self.obj().height() as f32);
            let all = graphene::Rect::new(0.0, 0.0, width, height);
            let edge = (EDGE / height.max(1.0)).min(0.5);
            let stop = |at, alpha| gsk::ColorStop::new(at, gdk::RGBA::new(0.0, 0.0, 0.0, alpha));
            snapshot.push_mask(gsk::MaskMode::Alpha);
            snapshot.append_linear_gradient(
                &all,
                &graphene::Point::new(0.0, 0.0),
                &graphene::Point::new(0.0, height),
                &[stop(0.0, 0.0), stop(edge, 1.0), stop(1.0 - edge, 1.0), stop(1.0, 0.0)],
            );
            snapshot.pop();
            self.parent_snapshot(snapshot);
            snapshot.pop();
        }
    }

    impl Lines {
        fn set_across(&self, to: Option<gtk::Adjustment>) {
            self.hadjustment.replace(to);
        }

        fn set_down(&self, to: Option<gtk::Adjustment>) {
            if let (Some(old), Some(watching)) = (self.vadjustment.take(), self.watching.take()) {
                old.disconnect(watching);
            }
            if let Some(down) = &to {
                let obj = self.obj();
                let watching = down.connect_value_changed(glib::clone!(
                    #[weak]
                    obj,
                    move |_| {
                        if !obj.imp().ours.get() {
                            obj.by_hand();
                        }
                        obj.queue_allocate();
                    }
                ));
                self.watching.replace(Some(watching));
            }
            self.vadjustment.replace(to);
        }

        /// All of them, not only those in sight: the path goes by where each one is.
        fn measure_lines(&self, width: i32) {
            if self.measured.replace(width) == width {
                // Text that's grown, say.
                let tops = self.tops.borrow();
                let same = |(line, at): (&gtk::Button, &[i32])| {
                    line.measure(gtk::Orientation::Vertical, width).1 == at[1] - at[0]
                };
                if self.lines.borrow().iter().zip(tops.windows(2)).all(same) {
                    return;
                }
            }
            let mut tops = vec![0];
            for line in self.lines.borrow().iter() {
                let tall = line.measure(gtk::Orientation::Vertical, width).1;
                tops.push(tops.last().copied().unwrap_or(0) + tall);
            }
            let lyrics = self.lyrics.borrow();
            let path = lyrics.synced.then(|| {
                let starts: Vec<i64> = lyrics.lines.iter().map(|l| l.start.unwrap_or(0)).collect();
                let at: Vec<f64> = tops[..starts.len()].iter().map(|t| f64::from(*t)).collect();
                LyricsPath::new(&starts, &at, SMOOTHING, BAND)
            });
            self.path.replace(path);
            self.tops.replace(tops);
        }
    }
}

glib::wrapper! {
    pub struct Lines(ObjectSubclass<imp::Lines>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Scrollable;
}

impl Lines {
    /// Goes in a `GtkScrolledWindow`. `interactive`: they can be scrolled and pressed.
    pub fn new(place: &Rc<Place>, interactive: bool) -> Self {
        let lines: Self = glib::Object::new();
        let imp = lines.imp();
        imp.interactive.set(interactive);
        imp.place.set(place.clone()).ok();
        let weak = lines.downgrade();
        let pulse = Pulse::new(&lines, move |now| weak.upgrade().is_some_and(|lines| lines.beat(now)));
        imp.pulse.set(pulse).ok();
        lines
    }

    /// Another song's: with its breaks, if they're timed.
    pub fn show(&self, lyrics: Rc<Lyrics>) {
        let imp = self.imp();
        for line in imp.lines.take() {
            line.unparent();
        }
        let synced = lyrics.synced;
        let lines = lyrics.lines.iter().enumerate().map(|(i, line)| {
            let text = match line.is_note() {
                false => line.text.as_str(),
                true if synced => "♪",
                true => "",
            };
            let words = gtk::Label::builder()
                .label(text)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .natural_wrap_mode(gtk::NaturalWrapMode::None)
                .xalign(0.0)
                .build();
            let pressed = synced && imp.interactive.get();
            // Only words, to a screen reader, where there's nothing to press.
            let role = if pressed { gtk::AccessibleRole::Button } else { gtk::AccessibleRole::Generic };
            let button = gtk::Button::builder().child(&words).focusable(false).accessible_role(role).build();
            button.set_css_classes(if synced { &["flat", "line"] } else { &["flat", "line", "plain"] });
            button.set_can_target(pressed);
            button.connect_clicked(glib::clone!(
                #[weak(rename_to = all)]
                self,
                move |_| all.pressed(i)
            ));
            button.set_parent(self);
            button
        });
        imp.lines.replace(lines.collect());
        imp.lyrics.replace(lyrics);
        imp.measured.set(-1);
        imp.path.take();
        imp.placed.set(false);
        imp.glide.take();
        imp.hand.take();
        imp.active.take();
        imp.counted.take();
        if let Some(down) = self.vadjustment() {
            imp.ours.set(true);
            down.set_value(0.0);
            imp.ours.set(false);
        }
        self.queue_resize();
        self.wake();
    }

    pub fn set_playing(&self, playing: bool) {
        if self.imp().playing.replace(playing) != playing {
            self.wake();
        }
    }

    pub fn set_nudge(&self, ms: i64) {
        if self.imp().nudge.replace(ms) != ms {
            self.wake();
        }
    }

    pub fn is_synced(&self) -> bool {
        self.imp().lyrics.borrow().synced
    }

    fn wake(&self) {
        self.imp().clock.borrow_mut().stop();
        if let Some(pulse) = self.imp().pulse.get() {
            pulse.wake();
        }
    }

    fn by_hand(&self) {
        self.imp().hand.set(Some(glib::monotonic_time()));
        self.imp().glide.take();
    }

    /// Brings them to where the song is. Whether they're on the move.
    fn beat(&self, now: i64) -> bool {
        let imp = self.imp();
        let Some(place) = imp.place.get().filter(|_| self.is_synced()) else { return false };
        let playing = imp.playing.get();
        let at = if playing { imp.clock.borrow_mut().at(now, place.now()) } else { place.now() };
        let at = at * 1000.0 + imp.nudge.get() as f64;
        self.light(at);
        if imp.held.get() {
            self.by_hand();
        }
        if imp.hand.get().is_some_and(|hand| now - hand <= HOLD) {
            return playing;
        }
        self.follow(at, now);
        playing || imp.glide.get().is_some()
    }

    fn follow(&self, at: f64, now: i64) {
        let imp = self.imp();
        let to = imp.path.borrow().as_ref().map(|p| p.at(at));
        let (Some(down), Some(to)) = (self.vadjustment(), to) else { return };
        let was = down.value();
        let value = if !imp.placed.replace(true) {
            to
        } else {
            let line = {
                let (tops, i) = (imp.tops.borrow(), imp.active.get().unwrap_or(0));
                tops.get(i + 1).zip(tops.get(i)).map_or(40.0, |(end, top)| f64::from(end - top))
            };
            let glide = imp.glide.get().or_else(|| {
                let far = (to - was).abs();
                let takes = if far > f64::from(self.height()) { LONG_GLIDE } else { GLIDE };
                (far >= line / 2.0).then_some(Glide { from: was, began: now, takes })
            });
            let done = glide.map_or(1.0, |g| (now - g.began) as f64 / g.takes as f64);
            let glide = glide.filter(|_| done < 1.0 && adw::is_animations_enabled(self));
            imp.glide.set(glide);
            glide.map_or(to, |g| g.from + (to - g.from) * adw::Easing::EaseInOutCubic.ease(done.max(0.0)))
        };
        if value != was {
            imp.ours.set(true);
            down.set_value(value);
            imp.ours.set(false);
        }
    }

    /// Says which line's being sung.
    fn light(&self, at: f64) {
        let imp = self.imp();
        let lyrics = imp.lyrics.borrow().clone();
        let active = lyrics.line_at(at as i64);
        let lines = imp.lines.borrow();
        let words = |i: Option<usize>| i.and_then(|i| lines.get(i)?.child()).and_downcast::<gtk::Label>();
        let before = imp.active.replace(active);
        if before != active || !imp.placed.get() {
            for (i, line) in lines.iter().enumerate() {
                let class = match active {
                    Some(a) if i == a => "now",
                    Some(a) if i < a => "past",
                    _ => "coming",
                };
                if !line.has_css_class(class) {
                    line.set_css_classes(&["flat", "line", class]);
                }
                // Tab comes to the one being sung; the arrows go on from there.
                line.set_focusable(imp.interactive.get() && (i == active.unwrap_or(0) || line.has_focus()));
            }
            // It may have been counting down.
            if imp.counted.take().is_some()
                && let Some(words) = words(before)
            {
                words.set_label("♪");
            }
        }
        let left = active.and_then(|i| lyrics.countdown(i, at));
        if left != imp.counted.get()
            && let (Some(left), Some(words)) = (left, words(active))
        {
            imp.counted.set(Some(left));
            let left = countdown_text(left);
            words.set_markup(&format!(
                "♪<span size=\"75%\" weight=\"normal\" style=\"italic\" alpha=\"70%\">  {left}</span>"
            ));
        }
    }

    /// Goes to a line, and follows again at once.
    fn pressed(&self, i: usize) {
        let imp = self.imp();
        let start = imp.lyrics.borrow().lines.get(i).and_then(|l| l.start);
        if let (Some(start), Some(place)) = (start, imp.place.get()) {
            place.seek((start - imp.nudge.get()).max(0) as f64 / 1000.0);
            imp.hand.take();
            self.wake();
        }
    }

    fn listen(&self) {
        // A finger stops them where they are, before it's moved at all.
        let touch = gtk::EventControllerLegacy::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        touch.connect_event(glib::clone!(
            #[weak(rename_to = lines)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, event| {
                let held = match event.event_type() {
                    gdk::EventType::TouchBegin => true,
                    gdk::EventType::TouchEnd | gdk::EventType::TouchCancel => false,
                    _ => return glib::Propagation::Proceed,
                };
                if lines.imp().interactive.get() {
                    lines.imp().held.set(held);
                    lines.by_hand();
                }
                glib::Propagation::Proceed
            }
        ));
        self.add_controller(touch);
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = lines)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, held| {
                let by = match key {
                    gdk::Key::Up | gdk::Key::KP_Up => -1,
                    gdk::Key::Down | gdk::Key::KP_Down => 1,
                    _ => return glib::Propagation::Proceed,
                };
                let plain = held.difference(gdk::ModifierType::LOCK_MASK).is_empty();
                if plain && lines.step(by) { glib::Propagation::Stop } else { glib::Propagation::Proceed }
            }
        ));
        self.add_controller(keys);
    }

    /// The keyboard to the line above or below. False at the ends.
    fn step(&self, by: isize) -> bool {
        let lines = self.imp().lines.borrow().clone();
        let Some(here) = lines.iter().position(|l| l.has_focus()) else { return false };
        let Some(to) = here.checked_add_signed(by).filter(|to| *to < lines.len()) else { return false };
        self.by_hand();
        let top = self.imp().tops.borrow().get(to).copied();
        if let (Some(down), Some(top)) = (self.vadjustment(), top) {
            // Its place there is where it'd be sung.
            down.set_value(f64::from(top));
        }
        lines[to].set_focusable(true);
        lines[to].set_child_visible(true);
        lines[to].grab_focus();
        lines[here].set_focusable(false);
        true
    }
}
