//! Home's invitation to a year they haven't opened yet. The whole card is the button.

use adw::prelude::*;
use seidr_core::{
    route::Route,
    wrapped::{
        Wrapped,
        scene::Scene,
        year::{CREAM, look},
    },
};
use seidr_i18n::tr;

use super::backdrop::SceneView;
use crate::theme::Argb;

fn css(c: Argb) -> String {
    let [_, r, g, b] = c.channels();
    format!("#{r:02x}{g:02x}{b:02x}")
}

pub fn banner(w: &Wrapped) -> gtk::Widget {
    let (year, title) = (i32::from(w.year), w.playlist.name.as_str());
    let look = look(year);
    let words = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .css_classes(["wrapped-banner-words"])
        .build();
    // Its colours are the year's, which no stylesheet has.
    let label = |text: &str, colour: Argb, class: &str| {
        let label = gtk::Label::builder()
            .wrap(true)
            .justify(gtk::Justification::Center)
            .css_classes([class])
            .use_markup(true)
            .label(format!("<span color=\"{}\">{}</span>", css(colour), gtk::glib::markup_escape_text(text)))
            .build();
        words.append(&label);
        label
    };
    label(title, look.lettering[0], "wrapped-banner-title");
    label(tr!(wrapped_year_in_music), CREAM, "wrapped-banner-line");
    let go = label(tr!(wrapped_go), look.ink, "wrapped-banner-go");
    go.set_halign(gtk::Align::Center);
    let pill = adw::Bin::builder().halign(gtk::Align::Center).css_classes(["wrapped-banner-pill"]).build();
    words.remove(&go);
    pill.set_child(Some(&go));
    words.append(&pill);
    tinted(&pill, look.loud());

    let over = gtk::Overlay::builder().child(&SceneView::new(Scene::Crossed, year, 12)).build();
    over.add_overlay(&words);
    over.set_measure_overlay(&words, true);
    let button = gtk::Button::builder()
        .child(&over)
        .css_classes(["wrapped-banner"])
        .overflow(gtk::Overflow::Hidden)
        .action_name("nav.open")
        .action_target(&Route::Playlist(w.playlist.id.clone()).to_string().to_variant())
        .build();
    button.update_property(&[gtk::accessible::Property::Label(&format!("{title}. {}", tr!(wrapped_year_in_music)))]);
    adw::Clamp::builder().maximum_size(560).tightening_threshold(560).child(&button).css_classes(["wrapped-banner-place"]).build().upcast()
}

/// A background in one of the year's colours.
fn tinted(widget: &impl IsA<gtk::Widget>, colour: Argb) {
    let class = format!("year-{}", css(colour).trim_start_matches('#'));
    super::story::rule(&class, &format!("background-color: {};", css(colour)));
    widget.add_css_class(&class);
}
