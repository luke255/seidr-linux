//! On an album's or playlist's page, while anybody else is playing from it: who, and what. Pressing it says everything.

use std::rc::Rc;

use gtk::prelude::*;
use seidr_engine::listening::{Listener, Others};
use seidr_i18n::tr;

use super::{bars::Bars, details, dim, label, line};
use crate::browse::line::dotted;

/// Which of the others a page is about.
pub type Which = Rc<dyn Fn(&Others) -> Vec<Listener>>;

pub struct Strip {
    pub widget: gtk::Button,
    bars: Bars,
    who: gtk::Label,
    what: gtk::Label,
}

impl Strip {
    pub fn new(which: Which) -> Self {
        let (bars, who, what) = (Bars::new(16), label(&["heading"]), label(&["caption", "dimmed"]));
        let words = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(3).hexpand(true).build();
        words.append(&who);
        words.append(&what);
        let all = gtk::Box::builder().spacing(12).build();
        all.append(&bars);
        all.append(&words);
        all.append(&gtk::Image::builder().icon_name("go-next-symbolic").css_classes(["dimmed"]).build());
        let widget = gtk::Button::builder().child(&all).visible(false).css_classes(["listening-strip"]).build();
        // Its own words would win over a label given to it.
        widget.reset_relation(gtk::AccessibleRelation::LabelledBy);
        widget.update_property(&[gtk::accessible::Property::Label(tr!(home_listening))]);
        widget.connect_clicked(move |widget| details(widget, which.clone()));
        Self { widget, bars, who, what }
    }

    pub fn show(&self, listeners: &[Listener], others: &Others) {
        self.widget.set_visible(!listeners.is_empty());
        let Some(first) = listeners.first() else { return };
        self.bars.set_playing(listeners.iter().any(|l| !l.paused));
        let (who, song) = (line(listeners), others.song(first));
        let what = song.map(|s| dotted([s.title.as_str(), s.artist_line()])).unwrap_or_default();
        self.widget.update_property(&[gtk::accessible::Property::Description(&dotted([who.as_str(), &what]))]);
        self.who.set_label(&who);
        self.what.set_label(&what);
        self.what.set_visible(!what.is_empty());
        dim(&self.what, song.is_some_and(|s| s.locked));
    }
}
