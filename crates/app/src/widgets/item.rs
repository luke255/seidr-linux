//! What a row or a card says. Screens make these from what the server sent and keep them up to date: rows follow by
//! themselves, so a changed badge or a new song playing needs no rebuilding.

use std::cell::{Cell, RefCell};

use gtk::{gdk, glib, glib::prelude::*, glib::subclass::prelude::*};
use seidr_core::route::Route;

mod imp {
    use super::*;

    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::Item)]
    pub struct Item {
        /// This place in the list. A playlist can hold a song twice, so never just the song's id.
        #[property(get, construct_only)]
        pub key: RefCell<String>,
        #[property(get, set)]
        pub title: RefCell<String>,
        #[property(get, set)]
        pub subtitle: RefCell<String>,
        #[property(get, set, nullable)]
        pub cover: RefCell<Option<gdk::Paintable>>,
        /// Stands in for the cover.
        #[property(get, set)]
        pub icon: RefCell<String>,
        /// An artist.
        #[property(get, set)]
        pub round: Cell<bool>,
        /// A track number in place of the cover, unless 0.
        #[property(get, set)]
        pub number: Cell<u32>,
        /// At the end of the row: a length, say.
        #[property(get, set)]
        pub trailing: RefCell<String>,
        /// A small icon before the subtitle, such as downloaded, and what it means.
        #[property(get, set)]
        pub badge: RefCell<String>,
        #[property(get, set)]
        pub badge_label: RefCell<String>,
        /// It's the song playing now.
        #[property(get, set)]
        pub playing: Cell<bool>,
        /// Off for a song that can't be played (offline, or not approved for a kid): dimmed, and pressing it does nothing.
        #[property(get, set, default = true)]
        pub available: Cell<bool>,
        /// The page it opens (`album:123`), or nothing if the screen decides.
        #[property(get, set)]
        pub opens: RefCell<String>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Item {
        const NAME: &'static str = "SeidrItem";
        type Type = super::Item;
    }

    #[glib::derived_properties]
    impl ObjectImpl for Item {
        fn constructed(&self) {
            self.parent_constructed();
            self.available.set(true);
            self.icon.replace("audio-x-generic-symbolic".into());
        }
    }
}

glib::wrapper! {
    pub struct Item(ObjectSubclass<imp::Item>);
}

impl Item {
    pub fn new(key: &str, title: &str, subtitle: &str) -> Self {
        let item: Self = glib::Object::builder().property("key", key).build();
        item.set_title(title);
        item.set_subtitle(subtitle);
        item
    }

    /// One that opens a page.
    pub fn opening(route: &Route, title: &str, subtitle: &str) -> Self {
        let name = route.to_string();
        let item = Self::new(&name, title, subtitle);
        item.set_opens(name);
        item
    }
}
