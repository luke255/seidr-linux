//! Which screen a tab starts on and a route opens. A job that builds a screen puts it here.

use seidr_core::route::{Route, Tab};
use seidr_i18n::tr;

use crate::{page::Page, window::Window};

pub fn title(tab: Tab) -> &'static str {
    match tab {
        Tab::Home => tr!(nav_home),
        Tab::Search => tr!(nav_search),
        Tab::Library => tr!(nav_library),
    }
}

pub fn icon(tab: Tab) -> &'static str {
    match tab {
        Tab::Home => "user-home-symbolic",
        Tab::Search => "system-search-symbolic",
        Tab::Library => "seidr-library-symbolic",
    }
}

/// A tab's first page.
pub fn first(window: &Window, tab: Tab) -> Page {
    #[cfg(feature = "gallery")]
    if window.is_gallery() {
        return crate::gallery::first(window, tab);
    }
    not_built(window, title(tab))
}

pub fn page(window: &Window, route: &Route) -> Page {
    #[cfg(feature = "gallery")]
    if window.is_gallery() {
        return crate::gallery::page(window, route);
    }
    match route {
        Route::Downloads => not_built(window, tr!(downloads_title)),
        Route::DeletedPlaylists => not_built(window, tr!(deleted_playlists)),
        _ => not_built(window, ""),
    }
}

/// Holds the place of a screen that isn't there yet. Nobody can sign in to see one.
fn not_built(window: &Window, title: &str) -> Page {
    let page = Page::new(window, title);
    page.loader().empty("audio-x-generic-symbolic", title, "", None);
    page
}
