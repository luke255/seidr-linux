//! One message at a time, at the bottom of whatever's in front: above the player bar, or over Now Playing.

use std::cell::RefCell;

use adw::prelude::*;
use gtk::glib;
use seidr_i18n::tr;

/// How a change to a playlist came out.
pub enum Edit {
    Applied,
    /// Offline: it'll go to the server later.
    Queued,
    /// Somebody else changed it first.
    Conflict,
    Failed(String),
}

#[derive(Default)]
pub struct Toasts {
    /// The one in front, last.
    overlays: RefCell<Vec<adw::ToastOverlay>>,
    showing: glib::WeakRef<adw::Toast>,
}

/// On screen, with nothing over it.
fn answers(widget: &gtk::Widget) -> bool {
    widget.is_mapped() && std::iter::successors(Some(widget.clone()), |w| w.parent()).all(|w| w.can_target())
}

impl Toasts {
    /// Somewhere to show them. The last one added that's on screen gets them.
    pub fn over(&self, content: &impl IsA<gtk::Widget>) -> adw::ToastOverlay {
        let overlay = adw::ToastOverlay::new();
        overlay.set_child(Some(content));
        let mut overlays = self.overlays.borrow_mut();
        // The window's own stays, and others for as long as they're in something.
        let mut first = true;
        overlays.retain(|o| std::mem::take(&mut first) || o.parent().is_some());
        overlays.push(overlay.clone());
        drop(overlays);
        overlay
    }

    /// A new message takes the place of the one showing.
    pub fn say(&self, message: &str) {
        self.show(adw::Toast::builder().title(message).use_markup(false).build());
    }

    /// With a button that says what to do. It stays until it's closed, or another comes.
    pub fn say_with(&self, message: &str, button: &str, press: impl Fn() + 'static) {
        let toast = adw::Toast::builder().title(message).use_markup(false).button_label(button).timeout(0).build();
        toast.connect_button_clicked(move |_| press());
        self.show(toast);
    }

    /// With Undo, for 5 seconds.
    pub fn say_with_undo(&self, message: &str, undo: impl Fn() + 'static) {
        let toast = adw::Toast::builder()
            .title(message)
            .use_markup(false)
            .button_label(tr!(common_undo))
            .timeout(5)
            .priority(adw::ToastPriority::High)
            .build();
        toast.connect_button_clicked(move |_| undo());
        self.show(toast);
    }

    /// What came of an edit. Only one the server has can be undone.
    pub fn edited(&self, result: &Edit, applied: &str, undo: Option<Box<dyn Fn()>>) {
        match (result, undo) {
            (Edit::Applied, Some(undo)) => self.say_with_undo(applied, undo),
            (Edit::Applied, None) => self.say(applied),
            (Edit::Queued, _) => self.say(tr!(common_edit_queued)),
            (Edit::Conflict, _) => self.say(tr!(common_edit_conflict)),
            (Edit::Failed(why), _) => self.say(&tr!(common_edit_failed, error = why)),
        }
    }

    fn show(&self, toast: adw::Toast) {
        if let Some(before) = self.showing.upgrade() {
            before.dismiss();
        }
        self.showing.set(Some(&toast));
        let overlays = self.overlays.borrow();
        let front = overlays.iter().rev().find(|overlay| answers(overlay.upcast_ref()));
        if let Some(overlay) = front.or_else(|| overlays.first()) {
            overlay.add_toast(toast);
        }
    }
}
