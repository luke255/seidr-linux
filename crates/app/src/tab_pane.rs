//! One tab: its first page, and the pages opened from it. With room for both, the first page stays on the left and the others
//! stack up on the right; otherwise they cover it. Nothing is rebuilt when the window's resized.

use std::{cell::Cell, cell::RefCell, rc::Rc};

use adw::prelude::*;
use gtk::glib;
use seidr_core::route::{Route, Tab};

use crate::{nav, page::Page, screens, window::Window};

pub struct TabPane {
    tab: Tab,
    window: glib::WeakRef<Window>,
    split: adw::NavigationSplitView,
    beside: adw::NavigationView,
    /// There's room for two.
    wide: Cell<bool>,
    opened: Cell<bool>,
    /// What had the keyboard in the first page when another was opened.
    before: glib::WeakRef<gtk::Widget>,
    first: RefCell<Option<Page>>,
}

fn make(window: &Window, route: &Route) -> Page {
    let page = screens::page(window, route);
    page.set_route(route);
    page
}

/// Whether it's to be asked before it goes, and it has been.
fn is_held(page: Option<Page>) -> bool {
    page.is_some_and(|page| !page.can_pop() && page.ask("leave", None))
}

/// Lets a finger's swipe through to the split view around it. libadwaita 1.10's back-button gesture resets itself on any touch,
/// which GTK takes for handled, so a view inside another swallows every touch. Button 8 is all it's needed for.
fn let_touch_through(view: &adw::NavigationView) {
    for gesture in view.observe_controllers().iter::<glib::Object>().flatten() {
        if let Ok(gesture) = gesture.downcast::<gtk::GestureClick>()
            && gesture.button() == 0
        {
            gesture.set_button(8);
        }
    }
}

impl TabPane {
    pub fn new(window: &Window, tab: Tab) -> Rc<Self> {
        let beside = adw::NavigationView::new();
        let_touch_through(&beside);
        let holder = adw::NavigationPage::builder().title(screens::title(tab)).child(&beside).build();
        let split = adw::NavigationSplitView::builder()
            .collapsed(true)
            .content(&holder)
            .sidebar_width_fraction(0.4)
            .min_sidebar_width(300.0)
            .max_sidebar_width(640.0)
            .build();
        let pane = Rc::new(Self {
            tab,
            window: window.downgrade(),
            split,
            beside,
            wide: Cell::default(),
            opened: Cell::default(),
            before: glib::WeakRef::new(),
            first: RefCell::default(),
        });
        nav::handle(
            &holder,
            glib::clone!(
                #[weak]
                pane,
                move |route| pane.push(&route)
            ),
        );
        // Back, by the header's button or a swipe, went to the first page.
        pane.split.connect_show_content_notify(glib::clone!(
            #[weak]
            pane,
            move |split| {
                if !split.shows_content() && pane.opened.replace(false) {
                    pane.arrange();
                }
            }
        ));
        // Not before it's out of sight: it slides away with its page still on it.
        holder.connect_hidden(glib::clone!(
            #[weak]
            pane,
            move |_| {
                pane.sweep();
                // The split view puts the keyboard somewhere first.
                glib::idle_add_local_once(move || pane.refocus());
            }
        ));
        for signal in ["pushed", "replaced"] {
            pane.beside.connect_local(
                signal,
                false,
                glib::clone!(
                    #[weak]
                    pane,
                    #[upgrade_or]
                    None,
                    move |_| {
                        pane.arrange();
                        None
                    }
                ),
            );
        }
        pane.beside.connect_popped(glib::clone!(
            #[weak]
            pane,
            move |_, _| pane.arrange()
        ));
        pane.reset();
        pane
    }

    pub fn widget(&self) -> &adw::NavigationSplitView {
        &self.split
    }

    pub fn set_wide(&self, wide: bool) {
        if self.wide.replace(wide) != wide {
            self.arrange();
        }
    }

    /// A page with nothing from before: for a start, or a different person.
    pub fn reset(self: &Rc<Self>) {
        self.shut();
        self.sweep();
        let Some(window) = self.window.upgrade() else { return };
        let first = screens::first(&window, self.tab);
        window.furnish(&first);
        nav::handle(
            &first,
            glib::clone!(
                #[weak(rename_to = pane)]
                self,
                move |route| pane.replace(&route)
            ),
        );
        self.split.set_sidebar(Some(&first));
        self.first.replace(Some(first));
    }

    pub fn first(&self) -> Option<Page> {
        self.first.borrow().clone()
    }

    /// The page on top, or the first with nothing on it.
    pub fn top(&self) -> Option<Page> {
        self.opened.get().then(|| self.beside.visible_page()).flatten().and_downcast().or_else(|| self.first())
    }

    /// Opens a page on top. The one already on top isn't opened again.
    pub fn push(&self, route: &Route) {
        if !self.opened.get() {
            self.replace(route);
        } else if self.top().is_none_or(|top| top.route().as_ref() != Some(route))
            && let Some(page) = self.make(route)
        {
            self.beside.push(&page);
        }
    }

    fn make(&self, route: &Route) -> Option<Page> {
        let page = make(&self.window.upgrade()?, route);
        // The split view around it goes back too.
        let holder = self.split.content()?.downgrade();
        page.connect_can_pop_notify(move |page| {
            if let Some(holder) = holder.upgrade() {
                holder.set_can_pop(page.can_pop());
            }
        });
        Some(page)
    }

    /// Opens a page from the first one, in place of any beside it.
    fn replace(&self, route: &Route) {
        let alone = self.beside.navigation_stack().n_items() == 1;
        if self.opened.get() && alone && self.top().is_some_and(|top| top.route().as_ref() == Some(route)) {
            return;
        }
        if self.opened.get() && is_held(self.top()) {
            return;
        }
        let Some(window) = self.window.upgrade() else { return };
        if let (Some(focus), Some(first)) = (gtk::prelude::GtkWindowExt::focus(&window), &*self.first.borrow())
            && focus.is_ancestor(first)
        {
            self.before.set(Some(&focus));
        }
        let Some(page) = self.make(route) else { return };
        self.beside.replace(&[page.upcast()]);
        self.opened.set(true);
        self.arrange();
        self.split.set_show_content(true);
    }

    /// Whether there was a page to go back from.
    pub fn back(&self) -> bool {
        self.opened.get() && (is_held(self.top()) || self.beside.pop() || self.shut())
    }

    /// Back to the first page. Whether anything was open.
    pub fn close(&self) -> bool {
        self.opened.get() && (is_held(self.top()) || self.shut())
    }

    /// Its page goes, wherever it is.
    pub fn remove(&self, route: &Route) {
        let mut pages: Vec<adw::NavigationPage> = self.beside.navigation_stack().iter().flatten().collect();
        let is_it =
            |p: &adw::NavigationPage| p.downcast_ref::<Page>().is_some_and(|p| p.route().as_ref() == Some(route));
        let Some(i) = pages.iter().position(is_it) else { return };
        match (pages.len(), i + 1 == pages.len()) {
            (1, _) => _ = self.shut(),
            (_, true) => _ = self.beside.pop(),
            _ => {
                pages.remove(i);
                self.beside.replace(&pages);
            }
        }
    }

    fn shut(&self) -> bool {
        if !self.opened.get() {
            return false;
        }
        let two = !self.split.is_collapsed();
        self.split.set_show_content(false);
        if two {
            self.sweep();
            self.refocus();
        }
        true
    }

    /// The keyboard back on what opened the page that's gone.
    fn refocus(&self) {
        if !self.opened.get()
            && let Some(before) = self.before.upgrade().filter(|before| before.is_mapped())
        {
            before.grab_focus();
            // Once: by the time it's gone, they may have pressed something else.
            self.before.set(None);
        }
    }

    fn sweep(&self) {
        if !self.opened.get() {
            self.beside.replace(&[]);
        }
    }

    fn arrange(&self) {
        if let (Some(holder), Some(page)) = (self.split.content(), self.beside.visible_page()) {
            holder.set_title(&page.title());
            holder.set_can_pop(page.can_pop());
        }
        let two = self.wide.get() && self.opened.get();
        if self.split.is_collapsed() == two {
            self.split.set_collapsed(!two);
        }
        if let Some(first) = &*self.first.borrow() {
            let page = self.beside.navigation_stack().item(0).and_downcast::<Page>().and_then(|page| page.route());
            first.set_pane(two);
            first.set_left(two);
            first.set_opened(page.filter(|_| two).map(|route| route.to_string()).unwrap_or_default());
        }
        for (i, page) in self.beside.navigation_stack().iter::<glib::Object>().flatten().enumerate() {
            if let Some(page) = page.downcast_ref::<Page>() {
                page.set_beside(two && i == 0);
                page.set_pane(two);
            }
        }
    }
}
