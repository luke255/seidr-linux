//! What Seiðr itself has to say, in Home's Featured section until it's been read. It comes with the app: nothing is fetched.
//! What Android has to say is its own (`Announcements.kt`).

use adw::prelude::*;
use seidr_core::{featured::Audience, links};
use seidr_i18n::tr;

use crate::window::Window;

/// Something to say. `id` is kept when it's read, so never change one, or use it again, here or on Android: they share them.
pub struct Announcement {
    pub id: &'static str,
    pub title: fn() -> &'static str,
    pub text: fn() -> &'static str,
    pub audience: Audience,
    pub link: Option<&'static str>,
}

/// Every one, newest first. To make one: its words (`po/README.md`), and a line here.
pub const ALL: &[Announcement] = &[Announcement {
    id: "hello",
    title: || tr!(settings_say_hello),
    text: || tr!(news_hello_text),
    audience: Audience { admins: true, kids: false, had_before: None, until: None },
    link: Some(links::SAY_HELLO),
}];

/// Those with these ids, as it's an older version that has more.
pub fn of(ids: &[String]) -> Vec<&'static Announcement> {
    ALL.iter().filter(|a| ids.iter().any(|id| id == a.id)).collect()
}

/// Closed, they've been read: then `read`.
pub fn show(window: &Window, news: &[&'static Announcement], read: impl Fn() + 'static) {
    let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18).build();
    for a in news {
        let one = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
        for (text, class) in [((a.title)(), "heading"), ((a.text)(), "body")] {
            one.append(&gtk::Label::builder().label(text).wrap(true).xalign(0.0).css_classes([class]).build());
        }
        if let Some(link) = a.link {
            let link = gtk::LinkButton::builder().uri(link).label(tr!(news_open)).halign(gtk::Align::Start).build();
            one.append(&link);
        }
        all.append(&one);
    }
    let dialog = adw::AlertDialog::builder()
        .heading(tr!(news_title))
        .extra_child(&all)
        .default_response("close")
        .close_response("close")
        .build();
    dialog.add_response("close", tr!(common_close));
    dialog.connect_response(None, move |_, _| read());
    dialog.present(Some(window));
}
