//! Seiðr's window. GTK only: rules belong in `seidr-core`, work in `seidr-engine`.

mod about;
mod backend;
mod banner;
mod config;
mod whats_new;
mod window;

use adw::prelude::*;
use gtk::{gio, glib};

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
        if let Err(e) = backend::start() {
            eprintln!("seidr: can't start: {e}");
            std::process::exit(1);
        }
        app.add_action_entries([gio::ActionEntry::builder("quit")
            .activate(|app: &adw::Application, _, _| app.quit())
            .build()]);
        app.set_accels_for_action("app.quit", &["<Control>q"]);
        app.set_accels_for_action("window.close", &["<Control>w"]);
    });
    app.connect_shutdown(|_| backend::stop());
    app.connect_activate(|app| {
        app.active_window()
            .unwrap_or_else(|| {
                let window = window::new(app);
                backend::follow(&window);
                window.upcast()
            })
            .present();
    });
    app.run()
}
