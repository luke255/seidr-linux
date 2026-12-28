//! The window: a side bar (or tabs at the bottom, narrow), a tab's pages, the player bar, and what covers them all.
//! Anything a screen needs from it is a method here or a `win.` action.

use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::Rc,
};

use adw::{prelude::*, subclass::prelude::*};
use gtk::{gio, glib};
use seidr_core::{
    palette::Choice,
    route::{Route, Tab},
};
use seidr_i18n::tr;

use crate::{
    about,
    accounts::{self, Start},
    clean, config, connect, edit, nav, now_playing,
    page::Page,
    play_queue,
    player_bar::PlayerBar,
    preferences, screens,
    sheets::{Layer, Sheets},
    shortcuts,
    state::{Kind, State},
    tab_pane::TabPane,
    toasts::Toasts,
    together, visualiser, whats_new,
    widgets::{avatar, list, offline},
    wrapped,
};

/// Under this wide, a phone's layout: tabs at the bottom, one page at a time. In `sp`, so large text counts as less room.
const NARROW: f64 = 600.0;
/// Under this, not even that has room for a title among a header's buttons: a phone's width with large text.
const CRAMPED: f64 = 300.0;
/// From this wide, a page opens beside its tab's first one: 720 for the two, and the side bar.
const TWO_PANES: f64 = 920.0;

/// The `win.` actions for anybody: the picker, a lock's code and the rest of the way in have these. **Every other one is taken
/// off the window until somebody's in**, whoever adds it and whenever: keys, menus and other programs find nothing to press.
const FOR_ANYBODY: [&str; 5] = ["back", "full-screen", "shortcuts", "whats-new", "about"];

/// And these while another device plays here: its music's to be played and put in order, and nothing else is.
const FOR_VISITORS: [&str; 7] = ["play-pause", "next", "previous", "seek", "queue", "together", "visualiser"];

type OnceIn = Box<dyn FnOnce(&Window)>;

mod imp {
    use super::*;

    pub struct Shell {
        pub sheets: Sheets,
        pub tabs: adw::ViewStack,
        pub panes: [Rc<TabPane>; 3],
        pub bar: PlayerBar,
    }

    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::Window)]
    pub struct Window {
        #[property(get)]
        pub state: State,
        /// Whether it's laid out for a phone's width.
        #[property(get, set)]
        pub narrow: Cell<bool>,
        /// And whether there's little room even for that.
        #[property(get, set)]
        pub cramped: Cell<bool>,
        pub toasts: Toasts,
        /// A page on the way in (`start`), the app (`shell`), or another device's music (`visit`). One of them at a time,
        /// and nothing behind it.
        pub outer: gtk::Stack,
        pub start: adw::Bin,
        pub once_in: RefCell<Option<OnceIn>>,
        pub start_back: RefCell<Option<Rc<dyn Fn() -> bool>>>,
        pub shell: OnceCell<Shell>,
        /// Now Playing and the queue by themselves. Made the first time, then kept.
        pub visit: OnceCell<Sheets>,
        /// What gets the keyboard there.
        pub visit_main: OnceCell<gtk::Button>,
        /// The actions that aren't for anybody, while nobody's in.
        pub away: RefCell<Vec<gio::SimpleAction>>,
        /// The tab that was already on before the press being handled.
        pub settled: Cell<Option<Tab>>,
        pub who: RefCell<Option<String>>,
        pub ends: RefCell<Vec<adw::Bin>>,
        /// What a page was asked to let go for: closing the window, or quitting.
        pub leaving: RefCell<Option<Box<dyn Fn()>>>,
        pub gallery: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Window {
        const NAME: &'static str = "SeidrWindow";
        type Type = super::Window;
        type ParentType = adw::ApplicationWindow;
    }

    #[glib::derived_properties]
    impl ObjectImpl for Window {
        fn constructed(&self) {
            self.parent_constructed();
            let window = self.obj();
            // What's out of sight doesn't say how wide what's shown must be.
            self.outer.set_hhomogeneous(false);
            self.outer.add_named(&self.toasts.over(&self.start), Some("start"));
            window.set_content(Some(&self.outer));
            window.guard_actions();
            window.add_actions();
            window.listen();
            window.tell_widths();
            // A page with something to lose asks first, as it does before going back.
            window.connect_close_request(|window| {
                let weak = window.downgrade();
                let close = move || {
                    if let Some(window) = weak.upgrade() {
                        window.close();
                    }
                };
                if window.asks_first(close) { glib::Propagation::Stop } else { glib::Propagation::Proceed }
            });
            self.state.connect_account_notify(glib::clone!(
                #[weak]
                window,
                move |_| window.account_changed()
            ));
        }
    }
    impl WidgetImpl for Window {}
    impl WindowImpl for Window {}
    impl ApplicationWindowImpl for Window {}
    impl AdwApplicationWindowImpl for Window {}
}

glib::wrapper! {
    pub struct Window(ObjectSubclass<imp::Window>)
        @extends adw::ApplicationWindow, gtk::ApplicationWindow, gtk::Window, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Native, gtk::Root, gtk::ShortcutManager,
            gio::ActionGroup, gio::ActionMap;
}

impl Window {
    pub fn new(app: &adw::Application) -> Self {
        let window: Self = glib::Object::builder()
            .property("application", app)
            .property("title", config::NAME)
            .property("icon-name", config::APP_ID)
            .property("default-width", 1200)
            .property("default-height", 780)
            .property("width-request", 360)
            .property("height-request", 294)
            .build();
        if config::DEVEL {
            window.add_css_class("devel");
        }
        window
    }

    pub fn toasts(&self) -> &Toasts {
        &self.imp().toasts
    }

    /// The end of the player bar, for Love, the queue, Play on and the volume.
    pub fn bar_end(&self) -> Option<gtk::Box> {
        self.imp().shell.get().map(|shell| shell.bar.end().clone())
    }

    pub fn player_bar(&self) -> Option<gtk::Revealer> {
        self.imp().shell.get().map(|shell| shell.bar.widget().clone())
    }

    /// Made-up music, for looking at.
    pub fn is_gallery(&self) -> bool {
        self.imp().gallery.get()
    }

    #[cfg(feature = "gallery")]
    pub fn be_the_gallery(&self) {
        self.imp().gallery.set(true);
    }

    // -- what's on screen

    pub fn tab(&self) -> Tab {
        let shell = self.imp().shell.get();
        shell.and_then(|s| s.tabs.visible_child_name()).and_then(|name| Tab::parse(&name)).unwrap_or(Tab::Home)
    }

    fn pane(&self, tab: Tab) -> Option<&Rc<TabPane>> {
        self.imp().shell.get().map(|shell| &shell.panes[tab as usize])
    }

    /// Changes tab, keeping every tab's place. The one already on goes back to its first page.
    pub fn select(&self, tab: Tab) {
        let Some(shell) = self.imp().shell.get() else { return };
        if self.tab() == tab {
            shell.panes[tab as usize].close();
        } else {
            shell.tabs.set_visible_child_name(tab.name());
        }
    }

    /// Opens a page on top of the tab that's on, closing what covers it. From inside a page, use `nav::open`.
    pub fn open(&self, route: &Route) {
        let Some(shell) = self.imp().shell.get() else { return };
        shell.sheets.close_all();
        if let Some(pane) = self.pane(self.tab()) {
            pane.push(route);
        }
    }

    /// Its page goes, in any tab: what it showed isn't there any more.
    pub fn close_page(&self, route: &Route) {
        if let Some(shell) = self.imp().shell.get() {
            shell.panes.iter().for_each(|pane| pane.remove(route));
        }
    }

    /// The same in a given tab: from a notification, say, which may open the window too. Then it's once somebody's in.
    pub fn open_in(&self, tab: Tab, route: &Route) {
        let Some(shell) = self.imp().shell.get().filter(|_| self.is_open()) else {
            let route = route.clone();
            return self.once_in(move |window| window.open_in(tab, &route));
        };
        shell.tabs.set_visible_child_name(tab.name());
        self.open(route);
        // The keyboard too, once a dialog that sent them here has put it back where it was.
        glib::idle_add_local_once(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move || {
                if window.visible_dialog().is_none()
                    && let Some(page) = window.pane(tab).and_then(|pane| pane.top())
                {
                    page.child_focus(gtk::DirectionType::TabForward);
                }
            }
        ));
    }

    /// Library's first page, on one of its parts, from the top with nothing filtered (See all on Home).
    pub fn open_library(&self, part: &str) {
        let Some(shell) = self.imp().shell.get() else { return };
        shell.sheets.close_all();
        shell.tabs.set_visible_child_name(Tab::Library.name());
        if let Some(pane) = self.pane(Tab::Library) {
            pane.close();
            if let Some(first) = pane.first() {
                first.ask("show", Some(&part.to_variant()));
            }
        }
    }

    /// Over everything: Now Playing, the queue, a story, art. `main` gets the keyboard.
    pub fn set_sheet(&self, layer: Layer, view: &impl IsA<gtk::Widget>, main: &impl IsA<gtk::Widget>) {
        if let Some(sheets) = self.sheets() {
            sheets.set(layer, &self.imp().toasts.over(view), main);
        }
    }

    /// The app's, or a visit's while there is one.
    fn sheets(&self) -> Option<&Sheets> {
        if self.is_visited() { self.imp().visit.get() } else { self.imp().shell.get().map(|shell| &shell.sheets) }
    }

    pub fn open_sheet(&self, layer: Layer) {
        if let Some(sheets) = self.sheets() {
            sheets.open(layer);
        }
    }

    pub fn is_sheet_open(&self, layer: Layer) -> bool {
        self.sheets().is_some_and(|sheets| sheets.is_open(layer))
    }

    pub fn top_sheet(&self) -> Option<Layer> {
        self.sheets().and_then(Sheets::top)
    }

    /// One's been opened or closed.
    pub fn connect_sheets_changed(&self, f: impl Fn() + 'static) {
        if let Some(sheets) = self.sheets() {
            sheets.connect_changed(move |_| f());
        }
    }

    pub fn close_sheet(&self, layer: Layer) {
        if let Some(sheets) = self.sheets() {
            sheets.close(layer);
        }
    }

    /// In the app and in a visit, whichever it was opened in: whoever's music it was may have gone already.
    pub fn close_visualiser(&self) {
        let shells = self.imp().shell.get().map(|shell| &shell.sheets).into_iter().chain(self.imp().visit.get());
        shells.for_each(|sheets| sheets.close(Layer::Visualiser));
    }

    /// What covers the pages, then the page, then the tab. At Home's first page there's nowhere to go back to.
    pub fn back(&self) -> bool {
        if self.top_sheet() == Some(Layer::Visualiser) && visualiser::back() {
            return true;
        }
        if self.is_visited() {
            return self.sheets().is_some_and(Sheets::close_top);
        }
        if !self.is_open() {
            let back = self.imp().start_back.borrow().clone();
            return back.is_some_and(|back| back());
        }
        let Some(shell) = self.imp().shell.get() else { return false };
        if shell.sheets.close_top() || self.pane(self.tab()).is_some_and(|pane| pane.back()) {
            return true;
        }
        let elsewhere = self.tab() != Tab::Home;
        if elsewhere {
            shell.tabs.set_visible_child_name(Tab::Home.name());
        }
        elsewhere
    }

    /// What Escape does where nothing nearer wants it. Whether it did anything.
    pub fn escape(&self) -> bool {
        self.back() || self.leave_full_screen()
    }

    /// Whether it was full screen.
    fn leave_full_screen(&self) -> bool {
        let full = self.is_fullscreen();
        if full {
            self.unfullscreen();
        }
        full
    }

    /// The way out of full screen for whoever doesn't know the key, there only while it is. Every header bar that can be at
    /// the window's top right corner has one.
    pub fn restore_button(&self) -> gtk::Button {
        let button = gtk::Button::builder()
            .icon_name("view-restore-symbolic")
            .tooltip_text(tr!(vis_leave_full_screen))
            .action_name("win.full-screen")
            .valign(gtk::Align::Center)
            .css_classes(["flat", "circular"])
            .build();
        self.bind_property("fullscreened", &button, "visible").sync_create().build();
        button
    }

    /// Whether a page, in any tab, has something somebody would lose, and is asking about it now. `then` runs if they'd rather
    /// lose it.
    pub fn asks_first(&self, then: impl Fn() + 'static) -> bool {
        let Some(shell) = self.imp().shell.get().filter(|_| self.is_open()) else { return false };
        for (tab, pane) in Tab::ALL.into_iter().zip(&shell.panes) {
            if let Some(page) = pane.top().filter(|page| !page.can_pop()) {
                shell.sheets.close_all();
                shell.tabs.set_visible_child_name(tab.name());
                page.ask("leave", None);
                // It may have had nothing to lose after all.
                if !page.can_pop() {
                    self.imp().leaving.replace(Some(Box::new(then)));
                    return true;
                }
            }
        }
        false
    }

    /// A page's question on leaving it, with "keep" and "discard" in `dialog`: `discard` lets go of what's there, and the
    /// window closes if that's what they were leaving for.
    pub fn ask_to_leave(&self, dialog: &adw::AlertDialog, discard: impl Fn() + 'static) {
        dialog.set_default_response(Some("keep"));
        dialog.set_close_response("keep");
        dialog.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
        let weak = self.downgrade();
        dialog.connect_response(None, move |_, answer| {
            let then = weak.upgrade().and_then(|window| window.imp().leaving.take());
            if answer != "discard" {
                return;
            }
            discard();
            if let Some(then) = then {
                // Once the question's gone.
                glib::idle_add_local_once(then);
            }
        });
        dialog.present(Some(self));
    }

    /// Everything back to the start: somebody else is using it.
    fn reset(&self) {
        self.imp().once_in.take();
        let Some(shell) = self.imp().shell.get() else { return };
        shell.sheets.close_all();
        for pane in &shell.panes {
            pane.reset();
        }
        shell.tabs.set_visible_child_name(Tab::Home.name());
    }

    // -- before the app

    /// Whether the app itself is what shows.
    pub fn is_open(&self) -> bool {
        self.imp().outer.visible_child_name().as_deref() == Some("shell")
    }

    /// In place of the app: choosing who it is, logging in, or something in the way.
    pub fn show_start(&self, start: &Start) {
        let imp = self.imp();
        self.close_dialogs();
        imp.start_back.replace(start.back.clone());
        imp.start.set_child(Some(&start.page));
        imp.outer.set_visible_child_name("start");
        self.look_open();
        if let Some(focus) = &start.focus {
            focus.grab_focus();
        }
    }

    /// They could be somebody's, and they'd be on top. What another device asks is anybody's to answer.
    fn close_dialogs(&self) {
        for dialog in self.dialogs().iter::<adw::Dialog>().flatten().collect::<Vec<_>>() {
            if dialog.widget_name() != connect::DIALOG {
                dialog.force_close();
            }
        }
    }

    /// Another device's music is what shows.
    pub fn is_visited(&self) -> bool {
        self.imp().outer.visible_child_name().as_deref() == Some("visit")
    }

    /// Another device's music, in place of the app: Now Playing, with the queue over it.
    pub fn show_visit(&self) {
        let imp = self.imp();
        if self.is_visited() {
            return;
        }
        self.close_dialogs();
        let made = imp.visit.get().is_some();
        let ground = adw::Bin::new();
        let sheets = imp.visit.get_or_init(|| {
            let sheets = Sheets::new(&ground);
            imp.outer.add_named(&sheets, Some("visit"));
            sheets
        });
        imp.outer.set_visible_child_name("visit");
        imp.start.set_child(None::<&gtk::Widget>);
        imp.start_back.take();
        sheets.close_all();
        if !made {
            imp.visit_main.set(now_playing::add_visit(self, &ground)).ok();
            play_queue::add_visit(self);
            visualiser::add(self);
        }
        self.look_open();
        if let Some(main) = imp.visit_main.get() {
            main.grab_focus();
        }
    }

    /// The app, for whoever's in use.
    pub fn show_app(&self) {
        let imp = self.imp();
        if self.is_open() || imp.shell.get().is_none() {
            return;
        }
        imp.outer.set_visible_child_name("shell");
        imp.start.set_child(None::<&gtk::Widget>);
        imp.start_back.take();
        self.look_open();
        if let Some(f) = imp.once_in.take() {
            f(self);
        }
    }

    /// Does it once somebody's in: at once, or after their code, unless it's somebody else by then.
    pub fn once_in(&self, f: impl FnOnce(&Self) + 'static) {
        if self.is_open() { f(self) } else { drop(self.imp().once_in.replace(Some(Box::new(f)))) }
    }

    /// What's only for somebody who's in.
    fn look_open(&self) {
        for action in self.imp().away.take() {
            self.add_action(&action);
        }
        self.list_actions().iter().filter(|name| !self.may(name)).for_each(|name| self.put_away(name));
    }

    /// Whether an action may be there, with whoever's in or nobody.
    fn may(&self, name: &str) -> bool {
        self.is_open() || FOR_ANYBODY.contains(&name) || (self.is_visited() && FOR_VISITORS.contains(&name))
    }

    /// One that's added while nobody's in waits too.
    fn guard_actions(&self) {
        self.connect_action_added(None, |window, name| {
            if !window.may(name) {
                window.put_away(name);
            }
        });
    }

    fn put_away(&self, name: &str) {
        if let Some(action) = self.lookup_action(name).and_downcast::<gio::SimpleAction>() {
            let mut away = self.imp().away.borrow_mut();
            away.retain(|a| a.name() != name);
            away.push(action);
        }
        self.remove_action(name);
    }

    /// An action of the window's, whether or not anybody's in: to switch it on and off, never to run it.
    pub fn own_action(&self, name: &str) -> Option<gio::SimpleAction> {
        let away = || self.imp().away.borrow().iter().find(|a| a.name() == name).cloned();
        self.lookup_action(name).and_downcast().or_else(away)
    }

    /// Takes one off for good.
    pub fn drop_action(&self, name: &str) {
        self.imp().away.borrow_mut().retain(|a| a.name() != name);
        self.remove_action(name);
    }

    fn account_changed(&self) {
        let imp = self.imp();
        let who = self.state().account().map(|account| account.id);
        if *imp.who.borrow() == who {
            // The same person with a new picture or name.
            return;
        }
        crate::browse::pictures::forget();
        let signed_in = who.is_some();
        imp.who.replace(who);
        if signed_in && imp.shell.get().is_none() {
            self.build();
        } else {
            self.reset();
        }
        if self.is_gallery() {
            self.show_app();
        }
    }

    // -- making it

    fn build(&self) {
        let imp = self.imp();
        let tabs = adw::ViewStack::builder().enable_transitions(false).build();
        let panes = Tab::ALL.map(|tab| TabPane::new(self, tab));
        for (tab, pane) in Tab::ALL.into_iter().zip(&panes) {
            let page =
                tabs.add_titled_with_icon(pane.widget(), Some(tab.name()), screens::title(tab), screens::icon(tab));
            // libadwaita leaves out what comes after a tab's widget, and GTK then gives a screen reader the other tabs as
            // well: everything up to three times over. Nothing comes after it.
            let nothing = adw::Bin::builder().visible(false).build();
            pane.widget().set_accessible_parent(Some(&page), Some(&nothing));
            imp.ends.borrow_mut().push(nothing);
        }

        let split = adw::OverlaySplitView::builder()
            .sidebar(&self.side_bar(&tabs))
            .content(&tabs)
            .min_sidebar_width(180.0)
            .max_sidebar_width(240.0)
            .sidebar_width_fraction(0.2)
            .enable_show_gesture(false)
            .enable_hide_gesture(false)
            .build();
        let bottom_tabs = adw::ViewSwitcherBar::builder().stack(&tabs).build();
        self.bind_property("narrow", &bottom_tabs, "reveal").sync_create().build();
        self.bind_property("narrow", &split, "collapsed").sync_create().build();
        self.bind_property("narrow", &split, "show-sidebar").sync_create().invert_boolean().build();
        self.again_goes_to_the_first(&bottom_tabs);

        let bar = PlayerBar::new(self);
        let whole = adw::ToolbarView::builder()
            .content(&imp.toasts.over(&split))
            .bottom_bar_style(adw::ToolbarStyle::RaisedBorder)
            .build();
        whole.add_top_bar(&crate::update::banner());
        whole.add_bottom_bar(bar.widget());
        let playing = self.state().playing();
        let way_out = self.way_out(&playing);
        whole.add_bottom_bar(&way_out);
        whole.add_bottom_bar(&bottom_tabs);
        // With nothing in it, its edge would still show.
        let needed = glib::clone!(
            #[weak]
            whole,
            #[weak]
            playing,
            #[weak]
            way_out,
            #[weak(rename_to = window)]
            self,
            move || whole.set_reveal_bottom_bars(playing.queued() || way_out.get_visible() || window.narrow())
        );
        needed();
        let again = needed.clone();
        playing.connect_queued_notify(move |_| again());
        let again = needed.clone();
        way_out.connect_visible_notify(move |_| again());
        self.connect_narrow_notify(move |_| needed());

        let sheets = Sheets::new(&whole);
        // For what's outside any page: the sheets.
        nav::handle(
            &sheets,
            glib::clone!(
                #[weak(rename_to = window)]
                self,
                move |route| window.open(&route)
            ),
        );
        imp.outer.add_named(&sheets, Some("shell"));
        tabs.connect_visible_child_notify(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_| {
                if window.tab() == Tab::Search
                    && let Some(first) = window.pane(Tab::Search).and_then(|pane| pane.first())
                {
                    first.ask("search", None);
                }
                glib::idle_add_local_once(move || window.imp().settled.set(Some(window.tab())));
            }
        ));
        imp.settled.set(Some(Tab::Home));
        imp.shell.set(imp::Shell { sheets, tabs, panes, bar }).ok();

        self.arrange();
        now_playing::add(self);
        play_queue::add(self);
        together::add(self);
        visualiser::add(self);
        wrapped::follow(self);
    }

    fn tell_widths(&self) {
        // Only one of these is ever on, and the last that fits wins.
        for width in [TWO_PANES, NARROW, CRAMPED] {
            self.add_breakpoint(adw::Breakpoint::new(adw::BreakpointCondition::new_length(
                adw::BreakpointConditionLengthType::MaxWidth,
                width,
                adw::LengthUnit::Sp,
            )));
        }
        self.connect_current_breakpoint_notify(Self::arrange);
    }

    fn arrange(&self) {
        let width = self.current_breakpoint().and_then(|b| b.condition()).map(|c| c.to_str());
        // The condition is the only thing that tells them apart.
        let is = |which: f64| width.as_ref().is_some_and(|w| w.contains(&which.to_string()));
        let cramped = is(CRAMPED);
        let narrow = cramped || is(NARROW);
        for pane in self.imp().shell.get().iter().flat_map(|shell| &shell.panes) {
            pane.set_wide(width.is_none());
        }
        if self.narrow() != narrow {
            self.set_narrow(narrow);
        }
        if self.cramped() != cramped {
            self.set_cramped(cramped);
        }
    }

    fn side_bar(&self, tabs: &adw::ViewStack) -> adw::ToolbarView {
        let switcher = adw::ViewSwitcherSidebar::builder().stack(tabs).build();
        switcher.connect_activated(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_| window.pressed_tab()
        ));
        // Space plays and pauses here too: Enter is what presses a tab.
        list::space_plays(&switcher, |_| true);

        let foot = gtk::Box::builder().spacing(6).css_classes(["side-foot"]).build();
        let who = self.account_button(true);
        who.set_hexpand(true);
        foot.append(&who);
        foot.append(
            &gtk::Button::builder()
                .icon_name("emblem-system-symbolic")
                .tooltip_text(tr!(nav_settings))
                .action_name("win.settings")
                .valign(gtk::Align::Center)
                .css_classes(["flat", "circular"])
                .build(),
        );

        let header = adw::HeaderBar::builder().title_widget(&adw::WindowTitle::new("Seiðr", "")).build();
        header.pack_end(&menu_button());
        let side = adw::ToolbarView::builder().content(&switcher).build();
        side.add_top_bar(&header);
        side.add_bottom_bar(&offline::pill(&self.state()));
        side.add_bottom_bar(&foot);
        side
    }

    /// Opens Who's listening. With the name beside the picture when there's room for it.
    fn account_button(&self, named: bool) -> gtk::Button {
        let picture = avatar::new(28);
        let name = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
        let inside = gtk::Box::builder().spacing(9).build();
        inside.append(&picture);
        if named {
            inside.append(&name);
        }
        let button = gtk::Button::builder()
            .child(&inside)
            .action_name("win.who")
            .tooltip_text(tr!(accounts_switch))
            .valign(gtk::Align::Center)
            .css_classes(["flat", "who"])
            .build();
        let show = glib::clone!(
            #[weak]
            button,
            move |state: &State| {
                let account = state.account();
                let text = account.as_ref().map(|a| a.name.clone()).unwrap_or_default();
                name.set_label(&text);
                let colour = account.as_ref().map_or(Choice::FALLBACK, |a| a.colour);
                avatar::show(&picture, &text, colour, account.and_then(|a| a.picture).as_ref());
                let said = format!("{}, {text}", tr!(accounts_switch));
                button.update_property(&[gtk::accessible::Property::Label(&said)]);
            }
        );
        show(&self.state());
        self.state().connect_account_notify(show);
        button
    }

    /// What a tab's first page has in its header when there's no side bar for it.
    pub(crate) fn furnish(&self, first: &Page) {
        let who = self.account_button(false);
        let menu = menu_button();
        for widget in [who.upcast_ref::<gtk::Widget>(), menu.upcast_ref()] {
            self.bind_property("narrow", widget, "visible").sync_create().build();
        }
        first.set_ends(&who, &menu);
    }

    fn pressed_tab(&self) {
        // The press has already changed the tab if it was going to.
        if self.imp().settled.get() == Some(self.tab()) {
            self.select(self.tab());
        }
    }

    /// `AdwViewSwitcherBar` doesn't say when the tab that's on is pressed again, so its buttons are asked.
    fn again_goes_to_the_first(&self, bar: &adw::ViewSwitcherBar) {
        fn buttons(widget: &gtk::Widget, f: &mut dyn FnMut(&gtk::ToggleButton)) {
            if let Some(button) = widget.downcast_ref() {
                return f(button);
            }
            let mut child = widget.first_child();
            while let Some(c) = child {
                buttons(&c, f);
                child = c.next_sibling();
            }
        }
        buttons(bar.upcast_ref(), &mut |button| {
            button.connect_clicked(glib::clone!(
                #[weak(rename_to = window)]
                self,
                move |_| window.pressed_tab()
            ));
        });
    }

    fn add_actions(&self) {
        let simple = |name: &'static str, f: fn(&Self)| {
            gio::ActionEntry::builder(name).activate(move |window: &Self, _, _| f(window)).build()
        };
        let text = |name: &'static str, f: fn(&Self, &str)| {
            gio::ActionEntry::builder(name)
                .parameter_type(Some(glib::VariantTy::STRING))
                .activate(move |window: &Self, _, value| {
                    if let Some(value) = value.and_then(|v| v.str()) {
                        f(window, value);
                    }
                })
                .build()
        };
        self.add_action_entries([
            text("tab", |window, name| {
                if let (Some(tab), Some(shell)) = (Tab::parse(name), window.imp().shell.get()) {
                    shell.sheets.close_all();
                    window.select(tab);
                }
            }),
            text("library", Self::open_library),
            simple("back", |window| {
                window.back();
            }),
            simple("search", Self::search),
            simple("refresh", |window| {
                if let Some(pane) = window.pane(window.tab()) {
                    let (first, top) = (pane.first(), pane.top());
                    for page in
                        top.iter().chain(first.iter().filter(|first| first.is_mapped() && Some(*first) != top.as_ref()))
                    {
                        page.ask("refresh", None);
                    }
                }
            }),
            simple("now-playing", |window| window.open_sheet(Layer::NowPlaying)),
            simple("queue", |window| window.open_sheet(Layer::Queue)),
            simple("new-playlist", edit::new_playlist),
            simple("settings", |window| preferences::dialog(window).present(Some(window))),
            simple("shortcuts", |window| shortcuts::dialog(window).present(Some(window))),
            simple("whats-new", |window| whats_new::dialog().present(Some(window))),
            simple("who", |_| accounts::ask_who()),
            simple("sign-out", accounts::ask_to_sign_out),
            simple("about", |window| {
                about::dialog(window.state().kind().is_some_and(Kind::is_limited)).present(Some(window))
            }),
        ]);
        // Ticked in the menu while it is, whoever made it so.
        let full = gio::SimpleAction::new_stateful("full-screen", None, &self.is_fullscreen().to_variant());
        full.connect_activate(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_, _| window.set_fullscreened(!window.is_fullscreen())
        ));
        self.connect_fullscreened_notify(glib::clone!(
            #[weak]
            full,
            move |window| full.set_state(&window.is_fullscreen().to_variant())
        ));
        self.add_action(&full);
        // Nobody, or a guest, has none to make.
        self.state().connect_account_notify(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_| window.look_new()
        ));
        self.look_new();
        // Nothing in the queue, nothing to open. One that's open stays, and says so.
        for name in ["now-playing", "queue"] {
            if let Some(action) = self.own_action(name) {
                self.state().playing().bind_property("queued", &action, "enabled").sync_create().build();
            }
        }
    }

    /// Clean mode, or the kids' rules in somebody else's queue, can leave nothing to play. The player bar goes then, and with
    /// it the way to the queue and Now Playing, so turning it off and leaving are here instead.
    fn way_out(&self, playing: &crate::state::Playing) -> gtk::Box {
        let (clean, company) = (clean::banner(self), together::line());
        let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["way-out"]).build();
        all.append(&clean);
        all.append(&company);
        let look = glib::clone!(
            #[weak]
            all,
            #[weak]
            playing,
            #[weak]
            clean,
            #[weak]
            company,
            move || all.set_visible(!playing.queued() && (clean.get_visible() || company.get_visible()))
        );
        look();
        for part in [clean.upcast_ref::<gtk::Widget>(), company.upcast_ref()] {
            let look = look.clone();
            part.connect_visible_notify(move |_| look());
        }
        playing.connect_queued_notify(move |_| look());
        all
    }

    fn look_new(&self) {
        let can = matches!(self.state().kind(), Some(Kind::GrownUp | Kind::Kid));
        if let Some(action) = self.own_action("new-playlist") {
            action.set_enabled(can);
        }
    }

    /// The page's own search, or the Search tab.
    fn search(&self) {
        let Some(shell) = self.imp().shell.get() else { return };
        shell.sheets.close_all();
        if self.pane(self.tab()).and_then(|pane| pane.top()).is_some_and(|page| page.ask("search", None)) {
            return;
        }
        shell.tabs.set_visible_child_name(Tab::Search.name());
        if let Some(pane) = self.pane(Tab::Search) {
            pane.close();
            if let Some(first) = pane.first() {
                first.ask("search", None);
            }
        }
    }

    /// Keys and buttons that are ours only when nothing nearer wants them: text boxes, menus and buttons come first.
    fn listen(&self) {
        let keys = gtk::ShortcutController::new();
        for (trigger, does) in [
            // With nothing left to go back from, Escape leaves full screen.
            ("Escape", Self::escape as fn(&Self) -> bool),
            ("<Alt>Left|Back", |w| w.back()),
            // The music may be somebody else's, behind the picker.
            ("space", |w| {
                (w.is_open() || w.is_visited()) && WidgetExt::activate_action(w, "win.play-pause", None).is_ok()
            }),
        ] {
            let action = gtk::CallbackAction::new(move |window, _| {
                let done = window
                    .downcast_ref::<Self>()
                    .is_some_and(|window| window.visible_dialog().is_none() && does(window));
                if done { glib::Propagation::Stop } else { glib::Propagation::Proceed }
            });
            keys.add_shortcut(gtk::Shortcut::new(gtk::ShortcutTrigger::parse_string(trigger), Some(action)));
        }
        self.add_controller(keys);

        // Nothing pressed in a dialog gets out to the window or its actions' keys, so each has this one of its own.
        self.connect_visible_dialog_notify(|window| {
            const NAME: &str = "full-screen";
            let Some(dialog) = window.visible_dialog() else { return };
            let has =
                |c: glib::Object| c.downcast::<gtk::EventController>().is_ok_and(|c| c.name().as_deref() == Some(NAME));
            // One that was under another is back.
            if dialog.observe_controllers().iter().flatten().any(has) {
                return;
            }
            let keys = gtk::ShortcutController::new();
            keys.set_name(Some(NAME));
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("F11"),
                Some(gtk::NamedAction::new("win.full-screen")),
            ));
            dialog.add_controller(keys);
        });

        // A mouse's Back button.
        let back = gtk::GestureClick::builder().button(8).build();
        back.connect_pressed(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |gesture, _, _, _| {
                if window.visible_dialog().is_none() && window.back() {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                }
            }
        ));
        self.add_controller(back);

        // Whatever had the keyboard in Now Playing or the queue may go, or be switched off, while it's open.
        self.connect_focus_widget_notify(|window| {
            if gtk::prelude::GtkWindowExt::focus(window).is_none() {
                glib::idle_add_local_once(glib::clone!(
                    #[weak]
                    window,
                    move || {
                        if gtk::prelude::GtkWindowExt::focus(&window).is_none()
                            && let Some(sheets) = window.sheets()
                        {
                            sheets.focus_main();
                        }
                    }
                ));
            }
        });
    }
}

pub fn menu_button() -> gtk::MenuButton {
    let menu = gio::Menu::new();
    let section = |entries: &[(&str, &str)]| {
        let part = gio::Menu::new();
        for (label, action) in entries {
            part.append(Some(label), Some(action));
        }
        menu.append_section(None, &part);
    };
    section(&[(tr!(common_refresh), "win.refresh"), (tr!(vis_full_screen), "win.full-screen")]);
    section(&[
        (tr!(settings_title), "win.settings"),
        (tr!(shortcuts_title), "win.shortcuts"),
        (tr!(whatsnew_title), "win.whats-new"),
        (&tr!(about_app, app = "Seiðr"), "win.about"),
    ]);
    gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text(tr!(common_main_menu))
        .menu_model(&menu)
        .primary(true)
        .build()
}

/// A plain page whose content scrolls when it doesn't fit, for a dialog or before signing in. In a tab, use `Page`.
pub fn simple_page(title: &str, header: &adw::HeaderBar, content: &impl IsA<gtk::Widget>) -> adw::NavigationPage {
    let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(content).build();
    let view = adw::ToolbarView::builder().content(&scroller).build();
    view.add_top_bar(header);
    adw::NavigationPage::new(&view, title)
}
