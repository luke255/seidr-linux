//! A smart playlist's rules: a page of their own, on which nothing's sent until Save.

mod rule;
pub mod words;

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::{
    route::Route,
    server::Error,
    smart::{Criteria, Field, Group, Node, Object, Problem, RANDOM, Rule, SortKey},
};
use seidr_engine::editor::{Rules, Saved};
use seidr_i18n::{compare_names, tr};
use words::Names;

use crate::{backend, browse::Going, edit, page::Page, toasts::Edit, widgets::fit, window::Window};

/// Where a rule or a group is: its place in the root, then in that group, and so on.
type Path = Vec<usize>;

struct Editor {
    /// None for a new one.
    playlist: Option<String>,
    route: Route,
    page: glib::WeakRef<Page>,
    window: glib::WeakRef<Window>,
    name: adw::EntryRow,
    /// Everything but the name, there if the rules can be read.
    all: gtk::Box,
    unreadable: gtk::Label,
    rules: gtk::Box,
    /// What shows each node, for the keyboard to go to.
    shown: RefCell<Vec<(Path, gtk::Widget)>>,
    order: gtk::ListBox,
    limit: adw::EntryRow,
    /// Whether the limit is a number of songs or a share of them.
    limits: adw::ToggleGroup,
    save: gtk::Button,
    /// Takes Back's place while there's something to lose.
    cancel: gtk::Button,
    /// As the server had them, and what's made of them here. None if they can't be read.
    seen: RefCell<Option<Rules>>,
    now: RefCell<Option<Criteria>>,
    names: RefCell<Names>,
    saving: Cell<bool>,
    /// The fields are being filled in, not typed in.
    telling: Cell<bool>,
    going: Going,
}

fn heading(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .css_classes(["heading"])
        .accessible_role(gtk::AccessibleRole::Heading)
        .build()
}

fn boxed() -> gtk::ListBox {
    gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build()
}

/// The page to change `playlist`'s rules on.
pub fn rules(window: &Window, playlist: &str) -> Page {
    let (page, this) = make(window, Some(playlist), "");
    let ask = this.clone();
    // The page holds `this`, which holds none of the page.
    page.loader().on_retry(move || load(&ask));
    load(&this);
    page
}

/// The page that makes a new one called `name`, on its first rule already.
pub fn new(window: &Window, name: &str) -> Page {
    let (page, this) = make(window, None, name);
    this.know_names();
    this.take(None, Some(Criteria::starter()));
    page.loader().ready();
    let first = Cell::new(true);
    page.connect_shown(move |_| {
        if first.replace(false) {
            this.edit_rule(vec![0], false);
        }
    });
    page
}

fn make(window: &Window, playlist: Option<&str>, name: &str) -> (Page, Rc<Editor>) {
    let title = if playlist.is_some() { tr!(smart_edit_rules) } else { tr!(smart_new_title) };
    let page = Page::new(window, title);
    let this = Rc::new(Editor {
        playlist: playlist.map(str::to_owned),
        route: match playlist {
            Some(id) => Route::SmartRules(id.to_owned()),
            None => Route::NewSmart(name.to_owned()),
        },
        page: page.downgrade(),
        window: window.downgrade(),
        name: adw::EntryRow::builder().title(tr!(menu_playlist_name)).text(name).build(),
        all: gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build(),
        unreadable: gtk::Label::builder()
            .label(tr!(smart_unreadable))
            .wrap(true)
            .xalign(0.0)
            .css_classes(["dimmed"])
            .visible(false)
            .build(),
        rules: gtk::Box::builder().orientation(gtk::Orientation::Vertical).build(),
        shown: RefCell::default(),
        order: boxed(),
        limit: adw::EntryRow::builder()
            .title(tr!(smart_limit))
            .input_purpose(gtk::InputPurpose::Digits)
            .max_length(6)
            .build(),
        limits: adw::ToggleGroup::builder().can_shrink(true).homogeneous(true).build(),
        save: fit::button(
            if playlist.is_some() { tr!(playlist_save) } else { tr!(library_create) },
            "object-select-symbolic",
        ),
        cancel: fit::button(tr!(common_cancel), "window-close-symbolic"),
        seen: RefCell::default(),
        now: RefCell::default(),
        names: RefCell::default(),
        saving: Cell::default(),
        telling: Cell::default(),
        going: Going::default(),
    });
    this.save.add_css_class("suggested-action");
    this.save.set_sensitive(false);
    this.cancel.set_visible(false);
    this.build(&page);
    (page, this)
}

fn load(this: &Rc<Editor>) {
    let (Ok(engine), Some(page), Some(id)) = (backend::engine(), this.page.upgrade(), this.playlist.clone()) else {
        return;
    };
    page.loader().loading();
    let editor = engine.editor.clone();
    let asked = engine.spawn(async move { editor.rules(&id).await });
    let weak = Rc::downgrade(this);
    this.going.load(async move {
        let got = asked.await;
        let Some((this, page)) = weak.upgrade().and_then(|this| this.page.upgrade().map(|page| (this, page))) else {
            return;
        };
        match got {
            Ok(rules) => {
                this.know_names();
                this.show(rules);
                page.loader().ready();
            }
            Err(Error::NativeRefused(400)) => {
                page.loader().empty("dialog-warning-symbolic", tr!(smart_not_smart), "", None);
            }
            Err(Error::NotNavidrome) => {
                page.loader().empty("dialog-warning-symbolic", tr!(smart_not_navidrome), "", None);
            }
            Err(why) => page.loader().failed(&why),
        }
    });
}

impl Editor {
    fn build(self: &Rc<Self>, page: &Page) {
        let name = boxed();
        name.append(&self.name);
        self.all.append(&heading(tr!(smart_songs_that_match)));
        self.all.append(&self.rules);
        let order = heading(tr!(smart_sort_header));
        order.set_margin_top(12);
        self.all.append(&order);
        self.order.update_property(&[gtk::accessible::Property::Label(tr!(smart_sort_header))]);
        self.all.append(&self.order);
        let adds = gio::Menu::new();
        let sorts = Field::ALL.iter().filter(|f| f.sortable()).map(|f| f.key()).chain([RANDOM]);
        for name in sorts {
            adds.append(Some(&words::sort(name)), Some(&format!("rules.sort::{name}")));
        }
        self.all.append(&button_like(tr!(smart_add_sort), &gtk::MenuButton::builder().menu_model(&adds).build()));
        let limit = heading(tr!(smart_limit_header));
        limit.set_margin_top(12);
        self.all.append(&limit);
        for (name, label) in [("songs", tr!(smart_limit)), ("percent", tr!(smart_limit_percent))] {
            self.limits.add(adw::Toggle::builder().name(name).label(label).tooltip(label).build());
        }
        self.limits.update_property(&[gtk::accessible::Property::Label(tr!(smart_limit_header))]);
        self.all.append(&self.limits);
        let most = boxed();
        // Its title moves up once there's something in it.
        let none = gtk::Label::builder()
            .label(tr!(smart_limit_none))
            .justify(gtk::Justification::Right)
            .css_classes(["dimmed"])
            .build();
        if let Some(window) = self.window.upgrade() {
            window.bind_property("cramped", &none, "wrap").sync_create().build();
        }
        self.limit.add_suffix(&none);
        self.limit.connect_changed(move |row| none.set_visible(row.text().is_empty()));
        most.append(&self.limit);
        self.all.append(&most);

        let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18).build();
        body.append(&name);
        body.append(&self.unreadable);
        body.append(&self.all);
        let clamp = adw::Clamp::builder().maximum_size(720).tightening_threshold(600).child(&body).build();
        clamp.add_css_class("form");
        page.set_body(&clamp);
        page.add_start(&self.cancel);
        page.add_button(&self.save);
        page.set_main(&self.name);

        let on = |f: fn(&Rc<Self>)| {
            let weak = Rc::downgrade(self);
            move || {
                if let Some(this) = weak.upgrade() {
                    f(&this);
                }
            }
        };
        let save = on(Self::save);
        self.save.connect_clicked(move |_| save());
        let typed = on(|this| this.look());
        self.name.connect_changed(move |_| typed());
        let weak = Rc::downgrade(self);
        self.limit.connect_changed(move |row| {
            if let Some(this) = weak.upgrade() {
                this.typed_limit(row);
            }
        });
        let weak = Rc::downgrade(self);
        self.limits.connect_active_name_notify(move |_| {
            if let Some(this) = weak.upgrade() {
                this.show_limits();
                // A number of one isn't a number of the other.
                if !this.telling.get() {
                    this.limit.set_text("");
                }
            }
        });
        page.on_leave(on(Self::leave));
        let cancel = on(Self::leave);
        self.cancel.connect_clicked(move |_| cancel());

        let actions = gio::SimpleActionGroup::new();
        let does = |name: &str, f: fn(&Rc<Self>, &str)| {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, what| {
                if let Some((this, what)) = weak.upgrade().zip(what.and_then(|what| what.str())) {
                    f(&this, what);
                }
            });
            actions.add_action(&action);
        };
        does("add-rule", |this, at| this.add(path_of(at), false));
        does("add-group", |this, at| this.add(path_of(at), true));
        does("sort", |this, name| {
            this.sort(|keys| keys.push(SortKey { field: name.to_owned(), descending: false }));
        });
        page.insert_action_group("rules", Some(&actions));

        let weak = Rc::downgrade(self);
        let does = gtk::CallbackAction::new(move |_, _| {
            if let Some(this) = weak.upgrade().filter(|this| this.save.is_sensitive()) {
                this.save();
            }
            glib::Propagation::Stop
        });
        let keys = gtk::ShortcutController::new();
        keys.add_shortcut(gtk::Shortcut::new(gtk::ShortcutTrigger::parse_string("<Control>s"), Some(does)));
        page.add_controller(keys);
    }

    /// Every playlist there is but this one, for rules that name one.
    fn know_names(&self) {
        let Ok(engine) = backend::engine() else { return };
        let mut names = engine.library.every_name();
        names.retain(|(id, _)| Some(id) != self.playlist.as_ref());
        names.sort_by(|a, b| compare_names(&a.1, &b.1));
        self.names.replace(names);
    }

    /// What the server has, in place of whatever's here.
    fn show(self: &Rc<Self>, rules: Rules) {
        self.telling.set(true);
        self.name.set_text(&rules.name);
        self.telling.set(false);
        let read = Criteria::parse(&rules.rules);
        self.take(Some(rules), read);
    }

    fn take(self: &Rc<Self>, seen: Option<Rules>, now: Option<Criteria>) {
        self.seen.replace(seen);
        self.telling.set(true);
        let percent = now.as_ref().and_then(Criteria::percent);
        let limit = now.as_ref().and_then(|c| c.limit.or(percent)).map(|n| n.to_string()).unwrap_or_default();
        self.limits.set_active_name(Some(if percent.is_some() { "percent" } else { "songs" }));
        self.show_limits();
        self.limit.set_text(&limit);
        self.telling.set(false);
        self.all.set_visible(now.is_some());
        self.unreadable.set_visible(now.is_none());
        self.now.replace(now);
        self.draw(None);
        self.draw_order();
        self.look();
    }

    // -- what's been changed

    /// What would be sent. The same as came, for rules that can't be read.
    fn written(&self) -> Object {
        let as_came = || self.seen.borrow().as_ref().map(|s| s.rules.clone()).unwrap_or_default();
        self.now.borrow().as_ref().map_or_else(as_came, Criteria::write)
    }

    fn is_changed(&self) -> bool {
        self.seen.borrow().as_ref().is_none_or(|s| s.name != self.name.text().trim() || s.rules != self.written())
    }

    /// Whether there's something to save, and so to lose.
    fn look(&self) {
        if self.telling.get() {
            return;
        }
        let changed = self.is_changed();
        self.save.set_sensitive(changed && !self.saving.get());
        if let Some(page) = self.page.upgrade() {
            page.hold(changed);
            self.cancel.set_visible(changed);
        }
    }

    fn change(self: &Rc<Self>, focus: Option<Path>, f: impl FnOnce(&mut Criteria)) {
        if self.saving.get() {
            return;
        }
        if let Some(now) = &mut *self.now.borrow_mut() {
            f(now);
        }
        self.draw(focus);
        self.look();
    }

    fn sort(self: &Rc<Self>, f: impl FnOnce(&mut Vec<SortKey>)) {
        if self.saving.get() {
            return;
        }
        if let Some(now) = &mut *self.now.borrow_mut() {
            let mut keys = now.sort_keys();
            f(&mut keys);
            now.set_sort(&keys);
        }
        self.draw_order();
        self.look();
    }

    fn is_percent(&self) -> bool {
        self.limits.active_name().as_deref() == Some("percent")
    }

    fn show_limits(&self) {
        let percent = self.is_percent();
        self.limit.set_title(if percent { tr!(smart_limit_percent) } else { tr!(smart_limit) });
        self.limit.set_max_length(if percent { 3 } else { 6 });
    }

    fn typed_limit(&self, row: &adw::EntryRow) {
        if self.telling.get() {
            return;
        }
        let text = row.text();
        let digits: String = text.chars().filter(char::is_ascii_digit).collect();
        if digits != text {
            // Which comes back here.
            let row = row.clone();
            glib::idle_add_local_once(move || {
                let at = row.position();
                row.set_text(&digits);
                row.set_position(at.min(digits.len() as i32));
            });
            return;
        }
        if let Some(now) = &mut *self.now.borrow_mut() {
            let n = digits.parse().ok();
            if self.is_percent() { now.set_percent(n) } else { now.set_limit(n) }
        }
        self.look();
    }

    // -- the rules

    /// Draws them all again, with the keyboard on the one at `focus`.
    fn draw(self: &Rc<Self>, focus: Option<Path>) {
        while let Some(child) = self.rules.first_child() {
            self.rules.remove(&child);
        }
        self.shown.take();
        if let Some(now) = &*self.now.borrow() {
            self.rules.append(&self.group(&now.root, &[]));
        }
        let Some(mut path) = focus else { return };
        // The one that was there, or what's before it now, or what it was in.
        let shown = self.shown.borrow();
        let widget = loop {
            if let Some((_, widget)) = shown.iter().find(|(p, _)| *p == path) {
                break widget.clone();
            }
            match path.last_mut() {
                Some(last) if *last > 0 => *last -= 1,
                Some(_) => _ = path.pop(),
                None => return,
            }
        };
        // A dialog that's closing gives the keyboard back first.
        glib::idle_add_local_once(move || {
            if !widget.grab_focus() {
                widget.child_focus(gtk::DirectionType::TabForward);
            }
        });
    }

    fn group(self: &Rc<Self>, group: &Group, path: &[usize]) -> gtk::Widget {
        let whole = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
        let shade = if path.len().is_multiple_of(2) { "even" } else { "odd" };
        whole.set_css_classes(&["rule-group", shade]);
        whole.append(&self.group_top(group, path));
        let mut run: Option<gtk::ListBox> = None;
        for (i, node) in group.items.iter().enumerate() {
            let path = [path, &[i]].concat();
            let Node::Group(inner) = node else {
                let list = run.get_or_insert_with(|| {
                    let list = boxed();
                    whole.append(&list);
                    list
                });
                let row = self.rule_row(node, &path);
                list.append(&row);
                self.shown.borrow_mut().push((path, row.upcast()));
                continue;
            };
            run = None;
            whole.append(&self.group(inner, &path));
        }
        if path.is_empty() {
            let foot = adw::WrapBox::builder().child_spacing(12).line_spacing(6).build();
            for (label, action) in [(tr!(smart_add_rule), "rules.add-rule"), (tr!(smart_add_group), "rules.add-group")]
            {
                let words = adw::ButtonContent::builder().icon_name("list-add-symbolic").label(label);
                let button = gtk::Button::builder().child(&words.can_shrink(true).build()).build();
                button.set_action_target_value(Some(&"".to_variant()));
                button.set_action_name(Some(action));
                foot.append(&button);
            }
            whole.append(&foot);
        }
        self.shown.borrow_mut().push((path.to_vec(), whole.clone().upcast()));
        whole.upcast()
    }

    /// All or any, and a nested one's own buttons.
    fn group_top(self: &Rc<Self>, group: &Group, path: &[usize]) -> gtk::Box {
        let top = gtk::Box::builder().spacing(6).build();
        let which = adw::ToggleGroup::builder().can_shrink(true).homogeneous(true).hexpand(true).build();
        for (name, label) in [("all", tr!(smart_match_all)), ("any", tr!(smart_match_any))] {
            which.add(adw::Toggle::builder().name(name).label(label).tooltip(label).build());
        }
        which.update_property(&[gtk::accessible::Property::Label(tr!(smart_songs_that_match))]);
        which.set_active_name(Some(if group.any { "any" } else { "all" }));
        let (weak, at) = (Rc::downgrade(self), path.to_vec());
        which.connect_active_name_notify(move |which| {
            let any = which.active_name().as_deref() == Some("any");
            if let Some(this) = weak.upgrade() {
                // Nothing else looks different, so nothing's drawn again.
                if let Some(now) = &mut *this.now.borrow_mut() {
                    now.root.match_any(&at, any);
                }
                this.look();
            }
        });
        top.append(&which);
        if !path.is_empty() {
            let menu = gio::Menu::new();
            for (label, action) in [(tr!(smart_add_rule), "add-rule"), (tr!(smart_add_group), "add-group")] {
                menu.append(Some(label), Some(&format!("rules.{action}::{}", name_of(path))));
            }
            let add = gtk::MenuButton::builder()
                .icon_name("list-add-symbolic")
                .tooltip_text(tr!(smart_add_to_group))
                .menu_model(&menu)
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            top.append(&add);
            top.append(&self.remover(tr!(smart_remove_group), path));
        }
        top
    }

    fn remover(self: &Rc<Self>, words: &str, path: &[usize]) -> gtk::Button {
        let button = remove_button(words);
        let (weak, path) = (Rc::downgrade(self), path.to_vec());
        button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                let at = path.clone();
                this.change(Some(path.clone()), move |now| now.root.remove(&at));
            }
        });
        button
    }

    fn rule_row(self: &Rc<Self>, node: &Node, path: &[usize]) -> adw::ActionRow {
        let said = if let Node::Rule(r) = node { words::rule(r, &self.names.borrow()) } else { None };
        let row = adw::ActionRow::builder().use_markup(false).build();
        match said {
            Some((field, rest)) => {
                row.set_title(field);
                row.set_subtitle(&rest);
                row.set_subtitle_lines(2);
                row.set_activatable(true);
                let (weak, path) = (Rc::downgrade(self), path.to_vec());
                row.connect_activated(move |_| {
                    if let Some(this) = weak.upgrade() {
                        this.edit_rule(path.clone(), false);
                    }
                });
            }
            None => {
                row.set_title(&words::raw(node));
                row.set_title_lines(3);
                row.set_subtitle(tr!(smart_kept));
                row.add_prefix(&gtk::Image::from_icon_name("system-lock-screen-symbolic"));
            }
        }
        row.add_suffix(&self.remover(tr!(smart_remove_rule), path));
        row
    }

    fn ask_rule(self: &Rc<Self>, rule: Rule, wrong: bool, then: impl Fn(&Rc<Self>, Rule) + 'static) {
        let Some(window) = self.window.upgrade() else { return };
        let (weak, names) = (Rc::downgrade(self), self.names.borrow().clone());
        rule::edit(&window, rule, names, wrong, move |rule| {
            if let Some(this) = weak.upgrade() {
                then(&this, rule);
            }
        });
    }

    fn edit_rule(self: &Rc<Self>, path: Path, wrong: bool) {
        let rule = path.split_last().and_then(|(last, parent)| {
            let now = self.now.borrow();
            match now.as_ref()?.root.group(parent)?.items.get(*last)? {
                Node::Rule(r) => Some(r.clone()),
                _ => None,
            }
        });
        let Some(rule) = rule.filter(|_| !self.saving.get()) else { return };
        self.ask_rule(rule, wrong, move |this, rule| {
            let at = path.clone();
            this.change(Some(path.clone()), move |now| now.root.replace(&at, Node::Rule(rule)));
        });
    }

    /// Another rule at the end of the group there, in a group of its own if it's to be one. Cancelling adds nothing.
    fn add(self: &Rc<Self>, to: Path, group: bool) {
        self.ask_rule(Rule::starter(), false, move |this, rule| {
            let (to, mut at) = (to.clone(), to.clone());
            let Some((any, next)) =
                this.now.borrow().as_ref().and_then(|c| c.root.group(&to)).map(|g| (g.any, g.items.len()))
            else {
                return;
            };
            at.push(next);
            let rule = Node::Rule(rule);
            // The other way round from what it's in: one like it would say nothing new.
            let node = if group { Node::Group(Group { any: !any, items: vec![rule] }) } else { rule };
            this.change(Some(at), move |now| now.root.append(&to, node));
        });
    }

    // -- the order

    fn draw_order(self: &Rc<Self>) {
        self.order.remove_all();
        let keys = self.now.borrow().as_ref().map(Criteria::sort_keys).unwrap_or_default();
        if keys.is_empty() {
            self.order.append(&adw::ActionRow::builder().title(tr!(smart_sort_default)).build());
        }
        for (i, key) in keys.iter().enumerate() {
            let row = adw::ActionRow::builder().use_markup(false).title(words::sort(&key.field)).build();
            let does = |button: &gtk::Button, f: fn(&mut Vec<SortKey>, usize)| {
                let weak = Rc::downgrade(self);
                button.connect_clicked(move |_| {
                    if let Some(this) = weak.upgrade() {
                        this.sort(|keys| f(keys, i));
                        this.focus_order(i);
                    }
                });
            };
            if !key.field.eq_ignore_ascii_case(RANDOM) {
                let (icon, says) = if key.descending {
                    ("view-sort-descending-symbolic", tr!(smart_descending))
                } else {
                    ("view-sort-ascending-symbolic", tr!(smart_ascending))
                };
                row.set_subtitle(says);
                let flip = remove_button(says);
                flip.set_icon_name(icon);
                does(&flip, |keys, i| {
                    if let Some(key) = keys.get_mut(i) {
                        key.descending = !key.descending;
                    }
                });
                row.add_suffix(&flip);
            }
            let remove = remove_button(tr!(smart_remove_sort));
            does(&remove, |keys, i| {
                if i < keys.len() {
                    keys.remove(i);
                }
            });
            row.add_suffix(&remove);
            self.order.append(&row);
        }
    }

    /// The keyboard back on the row whose button was pressed, or the one before.
    fn focus_order(&self, i: usize) {
        let row = (0..=i).rev().find_map(|i| self.order.row_at_index(i as i32));
        if let Some(row) = row {
            row.child_focus(gtk::DirectionType::TabForward);
        }
    }

    // -- saving

    fn say(&self, message: &str) {
        if let Some(window) = self.window.upgrade() {
            window.toasts().say(message);
        }
    }

    fn save(self: &Rc<Self>) {
        if self.saving.get() {
            return;
        }
        if self.name.text().trim().is_empty() {
            self.say(tr!(smart_problem_name));
            self.name.grab_focus();
            return;
        }
        let before = self.seen.borrow().as_ref().and_then(|s| Criteria::parse(&s.rules));
        let problem = self.now.borrow().as_ref().and_then(|now| now.problem(before.as_ref()));
        match problem {
            None => self.send(self.seen.borrow().clone()),
            Some(Problem::EmptyGroup) => self.say(tr!(smart_problem_empty_group)),
            Some(Problem::BadLimit) => {
                self.say(tr!(smart_problem_limit));
                self.limit.grab_focus();
            }
            Some(Problem::BadPercent) => {
                self.say(tr!(smart_problem_percent));
                self.limit.grab_focus();
            }
            Some(Problem::Senseless(path)) => self.edit_rule(path, true),
        }
    }

    fn set_saving(&self, on: bool) {
        self.saving.set(on);
        self.name.set_sensitive(!on);
        self.all.set_sensitive(!on);
        self.look();
    }

    /// Its page goes: there's nothing on it to lose any more.
    fn done(&self) {
        if let Some(page) = self.page.upgrade() {
            page.hold(false);
        }
        if let Some(window) = self.window.upgrade() {
            window.close_page(&self.route);
        }
    }

    /// `seen`: what they have to be still, for these to go over them.
    fn send(self: &Rc<Self>, seen: Option<Rules>) {
        let Some(window) = self.window.upgrade() else { return };
        self.set_saving(true);
        let (weak, rules, name) = (Rc::downgrade(self), self.written(), self.name.text().trim().to_owned());
        let Some((id, seen)) = self.playlist.clone().zip(seen) else {
            let called = name.clone();
            return edit::run(
                &window,
                move |editor| async move { editor.create_smart(&name, rules).await },
                move |window, made| {
                    let page = weak.upgrade();
                    match made {
                        Ok(id) => {
                            page.iter().for_each(|this| this.done());
                            window.toasts().say(&tr!(smart_created, playlist = called));
                            window.open(&Route::Playlist(id));
                        }
                        Err(why) => {
                            page.iter().for_each(|this| this.set_saving(false));
                            window.toasts().say(&edit::why_rules(&why).unwrap_or(tr!(library_create_failed).into()));
                        }
                    }
                },
            );
        };
        let rename = (seen.name != name).then_some(name);
        let (playlist, had) = (id.clone(), seen.rules.clone());
        edit::run(
            &window,
            move |editor| async move { editor.save_rules(&playlist, had, rules, rename).await },
            move |window, saved| match saved {
                Ok(Saved::Done(now)) => {
                    weak.upgrade().iter().for_each(|this| this.done());
                    say_saved(window, id, seen, now);
                }
                Ok(Saved::Conflict(theirs)) => {
                    if let Some(this) = weak.upgrade() {
                        this.set_saving(false);
                        this.conflict(window, theirs);
                    }
                }
                Err(why) => {
                    weak.upgrade().iter().for_each(|this| this.set_saving(false));
                    let why = edit::why_rules(&why).unwrap_or_else(|| edit::why(&why));
                    window.toasts().edited(&Edit::Failed(why), "", None);
                }
            },
        );
    }

    /// Somebody changed them since. Neither theirs nor these go without being asked about (docs/DECISIONS.md #17).
    fn conflict(self: &Rc<Self>, window: &Window, theirs: Rules) {
        let dialog = adw::AlertDialog::builder()
            .heading(tr!(smart_conflict_title))
            .body(tr!(smart_conflict_body))
            .default_response("keep")
            .close_response("keep")
            .build();
        dialog.add_responses(&[
            ("keep", tr!(smart_keep_editing)),
            ("theirs", tr!(smart_load_theirs)),
            ("mine", tr!(smart_overwrite)),
        ]);
        dialog.set_response_appearance("theirs", adw::ResponseAppearance::Destructive);
        dialog.set_response_appearance("mine", adw::ResponseAppearance::Destructive);
        let weak = Rc::downgrade(self);
        dialog.connect_response(None, move |_, answer| {
            let Some(this) = weak.upgrade() else { return };
            match answer {
                "theirs" => this.show(theirs.clone()),
                // Changed once more since, it asks again.
                "mine" => this.send(Some(theirs.clone())),
                _ => {}
            }
        });
        dialog.present(Some(window));
    }

    /// Back, Escape or closing the window, with something changed.
    fn leave(self: &Rc<Self>) {
        let Some(window) = self.window.upgrade() else { return };
        let dialog = adw::AlertDialog::builder().heading(tr!(smart_discard_title)).build();
        dialog.add_responses(&[("keep", tr!(smart_keep_editing)), ("discard", tr!(smart_discard))]);
        let weak: Weak<Self> = Rc::downgrade(self);
        window.ask_to_leave(&dialog, move || {
            if let Some(this) = weak.upgrade() {
                this.done();
            }
        });
    }
}

/// How many songs they find now, and Undo, which puts back what was `before`.
fn say_saved(window: &Window, id: String, before: Rules, now: Rules) {
    let Ok(engine) = backend::engine() else { return };
    let (library, playlist) = (engine.library.clone(), id.clone());
    let asked = engine.spawn(async move { library.playlist(&playlist).await });
    let window = window.downgrade();
    glib::spawn_future_local(async move {
        let songs = asked.await.ok().filter(|p| !p.kept).map(|p| p.song_count);
        let Some(window) = window.upgrade() else { return };
        let said = songs.map_or(tr!(smart_saved_plain).to_owned(), |count| tr!(smart_saved, count));
        let weak = window.downgrade();
        window.toasts().say_with_undo(&said, move || {
            let Some(window) = weak.upgrade() else { return };
            let (id, before, now) = (id.clone(), before.clone(), now.clone());
            let name = (before.name != now.name).then_some(before.name);
            edit::run(
                &window,
                move |editor| async move { editor.save_rules(&id, now.rules, before.rules, name).await },
                |window, saved| window.toasts().edited(&edit::said_rules(saved), tr!(smart_restored), None),
            );
        });
    });
}

fn remove_button(words: &str) -> gtk::Button {
    gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .tooltip_text(words)
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build()
}

fn button_like(words: &str, button: &gtk::MenuButton) -> gtk::MenuButton {
    let content = adw::ButtonContent::builder().icon_name("list-add-symbolic").label(words).can_shrink(true).build();
    button.set_child(Some(&content));
    button.set_halign(gtk::Align::Start);
    button.clone()
}

/// A path as an action's target has it: "0.2".
fn name_of(path: &[usize]) -> String {
    path.iter().map(usize::to_string).collect::<Vec<_>>().join(".")
}

fn path_of(name: &str) -> Path {
    name.split('.').filter_map(|i| i.parse().ok()).collect()
}
