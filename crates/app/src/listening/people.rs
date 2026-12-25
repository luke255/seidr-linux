//! A few people's pictures, each over the edge of the last.

use std::cell::RefCell;

use gtk::prelude::*;
use seidr_core::faces::{Face, user_colour};
use seidr_engine::listening::Others;

use crate::{
    browse::{
        Held,
        pictures::{self, Size},
    },
    widgets::avatar,
};

pub struct People {
    pub widget: gtk::Box,
    size: i32,
    most: usize,
    shown: RefCell<Vec<(String, Face)>>,
    coming: RefCell<Vec<Held>>,
}

impl People {
    pub fn new(size: i32, most: usize) -> Self {
        let widget = gtk::Box::builder().valign(gtk::Align::Center).css_classes(["people"]).build();
        Self { widget, size, most, shown: RefCell::default(), coming: RefCell::default() }
    }

    /// Their initials show until their pictures are here, or if they can't be.
    pub fn show(&self, users: &[String], others: &Others) {
        let now: Vec<_> = users.iter().take(self.most).map(|u| (u.clone(), others.face(u))).collect();
        if *self.shown.borrow() == now {
            return;
        }
        while let Some(old) = self.widget.first_child() {
            self.widget.remove(&old);
        }
        let mut coming = vec![];
        for (name, face) in &now {
            let one = avatar::new(self.size);
            let colour = user_colour(face.theme.as_deref(), name);
            avatar::show(&one, name, colour, None);
            self.widget.append(&one);
            if let Some(cover) = &face.cover {
                let one = one.downgrade();
                coming.push(pictures::get(cover, Size::Row, move |picture| {
                    if let (Some(one), Some(picture)) = (one.upgrade(), picture) {
                        one.set_custom_image(Some(&picture));
                    }
                }));
            }
        }
        self.coming.replace(coming);
        self.shown.replace(now);
    }
}
