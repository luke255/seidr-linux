//! The engine can't start: its folder can't be used, or its database is damaged or a newer Seiðr's. Nothing's been changed.

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use seidr_engine::{StartError, db::DbError};
use seidr_i18n::tr;

use super::{Start, page as bare};
use crate::{backend, window::Window};

fn words(why: &StartError) -> String {
    match why {
        StartError::Files(e) => tr!(start_failed_folder, error = e),
        StartError::Db(DbError::Newer(_)) => tr!(start_failed_newer).to_owned(),
        StartError::Db(DbError::Sql(e)) => tr!(start_failed_data, error = e),
    }
}

pub fn page(window: &Window, why: &Rc<StartError>) -> Start {
    let again = gtk::Button::builder()
        .label(tr!(common_try_again))
        .halign(gtk::Align::Center)
        .css_classes(["pill", "suggested-action"])
        .build();
    crate::widgets::let_wrap(&again);
    again.connect_clicked(glib::clone!(
        #[weak]
        window,
        move |_| {
            let Some(app) = window.application().and_downcast::<adw::Application>() else { return };
            backend::start(&app);
            backend::attend(&window);
        }
    ));
    let status = adw::StatusPage::builder()
        .icon_name("dialog-error-symbolic")
        .title(tr!(start_failed))
        .description(glib::markup_escape_text(&words(why)))
        .child(&again)
        .build();
    Start { page: bare(window, &status, None).upcast(), focus: Some(again.upcast()), back: None }
}
