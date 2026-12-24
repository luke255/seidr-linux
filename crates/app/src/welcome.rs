//! What shows until there's somebody to sign in (job A2 puts the login page here).

use adw::prelude::*;
use seidr_i18n::tr;

use crate::{banner, window};

pub fn page() -> adw::NavigationPage {
    let body = gtk::Label::builder().label(tr!(metainfo_about)).wrap(true).justify(gtk::Justification::Center).build();
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .valign(gtk::Align::Center)
        .margin_top(24)
        .margin_bottom(24)
        .margin_start(24)
        .margin_end(24)
        .build();
    let banner = banner::new();
    banner.set_margin_bottom(24);
    content.append(&banner);
    content.append(&body);
    let header = adw::HeaderBar::new();
    header.pack_end(&window::menu_button());
    let clamp = adw::Clamp::builder().maximum_size(480).child(&content).build();
    window::simple_page("Seiðr", &header, &clamp)
}
