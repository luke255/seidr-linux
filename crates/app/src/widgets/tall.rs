//! A dialog as tall as what's in it, for as long as it's open: by itself it stays as it was when it opened.

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

/// Fits `dialog` to `body`, which scrolls in `scroller` once there's more of it than the window has room for. Call what
/// it returns after something in it has gone; more of it is seen here.
pub fn fits(dialog: &adw::Dialog, scroller: &gtk::ScrolledWindow, body: &gtk::Box) -> Rc<dyn Fn()> {
    let (dialog, scroller_, body) = (dialog.downgrade(), scroller.downgrade(), body.downgrade());
    let fit = Rc::new(move || {
        let (dialog, scroller, body) = (dialog.clone(), scroller_.clone(), body.clone());
        // Not in the middle of being laid out.
        glib::idle_add_local_once(move || {
            let (Some(dialog), Some(scroller), Some(body)) = (dialog.upgrade(), scroller.upgrade(), body.upgrade())
            else {
                return;
            };
            let Some(whole) = dialog.child() else { return };
            let (tall, width) = (gtk::Orientation::Vertical, dialog.content_width());
            // What scrolls doesn't count its lines as they wrap.
            let around = whole.measure(tall, width).1 - scroller.measure(tall, width).1;
            dialog.set_content_height(around + body.measure(tall, width).1);
        });
    });
    let more = fit.clone();
    scroller.vadjustment().connect_upper_notify(move |_| more());
    fit
}
