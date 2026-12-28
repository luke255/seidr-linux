//! Changing playlists: asks whatever has to be asked, has the engine do it, and says what came of it. Pages follow by
//! themselves.

pub mod folders;
mod names;
mod picker;
mod picture;

use std::sync::Arc;

use adw::prelude::*;
use gtk::glib;
use seidr_core::{
    rights::{self, Kind, Looker, Rights},
    route::Route,
    server::{Error, model::Playlist},
};
use seidr_engine::{
    editor::{Deleted, Editor, Outcome, Saved},
    sync_store::Version,
};
use seidr_i18n::tr;

pub use picker::choose as add_to_playlist;
pub use picture::{from_clipboard, from_file, pick, remove as remove_picture};

use crate::{backend, browse::featured, state, toasts::Edit, window::Window};

/// The server's own words, if it had any.
pub fn why(e: &Error) -> String {
    match e {
        Error::Refused { message, .. } if !message.trim().is_empty() => message.clone(),
        e if e.out_of_reach() => tr!(sync_cant_reach).into(),
        _ => tr!(sync_server_error).into(),
    }
}

/// The same for rules and folders, which only Navidrome has. None for anything else there's nothing special to say about.
pub fn why_rules(e: &Error) -> Option<String> {
    match e {
        Error::NotNavidrome => Some(tr!(smart_not_navidrome).into()),
        Error::NativeRefused(status) => Some(tr!(smart_refused, status)),
        e if e.out_of_reach() => Some(tr!(sync_cant_reach).into()),
        _ => None,
    }
}

pub fn said_rules(saved: Result<Saved, Error>) -> Edit {
    match saved {
        Ok(Saved::Done(_)) => Edit::Applied,
        Ok(Saved::Conflict(_)) => Edit::Conflict,
        Err(e) => Edit::Failed(why_rules(&e).unwrap_or_else(|| why(&e))),
    }
}

pub fn said(outcome: Outcome) -> Edit {
    match outcome {
        Outcome::Applied => Edit::Applied,
        Outcome::Queued => Edit::Queued,
        Outcome::Conflict => Edit::Conflict,
        Outcome::Failed(e) => Edit::Failed(why(&e)),
    }
}

/// What kind of playlist it is, to whoever's here.
pub fn kind(p: &Playlist) -> Kind {
    let Ok(engine) = backend::engine() else { return Kind::default() };
    let library = &engine.library;
    let wrapped = library.wrapped().borrow().iter().any(|w| w.playlist.id == p.id);
    let others = library.is_others(p);
    // A server marks other people's read-only as well, so theirs is smart only if its rules say so.
    let smart = p.readonly && !wrapped && (!others || library.pictures().borrow().smart.contains(&p.id));
    let folder = library.folders().borrow().is_folder(&p.id);
    Kind { others, smart, wrapped, folder }
}

pub fn rights(window: &Window, p: &Playlist) -> Rights {
    let looker = match window.state().kind() {
        Some(state::Kind::GrownUp) => Looker::Grown,
        Some(state::Kind::Kid) => Looker::Kid,
        Some(state::Kind::Guest) | None => Looker::Guest,
    };
    rights::of(looker, kind(p))
}

/// Those a song can be put in, in the server's order.
pub fn own_playlists(window: &Window) -> Vec<Playlist> {
    let Ok(engine) = backend::engine() else { return vec![] };
    let all = engine.library.playlists().borrow().clone().unwrap_or_default();
    all.iter().filter(|p| rights(window, p).songs).cloned().collect()
}

/// Has the engine do `work`, whatever happens to the page it was asked from, and then tells the window.
pub fn run<T: Send + 'static, F: Future<Output = T> + Send + 'static>(
    window: &Window,
    work: impl FnOnce(Arc<Editor>) -> F,
    then: impl FnOnce(&Window, T) + 'static,
) {
    let Ok(engine) = backend::engine() else { return };
    let done = engine.spawn(work(engine.editor.clone()));
    let window = window.downgrade();
    glib::spawn_future_local(async move {
        let done = done.await;
        if let Some(window) = window.upgrade() {
            then(&window, done);
        }
    });
}

/// Puts one song on the end of a playlist, once they've said so if it's there already.
pub fn add(window: &Window, playlist: &str, name: &str, song: &str) {
    let (id, title, asked) = (playlist.to_owned(), name.to_owned(), song.to_owned());
    let (p, s) = (id.clone(), asked.clone());
    run(
        window,
        move |editor| async move { editor.has(&p, &s).await },
        move |window, has| {
            if !has {
                return put_in(window, id, title, asked);
            }
            let dialog = adw::AlertDialog::builder()
                .heading(tr!(menu_already_added))
                .body(tr!(menu_already_in, playlist = &title))
                .default_response("no")
                .close_response("no")
                .build();
            dialog.add_responses(&[("no", tr!(menu_dont_add)), ("add", tr!(menu_add_anyway))]);
            let weak = window.downgrade();
            dialog.connect_response(Some("add"), move |_, _| {
                if let Some(window) = weak.upgrade() {
                    put_in(&window, id.clone(), title.clone(), asked.clone());
                }
            });
            dialog.present(Some(window));
        },
    );
}

fn put_in(window: &Window, playlist: String, name: String, song: String) {
    let (id, songs) = (playlist.clone(), vec![song]);
    let added = songs.clone();
    run(
        window,
        move |editor| async move { editor.add(&id, &added).await },
        move |window, outcome| {
            let said_undone = tr!(playlist_removed_from, playlist = &name);
            let undo = undo(window, said_undone, move |editor| {
                let (id, songs) = (playlist.clone(), songs.clone());
                async move { editor.undo_add(&id, songs).await }
            });
            window.toasts().edited(&said(outcome), &tr!(menu_added_to, playlist = name), Some(undo));
        },
    );
}

/// What a message's Undo does: `work`, and then it says `applied`.
fn undo<F: Future<Output = Outcome> + Send + 'static>(
    window: &Window,
    applied: String,
    work: impl Fn(Arc<Editor>) -> F + 'static,
) -> Box<dyn Fn()> {
    let window = window.downgrade();
    Box::new(move || {
        let Some(window) = window.upgrade() else { return };
        let applied = applied.clone();
        run(&window, &work, move |window, outcome| window.toasts().edited(&said(outcome), &applied, None));
    })
}

/// Takes out the copy of `song` that's `at` that place in the playlist.
pub fn remove(window: &Window, playlist: &str, name: &str, song: &str, at: usize) {
    let (id, song, name) = (playlist.to_owned(), song.to_owned(), name.to_owned());
    let (p, s) = (id.clone(), song.clone());
    run(
        window,
        move |editor| async move { editor.remove(&p, &s, at).await },
        move |window, (outcome, before)| {
            let undo = before.map(|before| {
                undo(window, tr!(playlist_put_back, playlist = &name), move |editor| {
                    let (id, song, before) = (id.clone(), song.clone(), before.clone());
                    async move { editor.undo_remove(&id, song, before).await }
                })
            });
            window.toasts().edited(&said(outcome), &tr!(playlist_removed_from, playlist = name), undo);
        },
    );
}

pub fn rename(window: &Window, playlist: &str, name: &str) {
    let id = playlist.to_owned();
    names::ask(window, tr!(playlist_rename_title), name, tr!(playlist_save), move |window, name| {
        let id = id.clone();
        run(
            window,
            move |editor| async move { editor.rename(&id, &name).await },
            |window, outcome| window.toasts().edited(&said(outcome), tr!(playlist_renamed), None),
        );
    });
}

pub fn share(window: &Window, playlist: &str, on: bool) {
    let (id, unshared) = (playlist.to_owned(), playlist.to_owned());
    run(
        window,
        move |editor| async move { editor.share(&id, on).await },
        move |window, outcome| {
            let applied = if on { tr!(playlist_shared_now) } else { tr!(playlist_unshared_now) };
            // Nobody else could open it.
            if let (false, Outcome::Applied, Ok(engine)) = (on, &outcome, backend::engine())
                && engine.library.listed(&unshared).is_some_and(|p| featured::in_week(&p))
            {
                engine.synced.feature(&unshared, false);
            }
            window.toasts().edited(&said(outcome), applied, None);
        },
    );
}

/// Has it in everyone's Featured for a week, which needs it shared, or takes it out again.
pub fn feature(window: &Window, p: &Playlist) {
    let id = p.id.clone();
    let done = move |window: &Window, outcome: Outcome| {
        if let (Outcome::Applied, Ok(engine)) = (&outcome, backend::engine()) {
            engine.synced.feature(&id, true);
        }
        window.toasts().edited(&said(outcome), &tr!(featured_now, day = featured::week_ends()), None);
    };
    if featured::in_week(p) {
        // The switch says so.
        if let Ok(engine) = backend::engine() {
            engine.synced.feature(&p.id, false);
        }
    } else if p.public {
        done(window, Outcome::Applied);
    } else {
        let id = p.id.clone();
        run(window, move |editor| async move { editor.share(&id, true).await }, done);
    }
}

/// Saves the order of a playlist that was `seen` as it was. Then `then`, with what came of it.
pub fn reorder(
    window: &Window,
    playlist: &str,
    seen: Vec<String>,
    wanted: Vec<String>,
    then: impl FnOnce(&Outcome) + 'static,
) {
    let id = playlist.to_owned();
    run(
        window,
        move |editor| async move { editor.reorder(&id, seen, wanted).await },
        move |window, outcome| {
            then(&outcome);
            window.toasts().edited(&said(outcome), tr!(playlist_order_saved), None);
        },
    );
}

pub fn copy(window: &Window, playlist: &str, name: &str) {
    let (id, name) = (playlist.to_owned(), name.to_owned());
    let title = name.clone();
    run(
        window,
        move |editor| async move { editor.copy(&id, &title).await },
        move |window, made| match made {
            Ok(id) => {
                window.toasts().say(&tr!(playlist_copied, playlist = name));
                window.open(&Route::Playlist(id));
            }
            Err(_) => window.toasts().say(tr!(playlist_copy_failed)),
        },
    );
}

/// Asks first. `gone` once it is.
pub fn delete(window: &Window, playlist: &str, name: &str, gone: impl Fn() + 'static) {
    let tree = backend::engine().map(|e| e.library.folders().borrow().clone()).unwrap_or_default();
    // A folder it leaves with nothing goes too.
    let emptied = tree.emptied(playlist, tree.parent(playlist), None);
    let mut body = tr!(playlist_delete_body).to_owned();
    if let Some(folder) = emptied.last() {
        body = format!("{body}\n\n{}", tr!(folder_empties, folder = tree.short(folder)));
    }
    let dialog = adw::AlertDialog::builder()
        .heading(tr!(playlist_delete_title, playlist = name))
        .body(body)
        .default_response("cancel")
        .close_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", tr!(common_cancel)), ("delete", tr!(playlist_delete_confirm))]);
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    let (weak, id, name, gone) = (window.downgrade(), playlist.to_owned(), name.to_owned(), std::rc::Rc::new(gone));
    dialog.connect_response(Some("delete"), move |_, _| {
        let Some(window) = weak.upgrade() else { return };
        let (id, name, gone, emptied) = (id.clone(), name.clone(), gone.clone(), emptied.clone());
        run(
            &window,
            move |editor| async move { editor.delete(&id).await },
            move |window, deleted| match deleted {
                Ok(deleted) => {
                    gone();
                    emptied.into_iter().for_each(|f| window.close_page(&Route::Playlist(f)));
                    let said = tr!(playlist_deleted, playlist = name);
                    let Some(deleted) = deleted else { return window.toasts().say(&said) };
                    let weak = window.downgrade();
                    window.toasts().say_with_undo(&said, move || {
                        if let Some(window) = weak.upgrade() {
                            restore(&window, deleted.clone());
                        }
                    });
                }
                Err(e) => window.toasts().edited(&Edit::Failed(why(&e)), "", None),
            },
        );
    });
    dialog.present(Some(window));
}

fn restore(window: &Window, deleted: Deleted) {
    let (name, was) = (deleted.name.clone(), deleted.id.clone());
    run(
        window,
        move |editor| async move { editor.undelete(deleted).await },
        move |window, made| match made {
            Ok(id) => {
                if let Ok(engine) = backend::engine() {
                    engine.synced.restored(&was, &id);
                }
                window.toasts().say(&tr!(playlist_restored, playlist = name));
                window.open(&Route::Playlist(id));
            }
            Err(_) => window.toasts().say(tr!(playlist_restore_failed)),
        },
    );
}

/// An empty one, which opens; or a smart one, or a folder, if they can make those.
pub fn new_playlist(window: &Window) {
    let [smart, folder, combined] =
        [tr!(smart_create_choice), tr!(folder_create_choice), tr!(folder_combine_choice)].map(folders::choice);
    // It's one or the other.
    let unless = |this: &adw::SwitchRow, other: &adw::SwitchRow| {
        this.connect_active_notify(glib::clone!(
            #[weak]
            other,
            move |this| {
                if this.is_active() {
                    other.set_active(false);
                }
            }
        ));
    };
    unless(&smart, &folder);
    unless(&folder, &smart);
    folder.bind_property("active", &combined, "visible").sync_create().build();
    let more: Vec<gtk::Widget> = if folders::can_make(window) {
        [&smart, &folder, &combined].map(|row| row.clone().upcast()).into()
    } else {
        vec![]
    };
    names::ask_with(window, tr!(library_create_playlist), "", tr!(library_create), &more, move |window, name| {
        if smart.is_active() {
            return window.open(&Route::NewSmart(name));
        }
        if folder.is_active() {
            return folders::fill_new(window, name, combined.is_active());
        }
        run(
            window,
            move |editor| async move { editor.create(&name, vec![]).await },
            |window, made| match made {
                Ok(id) => window.open(&Route::Playlist(id)),
                Err(_) => window.toasts().say(tr!(library_create_failed)),
            },
        );
    });
}

/// One with this song in it.
fn new_with(window: &Window, song: String) {
    names::ask(window, tr!(menu_new_playlist), "", tr!(menu_create), move |window, name| {
        let (title, songs) = (name.clone(), vec![song.clone()]);
        run(
            window,
            move |editor| async move { editor.create(&title, songs).await },
            move |window, made| {
                let words = match made {
                    Ok(_) => tr!(menu_created, playlist = name),
                    Err(_) => tr!(menu_create_failed).into(),
                };
                window.toasts().say(&words);
            },
        );
    });
}

/// Makes `v`'s songs a playlist called `name`, which opens. `gone`: it was deleted, so it comes back with its rules, if it
/// had any, and its history.
pub fn copy_version(window: &Window, v: Version, name: String, gone: bool, failed: impl Fn() + 'static) {
    let was = v.name.clone();
    run(
        window,
        move |editor| async move {
            if gone { editor.bring_back(&v, name).await } else { editor.create(&name, v.songs).await }
        },
        move |window, made| match made {
            Ok(id) => {
                window.toasts().say(&tr!(playlist_copied, playlist = was));
                window.open(&Route::Playlist(id));
            }
            Err(_) => {
                failed();
                window.toasts().say(tr!(playlist_copy_failed));
            }
        },
    );
}

/// Puts an earlier version's rules back, whatever they are now: those are in the history already. Its page goes.
pub fn restore_rules(window: &Window, v: Version, failed: impl Fn() + 'static) {
    let id = v.playlist.clone();
    run(
        window,
        move |editor| async move { editor.restore_rules(&v.playlist, &v).await },
        move |window, saved| {
            match &saved {
                Ok(_) => window.close_page(&Route::PlaylistHistory(id)),
                Err(_) => failed(),
            }
            window.toasts().edited(&said_rules(saved), tr!(smart_restored), None);
        },
    );
}
