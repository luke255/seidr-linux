//! Listening now: who else on the server is playing what, on Home, on an album's or playlist's page and on their songs, and
//! private listening. The engine's `listening` has the rest. Nothing here names somebody's private playlist: it's shown
//! only if this login can see it.

mod bars;
mod details;
mod people;
pub mod private;
mod row;
mod strip;

use std::cell::RefCell;

use gtk::prelude::*;
use seidr_core::{route::Route, server::model::Playlist};
use seidr_engine::listening::{Listener, Others};
use seidr_i18n::tr;

pub use details::open as details;
pub use people::People;
pub use row::row;
pub use strip::{Strip, Which};

use crate::{backend, browse::follow};

/// Has `show` say who's listening, for as long as `widget` is on screen, and asks the server only then.
pub fn watch<W: IsA<gtk::Widget>>(widget: &W, show: impl Fn(&W, &Others) + Clone + 'static) {
    let going = std::rc::Rc::new(RefCell::new(None));
    let start = {
        let going = going.clone();
        move |widget: &W| {
            let Ok(engine) = backend::engine() else { return };
            let (weak, show) = (widget.downgrade(), show.clone());
            let held = follow(engine.listening.others(), move |others| {
                if let Some(widget) = weak.upgrade() {
                    show(&widget, &others);
                }
            });
            going.replace(Some((engine.listening.look(), held)));
        }
    };
    if widget.is_mapped() {
        start(widget);
    }
    widget.connect_map(start);
    widget.connect_unmap(move |_| drop(going.take()));
}

/// Everybody in these, each once however many devices they're on.
pub fn users(listeners: &[Listener]) -> Vec<String> {
    each_once(listeners.iter().flat_map(|l| std::iter::once(&l.user).chain(&l.with)))
}

pub fn each_once<'a>(users: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut all: Vec<String> = vec![];
    for user in users {
        if !all.iter().any(|u| u.to_lowercase() == user.to_lowercase()) {
            all.push(user.clone());
        }
    }
    all
}

/// "Sam", "Sam and Alex", "Sam +2".
pub fn names(users: &[String]) -> String {
    match users {
        [] => String::new(),
        [one] => one.clone(),
        [one, two] => tr!(listening_two, first = one, second = two),
        [one, rest @ ..] => format!("{one} +{}", rest.len()),
    }
}

/// Who, and that they've paused if they all have.
fn line(listeners: &[Listener]) -> String {
    let names = names(&users(listeners));
    if listeners.iter().all(|l| l.paused) { tr!(listening_paused_who, user = names) } else { names }
}

/// The playlist they're playing from, if whoever's here can see it.
fn playlist(of: &Listener) -> Option<Playlist> {
    let id = of.playlist_id.as_deref()?;
    let all = backend::engine().ok()?.library.playlists().borrow().clone()?;
    all.iter().find(|p| p.id == id).cloned()
}

/// What a card opens: that playlist, else the song's album. None: only the details are left.
fn opens(of: &Listener, others: &Others) -> Option<Route> {
    let album = || Some(Route::Album(others.song(of)?.album_id.clone()?));
    playlist(of).map(|p| Route::Playlist(p.id)).or_else(album)
}

fn label(classes: &[&str]) -> gtk::Label {
    gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(classes.to_vec()).build()
}

fn padlock() -> gtk::Image {
    gtk::Image::builder()
        .icon_name("system-lock-screen-symbolic")
        .tooltip_text(tr!(common_not_approved_yet))
        .pixel_size(12)
        .visible(false)
        .build()
}

/// A song a kid may not play is greyed out, as in a list. Who it is isn't.
fn dim(widget: &impl IsA<gtk::Widget>, locked: bool) {
    if locked {
        widget.add_css_class("locked-song");
    } else {
        widget.remove_css_class("locked-song");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listener(user: &str, with: &[&str], paused: bool) -> Listener {
        Listener {
            user: user.into(),
            song_id: "s".into(),
            device: "d".into(),
            device_kind: None,
            output: None,
            playlist_id: None,
            paused,
            position: None,
            at: 0,
            with: with.iter().map(|w| (*w).into()).collect(),
            device_id: None,
            joinable: false,
            reported: None,
        }
    }

    // SHR-041, SHR-046.
    #[test]
    fn people_are_named_once() {
        let said = |all: &[Listener]| seidr_i18n::in_language("en", || line(all));
        assert_eq!(said(&[listener("Sam", &[], false), listener("sam", &[], true)]), "Sam");
        assert_eq!(said(&[listener("Sam", &["Alex"], false)]), "Sam and Alex");
        assert_eq!(said(&[listener("Sam", &["Alex", "SAM"], false), listener("Kim", &[], false)]), "Sam +2");
        assert_eq!(said(&[listener("Sam", &[], true)]), "Sam · paused");
    }
}
