//! Seiðr's window. GTK only: rules belong in `seidr-core`, work in `seidr-engine`.

// The gallery uses every shared piece, so with it on (`scripts/checks/gallery.sh`) one that nothing needs is still noticed.
#![cfg_attr(not(feature = "gallery"), allow(dead_code))]

mod about;
mod accounts;
mod backend;
mod banner;
mod browse;
mod config;
#[cfg(feature = "gallery")]
mod gallery;
mod nav;
mod page;
mod player_bar;
mod preferences;
mod screens;
mod sheets;
mod shortcuts;
mod state;
mod tab_pane;
mod theme;
mod toasts;
mod whats_new;
mod widgets;
mod window;

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::route::{Route, Tab};

use crate::{sheets::Layer, window::Window};

fn main() -> glib::ExitCode {
    seidr_i18n::init();
    if let Err(e) = gio::resources_register_include!("seidr.gresource") {
        eprintln!("seidr: its resources can't be read: {e}");
        return glib::ExitCode::FAILURE;
    }
    glib::set_application_name(config::NAME);

    // The same resource path for both ids: left alone it would follow the id.
    let app = adw::Application::builder().application_id(config::APP_ID).resource_base_path(config::RESOURCES).build();
    app.connect_startup(|app| {
        backend::start();
        backend::stay_awake(app);
        app.add_action_entries([
            gio::ActionEntry::builder("quit").activate(|app: &adw::Application, _, _| app.quit()).build(),
            // For notifications: they open the window if it's closed.
            gio::ActionEntry::builder("now-playing")
                .activate(|app: &adw::Application, _, _| {
                    let window = show(app);
                    window.close_sheet(Layer::Art);
                    window.open_sheet(Layer::NowPlaying);
                })
                .build(),
            gio::ActionEntry::builder("open-downloads")
                .activate(|app: &adw::Application, _, _| show(app).open_in(Tab::Library, &Route::Downloads))
                .build(),
        ]);
        if let Some(display) = gtk::gdk::Display::default() {
            theme::install(&display);
        }
        shortcuts::set(app);
    });
    app.connect_shutdown(|_| backend::stop());
    app.connect_activate(|app| {
        show(app);
    });
    #[cfg(devel)]
    if std::env::args().nth(1).as_deref() == Some(accounts::stdin::OPTION) {
        app.connect_startup(|_| accounts::stdin::read());
        return app.run_with_args::<&str>(&[]);
    }
    app.run()
}

/// The window, made if there isn't one, in front.
fn show(app: &adw::Application) -> Window {
    let window = app.windows().into_iter().find_map(|w| w.downcast::<Window>().ok()).unwrap_or_else(|| {
        let window = Window::new(app);
        backend::follow(&window);
        #[cfg(not(feature = "gallery"))]
        {
            // For looking at pages before there's a player.
            #[cfg(debug_assertions)]
            if std::env::var_os("SEIDR_PRETEND_PLAYER").is_some() {
                browse::play::connect(std::rc::Rc::new(browse::play::Pretend(window.state())));
            }
            backend::attend(&window);
        }
        #[cfg(feature = "gallery")]
        gallery::dress(&window);
        window
    });
    window.present();
    window
}
