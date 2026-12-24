//! A page's one load: a spinner while it's first loading, what went wrong with Try again, nothing there, or the content.

use std::{cell::RefCell, rc::Rc, time::Duration};

use adw::prelude::*;
use gtk::glib;
use seidr_i18n::tr;

/// Loads quicker than this show no spinner: one that flashes past makes the app feel slower.
const PATIENCE: Duration = Duration::from_millis(300);

type Retry = Rc<RefCell<Option<Box<dyn Fn()>>>>;

#[derive(Clone)]
pub struct Loader {
    stack: gtk::Stack,
    failed: adw::StatusPage,
    empty: adw::StatusPage,
    retry: Retry,
}

impl Loader {
    /// Starts out loading.
    pub fn new() -> Self {
        let stack = gtk::Stack::builder().vhomogeneous(false).hhomogeneous(false).build();
        let spinner = adw::Spinner::builder()
            .width_request(48)
            .height_request(48)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        stack.add_named(&adw::Bin::new(), Some("waiting"));
        stack.add_named(&spinner, Some("loading"));

        let retry = Retry::default();
        let again = gtk::Button::builder()
            .label(tr!(common_try_again))
            .halign(gtk::Align::Center)
            .css_classes(["pill", "suggested-action"])
            .build();
        again.connect_clicked(glib::clone!(
            #[strong]
            retry,
            move |_| {
                if let Some(retry) = &*retry.borrow() {
                    retry();
                }
            }
        ));
        let failed = adw::StatusPage::builder()
            .icon_name("seidr-cloud-off-symbolic")
            .title(tr!(common_load_failed))
            .child(&again)
            .build();
        stack.add_named(&failed, Some("failed"));
        let empty = adw::StatusPage::new();
        stack.add_named(&empty, Some("empty"));

        let loader = Self { stack, failed, empty, retry };
        loader.loading();
        loader
    }

    pub fn widget(&self) -> &gtk::Stack {
        &self.stack
    }

    pub fn set_content(&self, content: &impl IsA<gtk::Widget>) {
        if let Some(old) = self.stack.child_by_name("content") {
            self.stack.remove(&old);
        }
        self.stack.add_named(content, Some("content"));
    }

    pub fn loading(&self) {
        self.stack.set_visible_child_name("waiting");
        glib::timeout_add_local_once(
            PATIENCE,
            glib::clone!(
                #[weak(rename_to = stack)]
                self.stack,
                move || {
                    if stack.visible_child_name().as_deref() == Some("waiting") {
                        stack.set_visible_child_name("loading");
                    }
                }
            ),
        );
    }

    pub fn is_loading(&self) -> bool {
        matches!(self.stack.visible_child_name().as_deref(), Some("waiting" | "loading"))
    }

    pub fn ready(&self) {
        self.stack.set_visible_child_name("content");
    }

    /// What Try again does. Say it once, when making the page.
    pub fn on_retry(&self, retry: impl Fn() + 'static) {
        self.retry.replace(Some(Box::new(retry)));
    }

    pub fn failed(&self, why: &str) {
        self.failed.set_description(Some(&glib::markup_escape_text(why)));
        self.stack.set_visible_child_name("failed");
    }

    /// Nothing to show, which isn't a failure. `action` is the way out of it, if there is one: New playlist, say.
    pub fn empty(&self, icon: &str, title: &str, body: &str, action: Option<&gtk::Button>) {
        self.empty.set_icon_name(Some(icon));
        self.empty.set_title(&glib::markup_escape_text(title));
        self.empty.set_description((!body.is_empty()).then(|| glib::markup_escape_text(body)).as_deref());
        if let Some(action) = action {
            action.set_halign(gtk::Align::Center);
            action.add_css_class("pill");
        }
        self.empty.set_child(action);
        self.stack.set_visible_child_name("empty");
    }
}
