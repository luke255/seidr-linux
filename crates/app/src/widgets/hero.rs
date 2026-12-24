//! The top of an album's, playlist's or artist's page: its picture, what it is, and its buttons. Side by side when there's
//! room, one above the other when there isn't. Goes in a list as its `header`, so it scrolls away.

use adw::prelude::*;
use gtk::pango;

use super::cover::Cover;

pub struct Hero {
    pub widget: adw::BreakpointBin,
    pub cover: Cover,
    pub title: gtk::Label,
    /// Whose it is, how many songs, how long.
    pub about: gtk::Label,
    /// Add buttons here. The first is what the page is for (Play, Shuffle): `suggested-action`, and the page's `set_main`.
    pub buttons: adw::WrapBox,
}

impl Hero {
    pub fn new() -> Self {
        let cover = Cover::new(192);
        cover.add_css_class("card");
        cover.set_valign(gtk::Align::Center);
        cover.set_halign(gtk::Align::Center);
        let text = |class: &str| {
            gtk::Label::builder()
                .wrap(true)
                .wrap_mode(pango::WrapMode::WordChar)
                .xalign(0.0)
                .css_classes([class])
                .build()
        };
        let title = text("title-1");
        title.set_lines(3);
        title.set_ellipsize(pango::EllipsizeMode::End);
        title.set_accessible_role(gtk::AccessibleRole::Heading);
        let about = text("dimmed");
        let buttons = adw::WrapBox::builder().child_spacing(12).line_spacing(12).margin_top(12).build();
        let words = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();
        words.append(&title);
        words.append(&about);
        words.append(&buttons);
        let whole = gtk::Box::builder().spacing(24).css_classes(["hero"]).build();
        whole.append(&cover);
        whole.append(&words);

        // It answers to its own pane's width, not the window's.
        let widget = adw::BreakpointBin::builder().width_request(1).height_request(1).child(&whole).build();
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            460.0,
            adw::LengthUnit::Sp,
        ));
        narrow.add_setter(&whole, "orientation", Some(&gtk::Orientation::Vertical.to_value()));
        for label in [&title, &about] {
            narrow.add_setter(label, "xalign", Some(&0.5f32.to_value()));
            narrow.add_setter(label, "justify", Some(&gtk::Justification::Center.to_value()));
        }
        narrow.add_setter(&buttons, "align", Some(&0.5f32.to_value()));
        widget.add_breakpoint(narrow);
        Self { widget, cover, title, about, buttons }
    }
}
