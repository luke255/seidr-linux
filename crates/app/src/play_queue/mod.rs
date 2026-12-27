//! The queue, over Now Playing: what's played, what's on, what was added by hand and what comes after. The list itself is the
//! engine's; this shows it, and moves its rows under a finger until they're let go of.

mod modes;

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
};

use adw::prelude::*;
use gtk::{gdk, gio, glib, graphene};
use seidr_core::{
    connect::text::same_user,
    queue::{self, Queue},
};
use seidr_i18n::tr;

use self::modes::Shuffle;
use crate::{
    backend,
    browse::{
        follow,
        line::{self, Line},
        pictures::Size,
        play, songs,
    },
    clean,
    listening::{People, private},
    reports,
    sheets::Layer,
    together,
    widgets::{
        item::Item,
        list::{self, MenuFor},
        row::Row,
        swipe::{self, Swipe},
    },
    window::Window,
};

/// In the order they show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Earlier,
    Now,
    /// Added by hand.
    Added,
    /// The rest of the album or playlist.
    Rest,
}

impl Part {
    const ALL: [Self; 4] = [Self::Earlier, Self::Now, Self::Added, Self::Rest];

    fn of(queue: &Queue, i: usize) -> Self {
        let at = queue.at().unwrap_or(0);
        match i {
            _ if i < at => Self::Earlier,
            _ if i == at => Self::Now,
            _ if queue.added().contains(&i) => Self::Added,
            _ => Self::Rest,
        }
    }

    fn can_move(self) -> bool {
        matches!(self, Self::Added | Self::Rest)
    }
}

/// How near the top or bottom a dragged row scrolls the list, and how fast at the very edge (pixels a second).
const EDGE: f64 = 64.0;
const FASTEST: f64 = 900.0;

struct Dragging {
    key: String,
    part: Part,
    /// The part's keys when it was picked up.
    order: Vec<String>,
    /// Where the pointer is, in the list.
    y: f64,
    scrolling: Option<gtk::TickCallbackId>,
}

struct Page {
    window: glib::WeakRef<Window>,
    view: gtk::ListView,
    stack: gtk::Stack,
    parts: [gio::ListStore; 4],
    shuffle: OnceCell<Shuffle>,
    repeat: OnceCell<gtk::Button>,
    queue: RefCell<std::sync::Arc<Queue>>,
    dragging: RefCell<Option<Dragging>>,
    /// The rows there are now, by their keys.
    rows: RefCell<HashMap<String, glib::WeakRef<gtk::Box>>>,
    /// What the keyboard's to go to once the list says so.
    wanted: RefCell<Option<String>>,
    started: Cell<bool>,
    /// Whose picture's in each row, and whether any has one.
    by: RefCell<Vec<(glib::WeakRef<gtk::Box>, People)>>,
    names: Cell<bool>,
}

fn edit<T>(f: impl FnOnce(&seidr_engine::queue::Queue) -> T) {
    if let Ok(engine) = backend::engine() {
        f(&engine.queue);
    }
}

/// Once the window has its pages.
pub fn add(window: &Window) {
    if let Some(bar) = window.player_bar() {
        // The queue covers the pages, so a song dragged from one goes on the bar.
        swipe::drop_songs(
            &bar,
            glib::clone!(
                #[weak]
                window,
                move |song| play::queue(&window, song)
            ),
        );
    }
    if backend::engine().is_ok() {
        clean::add(window);
        private::add(window);
        add_visit(window);
    }
}

/// The page alone, wherever the window's queue is now: another device's music has its own.
pub fn add_visit(window: &Window) {
    let Ok(engine) = backend::engine() else { return };
    let page = Page::new(window);
    let weak = Rc::downgrade(&page);
    follow(engine.queue.watch(), move |shown| {
        if let Some(page) = weak.upgrade() {
            page.show(shown.queue);
        }
    })
    .for_good();
    let kept = RefCell::new(Some(page));
    window.connect_destroy(move |_| drop(kept.take()));
}

/// Back to what this device had before it took up another's. There only while there is one, at the end of the queue.
fn earlier() -> gtk::Button {
    let button = gtk::Button::builder()
        .label(tr!(own_earlier))
        .halign(gtk::Align::Center)
        .margin_top(6)
        .margin_bottom(6)
        .css_classes(["pill"])
        .build();
    crate::widgets::let_wrap(&button);
    let Ok(engine) = backend::engine() else { return button };
    let own = engine.own.clone();
    button.connect_clicked(move |_| own.play_earlier());
    let weak = button.downgrade();
    let own = engine.own.clone();
    // Not in somebody else's queue: this device's own is what they go back to.
    let look = move || {
        if let Some(button) = weak.upgrade() {
            let joined = backend::engine().is_ok_and(|e| e.sharing.joined().borrow().is_some());
            button.set_visible(*own.has_earlier().borrow() && !joined);
        }
    };
    let again = look.clone();
    follow(engine.own.has_earlier(), move |_| look()).for_good();
    follow(engine.sharing.joined(), move |_| again()).for_good();
    button
}

impl Page {
    fn new(window: &Window) -> Rc<Self> {
        let parts = Part::ALL.map(|_| gio::ListStore::new::<Item>());
        let all = gio::ListStore::new::<gio::ListStore>();
        parts.iter().for_each(|part| all.append(part));
        let model = gtk::FlattenListModel::new(Some(all));
        let view = gtk::ListView::builder()
            .model(&gtk::NoSelection::new(Some(model)))
            .single_click_activate(true)
            .tab_behavior(gtk::ListTabBehavior::Item)
            .css_classes(["items", "queue"])
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&adw::ClampScrollable::builder().maximum_size(860).child(&view).build())
            .build();
        let empty = adw::StatusPage::builder().icon_name("seidr-queue-symbolic").title(tr!(queue_empty)).build();
        let stack = gtk::Stack::new();
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&scroller, Some("list"));

        let page = Rc::new(Self {
            window: window.downgrade(),
            view: view.clone(),
            stack: stack.clone(),
            parts,
            shuffle: OnceCell::new(),
            repeat: OnceCell::new(),
            queue: RefCell::default(),
            dragging: RefCell::default(),
            rows: RefCell::default(),
            wanted: RefCell::default(),
            started: Cell::default(),
            by: RefCell::default(),
            names: Cell::default(),
        });

        let title = |classes: &[&str]| {
            gtk::Label::builder()
                .label(tr!(queue_title))
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(classes.to_vec())
                .build()
        };
        let header = adw::HeaderBar::builder().title_widget(&title(&["title"])).build();
        // Among all those buttons a phone's width has no room for it, so there it's under them.
        let under = title(&["heading"]);
        under.set_margin_bottom(6);
        window.bind_property("narrow", &under, "visible").sync_create().build();
        window.bind_property("narrow", &header, "show-title").sync_create().invert_boolean().build();
        header.pack_start(
            &gtk::Button::builder()
                .icon_name("go-down-symbolic")
                .tooltip_text(tr!(common_close))
                .action_name("win.back")
                .css_classes(["flat", "circular"])
                .build(),
        );
        let shuffle = Shuffle::new(|| edit(|q| q.set_shuffle(!q.shown().queue.shuffle)), || edit(|q| q.reshuffle()));
        let repeat = modes::repeat(|| edit(|q| q.cycle_repeat()));
        header.pack_end(&window.restore_button());
        header.pack_end(&repeat);
        header.pack_end(&shuffle);
        header.pack_end(&clean::button(window));
        page.shuffle.set(shuffle).ok();
        page.repeat.set(repeat).ok();
        let whole = adw::ToolbarView::new();
        whole.add_top_bar(&header);
        whole.add_top_bar(&under);
        whole.add_bottom_bar(&earlier());
        whole.add_top_bar(&clean::banner(window));
        whole.add_top_bar(&private::banner());

        page.make_rows();
        page.listen();
        window.set_sheet(Layer::Queue, &whole, &view);
        // Messages here, above the button at the bottom. After the sheet's own place for them, as the last one gets them.
        whole.set_content(Some(&window.toasts().over(&stack)));
        window.state().connect_only_adds_notify(glib::clone!(
            #[weak]
            page,
            move |_| {
                page.started.set(false);
                let queue = page.queue.borrow().clone();
                page.show(queue);
            }
        ));
        window.connect_narrow_notify(glib::clone!(
            #[weak]
            page,
            move |_| page.dress_all()
        ));
        view.connect_map(glib::clone!(
            #[weak]
            page,
            move |_| page.to_the_song()
        ));
        page
    }

    // -- its rows

    fn menu(self: &Rc<Self>) -> MenuFor {
        let find = |key: &str| {
            let shown = backend::engine().ok()?.queue.shown();
            Some(queue::song(&shown.queue.entries()[shown.queue.place(key)?]))
        };
        if let Some(window) = self.window.upgrade() {
            songs::answer_menu(&self.view, &window, find);
        }
        let actions = gio::SimpleActionGroup::new();
        let remove = gio::SimpleAction::new("remove", Some(glib::VariantTy::STRING));
        let weak = Rc::downgrade(self);
        remove.connect_activate(move |_, key| {
            if let Some((page, key)) = weak.upgrade().zip(key.and_then(|k| k.str())) {
                page.remove(key);
            }
        });
        actions.add_action(&remove);
        self.view.insert_action_group("queue", Some(&actions));
        let (weak, weak_page) = (self.window.clone(), Rc::downgrade(self));
        Rc::new(move |item| {
            let (window, key) = (weak.upgrade()?, item.key());
            let song = find(&key)?;
            let menu = gio::Menu::new();
            // Nothing but the queue's a visitor's to change here.
            let visited = window.is_visited();
            if !visited {
                menu.append_section(Some(&song.title), &songs::entries(&window, &song, &key));
            }
            if weak_page.upgrade().is_some_and(|page| page.may_remove(&key)) {
                let part = gio::Menu::new();
                let entry = gio::MenuItem::new(Some(tr!(queue_remove)), None);
                entry.set_action_and_target_value(Some("queue.remove"), Some(&key.to_variant()));
                part.append_item(&entry);
                menu.append_section(None, &part);
            }
            if !visited {
                reports::end(&menu, &song.id, &key);
            }
            Some(menu)
        })
    }

    fn make_rows(self: &Rc<Self>) {
        let menu = self.menu();
        let factory = gtk::SignalListItemFactory::new();
        let weak = Rc::downgrade(self);
        factory.connect_setup(move |_, cell| {
            let (Some(cell), Some(page)) = (cell.downcast_ref::<gtk::ListItem>(), weak.upgrade()) else { return };
            cell.set_selectable(false);
            cell.set_child(Some(&page.row(&menu)));
        });
        let weak = Rc::downgrade(self);
        factory.connect_bind(move |_, cell| {
            let (Some(cell), Some(page)) = (cell.downcast_ref::<gtk::ListItem>(), weak.upgrade()) else { return };
            let (Some(place), Some(item)) =
                (cell.child().and_downcast::<gtk::Box>(), cell.item().and_downcast::<Item>())
            else {
                return;
            };
            if let Some(row) = row_in(&place) {
                row.set_item(Some(&item));
                row.name(cell);
            }
            page.rows.borrow_mut().insert(item.key(), place.downgrade());
            page.dress(&item.key(), &place);
        });
        let weak = Rc::downgrade(self);
        factory.connect_unbind(move |_, cell| {
            let place = cell.downcast_ref::<gtk::ListItem>().and_then(|c| c.child()).and_downcast::<gtk::Box>();
            let Some((place, row)) = place.and_then(|p| Some((p.clone(), row_in(&p)?))) else { return };
            if let Some((page, item)) = weak.upgrade().zip(row.item()) {
                let mut rows = page.rows.borrow_mut();
                // It may be in another by now.
                if rows.get(&item.key()).and_then(|r| r.upgrade()).as_ref() == Some(&place) {
                    rows.remove(&item.key());
                }
            }
            row.set_item(None);
        });
        self.view.set_factory(Some(&factory));

        let headings = gtk::SignalListItemFactory::new();
        headings.connect_setup(|_, header| {
            let Some(header) = header.downcast_ref::<gtk::ListHeader>() else { return };
            let words = gtk::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .css_classes(["title-4", "part-heading"])
                .accessible_role(gtk::AccessibleRole::Heading)
                .build();
            let clear = gtk::Button::builder().label(tr!(queue_clear)).valign(gtk::Align::End).build();
            clear.add_css_class("flat");
            clear.connect_clicked(|_| edit(|q| q.clear_added()));
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            line.append(&words);
            line.append(&clear);
            header.set_child(Some(&line));
        });
        headings.connect_bind(|_, header| {
            let Some(header) = header.downcast_ref::<gtk::ListHeader>() else { return };
            let heading = header.item().and_downcast::<Item>().map(|first| first.heading()).unwrap_or_default();
            let Some(words) = header.child().and_then(|c| c.first_child()).and_downcast::<gtk::Label>() else { return };
            words.set_label(&heading);
            if let Some(clear) = words.next_sibling() {
                clear.set_visible(heading == tr!(queue_next_in_queue) && !together::only_adds());
            }
        });
        self.view.set_header_factory(Some(&headings));
    }

    fn row(self: &Rc<Self>, menu: &MenuFor) -> gtk::Box {
        let place = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let row = Row::new(Some(menu.clone()), None, None);
        row.set_hexpand(true);
        let weak = Rc::downgrade(self);
        let does = Rc::new(move |item: &Item| {
            if let Some(page) = weak.upgrade() {
                page.remove(&item.key());
            }
        });
        let weak = Rc::downgrade(self);
        let can = Rc::new(move |item: &Item| weak.upgrade().is_some_and(|page| page.may_remove(&item.key())));
        swipe::add(&row, Swipe { icon: "user-trash-symbolic", class: "error", both: true, can, does: does.clone() });
        let remove = gtk::Button::builder()
            .icon_name("list-remove-symbolic")
            .tooltip_text(tr!(queue_remove))
            .valign(gtk::Align::Center)
            // The Delete key does it, and the menu.
            .focusable(false)
            .css_classes(["flat", "circular", "remove"])
            .build();
        remove.connect_clicked(glib::clone!(
            #[weak]
            row,
            move |_| {
                if let Some(item) = row.item() {
                    does(&item);
                }
            }
        ));
        // Whoever added it, in a queue that's shared.
        let by = People::new(24, 1);
        by.widget.set_accessible_role(gtk::AccessibleRole::Img);
        by.widget.set_size_request(24, -1);
        by.widget.set_margin_end(6);
        let handle =
            gtk::Image::builder().icon_name("list-drag-handle-symbolic").css_classes(["handle", "dimmed"]).build();
        handle.set_cursor_from_name(Some("grab"));
        place.append(&row);
        place.append(&by.widget);
        place.append(&remove);
        place.append(&handle);
        let mut all = self.by.borrow_mut();
        all.retain(|(place, _)| place.upgrade().is_some());
        all.push((place.downgrade(), by));
        place
    }

    /// What's playing stays, and a kid in somebody else's queue may only take out what's theirs and still to come.
    fn may_remove(&self, key: &str) -> bool {
        let part = self.part_of(key);
        if !together::only_adds() {
            return part != Some(Part::Now);
        }
        let me =
            backend::engine().ok().and_then(|e| Some(e.in_use().borrow().account.as_ref()?.login.username.clone()));
        let queue = self.queue.borrow();
        let by = queue.place(key).and_then(|i| queue.entries()[i].by.as_deref());
        part == Some(Part::Added) && by.zip(me.as_deref()).is_some_and(|(by, me)| same_user(by, me))
    }

    fn say_by(&self, key: &str, place: &gtk::Box) {
        let by = {
            let queue = self.queue.borrow();
            queue.place(key).and_then(|i| queue.entries()[i].by.clone())
        };
        let all = self.by.borrow();
        let Some((_, people)) = all.iter().find(|(p, _)| p.upgrade().as_ref() == Some(place)) else { return };
        // Where any has one they all have its room, so lengths line up.
        people.widget.set_visible(self.names.get());
        people.show(by.as_slice(), &together::face);
        let who = by.unwrap_or_default();
        people.widget.set_tooltip_text(Some(&who));
        people.widget.update_property(&[gtk::accessible::Property::Label(&who)]);
        people.widget.update_state(&[gtk::accessible::State::Hidden(who.is_empty())]);
    }

    /// What there is to a row depends on its part.
    fn dress(&self, key: &str, place: &gtk::Box) {
        let part = self.part_of(key).unwrap_or(Part::Earlier);
        let lifted = self.dragging.borrow().as_ref().is_some_and(|d| d.key == key);
        for (class, on) in [("earlier", part == Part::Earlier), ("lifted", lifted)] {
            if on { place.add_css_class(class) } else { place.remove_css_class(class) }
        }
        self.say_by(key, place);
        if let Some(handle) = place.last_child() {
            let moves = part.can_move() && !together::only_adds();
            let goes = self.may_remove(key);
            // Their room stays, so lengths line up. A narrow window has none to spare: there's the menu, and swiping.
            handle.set_opacity(if moves { 1.0 } else { 0.0 });
            handle.set_can_target(moves);
            handle.set_tooltip_text(moves.then_some(tr!(common_drag_to_reorder)));
            handle.update_state(&[gtk::accessible::State::Hidden(!moves)]);
            if let Some(remove) = handle.prev_sibling() {
                remove.set_visible(!self.window.upgrade().is_some_and(|w| w.narrow()));
                remove.set_can_target(goes);
                remove.update_state(&[gtk::accessible::State::Hidden(!goes)]);
                if goes { remove.remove_css_class("never") } else { remove.add_css_class("never") }
            }
        }
    }

    fn dress_all(&self) {
        for (key, place) in self.rows.borrow().iter() {
            if let Some(place) = place.upgrade() {
                self.dress(key, &place);
            }
        }
    }

    fn part_of(&self, key: &str) -> Option<Part> {
        let queue = self.queue.borrow();
        queue.place(key).map(|i| Part::of(&queue, i))
    }

    fn store(&self, part: Part) -> &gio::ListStore {
        &self.parts[part as usize]
    }

    // -- the list

    fn show(self: &Rc<Self>, queue: std::sync::Arc<Queue>) {
        if self.started.replace(true) && std::sync::Arc::ptr_eq(&self.queue.borrow(), &queue) {
            return;
        }
        let drives = !together::only_adds();
        if let Some(shuffle) = self.shuffle.get() {
            shuffle.set_on(queue.shuffle);
            shuffle.set_visible(drives);
        }
        if let Some(repeat) = self.repeat.get() {
            modes::show_repeat(repeat, queue.repeat);
            repeat.set_visible(drives);
        }
        // It'd be moved from under the finger. The end of the drag looks again.
        if self.dragging.borrow().is_some() {
            return;
        }
        let focused = self.focused();
        let before = focused.as_ref().and_then(|key| Some((self.part_of(key)?, self.row_number(key)?)));
        self.queue.replace(queue.clone());
        self.names.set(queue.entries().iter().any(|e| e.by.is_some()));
        self.stack.set_visible_child_name(if queue.is_empty() { "empty" } else { "list" });
        let from = queue.context().and_then(|e| e.ctx_name.as_deref()).filter(|name| !name.is_empty());
        let mut lines: [Vec<Line>; 4] = Default::default();
        let mut seen = HashSet::new();
        let visited = self.window.upgrade().is_some_and(|w| w.is_visited());
        for (i, entry) in queue.entries().iter().enumerate() {
            // Another device's may have one in it twice.
            if !seen.insert(entry.key.as_str()) {
                continue;
            }
            let part = Part::of(&queue, i);
            let heading = match part {
                Part::Earlier => tr!(queue_earlier).to_owned(),
                Part::Now => tr!(queue_now_playing).to_owned(),
                Part::Added => tr!(queue_next_in_queue).to_owned(),
                Part::Rest => tr!(queue_next_from, name = from.unwrap_or(tr!(queue_fallback_context))),
            };
            // A visitor's menu only has Remove, which isn't for this one.
            let menuless = visited && part == Part::Now;
            lines[part as usize].push(Line {
                heading,
                menuless,
                ..line::song(entry.key.clone(), &queue::song(entry), false)
            });
        }
        for (part, lines) in Part::ALL.into_iter().zip(&lines) {
            let store = self.store(part);
            line::refresh(store, lines, Size::Row);
            for item in store.iter::<Item>().flatten() {
                if item.playing() != (part == Part::Now) {
                    item.set_playing(part == Part::Now);
                }
            }
        }
        self.dress_all();
        // The keyboard stays with what had it, unless that's gone or gone past.
        let wanted = self.wanted.take().or_else(|| {
            let (key, (part, number)) = focused.zip(before)?;
            let now = self.part_of(&key);
            if now == Some(part) {
                return None;
            }
            // Taken out: to the one that's come up in its place.
            let up = now.is_none().then(|| self.key_at(number.min(self.count().saturating_sub(1)))).flatten();
            up.or_else(|| queue.current().map(|e| e.key.clone()))
        });
        if let Some(number) = wanted.and_then(|key| self.row_number(&key)) {
            self.view.scroll_to(number, gtk::ListScrollFlags::FOCUS, None);
        }
    }

    fn count(&self) -> u32 {
        self.parts.iter().map(|p| p.n_items()).sum()
    }

    fn key_at(&self, number: u32) -> Option<String> {
        self.view.model()?.item(number).and_downcast::<Item>().map(|item| item.key())
    }

    /// Where it is in the list, all parts together.
    fn row_number(&self, key: &str) -> Option<u32> {
        let mut before = 0;
        for part in &self.parts {
            if let Some(i) = part.iter::<Item>().flatten().position(|item| item.key() == key) {
                return Some(before + i as u32);
            }
            before += part.n_items();
        }
        None
    }

    /// The last one played, with what's on just under it, and the keyboard on that. The list has to have its rows first,
    /// and then to have moved.
    fn to_the_song(self: &Rc<Self>) {
        let (weak, frames) = (Rc::downgrade(self), Cell::new(0));
        self.view.add_tick_callback(move |view, _| {
            let Some(page) = weak.upgrade() else { return glib::ControlFlow::Break };
            let at = page.queue.borrow().current().and_then(|e| page.row_number(&e.key));
            let Some(at) = at else { return glib::ControlFlow::Break };
            frames.set(frames.get() + 1);
            match frames.get() {
                1 => {
                    // Coming up from below puts it at the top.
                    view.scroll_to(page.count().saturating_sub(1), gtk::ListScrollFlags::NONE, None);
                    return glib::ControlFlow::Continue;
                }
                2 => {
                    view.scroll_to(at.saturating_sub(1), gtk::ListScrollFlags::NONE, None);
                    return glib::ControlFlow::Continue;
                }
                3 => return glib::ControlFlow::Continue,
                _ => {}
            }
            view.scroll_to(at, gtk::ListScrollFlags::FOCUS, None);
            glib::ControlFlow::Break
        });
    }

    fn remove(&self, key: &str) {
        edit(|q| q.remove(key));
    }

    // -- the keyboard and the pointer

    /// The key of the row with the keyboard.
    fn focused(&self) -> Option<String> {
        let focus = self.view.root()?.focus()?;
        if !focus.is_ancestor(&self.view) {
            return None;
        }
        let mut within = Some(focus);
        while let Some(widget) = within {
            if list::on_a_row(&widget) {
                return Some(row_in(widget.first_child()?.downcast_ref()?)?.item()?.key());
            }
            within = widget.parent();
        }
        None
    }

    fn listen(self: &Rc<Self>) {
        self.view.connect_activate(|view, i| {
            let item = view.model().and_then(|m| m.item(i)).and_downcast::<Item>();
            if let Some(item) = item.filter(|item| !item.playing()) {
                edit(|q| q.play_at(&item.key()));
            }
        });
        list::space_plays(&self.view, list::on_a_row);
        list::menu_keys(&self.view);

        let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, held| {
            let Some((page, at)) = weak.upgrade().and_then(|p| Some((p.clone(), p.focused()?))) else {
                return glib::Propagation::Proceed;
            };
            let held = held.difference(gdk::ModifierType::LOCK_MASK);
            match key {
                gdk::Key::Delete | gdk::Key::KP_Delete if held.is_empty() => page.remove(&at),
                gdk::Key::Up | gdk::Key::KP_Up if held == gdk::ModifierType::ALT_MASK => page.step(&at, -1),
                gdk::Key::Down | gdk::Key::KP_Down if held == gdk::ModifierType::ALT_MASK => page.step(&at, 1),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        self.view.add_controller(keys);

        let drag = gtk::GestureDrag::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let weak = Rc::downgrade(self);
        drag.connect_drag_begin(move |drag, x, y| {
            if weak.upgrade().is_some_and(|page| page.lift(x, y)) {
                drag.set_state(gtk::EventSequenceState::Claimed);
            } else {
                drag.set_state(gtk::EventSequenceState::Denied);
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_update(move |drag, _, dy| {
            if let Some((page, (_, y))) = weak.upgrade().zip(drag.start_point()) {
                page.carry(y + dy);
            }
        });
        let weak = Rc::downgrade(self);
        let end = move |drop: bool| {
            if let Some(page) = weak.upgrade() {
                page.let_go(drop);
            }
        };
        let cancel = end.clone();
        drag.connect_drag_end(move |_, _, _| end(true));
        drag.connect_cancel(move |_, _| cancel(false));
        self.view.add_controller(drag);
    }

    /// One place up or down, among its own.
    fn step(&self, key: &str, by: isize) {
        let Some(part) = self.part_of(key).filter(|p| p.can_move()) else { return };
        if together::only_adds() {
            return;
        }
        let order = keys(self.store(part));
        let to = order.iter().position(|k| k == key).and_then(|i| order.get(i.checked_add_signed(by)?));
        if let Some(to) = to {
            self.wanted.replace(Some(key.to_owned()));
            edit(|q| q.shift(key, Some(to)));
        }
    }

    /// Picks up the row whose handle is there.
    fn lift(&self, x: f64, y: f64) -> bool {
        let Some(on) = self.view.pick(x, y, gtk::PickFlags::DEFAULT).filter(|w| w.has_css_class("handle")) else {
            return false;
        };
        let key = on.parent().and_downcast::<gtk::Box>().and_then(|p| row_in(&p)?.item()).map(|item| item.key());
        let Some((key, part)) = key.and_then(|key| Some((key.clone(), self.part_of(&key)?))) else { return false };
        let order = keys(self.store(part));
        self.dragging.replace(Some(Dragging { key: key.clone(), part, order, y, scrolling: None }));
        self.redress(&key);
        true
    }

    fn redress(&self, key: &str) {
        let place = self.rows.borrow().get(key).and_then(|p| p.upgrade());
        if let Some(place) = place {
            self.dress(key, &place);
        }
    }

    fn carry(self: &Rc<Self>, y: f64) {
        if let Some(dragging) = &mut *self.dragging.borrow_mut() {
            dragging.y = y;
        } else {
            return;
        }
        self.settle();
        let near = y < EDGE || y > f64::from(self.view.height()) - EDGE;
        let scrolls = self.dragging.borrow().as_ref().is_some_and(|d| d.scrolling.is_some());
        if near && !scrolls {
            let (weak, before) = (Rc::downgrade(self), Cell::new(None));
            let id = self.view.add_tick_callback(move |view, clock| {
                let Some(page) = weak.upgrade() else { return glib::ControlFlow::Break };
                let now = clock.frame_time();
                let since = before.replace(Some(now)).map_or(0.0, |b: i64| (now - b) as f64 / 1e6);
                let Some(y) = page.dragging.borrow().as_ref().map(|d| d.y) else { return glib::ControlFlow::Break };
                let height = f64::from(view.height());
                let over = if y < EDGE { y - EDGE } else { (y - height + EDGE).max(0.0) };
                if let Some(down) = view.vadjustment().filter(|_| over != 0.0) {
                    down.set_value(down.value() + (over / EDGE).clamp(-1.0, 1.0) * FASTEST * since);
                    page.settle();
                }
                glib::ControlFlow::Continue
            });
            if let Some(dragging) = &mut *self.dragging.borrow_mut() {
                dragging.scrolling = Some(id);
            }
        }
    }

    /// Puts the row that's held where the pointer is, if that's among its own.
    fn settle(&self) {
        let Some((key, part, y)) = self.dragging.borrow().as_ref().map(|d| (d.key.clone(), d.part, d.y)) else {
            return;
        };
        let over = self.rows.borrow().iter().find_map(|(k, place)| {
            let place = place.upgrade().filter(|p| p.is_mapped())?;
            let top = f64::from(place.compute_point(&self.view, &graphene::Point::zero())?.y());
            (y >= top && y < top + f64::from(place.height())).then(|| (k.clone(), top, f64::from(place.height())))
        });
        let Some((over, top, height)) = over.filter(|(k, ..)| *k != key) else { return };
        let store = self.store(part);
        let order = keys(store);
        let place = |k: &str| order.iter().position(|o| o == k);
        let (Some(from), Some(to)) = (place(&key), place(&over)) else { return };
        // Past its middle, or a tall one would swap back and forth.
        if (to > from && y < top + height / 2.0) || (to < from && y > top + height / 2.0) {
            return;
        }
        let Some(item) = store.item(from as u32) else { return };
        store.remove(from as u32);
        store.insert(to as u32, &item);
    }

    fn let_go(self: &Rc<Self>, drop_it: bool) {
        let Some(dragging) = self.dragging.take() else { return };
        if let Some(scrolling) = dragging.scrolling {
            scrolling.remove();
        }
        self.redress(&dragging.key);
        let now = keys(self.store(dragging.part)).iter().position(|k| *k == dragging.key);
        let to = now.and_then(|i| dragging.order.get(i)).filter(|to| **to != dragging.key);
        if let Some(to) = to.filter(|_| drop_it) {
            edit(|q| q.shift(&dragging.key, Some(to)));
        }
        // What came meanwhile, or as it was if that didn't work.
        self.started.set(false);
        edit(|q| self.show(q.shown().queue));
    }
}

fn row_in(place: &gtk::Box) -> Option<Row> {
    place.first_child().and_downcast()
}

fn keys(store: &gio::ListStore) -> Vec<String> {
    store.iter::<Item>().flatten().map(|item| item.key()).collect()
}
