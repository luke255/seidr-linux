//! The star on an album's, artist's or playlist's page: it puts them on Home. A heart is for songs.

use gtk::{glib, prelude::*};
use seidr_core::star::Starrable;
use seidr_i18n::tr;

use super::{Held, follow};
use crate::{backend, window::Window};

/// Goes with its page's header, and follows what's starred elsewhere for as long as the second is kept.
pub fn button(window: &Window, what: Starrable) -> Option<(gtk::Button, Held)> {
    let engine = backend::engine().ok()?;
    let button = gtk::Button::builder().build();
    let (weak, id) = (button.downgrade(), what.id().to_owned());
    let held = follow(engine.library.stars(), move |stars| {
        if let Some(button) = weak.upgrade() {
            let on = stars.iter().any(|s| s.what.id() == id);
            button.set_icon_name(if on { "starred-symbolic" } else { "non-starred-symbolic" });
            button.set_tooltip_text(Some(if on { tr!(star_remove) } else { tr!(star_add) }));
            if on { button.add_css_class("accent") } else { button.remove_css_class("accent") }
        }
    });
    let window = window.downgrade();
    button.connect_clicked(move |_| {
        let Ok(engine) = backend::engine() else { return };
        let on = !engine.library.stars().borrow().iter().any(|s| s.what.id() == what.id());
        let (library, what) = (engine.library.clone(), what.clone());
        let done = engine.spawn(async move { library.set_starred(what, on).await });
        let window = window.clone();
        glib::spawn_future_local(async move {
            if let (Err(_), Some(window)) = (done.await, window.upgrade()) {
                window.toasts().say(tr!(common_cant_reach_server));
            }
        });
    });
    Some((button, held))
}
