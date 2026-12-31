//! Seiðr from outside its window: the desktop's media controls (MPRIS), the icon in the menu bar, the search in Activities,
//! `--play`, and carrying on with the window closed.

pub mod background;
mod by_name;
mod mpris;
mod search;
mod tray;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::outside::{Playing, Who, song};
use seidr_core::queue::Entry;
use seidr_engine::Engine;
use seidr_engine::accounts::Stage;
use seidr_engine::clock::boottime;
use seidr_i18n::tr;

pub use background::{
    can as can_carry_on, carries_on, look_again as ask_again, runs, set_carries_on, set_runs, starts_quietly,
};
pub use by_name::handle as handle_options;
pub use search::export as export_search;
pub use tray::wanted as shows_icon;

use crate::{backend, browse::songs, downloads, window::Window};

/// How long a paused song can be gone on with past a lock, and how long a paused Seiðr with no window stays.
const PAUSED: Duration = Duration::from_secs(10 * 60);

thread_local! {
    static OUTSIDE: Outside = Outside::default();
}

#[derive(Default)]
struct Outside {
    /// When what's paused was last playing. None if it hasn't played since it was brought back.
    paused: Cell<Option<Duration>>,
    controls: RefCell<Option<Rc<mpris::Controls>>>,
}

/// Once there's an engine.
pub fn start(app: &adw::Application) {
    let Ok(engine) = backend::engine() else { return };
    let controls = mpris::start(app, &engine);
    if let Some(controls) = &controls {
        tray::start(app, &engine, controls);
    }
    OUTSIDE.with(|o| o.controls.replace(controls));
    background::start(app, &engine);
    by_name::start(app);
    downloads::ask::start(app, &engine);
    // Before any of it's drawn: whether it may be shown depends on when it was paused.
    let mut shown = engine.queue.watch();
    let app = app.downgrade();
    glib::spawn_future_local(async move {
        let mut was = false;
        loop {
            let playing = shown.borrow_and_update().playing;
            if was && !playing {
                OUTSIDE.with(|o| o.paused.set(Some(boottime())));
                // By then it may be nobody's to go on with.
                let app = app.clone();
                glib::timeout_add_local_once(PAUSED + Duration::from_secs(1), move || {
                    refresh();
                    app.upgrade().iter().for_each(background::say_again);
                });
            }
            was = playing;
            let Some(app) = app.upgrade() else { return };
            background::look(&app);
            refresh();
            drop(app);
            if shown.changed().await.is_err() {
                return;
            }
        }
    });
}

pub fn stop() {
    tray::stop();
    OUTSIDE.with(|o| o.controls.take());
}

/// The icon in the menu bar, on this computer.
pub fn show_icon(app: &adw::Application, engine: &Engine, on: bool) {
    let controls = OUTSIDE.with(|o| o.controls.borrow().clone());
    tray::set_wanted(app, engine, controls.as_ref(), on);
}

/// What the desktop's told may have changed.
pub fn refresh() {
    OUTSIDE.with(|o| {
        if let Some(c) = &*o.controls.borrow() {
            c.refresh();
        }
    });
}

/// What may be shown of the queue, and so whether a button may do anything. Asked again at every press.
fn current(app: &adw::Application, engine: &Engine) -> Option<Entry> {
    let shown = engine.queue.shown();
    let accounts = engine.accounts.watch().borrow().clone();
    let who = Who {
        signed_in: accounts.in_use.is_some() || accounts.stage == Stage::Visitor,
        asks: engine.accounts.would_ask(),
        stops_on_leaving: !carries_on(engine) && app.windows().is_empty(),
    };
    let paused = OUTSIDE.with(|o| o.paused.get());
    let ready = paused.is_some_and(|at| boottime().saturating_sub(at) < PAUSED);
    song(Some(Playing { song: shown.queue.current().cloned(), pause: shown.playing, ready }), None, who)
}

/// The current song's heart, on or off. The guest can't.
fn love(window: &Window) {
    let Ok(engine) = backend::engine() else { return };
    let who = engine.in_use().borrow().now().cloned();
    let guest = who.as_ref().is_none_or(|w| w.id().is_none() || w.login.guest);
    if who.is_some_and(|w| w.login.guest) {
        window.toasts().say(tr!(common_read_only_guest));
    }
    let Some(song) = engine.queue.current_song().filter(|_| !guest) else { return };
    songs::toggle_love(window, &song);
}

/// Love (Ctrl+L), and Ctrl+Left and Ctrl+Right, ahead of the pages: a grid would take them. In a text box they move by a word.
pub fn attend(window: &Window) {
    let love = gio::ActionEntry::builder("love").activate(|window: &Window, _, _| love(window)).build();
    window.add_action_entries([love]);
    let keys = gtk::ShortcutController::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    for (trigger, does) in [("<Control>Left", "win.previous"), ("<Control>Right", "win.next")] {
        let action = gtk::CallbackAction::new(move |window, _| {
            let window = window.downcast_ref::<Window>();
            let done = window.filter(|w| w.visible_dialog().is_none() && !writing(w));
            let done = done.is_some_and(|w| WidgetExt::activate_action(w, does, None).is_ok());
            if done { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        });
        keys.add_shortcut(gtk::Shortcut::new(gtk::ShortcutTrigger::parse_string(trigger), Some(action)));
    }
    window.add_controller(keys);
}

fn writing(window: &Window) -> bool {
    gtk::prelude::GtkWindowExt::focus(window).is_some_and(|f| f.is::<gtk::Text>() || f.is::<gtk::TextView>())
}
