//! Now Playing: the song that's on, over the whole window. `stage` places its parts, `lyrics` takes the cover's place when
//! they're wanted, and `rest` is what becomes of it when it's left alone.

pub mod awake;
pub mod lines;
mod lyrics;
mod menu;
pub mod place;
mod pulse;
mod rest;
mod stage;
mod timing;

use std::{
    cell::{Cell, OnceCell, RefCell},
    iter,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use adw::prelude::*;
use gtk::{gdk, glib, pango};
use seidr_core::{art_pages::QueuedArt, format::duration, song_clock::SongClock};
use seidr_engine::{db::Store, queue::Shown};
use seidr_i18n::tr;

pub use self::awake::Awake;
use self::{lyrics::Pane, place::Place, pulse::Pulse, rest::Rest, stage::Stage};
use crate::{
    backend,
    browse::{Held, follow, go, pictures},
    clean, clock,
    connect::{self, play_on},
    listening::private,
    sheets::Layer,
    state::{Kind, State},
    theme::{self, ArtLook, TintedPage},
    together,
    widgets::{cover_pager::CoverPager, scrubber::Scrubber},
    window::Window,
};

/// After coming back to the window, this long, what changed meanwhile is simply there.
const CATCHING_UP: Duration = Duration::from_millis(1500);
const KEEP_AWAKE: &str = "keep_awake";

struct NowPlaying {
    window: glib::WeakRef<Window>,
    /// Another device's music: it's the whole window, with Disconnect and no way down.
    visit: bool,
    whole: gtk::Stack,
    tinted: TintedPage,
    stage: Stage,
    from: gtk::Label,
    art_place: adw::Bin,
    /// The cover, or the lyrics.
    art: gtk::Stack,
    pager: CoverPager,
    pane: OnceCell<Rc<Pane>>,
    title: gtk::Label,
    artist: gtk::Label,
    scrubber: Scrubber,
    play: gtk::Button,
    next: gtk::Button,
    transport: gtk::Box,
    lyrics: gtk::ToggleButton,
    place: Rc<Place>,
    clock: RefCell<SongClock>,
    /// The last frame's time.
    frame: Cell<i64>,
    pulse: OnceCell<Rc<Pulse>>,
    rest: OnceCell<Rc<Rest>>,
    /// For the setting, and for lyrics.
    awake: [Awake; 2],
    shown: RefCell<Shown>,
    /// The cover its colours are from, or on their way from.
    coloured: RefCell<Option<Option<String>>>,
    colouring: RefCell<Option<Held>>,
    back: Cell<Option<Instant>>,
}

fn round(icon: &str, name: &str, action: &str) -> gtk::Button {
    gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(name)
        .action_name(action)
        .valign(gtk::Align::Center)
        .css_classes(["flat", "circular"])
        .build()
}

fn close_button() -> gtk::Button {
    round("go-down-symbolic", tr!(common_close), "win.back")
}

/// The heart, for the song that's on. Not for the guest, who can't.
fn heart(window: &Window) -> gtk::Button {
    let heart = round("seidr-heart-symbolic", tr!(menu_love), "win.love");
    let state = window.state();
    let look = glib::clone!(
        #[weak]
        heart,
        #[weak]
        state,
        move || {
            let song = state.playing().song();
            let on = !song.is_empty() && crate::browse::songs::is_loved(&song);
            heart.set_tooltip_text(Some(if on { tr!(menu_unlove) } else { tr!(menu_love) }));
            if on {
                heart.add_css_class("on")
            } else {
                heart.remove_css_class("on")
            }
            heart.set_icon_name(if on { "seidr-heart-symbolic" } else { "seidr-heart-outline-symbolic" });
            heart.set_visible(state.kind().is_some_and(|k| k != Kind::Guest));
        }
    );
    look();
    let again = look.clone();
    state.playing().connect_song_notify(move |_| again());
    let again = look.clone();
    state.connect_account_notify(move |_| again());
    if let Ok(engine) = backend::engine() {
        follow(engine.library.loved(), move |_| look()).for_good();
    }
    heart
}

fn queue_button() -> gtk::Button {
    round("seidr-queue-symbolic", tr!(player_queue), "win.queue")
}

/// The setting: this computer's, off to begin with.
fn follow_setting(state: &State) {
    let Ok(engine) = backend::engine() else { return };
    state.set_keep_awake(engine.prefs.get(Store::Device, KEEP_AWAKE).as_deref() == Some("true"));
    state.connect_keep_awake_notify(|state| {
        if let Ok(engine) = backend::engine() {
            engine.prefs.set(Store::Device, KEEP_AWAKE, state.keep_awake().then_some("true"));
        }
    });
}

/// Once the window has its pages.
pub fn add(window: &Window) {
    if let Some(end) = window.bar_end() {
        end.append(&heart(window));
        end.append(&play_on::button());
        end.append(&queue_button());
    }
    if backend::engine().is_err() {
        return;
    }
    follow_setting(&window.state());
    let playing = NowPlaying::new(window, false);
    window.set_sheet(Layer::NowPlaying, &playing.tinted, &playing.play);
    playing.begin(window);
}

/// The same for another device's music, in `ground`. Returns what gets the keyboard.
pub fn add_visit(window: &Window, ground: &adw::Bin) -> gtk::Button {
    let playing = NowPlaying::new(window, true);
    ground.set_child(Some(&window.toasts().over(&playing.tinted)));
    let play = playing.play.clone();
    playing.begin(window);
    play
}

/// Who's playing, and from where.
fn visitor() -> gtk::Label {
    let line = gtk::Label::builder().ellipsize(pango::EllipsizeMode::End).css_classes(["heading"]).build();
    if let Ok(engine) = backend::engine() {
        let weak = line.downgrade();
        follow(engine.connect.visit(), move |visit| {
            if let Some((line, visit)) = weak.upgrade().zip(visit) {
                let from = connect::named(&visit.from);
                line.set_label(&tr!(player_playing_for, user = visit.user, device = from));
            }
        })
        .for_good();
    }
    line
}

fn disconnect_button() -> gtk::Button {
    let button = gtk::Button::builder()
        .icon_name("seidr-disconnect-symbolic")
        .tooltip_text(tr!(player_disconnect))
        .css_classes(["flat", "circular"])
        .build();
    button.connect_clicked(|_| {
        if let Ok(engine) = backend::engine() {
            engine.connect.disconnect();
        }
    });
    button
}

impl NowPlaying {
    /// Once it's in its place.
    fn begin(self: Rc<Self>, window: &Window) {
        let Ok(engine) = backend::engine() else { return };
        // After its place's own, so messages come here while this is in front.
        self.art_place.set_child(Some(&window.toasts().over(&self.art)));
        self.connect(window);
        let playing = self;
        let weak = Rc::downgrade(&playing);
        follow(engine.queue.watch(), move |shown| {
            if let Some(playing) = weak.upgrade() {
                playing.show(shown);
            }
        })
        .for_good();
        // As long as the window.
        let kept = RefCell::new(Some(playing));
        window.connect_destroy(move |_| drop(kept.take()));
    }

    fn new(window: &Window, visit: bool) -> Rc<Self> {
        let small = |classes: &[&str]| {
            gtk::Label::builder().ellipsize(pango::EllipsizeMode::End).css_classes(classes.to_vec()).build()
        };
        let from = small(&["heading"]);
        let where_from = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).build();
        let over = small(&["caption", "dimmed"]);
        over.set_label(tr!(player_playing_from));
        if visit {
            where_from.append(&visitor());
        } else {
            where_from.append(&over);
            where_from.append(&from);
            let pills = gtk::Box::builder().spacing(6).halign(gtk::Align::Center).build();
            pills.append(&clean::pill(window));
            pills.append(&private::pill());
            where_from.append(&pills);
        }
        let header = adw::HeaderBar::builder().title_widget(&where_from).css_classes(["flat"]).build();
        header.pack_end(&window.restore_button());
        if visit {
            header.pack_end(&disconnect_button());
        } else {
            header.pack_start(&close_button());
        }

        let pager = CoverPager::new(
            |id, cover| {
                let Some(id) = id else { return };
                let held = pictures::fill(cover, &[id.to_owned()], pictures::Size::Playing);
                let held = RefCell::new(Some(held));
                cover.connect_destroy(move |_| drop(held.take()));
            },
            |key| {
                if let Ok(engine) = backend::engine() {
                    engine.queue.play_at(key);
                }
            },
        );
        let art = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).build();
        art.add_named(&pager, Some("cover"));
        let art_place = adw::Bin::new();

        let line = |classes: &[&str]| {
            let label = small(classes);
            label.set_xalign(0.0);
            label
        };
        // Over the middle of the controls, whatever the window's shape.
        let (title, artist) = (small(&["title-2"]), small(&["artist"]));
        let (passed, left) = (line(&["numeric", "caption"]), line(&["numeric", "caption"]));
        left.set_hexpand(true);
        left.set_xalign(1.0);
        let place = Rc::new(Place::new(window));
        let seeks = place.clone();
        let moved = glib::clone!(
            #[weak]
            passed,
            #[weak]
            left,
            move |at: f64, length: f64| {
                passed.set_label(&duration(at as i64));
                left.set_label(&format!("−{}", duration(length as i64 - at as i64)));
            }
        );
        let scrubber = Scrubber::new(moved, move |to| seeks.seek(to));
        let times = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        times.append(&passed);
        times.append(&left);
        let song = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["song"]).build();
        for part in [title.upcast_ref::<gtk::Widget>(), artist.upcast_ref(), scrubber.upcast_ref(), times.upcast_ref()]
        {
            song.append(part);
        }

        let previous = round("media-skip-backward-symbolic", tr!(player_previous), "win.previous");
        let next = round("media-skip-forward-symbolic", tr!(player_next), "win.next");
        let play = round("media-playback-start-symbolic", tr!(player_play), "win.play-pause");
        play.set_css_classes(&["circular", "suggested-action", "play"]);
        let transport = gtk::Box::builder().halign(gtk::Align::Center).css_classes(["transport"]).build();
        for button in [&previous, &play, &next] {
            transport.append(button);
        }
        let lyrics = gtk::ToggleButton::builder()
            .icon_name("seidr-lyrics-symbolic")
            .tooltip_text(tr!(player_lyrics))
            .css_classes(["flat", "circular"])
            .build();
        let buttons = gtk::Box::builder().spacing(4).css_classes(["buttons"]).build();
        // As on Android, after the heart: devices, people, lyrics, visualiser, queue.
        buttons.append(&heart(window));
        if !visit {
            buttons.append(&play_on::button());
        }
        buttons.append(&together::button(false));
        buttons.append(&lyrics);
        buttons.append(&round("seidr-visualiser-symbolic", tr!(player_visualiser), "win.visualiser"));
        buttons.append(&queue_button());
        // Six of them are wider than a phone with the space they'd like between them, so there they come closer.
        let mut across = 0;
        for button in iter::successors(buttons.first_child(), |b| b.next_sibling()) {
            button.set_hexpand(true);
            button.set_halign(gtk::Align::Center);
            across += 56;
        }
        let buttons = adw::Clamp::builder().maximum_size(across).tightening_threshold(across).child(&buttons).build();
        let controls = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["under"]).build();
        controls.append(&transport);
        controls.append(&buttons);
        controls.append(&together::line());
        if !visit {
            controls.append(&play_on::pill());
            controls.append(&play_on::volume());
        }

        let stage = Stage::new(&header, &art_place, &song, &controls);
        let with_others = adw::Bin::builder().halign(gtk::Align::Center).child(&together::button(true)).build();
        let nothing = adw::ToolbarView::builder()
            .content(
                &adw::StatusPage::builder()
                    .icon_name("audio-x-generic-symbolic")
                    .title(tr!(player_nothing_playing))
                    .child(&with_others)
                    .build(),
            )
            .build();
        let bare = adw::HeaderBar::builder().show_title(false).build();
        bare.pack_end(&window.restore_button());
        if visit {
            bare.set_title_widget(Some(&visitor()));
            bare.set_show_title(true);
            bare.pack_end(&disconnect_button());
        } else {
            bare.pack_start(&close_button());
        }
        nothing.add_top_bar(&bare);
        let whole = gtk::Stack::builder().hhomogeneous(false).vhomogeneous(false).build();
        whole.add_named(&nothing, Some("nothing"));
        // Text at twice the size may not fit a small window.
        let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&stage).build();
        whole.add_named(&scroller, Some("song"));
        let tinted = TintedPage::new(&whole);
        tinted.snap(Some(ArtLook::GREY));
        header.pack_end(&menu::button(window, &tinted));

        Rc::new(Self {
            window: window.downgrade(),
            visit,
            whole,
            tinted,
            stage,
            from,
            art_place,
            art,
            pager,
            pane: OnceCell::new(),
            title,
            artist,
            scrubber,
            play,
            next,
            transport,
            lyrics,
            place,
            clock: RefCell::default(),
            frame: Cell::default(),
            pulse: OnceCell::new(),
            rest: OnceCell::new(),
            awake: Default::default(),
            shown: RefCell::default(),
            coloured: RefCell::default(),
            colouring: RefCell::default(),
            back: Cell::default(),
        })
    }

    fn connect(self: &Rc<Self>, window: &Window) {
        let this = |f: fn(&Rc<Self>)| {
            let weak = Rc::downgrade(self);
            move || {
                if let Some(this) = weak.upgrade() {
                    f(&this);
                }
            }
        };
        let pane = Pane::new(window, &self.place, this(Self::look_lyrics));
        self.art.add_named(&pane.root, Some("lyrics"));
        if let Some(button) = pane.button() {
            self.stage.set_button(button);
        }
        self.pane.set(pane).ok();
        self.lyrics.connect_clicked({
            let weak = Rc::downgrade(self);
            move |button| {
                if let Some(pane) = weak.upgrade().and_then(|t| t.pane.get().cloned()) {
                    pane.set_open(button.is_active());
                }
            }
        });

        let weak = Rc::downgrade(self);
        let pulse = Pulse::new(&self.stage, move |now| weak.upgrade().is_some_and(|this| this.beat(now)));
        self.pulse.set(pulse).ok();

        let click = gtk::GestureClick::new();
        click.connect_released(|click, _, _, _| {
            if let Some(cover) = click.widget() {
                cover.activate_action("win.play-pause", None).ok();
            }
        });
        self.pager.add_controller(click);

        let [playing, key, quiet] = [Rc::downgrade(self), Rc::downgrade(self), Rc::downgrade(self)];
        let rest = Rest::new(
            window,
            &self.tinted,
            &self.stage,
            move || playing.upgrade().is_some_and(|this| this.may_rest()),
            move || key.upgrade().map(|this| this.place.key()).unwrap_or_default(),
            move || {
                quiet.upgrade().is_none_or(|this| {
                    let playing = this.shown.borrow().playing;
                    this.pane.get().is_none_or(|pane| pane.is_quiet(this.place.now(), playing, rest::QUIET))
                })
            },
        );
        self.rest.set(rest).ok();

        let look = this(Self::look_around);
        window.connect_sheets_changed({
            let look = look.clone();
            move || look()
        });
        window.state().connect_keep_awake_notify({
            let look = look.clone();
            move |_| look()
        });
        let came = this(|this| {
            let away = this.window.upgrade().is_none_or(|w| w.is_suspended());
            this.back.set((!away).then(Instant::now));
        });
        window.connect_suspended_notify({
            let came = came.clone();
            move |_| came()
        });
        self.stage.connect_map(move |_| {
            came();
            clock::look();
        });
        // What's only for whoever's looking is found when somebody is.
        self.tinted.connect_map({
            let find = this(Self::find_lyrics);
            move |_| find()
        });
        self.tinted.connect_unmap({
            let send = this(|this| {
                if let Some(pane) = this.pane.get() {
                    pane.send_nudge();
                }
            });
            move |_| send()
        });

        let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, held| {
            let by = match key {
                gdk::Key::Up | gdk::Key::KP_Up => 1,
                gdk::Key::Down | gdk::Key::KP_Down => -1,
                _ => return glib::Propagation::Proceed,
            };
            let ours = held.difference(gdk::ModifierType::LOCK_MASK) == gdk::ModifierType::ALT_MASK;
            let done = weak.upgrade().filter(|_| ours).is_some_and(|t| t.pane.get().is_some_and(|p| p.nudge(by)));
            if done { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        });
        self.tinted.add_controller(keys);
    }

    fn may_rest(&self) -> bool {
        let Some(window) = self.window.upgrade() else { return false };
        window.state().keep_awake() && self.is_in_front(&window) && !self.shown.borrow().queue.is_empty()
    }

    fn is_in_front(&self, window: &Window) -> bool {
        if window.is_visited() != self.visit {
            return false;
        }
        window.top_sheet() == if self.visit { None } else { Some(Layer::NowPlaying) }
    }

    /// The setting, the song, or what's in front has changed.
    fn look_around(self: &Rc<Self>) {
        let Some(window) = self.window.upgrade() else { return };
        let on = self.is_in_front(&window) && self.shown.borrow().playing;
        self.awake[0].set(&window, on && window.state().keep_awake());
        self.awake[1].set(&window, on && self.pane.get().is_some_and(|pane| pane.has_lyrics()));
        if let Some(rest) = self.rest.get() {
            rest.look();
        }
    }

    /// Nobody saw it change.
    fn at_once(&self) -> bool {
        self.back.get().is_none_or(|back| back.elapsed() < CATCHING_UP)
    }

    fn beat(&self, now: i64) -> bool {
        let (playing, place) = (self.shown.borrow().playing, self.place.now());
        let since = (now - self.frame.replace(now)).clamp(0, 100_000) as f64 / 1e6;
        let at = if playing {
            self.clock.borrow_mut().at(now, place)
        } else {
            self.clock.borrow_mut().stop();
            place
        };
        self.scrubber.set_position(at, since);
        playing
    }

    fn show(self: &Rc<Self>, shown: Shown) {
        let before = self.shown.replace(shown.clone());
        let queue = &shown.queue;
        self.whole.set_visible_child_name(if queue.is_empty() { "nothing" } else { "song" });
        if let (Some(entry), Some(at)) = (queue.current(), queue.at()) {
            self.place.is_at(&entry.key);
            self.title.set_label(&entry.title);
            self.artist.set_label(&entry.artist);
            let from = queue.context().and_then(|e| e.ctx_name.as_deref()).filter(|name| !name.is_empty());
            self.from.set_label(from.unwrap_or(tr!(player_queue)));
            self.scrubber.set_length(shown.length.unwrap_or(0.0));
            if !Arc::ptr_eq(&before.queue, queue) || self.coloured.borrow().is_none() {
                let art = |e: &seidr_core::queue::Entry| QueuedArt {
                    key: e.key.clone(),
                    album_id: e.album_id.clone(),
                    cover: e.cover_art.clone(),
                };
                self.pager.show(queue.entries().iter().map(art).collect(), at, self.at_once());
                self.colour(entry.cover_art.clone());
            }
        } else {
            self.place.is_at("");
        }
        self.find_lyrics();
        self.scrubber.set_playing(shown.playing);
        if let Some(pane) = self.pane.get() {
            pane.set_playing(shown.playing);
        }
        let on = shown.playing;
        self.play.set_icon_name(if on { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" });
        self.play.set_tooltip_text(Some(if on { tr!(player_pause) } else { tr!(player_play) }));
        self.show_next(queue.has_next());
        if let Some(pulse) = self.pulse.get() {
            pulse.wake();
        }
        self.look_around();
    }

    /// It keeps its room when there's nothing next, so nothing shifts, and its half of what's behind them goes too.
    fn show_next(&self, there: bool) {
        if !there && self.next.has_focus() {
            self.play.grab_focus();
        }
        self.next.set_opacity(if there { 1.0 } else { 0.0 });
        if there {
            self.transport.remove_css_class("last");
        } else {
            self.transport.add_css_class("last");
        }
        self.next.set_can_target(there);
        self.next.set_focusable(there);
        self.next.update_state(&[gtk::accessible::State::Hidden(!there)]);
    }

    /// From this cover, once they're known: until then the last ones stay.
    fn colour(self: &Rc<Self>, cover: Option<String>) {
        if self.coloured.borrow().as_ref() == Some(&cover) {
            return;
        }
        self.coloured.replace(Some(cover.clone()));
        self.colouring.take();
        let Some(id) = cover else { return self.show_colours(ArtLook::GREY) };
        if let Some(look) = theme::cached(&id) {
            return self.show_colours(look);
        }
        let weak = Rc::downgrade(self);
        self.colouring.replace(Some(go(async move {
            let look = match pictures::persist(|| pictures::file(&id, theme::READ_AT)).await {
                Some(file) => theme::read_cover(&id, file).await.unwrap_or(ArtLook::GREY),
                None => ArtLook::GREY,
            };
            if let Some(this) = weak.upgrade() {
                this.show_colours(look);
            }
        })));
    }

    fn show_colours(&self, look: ArtLook) {
        if self.at_once() { self.tinted.snap(Some(look)) } else { self.tinted.show(Some(look)) }
    }

    fn find_lyrics(self: &Rc<Self>) {
        if let Some(pane) = self.pane.get().filter(|_| self.tinted.is_mapped()) {
            pane.set_song(self.shown.borrow().queue.current().map(|e| &**e));
        }
    }

    fn look_lyrics(self: &Rc<Self>) {
        let Some(pane) = self.pane.get() else { return };
        let open = pane.is_open();
        self.lyrics.set_active(open);
        self.lyrics.set_sensitive(pane.can_open());
        self.lyrics.set_tooltip_text(Some(if open { tr!(player_hide_lyrics) } else { tr!(player_lyrics) }));
        self.art.set_visible_child_name(if open { "lyrics" } else { "cover" });
        self.look_around();
    }
}
