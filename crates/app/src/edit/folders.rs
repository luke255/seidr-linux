//! Folders: making them, moving playlists in and out, and what's in them.

use std::{cell::RefCell, collections::BTreeSet, rc::Rc};

use adw::prelude::*;
use gtk::{gio, glib, pango};
use seidr_core::{folders::Tree, route::Route, server::model::Playlist};
use seidr_engine::editor::Outcome;
use seidr_i18n::tr;

use super::{names, run, why, why_rules};
use crate::{
    backend,
    browse::{
        a_to_z,
        line::{self, Line},
        pictures::Size,
    },
    smart::words::Names,
    state::Kind,
    toasts::Edit,
    widgets::{
        item::Item,
        list::{self, ListOptions},
    },
    window::Window,
};

/// Whether whoever's here can make folders and smart playlists: a grown-up, on Navidrome.
pub fn can_make(window: &Window) -> bool {
    window.state().kind() == Some(Kind::GrownUp)
        && backend::engine().is_ok_and(|e| e.library.pictures().borrow().native)
}

pub fn said(outcome: Outcome) -> Edit {
    match outcome {
        Outcome::Failed(e) => Edit::Failed(why_rules(&e).unwrap_or_else(|| why(&e))),
        outcome => super::said(outcome),
    }
}

/// A switch in the dialog that makes one.
pub fn choice(title: &str) -> adw::SwitchRow {
    adw::SwitchRow::builder().title(title).build()
}

/// The user's own that `wanted` is true of, A to Z by the names the server has, which keeps a folder's together.
fn own(tree: &Tree, wanted: impl Fn(&Playlist) -> bool) -> Vec<Playlist> {
    let Ok(engine) = backend::engine() else { return vec![] };
    let all = engine.library.playlists().borrow().clone().unwrap_or_default();
    let mut own: Vec<_> = all.iter().filter(|p| !engine.library.is_others(p) && wanted(p)).cloned().collect();
    let name = |p: &Playlist| tree.get(&p.id).map_or_else(|| p.name.clone(), |p| p.name.clone());
    own.sort_by(|a, b| a_to_z::playlists(&name(a), &name(b)));
    own
}

fn tree() -> Rc<Tree> {
    Rc::new(backend::engine().map(|e| Tree::clone(&e.library.folders().borrow())).unwrap_or_default())
}

/// A dialog's list under a header bar, with something said over it.
fn dialog(title: &str, said: Option<&str>, list: &gtk::ListView, header: &adw::HeaderBar) -> adw::Dialog {
    let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(list).build();
    let whole = adw::ToolbarView::builder().content(&scroller).build();
    whole.add_top_bar(header);
    if let Some(said) = said {
        let label = gtk::Label::builder().label(said).wrap(true).xalign(0.0).css_classes(["note"]).build();
        whole.add_top_bar(&label);
    }
    adw::Dialog::builder().title(title).content_width(420).content_height(560).focus_widget(list).child(&whole).build()
}

/// Asks where a playlist or folder is to go: a folder there is, a new one, or none.
pub fn choose(window: &Window, playlist: &str) {
    let tree = tree();
    let current = tree.parent(playlist).map(str::to_owned);
    let folders =
        own(&tree, |p| tree.is_folder(&p.id) && Some(&p.id) != current.as_ref() && tree.can_move(playlist, &p.id));
    let store = gio::ListStore::new::<Item>();
    let line = |key: &str, title: &str, icon| Line { key: key.into(), title: title.into(), icon, ..Line::default() };
    let mut lines = vec![line("new", tr!(folder_new), "folder-new-symbolic")];
    if current.is_some() {
        lines.push(line("none", tr!(folder_none), "go-up-symbolic"));
    }
    for f in &folders {
        let subtitle = tree.path(&f.id).unwrap_or_default();
        lines.push(Line { subtitle, ..line(&format!("in:{}", f.id), &f.name, "folder-symbolic") });
    }
    line::refresh(&store, &lines, Size::Row);

    let (weak, id, there) = (window.downgrade(), playlist.to_owned(), tree.clone());
    let open: Rc<RefCell<Option<glib::WeakRef<adw::Dialog>>>> = Rc::default();
    let this = open.clone();
    let chosen = move |item: &Item| {
        if let Some(dialog) = this.borrow().as_ref().and_then(glib::WeakRef::upgrade) {
            dialog.close();
        }
        let Some(window) = weak.upgrade() else { return };
        match (item.key().strip_prefix("in:"), &current) {
            (Some(folder), _) => {
                put(&window, &there, &id, Some(folder), tr!(folder_moved, folder = item.title()));
            }
            (None, Some(now)) if item.key() == "none" => {
                put(&window, &there, &id, None, tr!(folder_moved_out, folder = there.short(now)));
            }
            _ => name_new(&window, id.clone(), current.clone()),
        }
    };
    let rows = list::rows(&store, ListOptions { activate: Some(Box::new(chosen)), ..ListOptions::default() });
    let empties = tree.emptied(playlist, tree.parent(playlist), None);
    let empties = empties.last().map(|f| tr!(folder_empties, folder = tree.short(f)));
    let dialog = dialog(tr!(folder_move), empties.as_deref(), &rows, &adw::HeaderBar::new());
    open.replace(Some(dialog.downgrade()));
    dialog.present(Some(window));
}

fn put(window: &Window, tree: &Tree, playlist: &str, folder: Option<&str>, applied: String) {
    // What would be left with nothing goes, and its page with it.
    let gone = tree.emptied(playlist, tree.parent(playlist), folder);
    let (id, folder) = (playlist.to_owned(), folder.map(str::to_owned));
    run(
        window,
        move |editor| async move { editor.move_to(vec![id], folder).await },
        move |window, outcome| {
            if outcome == Outcome::Applied {
                gone.into_iter().for_each(|f| window.close_page(&Route::Playlist(f)));
            }
            window.toasts().edited(&said(outcome), &applied, None);
        },
    );
}

/// A new folder where the playlist was, with it in.
fn name_new(window: &Window, playlist: String, above: Option<String>) {
    let combined = choice(tr!(folder_combine_choice));
    let on = combined.clone();
    names::ask_with(window, tr!(folder_new), "", tr!(library_create), &[combined.upcast()], move |window, name| {
        let (ids, above, on, title) = (vec![playlist.clone()], above.clone(), on.is_active(), name.clone());
        run(
            window,
            move |editor| async move { editor.create_folder(&title, ids, on, above).await },
            move |window, made| match made {
                Ok(_) => window.toasts().say(&tr!(menu_created, playlist = name)),
                Err(e) => window.toasts().edited(&said(Outcome::Failed(e)), "", None),
            },
        );
    });
}

/// Asks what goes in a new folder, which then opens: Navidrome won't have an empty one.
pub fn fill_new(window: &Window, name: String, combined: bool) {
    pick(window, None, move |window, ids| {
        let title = name.clone();
        run(
            window,
            move |editor| async move { editor.create_folder(&title, ids, combined, None).await },
            |window, made| match made {
                Ok(id) => window.open(&Route::Playlist(id)),
                Err(e) => window.toasts().edited(&said(Outcome::Failed(e)), "", None),
            },
        );
    });
}

/// Asks which of their playlists go in a folder too.
pub fn add(window: &Window, folder: &str, name: &str) {
    let (folder, name) = (folder.to_owned(), name.to_owned());
    pick(window, Some(&folder.clone()), move |window, ids| {
        let (to, applied) = (folder.clone(), tr!(folder_moved, folder = &name));
        let tree = tree();
        let mut gone: Vec<_> = ids.iter().flat_map(|id| tree.emptied(id, tree.parent(id), Some(&folder))).collect();
        gone.dedup();
        run(
            window,
            move |editor| async move { editor.move_to(ids, Some(to)).await },
            move |window, outcome| {
                if outcome == Outcome::Applied {
                    gone.into_iter().for_each(|f| window.close_page(&Route::Playlist(f)));
                }
                window.toasts().edited(&said(outcome), &applied, None);
            },
        );
    });
}

/// `then` gets those ticked, without what goes along with a folder that's ticked too.
fn pick(window: &Window, folder: Option<&str>, then: impl Fn(&Window, Vec<String>) + 'static) {
    let tree = tree();
    let wrapped: BTreeSet<String> = backend::engine()
        .map(|e| e.library.wrapped().borrow().iter().map(|w| w.playlist.id.clone()).collect())
        .unwrap_or_default();
    let fits = |id: &str| folder.is_none_or(|f| tree.parent(id) != Some(f) && tree.can_move(id, f));
    let playlists = own(&tree, |p| !wrapped.contains(&p.id) && fits(&p.id));
    let choices: Names = playlists.into_iter().map(|p| (p.id, p.name)).collect();

    let picked: Rc<RefCell<Vec<String>>> = Rc::default();
    let confirm = if folder.is_some() { tr!(folder_add_confirm) } else { tr!(library_create) };
    let done = gtk::Button::builder()
        .label(confirm)
        .can_shrink(true)
        .sensitive(false)
        .css_classes(["suggested-action"])
        .build();
    let cancel = gtk::Button::builder().label(tr!(common_cancel)).can_shrink(true).build();
    let list = ticks(choices, &tree, picked.clone(), {
        let done = done.clone();
        move |any| done.set_sensitive(any)
    });
    let header = adw::HeaderBar::builder().show_start_title_buttons(false).show_end_title_buttons(false).build();
    header.pack_start(&cancel);
    header.pack_end(&done);
    let dialog = dialog(tr!(folder_pick), None, &list, &header);
    cancel.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        move |_| _ = dialog.close()
    ));
    let weak = window.downgrade();
    done.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        move |_| {
            dialog.close();
            if let Some(window) = weak.upgrade() {
                then(&window, tree.outermost(&picked.borrow()));
            }
        }
    ));
    dialog.present(Some(window));
}

/// A box to tick for each, with the folders it's in under its name.
fn ticks(all: Names, tree: &Tree, picked: Rc<RefCell<Vec<String>>>, any: impl Fn(bool) + 'static) -> gtk::ListView {
    let paths: Vec<_> = all.iter().map(|(id, _)| tree.path(id).unwrap_or_default()).collect();
    let places = gtk::StringList::new(&[]);
    all.iter().for_each(|(_, name)| places.append(name));
    let (all, any) = (Rc::new(all), Rc::new(any));
    let factory = gtk::SignalListItemFactory::new();
    let (ids, chosen) = (all.clone(), picked.clone());
    factory.connect_setup(move |_, cell| {
        let Some(cell) = cell.downcast_ref::<gtk::ListItem>() else { return };
        let label = || gtk::Label::builder().xalign(0.0).ellipsize(pango::EllipsizeMode::End).build();
        let (name, path) = (label(), label());
        path.set_css_classes(&["dimmed", "caption"]);
        let words = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).build();
        words.append(&name);
        words.append(&path);
        let tick = gtk::CheckButton::builder().child(&words).css_classes(["tick"]).build();
        // The box is what the keyboard's on, not the row round it.
        cell.set_focusable(false);
        cell.set_activatable(false);
        cell.set_child(Some(&tick));
        let (cell, ids, chosen, any) = (cell.downgrade(), ids.clone(), chosen.clone(), any.clone());
        tick.connect_toggled(move |tick| {
            let Some((id, _)) = cell.upgrade().and_then(|cell| ids.get(cell.position() as usize)) else { return };
            let mut chosen = chosen.borrow_mut();
            chosen.retain(|c| c != id);
            if tick.is_active() {
                chosen.push(id.clone());
            }
            any(!chosen.is_empty());
        });
    });
    factory.connect_bind(move |_, cell| {
        let Some(cell) = cell.downcast_ref::<gtk::ListItem>() else { return };
        let Some(tick) = cell.child().and_downcast::<gtk::CheckButton>() else { return };
        let i = cell.position() as usize;
        let labels = tick.child().and_then(|w| w.first_child().and_downcast::<gtk::Label>());
        if let Some((name, path)) =
            labels.and_then(|l| Some((l.clone(), l.next_sibling().and_downcast::<gtk::Label>()?)))
        {
            name.set_label(&all[i].1);
            path.set_label(&paths[i]);
            path.set_visible(!paths[i].is_empty());
        }
        let on = picked.borrow().contains(&all[i].0);
        tick.set_active(on);
    });
    let list = gtk::ListView::new(Some(gtk::NoSelection::new(Some(places))), Some(factory));
    list.set_css_classes(&["items"]);
    list.set_tab_behavior(gtk::ListTabBehavior::Item);
    list
}

/// Whether it plays as one.
pub fn combine(window: &Window, folder: &str, on: bool) {
    let id = folder.to_owned();
    run(
        window,
        move |editor| async move { editor.combine(&id, on).await },
        // The page itself shows that it went through.
        |window, outcome| {
            if outcome != Outcome::Applied {
                window.toasts().edited(&said(outcome), "", None);
            }
        },
    );
}

/// Asks first. What's in it stays, which is what's said, and there's no Undo: it's in Recently deleted.
pub fn delete(window: &Window, folder: &str, name: &str) {
    let dialog = adw::AlertDialog::builder()
        .heading(tr!(playlist_delete_title, playlist = name))
        .body(tr!(folder_delete_body))
        .default_response("cancel")
        .close_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", tr!(common_cancel)), ("delete", tr!(folder_delete))]);
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    let (weak, id, name) = (window.downgrade(), folder.to_owned(), name.to_owned());
    dialog.connect_response(Some("delete"), move |_, _| {
        let Some(window) = weak.upgrade() else { return };
        let (id, route, name) = (id.clone(), Route::Playlist(id.clone()), name.clone());
        run(
            &window,
            move |editor| async move { editor.delete_folder(&id).await },
            move |window, outcome| {
                if outcome == Outcome::Applied {
                    window.close_page(&route);
                }
                window.toasts().edited(&said(outcome), &tr!(playlist_deleted, playlist = name), None);
            },
        );
    });
    dialog.present(Some(window));
}
