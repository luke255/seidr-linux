//! Playing on with the window closed. The application's held for as long as it plays; with no window and nothing held,
//! it quits.

use std::cell::{Cell, RefCell};

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_engine::db::Store;
use seidr_engine::{Engine, background};
use seidr_i18n::tr;

use super::PAUSED;
use crate::backend;

const KEY: &str = "plays_in_background";
/// `true` once the desktop has said no.
const REFUSED: &str = "background_refused";

thread_local! {
    static HELD: RefCell<Option<gio::ApplicationHoldGuard>> = const { RefCell::new(None) };
    /// Goes up each time it plays or pauses.
    static TURN: Cell<u32> = const { Cell::new(0) };
}

/// Play in the background: this computer's, on unless it's been switched off.
pub fn carries_on(engine: &Engine) -> bool {
    engine.prefs.get(Store::Device, KEY).as_deref() != Some("false")
}

pub fn set_carries_on(app: &adw::Application, engine: &Engine, on: bool) {
    engine.prefs.set(Store::Device, KEY, Some(if on { "true" } else { "false" }));
    look(app);
}

/// False once the desktop won't have it.
pub fn can(engine: &Engine) -> bool {
    engine.prefs.get(Store::Device, REFUSED).is_none()
}

pub fn start(app: &adw::Application, engine: &Engine) {
    app.connect_window_removed(|app, _| closed(app));
    let mut shown = engine.queue.watch();
    let app = app.downgrade();
    glib::spawn_future_local(async move {
        let mut said = None;
        while shown.changed().await.is_ok() {
            let song = shown.borrow_and_update().queue.current().map(|e| e.title.clone());
            let Some(app) = app.upgrade() else { return };
            if app.windows().is_empty() && song != said {
                say(song.as_deref());
                said = song;
            }
        }
    });
}

/// It has started or stopped playing, or the setting's changed.
pub fn look(app: &adw::Application) {
    let Ok(engine) = backend::engine() else { return };
    let turn = TURN.get().wrapping_add(1);
    TURN.set(turn);
    if engine.queue.shown().playing && carries_on(&engine) {
        HELD.with_borrow_mut(|h| {
            h.get_or_insert_with(|| app.hold());
        });
    } else if !app.windows().is_empty() || !carries_on(&engine) {
        HELD.take();
    } else {
        // Paused from the media controls: there to be gone on with for a while.
        glib::timeout_add_local_once(PAUSED, move || {
            if TURN.get() == turn {
                HELD.take();
            }
        });
    }
}

fn closed(app: &adw::Application) {
    let Ok(engine) = backend::engine() else { return };
    if !app.windows().is_empty() || !engine.queue.shown().playing || !carries_on(&engine) {
        return;
    }
    let app = app.downgrade();
    glib::spawn_future_local(async move {
        let allowed = asked(&engine).await;
        // The window may be open again by now.
        let Some(app) = app.upgrade().filter(|a| a.windows().is_empty()) else { return };
        if allowed {
            say(engine.queue.shown().queue.current().map(|e| e.title.as_str()));
        } else {
            engine.queue.pause();
            drop(engine);
            app.quit();
        }
    });
}

/// The desktop asks the user the first time, and never again.
async fn asked(engine: &Engine) -> bool {
    let reason = tr!(background_reason);
    let allowed = engine.spawn(async move { background::ask(reason).await }).await;
    engine.prefs.set(Store::Device, REFUSED, (!allowed).then_some("true"));
    allowed
}

/// Settings is open, and it was refused: that may have been changed in the desktop's own settings.
pub async fn look_again(engine: &Engine) -> bool {
    can(engine) || asked(engine).await
}

fn say(song: Option<&str>) {
    let (Some(song), Ok(engine)) = (song, backend::engine()) else { return };
    let status = tr!(background_playing, song).to_string();
    engine.spawn(async move { background::say(&status).await }).detach();
}
