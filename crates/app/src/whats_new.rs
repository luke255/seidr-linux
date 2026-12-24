//! What's New: every version's changes, from the bundled `CHANGELOG.md`.

use adw::prelude::*;
use gtk::glib;
use seidr_core::{
    changelog::{self, Release},
    version::Version,
};
use seidr_i18n::tr;

use crate::{config, window};

pub fn releases() -> Vec<Release> {
    changelog::parse(include_str!("../../../CHANGELOG.md"))
}

/// This version's section, a beta's being its release's.
pub fn this_release(releases: &[Release]) -> Option<&Release> {
    changelog::section(releases, Version::parse(config::VERSION)?)
}

pub fn page() -> adw::NavigationPage {
    let list = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(24)
        .margin_top(24)
        .margin_bottom(24)
        .margin_start(12)
        .margin_end(12)
        .build();
    let releases = releases();
    let this = this_release(&releases);
    for release in &releases {
        // A beta shows under its release's notes, by its own name.
        let title = if this == Some(release) {
            tr!(whatsnew_this_version, version = config::VERSION)
        } else {
            release.version.clone()
        };
        let group = adw::PreferencesGroup::builder().title(glib::markup_escape_text(&title)).build();
        for item in &release.items {
            group.add(&bullet(item));
        }
        list.append(&group);
    }
    let clamp = adw::Clamp::builder().maximum_size(640).child(&list).build();
    window::simple_page(tr!(whatsnew_title), &adw::HeaderBar::new(), &clamp)
}

pub fn dialog() -> adw::Dialog {
    let pages = adw::NavigationView::new();
    pages.add(&page());
    adw::Dialog::builder().title(tr!(whatsnew_title)).content_width(560).content_height(640).child(&pages).build()
}

fn bullet(item: &str) -> gtk::Box {
    let row = gtk::Box::builder().spacing(12).margin_top(4).margin_bottom(4).build();
    let dot = gtk::Label::builder()
        .label("•")
        .valign(gtk::Align::Start)
        .accessible_role(gtk::AccessibleRole::Presentation)
        .build();
    let text = gtk::Label::builder().label(item).wrap(true).xalign(0.0).hexpand(true).build();
    row.append(&dot);
    row.append(&text);
    row
}

/// This version's notes in the markup `AdwAboutDialog` takes.
pub fn about_markup() -> String {
    let releases = releases();
    let items: String = this_release(&releases)
        .into_iter()
        .flat_map(|r| &r.items)
        .map(|item| format!("<li>{}</li>", glib::markup_escape_text(item)))
        .collect();
    format!("<ul>{items}</ul>")
}
