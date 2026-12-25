//! A playlist's own picture: chosen from a file, dropped or pasted, framed, and sent.

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use seidr_i18n::tr;

use super::why;
use crate::{
    backend,
    framing::{self, Picked},
    window::Window,
};

/// Asks for a file.
pub fn pick(window: &Window, playlist: &str) {
    let (window, id) = (window.clone(), playlist.to_owned());
    glib::spawn_future_local(async move {
        let title = tr!(playlist_picture_change);
        if let Some(picked) = framing::choose(&window, title, |said| window.toasts().say(said)).await {
            frame(&window, id, picked);
        }
    });
}

pub fn from_file(window: &Window, playlist: &str, file: &gio::File) {
    let file = file.clone();
    open(window, playlist, async move { Picked::from_file(&file).await });
}

/// Pastes. Nothing happens if there's no picture to paste.
pub fn from_clipboard(window: &Window, playlist: &str) {
    let clipboard = window.clipboard();
    let has = clipboard.formats();
    if has.contains_type(gdk::FileList::static_type()) {
        open(window, playlist, async move {
            let files = clipboard.read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT).await;
            let file = files.ok()?.get::<gdk::FileList>().ok()?.files().into_iter().next()?;
            Picked::from_file(&file).await
        });
    } else if has.contains_type(gdk::Texture::static_type()) {
        open(window, playlist, async move {
            let pasted = clipboard.read_texture_future().await.ok()??;
            let file = gio::spawn_blocking(move || pasted.save_to_png_bytes()).await.ok()?;
            Picked::from_cover(file).await
        });
    }
}

fn open(window: &Window, playlist: &str, picked: impl Future<Output = Option<Picked>> + 'static) {
    let (weak, id) = (window.downgrade(), playlist.to_owned());
    glib::spawn_future_local(async move {
        let picked = picked.await;
        let Some(window) = weak.upgrade() else { return };
        match picked {
            Some(picked) => frame(&window, id, picked),
            None => window.toasts().say(tr!(playlist_picture_unreadable)),
        }
    });
}

fn frame(window: &Window, playlist: String, picked: Picked) {
    let (weak, mine) = (window.downgrade(), picked.clone());
    framing::ask(window, picked, tr!(playlist_picture_change), false, move |frame| {
        let (weak, picked, id) = (weak.clone(), mine.clone(), playlist.clone());
        glib::spawn_future_local(async move {
            let done = match framing::render(picked, frame).await {
                Ok(jpeg) => {
                    let Ok(engine) = backend::engine() else { return };
                    let library = engine.library.clone();
                    let sent = engine.spawn(async move { library.set_picture(&id, Some(&jpeg)).await });
                    drop(engine);
                    sent.await.map_err(|e| why(&e))
                }
                Err(e) => Err(e),
            };
            let Some(window) = weak.upgrade() else { return };
            window.toasts().say(&match done {
                Ok(()) => tr!(playlist_picture_changed).to_owned(),
                Err(error) => tr!(common_edit_failed, error),
            });
        });
    });
}

pub fn remove(window: &Window, playlist: &str) {
    let Ok(engine) = backend::engine() else { return };
    let (library, id) = (engine.library.clone(), playlist.to_owned());
    let done = engine.spawn(async move { library.set_picture(&id, None).await });
    let window = window.downgrade();
    glib::spawn_future_local(async move {
        let done = done.await;
        let Some(window) = window.upgrade() else { return };
        window.toasts().say(&match done {
            Ok(()) => tr!(playlist_picture_removed).to_owned(),
            Err(e) => tr!(common_edit_failed, error = why(&e)),
        });
    });
}
