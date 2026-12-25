//! Everything about what some of them are playing: the song, whose pages open from here, their device, and where it plays.

use std::{cell::RefCell, rc::Rc, time::Duration};

use adw::prelude::*;
use gtk::glib;
use seidr_core::{
    connect::message::{COMPUTER, HEADSET, PHONE, SPEAKER, SPEAKER_GROUP, TV},
    format::duration,
    listening::{BLUETOOTH, CAR, CLIENT, HEADPHONES, Output},
    route::Route,
    server::model::Song,
};
use seidr_engine::{
    clock::now_ms,
    listening::{Listener, Others},
};
use seidr_i18n::tr;

use super::{dim, label, names, padlock, people::People, playlist, strip::Which, users, watch};
use crate::{
    browse::{
        Held, follow,
        pictures::{self, Size},
    },
    connect::sign_in::icon,
    nav,
    together::Ask,
    widgets::{cover::Cover, tall},
};

/// Whoever `which` picks out, for as long as it's open. When there's nobody left it stays as it was. What it opens, it
/// opens from `from`.
pub fn open(from: &impl IsA<gtk::Widget>, which: Which) {
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["listening-details"]).build();
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .child(&body)
        .build();
    let whole = adw::ToolbarView::builder().content(&scroller).build();
    whole.add_top_bar(&adw::HeaderBar::new());
    let dialog = adw::Dialog::builder().title(tr!(home_listening)).content_width(440).child(&whole).build();
    // A way in comes a moment later, when they're found near.
    tall::fits(&dialog, &scroller, &body);
    let go: Go = {
        let (dialog, from) = (dialog.downgrade(), from.clone().upcast::<gtk::Widget>().downgrade());
        Rc::new(move |route: &Route| {
            if let Some(dialog) = dialog.upgrade() {
                dialog.force_close();
            }
            if let Some(from) = from.upgrade() {
                nav::open(&from, &route.to_string());
            }
        })
    };
    let parts = Rc::new(RefCell::new((vec![], vec![])));
    let shown = parts.clone();
    let fill = move |body: &gtk::Box, others: &Others| {
        let now = which(others);
        let songs: Vec<Option<Song>> = now.iter().map(|l| others.song(l).cloned()).collect();
        let same = shown.borrow().1.iter().map(|(l, s): &(Listener, Option<Song>)| (l, s)).eq(now.iter().zip(&songs));
        if now.is_empty() || same {
            return;
        }
        while let Some(old) = body.first_child() {
            body.remove(&old);
        }
        let mut made = vec![];
        for (i, l) in now.iter().enumerate() {
            if i > 0 {
                body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            }
            let part = Part::new(l, others, &go);
            body.append(&part.widget);
            part.tick();
            made.push(part);
        }
        shown.replace((made, now.into_iter().zip(songs).collect()));
    };
    // Now, as it's as tall as what's in it when it opens.
    if let Ok(engine) = crate::backend::engine() {
        fill(&body, &engine.listening.others().borrow());
    }
    watch(&body, fill);
    let ticking = Rc::downgrade(&parts);
    glib::timeout_add_local(Duration::from_secs(1), move || {
        let Some(parts) = ticking.upgrade() else { return glib::ControlFlow::Break };
        parts.borrow().0.iter().for_each(Part::tick);
        glib::ControlFlow::Continue
    });
    if let Ok(engine) = crate::backend::engine() {
        // Let in: Now Playing opens, and this isn't left over it.
        let (weak, out) = (dialog.downgrade(), engine.sharing.joined().borrow().is_none());
        let joined = follow(engine.sharing.joined(), move |joined| {
            if let Some(dialog) = weak.upgrade().filter(|_| out && joined.is_some()) {
                dialog.close();
            }
        });
        // And it says why they weren't.
        let kept = std::cell::Cell::new(Some((joined, engine.sharing.show(), engine.sharing.look_near(true))));
        dialog.connect_closed(move |_| drop(kept.take()));
    }
    dialog.present(Some(from));
}

type Go = Rc<dyn Fn(&Route)>;

/// One device's.
struct Part {
    widget: gtk::Box,
    state: gtk::Label,
    of: Listener,
    length: u32,
    _people: People,
    _cover: Option<Held>,
    _ask: Option<Ask>,
}

impl Part {
    fn new(l: &Listener, others: &Others, go: &Go) -> Self {
        let widget = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
        let (people, everybody) = (People::new(28, 4), users(std::slice::from_ref(l)));
        people.show(&everybody, &|u| others.face(u));
        let who = label(&["heading"]);
        who.set_label(&names(&everybody));
        let state = label(&["caption", "dimmed", "numeric"]);
        state.set_ellipsize(gtk::pango::EllipsizeMode::None);
        let them = gtk::Box::builder().spacing(8).build();
        them.append(&people.widget);
        them.append(&who);
        // Under them with large text, rather than leaving a name no room.
        let top =
            adw::WrapBox::builder().child_spacing(8).justify(adw::JustifyMode::Spread).justify_last_line(true).build();
        top.append(&them);
        top.append(&state);
        widget.append(&top);
        let song = others.song(l);
        let cover = song.map(|s| {
            let (row, held) = song_row(s, go);
            widget.append(&row);
            held
        });
        if let Some(p) = playlist(l) {
            let from = tr!(listening_from, playlist = &p.name);
            widget.append(&link(&from, "seidr-queue-symbolic", Some(Route::Playlist(p.id)), go));
        }
        widget.append(&device(l));
        let sharing = crate::backend::engine().ok().map(|e| e.sharing.clone());
        let ask = sharing.and_then(|s| Ask::new(s.someone(l)?));
        if let Some(ask) = &ask {
            widget.append(&ask.widget);
        }
        let length = song.map_or(0, |s| s.duration);
        Self { widget, state, of: l.clone(), length, _people: people, _cover: cover, _ask: ask }
    }

    fn tick(&self) {
        self.state.set_label(&state(&self.of, self.length, now_ms()));
    }
}

/// "Playing · 3:12 of 7:19", "Playing" when no more is known, or "Paused".
fn state(l: &Listener, length: u32, now: i64) -> String {
    if l.paused {
        return tr!(listening_paused).into();
    }
    match l.position_at(now) {
        Some(at) if length > 0 => {
            let length = i64::from(length);
            tr!(listening_playing_at, position = duration((at / 1000).clamp(0, length)), length = duration(length))
        }
        _ => tr!(listening_playing).into(),
    }
}

fn song_row(s: &Song, go: &Go) -> (gtk::Box, Held) {
    let cover = Cover::new(56);
    cover.set_valign(gtk::Align::Center);
    dim(&cover, s.locked);
    let held = pictures::fill(&cover, s.cover_art.as_slice(), Size::Row);
    let (title, lock) = (label(&[]), padlock());
    title.set_label(&s.title);
    title.set_wrap(true);
    title.set_lines(2);
    lock.set_visible(s.locked);
    let named = gtk::Box::builder().spacing(6).css_classes(["named"]).build();
    named.append(&title);
    named.append(&lock);
    dim(&named, s.locked);
    let words = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
    words.append(&named);
    let only = || s.artists.first().filter(|_| s.artists.len() == 1)?.id.clone();
    let artist = s.artist_id.clone().or_else(only);
    let album = s.album.as_deref().unwrap_or_default();
    for (text, icon, route) in [
        (s.artist_line(), "avatar-default-symbolic", artist.map(Route::Artist)),
        (album, "media-optical-cd-audio-symbolic", s.album_id.clone().map(Route::Album)),
    ] {
        if !text.trim().is_empty() {
            words.append(&link(text, icon, route, go));
        }
    }
    let row = gtk::Box::builder().spacing(12).build();
    row.append(&cover);
    row.append(&words);
    (row, held)
}

/// A line that opens a page, if there's one.
fn link(text: &str, icon: &str, route: Option<Route>, go: &Go) -> gtk::Widget {
    let (words, all) = (label(&[]), gtk::Box::builder().spacing(6).build());
    words.set_label(text);
    all.append(&gtk::Image::from_icon_name(icon));
    all.append(&words);
    let Some(route) = route else {
        all.set_css_classes(&["listening-link", "dimmed"]);
        return all.upcast();
    };
    all.append(&gtk::Image::from_icon_name("go-next-symbolic"));
    let button = gtk::Button::builder()
        .child(&all)
        .halign(gtk::Align::Start)
        .css_classes(["flat", "listening-link", "dimmed"])
        .build();
    let go = go.clone();
    button.connect_clicked(move |_| go(&route));
    button.upcast()
}

/// Their device, or the app. Under it what it plays through, as a speaker's name can be long.
fn device(l: &Listener) -> gtk::Box {
    let ours = l.is_app() && l.device.eq_ignore_ascii_case(CLIENT);
    let name = if ours { "Seiðr" } else { l.device.as_str() };
    let icon = l.device_kind.as_deref().map_or("view-app-grid-symbolic", icon);
    let all = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_top(3)
        .accessible_role(gtk::AccessibleRole::Img)
        .build();
    let line = |arrow: bool, icon: &str, text: &str| {
        let row = gtk::Box::builder().spacing(8).build();
        if arrow {
            row.append(&gtk::Image::builder().icon_name("seidr-through-symbolic").css_classes(["dimmed"]).build());
        }
        let words = label(&[]);
        words.set_label(text);
        row.append(&gtk::Image::from_icon_name(icon));
        row.append(&words);
        all.append(&row);
    };
    line(false, icon, name);
    let mut said = name.to_owned();
    if let Some((icon, out)) = l.output.as_ref().and_then(through) {
        line(true, icon, &out);
        said = tr!(listening_through, device = name, output = out);
    }
    all.update_property(&[gtk::accessible::Property::Label(&said)]);
    all
}

/// One of a kind that's not known is a speaker; without a name either, there's nothing to say.
fn through(o: &Output) -> Option<(&'static str, String)> {
    Some(match o.kind.as_str() {
        HEADPHONES => ("audio-headphones-symbolic", tr!(listening_output_headphones).into()),
        BLUETOOTH => ("bluetooth-symbolic", tr!(listening_output_bluetooth).into()),
        CAR => ("seidr-car-symbolic", tr!(listening_output_car).into()),
        kind => {
            let known = [SPEAKER, SPEAKER_GROUP, TV, PHONE, HEADSET, COMPUTER].contains(&kind);
            let name = o.name.clone().filter(|n| !n.trim().is_empty())?;
            (icon(if known { kind } else { SPEAKER }), name)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // SHR-051, SHR-053.
    #[test]
    fn it_says_how_far_on_they_are_and_what_it_comes_out_of() {
        let l = |paused, position| Listener {
            user: "Sam".into(),
            song_id: "s".into(),
            device: "d".into(),
            device_kind: Some(PHONE.into()),
            output: None,
            playlist_id: None,
            paused,
            position,
            at: 1000,
            with: vec![],
            device_id: None,
            joinable: false,
            reported: None,
        };
        seidr_i18n::in_language("en", || {
            assert_eq!(state(&l(false, Some(190_000)), 439, 3000), "Playing · 3:12 of 7:19");
            assert_eq!(state(&l(false, Some(190_000)), 439, 9_000_000), "Playing · 7:19 of 7:19");
            assert_eq!(state(&l(false, None), 439, 3000), "Playing");
            assert_eq!(state(&l(false, Some(1)), 0, 3000), "Playing");
            assert_eq!(state(&l(true, Some(1)), 439, 3000), "Paused");
            let out =
                |kind: &str, name: Option<&str>| through(&Output { kind: kind.into(), name: name.map(Into::into) });
            assert_eq!(out(CAR, None).map(|o| o.1).as_deref(), Some("Car"));
            assert_eq!(out("fridge", Some("Kitchen")), Some(("audio-speakers-symbolic", "Kitchen".into())));
            assert_eq!(out(TV, Some(" ")), None);
        });
    }
}
