//! The song in the corner: its cover, name, who it's by and how far it's got.

use std::cell::{Cell, RefCell};

use gtk::{pango, prelude::*};
use seidr_core::{format::duration, queue::Entry};

use crate::{
    browse::{Held, pictures},
    widgets::{cover::Cover, cover_pager::SLIDE_MS},
};

pub struct Card {
    pub widget: gtk::Revealer,
    covers: gtk::Stack,
    title: gtk::Label,
    artist: gtk::Label,
    time: gtk::Label,
    at: Cell<usize>,
    art: RefCell<Option<Option<String>>>,
    fetching: RefCell<Option<Held>>,
    /// The seconds that show.
    said: Cell<(i64, i64)>,
}

fn line(classes: &[&str]) -> gtk::Label {
    gtk::Label::builder().xalign(0.0).ellipsize(pango::EllipsizeMode::End).css_classes(classes.to_vec()).build()
}

impl Card {
    pub fn new() -> Card {
        let covers = gtk::Stack::builder()
            .transition_duration(SLIDE_MS)
            .overflow(gtk::Overflow::Hidden)
            .valign(gtk::Align::Center)
            .css_classes(["card-cover"])
            .build();
        let (title, artist, time) = (line(&["heading"]), line(&["body"]), line(&["caption", "numeric", "faint"]));
        for label in [&title, &artist] {
            label.set_max_width_chars(40);
        }
        let words = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).build();
        for label in [&title, &artist, &time] {
            words.append(label);
        }
        let row = gtk::Box::builder().spacing(16).build();
        row.append(&covers);
        row.append(&words);
        let widget = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::Crossfade)
            .child(&row)
            .halign(gtk::Align::Start)
            .valign(gtk::Align::End)
            .can_target(false)
            .build();
        let (at, art, fetching, said) = Default::default();
        Card { widget, covers, title, artist, time, at, art, fetching, said }
    }

    /// The song that's on, `at` a place in the queue.
    pub fn show(&self, entry: &Entry, at: usize) {
        self.title.set_label(&entry.title);
        self.artist.set_label(&entry.artist);
        let before = self.at.replace(at);
        let art = entry.cover_art.clone();
        if self.art.borrow().as_ref() == Some(&art) {
            return;
        }
        let first = self.art.replace(Some(art.clone())).is_none();
        let cover = Cover::default();
        let old = self.covers.visible_child();
        self.covers.add_child(&cover);
        self.covers.set_transition_type(match (first, at >= before) {
            (true, _) => gtk::StackTransitionType::None,
            (_, true) => gtk::StackTransitionType::SlideLeft,
            (_, false) => gtk::StackTransitionType::SlideRight,
        });
        self.covers.set_visible_child(&cover);
        self.fetching.replace(art.map(|id| pictures::fill(&cover, &[id], pictures::Size::Row)));
        // Once it's out of sight.
        if let Some(old) = old {
            let covers = self.covers.downgrade();
            gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(u64::from(SLIDE_MS) + 200), move || {
                if let Some(covers) = covers.upgrade().filter(|_| old.parent().is_some()) {
                    covers.remove(&old);
                }
            });
        }
    }

    pub fn set_time(&self, at: f64, length: f64) {
        let said = (at as i64, length as i64);
        if self.said.replace(said) != said {
            self.time.set_label(&format!("{} / {}", duration(said.0), duration(said.1)));
        }
    }

    /// The cover's, or the words' where large text makes them taller.
    pub fn height(&self) -> i32 {
        self.widget.child().map_or(0, |row| row.measure(gtk::Orientation::Vertical, -1).1)
    }

    pub fn set_side(&self, side: i32) {
        self.covers.set_size_request(side, side);
    }
}
