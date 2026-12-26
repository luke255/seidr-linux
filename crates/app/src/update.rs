//! A newer version may be installed while this one runs, for weeks even. Only a Flatpak can tell: its portal says so, and
//! starts the new one when this one's gone.

use std::cell::{Cell, RefCell};

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_engine::background::is_sandboxed;
use seidr_i18n::tr;

const PORTAL: &str = "org.freedesktop.portal.Flatpak";
const PATH: &str = "/org/freedesktop/portal/Flatpak";
const MONITOR: &str = "org.freedesktop.portal.Flatpak.UpdateMonitor";
/// The portal's flag for the version that's installed now, rather than the one that asks.
const LATEST: u32 = 2;

thread_local! {
    static INSTALLED: Cell<bool> = const { Cell::new(false) };
    static AGAIN: Cell<bool> = const { Cell::new(false) };
    static BANNERS: RefCell<Vec<glib::WeakRef<adw::Banner>>> = const { RefCell::new(vec![]) };
    static HEARD: RefCell<Option<gio::SignalSubscription>> = const { RefCell::new(None) };
}

/// Whether what's installed isn't what's running. One that's only out there to be had is the desktop's to say.
fn is_newer(about: &glib::VariantDict) -> bool {
    let commit = |name| about.lookup::<String>(name).ok().flatten().filter(|c| !c.is_empty());
    commit("running-commit").zip(commit("local-commit")).is_some_and(|(running, local)| running != local)
}

pub fn watch(app: &adw::Application) {
    let Some(bus) = app.dbus_connection().filter(|_| is_sandboxed()) else { return };
    let heard = bus.subscribe_to_signal(
        Some(PORTAL),
        Some(MONITOR),
        Some("UpdateAvailable"),
        None,
        None,
        gio::DBusSignalFlags::NONE,
        |signal| {
            if signal.parameters.child_value(0).get::<glib::VariantDict>().is_some_and(|about| is_newer(&about)) {
                INSTALLED.set(true);
                BANNERS.with_borrow(|all| {
                    all.iter().filter_map(glib::WeakRef::upgrade).for_each(|b| {
                        b.set_visible(true);
                        b.set_revealed(true);
                    })
                });
            }
        },
    );
    HEARD.set(Some(heard));
    glib::spawn_future_local(async move {
        let nothing = glib::VariantDict::new(None).end();
        let args = glib::Variant::tuple_from_iter([nothing]);
        let asked = bus.call_future(
            Some(PORTAL),
            PATH,
            PORTAL,
            "CreateUpdateMonitor",
            Some(&args),
            None,
            gio::DBusCallFlags::NONE,
            -1,
        );
        if let Err(e) = asked.await {
            glib::g_message!("seidr", "new versions won't be noticed: {e}");
        }
    });
}

/// Across the top of a window, once there's a newer version to restart as.
pub fn banner() -> adw::Banner {
    let banner = adw::Banner::builder()
        .title(tr!(update_installed))
        .button_label(tr!(update_restart))
        .revealed(INSTALLED.get())
        // One that's only folded away is still read out.
        .visible(INSTALLED.get())
        .build();
    banner.connect_button_clicked(|_| {
        AGAIN.set(true);
        if let Some(app) = gio::Application::default() {
            app.quit();
        }
    });
    BANNERS.with_borrow_mut(|all| {
        all.retain(|b| b.upgrade().is_some());
        all.push(banner.downgrade());
    });
    banner
}

/// At the very end, with the queue saved and the application's name free: the new one would only wake this one otherwise.
pub fn restart_if_asked() {
    if !AGAIN.get() {
        return;
    }
    let started = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).and_then(|bus| {
        let path = |s: &str| [s.as_bytes(), b"\0"].concat();
        let args = glib::Variant::tuple_from_iter([
            path("/").to_variant(),
            vec![path("seidr")].to_variant(),
            std::collections::HashMap::<u32, glib::variant::Handle>::new().to_variant(),
            std::collections::HashMap::<String, String>::new().to_variant(),
            LATEST.to_variant(),
            glib::VariantDict::new(None).end(),
        ]);
        bus.call_sync(
            Some(PORTAL),
            PATH,
            PORTAL,
            "Spawn",
            Some(&args),
            None,
            gio::DBusCallFlags::NONE,
            10_000,
            gio::Cancellable::NONE,
        )
    });
    if let Err(e) = started {
        glib::g_warning!("seidr", "can't start again: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // SET-115
    #[test]
    fn only_what_is_installed_counts() {
        let about = |running: &str, local: &str, remote: &str| {
            let about = glib::VariantDict::new(None);
            about.insert("running-commit", running);
            about.insert("local-commit", local);
            about.insert("remote-commit", remote);
            about
        };
        assert!(is_newer(&about("a", "b", "b")));
        assert!(!is_newer(&about("a", "a", "b")), "it isn't here yet");
        assert!(!is_newer(&glib::VariantDict::new(None)));
    }
}
