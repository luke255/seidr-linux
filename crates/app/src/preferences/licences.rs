//! Open-source licences: Seiðr's own, then everything it's made with. Each opens the text of its licence.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::{licences::flowing, links};
use seidr_i18n::tr;

use super::Preferences;
use crate::{config, window};

const LGPL: &str = "LGPL-2.1.txt";
/// What the desktop's runtime brings.
const RUNTIME: [(&str, &str); 3] =
    [("GTK", "The GTK Team"), ("libadwaita", "Purism, the GNOME Project"), ("GStreamer", "The GStreamer Team")];

/// Which `build-aux/projectm-module.yml` says.
const PROJECTM: &str = "projectM 4.1.8";

/// What `build-aux/licences.py` writes: name, version, licence, whose, and which of the texts.
#[derive(serde::Deserialize)]
struct Crates {
    crates: Vec<(String, String, String, String, Vec<usize>)>,
    texts: Vec<String>,
}

fn bundled(name: &str) -> String {
    let path = format!("{}/licences/{name}", config::RESOURCES);
    let bytes = gio::resources_lookup_data(&path, gio::ResourceLookupFlags::NONE);
    bytes.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
}

fn list() -> gtk::ListBox {
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).valign(gtk::Align::Start).build();
    list.add_css_class("boxed-list");
    list
}

pub fn page(preferences: &Rc<Preferences>) -> adw::NavigationPage {
    let row = |name: &str, licence: &str, by: &str, text: Rc<dyn Fn() -> String>| {
        let hint = if by.is_empty() { licence.to_owned() } else { format!("{licence} · {by}") };
        let row = adw::ActionRow::builder().title(name).subtitle(hint).use_markup(false).activatable(true).build();
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let licence = licence.to_owned();
        row.connect_activated(glib::clone!(
            #[weak]
            preferences,
            move |_| preferences.open(&reading(&licence, &text()))
        ));
        row
    };
    let own = list();
    let gpl: Rc<dyn Fn() -> String> = Rc::new(|| include_str!("../../../../LICENSE").to_owned());
    let source = links::REPO.trim_start_matches("https://");
    own.append(&row("Seiðr", "GNU GPL 3.0", &format!("Luke Bradshaw · {source}"), gpl));
    let others = list();
    for (name, by) in RUNTIME {
        others.append(&row(name, "GNU LGPL 2.1", by, Rc::new(|| bundled(LGPL))));
    }
    // Unmodified, and a library of its own: its licence lets anybody put another in its place.
    others.append(&row(PROJECTM, "GNU LGPL 2.1", tr!(licences_projectm_by), Rc::new(|| bundled(LGPL))));
    // What the name on a shared picture is drawn in: `wrapped/wordmark.path` has those letters' outlines.
    others.append(&row(
        "Fraunces",
        "SIL Open Font License 1.1",
        "The Fraunces Project Authors",
        Rc::new(|| bundled("OFL-1.1.txt")),
    ));
    // Downloaded by whoever uses the visualiser, and never part of the app.
    for (name, by) in
        [(tr!(licences_presets), tr!(licences_presets_by)), (tr!(licences_textures), tr!(licences_textures_by))]
    {
        let hint = format!("{} · {by}", tr!(licences_shared_freely));
        others.append(&adw::ActionRow::builder().title(name).subtitle(hint).use_markup(false).build());
    }
    match serde_json::from_str::<Crates>(&bundled("crates.json")) {
        Ok(Crates { crates, texts }) => {
            let texts = Rc::new(texts);
            for (name, version, licence, by, which) in crates {
                let texts = texts.clone();
                let text = move || {
                    let texts: Vec<_> = which.iter().filter_map(|i| texts.get(*i)).map(String::as_str).collect();
                    texts.join("\n\n")
                };
                others.append(&row(&format!("{name} {version}"), &licence, &by, Rc::new(text)));
            }
        }
        Err(e) => glib::g_warning!("seidr", "the libraries' licences can't be read: {e}"),
    }
    let title = gtk::Label::builder().label(tr!(licences_includes)).xalign(0.0).margin_top(12).build();
    title.add_css_class("heading");
    let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    for edge in ["margin-top", "margin-bottom", "margin-start", "margin-end"] {
        all.set_property(edge, 12);
    }
    all.append(&own);
    all.append(&title);
    all.append(&others);
    window::simple_page(tr!(licences_title), &adw::HeaderBar::new(), &adw::Clamp::builder().child(&all).build())
}

fn reading(title: &str, text: &str) -> adw::NavigationPage {
    let label = gtk::Label::builder()
        .label(flowing(text))
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .xalign(0.0)
        .yalign(0.0)
        .build();
    for edge in ["margin-top", "margin-bottom", "margin-start", "margin-end"] {
        label.set_property(edge, 12);
    }
    let page = window::simple_page(title, &adw::HeaderBar::new(), &adw::Clamp::builder().child(&label).build());
    // The keyboard's there, to scroll and to copy from, and GTK takes that for choosing all of it.
    page.connect_shown(move |_| label.select_region(0, 0));
    page
}
