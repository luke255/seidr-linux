//! The application itself: only what has to be there before it has its name on the bus.

use adw::subclass::prelude::*;
use gtk::{gio, glib, glib::object::Cast};

use crate::{config, outside};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct App;

    #[glib::object_subclass]
    impl ObjectSubclass for App {
        const NAME: &'static str = "SeidrApp";
        type Type = super::App;
        type ParentType = adw::Application;
    }

    impl ObjectImpl for App {}

    impl ApplicationImpl for App {
        fn dbus_register(&self, bus: &gio::DBusConnection, path: &str) -> Result<(), glib::Error> {
            self.parent_dbus_register(bus, path)?;
            // The desktop may have started Seiðr only to search.
            outside::export_search(self.obj().upcast_ref(), bus, config::RESOURCES)
        }
    }

    impl GtkApplicationImpl for App {}
    impl AdwApplicationImpl for App {}
}

glib::wrapper! {
    pub struct App(ObjectSubclass<imp::App>)
        @extends adw::Application, gtk::Application, gio::Application,
        @implements gio::ActionGroup, gio::ActionMap;
}

impl App {
    pub fn new() -> Self {
        // The same resource path for both ids: left alone it would follow the id.
        glib::Object::builder()
            .property("application-id", config::APP_ID)
            .property("resource-base-path", config::RESOURCES)
            // For `screensaver-active`.
            .property("register-session", true)
            .build()
    }
}
