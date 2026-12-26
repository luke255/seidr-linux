//! GNOME Settings, at the page about Seiðr, as once running in the background's been refused only there can it be allowed;
//! and at the one that turns Bluetooth on.

use adw::prelude::*;
use gtk::{gio, glib};

use crate::config;

/// Only GNOME has it. Elsewhere the words on the row have to do.
pub fn is_there() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|d| d == "GNOME"))
}

pub fn open() {
    show("applications", vec![config::APP_ID.to_variant()]);
}

pub fn bluetooth() {
    show("bluetooth", vec![]);
}

fn show(page: &'static str, about: Vec<glib::Variant>) {
    glib::spawn_future_local(async move {
        let args: (_, Vec<glib::Variant>, _) = (
            "launch-panel",
            vec![(page, about).to_variant()],
            std::collections::HashMap::<String, glib::Variant>::new(),
        );
        let asked = async {
            let bus = gio::bus_get_future(gio::BusType::Session).await?;
            let (name, path, face) = ("org.gnome.Settings", "/org/gnome/Settings", "org.freedesktop.Application");
            let none = gio::DBusCallFlags::NONE;
            bus.call_future(Some(name), path, face, "ActivateAction", Some(&args.to_variant()), None, none, -1).await
        };
        if let Err(e) = asked.await {
            glib::g_warning!("seidr", "GNOME Settings can't be opened: {e}");
        }
    });
}
