//! Back up settings, and Restore settings: a file that Seiðr for Android reads too.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::connect::json::Value;
use seidr_core::synced::backup::{Backup, Here, MAX_FILE};
use seidr_i18n::tr;

use super::{Part, Preferences, Shown, link};
use crate::{backend, outside::background, smart::words, window::Window};

// What only the app keeps.
const KEEP_AWAKE: &str = "keep_awake";
const CARRIES_ON: &str = "plays_in_background";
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
    preferences.add(Part::About, &save_row, Shown::Advanced);
    preferences.add(Part::About, &restore_row, Shown::Advanced);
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
    let more = Here::from([
        (KEEP_AWAKE.to_owned(), Value::bool(window.state().keep_awake())),
        (CARRIES_ON.to_owned(), Value::bool(background::carries_on(&engine))),
        (RUNS.to_owned(), Value::bool(background::runs(&engine))),
    ]);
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
    if let Some(on) = found.on(KEEP_AWAKE) {
        window.state().set_keep_awake(on);
    }
    if let Some(app) = window.application().and_downcast::<adw::Application>() {
        if let Some(on) = found.on(CARRIES_ON) {
            background::set_carries_on(&app, &engine, on);
        }
        // The desktop may ask, or say no.
        if let Some(on) = found.on(RUNS).filter(|on| *on != background::runs(&engine)) {
            background::set_runs(&app, &engine, on).await;
        }
    }
    true
}
