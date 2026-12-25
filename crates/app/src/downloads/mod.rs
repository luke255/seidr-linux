//! What's kept on this computer, as the window shows it: the Downloads page, the switch in a page's menu, the line in
//! Library while songs are coming, and what has to be asked or said about them.

pub mod ask;
mod page;
mod switch;

use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use seidr_core::{format::Size, route::Route, sync::DownloadState};
use seidr_engine::Engine;
use seidr_i18n::tr;

pub use page::page;
pub use switch::DownloadSwitch;

use crate::browse::{Held, go};

/// A song's mark, and what it means.
pub fn badge(state: DownloadState) -> (&'static str, &'static str) {
    match state {
        DownloadState::Done => ("seidr-downloaded-symbolic", tr!(common_downloaded)),
        DownloadState::Downloading => ("folder-download-symbolic", tr!(common_download)),
        DownloadState::Queued => ("content-loading-symbolic", tr!(common_queued)),
        DownloadState::Failed => ("dialog-error-symbolic", tr!(common_download_failed)),
    }
}

/// "1.2 GB", "34 MB".
fn size(bytes: u64) -> String {
    match Size::of(bytes) {
        Size::Gb(n) => tr!(common_size_gb, size = n),
        Size::Mb(n) => tr!(common_size_mb, size = n),
        Size::Kb(n) => tr!(common_size_kb, size = n),
    }
}

/// How many are left while they come, and a way to the Downloads page.
pub fn strip(engine: &Engine) -> (gtk::Revealer, Held) {
    let words = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
    let bar = gtk::ProgressBar::builder().valign(gtk::Align::Center).width_request(64).build();
    let inside = gtk::Box::builder().spacing(12).build();
    inside.append(&gtk::Image::builder().icon_name("folder-download-symbolic").css_classes(["accent"]).build());
    inside.append(&words);
    inside.append(&bar);
    inside.append(&gtk::Image::from_icon_name("go-next-symbolic"));
    let button = gtk::Button::builder().child(&inside).css_classes(["download-strip"]).build();
    button.set_action_target_value(Some(&Route::Downloads.to_string().to_variant()));
    button.set_action_name(Some("nav.open"));
    let clamp = adw::Clamp::builder().maximum_size(1000).tightening_threshold(1000).child(&button).build();
    let strip = gtk::Revealer::builder().child(&clamp).build();
    let mut news = engine.downloads.watch();
    let weak = strip.downgrade();
    let held = go(async move {
        loop {
            let batch = news.borrow_and_update().batch;
            let Some(strip) = weak.upgrade() else { return };
            if let Some(batch) = batch {
                words.set_label(&tr!(library_downloading_left, count = batch.left));
                bar.set_fraction(batch.done);
                strip.set_reveal_child(true);
            } else if strip.reveals_child() {
                // Between one lot and the next there's a moment with nothing left.
                drop(strip);
                glib::timeout_future(Duration::from_millis(1500)).await;
                if let Some(strip) = weak.upgrade().filter(|_| news.borrow().batch.is_none()) {
                    strip.set_reveal_child(false);
                }
                if news.has_changed().unwrap_or(false) {
                    continue;
                }
            }
            if news.changed().await.is_err() {
                return;
            }
        }
    });
    (strip, held)
}
