//! Back up settings, and Restore settings: a file that Seiðr for Android reads too.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::connect::json::Value;
use seidr_core::synced::backup::{Backup, Here, MAX_FILE};
use seidr_engine::Engine;
use seidr_i18n::tr;

use super::{Part, Preferences, Shown, link};
use crate::{
    backend,
    outside::{self, background},
    smart::words,
    window::Window,
};

/// What only the app keeps, as `seidr_engine::backup::HERE` has the rest: what's in the file for it, and putting that back.
struct Ours {
    name: &'static str,
    get: fn(&Window, &Engine) -> bool,
    put: fn(&Window, &adw::Application, &Engine, bool),
}

const OURS: [Ours; 3] = [
    Ours { name: "keep_awake", get: |w, _| w.state().keep_awake(), put: |w, _, _, on| w.state().set_keep_awake(on) },
    Ours {
        name: "plays_in_background",
        get: |_, e| background::carries_on(e),
        put: |_, app, e, on| background::set_carries_on(app, e, on),
    },
    Ours {
        name: "menu_bar_icon",
        get: |_, e| outside::shows_icon(e),
        put: |_, app, e, on| {
            if on != outside::shows_icon(e) {
                outside::show_icon(app, e, on);
            }
        },
    },
];
/// By itself: the desktop may ask, or say no.
const RUNS: &str = "runs_in_background";

pub fn fill(preferences: &Rc<Preferences>, window: &Window) {
    let save_row = link(tr!(backup_save), tr!(backup_save_hint), "document-save-symbolic");
    save_row.connect_activated(glib::clone!(
        #[weak]
        preferences,
        #[weak]
        window,
        move |_| _ = glib::spawn_future_local(async move {
            if let Some(said) = save(&window).await {
                preferences.dialog.add_toast(adw::Toast::new(said));
            }
        })
    ));
    let restore_row = link(tr!(backup_restore), tr!(backup_restore_hint), "document-revert-symbolic");
    restore_row.connect_activated(glib::clone!(
        #[weak]
        preferences,
        #[weak]
        window,
        move |_| _ = glib::spawn_future_local(async move {
            match open(&window).await {
                Ok(Some(found)) => ask(&preferences, &window, found),
                Ok(None) => {}
                Err(()) => preferences.dialog.add_toast(adw::Toast::new(tr!(backup_unreadable))),
            }
        })
    ));
    preferences.add(Part::Backup, &save_row, Shown::Advanced);
    preferences.add(Part::Backup, &restore_row, Shown::Advanced);
}

fn changed_their_mind(e: &glib::Error) -> bool {
    e.matches(gtk::DialogError::Dismissed) || e.matches(gtk::DialogError::Cancelled)
}

/// What to say of it, unless they changed their mind.
async fn save(window: &Window) -> Option<&'static str> {
    let today = glib::DateTime::now_local().and_then(|now| now.format("%Y-%m-%d")).unwrap_or_default();
    let name = format!("seidr-settings-{today}.json");
    let files = gtk::FileDialog::builder().title(tr!(backup_save)).initial_name(name).modal(true).build();
    let to = match files.save_future(Some(window)).await {
        Ok(file) => file,
        Err(e) if changed_their_mind(&e) => return None,
        Err(e) => {
            glib::g_warning!("seidr", "can't choose where to save: {e}");
            return Some(tr!(backup_failed));
        }
    };
    let engine = backend::engine().ok()?;
    let ours = OURS.iter().map(|s| (s.name, (s.get)(window, &engine))).chain([(RUNS, background::runs(&engine))]);
    let more: Here = ours.map(|(name, on)| (name.to_owned(), Value::bool(on))).collect();
    let Some(text) = engine.back_up(more).await else { return Some(tr!(backup_failed)) };
    let flags = gio::FileCreateFlags::REPLACE_DESTINATION;
    Some(match to.replace_contents_future(text.into_bytes(), None, false, flags).await {
        Ok(_) => tr!(backup_saved),
        Err((_, e)) => {
            glib::g_warning!("seidr", "the settings can't be saved: {e}");
            tr!(backup_failed)
        }
    })
}

/// None if they changed their mind.
async fn open(window: &Window) -> Result<Option<Backup>, ()> {
    let filter = gtk::FileFilter::new();
    filter.add_mime_type("application/json");
    filter.add_suffix("json");
    let files = gtk::FileDialog::builder().title(tr!(backup_restore)).default_filter(&filter).modal(true).build();
    let file = match files.open_future(Some(window)).await {
        Ok(file) => file,
        Err(e) if changed_their_mind(&e) => return Ok(None),
        Err(e) => {
            glib::g_warning!("seidr", "can't choose a file: {e}");
            return Err(());
        }
    };
    let size = file
        .query_info_future(gio::FILE_ATTRIBUTE_STANDARD_SIZE, gio::FileQueryInfoFlags::NONE, glib::Priority::DEFAULT)
        .await
        .map_err(|e| glib::g_warning!("seidr", "that file can't be looked at: {e}"))?
        .size();
    if usize::try_from(size).is_ok_and(|size| size > MAX_FILE) {
        return Err(());
    }
    let (bytes, _) =
        file.load_bytes_future().await.map_err(|e| glib::g_warning!("seidr", "that file can't be read: {e}"))?;
    let found = std::str::from_utf8(&bytes).ok().and_then(Backup::read);
    found.map(Some).ok_or(())
}

fn ask(preferences: &Rc<Preferences>, window: &Window, found: Backup) {
    let day = glib::DateTime::from_unix_local(found.at / 1000).ok();
    let day = day.and_then(|d| jiff::civil::Date::new(d.year() as i16, d.month() as i8, d.day_of_month() as i8).ok());
    let dialog = adw::AlertDialog::builder()
        .heading(tr!(backup_ask))
        .body(tr!(backup_ask_text, date = day.map(words::date).unwrap_or_default()))
        .default_response("restore")
        .close_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", tr!(common_cancel)), ("restore", tr!(smart_restore))]);
    dialog.set_response_appearance("restore", adw::ResponseAppearance::Suggested);
    dialog.connect_response(
        Some("restore"),
        glib::clone!(
            #[weak]
            preferences,
            #[weak]
            window,
            move |_, _| {
                let found = found.clone();
                glib::spawn_future_local(async move {
                    if restore(&window, &found).await {
                        // Its switches show how things were when it opened.
                        preferences.dialog.close();
                        window.toasts().say(tr!(backup_restored));
                    }
                });
            }
        ),
    );
    dialog.present(Some(&preferences.dialog));
}

async fn restore(window: &Window, found: &Backup) -> bool {
    let Ok(engine) = backend::engine() else { return false };
    if !engine.restore(found).await {
        return false;
    }
    if let Some(app) = window.application().and_downcast::<adw::Application>() {
        for s in &OURS {
            if let Some(on) = found.on(s.name) {
                (s.put)(window, &app, &engine, on);
            }
        }
        if let Some(on) = found.on(RUNS).filter(|on| *on != background::runs(&engine)) {
            background::set_runs(&app, &engine, on).await;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, fs, path::Path};

    use super::{OURS, RUNS};

    /// Every switch in Settings, by its title, and its name in the file. One that follows its person has theirs.
    const KEPT: &[(&str, &str)] = &[
        ("settings_keep_awake", "keep_awake"),
        ("settings_plays_in_background", "plays_in_background"),
        ("settings_tray", "menu_bar_icon"),
        ("settings_run_in_background", RUNS),
        ("settings_replay_gain", "replay_gain"),
        ("settings_save_mobile_data", "save_mobile_data"),
        ("settings_pause_others", "pause_for_others"),
        ("settings_one_queue", "one_queue"),
        ("settings_anyone_plays", "anyone_plays"),
        ("settings_connect_port", "connect_port"),
        ("settings_near", "near"),
        ("accounts_ask", "ask_who"),
        ("settings_report_problems", "reporting"),
        ("downloads_wifi_only", "wifi_only"),
        ("vissettings_track_info", "vis_info"),
        ("vissettings_performance", "vis_stats"),
        ("vissettings_quality_first", "vis_quality_first"),
        ("settings_theme_here", seidr_engine::backup::THEME_HERE),
        ("settings_lyrics_lookup", "lyrics_lookup"),
        ("settings_advanced", "advanced_settings"),
        ("settings_others_private", "others_private_playlists"),
        ("settings_hide_bad", "hide_bad_playlists"),
        ("kids_hide_lists", "hide_kids_playlists"),
    ];
    /// In the file with no switch in Settings: the visualiser's lists, and what Library and Home remember.
    const ELSEWHERE: &[&str] = &["vis_loved", "vis_hidden"];

    fn titles(dir: &Path, found: &mut BTreeSet<String>) {
        for f in fs::read_dir(dir).expect("the source").flatten().map(|f| f.path()) {
            if f.is_dir() {
                titles(&f, found);
                continue;
            }
            // Made-up rows to look at, and this.
            if f.ends_with("gallery.rs") || f.ends_with("preferences/backup.rs") {
                continue;
            }
            let text = fs::read_to_string(&f).unwrap_or_default();
            for (at, _) in text.match_indices("switch(") {
                let after = text[at + 7..].trim_start();
                if let Some(name) = after.strip_prefix("tr!(").and_then(|t| t.split([',', ')']).next()) {
                    found.insert(name.trim().to_owned());
                }
            }
            // The ones made in another way.
            for made in ["let title = tr!(", "port.set_title(tr!(", "            title: tr!("] {
                let after = text.split(made).skip(1).filter_map(|t| t.split(')').next());
                if made.contains("port")
                    || f.ends_with("preferences/lists.rs")
                    || f.ends_with("preferences/playback.rs")
                {
                    found.extend(after.map(str::to_owned));
                }
            }
        }
    }

    #[test]
    fn every_switch_in_settings_is_in_the_file() {
        let mut found = BTreeSet::new();
        titles(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
        let listed: BTreeSet<_> = KEPT.iter().map(|(title, _)| (*title).to_owned()).collect();
        assert_eq!(found, listed, "a new switch has to be saved and put back, and be in KEPT");

        let here = seidr_engine::backup::HERE.iter().map(|s| s.name).chain(OURS.iter().map(|s| s.name));
        let known: BTreeSet<_> = here.chain([RUNS, seidr_engine::backup::THEME_HERE]).collect();
        let file = include_str!("../../../../vectors/notes/settings-file.json");
        let file = seidr_core::synced::backup::Backup::read(file).expect("one");
        for (title, name) in KEPT {
            assert!(known.contains(name) || file.set.contains_key(*name), "{title} is {name}, which nothing saves");
        }
        for name in known {
            assert!(KEPT.iter().any(|(_, n)| *n == name) || ELSEWHERE.contains(&name), "{name} isn't said here");
            assert!(file.here.contains_key(name), "{name} isn't in vectors/notes/settings-file.json");
        }
    }
}
