//! What the window shows that isn't any one page's: who's using it, whether the server's within reach, and what's playing.
//! The jobs that find these things out set them here; widgets bind to them and never ask anybody else.

use std::cell::{Cell, RefCell};

use gtk::{gdk, glib, glib::prelude::*, glib::subclass::prelude::*};
use seidr_core::palette::Choice;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    GrownUp,
    Kid,
    Guest,
}

impl Kind {
    /// Goes by the kids' rules: a kid, or the guest.
    pub fn is_limited(self) -> bool {
        self != Self::GrownUp
    }
}

/// Whoever's using the app.
#[derive(Clone, Debug, glib::Boxed)]
#[boxed_type(name = "SeidrAccount", nullable)]
pub struct Account {
    /// The server and the username: a different one means a different person.
    pub id: String,
    /// The server's spelling, or the username.
    pub name: String,
    /// Without its scheme.
    pub server: Option<String>,
    pub kind: Kind,
    pub picture: Option<gdk::Paintable>,
    /// Behind the initial that stands in for one.
    pub colour: Choice,
}

mod imp {
    use super::*;

    #[derive(glib::Properties)]
    #[properties(wrapper_type = super::State)]
    pub struct State {
        /// Nobody, before signing in.
        #[property(get, set, nullable)]
        pub account: RefCell<Option<Account>>,
        /// Taken to be so until something fails.
        #[property(get, set)]
        pub online: Cell<bool>,
        /// Settings → Advanced settings: shows more to change, and changes nothing.
        #[property(get, set)]
        pub advanced: Cell<bool>,
        /// Library's Downloaded filter, which holds in a folder too.
        #[property(get, set)]
        pub only_downloaded: Cell<bool>,
        /// Settings → Keep the screen on, in Now Playing.
        #[property(get, set)]
        pub keep_awake: Cell<bool>,
        /// The keyring isn't working, so a login had to be kept without encryption.
        #[property(get, set)]
        pub unprotected: Cell<bool>,
        /// What other devices call this one, while they can play here or sign it in. None while they can't.
        #[property(get, set, nullable)]
        pub welcomes_as: RefCell<Option<String>>,
        /// In somebody else's queue, and there only to add to it, as a kid is.
        #[property(get, set)]
        pub in_anothers: Cell<bool>,
        #[property(get, set)]
        pub only_adds: Cell<bool>,
        #[property(get)]
        pub playing: super::Playing,
    }

    impl Default for State {
        fn default() -> Self {
            Self {
                account: RefCell::default(),
                online: Cell::new(true),
                advanced: Cell::default(),
                only_downloaded: Cell::default(),
                keep_awake: Cell::default(),
                unprotected: Cell::default(),
                welcomes_as: RefCell::default(),
                in_anothers: Cell::default(),
                only_adds: Cell::default(),
                playing: glib::Object::new(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for State {
        const NAME: &'static str = "SeidrState";
        type Type = super::State;
    }

    #[glib::derived_properties]
    impl ObjectImpl for State {}
}

mod imp_playing {
    use super::*;

    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::Playing)]
    pub struct Playing {
        /// Whether there's anything in the queue. The player bar shows only then.
        #[property(get, set)]
        pub queued: Cell<bool>,
        #[property(get, set)]
        pub playing: Cell<bool>,
        /// The song's id: lists mark it.
        #[property(get, set)]
        pub song: RefCell<String>,
        #[property(get, set)]
        pub title: RefCell<String>,
        #[property(get, set)]
        pub artist: RefCell<String>,
        #[property(get, set, nullable)]
        pub cover: RefCell<Option<gdk::Paintable>>,
        /// Seconds.
        #[property(get, set)]
        pub position: Cell<f64>,
        #[property(get, set)]
        pub duration: Cell<f64>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Playing {
        const NAME: &'static str = "SeidrPlaying";
        type Type = super::Playing;
    }

    #[glib::derived_properties]
    impl ObjectImpl for Playing {}
}

glib::wrapper! {
    pub struct State(ObjectSubclass<imp::State>);
}

glib::wrapper! {
    /// The current song, for the player bar. Buttons don't look here: they're on when their action is (`win.next`).
    pub struct Playing(ObjectSubclass<imp_playing::Playing>);
}

impl Default for State {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl State {
    /// Whose account it is, `None` when nobody's.
    pub fn kind(&self) -> Option<Kind> {
        self.account().map(|a| a.kind)
    }
}
