//! A screen: a header bar over something that loads. Every page in a tab is one of these, so they all behave alike:
//! F5 refreshes them, Ctrl+F searches them, the keyboard lands on their main button, and they say when they're offline.

use std::cell::{Cell, OnceCell, RefCell};

use adw::{prelude::*, subclass::prelude::*};
use gtk::{gio, glib, graphene, pango};
use seidr_core::route::Route;
use seidr_i18n::tr;

use crate::{
    theme::{Ground, TintedPage},
    widgets::{loader::Loader, offline},
    window::Window,
};

mod imp {
    use super::*;

    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::Page)]
    pub struct Page {
        pub view: adw::ToolbarView,
        pub window: glib::WeakRef<Window>,
        pub header: adw::HeaderBar,
        pub tinted: OnceCell<TintedPage>,
        pub loader: OnceCell<Loader>,
        pub main: glib::WeakRef<gtk::Widget>,
        pub seen: Cell<bool>,
        /// What had the keyboard when the page came up, still loading.
        pub from: glib::WeakRef<gtk::Widget>,
        pub actions: gio::SimpleActionGroup,
        pub close: gtk::Button,
        pub beside: Cell<bool>,
        /// The main menu's place, past every page's own buttons.
        pub last: adw::Bin,
        /// Out of full screen, past even that.
        pub restore: adw::Bin,
        pub spinner: adw::Spinner,
        pub heading: gtk::Label,
        /// The same in the body, if it's there.
        pub title: glib::WeakRef<gtk::Widget>,
        pub route: RefCell<Option<Route>>,
        /// The page open beside this one (`album:123`), which its row or card shows; empty for none.
        #[property(get, set)]
        pub opened: RefCell<String>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Page {
        const NAME: &'static str = "SeidrPage";
        type Type = super::Page;
        type ParentType = adw::NavigationPage;
    }

    #[glib::derived_properties]
    impl ObjectImpl for Page {
        /// What a page keeps going hangs on its actions, and widgets of its own hold on to those: without this it would go
        /// on after the page, changing widgets whose surroundings are gone.
        fn dispose(&self) {
            for name in self.actions.list_actions() {
                self.actions.remove_action(&name);
            }
        }
    }
    impl WidgetImpl for Page {}

    impl NavigationPageImpl for Page {
        fn shown(&self) {
            self.parent_shown();
            // Coming back to a page, libadwaita returns the keyboard to where it was.
            if !self.seen.replace(true) {
                self.obj().focus_main(true);
            }
        }
    }
}

glib::wrapper! {
    pub struct Page(ObjectSubclass<imp::Page>)
        @extends adw::NavigationPage, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Page {
    /// Starts out loading: say `loader().ready()` once there's a body.
    pub fn new(window: &Window, title: &str) -> Self {
        let page: Self = glib::Object::builder().property("title", title).build();
        let imp = page.imp();
        page.insert_action_group("page", Some(&imp.actions));

        imp.heading.set_css_classes(&["title"]);
        imp.heading.set_ellipsize(pango::EllipsizeMode::End);
        page.bind_property("title", &imp.heading, "label").sync_create().build();
        let title = offline::title(&window.state(), &imp.heading, window.upcast_ref());
        imp.header.set_title_widget(Some(&title));
        // Only for the first page beside a list: header bars know when to show Back everywhere else.
        imp.close.set_icon_name("go-previous-symbolic");
        imp.close.set_tooltip_text(Some(tr!(common_back)));
        imp.close.set_action_name(Some("win.back"));
        imp.close.set_visible(false);
        imp.header.pack_start(&imp.close);
        imp.restore.set_child(Some(&window.restore_button()));
        imp.header.pack_end(&imp.restore);
        imp.header.pack_end(&imp.last);
        imp.spinner.set_visible(false);
        imp.header.pack_end(&imp.spinner);

        let loader = Loader::new();
        imp.window.set(Some(window));
        imp.view.set_content(Some(loader.widget()));
        imp.view.add_top_bar(&imp.header);
        let tinted = TintedPage::new(&imp.view);
        page.set_child(Some(&tinted));
        imp.tinted.set(tinted).ok();
        loader.widget().connect_visible_child_notify(glib::clone!(
            #[weak]
            page,
            move |_| page.settled()
        ));
        imp.loader.set(loader).ok();
        page
    }

    /// The page's colours: `tinted().show(look)` for those of a cover. See `theme`.
    pub fn tinted(&self) -> &TintedPage {
        self.imp().tinted.get().expect("made with the page")
    }

    pub fn loader(&self) -> &Loader {
        self.imp().loader.get().expect("made with the page")
    }

    /// The content, which scrolls: a list from `widgets::list`, or a box, which is kept to a readable width.
    pub fn set_body(&self, body: &impl IsA<gtk::Widget>) {
        let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).build();
        if body.is::<gtk::Scrollable>() {
            // A row wider than this is hard to follow across.
            let wide = if body.is::<gtk::GridView>() { 1600 } else { 1000 };
            let clamp = adw::ClampScrollable::builder().maximum_size(wide).tightening_threshold(wide).child(body);
            scroller.set_child(Some(&clamp.build()));
        } else {
            scroller.set_child(Some(body));
        }
        let look = glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_: &gtk::Adjustment| page.look_at_title()
        );
        scroller.vadjustment().connect_value_changed(look.clone());
        scroller.vadjustment().connect_changed(look);
        self.loader().set_content(&scroller);
    }

    /// `title` is in the body, in big: the header bar's comes once that has scrolled away.
    pub fn title_is(&self, title: &impl IsA<gtk::Widget>) {
        let title = title.upcast_ref::<gtk::Widget>();
        self.imp().title.set(Some(title));
        let look = glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_: &gtk::Widget| page.look_at_title()
        );
        title.connect_map(look.clone());
        title.connect_unmap(look);
    }

    /// Among a phone's header buttons there's no room for the title in large text: then it's under them.
    pub fn title_gives_way(&self) {
        let imp = self.imp();
        let Some(window) = imp.window.upgrade() else { return };
        let words = gtk::Label::builder().ellipsize(pango::EllipsizeMode::End).css_classes(["heading"]).build();
        self.bind_property("title", &words, "label").sync_create().build();
        let under = offline::title(&window.state(), &words, window.upcast_ref());
        under.set_margin_bottom(6);
        window.bind_property("cramped", &under, "visible").sync_create().build();
        window.bind_property("cramped", &imp.header, "show-title").sync_create().invert_boolean().build();
        imp.view.add_top_bar(&under);
    }

    /// Once whatever moved has been laid out.
    fn look_at_title(&self) {
        glib::idle_add_local_once(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move || {
                let imp = page.imp();
                let Some(title) = imp.title.upgrade() else { return };
                let foot = graphene::Point::new(0.0, title.height() as f32);
                let foot = title.is_mapped().then(|| title.compute_point(&imp.header, &foot)).flatten();
                let there = foot.is_some_and(|foot| foot.y() > imp.header.height() as f32);
                imp.heading.set_opacity(if there { 0.0 } else { 1.0 });
            }
        ));
    }

    /// Buttons at the end of the header bar, from the edge inwards.
    pub fn add_button(&self, button: &impl IsA<gtk::Widget>) {
        self.imp().header.pack_end(button);
    }

    /// The same at the start.
    pub fn add_start(&self, button: &impl IsA<gtk::Widget>) {
        self.imp().header.pack_start(button);
    }

    /// Nobody leaves without `on_leave` being asked: there's something here they'd lose.
    pub fn hold(&self, on: bool) {
        self.set_can_pop(!on);
        self.imp().close.set_visible(self.imp().beside.get() && !on);
    }

    /// Somebody wants to leave while it's held.
    pub fn on_leave(&self, f: impl Fn() + 'static) {
        self.action("leave", f);
        // The navigation view around it swallows these when it can't go back.
        let asks = gtk::CallbackAction::new(|page, _| match page.downcast_ref::<Self>() {
            Some(page) if !page.can_pop() && page.ask("leave", None) => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        });
        let keys = gtk::ShortcutController::new();
        keys.add_shortcut(gtk::Shortcut::new(gtk::ShortcutTrigger::parse_string("Escape|<Alt>Left|Back"), Some(asks)));
        self.add_controller(keys);
    }

    /// Something in place of the title: Search's box. Once. "Offline" then goes on a line of its own.
    pub fn set_title_widget(&self, widget: &impl IsA<gtk::Widget>) {
        let imp = self.imp();
        imp.header.set_title_widget(Some(widget));
        if let Some(window) = imp.window.upgrade() {
            let none = gtk::Label::builder().visible(false).build();
            let line = offline::title(&window.state(), &none, window.upcast_ref());
            line.add_css_class("offline-line");
            imp.view.add_top_bar(&line);
        }
    }

    /// F5 and Refresh in the menu: fetch it again. `set_refreshing` while it does.
    pub fn on_refresh(&self, f: impl Fn() + 'static) {
        self.action("refresh", f);
    }

    /// Ctrl+F. Without it, that goes to the Search tab.
    pub fn on_search(&self, f: impl Fn() + 'static) {
        self.action("search", f);
    }

    /// Asked to show one of its parts from the top, with nothing filtered (See all on Home, for Library).
    pub fn on_show(&self, f: impl Fn(&str) + 'static) {
        let action = gio::SimpleAction::new("show", Some(glib::VariantTy::STRING));
        action.connect_activate(move |_, part| {
            if let Some(part) = part.and_then(|part| part.str()) {
                f(part);
            }
        });
        self.imp().actions.add_action(&action);
    }

    fn action(&self, name: &str, f: impl Fn() + 'static) {
        let action = gio::SimpleAction::new(name, None);
        action.connect_activate(move |_, _| f());
        self.imp().actions.add_action(&action);
    }

    /// Whether the page had such an action to run.
    pub fn ask(&self, name: &str, value: Option<&glib::Variant>) -> bool {
        let has = self.imp().actions.has_action(name);
        if has {
            self.imp().actions.activate_action(name, value);
        }
        has
    }

    /// Refreshing what's already on screen: a small spinner in the header, and everything stays put.
    pub fn set_refreshing(&self, refreshing: bool) {
        self.imp().spinner.set_visible(refreshing);
    }

    /// What the keyboard lands on when the page opens: Play on an album, the first row of a list.
    pub fn set_main(&self, main: &impl IsA<gtk::Widget>) {
        self.imp().main.set(Some(main.upcast_ref()));
        self.settled();
    }

    /// It finished loading, or failed, after the page came up.
    fn settled(&self) {
        if self.is_mapped() && self.imp().seen.get() {
            self.focus_main(false);
        }
    }

    /// Puts the keyboard on the page's main button, or on what there is while that's not there. `take`s it from the list the
    /// page was opened from; after that it's never taken from where somebody went themselves.
    fn focus_main(&self, take: bool) {
        let imp = self.imp();
        let Some(root) = self.root() else { return };
        let inside = |focus: &gtk::Widget, of: &gtk::Widget| focus == of || focus.is_ancestor(of);
        let focus = root.focus();
        let free = focus.as_ref().is_none_or(|focus| {
            inside(focus, imp.header.upcast_ref())
                || (take && !inside(focus, self.upcast_ref()))
                || focus == self.loader().widget().upcast_ref::<gtk::Widget>()
                || imp.from.upgrade().as_ref() == Some(focus)
        });
        if !free {
            return;
        }
        if self.loader().is_loading() {
            imp.from.set(focus.as_ref());
            if focus.is_none() {
                imp.header.child_focus(gtk::DirectionType::TabForward);
            }
            return;
        }
        imp.from.set(None);
        self.loader().widget().set_focusable(false);
        if !imp.main.upgrade().is_some_and(|main| main.is_mapped() && main.grab_focus())
            && !self.loader().widget().child_focus(gtk::DirectionType::TabForward)
        {
            imp.header.child_focus(gtk::DirectionType::TabForward);
        }
    }

    /// One of two beside each other.
    pub(crate) fn set_pane(&self, pane: bool) {
        self.tinted().set_ground(if pane { Ground::Pane } else { Ground::Page });
    }

    /// For a page beside its tab's list: it has nothing below it to go back to, so it gets a Back of its own.
    pub(crate) fn set_beside(&self, beside: bool) {
        self.imp().beside.set(beside);
        self.imp().close.set_visible(beside && self.can_pop());
    }

    /// The left one of two, away from the window's own buttons.
    pub(crate) fn set_left(&self, left: bool) {
        self.imp().restore.set_visible(!left);
    }

    /// Which page it is; a tab's first has none.
    pub fn route(&self) -> Option<Route> {
        self.imp().route.borrow().clone()
    }

    pub(crate) fn set_route(&self, route: &Route) {
        self.imp().route.replace(Some(route.clone()));
    }

    /// What's at the two ends of a tab's first page.
    pub(crate) fn set_ends(&self, start: &impl IsA<gtk::Widget>, end: &impl IsA<gtk::Widget>) {
        self.imp().header.pack_start(start);
        self.imp().last.set_child(Some(end));
    }
}
