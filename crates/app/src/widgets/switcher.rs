//! The choice of lists at the top of a page: Library's Playlists, Artists and Albums. Words too long for the window slide
//! sideways, rather than being cut to nothing.

use adw::prelude::*;

pub fn new(stack: &adw::ViewStack) -> gtk::Widget {
    let choices = adw::InlineViewSwitcher::builder()
        .stack(stack)
        .css_classes(["round"])
        .can_shrink(false)
        .halign(gtk::Align::Center)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(12)
        .margin_end(12)
        .build();
    gtk::ScrolledWindow::builder()
        .vscrollbar_policy(gtk::PolicyType::Never)
        .hscrollbar_policy(gtk::PolicyType::External)
        .child(&choices)
        .build()
        .upcast()
}
