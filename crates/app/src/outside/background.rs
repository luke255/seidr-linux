//! Carrying on with the window closed. The application's held for as long as it plays, or songs are being downloaded, or
//! always if the user wants that; with no window and nothing held, it quits.

use std::cell::{Cell, RefCell};

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_engine::db::Store;
use seidr_engine::{Engine, background, watch};
use seidr_i18n::tr;

use super::PAUSED;
use crate::backend;

const KEY: &str = "plays_in_background";
/// `true` to stay with the window closed, and start when they log in.
const RUNS: &str = "runs_in_background";
/// `true` once the desktop has said no.
const REFUSED: &str = "background_refused";

thread_local! {
    static HELD: RefCell<Option<gio::ApplicationHoldGuard>> = const { RefCell::new(None) };
    /// Goes up each time it plays or pauses.
    static TURN: Cell<u32> = const { Cell::new(0) };
    /// It was playing when it was last looked at with something to hold for.
    static PLAYED: Cell<bool> = const { Cell::new(false) };
    /// What the desktop was last told.
    static SAID: RefCell<String> = const { RefCell::new(String::new()) };
    /// Started by the desktop: there's to be no window yet.
    pub(super) static QUIET: Cell<bool> = const { Cell::new(false) };
}

/// Play in the background: this computer's, on unless it's been switched off.
pub fn carries_on(engine: &Engine) -> bool {
    engine.prefs.get(Store::Device, KEY).as_deref() != Some("false")
}

pub fn set_carries_on(app: &adw::Application, engine: &Engine, on: bool) {
    engine.prefs.set(Store::Device, KEY, Some(if on { "true" } else { "false" }));
    look(app);
}

/// Run in background: this computer's, off unless it's been switched on.
pub fn runs(engine: &Engine) -> bool {
    engine.prefs.get(Store::Device, RUNS).as_deref() == Some("true")
}

/// False if the desktop won't have it, and then it's off.
pub async fn set_runs(app: &adw::Application, engine: &Engine, on: bool) -> bool {
    engine.prefs.set(Store::Device, RUNS, on.then_some("true"));
    let allowed = asked(engine).await || !on;
    if !allowed {
        engine.prefs.set(Store::Device, RUNS, None);
    }
    look(app);
    allowed
}

/// Once, for the first activation after `--background`: it's running, and shows nothing. It isn't to stay if that's been
/// switched off since, and then goes once what was started with it has had its first turn, which GLib needs it whole for.
pub fn starts_quietly(app: &adw::Application) -> bool {
    let quiet = QUIET.replace(false);
    if quiet && backend::engine().is_ok_and(|e| runs(&e)) {
        look(app);
    } else if quiet {
        let (held, weak) = (app.hold(), app.downgrade());
        glib::idle_add_local_once(move || {
            if let Some(app) = weak.upgrade().filter(|app| app.windows().is_empty()) {
                app.quit();
            }
            drop(held);
        });
    }
    quiet
}

/// False once the desktop won't have it.
pub fn can(engine: &Engine) -> bool {
    engine.prefs.get(Store::Device, REFUSED).is_none()
}

/// How many songs are on their way, if they're getting anywhere.
fn coming(engine: &Engine) -> Option<usize> {
    let now = engine.downloads.shown();
    let going = now.stuck.is_none() && engine.status.online();
    now.batch.filter(|_| going).map(|b| b.left)
}

pub fn start(app: &adw::Application, engine: &Engine) {
    app.connect_window_removed(|app, _| closed(app));
    each(app, engine.queue.watch(), |_| {});
    each(app, engine.downloads.watch(), look);
    each(app, engine.status.watch(), look);
}

/// `f`, and what the desktop's told brought up to date, each time there's news.
fn each<T: 'static>(app: &adw::Application, mut news: watch::Receiver<T>, f: fn(&adw::Application)) {
    let app = app.downgrade();
    glib::spawn_future_local(async move {
        while news.changed().await.is_ok() {
            news.borrow_and_update();
            let (Some(app), Ok(engine)) = (app.upgrade(), backend::engine()) else { return };
            f(&app);
            if app.windows().is_empty() {
                say(&app, &engine);
            }
        }
    });
}

/// It has started or stopped playing or downloading, or the setting's changed.
pub fn look(app: &adw::Application) {
    let Ok(engine) = backend::engine() else { return };
    let turn = TURN.get().wrapping_add(1);
    TURN.set(turn);
    let plays = engine.queue.shown().playing && carries_on(&engine);
    if plays || runs(&engine) || coming(&engine).is_some() {
        PLAYED.set(plays || (PLAYED.get() && app.windows().is_empty()));
        HELD.with_borrow_mut(|h| {
            h.get_or_insert_with(|| app.hold());
        });
    } else if !app.windows().is_empty() || !carries_on(&engine) || !PLAYED.get() {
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
    if !app.windows().is_empty() {
        return;
    }
    if !carries_on(&engine) {
        // What another device plays isn't this one's to stop.
        if engine.connect.plays_on().borrow().is_none() {
            engine.queue.pause();
        }
        engine.accounts.done();
    }
    let plays = engine.queue.shown().playing && carries_on(&engine);
    if !(plays || coming(&engine).is_some() || runs(&engine)) {
        return;
    }
    let app = app.downgrade();
    glib::spawn_future_local(async move {
        let allowed = asked(&engine).await;
        // The window may be open again by now.
        let Some(app) = backend::still(&app).filter(|a| a.windows().is_empty()) else { return };
        if allowed {
            // Whatever that was, it is to be said again, or taken back.
            SAID.replace("?".into());
            say(&app, &engine);
        } else {
            engine.queue.pause();
            drop(engine);
            app.quit();
        }
    });
}

/// The desktop asks the user the first time, and never again.
async fn asked(engine: &Engine) -> bool {
    let (reason, at_login) = (tr!(background_reason), runs(engine));
    let allowed = engine.spawn(async move { background::ask(reason, at_login).await }).await;
    engine.prefs.set(Store::Device, REFUSED, (!allowed).then_some("true"));
    allowed
}

/// Settings is open, and it was refused: that may have been changed in the desktop's own settings.
pub async fn look_again(engine: &Engine) -> bool {
    can(engine) || asked(engine).await
}

/// Whether what it's paused at may still be told may have changed.
pub fn say_again(app: &adw::Application) {
    if let Ok(engine) = backend::engine()
        && app.windows().is_empty()
    {
        say(app, &engine);
    }
}

/// What it's doing, for the desktop's list of apps in the background.
fn say(app: &adw::Application, engine: &Engine) {
    let playing = engine.queue.shown().playing;
    // Nothing of what's behind a lock.
    let song = super::current(app, engine).filter(|_| playing || coming(engine).is_none());
    let status = match (song, coming(engine)) {
        (Some(song), _) => tr!(background_playing, song = song.title.as_str()),
        (None, Some(left)) => tr!(notif_downloading, count = left),
        // What it said before may be behind a lock by now.
        (None, None) if SAID.with_borrow(String::is_empty) => return,
        (None, None) => String::new(),
    };
    if SAID.replace(status.clone()) != status {
        engine.spawn(async move { background::say(&status).await }).detach();
    }
}
