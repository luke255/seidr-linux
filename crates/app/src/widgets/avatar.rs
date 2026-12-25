//! Somebody's picture, or the initial of their name on their colour. Their name is always beside it, so it says nothing to a
//! screen reader.

use adw::prelude::*;
use gtk::gdk;
use seidr_core::{faces::initial, palette::Choice};

use crate::theme::face_class;

pub fn new(size: i32) -> adw::Avatar {
    adw::Avatar::builder()
        .size(size)
        .show_initials(true)
        .css_classes(["initial"])
        .accessible_role(gtk::AccessibleRole::Presentation)
        .build()
}

pub fn show(avatar: &adw::Avatar, name: &str, colour: Choice, picture: Option<&gdk::Paintable>) {
    avatar.set_text(Some(&initial(name)));
    avatar.set_custom_image(picture);
    for c in Choice::ALL.into_iter().filter(|c| *c != colour) {
        avatar.remove_css_class(&face_class(c));
    }
    avatar.add_css_class(&face_class(colour));
}
