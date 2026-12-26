//! The lyrics in the cover's place: the server's, or failing that lrclib.net's, once somebody's said they may be looked up.

use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::{Rc, Weak},
    time::Duration,
};

use adw::prelude::*;
use gtk::glib;
use seidr_core::{connect::QueueEntry, lyrics::Lyrics, online_lyrics::Song};
use seidr_i18n::tr;

use super::{lines::Lines, place::Place, timing::Timing};
use crate::{
    backend,
    browse::{Held, follow, go},
    state::Kind,
    window::Window,
};

/// After the last press of the timing's buttons, it's sent.
const SENT_AFTER: Duration = Duration::from_millis(800);

#[derive(Clone, Default)]
enum Found {
    #[default]
    Busy,
    /// With its breaks: what shows, and what a break is looked for in.
    There(Rc<Lyrics>),
    /// The server has none.
    None,
    NoneOnline,
    Failed,
    FailedOnline,
}

struct Of {
    id: String,
    song: Song,
    length: Option<i64>,
}

pub struct Pane {
    pub root: gtk::Overlay,
    window: glib::WeakRef<Window>,
    stack: gtk::Stack,
    lines: Lines,
    words: gtk::Label,
    look_up: gtk::Button,
    timing: OnceCell<Rc<Timing>>,
    of: RefCell<Option<Of>>,
    found: RefCell<Found>,
    open: Cell<bool>,
    /// Finding them, from the server or online.
    finding: RefCell<Option<Held>>,
    /// A nudge that isn't kept yet.
    unsent: RefCell<Option<(String, i64)>>,
    sending: RefCell<Option<Held>>,
    going: RefCell<Vec<Held>>,
    /// Told when `is_open` or `can_open` may have changed.
    changed: Box<dyn Fn()>,
}

impl Pane {
    pub fn new(window: &Window, place: &Rc<Place>, changed: impl Fn() + 'static) -> Rc<Self> {
        let lines = Lines::new(place, true);
        let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&lines).build();
        scroller.add_css_class("follows");
        let words =
            gtk::Label::builder().wrap(true).justify(gtk::Justification::Center).css_classes(["title-4"]).build();
        let look_up = gtk::Button::builder().label(tr!(lyrics_look_up)).css_classes(["pill"]).build();
        crate::widgets::let_wrap(&look_up);
        look_up.set_halign(gtk::Align::Center);
        let note =
            gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18).valign(gtk::Align::Center).build();
        note.append(&words);
        note.append(&look_up);
        let busy = adw::Spinner::builder().width_request(48).height_request(48).halign(gtk::Align::Center).build();
        let stack = gtk::Stack::builder().vhomogeneous(false).hhomogeneous(false).build();
        stack.add_named(&busy, Some("busy"));
        stack.add_named(&scroller, Some("lines"));
        stack.add_named(&note, Some("note"));
        let root = gtk::Overlay::builder().child(&stack).build();

        let pane = Rc::new(Self {
            root,
            window: window.downgrade(),
            stack,
            lines,
            words,
            look_up,
            timing: OnceCell::new(),
            of: RefCell::default(),
            found: RefCell::default(),
            open: Cell::default(),
            finding: RefCell::default(),
            unsent: RefCell::default(),
            sending: RefCell::default(),
            going: RefCell::default(),
            changed: Box::new(changed),
        });
        let weak = Rc::downgrade(&pane);
        let timing = Timing::new(&pane.root, move |ms, done| {
            if let Some(pane) = weak.upgrade() {
                pane.nudged(ms, done);
            }
        });
        pane.timing.set(timing).ok();
        let weak = Rc::downgrade(&pane);
        pane.look_up.connect_clicked(move |_| {
            if let Some(pane) = weak.upgrade() {
                pane.ask_or_find(false);
            }
        });
        if let Ok(engine) = backend::engine() {
            let weak = Rc::downgrade(&pane);
            let news = follow(engine.offsets.news(), move |_| {
                if let Some(pane) = weak.upgrade() {
                    pane.take_nudge();
                }
            });
            pane.going.borrow_mut().push(news);
        }
        pane.show(Found::Busy);
        pane
    }

    /// The timing's, over the lyrics.
    pub fn button(&self) -> Option<&gtk::MenuButton> {
        self.timing.get().map(|timing| &timing.button)
    }

    pub fn is_open(&self) -> bool {
        self.open.get()
    }

    /// Whether there's anything to open them for, or to close.
    pub fn can_open(&self) -> bool {
        self.open.get() || !matches!(*self.found.borrow(), Found::None) || self.may_look_up()
    }

    /// Lyrics are on show, not a note that there are none.
    pub fn has_lyrics(&self) -> bool {
        self.open.get() && matches!(*self.found.borrow(), Found::There(_))
    }

    pub fn set_open(self: &Rc<Self>, open: bool) {
        if self.open.replace(open) == open {
            return;
        }
        if open && self.offers() {
            self.ask_or_find(true);
        }
        (self.changed)();
    }

    pub fn set_playing(&self, playing: bool) {
        self.lines.set_playing(playing);
    }

    /// Alt+Up and Alt+Down. False if there's nothing to move.
    pub fn nudge(&self, steps: i64) -> bool {
        let there = self.has_lyrics() && self.lines.is_synced();
        if let Some(timing) = self.timing.get().filter(|_| there) {
            timing.nudge(steps);
        }
        there
    }

    /// Nobody would lose their place in them, `at` seconds in and for `ms` from there.
    pub fn is_quiet(&self, at: f64, playing: bool, ms: i64) -> bool {
        let Found::There(lyrics) = &*self.found.borrow() else { return true };
        !self.open.get() || !playing || (lyrics.synced && lyrics.quiet_at((at * 1000.0) as i64 + self.nudge_now(), ms))
    }

    fn nudge_now(&self) -> i64 {
        let id = self.of.borrow().as_ref().map(|of| of.id.clone());
        let unsent = self.unsent.borrow().as_ref().filter(|(song, _)| Some(song) == id.as_ref()).map(|u| u.1);
        unsent.or_else(|| Some(backend::engine().ok()?.offsets.get(&id?))).unwrap_or(0)
    }

    /// Another song, or none.
    pub fn set_song(self: &Rc<Self>, entry: Option<&QueueEntry>) {
        if self.of.borrow().as_ref().map(|of| &of.id) == entry.map(|e| &e.song_id) {
            return;
        }
        self.send_nudge();
        self.finding.take();
        self.of.replace(entry.map(|e| Of {
            id: e.song_id.clone(),
            song: Song {
                title: e.title.clone(),
                artist: e.artist.clone(),
                album: e.album.clone(),
                seconds: e.duration.max(0).into(),
            },
            length: Some(i64::from(e.duration) * 1000).filter(|ms| *ms > 0),
        }));
        self.show(Found::Busy);
        self.take_nudge();
        if entry.is_some() {
            self.load();
        }
    }

    fn load(self: &Rc<Self>) {
        let Ok(engine) = backend::engine() else { return };
        let (library, online, mut status) =
            (engine.library.clone(), engine.online_lyrics.clone(), engine.status.watch());
        drop(engine);
        let Some((id, song)) = self.of.borrow().as_ref().map(|of| (of.id.clone(), of.song.clone())) else { return };
        let weak = Rc::downgrade(self);
        self.finding.replace(Some(go(async move {
            loop {
                let returns = status.borrow_and_update().returns;
                let Ok(engine) = backend::engine() else { return };
                let (from, which, about) = (library.clone(), id.clone(), song.clone());
                let got = engine.spawn(async move { from.lyrics(&which, &about.artist, &about.title).await });
                drop(engine);
                let got = got.await;
                let Some(pane) = weak.upgrade() else { return };
                match got {
                    Ok(Some(lyrics)) => return pane.show(Found::There(Rc::new((*lyrics).clone()))),
                    Ok(None) => {
                        let kept = if pane.may_look_up() { online.kept(&song).await } else { None };
                        pane.show(kept.map_or(Found::None, |l| Found::There(Rc::new(l))));
                        if pane.open.get() && pane.offers() && looks_by_itself() {
                            pane.find();
                        }
                        return;
                    }
                    Err(_) => pane.show(Found::Failed),
                }
                drop(pane);
                while status.borrow_and_update().returns == returns {
                    if status.changed().await.is_err() {
                        return;
                    }
                }
            }
        })));
    }

    /// For a grown-up who's signed in, and a song that has a name.
    fn may_look_up(&self) -> bool {
        let grown_up = self.window.upgrade().and_then(|w| w.state().kind()) == Some(Kind::GrownUp);
        let named = |of: &Of| !of.song.title.is_empty() && !of.song.artist.is_empty();
        grown_up && self.of.borrow().as_ref().is_some_and(named)
    }

    fn offers(&self) -> bool {
        matches!(*self.found.borrow(), Found::None | Found::FailedOnline) && self.may_look_up()
    }

    /// `opening`: they were opened for it, so Not now closes them again.
    fn ask_or_find(self: &Rc<Self>, opening: bool) {
        if looks_by_itself() {
            return self.find();
        }
        let Some(window) = self.window.upgrade() else { return };
        let dialog = adw::AlertDialog::new(Some(tr!(lyrics_look_up_title)), Some(tr!(lyrics_look_up_text)));
        dialog.add_responses(&[
            ("once", tr!(lyrics_look_up_once)),
            ("always", tr!(lyrics_look_up_always)),
            ("no", tr!(share_not_now)),
        ]);
        dialog.set_response_appearance("once", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("once"));
        dialog.set_close_response("no");
        let weak: Weak<Self> = Rc::downgrade(self);
        let asked = self.of.borrow().as_ref().map(|of| of.id.clone());
        dialog.choose(Some(&window), None::<&gtk::gio::Cancellable>, move |answer| {
            let Some(pane) = weak.upgrade() else { return };
            if answer == "always"
                && let Ok(engine) = backend::engine()
            {
                engine.choices.set_look_up_lyrics(true);
            }
            let same = pane.of.borrow().as_ref().map(|of| &of.id) == asked.as_ref();
            match answer.as_str() {
                "no" if opening && same => pane.set_open(false),
                "no" => {}
                _ if (same || answer == "always") && pane.offers() => pane.find(),
                _ => {}
            }
        });
    }

    fn find(self: &Rc<Self>) {
        let Ok(engine) = backend::engine() else { return };
        let Some(song) = self.of.borrow().as_ref().map(|of| of.song.clone()) else { return };
        self.show(Found::Busy);
        let online = engine.online_lyrics.clone();
        let asked = engine.spawn(async move { online.find(&song).await });
        let weak = Rc::downgrade(self);
        self.finding.replace(Some(go(async move {
            let got = asked.await;
            if let Some(pane) = weak.upgrade() {
                pane.show(match got {
                    Ok(Some(lyrics)) => Found::There(Rc::new(lyrics)),
                    Ok(None) => Found::NoneOnline,
                    Err(_) => Found::FailedOnline,
                });
            }
        })));
    }

    fn show(&self, found: Found) {
        let found = match found {
            Found::There(lyrics) => {
                let length = self.of.borrow().as_ref().and_then(|of| of.length);
                Found::There(Rc::new(lyrics.with_breaks(length)))
            }
            other => other,
        };
        let words = match &found {
            Found::Busy | Found::There(_) => "",
            Found::None => tr!(lyrics_none),
            Found::NoneOnline => tr!(lyrics_none_online),
            Found::Failed | Found::FailedOnline => tr!(lyrics_failed),
        };
        let mut timed = false;
        let page = match &found {
            Found::Busy => "busy",
            Found::There(lyrics) => {
                timed = lyrics.synced;
                self.lines.show(lyrics.clone());
                "lines"
            }
            _ => "note",
        };
        self.found.replace(found);
        self.words.set_label(words);
        self.look_up.set_visible(self.offers());
        self.stack.set_visible_child_name(page);
        if let Some(timing) = self.timing.get() {
            timing.set_there(timed);
        }
        (self.changed)();
    }

    // -- the timing

    /// What's kept, unless there's a newer one here.
    fn take_nudge(&self) {
        let ms = self.nudge_now();
        self.lines.set_nudge(ms);
        if let Some(timing) = self.timing.get() {
            timing.set(ms);
        }
    }

    fn nudged(self: &Rc<Self>, ms: i64, done: bool) {
        let Some(id) = self.of.borrow().as_ref().map(|of| of.id.clone()) else { return };
        self.lines.set_nudge(ms);
        self.unsent.replace(Some((id, ms)));
        self.sending.take();
        if done {
            let weak = Rc::downgrade(self);
            self.sending.replace(Some(go(async move {
                glib::timeout_future(SENT_AFTER).await;
                if let Some(pane) = weak.upgrade() {
                    pane.send_nudge();
                }
            })));
        }
    }

    pub fn send_nudge(&self) {
        if let Some((song, ms)) = self.unsent.take()
            && let Ok(engine) = backend::engine()
        {
            engine.offsets.set(&song, ms);
        }
    }
}

fn looks_by_itself() -> bool {
    backend::engine().is_ok_and(|e| e.choices.now().look_up_lyrics)
}
