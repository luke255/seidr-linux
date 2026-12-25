//! Reporting, and whose playlists show: the kids', those of reports, and other people's.

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use seidr_core::{
    kids,
    names::is_bad_list,
    reports::Report,
    route::Route,
    server::model::Playlist,
    shelf::{self, Show},
};

use seidr_i18n::tr;

use super::{Part, Preferences, Shown, link, switch};
use crate::{backend, browse::follow, state::Kind, window::Window};

/// One of [`Show`]'s, there once the server has any of what it's about, or when it isn't as it was to begin with.
struct Which {
    part: Part,
    title: &'static str,
    hint: String,
    icon: &'static str,
    /// The switch hides them, rather than shows them.
    hides: bool,
    of: fn(&mut Show) -> &mut bool,
    is: fn(&Playlist, &str) -> bool,
}

fn add(preferences: &Rc<Preferences>, which: Which) {
    let Ok(engine) = backend::engine() else { return };
    let Which { part, title, hint, icon, hides, of, is } = which;
    let row = switch(title, &hint, icon);
    preferences.add(part, &row, Shown::Advanced);
    let shown = *of(&mut engine.library.show());
    row.set_active(shown != hides);
    row.connect_active_notify(move |row| {
        if let Ok(engine) = backend::engine() {
            let mut show = engine.library.show();
            *of(&mut show) = row.is_active() != hides;
            engine.library.set_show(show);
        }
    });
    let hide = preferences.hider();
    let look = Rc::new(move |row: &adw::SwitchRow| {
        let Ok(engine) = backend::engine() else { return };
        let any = engine.listing.now().is_some_and(|l| l.playlists.iter().any(|p| is(p, &l.who.login.username)));
        hide(row.upcast_ref(), any || row.is_active() != hides);
    });
    look(&row);
    let again = look.clone();
    row.connect_active_notify(move |row| again(row));
    let weak = row.downgrade();
    let again = Rc::new(move || {
        if let (Some(row), Ok(engine)) = (weak.upgrade(), backend::engine()) {
            // Another device may have switched it.
            row.set_active(*of(&mut engine.library.show()) != hides);
            look(&row);
        }
    });
    let news = again.clone();
    preferences.keep(follow(engine.listing.watch(), move |_| again()));
    preferences.keep(follow(engine.synced.news(), move |_| news()));
}

/// The kids', which go in their part.
pub fn hide_kids(preferences: &Rc<Preferences>) {
    let hint =
        tr!(settings_hide_lists_hint, first = kids::APPROVED, second = kids::SAFE_TITLES, third = kids::SAFE_ART);
    add(
        preferences,
        Which {
            part: Part::KidsAndGuests,
            title: tr!(kids_hide_lists),
            hint,
            icon: "view-conceal-symbolic",
            hides: true,
            of: |show| &mut show.kids,
            is: |p, _| kids::is_kids_list(&p.name),
        },
    );
}

pub fn fill(preferences: &Rc<Preferences>) {
    if preferences.state.kind() != Some(Kind::GrownUp) {
        return;
    }
    add(
        preferences,
        Which {
            part: Part::Library,
            title: tr!(settings_others_private),
            hint: tr!(settings_others_private_hint).to_owned(),
            icon: "system-lock-screen-symbolic",
            hides: false,
            of: |show| &mut show.others_private,
            is: |p, me| !p.public && shelf::is_others(p, me),
        },
    );
    let deleted = link(tr!(deleted_playlists), tr!(deleted_playlists_summary), "user-trash-symbolic");
    deleted.connect_activated(glib::clone!(
        #[weak(rename_to = dialog)]
        preferences.dialog,
        move |row| {
            let window = row.root().and_downcast::<Window>();
            dialog.close();
            if let Some(window) = window {
                window.open(&Route::DeletedPlaylists);
            }
        }
    ));
    preferences.add(Part::Library, &deleted, Shown::Advanced);
    let Ok(engine) = backend::engine() else { return };
    let row = switch(tr!(settings_report_problems), tr!(settings_report_problems_hint), "dialog-warning-symbolic");
    row.set_active(engine.reports.now().on);
    row.connect_active_notify(|row| {
        if let Ok(engine) = backend::engine() {
            engine.reports.set_on(row.is_active());
        }
    });
    preferences.add(Part::Reporting, &row, Shown::Advanced);
    let [songs, art, lyrics] = Report::ALL.map(Report::list);
    let (weak, row) = (Rc::downgrade(preferences), row.downgrade());
    preferences.keep(follow(engine.reports.watch(), move |now| {
        let (Some(preferences), Some(row)) = (weak.upgrade(), row.upgrade()) else { return };
        // Signing in may have switched it on a moment ago.
        if row.is_active() != now.on {
            row.set_active(now.on);
        }
        let mut said = tr!(settings_report_info, songs = songs, art = art, lyrics = lyrics);
        let missing: Vec<_> = Report::ALL.into_iter().filter(|k| !now.can(*k)).map(Report::list).collect();
        if now.on && now.listed && !missing.is_empty() {
            said = format!("{said} {}", tr!(settings_report_missing, playlists = missing.join(", ")));
        }
        preferences.groups[Part::Reporting as usize].set_description(Some(&glib::markup_escape_text(&said)));
    }));
    add(
        preferences,
        Which {
            part: Part::Reporting,
            title: tr!(settings_hide_bad),
            hint: tr!(settings_hide_lists_hint, first = songs, second = art, third = lyrics),
            icon: "view-conceal-symbolic",
            hides: true,
            of: |show| &mut show.bad,
            is: |p, _| is_bad_list(&p.name),
        },
    );
}
