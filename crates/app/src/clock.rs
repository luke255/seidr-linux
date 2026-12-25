//! Times of day as GNOME's clock shows them: with 24 hours or 12.

use std::cell::Cell;

use gtk::{gio, glib, prelude::*};

thread_local!(static TWELVE: Cell<bool> = const { Cell::new(false) });

/// Asks the desktop which it is, for the next [`time`]. It may have changed since it was last asked.
pub fn look() {
    glib::spawn_future_local(async {
        if let Some(format) = format().await {
            TWELVE.set(format == "12h");
        }
    });
}

/// Through the portal: a sandbox can't see the desktop's own settings.
async fn format() -> Option<String> {
    let bus = gio::bus_get_future(gio::BusType::Session).await.ok()?;
    let answer = bus
        .call_future(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Settings",
            "Read",
            Some(&("org.gnome.desktop.interface", "clock-format").to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            2000,
        )
        .await
        .ok()?;
    // A variant in a variant.
    let mut value = answer.try_child_value(0)?;
    while value.is_type(glib::VariantTy::VARIANT) {
        value = value.as_variant()?;
    }
    value.get()
}

/// `ms` since 1970.
pub fn time(ms: i64) -> String {
    let format = if TWELVE.get() { "%-I:%M %p" } else { "%H:%M" };
    let at = glib::DateTime::from_unix_local(ms / 1000).and_then(|t| t.format(format));
    at.map(Into::into).unwrap_or_default()
}
