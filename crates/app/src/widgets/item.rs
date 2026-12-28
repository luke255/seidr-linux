//! What a row or a card says. Screens make these from what the server sent and keep them up to date: rows follow by
//! themselves, so a changed badge or a new song playing needs no rebuilding.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gtk::{gdk, glib, glib::prelude::*, glib::subclass::prelude::*};
use seidr_core::route::Route;

/// Finds an item's cover and sets it, now or later.
pub type Picture = Rc<dyn Fn(&Item)>;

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
        /// Which cover it is, to the server.
        #[property(get, set)]
        pub cover_id: RefCell<String>,
        /// Stands in for the cover.
        #[property(get, set)]
        pub icon: RefCell<String>,
        /// The icon is what it has for a picture: a built-in playlist.
        #[property(get, set)]
        pub sign: Cell<bool>,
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
        /// Not approved for a kid: a padlock where the menu would be.
        #[property(get, set)]
        pub locked: Cell<bool>,
        /// It has a handle to be moved by (`Reorder`), and it's being moved.
        #[property(get, set)]
        pub movable: Cell<bool>,
        #[property(get, set)]
        pub lifted: Cell<bool>,
        /// How many folders it's in, in a list that opens them in place.
        #[property(get, set)]
        pub depth: Cell<u32>,
        /// It opens in place, and whether it has.
        #[property(get, set)]
        pub unfolds: Cell<bool>,
        #[property(get, set)]
        pub unfolded: Cell<bool>,
        /// It has no menu, in a list where others do.
        #[property(get, set)]
        pub menuless: Cell<bool>,
        /// Over the first of a list's part, with `ListOptions::headings`.
        #[property(get, set)]
        pub heading: RefCell<String>,
        /// Who else is listening to it, a name on each line: their pictures go before the menu.
        #[property(get, set)]
        pub listeners: RefCell<String>,
        pub picture: RefCell<Option<Picture>>,
        /// The picture on its way, for as long as somebody's looking.
        pub fetching: RefCell<Option<Box<dyn std::any::Any>>>,
        pub on_screen: Cell<u32>,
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

    /// Asked for the cover each time a row or card shows this, and it's let go of when none does: a decoded picture is a
    /// hundred times the size of the rest. Setting `cover` straight away is only for a handful of items.
    pub fn set_picture(&self, picture: &Picture) {
        self.imp().picture.replace(Some(picture.clone()));
    }

    /// Another picture. What shows stays until it's here, if it's `newer`: the same one, changed.
    pub fn change_picture(&self, picture: Option<&Picture>, newer: bool) {
        let imp = self.imp();
        imp.fetching.take();
        if !newer {
            self.set_cover(None::<gdk::Paintable>);
        }
        imp.picture.replace(picture.cloned());
        if let Some(picture) = picture.filter(|_| self.is_shown()) {
            picture(self);
        }
    }

    /// Keeps `fetch` going until another's kept, or nothing shows this.
    pub fn keep_fetching(&self, fetch: impl std::any::Any) {
        self.imp().fetching.replace(Some(Box::new(fetch)));
    }

    pub(super) fn shown(&self) {
        let imp = self.imp();
        imp.on_screen.set(imp.on_screen.get() + 1);
        let picture = imp.picture.borrow().clone();
        if let Some(picture) = picture.filter(|_| imp.on_screen.get() == 1) {
            picture(self);
        }
    }

    pub(super) fn hidden(&self) {
        let imp = self.imp();
        imp.on_screen.set(imp.on_screen.get().saturating_sub(1));
        if imp.on_screen.get() == 0 {
            imp.fetching.take();
        }
        if imp.on_screen.get() == 0 && imp.picture.borrow().is_some() {
            self.set_cover(None::<gdk::Paintable>);
        }
    }

    /// Whether it's worth setting a cover that took a while.
    pub fn is_shown(&self) -> bool {
        self.imp().on_screen.get() > 0
    }
}
