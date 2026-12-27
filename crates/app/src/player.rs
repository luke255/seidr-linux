//! What's playing, from the engine's queue to the window: its `playing()`, and the actions the player bar, the media keys
//! and the shortcuts run.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use gtk::{gdk, gio, glib, prelude::*};
use seidr_engine::queue::Shown;

use crate::{
    backend,
    browse::{Held, follow, go, pictures},
    state::Playing,
    together,
    window::Window,
};

/// How often the bar moves.
const STEP: Duration = Duration::from_millis(250);
/// A drag along the bar asks for a new place at every step; the player's only sent where it rests.
const REST: Duration = Duration::from_millis(120);

struct Bar {
    window: glib::WeakRef<Window>,
    /// The current place in the queue: the same song can come twice in a row.
    key: RefCell<String>,
    cover: RefCell<(Option<String>, Option<Held>)>,
    moving: RefCell<Option<glib::SourceId>>,
    /// On its way to the player.
    seek: RefCell<Option<Held>>,
    /// The bar's been put somewhere, and the player isn't there yet.
    sought: Cell<bool>,
}

impl Drop for Bar {
    fn drop(&mut self) {
        if let Some(moving) = self.moving.take() {
            moving.remove();
        }
    }
}

/// For as long as the engine runs.
pub fn attend(window: &Window) {
    let Ok(engine) = backend::engine() else { return };
    let bar = Rc::new(Bar {
        window: window.downgrade(),
        key: RefCell::default(),
        cover: RefCell::default(),
        moving: RefCell::default(),
        seek: RefCell::default(),
        sought: Cell::default(),
    });
    window.connect_suspended_notify(glib::clone!(
        #[weak]
        bar,
        move |_| bar.keep_moving()
    ));
    add_actions(window, &bar);
    // It stops when the app does.
    follow(engine.queue.watch(), move |shown| bar.show(&shown)).for_good();
}

fn add_actions(window: &Window, bar: &Rc<Bar>) {
    let simple = |name: &'static str, f: fn(&seidr_engine::queue::Queue)| {
        gio::ActionEntry::builder(name)
            .activate(move |_: &Window, _, _| {
                if let Ok(engine) = backend::engine() {
                    f(&engine.queue);
                }
            })
            .build()
    };
    let bar = Rc::downgrade(bar);
    let seek = gio::ActionEntry::builder("seek")
        .parameter_type(Some(glib::VariantTy::DOUBLE))
        .activate(move |_: &Window, _, to| {
            if let Some((to, bar)) = to.and_then(|t| t.get::<f64>()).zip(bar.upgrade()) {
                bar.put(to);
            }
        })
        .build();
    window.add_action_entries([
        simple("play-pause", |q| q.play_pause()),
        simple("next", |q| q.next()),
        simple("previous", |q| q.previous()),
        seek,
    ]);
    for name in ["play-pause", "next", "previous", "seek"] {
        if let Some(action) = window.own_action(name) {
            window.state().playing().bind_property("queued", &action, "enabled").sync_create().build();
        }
    }
}

impl Bar {
    fn playing(&self) -> Option<Playing> {
        Some(self.window.upgrade()?.state().playing())
    }

    fn show(self: &Rc<Self>, shown: &Shown) {
        let Some(playing) = self.playing() else { return };
        if let Some(entry) = shown.queue.current() {
            if *self.key.borrow() != entry.key {
                self.key.replace(entry.key.clone());
                self.seek.take();
                self.sought.set(false);
                playing.set_position(0.0);
                playing.set_title(entry.title.as_str());
                playing.set_artist(entry.artist.as_str());
                playing.set_song(entry.song_id.as_str());
                self.show_cover(&playing, entry.cover_art.clone());
            }
            playing.set_duration(shown.length.unwrap_or(0.0));
        } else {
            self.key.take();
            playing.set_song("");
        }
        playing.set_playing(shown.playing);
        playing.set_queued(!shown.queue.is_empty());
        self.tick();
        self.keep_moving();
    }

    /// The last one stays until this one's in.
    fn show_cover(&self, playing: &Playing, id: Option<String>) {
        if self.cover.borrow().0 == id && id.is_some() {
            return;
        }
        let Some(cover) = &id else {
            playing.set_cover(None::<gdk::Paintable>);
            self.cover.replace((None, None));
            return;
        };
        let weak = playing.downgrade();
        let held = pictures::get(cover, pictures::Size::Row, move |texture| {
            if let Some(playing) = weak.upgrade() {
                playing.set_cover(texture);
            }
        });
        self.cover.replace((id, Some(held)));
    }

    fn put(self: &Rc<Self>, to: f64) {
        let Some(playing) = self.playing() else { return };
        if together::only_adds() {
            // It says so, and the song stays where it is.
            if let Ok(engine) = backend::engine() {
                engine.queue.seek(to);
            }
            return;
        }
        playing.set_position(to);
        let weak = Rc::downgrade(self);
        self.seek.replace(Some(go(async move {
            glib::timeout_future(REST).await;
            if let (Some(bar), Ok(engine)) = (weak.upgrade(), backend::engine()) {
                engine.queue.seek(to);
                bar.sought.set(true);
                bar.seek.take();
            }
        })));
    }

    fn tick(&self) {
        if self.seek.borrow().is_some() {
            return;
        }
        let (Some(playing), Ok(engine)) = (self.playing(), backend::engine()) else { return };
        let Some(spot) = engine.queue.spot().filter(|s| s.key == *self.key.borrow()) else { return };
        // The player's told of a seek, and gets there in a moment.
        if self.sought.replace(false) && (spot.at - playing.position()).abs() > 1.0 {
            return;
        }
        #[cfg(feature = "demo")]
        let spot = seidr_engine::sound::Spot { at: crate::demo::position(spot.at, playing.duration()), ..spot };
        playing.set_position(spot.at);
    }

    /// Only while it plays and somebody can see it.
    fn keep_moving(self: &Rc<Self>) {
        let seen = self.window.upgrade().is_some_and(|w| w.is_mapped() && !w.is_suspended());
        let wanted = seen && self.playing().is_some_and(|p| p.playing());
        if !wanted {
            if let Some(moving) = self.moving.take() {
                moving.remove();
            }
        } else if self.moving.borrow().is_none() {
            let weak = Rc::downgrade(self);
            let moving = glib::timeout_add_local(STEP, move || {
                if let Some(bar) = weak.upgrade() {
                    bar.tick();
                }
                glib::ControlFlow::Continue
            });
            self.moving.replace(Some(moving));
        }
    }
}
