//! What colour everything is. The colours themselves are worked out in `seidr_core::palette`; this puts them on screen.
//!
//! **The app's own theme.** Once, at startup: `theme::install(&display)`. Then whenever the person or their choice changes:
//! `Theme::get().set_key("teal")` (what's stored: a `Choice`'s key, `system`, or `hue:268.0` from another device). GNOME's
//! light and dark, high contrast and accent colour are followed by themselves. Every libadwaita widget gets it all through
//! libadwaita's own variables, so style things with those (`var(--accent-color)`), never with a fixed colour.
//!
//! **A page.** Wrap each one in a [`TintedPage`]. It draws the wash behind its content, and until it's told of a cover it
//! has the app's theme.
//!
//! ```ignore
//! let page = TintedPage::new(&toolbar_view);
//! page.show(cached(&cover_id));                     // Some at once if it was read lately: no fade
//! let look = read_cover(cover_id, file_bytes).await?; // or read_texture, for a picture that's already loaded
//! page.show(Some(look));                            // fades there. `show(None)` fades back to the theme
//! page.follow(&bar);                                // a bar over the page takes its colours too, until it's dropped
//! ```
//!
//! **Now Playing and full-screen art** never use the theme: `page.show(look.or(Some(ArtLook::GREY)))` before the page is
//! shown, and then for each song. While the next cover is being read, leave the last look up. `page.snap(..)` changes with
//! no fade, for a song that changed while nobody was looking.
//!
//! **Any other widget** (a swipe between two pages, a swatch): [`Tint`] gives one widget, and all in it, a [`Look`], or a
//! blend of two.
//!
//! **A picture to share, or anything drawn by hand:** `look.look(Mode::DARK)` is the [`Look`] itself: `scheme.primary` and so
//! on, with `wash` at the top of the page and `scheme.background` at its foot ([`art_gradient`]). Shared pictures are always
//! dark, as on Android, so they look the same whoever makes them.
//!
//! What costs what: a page's colours reach its widgets in [`FADE_STEPS`] steps, each restyling that page and nothing else.
//! What changes on every frame is one gradient.

// Later screens use the rest of this (`docs/parity/jobs.tsv`: A5, A6, D3).
#![allow(dead_code, unused_imports)]

mod cover;
mod css;
mod page;
mod picker;
mod style;
mod tint;

pub use cover::{ArtLook, READ_AT, cached, look_at, read_cover, read_texture};
pub use css::face_class;
pub use page::{Ground, TintedPage, art_gradient};
pub use picker::ColourPicker;
pub use seidr_core::palette::{Argb, Choice, FADE_STEPS, Look, Mode, Wash};
pub use style::{Theme, install};
pub use tint::Tint;

pub(crate) fn rgba(c: Argb, alpha: f32) -> gtk::gdk::RGBA {
    let [_, r, g, b] = c.channels().map(|v| f32::from(v) / 255.0);
    gtk::gdk::RGBA::new(r, g, b, alpha)
}
