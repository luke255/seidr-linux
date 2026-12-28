//! Every Wrapped! of theirs, as a folder that's only for keeping them together (`core::wrapped::folder`).

use std::rc::Rc;

use gtk::{gio, prelude::*};
use seidr_core::{
    sync::SourceType,
    wrapped::{FOLDER, FOLDER_NAME, year::NONE},
};
use seidr_i18n::tr;

use super::{
    collection::Collection,
    follow,
    line::{self, Line},
    pictures::Size,
};
use crate::{
    backend,
    page::Page,
    theme::ArtLook,
    widgets::{item::Item, tiles},
    window::Window,
    wrapped::{self, backdrop::SceneView},
};

pub fn wrapped_folder(window: &Window) -> Page {
    let (page, base) = Collection::new(window, tr!(library_playlist), true, false);
    let years = gio::ListStore::new::<Item>();
    base.under.append(&tiles::new(FOLDER_NAME, &years));
    base.under.set_visible(true);
    base.set_plays(false);
    base.picture(wrapped::cover::id(FOLDER).into_iter().collect(), None);
    base.hero.set_bare(FOLDER_NAME);
    page.tinted().snap(Some(ArtLook::wrapped(NONE)));
    page.tinted().set_behind(&SceneView::for_page(NONE));
    page.title_is(&base.hero.cover);
    page.loader().ready();
    let Ok(engine) = backend::engine() else { return page };
    let weak = Rc::downgrade(&base);
    let show = move || {
        let (Some(base), Ok(engine)) = (weak.upgrade(), backend::engine()) else { return };
        let all = engine.library.wrapped().borrow().clone();
        let (here, songs) = (engine.downloads.shown(), engine.library.playlist_songs().borrow().clone());
        let folders = engine.library.folders().borrow().clone();
        let line = |w: &seidr_core::wrapped::Wrapped| {
            let on = here.source(&SourceType::Playlist.source_id(&w.playlist.id)).is_some();
            let whole = on || songs.get(&w.playlist.id).is_some_and(|ids| here.has_all(ids.iter()));
            Line { here: whole, ..line::playlist(&w.playlist, false, &folders) }
        };
        base.say(FOLDER_NAME, &line::playlists(all.len()));
        line::refresh(&years, &all.iter().map(line).collect::<Vec<_>>(), Size::Card);
    };
    let (a, b) = (show.clone(), show);
    base.going.keep(follow(engine.library.wrapped(), move |_| a()));
    base.going.keep(follow(engine.downloads.watch(), move |_| b()));
    // Which also keeps it for as long as the page is there.
    page.on_refresh(move || {
        let (Ok(engine), Some(page)) = (backend::engine(), base.page.upgrade()) else { return };
        page.set_refreshing(true);
        let library = engine.library.clone();
        let asked = engine.spawn(async move { library.refresh_playlists().await });
        base.going.load(async move {
            _ = asked.await;
            page.set_refreshing(false);
        });
    });
    page
}
