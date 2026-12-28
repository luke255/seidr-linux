//! The engine, for as long as the app runs, and what only the desktop can tell it: the network, and whether anybody's
//! looking.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{gio, glib};
use seidr_engine::secrets::Portal;
use seidr_engine::{Dirs, Engine, Setup, StartError};
use seidr_i18n::tr;

use seidr_engine::bluetooth::Ways;

use crate::{
    accounts, browse, config, connect, downloads, outside, player, state::State, together, window::Window, wrapped,
};

/// In a Flatpak the system says there's no network for a moment at every start.
const DOUBTFUL: Duration = Duration::from_secs(3);

thread_local! {
    static ENGINE: RefCell<Option<Started>> = const { RefCell::new(None) };
}

/// The engine, or why there isn't one: its folder can't be used, or its database is damaged or from a newer Seiðr.
/// What's in them is left as it was then, and [`start`] can be tried again.
pub type Started = Result<Rc<Engine>, Rc<StartError>>;

/// The one engine. Only from GTK's thread, between [`start`] and [`stop`]. The window opens either way: it's where
/// the reason shows. What was still waiting for its turn when Seiðr closed finds none.
pub fn engine() -> Started {
    let over = || Err(Rc::new(std::io::Error::other("Seiðr is closing").into()));
    ENGINE.with_borrow(|e| e.clone().unwrap_or_else(over))
}

pub fn start(app: &adw::Application) {
    let dirs =
        Dirs { data: glib::user_data_dir().join(config::APP_ID), cache: glib::user_cache_dir().join(config::APP_ID) };
    // Let go of first, if this is another try.
    stop();
    let setup = Setup {
        app_id: config::APP_ID.into(),
        words: Arc::new(connect::words),
        draw_wrapped: Some(Arc::new(wrapped::cover::still)),
        nearby: cfg!(not(feature = "gallery")),
        bluetooth: bluetooth(),
        ..Setup::new(dirs, config::VERSION, Arc::new(Portal))
    };
    let started = Engine::start(setup).map(Rc::new).map_err(Rc::new);
    match &started {
        Ok(engine) => {
            watch_network(engine);
            // Beside the real one on the same computer, or its lists would have two with one name.
            if config::DEVEL {
                let name = format!("{} (development)", *engine.connect.name().borrow());
                engine.connect.set_name(&name);
            }
            let (told, app) = (engine.told_to_stop(), app.downgrade());
            glib::spawn_future_local(async move {
                told.await;
                if let Some(app) = app.upgrade() {
                    app.quit();
                }
            });
        }
        Err(e) => glib::g_warning!("seidr", "can't start: {e}"),
    }
    ENGINE.set(Some(started));
    stay_awake(app);
    outside::start(app);
    connect::start(app);
    together::start(app);
}

#[cfg(feature = "pretend-bluetooth")]
fn bluetooth() -> Option<Ways> {
    let said = std::env::var("SEIDR_PRETEND_BLUETOOTH").ok()?;
    let (dir, address) = said.split_once(' ')?;
    Some(seidr_engine::bluetooth::testing::ways(dir.as_ref(), address))
}

#[cfg(not(feature = "pretend-bluetooth"))]
fn bluetooth() -> Option<Ways> {
    cfg!(not(feature = "gallery")).then(Ways::system)
}

pub fn stop() {
    outside::stop();
    ENGINE.take();
}

/// The app, unless it has shut down. GLib goes round a few more times after that, and then its notifications and what
/// it keeps from sleeping can't be touched: GTK would crash.
pub fn still<T: IsA<gio::Application>>(app: &glib::WeakRef<T>) -> Option<T> {
    app.upgrade().filter(|app| app.is_registered() && ENGINE.with_borrow(Option::is_some))
}

fn watch_network(engine: &Rc<Engine>) {
    let monitor = gio::NetworkMonitor::default();
    let began = Instant::now();
    let tell = glib::clone!(
        #[weak]
        engine,
        #[weak]
        monitor,
        move || {
            let there = monitor.is_network_available();
            if there || began.elapsed() >= DOUBTFUL {
                engine.set_network(there, monitor.is_network_metered());
            }
        }
    );
    monitor.connect_network_changed(glib::clone!(
        #[strong]
        tell,
        move |_, _| tell()
    ));
    monitor.connect_network_metered_notify(glib::clone!(
        #[strong]
        tell,
        move |_| tell()
    ));
    glib::timeout_add_local_once(
        DOUBTFUL,
        glib::clone!(
            #[weak]
            engine,
            move || {
                let (told, now) = (engine.status.now(), (monitor.is_network_available(), monitor.is_network_metered()));
                if now != (told.network, told.metered) {
                    tell();
                }
            }
        ),
    );
}

/// How long the window has to come back into sight once the screen has.
const AFTER_LOCK: Duration = Duration::from_secs(3);

/// Live news comes while `window` can be seen: it's open, and neither minimised nor hidden from sight for long.
pub fn follow(window: &impl IsA<gtk::Window>) {
    let look = |w: &gtk::Window| {
        ENGINE.with_borrow(|e| {
            if let Some(Ok(e)) = e {
                let looking = w.is_mapped() && !w.is_suspended();
                e.live.look(looking);
                e.connect.look(looking);
                // On Wayland nobody says a window's minimised, only that it's out of sight.
                let covered = w.application().is_some_and(|app| app.is_screensaver_active());
                if looking {
                    e.accounts.came();
                    e.downloads.came();
                    e.reports.came();
                    e.vis.pack.came();
                    #[cfg(not(feature = "gallery"))]
                    if let Some(window) = w.downcast_ref() {
                        accounts::draw(window);
                    }
                } else if !covered {
                    e.accounts.went();
                }
            }
        });
    };
    let window = window.upcast_ref::<gtk::Window>();
    if let Some(app) = window.application() {
        // A blank or locked screen isn't somebody leaving: only what's still so a moment after it's over counts.
        app.connect_screensaver_active_notify(glib::clone!(
            #[weak]
            window,
            move |app| {
                if app.is_screensaver_active() {
                    // It may have been out of sight first.
                    ENGINE.with_borrow(|e| {
                        if let Some(Ok(e)) = e.as_ref().filter(|_| window.is_mapped()) {
                            e.accounts.came();
                        }
                    });
                } else {
                    glib::timeout_add_local_once(AFTER_LOCK, move || look(&window));
                }
            }
        ));
    }
    window.connect_suspended_notify(look);
    window.connect_map(look);
    window.connect_unmap(look);
}

/// Whatever `window` shows of the engine, from when there is one: after another try at starting it too.
#[cfg_attr(feature = "gallery", allow(dead_code))]
pub fn attend(window: &Window) {
    follow_status(&window.state());
    accounts::follow(window);
    accounts::certificate::offer(window);
    accounts::picture::attend(window);
    player::attend(window);
    downloads::ask::attend(window);
    connect::attend(window);
    if let Ok(engine) = engine() {
        let looking = window.is_mapped() && !window.is_suspended();
        engine.live.look(looking);
        engine.connect.look(looking);
    }
}

/// Keeps `state` told whether the server's there: the Offline pill, and rows that can't play without it.
#[cfg_attr(feature = "gallery", allow(dead_code))]
fn follow_status(state: &State) {
    let Ok(engine) = engine() else { return };
    let mut status = engine.status.watch();
    // It's nobody's to hold: it stops when the app does.
    drop(engine);
    let state = state.downgrade();
    glib::spawn_future_local(async move {
        loop {
            let online = status.borrow_and_update().online();
            let Some(state) = state.upgrade() else { return };
            state.set_online(online);
            drop(state);
            if status.changed().await.is_err() {
                return;
            }
        }
    });
}

/// The computer doesn't suspend by itself while music plays here, or on a Cast device, which gets it from here. Its screen
/// may still go off.
fn stay_awake(app: &adw::Application) {
    let Ok(engine) = engine() else { return };
    let (app, held) = (app.downgrade(), Rc::new(Cell::new(None)));
    let (shown, on) = (engine.queue.watch(), engine.connect.plays_on());
    let look = {
        let (shown, on) = (shown.clone(), on.clone());
        move || {
            let from_here = on.borrow().as_ref().is_none_or(|p| p.cast);
            let playing = shown.borrow().playing && from_here;
            let Some(app) = still(&app) else { return };
            if playing && held.get().is_none() {
                let window = app.active_window();
                let why = tr!(playing_music_reason);
                held.set(Some(app.inhibit(window.as_ref(), gtk::ApplicationInhibitFlags::SUSPEND, Some(why))));
            } else if !playing && let Some(cookie) = held.take().filter(|c| *c != 0) {
                app.uninhibit(cookie);
            }
        }
    };
    let again = look.clone();
    browse::follow(shown, move |_| look()).for_good();
    browse::follow(on, move |_| again()).for_good();
}
