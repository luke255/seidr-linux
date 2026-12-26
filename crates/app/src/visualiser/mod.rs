//! The visualiser, over everything in the window: MilkDrop's presets, drawn from what's heard. What draws is
//! `crates/visualiser`, on its own thread; here's what asks first (`ask`), how its frames get on screen (`screen`), what's
//! over them (`pages`, `card`), and which key, button or finger does what (`view`).
//!
//! It's made each time it's opened and goes when it's closed, with its thread, its OpenGL and its ear on the music.

mod ask;
mod card;
mod pages;
mod screen;
mod view;

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_engine::sound::Player;

use crate::{backend, browse::follow, preferences, sheets::Layer, window::Window};
use view::View;

pub use screen::finish;

thread_local!(static OPEN: RefCell<Weak<View>> = const { RefCell::new(Weak::new()) });

/// The one that's on, if it is.
fn current() -> Option<Rc<View>> {
    OPEN.with_borrow(Weak::upgrade)
}

/// The action, on while this computer has something to draw: it hears only what it plays itself.
pub fn add(window: &Window) {
    if window.own_action("visualiser").is_some() {
        return;
    }
    let open =
        gio::ActionEntry::builder("visualiser").activate(|window: &Window, _, _| ask::open(window, None)).build();
    window.add_action_entries([open]);
    let Ok(engine) = backend::engine() else { return };
    let look = glib::clone!(
        #[weak]
        window,
        move || {
            let here = backend::engine().is_ok_and(|e| e.queue.player().is_here());
            if let Some(action) = window.own_action("visualiser") {
                action.set_enabled(here && window.state().playing().queued());
            }
        }
    );
    let again = look.clone();
    window.state().playing().connect_queued_notify(move |_| again());
    follow(engine.queue.players(), move |_: std::sync::Arc<dyn Player>| look()).for_good();
}

/// Shows one preset, which one of the lists in Settings asked for, and goes back there after it.
pub fn preview(window: &Window, preset: &str) {
    ask::open(window, Some(preset.to_owned()));
}

/// Escape, Back and the mouse's Back button: a page goes first, then full screen, then the visualiser. False: it's not
/// there to do any of it.
pub fn back() -> bool {
    current().is_some_and(|view| view.back())
}

/// Once everything's been asked.
fn show(window: &Window, preset: Option<String>) {
    let Ok(engine) = backend::engine() else { return };
    if !engine.vis.pack.is_ready() {
        // They've been deleted since.
        return window.toasts().say(seidr_i18n::tr!(vis_pack_not_ready));
    }
    window.close_visualiser();
    let from = preset.clone();
    let view = View::new(window, &engine, preset);
    OPEN.set(Rc::downgrade(&view));
    window.set_sheet(Layer::Visualiser, &view.root, &view.root);
    // Kept until it's out of the window: the view has a hold on its own widgets, so they'd never go by themselves.
    let kept = RefCell::new(Some(view.clone()));
    let weak = window.downgrade();
    view.root.connect_root_notify(move |root| {
        if root.root().is_some() {
            return;
        }
        let (view, weak, from) = (kept.take(), weak.clone(), from.clone());
        glib::idle_add_local_once(move || {
            let was_open = view.is_some();
            drop(view);
            let Some(window) = weak.upgrade().filter(|w| was_open && w.is_visible()) else { return };
            if let Some(preset) = from
                && current().is_none()
                && window.visible_dialog().is_none()
            {
                preferences::visualiser::show(&window, &preset);
            }
        });
    });
    window.open_sheet(Layer::Visualiser);
}
