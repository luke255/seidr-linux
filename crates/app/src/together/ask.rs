//! Under somebody in Listening now's details: a way into their queue, if they're near.

use std::{cell::RefCell, rc::Rc};

use adw::prelude::*;
use seidr_engine::sharing::Someone;
use seidr_i18n::tr;

use crate::{
    backend,
    browse::{Held, follow},
};

pub struct Ask {
    pub widget: gtk::Box,
    _following: Vec<Held>,
}

impl Ask {
    pub fn new(of: Someone) -> Option<Self> {
        let engine = backend::engine().ok()?;
        let widget = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).margin_top(6).build();
        let face = adw::ButtonContent::builder().icon_name("system-users-symbolic").label(tr!(share_ask)).build();
        let ask = gtk::Button::builder().child(&face).halign(gtk::Align::Start).build();
        crate::widgets::let_wrap(&ask);
        let waiting = gtk::Box::builder().spacing(8).build();
        let words = gtk::Label::builder()
            .label(tr!(share_asking, user = of.user.as_str()))
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        let stop = gtk::Button::builder().label(tr!(common_cancel)).css_classes(["flat"]).build();
        waiting.append(&adw::Spinner::new());
        waiting.append(&words);
        waiting.append(&stop);
        let why = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["caption", "error"]).build();
        widget.append(&ask);
        widget.append(&waiting);
        widget.append(&why);

        let (sharing, to) = (engine.sharing.clone(), of.clone());
        ask.connect_clicked(move |_| sharing.ask(to.clone()));
        let sharing = engine.sharing.clone();
        stop.connect_clicked(move |_| sharing.stop_asking());

        let weak = widget.downgrade();
        let last = RefCell::new(None);
        let look = Rc::new(move || {
            let (Some(widget), Ok(engine)) = (weak.upgrade(), backend::engine()) else { return };
            let near = engine.sharing.is_near(&of.device_id);
            let asked = engine.sharing.asking().borrow().clone();
            let theirs = asked.as_ref().is_some_and(|a| a.device_id == of.device_id);
            let refused = engine.sharing.refused().borrow().clone().filter(|(id, _)| *id == of.device_id);
            widget.set_visible((near || theirs) && engine.sharing.joined().borrow().is_none());
            ask.set_sensitive(asked.is_none());
            // The keyboard goes to the one that's come in place of the other.
            if last.replace(Some(theirs)) != Some(theirs) {
                let held = widget.focus_child().is_some();
                ask.set_visible(!theirs);
                waiting.set_visible(theirs);
                if held {
                    if theirs {
                        stop.grab_focus()
                    } else {
                        ask.grab_focus()
                    };
                }
            }
            why.set_visible(refused.is_some() && !theirs);
            why.set_label(&refused.map(|(_, why)| why).unwrap_or_default());
        });
        look();
        let again = || {
            let look = look.clone();
            move || look()
        };
        let [near, found, asking, refused, joined] = [again(), again(), again(), again(), again()];
        let following = vec![
            follow(engine.connect.around(), move |_| near()),
            follow(engine.sharing.found(), move |_| found()),
            follow(engine.sharing.asking(), move |_| asking()),
            follow(engine.sharing.refused(), move |_| refused()),
            follow(engine.sharing.joined(), move |_| joined()),
        ];
        Some(Self { widget, _following: following })
    }
}
