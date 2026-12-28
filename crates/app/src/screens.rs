//! Which screen a tab starts on and a route opens. A job that builds a screen puts it here.

use seidr_core::{
    route::{Route, Tab},
    stock::Stock,
};
use seidr_i18n::tr;

use crate::{browse, downloads, history, page::Page, smart, window::Window};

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
    match tab {
        Tab::Home => browse::home(window),
        Tab::Search => browse::search(window),
        Tab::Library => browse::library(window),
    }
}

pub fn page(window: &Window, route: &Route) -> Page {
    #[cfg(feature = "gallery")]
    if window.is_gallery() {
        return crate::gallery::page(window, route);
    }
    match route {
        Route::Album(id) => browse::album(window, id),
        Route::Artist(id) => browse::artist(window, id),
        Route::Playlist(id) => browse::playlist(window, id),
        Route::Stock(key) if Stock::of(key).is_some() => browse::stock(window, Stock::of(key).expect("just seen")),
        Route::Downloads => downloads::page(window),
        Route::SmartRules(id) => smart::rules(window, id),
        Route::NewSmart(name) => smart::new(window, name),
        Route::PlaylistHistory(id) => history::versions(window, id),
        Route::Wrapped => browse::wrapped_folder(window),
        Route::DeletedPlaylists => history::deleted(window),
        _ => not_built(window, ""),
    }
}

/// Holds the place of a screen that isn't there yet. Nothing opens one.
fn not_built(window: &Window, title: &str) -> Page {
    let page = Page::new(window, title);
    page.loader().empty("audio-x-generic-symbolic", title, "", None);
    page
}
