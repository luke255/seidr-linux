//! The engine, for as long as the app runs, and what only the desktop can tell it: the network, and whether anybody's
//! looking.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{gio, glib};
use seidr_engine::{Dirs, Engine, Setup, StartError};

use crate::{config, state::State};

/// In a Flatpak the system says there's no network for a moment at every start.
const DOUBTFUL: Duration = Duration::from_secs(3);

thread_local! {
    static ENGINE: RefCell<Option<Rc<Engine>>> = const { RefCell::new(None) };
}

/// The one engine. Only from GTK's thread, between [`start`] and [`stop`].
#[allow(dead_code, reason = "the first page that loads anything is job A2's")]
pub fn engine() -> Rc<Engine> {
    ENGINE.with_borrow(|e| e.clone().expect("the engine is started before any window"))
}

pub fn start() -> Result<(), StartError> {
    let dirs =
        Dirs { data: glib::user_data_dir().join(config::APP_ID), cache: glib::user_cache_dir().join(config::APP_ID) };
    let engine = Rc::new(Engine::start(Setup { app_id: config::APP_ID.into(), ..Setup::new(dirs, config::VERSION) })?);
    watch_network(&engine);
    ENGINE.set(Some(engine));
    Ok(())
}

pub fn stop() {
    ENGINE.take();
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

/// Live news comes while `window` can be seen: it's open, and neither minimised nor hidden from sight for long.
pub fn follow(window: &impl IsA<gtk::Window>) {
    let look = |w: &gtk::Window| {
        ENGINE.with_borrow(|e| {
            if let Some(e) = e {
                e.live.look(w.is_mapped() && !w.is_suspended());
            }
        });
    };
    let window = window.upcast_ref::<gtk::Window>();
    window.connect_suspended_notify(look);
    window.connect_map(look);
    window.connect_unmap(look);
}

/// Keeps `state` told whether the server's there: the Offline pill, and rows that can't play without it.
#[cfg_attr(feature = "gallery", allow(dead_code))]
pub fn follow_status(state: &State) {
    let mut status =
        ENGINE.with_borrow(|e| e.as_ref().expect("the engine is started before any window").status.watch());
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
