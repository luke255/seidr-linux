use adw::prelude::*;
use gtk::gio;
use seidr_i18n::tr;

use crate::{about, banner, config, whats_new};

pub fn new(app: &adw::Application) -> adw::ApplicationWindow {
    let pages = adw::NavigationView::new();
    pages.add(&empty_page());

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(config::NAME)
        .icon_name(config::APP_ID)
        .default_width(1000)
        .default_height(700)
        .width_request(360)
        .height_request(294)
        .content(&pages)
        .build();
    if config::DEVEL {
        window.add_css_class("devel");
    }
    window.add_action_entries([
        gio::ActionEntry::builder("whats-new")
            .activate(move |_: &adw::ApplicationWindow, _, _| {
                // Already there: don't stack another.
                if pages.visible_page_tag().as_deref() != Some(whats_new::TAG) {
                    pages.push(&whats_new::page());
                }
            })
            .build(),
        gio::ActionEntry::builder("about")
            .activate(|window: &adw::ApplicationWindow, _, _| about::dialog().present(Some(window)))
            .build(),
    ]);
    window
}

/// What shows until there's somebody to sign in (job A2 puts the login page here).
fn empty_page() -> adw::NavigationPage {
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

    let menu = gio::Menu::new();
    menu.append(Some(tr!(whatsnew_title)), Some("win.whats-new"));
    menu.append(Some(&tr!(about_app, app = "Seiðr")), Some("win.about"));
    let header = adw::HeaderBar::new();
    header.pack_end(
        &gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .tooltip_text(tr!(common_main_menu))
            .menu_model(&menu)
            .primary(true)
            .build(),
    );

    let clamp = adw::Clamp::builder().maximum_size(480).child(&content).build();
    page("Seiðr", &header, &clamp)
}

/// A page with a header bar whose content scrolls when it doesn't fit.
pub fn page(title: &str, header: &adw::HeaderBar, content: &impl IsA<gtk::Widget>) -> adw::NavigationPage {
    let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(content).build();
    let view = adw::ToolbarView::builder().content(&scroller).build();
    view.add_top_bar(header);
    adw::NavigationPage::new(&view, title)
}
