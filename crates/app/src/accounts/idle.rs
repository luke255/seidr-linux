//! Nobody's signed in, and nothing's playing: ready for another device's music. Log in is there, but it isn't the point.

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use seidr_engine::{Engine, accounts::Form};
use seidr_i18n::tr;

use super::{Start, login, page as bare, ready};
use crate::{banner, window::Window};

pub fn page(window: &Window, engine: &Engine, form: Form) -> Start {
    let red = adw::Bin::builder().child(&banner::new()).css_classes(["idle-art"]).build();
    // As a cover would be. It gives up its room before anything else has to.
    let art = gtk::AspectFrame::builder().ratio(1.0).obey_child(false).child(&red).vexpand(true).build();
    art.set_size_request(96, 96);
    let log_in = gtk::Button::builder()
        .label(tr!(login_log_in))
        .halign(gtk::Align::Center)
        .margin_top(24)
        .css_classes(["pill", "outlined"])
        .build();
    crate::widgets::let_wrap(&log_in);
    let words = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18).build();
    words.set_valign(gtk::Align::Center);
    words.append(&ready(&window.state()));
    words.append(&log_in);
    let all = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(24)
        .css_classes(["start-page"])
        // The keyboard starts here, so a stray Enter doesn't open Log in.
        .focusable(true)
        .build();
    all.append(&art);
    all.append(&words);
    let clamp = adw::Clamp::builder().maximum_size(520).child(&all).build();
    let view = bare(window, &clamp, None);
    view.add_css_class("start-ground");
    let bin = adw::BreakpointBin::builder().child(&view).width_request(300).height_request(200).build();
    if let Ok(condition) = adw::BreakpointCondition::parse("min-aspect-ratio: 5/4") {
        let wide = adw::Breakpoint::new(condition);
        wide.add_setter(&clamp, "maximum-size", Some(&1100.to_value()));
        wide.add_setter(&all, "orientation", Some(&gtk::Orientation::Horizontal.to_value()));
        wide.add_setter(&all, "homogeneous", Some(&true.to_value()));
        wide.add_setter(&all, "spacing", Some(&48.to_value()));
        bin.add_breakpoint(wide);
    }

    let pages = adw::NavigationView::new();
    pages.add(&adw::NavigationPage::builder().title("Seiðr").tag("idle").child(&bin).build());
    let made = login::page(window, engine, &form);
    let entry = adw::NavigationPage::builder().title(tr!(login_log_in)).tag("login").child(&made.page).build();
    pages.add(&entry);
    if let Some(first) = made.focus {
        entry.connect_showing(move |_| {
            let first = first.clone();
            // The view moves the keyboard on once this is over.
            glib::idle_add_local_once(move || _ = first.grab_focus());
        });
    }
    log_in.connect_clicked(glib::clone!(
        #[weak]
        pages,
        move |_| pages.push_by_tag("login")
    ));
    let back = pages.downgrade();
    let back = Rc::new(move || {
        if let Some(pages) = back.upgrade() {
            pages.pop();
        }
    });
    Start { page: pages.upcast(), focus: Some(all.upcast()), back: Some(back) }
}
