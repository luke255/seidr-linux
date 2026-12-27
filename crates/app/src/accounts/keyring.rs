//! Somebody's signed in, but the keyring that has their password hasn't opened. **Never the login form**: that would say
//! they'd been signed out.

use std::{cell::Cell, rc::Rc, time::Duration};

use adw::prelude::*;
use gtk::glib;
use seidr_core::server::AccountId;
use seidr_engine::{Engine, accounts::Accounts};
use seidr_i18n::tr;

use super::{Start, page as bare};
use crate::window::Window;

/// It's nearly always open, and answers in no time: a page that flashed past would only worry people.
const PATIENCE: Duration = Duration::from_millis(1200);

pub struct Page {
    id: AccountId,
    view: adw::ToolbarView,
    status: adw::StatusPage,
    choices: gtk::Stack,
    again: gtk::Button,
    /// Whether it's been shown: from then on it stays.
    up: Rc<Cell<bool>>,
}

fn button(label: &str, classes: &[&str], press: impl Fn() + 'static) -> gtk::Button {
    let button = gtk::Button::builder().label(label).halign(gtk::Align::Center).css_classes(classes.to_vec()).build();
    crate::widgets::let_wrap(&button);
    button.connect_clicked(move |_| press());
    button
}

impl Page {
    pub fn new(window: &Window, engine: &Engine, id: &AccountId, others: bool) -> Self {
        let with = |f: fn(&std::sync::Arc<Accounts>, &AccountId)| {
            let (accounts, id) = (std::sync::Arc::downgrade(&engine.accounts), id.clone());
            move || {
                if let Some(accounts) = accounts.upgrade() {
                    f(&accounts, &id);
                }
            }
        };
        let again =
            button(tr!(common_try_again), &["pill", "suggested-action"], with(|accounts, _| accounts.try_keyring()));
        let buttons = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
        buttons.append(&again);
        buttons.append(&button(tr!(keyring_password), &["pill"], with(|a, id| a.type_password(id))));
        if others {
            buttons.append(&button(tr!(accounts_someone_else), &["pill"], with(|a, _| a.someone_else())));
        }
        let choices = gtk::Stack::new();
        choices.add_named(&adw::Spinner::builder().height_request(48).valign(gtk::Align::Start).build(), Some("wait"));
        choices.add_named(&buttons, Some("choose"));
        let status = adw::StatusPage::builder()
            .icon_name("dialog-password-symbolic")
            .title(tr!(keyring_title))
            .child(&choices)
            .visible(false)
            .build();
        let up = Rc::new(Cell::new(false));
        glib::timeout_add_local_once(
            PATIENCE,
            glib::clone!(
                #[weak]
                status,
                #[strong]
                up,
                move || {
                    up.set(true);
                    status.set_visible(true);
                }
            ),
        );
        Self { id: id.clone(), view: bare(window, &status, None), status, choices, again, up }
    }

    pub fn id(&self) -> &AccountId {
        &self.id
    }

    pub fn start(&self) -> Start {
        Start { page: self.view.clone().upcast(), focus: None, back: None }
    }

    /// It has said no, or it's being asked.
    pub fn set_shut(&self, shut: bool) {
        self.status.set_description(Some(if shut { tr!(keyring_shut) } else { tr!(keyring_waiting) }));
        self.choices.set_visible_child_name(if shut { "choose" } else { "wait" });
        if shut {
            self.up.set(true);
            self.status.set_visible(true);
            self.again.grab_focus();
        }
    }
}
