//! "Report a problem" in a song's menu, and what came of it. Not for a kid or the guest.

use gtk::{gio, glib, prelude::*};
use seidr_core::reports::Report;
use seidr_engine::reports::Said;
use seidr_i18n::tr;

use crate::{accounts::words, backend, window::Window};

fn name(kind: Report) -> &'static str {
    match kind {
        Report::Song => "song",
        Report::Art => "art",
        Report::Lyrics => "lyrics",
    }
}

/// The end of a song's menu, while reporting's on. `key` is what the menu's other entries are given.
pub fn end(menu: &gio::Menu, song: &str, key: &str) {
    if let Some(entry) = entry(song, key) {
        let part = gio::Menu::new();
        part.append_item(&entry);
        menu.append_section(None, &part);
    }
}

fn entry(song: &str, key: &str) -> Option<gio::MenuItem> {
    let now = backend::engine().ok()?.reports.now();
    if !now.on {
        return None;
    }
    let kinds = gio::Menu::new();
    for kind in Report::ALL {
        let label = match (kind, now.has(kind, song)) {
            _ if !now.can(kind) => {
                // With an action that isn't there, it's greyed.
                kinds.append(Some(&tr!(menu_report_no_playlist, playlist = kind.list())), Some("song.report-none"));
                continue;
            }
            (Report::Song, false) => tr!(menu_report_bad_song),
            (Report::Art, false) => tr!(menu_report_bad_art),
            (Report::Lyrics, false) => tr!(menu_report_bad_lyrics),
            (Report::Song, true) => tr!(menu_report_undo_song),
            (Report::Art, true) => tr!(menu_report_undo_art),
            (Report::Lyrics, true) => tr!(menu_report_undo_lyrics),
        };
        let entry = gio::MenuItem::new(Some(label), None);
        entry.set_action_and_target_value(Some(&format!("song.report-{}", name(kind))), Some(&key.to_variant()));
        kinds.append_item(&entry);
    }
    Some(gio::MenuItem::new_submenu(Some(tr!(menu_report_a_problem)), &kinds))
}

/// The names of the actions, for whatever answers to the menu.
pub fn actions() -> impl Iterator<Item = (String, Report)> {
    Report::ALL.into_iter().map(|kind| (format!("report-{}", name(kind)), kind))
}

pub fn toggle(window: &Window, kind: Report, song: &str) {
    let Ok(engine) = backend::engine() else { return };
    let (reports, song) = (engine.reports.clone(), song.to_owned());
    let done = engine.spawn(async move { reports.toggle(kind, &song).await });
    let window = window.downgrade();
    glib::spawn_future_local(async move {
        let said = done.await;
        let Some(window) = window.upgrade() else { return };
        let list = kind.list();
        window.toasts().say(&match said {
            Said::Reported => match kind {
                Report::Song => tr!(report_song_reported),
                Report::Art => tr!(report_art_reported),
                Report::Lyrics => tr!(report_lyrics_reported),
            }
            .to_owned(),
            Said::TakenBack => tr!(report_removed, playlist = list),
            Said::Waits => tr!(report_queued, playlist = list),
            Said::NoList => tr!(report_no_playlist, playlist = list),
            Said::Conflict => tr!(report_conflict, playlist = list),
            Said::Failed(why) => tr!(report_failed, playlist = list, error = words(&why)),
        });
    });
}
