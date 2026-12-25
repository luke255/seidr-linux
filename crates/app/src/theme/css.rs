//! A [`Look`] in libadwaita's words.

use std::fmt::Write;

use seidr_core::palette::{Argb, Choice, Look, Mode, look_for};

use super::rgba;

/// Every variable libadwaita 1.10 bases its widgets' colours on, bar the reds and greens that mean something.
/// `--accent-color` and the like are set too: libadwaita works them out at the root of the window, so a page with an
/// accent of its own would keep the window's.
pub fn variables(look: &Look) -> String {
    let s = &look.scheme;
    let (card, card_opacity) = look.card();
    let mut css = String::with_capacity(1600);
    let mut set = |names: &[&str], c: Argb, opacity: f64| {
        let [_, r, g, b] = c.channels();
        for name in names {
            let _ = if opacity < 1.0 {
                write!(css, "--{name}:rgb({r} {g} {b}/{opacity:.2});")
            } else {
                write!(css, "--{name}:rgb({r} {g} {b});")
            };
        }
    };
    set(&["accent-bg-color"], s.primary, 1.0);
    set(&["accent-fg-color"], s.on_primary, 1.0);
    set(&["accent-color"], look.accent_text, 1.0);
    set(&["window-bg-color", "headerbar-backdrop-color"], s.background, 1.0);
    set(
        &[
            "window-fg-color",
            "view-fg-color",
            "headerbar-fg-color",
            "headerbar-border-color",
            "sidebar-fg-color",
            "secondary-sidebar-fg-color",
            "card-fg-color",
            "dialog-fg-color",
            "popover-fg-color",
            "thumbnail-fg-color",
            "overview-fg-color",
        ],
        s.on_surface,
        1.0,
    );
    set(&["view-bg-color"], s.surface_container_lowest, 1.0);
    set(&["headerbar-bg-color", "sidebar-bg-color", "overview-bg-color"], s.surface_container, 1.0);
    set(
        &["sidebar-backdrop-color", "secondary-sidebar-bg-color", "secondary-sidebar-backdrop-color"],
        s.surface_container_low,
        1.0,
    );
    set(
        &["dialog-bg-color", "popover-bg-color", "thumbnail-bg-color"],
        if look.mode.dark { s.surface_container_high } else { s.surface_container_lowest },
        1.0,
    );
    set(&["card-bg-color"], card, card_opacity);
    // Material's, for what libadwaita has no word for.
    set(&["tonal-bg-color"], s.secondary_container, 1.0);
    set(&["tonal-fg-color"], s.on_secondary_container, 1.0);
    set(&["container-bg-color"], s.primary_container, 1.0);
    set(&["tertiary-bg-color"], s.tertiary_container, 1.0);
    set(&["outline-color"], s.outline, 1.0);
    let _ = write!(css, "--dim-opacity:{:.0}%;", look.dim * 100.0);
    css
}

/// The same as the styles of one widget, for everything inside it.
pub fn rule(selector: &str, look: &Look) -> String {
    format!(
        "{selector}{{{}color:var(--window-fg-color);-gtk-icon-palette:success var(--success-color),warning var(--warning-color),error var(--error-color),accent var(--accent-color);}}\n",
        variables(look)
    )
}

/// The class that puts `colour` behind an initial.
pub fn face_class(colour: Choice) -> String {
    format!("face-{}", colour.key())
}

/// Every colour there may be behind an initial.
pub fn faces(mode: Mode) -> String {
    let hues = Choice::ALL.into_iter().filter(|c| c.hue().is_some());
    hues.map(|c| {
        let Look { scheme, .. } = look_for(c, None, mode);
        // An avatar's own colour is on what's inside it, as a picture.
        format!(
            ".{}>*{{background:{};color:{};}}\n",
            face_class(c),
            rgba(scheme.primary, 1.0),
            rgba(scheme.on_primary, 1.0)
        )
    })
    .collect()
}
