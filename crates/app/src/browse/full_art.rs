//! A cover as large as the window lets it be, over everything, on its own colours.

use gtk::prelude::*;
use seidr_i18n::tr;

use super::pictures;
use crate::{
    sheets::Layer,
    theme::{ArtLook, TintedPage},
    widgets::cover::Cover,
    window::Window,
};

/// `ids` are one picture's or a mosaic's four; `look` is the page's, or none for the app's own colours.
pub fn open(window: &Window, ids: &[String], look: Option<ArtLook>) {
    let cover = Cover::new(0);
    cover.add_css_class("big");
    let held = pictures::show_large(&cover, ids);
    let square = gtk::AspectFrame::builder().ratio(1.0).obey_child(false).child(&cover).build();
    square.add_css_class("full-art");
    let close = gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .tooltip_text(tr!(common_close))
        .css_classes(["circular", "osd"])
        .halign(gtk::Align::End)
        .valign(gtk::Align::Start)
        .margin_top(12)
        .margin_end(12)
        .action_name("win.back")
        .build();
    let whole = gtk::Overlay::builder().child(&square).build();
    whole.add_overlay(&close);
    let click = gtk::GestureClick::new();
    click.connect_released(|click, _, _, _| {
        if let Some(whole) = click.widget() {
            whole.activate_action("win.back", None).ok();
        }
    });
    whole.add_controller(click);
    let page = TintedPage::new(&whole);
    page.add_css_class("cover-all");
    page.show(look);
    // The larger picture stops coming once this one's gone.
    page.connect_destroy(move |_| {
        let _ = &held;
    });
    window.set_sheet(Layer::Art, &page, &close);
    window.open_sheet(Layer::Art);
}
