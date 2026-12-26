//! What can be up over the picture, one at a time (`core::vis::Page`): the preset's name and buttons, the song, its
//! playlist's picture, the lyrics, or what's next. White, with a dark halo: a preset can be any colour.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::{glib, pango};
use seidr_core::{art_pages::QueuedArt, queue::Entry, vis};
use seidr_engine::queue::Shown;
use seidr_i18n::tr;

use crate::{
    backend,
    browse::{Held, follow, go, pictures},
    now_playing::{lines::Lines, place::Place},
    widgets::{
        cover::Cover,
        cover_pager::{CoverPager, SLIDE_MS},
    },
};

/// Round the big cover, for its shadow: it's clipped to its own place.
const ROOM: i32 = 48;
const NEXT: usize = 12;

fn label(classes: &[&str]) -> gtk::Label {
    gtk::Label::builder().ellipsize(pango::EllipsizeMode::End).css_classes(classes.to_vec()).build()
}

fn column(spacing: i32) -> gtk::Box {
    gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(spacing).build()
}

pub fn round(icon: &str, name: &str) -> gtk::Button {
    let button = gtk::Button::builder().icon_name(icon).tooltip_text(name).valign(gtk::Align::Center).build();
    button.set_css_classes(&["flat", "circular", "over"]);
    button
}

/// The preset that's on: hide it, the one before, its name, the next, love it.
pub struct PresetPage {
    pub widget: gtk::Box,
    pub hide: gtk::Button,
    pub previous: gtk::Button,
    pub next: gtk::Button,
    pub heart: gtk::Button,
    buttons: gtk::Box,
    words: gtk::Box,
    name: gtk::Label,
    folder: gtk::Label,
}

impl PresetPage {
    pub fn new() -> PresetPage {
        let hide = round("seidr-flag-symbolic", tr!(vis_hide_preset));
        // Chevrons, so nobody takes them for the songs'.
        let previous = round("go-previous-symbolic", tr!(vis_previous_preset));
        let next = round("go-next-symbolic", tr!(vis_next_preset));
        let heart = round("seidr-heart-outline-symbolic", tr!(vis_love_preset));
        let (name, folder) = (label(&["heading"]), label(&["caption"]));
        let words = column(0);
        words.set_valign(gtk::Align::Center);
        for line in [&name, &folder] {
            line.set_max_width_chars(60);
            words.append(line);
        }
        let buttons = gtk::Box::builder().spacing(6).halign(gtk::Align::Center).build();
        for part in [hide.upcast_ref::<gtk::Widget>(), previous.upcast_ref(), words.upcast_ref()] {
            buttons.append(part);
        }
        buttons.append(&next);
        buttons.append(&heart);
        let widget = column(6);
        widget.set_halign(gtk::Align::Center);
        widget.set_valign(gtk::Align::Center);
        widget.append(&buttons);
        PresetPage { widget, hide, previous, next, heart, buttons, words, name, folder }
    }

    /// The name's among the buttons, or over them where that would leave it no room.
    fn arrange(&self, width: i32) {
        let over = width < 520;
        if over == (self.words.parent().as_ref() == Some(self.widget.upcast_ref())) {
            return;
        }
        if let Some(parent) = self.words.parent().and_downcast::<gtk::Box>() {
            parent.remove(&self.words);
        }
        if over {
            self.widget.prepend(&self.words);
        } else {
            self.buttons.insert_child_after(&self.words, Some(&self.previous));
        }
    }

    pub fn show(&self, preset: &str, loved: bool) {
        self.name.set_label(vis::name(preset));
        let folder = vis::folder(preset);
        self.folder.set_visible(!folder.is_empty());
        self.folder.set_label(&folder);
        self.heart.set_icon_name(if loved { "seidr-heart-symbolic" } else { "seidr-heart-outline-symbolic" });
        self.heart.set_tooltip_text(Some(if loved { tr!(vis_unlove_preset) } else { tr!(vis_love_preset) }));
        if loved { self.heart.add_css_class("on") } else { self.heart.remove_css_class("on") }
    }
}

/// The cover, which can be swiped, and the words under or beside it.
pub struct TrackPage {
    pub widget: gtk::Box,
    pager: CoverPager,
    words: gtk::Box,
    title: gtk::Label,
    artist: gtk::Label,
    album: gtk::Label,
}

impl TrackPage {
    pub fn new() -> TrackPage {
        let picture = |id: Option<&str>, cover: &Cover| {
            cover.add_css_class("big");
            for edge in ["margin-top", "margin-bottom", "margin-start", "margin-end"] {
                cover.set_property(edge, ROOM);
            }
            let Some(id) = id else { return };
            let held = RefCell::new(Some(pictures::fill(cover, &[id.to_owned()], pictures::Size::Playing)));
            cover.connect_destroy(move |_| drop(held.take()));
        };
        let pager = CoverPager::new(picture, |key| {
            if let Ok(engine) = backend::engine() {
                engine.queue.play_at(key);
            }
        });
        let words = column(3);
        words.set_valign(gtk::Align::Center);
        let title = gtk::Label::builder().wrap(true).lines(2).ellipsize(pango::EllipsizeMode::End).build();
        title.add_css_class("title-1");
        let (artist, album) = (label(&["title-4"]), label(&["body", "faint"]));
        for line in [&title, &artist, &album] {
            line.set_max_width_chars(30);
            words.append(line);
        }
        let widget = gtk::Box::builder().halign(gtk::Align::Center).valign(gtk::Align::Center).build();
        widget.append(&pager);
        widget.append(&words);
        TrackPage { widget, pager, words, title, artist, album }
    }

    fn show(&self, entry: &Entry, shown: &Shown, at: usize, at_once: bool) {
        self.title.set_label(&entry.title);
        self.artist.set_label(&entry.artist);
        self.album.set_label(&entry.album);
        self.album.set_visible(!entry.album.trim().is_empty());
        let art =
            |e: &Entry| QueuedArt { key: e.key.clone(), album_id: e.album_id.clone(), cover: e.cover_art.clone() };
        self.pager.show(shown.queue.entries().iter().map(art).collect(), at, at_once);
    }

    fn arrange(&self, width: i32, height: i32) {
        let (w, h) = (f64::from(width), f64::from(height));
        let wide = w > h * 1.25;
        let room = f64::from(ROOM);
        let side = if wide {
            (h * 0.8).min(h - room * 2.0).min(w * 0.4).min(480.0)
        } else {
            (w * 0.8).min(h * 0.55).min(480.0)
        };
        let whole = (side.max(64.0) + room * 2.0) as i32;
        // On its own it slides the whole way across, and beside the words within its own square.
        self.pager.set_size_request(if wide { whole } else { width }, whole);
        self.widget.set_orientation(if wide { gtk::Orientation::Horizontal } else { gtk::Orientation::Vertical });
        self.words.set_size_request(if wide { -1 } else { width.min(480) }, -1);
        let (along, middle) = if wide { (0.0, gtk::Justification::Left) } else { (0.5, gtk::Justification::Center) };
        for line in [&self.title, &self.artist, &self.album] {
            line.set_xalign(along);
            line.set_justify(middle);
        }
    }
}

/// The playing playlist's own picture, big. One gives way to another.
struct PlaylistPage {
    widget: gtk::Stack,
    fetching: RefCell<Option<Held>>,
    shown: RefCell<Option<String>>,
    side: Cell<i32>,
}

impl PlaylistPage {
    fn new() -> PlaylistPage {
        let widget = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).build();
        widget.set_transition_duration(SLIDE_MS);
        widget.set_halign(gtk::Align::Center);
        widget.set_valign(gtk::Align::Center);
        PlaylistPage { widget, fetching: RefCell::default(), shown: RefCell::default(), side: Cell::new(300) }
    }

    fn show(&self, picture: Option<&str>) {
        if self.shown.borrow().as_deref() == picture {
            return;
        }
        self.shown.replace(picture.map(str::to_owned));
        let Some(id) = picture else { return };
        while let Some(old) = self.widget.first_child().filter(|_| self.widget.pages().n_items() > 1) {
            self.widget.remove(&old);
        }
        let cover = Cover::new(self.side.get());
        cover.add_css_class("big");
        self.widget.add_child(&cover);
        self.widget.set_visible_child(&cover);
        self.fetching.replace(Some(pictures::fill(&cover, &[id.to_owned()], pictures::Size::Playing)));
    }

    fn arrange(&self, width: i32, height: i32) {
        let side = (f64::from(width.min(height)) * 0.8).min(560.0) as i32;
        self.side.set(side);
        if let Some(cover) = self.widget.visible_child() {
            cover.set_property("size", side);
        }
    }
}

/// They follow the song, and nothing else: only the server's, never looked up.
struct LyricsPage {
    widget: gtk::Stack,
    lines: Lines,
    note: gtk::Label,
    clamp: adw::Clamp,
    song: RefCell<Option<String>>,
    finding: RefCell<Option<Held>>,
}

impl LyricsPage {
    fn new(place: &Rc<Place>) -> LyricsPage {
        let lines = Lines::new(place, false);
        let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&lines).build();
        scroller.add_css_class("follows");
        scroller.set_can_target(false);
        let clamp = adw::Clamp::builder().maximum_size(640).child(&scroller).build();
        let note = gtk::Label::builder().wrap(true).justify(gtk::Justification::Center).build();
        note.add_css_class("title-4");
        let widget = gtk::Stack::new();
        widget.add_named(&adw::Bin::new(), Some("busy"));
        widget.add_named(&clamp, Some("lines"));
        widget.add_named(&note, Some("note"));
        LyricsPage { widget, lines, note, clamp, song: RefCell::default(), finding: RefCell::default() }
    }

    fn nudge(&self) {
        if let (Some(song), Ok(engine)) = (&*self.song.borrow(), backend::engine()) {
            self.lines.set_nudge(engine.offsets.get(song));
        }
    }

    fn show(self: &Rc<Self>, entry: &Entry) {
        if self.song.borrow().as_ref() == Some(&entry.song_id) {
            return;
        }
        self.song.replace(Some(entry.song_id.clone()));
        self.widget.set_visible_child_name("busy");
        let Ok(engine) = backend::engine() else { return };
        let (library, mut status) = (engine.library.clone(), engine.status.watch());
        let (id, artist, title) = (entry.song_id.clone(), entry.artist.clone(), entry.title.clone());
        let length = Some(i64::from(entry.duration) * 1000).filter(|ms| *ms > 0);
        let weak = Rc::downgrade(self);
        self.finding.replace(Some(go(async move {
            loop {
                let returns = status.borrow_and_update().returns;
                let (from, id, artist, title) = (library.clone(), id.clone(), artist.clone(), title.clone());
                let got = engine.spawn(async move { from.lyrics(&id, &artist, &title).await }).await;
                let Some(page) = weak.upgrade() else { return };
                let words = match got {
                    Ok(Some(lyrics)) => {
                        let all = if lyrics.synced { lyrics.with_breaks(length) } else { (*lyrics).clone() };
                        page.lines.show(Rc::new(all));
                        page.nudge();
                        return page.widget.set_visible_child_name("lines");
                    }
                    Ok(None) => tr!(lyrics_none),
                    Err(_) => tr!(lyrics_failed),
                };
                page.note.set_label(words);
                page.widget.set_visible_child_name("note");
                drop(page);
                if got.is_ok() {
                    return;
                }
                while status.borrow_and_update().returns == returns {
                    if status.changed().await.is_err() {
                        return;
                    }
                }
            }
        })));
    }
}

/// What's on and as much of what's next as fits, to look at.
struct QueuePage {
    widget: gtk::Box,
    fetching: RefCell<Vec<Held>>,
    height: Cell<i32>,
}

impl QueuePage {
    fn new() -> QueuePage {
        let widget = column(0);
        widget.set_valign(gtk::Align::Center);
        widget.set_halign(gtk::Align::Center);
        QueuePage { widget, fetching: RefCell::default(), height: Cell::new(400) }
    }

    fn heading(&self, text: &str) -> gtk::Label {
        let heading = label(&["heading"]);
        heading.set_label(text);
        heading.set_xalign(0.0);
        heading.set_height_request(44);
        heading
    }

    fn row(&self, entry: &Entry, now: bool) -> gtk::Box {
        let cover = Cover::new(44);
        if let Some(id) = &entry.cover_art {
            self.fetching.borrow_mut().push(pictures::fill(&cover, std::slice::from_ref(id), pictures::Size::Row));
        }
        let words = column(0);
        words.set_valign(gtk::Align::Center);
        words.set_hexpand(true);
        for (text, class) in [(&entry.title, if now { "now" } else { "body" }), (&entry.artist, "caption")] {
            let line = label(&[class]);
            line.set_label(text);
            line.set_xalign(0.0);
            words.append(&line);
        }
        let row = gtk::Box::builder().spacing(12).height_request(60).build();
        row.append(&cover);
        row.append(&words);
        row
    }

    fn show(&self, shown: &Shown) {
        while let Some(child) = self.widget.first_child() {
            self.widget.remove(&child);
        }
        self.fetching.take();
        let (Some(current), Some(at)) = (shown.queue.current(), shown.queue.at()) else { return };
        self.widget.append(&self.heading(tr!(vis_now_playing)));
        self.widget.append(&self.row(current, true));
        let next = shown.queue.entries().iter().skip(at + 1).take(NEXT);
        for (i, entry) in next.enumerate() {
            let mut new: Vec<gtk::Widget> = vec![];
            if i == 0 {
                let from = shown.queue.context().and_then(|e| e.ctx_name.clone()).filter(|name| !name.is_empty());
                let text = match from {
                    _ if entry.user => tr!(vis_next_in_queue).to_owned(),
                    Some(name) => tr!(vis_next_from, name = name),
                    None => tr!(vis_next_from_queue).to_owned(),
                };
                new.push(self.heading(&text).upcast());
            }
            new.push(self.row(entry, false).upcast());
            new.iter().for_each(|widget| self.widget.append(widget));
            if self.widget.measure(gtk::Orientation::Vertical, -1).0 > self.height.get() {
                new.iter().for_each(|widget| self.widget.remove(widget));
                break;
            }
        }
    }
}

/// All of them, in one place that fades from one to the next.
pub struct Pages {
    pub widget: gtk::Stack,
    pub preset: PresetPage,
    pub track: TrackPage,
    playlist: PlaylistPage,
    lyrics: Rc<LyricsPage>,
    queue: QueuePage,
    shown: RefCell<Option<Shown>>,
    _nudges: Option<Held>,
}

fn name(page: Option<vis::Page>) -> &'static str {
    use vis::Page::{Logo, Lyrics, Playlist, Preset, Queue, Track};
    match page {
        // The logo's in the picture.
        None | Some(Logo) => "none",
        Some(Preset) => "preset",
        Some(Track) => "track",
        Some(Playlist) => "playlist",
        Some(Lyrics) => "lyrics",
        Some(Queue) => "queue",
    }
}

impl Pages {
    pub fn new(place: &Rc<Place>) -> Pages {
        let widget = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).build();
        // A tall one that isn't up mustn't push the one that is under the card.
        widget.set_vhomogeneous(false);
        widget.set_hhomogeneous(false);
        widget.set_transition_duration(250);
        let (preset, track, playlist) = (PresetPage::new(), TrackPage::new(), PlaylistPage::new());
        let (lyrics, queue) = (Rc::new(LyricsPage::new(place)), QueuePage::new());
        widget.add_named(&adw::Bin::builder().can_target(false).build(), Some("none"));
        // Each fills the stack and is placed within that: GTK tells screen readers the wrong place for one that's
        // aligned in the stack itself.
        for (page, name) in [
            (preset.widget.upcast_ref::<gtk::Widget>(), "preset"),
            (track.widget.upcast_ref(), "track"),
            (playlist.widget.upcast_ref(), "playlist"),
            (lyrics.widget.upcast_ref(), "lyrics"),
            (queue.widget.upcast_ref(), "queue"),
        ] {
            widget.add_named(&adw::Bin::builder().child(page).build(), Some(name));
        }
        let weak = Rc::downgrade(&lyrics);
        let nudges = backend::engine().ok().map(|engine| {
            follow(engine.offsets.news(), move |_| {
                if let Some(page) = weak.upgrade() {
                    page.nudge();
                }
            })
        });
        Pages { widget, preset, track, playlist, lyrics, queue, shown: RefCell::default(), _nudges: nudges }
    }

    pub fn turn(&self, page: Option<vis::Page>) {
        self.fill(page, false);
    }

    /// Another song or queue, with `page` up.
    pub fn show(&self, shown: &Shown, page: Option<vis::Page>) {
        self.lyrics.lines.set_playing(shown.playing);
        let before = self.shown.replace(Some(shown.clone()));
        if before.is_none_or(|b| !Arc::ptr_eq(&b.queue, &shown.queue)) {
            self.fill(page, true);
        }
    }

    pub fn set_picture(&self, picture: Option<&str>) {
        self.playlist.show(picture);
    }

    /// Only the one that's up is kept up to date.
    fn fill(&self, page: Option<vis::Page>, seen: bool) {
        let shown = self.shown.borrow();
        let Some(shown) = &*shown else { return };
        let (Some(entry), Some(at)) = (shown.queue.current(), shown.queue.at()) else {
            // Those about the music have nothing to say.
            let page = page.filter(|page| matches!(page, vis::Page::Preset | vis::Page::Logo));
            return self.widget.set_visible_child_name(name(page));
        };
        self.widget.set_visible_child_name(name(page));
        match page {
            Some(vis::Page::Track) => self.track.show(entry, shown, at, !seen),
            Some(vis::Page::Lyrics) => self.lyrics.show(entry),
            Some(vis::Page::Queue) => self.queue.show(shown),
            _ => {}
        }
    }

    /// The room there is, which has changed.
    pub fn arrange(&self, width: i32, height: i32, page: Option<vis::Page>) {
        self.preset.arrange(width);
        self.track.arrange(width, height);
        self.playlist.arrange(width, height);
        self.lyrics.clamp.set_maximum_size(width.min(640));
        self.queue.widget.set_width_request(width.min(560));
        if self.queue.height.replace(height) != height && page == Some(vis::Page::Queue) {
            self.fill(page, true);
        }
    }
}

/// Which page is up, for a moment after each turn.
pub struct Dots {
    pub widget: gtk::Revealer,
    all: gtk::Box,
    gone: RefCell<Option<glib::SourceId>>,
}

impl Dots {
    pub fn new() -> Dots {
        let all = column(8);
        let widget = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::Crossfade)
            .child(&all)
            .halign(gtk::Align::End)
            .valign(gtk::Align::Center)
            .can_target(false)
            .css_classes(["dots"])
            .build();
        Dots { widget, all, gone: RefCell::default() }
    }

    pub fn show(self: &Rc<Self>, page: Option<vis::Page>, playlist: bool) {
        if let Some(gone) = self.gone.take() {
            gone.remove();
        }
        let Some(page) = page else { return self.fade(250) };
        while let Some(dot) = self.all.first_child() {
            self.all.remove(&dot);
        }
        for each in vis::Page::ALL.into_iter().filter(|p| playlist || *p != vis::Page::Playlist) {
            let dot = adw::Bin::builder().halign(gtk::Align::Center).valign(gtk::Align::Center).build();
            dot.set_css_classes(if each == page { &["dot", "now"] } else { &["dot"] });
            self.all.append(&dot);
        }
        self.widget.set_transition_duration(250);
        self.widget.set_reveal_child(true);
        let weak = Rc::downgrade(self);
        self.gone.replace(Some(glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || {
            if let Some(dots) = weak.upgrade() {
                dots.gone.take();
                dots.fade(600);
            }
        })));
    }

    fn fade(&self, over: u32) {
        self.widget.set_transition_duration(over);
        self.widget.set_reveal_child(false);
    }
}
