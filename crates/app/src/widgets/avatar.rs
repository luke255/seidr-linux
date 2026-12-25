//! Somebody's picture, or the initial of their name on their colour. Their name is always beside it, so it says nothing to a
//! screen reader.

use adw::prelude::*;
use gtk::gdk;
use seidr_core::{
    faces::initial,
    palette::{Choice, Look, Mode, look_for},
};

use crate::theme::rgba;

fn class(colour: Choice) -> String {
    format!("face-{}", colour.key())
}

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
        avatar.remove_css_class(&class(c));
    }
    avatar.add_css_class(&class(colour));
}

/// Every colour there may be behind an initial.
pub fn styles(mode: Mode) -> String {
    let hues = Choice::ALL.into_iter().filter(|c| c.hue().is_some());
    hues.map(|c| {
        let Look { scheme, .. } = look_for(c, None, mode);
        // An avatar's own colour is on what's inside it, as a picture.
        format!(".{}>*{{background:{};color:{};}}\n", class(c), rgba(scheme.primary, 1.0), rgba(scheme.on_primary, 1.0))
    })
    .collect()
}
