//! Seiðr's window. GTK only: rules belong in `seidr-core`, work in `seidr-engine`.

// The gallery uses every shared piece, so with it on (`scripts/checks/gallery.sh`) one that nothing needs is still noticed.
#![cfg_attr(not(feature = "gallery"), allow(dead_code))]

mod about;
mod accounts;
mod app;
mod backend;
mod banner;
mod browse;
mod clean;
mod clock;
mod config;
mod connect;
#[cfg(feature = "demo")]
mod demo;
mod downloads;
mod edit;
mod framing;
#[cfg(feature = "gallery")]
mod gallery;
mod history;
mod listening;
mod nav;
mod now_playing;
mod outside;
mod page;
mod picture_card;
mod play_queue;
#[cfg_attr(feature = "gallery", allow(dead_code))]
mod player;
mod player_bar;
mod preferences;
mod reports;
mod screens;
mod sheets;
mod shortcuts;
mod smart;
mod state;
mod tab_pane;
mod theme;
mod toasts;
mod together;
mod update;
mod visualiser;
mod whats_new;
mod widgets;
mod window;
mod wrapped;

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::route::{Route, Tab};
use seidr_engine::logbook::{self, log};

use crate::{sheets::Layer, window::Window};

fn main() -> glib::ExitCode {
    seidr_i18n::init();
    if let Err(e) = gio::resources_register_include!("seidr.gresource") {
        eprintln!("seidr: its resources can't be read: {e}");
        return glib::ExitCode::FAILURE;
    }
    glib::set_application_name(config::NAME);

    let app: adw::Application = app::App::new().upcast();
    outside::handle_options(&app);
    app.connect_startup(|app| {
        log_to_file();
        backend::start(app);
        wrapped::look_at_the_date();
        update::watch(app);
        app.add_action_entries([
            gio::ActionEntry::builder("quit")
                .activate(|app: &adw::Application, _, _| {
                    let asks = |window: gtk::Window| {
                        let app = app.downgrade();
                        let quit = move || {
                            if let Some(app) = app.upgrade() {
                                app.activate_action("quit", None);
                            }
                        };
                        window.downcast::<window::Window>().is_ok_and(|w| w.asks_first(quit))
                    };
                    if !app.windows().into_iter().any(asks) {
                        app.quit();
                    }
                })
                .build(),
            // For notifications: they open the window if it's closed.
            gio::ActionEntry::builder("now-playing")
                .activate(|app: &adw::Application, _, _| {
                    let window = show(app);
                    // It's what shows, for another device's music.
                    if window.is_visited() {
                        return;
                    }
                    window.once_in(|window| {
                        window.close_sheet(Layer::Art);
                        // Not `playing()`: a window that's only just been made hasn't heard of the queue yet.
                        if backend::engine().is_ok_and(|e| !e.queue.shown().queue.is_empty()) {
                            window.open_sheet(Layer::NowPlaying);
                        }
                    });
                })
                .build(),
            gio::ActionEntry::builder("open-downloads")
                .activate(|app: &adw::Application, _, _| {
                    show(app).open_in(Tab::Library, &Route::Downloads);
                })
                .build(),
        ]);
        accounts::certificate::take_links(app, show);
        if let Some(display) = gtk::gdk::Display::default() {
            theme::install(&display);
        }
        shortcuts::set(app);
    });
    app.connect_shutdown(|_| {
        visualiser::finish();
        backend::stop();
    });
    app.connect_activate(|app| {
        if !outside::starts_quietly(app) {
            show(app);
        }
    });
    #[cfg(devel)]
    if std::env::args().nth(1).as_deref() == Some(accounts::stdin::OPTION) {
        app.connect_startup(|_| accounts::stdin::read());
        return app.run_with_args::<&str>(&[]);
    }
    let code = app.run();
    drop(app);
    update::restart_if_asked();
    code
}

/// What the engine and the toolkit say, for Share a log. Only the one that's really running gets this far.
fn log_to_file() {
    logbook::begin(&glib::user_data_dir().join(config::APP_ID).join("log"), config::VERSION);
    glib::log_set_writer_func(|level, fields| {
        let field = |name| fields.iter().find(|f| f.key() == name).and_then(|f| f.value_str());
        let level = match level {
            glib::LogLevel::Error | glib::LogLevel::Critical => Some(log::Level::Error),
            glib::LogLevel::Warning => Some(log::Level::Warn),
            glib::LogLevel::Message => Some(log::Level::Info),
            _ => None,
        };
        match (level, field("MESSAGE")) {
            (Some(level), Some(said)) => {
                logbook::say(level, field("GLIB_DOMAIN").unwrap_or("glib"), said);
                glib::LogWriterOutput::Handled
            }
            _ => glib::log_writer_default(glib::LogLevel::Debug, fields),
        }
    });
}

/// The window, made if there isn't one, in front.
fn show(app: &adw::Application) -> Window {
    let window = app.windows().into_iter().find_map(|w| w.downcast::<Window>().ok()).unwrap_or_else(|| {
        let window = Window::new(app);
        backend::follow(&window);
        outside::attend(&window);
        #[cfg(not(feature = "gallery"))]
        {
            backend::attend(&window);
        }
        #[cfg(feature = "gallery")]
        gallery::dress(&window);
        window
    });
    window.present();
    window
}
