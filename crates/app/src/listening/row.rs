//! Home's row: a card for each person who's listening, or for everybody sharing a queue. The song and its cover, whose ears
//! it's in, and where from, with that playlist's own cover in the corner.

use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::Rc,
};

use adw::prelude::*;
use gtk::{gio, glib, subclass::prelude::*};
use seidr_core::faces::key;
use seidr_engine::listening::{Card, Others};
use seidr_i18n::tr;

use super::{bars::Bars, details, dim, label, line, opens, padlock, people::People, playlist, users, watch};
use crate::{
    browse::{
        Held,
        line::dotted,
        pictures::{self, Size},
    },
    nav, together,
    widgets::{card, cover::Cover, list, shelf},
    wrapped,
};

mod imp {
    use super::*;

    /// One card's worth. It stays the same one while what they play changes, so the keyboard and the row stay put.
    #[derive(Default)]
    pub struct Somebody {
        pub who: RefCell<String>,
        pub now: RefCell<Option<(Card, Rc<Others>)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Somebody {
        const NAME: &'static str = "SeidrSomebody";
        type Type = super::Somebody;
    }

    impl ObjectImpl for Somebody {
        fn signals() -> &'static [glib::subclass::Signal] {
            static ALL: std::sync::OnceLock<Vec<glib::subclass::Signal>> = std::sync::OnceLock::new();
            ALL.get_or_init(|| vec![glib::subclass::Signal::builder("changed").build()])
        }
    }

    #[derive(Default)]
    pub struct ListeningCard {
        pub parts: OnceCell<super::Parts>,
        pub of: RefCell<Option<(super::Somebody, glib::SignalHandlerId)>>,
        pub pictures: RefCell<Vec<Held>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ListeningCard {
        const NAME: &'static str = "SeidrListeningCard";
        type Type = super::ListeningCard;
        type ParentType = gtk::Box;
    }

    impl ObjectImpl for ListeningCard {}
    impl WidgetImpl for ListeningCard {}
    impl BoxImpl for ListeningCard {}
}

glib::wrapper! {
    pub struct Somebody(ObjectSubclass<imp::Somebody>);
}

glib::wrapper! {
    pub struct ListeningCard(ObjectSubclass<imp::ListeningCard>)
        @extends gtk::Box, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

pub struct Parts {
    cover: Cover,
    corner: Cover,
    people: People,
    title: gtk::Label,
    lock: gtk::Image,
    artist: gtk::Label,
    bars: Bars,
    who: gtk::Label,
    from: gtk::Label,
}

impl Somebody {
    fn set(&self, card: Card, others: &Rc<Others>) {
        self.imp().now.replace(Some((card, others.clone())));
        self.emit_by_name::<()>("changed", &[]);
    }

    fn who(&self) -> String {
        self.imp().who.borrow().clone()
    }
}

impl ListeningCard {
    fn new() -> Self {
        let this: Self = glib::Object::builder()
            .property("orientation", gtk::Orientation::Vertical)
            .property("spacing", 6)
            .property("valign", gtk::Align::Start)
            .build();
        this.add_css_class("item-card");
        let (cover, corner, people) = (Cover::new(0), Cover::new(44), People::new(28, 3));
        card::fit_shelf(&this, &cover);
        corner.set_halign(gtk::Align::End);
        corner.set_valign(gtk::Align::End);
        corner.add_css_class("corner");
        people.widget.set_halign(gtk::Align::Start);
        people.widget.set_valign(gtk::Align::Start);
        people.widget.add_css_class("over");
        let picture = gtk::Overlay::builder().child(&cover).build();
        picture.add_overlay(&corner);
        picture.add_overlay(&people.widget);

        // Always four lines, so the row's height doesn't change with what's playing.
        let line = |classes: &[&str]| {
            let line = label(classes);
            line.set_max_width_chars(1);
            line.set_hexpand(true);
            // A screen reader has it from what the card's in, and would say it again.
            line.set_accessible_role(gtk::AccessibleRole::Presentation);
            line
        };
        let (title, lock, artist) = (line(&[]), padlock(), line(&["caption", "dimmed"]));
        let (bars, who, from) = (Bars::new(12), line(&["caption", "dimmed"]), line(&["caption", "dimmed"]));
        let beside = |first: &gtk::Widget, second: &gtk::Widget| {
            let both = gtk::Box::builder().spacing(6).build();
            both.append(first);
            both.append(second);
            both
        };
        let words = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(3).build();
        words.append(&beside(title.upcast_ref(), lock.upcast_ref()));
        words.append(&artist);
        words.append(&beside(bars.upcast_ref(), who.upcast_ref()));
        words.append(&from);
        let clamp = adw::Clamp::builder().child(&words).build();
        // However long the title, no wider than the cover.
        cover.bind_property("size", &clamp, "maximum-size").sync_create().build();
        cover.bind_property("size", &clamp, "tightening-threshold").sync_create().build();
        this.append(&picture);
        this.append(&clamp);
        let parts = Parts { cover, corner, people, title, lock, artist, bars, who, from };
        this.imp().parts.set(parts).ok();

        // Everything about them, the way other cards have their menu.
        let weak = this.downgrade();
        list::on_menu_press(&this, move |_| {
            if let Some((card, of)) = weak.upgrade().and_then(|card| Some((card.clone(), card.of()?))) {
                show_details(&card, &of);
            }
        });
        this
    }

    fn of(&self) -> Option<Somebody> {
        self.imp().of.borrow().as_ref().map(|(of, _)| of.clone())
    }

    fn set(&self, of: Option<&Somebody>, cell: &gtk::ListItem) {
        if let Some((old, handler)) = self.imp().of.take() {
            old.disconnect(handler);
        }
        self.imp().pictures.take();
        let Some(of) = of else { return };
        self.show(of, cell);
        let changed = glib::clone!(
            #[weak(rename_to = card)]
            self,
            #[weak]
            cell,
            #[upgrade_or]
            None,
            move |values: &[glib::Value]| {
                if let Some(Ok(of)) = values.first().map(|v| v.get::<Somebody>()) {
                    card.show(&of, &cell);
                }
                None
            }
        );
        let handler = of.connect_local("changed", false, changed);
        self.imp().of.replace(Some((of.clone(), handler)));
    }

    fn show(&self, of: &Somebody, cell: &gtk::ListItem) {
        let (now, Some(p)) = (of.imp().now.borrow(), self.imp().parts.get()) else { return };
        let Some((card, others)) = &*now else { return };
        let Some(first) = card.all.first() else { return };
        let (song, from) = (others.song(first), playlist(first));
        let (title, artist) = song.map_or(("", ""), |s| (s.title.as_str(), s.artist_line()));
        let locked = song.is_some_and(|s| s.locked);
        let who = line(std::slice::from_ref(first));
        let said = from.as_ref().map(|p| tr!(listening_from, playlist = &p.name)).unwrap_or_default();
        p.people.show(&users(std::slice::from_ref(first)), &|u| others.face(u));
        for (label, text) in [(&p.title, title), (&p.artist, artist), (&p.who, who.as_str()), (&p.from, &said)] {
            label.set_label(text);
        }
        p.lock.set_visible(locked);
        dim(&p.cover, locked);
        dim(&p.title, locked);
        dim(&p.artist, locked);
        p.bars.set_playing(!first.paused);
        let covers = |id: Option<&String>| id.cloned().into_iter().collect::<Vec<_>>();
        let drawn = from.as_ref().and_then(|p| wrapped::cover::id(&p.id));
        let corner = drawn.or_else(|| from.as_ref().and_then(|p| p.cover_art.clone()));
        p.corner.set_visible(from.is_some());
        self.imp().pictures.replace(vec![
            pictures::fill(&p.cover, &covers(song.and_then(|s| s.cover_art.as_ref())), Size::Card),
            pictures::fill(&p.corner, &covers(corner.as_ref()), Size::Row),
        ]);
        cell.set_accessible_label(&who);
        cell.set_accessible_description(&dotted([title, artist, &said]));
    }
}

fn show_details(from: &impl IsA<gtk::Widget>, of: &Somebody) {
    let who = of.who();
    let theirs = move |others: &Others| {
        let card = others.cards().into_iter().find(|c| c.all.first().is_some_and(|l| key(&l.user) == who));
        card.map(|c| c.all).unwrap_or_default()
    };
    details(from, Rc::new(theirs));
}

/// The row, there while anybody's listening. `changed` is told before it comes or goes, and (true) after.
pub fn row(changed: impl Fn(&gtk::Box, bool) + Clone + 'static) -> gtk::Box {
    let store = gio::ListStore::new::<Somebody>();
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, cell| {
        if let Some(cell) = cell.downcast_ref::<gtk::ListItem>() {
            cell.set_selectable(false);
            cell.set_child(Some(&ListeningCard::new()));
        }
    });
    let set = |cell: &glib::Object, on: bool| {
        let Some(cell) = cell.downcast_ref::<gtk::ListItem>() else { return };
        if let Some(card) = cell.child().and_downcast::<ListeningCard>() {
            card.set(cell.item().and_downcast::<Somebody>().filter(|_| on).as_ref(), cell);
        }
    };
    factory.connect_bind(move |_, cell| set(cell, true));
    factory.connect_unbind(move |_, cell| set(cell, false));
    let view = shelf::view(&store, &factory);
    view.connect_activate(|view, position| {
        let Some(of) = view.model().and_then(|m| m.item(position)).and_downcast::<Somebody>() else { return };
        let route = {
            let now = of.imp().now.borrow();
            now.as_ref().and_then(|(card, others)| opens(card.all.first()?, others))
        };
        match route {
            Some(route) => nav::open(view, &route.to_string()),
            None => show_details(view, &of),
        }
    });
    let shelf = shelf::around(tr!(home_listening), &view, &store, None);
    shelf::beside(&shelf, &together::near_button());
    // What asks is the page around it: hidden, this has no say in whether it's looked at.
    let place = gtk::Box::new(gtk::Orientation::Vertical, 0);
    place.append(&shelf);
    // In its place while there's nobody in it, and somebody near.
    let alone = together::alone(tr!(home_listening), &shelf, changed.clone());
    place.append(&alone);
    together::look_while_offline(&place);
    let last = Rc::new(Cell::new(false));
    watch(&place, move |place, others| {
        let there = !others.listeners.is_empty();
        let news = last.replace(there) != there;
        if news {
            changed(place, false);
        }
        refresh(&store, &Rc::new(others.clone()));
        if news {
            changed(place, true);
        }
    });
    place
}

/// Whoever's still there keeps their card.
fn refresh(store: &gio::ListStore, others: &Rc<Others>) {
    let old: Vec<Somebody> = store.iter().flatten().collect();
    let new: Vec<Somebody> = others
        .cards()
        .into_iter()
        .filter_map(|card| {
            let who = key(&card.all.first()?.user);
            let of = old.iter().find(|o| o.who() == who).cloned().unwrap_or_else(|| {
                let of: Somebody = glib::Object::new();
                of.imp().who.replace(who);
                of
            });
            of.set(card, others);
            Some(of)
        })
        .collect();
    let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| a == b).count();
    if old.len() != new.len() || start < old.len() {
        store.splice(start as u32, (old.len() - end - start) as u32, &new[start..new.len() - end]);
    }
}
