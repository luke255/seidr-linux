//! Whether a screen reader is listening: a story's pages don't turn by themselves then.

use gtk::{gio, glib};

/// Screen readers say on the accessibility bus what they want to hear of, and nothing else asks for anything there. It's the
/// one place a sandboxed app can look.
pub async fn is_on() -> bool {
    listening().await.unwrap_or(false)
}

async fn listening() -> Option<bool> {
    let address = match std::env::var("AT_SPI_BUS_ADDRESS") {
        Ok(address) => address,
        Err(_) => {
            let session = gio::bus_get_future(gio::BusType::Session).await.ok()?;
            let said = call(&session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus", "GetAddress").await?;
            said.child_value(0).get::<String>()?
        }
    };
    let flags = gio::DBusConnectionFlags::AUTHENTICATION_CLIENT | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION;
    let bus = gio::DBusConnection::for_address_future(&address, flags, None).await.ok()?;
    let registry = "org.a11y.atspi.Registry";
    let said = call(&bus, registry, "/org/a11y/atspi/registry", registry, "GetRegisteredEvents").await;
    bus.close_future().await.ok();
    Some(said?.child_value(0).n_children() > 0)
}

async fn call(
    bus: &gio::DBusConnection,
    name: &str,
    path: &str,
    interface: &str,
    method: &str,
) -> Option<glib::Variant> {
    bus.call_future(Some(name), path, interface, method, None, None, gio::DBusCallFlags::NONE, 2000).await.ok()
}
