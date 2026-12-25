//! "Where should it play?": something new's been picked, and this person's music is on another of their devices.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_engine::Engine;
use seidr_i18n::tr;

use super::named;
use crate::browse::follow;
use crate::window::Window;

/// Calls `play` once it's settled where. Not at all if the question's closed.
pub fn settle(engine: &Engine, play: impl FnOnce() + 'static) {
    let Some(device) = engine.own.asks_about() else { return play() };
    let app = gio::Application::default().and_downcast::<adw::Application>();
    let window = app.and_then(|app| {
        app.activate();
        app.windows().into_iter().find_map(|w| w.downcast::<Window>().ok())
    });
    let Some(window) = window else { return };
    let device = named(&device);
    let dialog = adw::AlertDialog::builder()
        .heading(tr!(own_ask_title))
        .body(tr!(own_ask_text, device = device))
        .default_response("here")
        .close_response("no")
        .build();
    // The last is at the top.
    dialog.add_responses(&[("there", &tr!(own_ask_there, device = device)), ("here", tr!(own_ask_here))]);
    dialog.set_prefer_wide_layout(false);
    // Nothing to ask once the music's here again.
    let weak = dialog.downgrade();
    let held = follow(engine.own.follows(), move |on| {
        if let Some(dialog) = weak.upgrade().filter(|_| !on) {
            dialog.force_close();
        }
    });
    let held = Rc::new(Cell::new(Some(held)));
    let play = Cell::new(Some(play));
    let own = engine.own.clone();
    dialog.connect_response(None, move |_, said| {
        drop(held.take());
        if said == "no" {
            return;
        }
        own.answered(said == "here");
        if let Some(play) = play.take() {
            // After the dialog's gone: it may open a sheet.
            glib::idle_add_local_once(play);
        }
    });
    dialog.present(Some(&window));
}
