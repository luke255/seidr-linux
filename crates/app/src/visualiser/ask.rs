//! What's asked before it opens: to download the presets, once, and that some of them flash, once on each computer.

use std::cell::RefCell;

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_engine::vis::pack::{SIZE_MB, State};
use seidr_i18n::tr;

use crate::{
    backend,
    browse::{Held, follow},
    window::Window,
};

/// `preview`: just this one.
pub fn open(window: &Window, preview: Option<String>) {
    let Ok(engine) = backend::engine() else { return };
    match *engine.vis.pack.state().borrow() {
        State::Ready => warn(window, preview),
        State::Downloading(_) => wait(window, preview),
        now @ (State::Missing | State::Failed) => offer(window, preview, now == State::Failed),
    }
}

fn offer(window: &Window, preview: Option<String>, failed: bool) {
    let Ok(engine) = backend::engine() else { return };
    let dialog = adw::AlertDialog::new(Some(tr!(vis_pack_title)), Some(&tr!(vis_pack_missing, megabytes = SIZE_MB)));
    let notes = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
    let note = |text: &str, class: &str| {
        let label = gtk::Label::builder().label(text).wrap(true).justify(gtk::Justification::Center).build();
        label.add_css_class(class);
        notes.append(&label);
    };
    if engine.status.now().metered {
        note(tr!(vis_pack_metered), "warning");
    }
    if failed {
        note(tr!(vis_pack_failed), "error");
    }
    if notes.first_child().is_some() {
        dialog.set_extra_child(Some(&notes));
    }
    dialog.add_responses(&[("no", tr!(vis_not_now)), ("download", tr!(vis_pack_download))]);
    dialog.set_response_appearance("download", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("download"));
    dialog.set_close_response("no");
    let weak = window.downgrade();
    dialog.choose(Some(window), gio::Cancellable::NONE, move |answer| {
        if let (Some(window), Ok(engine)) = (weak.upgrade().filter(|_| answer == "download"), backend::engine()) {
            engine.vis.pack.download();
            wait(&window, preview);
        }
    });
}

/// It goes on by itself once they're here. Closed, they still come.
fn wait(window: &Window, preview: Option<String>) {
    let Ok(engine) = backend::engine() else { return };
    let bar = gtk::ProgressBar::new();
    let dialog = adw::AlertDialog::new(Some(tr!(vis_pack_title)), None);
    dialog.set_extra_child(Some(&bar));
    dialog.add_response("close", tr!(common_close));
    dialog.set_close_response("close");
    let going: RefCell<Option<Held>> = RefCell::default();
    let next = RefCell::new(Some(preview));
    let (shown, on) = (dialog.downgrade(), window.downgrade());
    going.replace(Some(follow(engine.vis.pack.state(), move |state| {
        let (Some(dialog), Some(window)) = (shown.upgrade(), on.upgrade()) else { return };
        if let State::Downloading(share) = state {
            let percent = (share * 100.0) as u32;
            bar.set_fraction(share.into());
            dialog.set_body(&tr!(vis_pack_downloading, percent = percent));
            return;
        }
        let Some(preview) = next.take() else { return };
        dialog.force_close();
        // Not from inside the dialog's own work.
        glib::idle_add_local_once(move || match state {
            State::Ready => warn(&window, preview),
            _ => offer(&window, preview, state == State::Failed),
        });
    })));
    dialog.connect_closed(move |_| drop(going.take()));
    dialog.present(Some(window));
}

fn warn(window: &Window, preview: Option<String>) {
    let Ok(engine) = backend::engine() else { return };
    if engine.vis.is_warned() {
        return super::show(window, preview);
    }
    let dialog = adw::AlertDialog::new(Some(tr!(vis_warning_title)), Some(tr!(vis_warning_flat)));
    dialog.add_responses(&[("no", tr!(vis_not_now)), ("yes", tr!(vis_continue))]);
    dialog.set_response_appearance("yes", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("yes"));
    dialog.set_close_response("no");
    let weak = window.downgrade();
    dialog.choose(Some(window), gio::Cancellable::NONE, move |answer| {
        if let (Some(window), Ok(engine)) = (weak.upgrade().filter(|_| answer == "yes"), backend::engine()) {
            engine.vis.set_warned();
            super::show(&window, preview);
        }
    });
}
