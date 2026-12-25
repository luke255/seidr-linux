//! Playback: even out volume, saving data, and pausing for other apps. All are this computer's, whoever's using it.

use std::cell::Cell;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::glib;
use seidr_engine::Engine;
use seidr_i18n::tr;

use super::{Part, Preferences, Shown, link, switch};
use crate::{backend, outside, state::Kind};

pub fn fill(preferences: &Preferences) {
    let awake = switch(tr!(settings_keep_awake), tr!(settings_keep_awake_hint), "display-brightness-symbolic");
    preferences.state.bind_property("keep-awake", &awake, "active").sync_create().bidirectional().build();
    preferences.add(Part::Playback, &awake, Shown::Advanced);
    let Ok(engine) = backend::engine() else { return };
    if preferences.state.kind() != Some(Kind::Guest) {
        let downloads =
            link(tr!(settings_downloads_storage), tr!(settings_downloads_storage_hint), "folder-download-symbolic");
        downloads.connect_activated(glib::clone!(
            #[weak(rename_to = dialog)]
            preferences.dialog,
            move |_| {
                dialog.close();
                if let Some(app) = gtk::gio::Application::default() {
                    app.activate_action("open-downloads", None);
                }
            }
        ));
        preferences.add(Part::Playback, &downloads, Shown::Always);
    }
    preferences.add(Part::Playback, &even_out(&engine), Shown::Advanced);
    preferences.add(Part::Playback, &save_data(&engine), Shown::Advanced);
    preferences.add(Part::Playback, &in_background(&engine), Shown::Advanced);
    preferences.add(Part::Playback, &runs(&engine), Shown::Advanced);
    let others = switch(tr!(settings_pause_others), tr!(settings_pause_others_hint), "media-playback-pause-symbolic");
    others.set_active(engine.sound.pauses_for_others());
    let engine = Rc::downgrade(&engine);
    others.connect_active_notify(move |row| with(&engine, |e| e.sound.set_pause_for_others(row.is_active())));
    preferences.add(Part::Playback, &others, Shown::Advanced);
}

fn with(engine: &Weak<Engine>, f: impl FnOnce(&Engine)) {
    if let Some(engine) = engine.upgrade() {
        f(&engine);
    }
}

fn even_out(engine: &Rc<Engine>) -> adw::SwitchRow {
    let row = switch(tr!(settings_replay_gain), tr!(settings_replay_gain_hint), "audio-volume-high-symbolic");
    // Set while the switch follows what's in effect, which isn't the user choosing.
    let following = Rc::new(Cell::new(false));
    let mut levels = engine.evenly.watch();
    let engine = Rc::downgrade(engine);
    row.connect_active_notify(glib::clone!(
        #[strong]
        following,
        move |row| {
            if !following.get() {
                with(&engine, |e| e.evenly.choose(row.is_active()));
            }
        }
    ));
    let weak = row.downgrade();
    glib::spawn_future_local(async move {
        loop {
            let now = *levels.borrow_and_update();
            let Some(row) = weak.upgrade() else { return };
            following.set(true);
            row.set_active(now.on);
            following.set(false);
            let mut said = vec![tr!(settings_replay_gain_hint).to_string()];
            if let Some(tagged) = now.tagged {
                said.push(tr!(settings_replay_gain_coverage, percent = (tagged * 100.0).round() as u32).to_string());
                if !now.chosen {
                    said.push(tr!(settings_replay_gain_auto).to_string());
                }
            }
            row.set_subtitle(&said.join(" "));
            drop(row);
            if levels.changed().await.is_err() {
                return;
            }
        }
    });
    row
}

fn save_data(engine: &Rc<Engine>) -> adw::SwitchRow {
    let row = switch(tr!(settings_save_mobile_data), tr!(settings_save_mobile_data_hint), "network-cellular-symbolic");
    row.set_active(engine.sound.quality.save());
    // Only worth asking the server while it matters.
    let check = |e: &Engine| {
        if let Ok(client) = e.client()
            && e.sound.quality.save()
        {
            e.sound.quality.check(&client);
        }
    };
    let say = |e: &Engine, row: &adw::SwitchRow| {
        let cant = row.is_active() && e.client().is_ok_and(|c| e.sound.quality.can(&c) == Some(false));
        row.set_subtitle(if cant { tr!(settings_mobile_unsupported) } else { tr!(settings_save_mobile_data_hint) });
    };
    check(engine);
    let mut answers = engine.sound.quality.answers();
    let engine = Rc::downgrade(engine);
    row.connect_active_notify(glib::clone!(
        #[strong]
        engine,
        move |row| with(&engine, |e| {
            e.sound.quality.set_save(row.is_active());
            check(e);
            say(e, row);
        })
    ));
    let weak = row.downgrade();
    glib::spawn_future_local(async move {
        loop {
            answers.borrow_and_update();
            let Some(row) = weak.upgrade() else { return };
            with(&engine, |e| say(e, &row));
            drop(row);
            if answers.changed().await.is_err() {
                return;
            }
        }
    });
    row
}

/// Seiðr itself, from logging in. It's put back if the desktop won't have it.
fn runs(engine: &Rc<Engine>) -> adw::SwitchRow {
    let row = switch(
        tr!(settings_run_in_background),
        tr!(settings_run_in_background_hint),
        "preferences-system-time-symbolic",
    );
    row.set_active(outside::runs(engine));
    let weak = Rc::downgrade(engine);
    row.connect_active_notify(move |row| {
        let (Some(engine), Some(app)) =
            (weak.upgrade(), gtk::gio::Application::default().and_downcast::<adw::Application>())
        else {
            return;
        };
        let (on, row) = (row.is_active(), row.downgrade());
        if on == outside::runs(&engine) {
            return;
        }
        glib::spawn_future_local(async move {
            if !outside::set_runs(&app, &engine, on).await
                && let Some(row) = row.upgrade()
            {
                row.set_active(false);
                row.set_subtitle(tr!(settings_background_refused));
            }
        });
    });
    row
}

fn in_background(engine: &Rc<Engine>) -> adw::SwitchRow {
    let title = tr!(settings_plays_in_background);
    let row = switch(title, tr!(settings_plays_in_background_hint), "window-close-symbolic");
    row.set_active(outside::carries_on(engine));
    let weak = Rc::downgrade(engine);
    row.connect_active_notify(move |row| {
        with(&weak, |e| {
            if let Some(app) = gtk::gio::Application::default().and_downcast::<adw::Application>() {
                outside::set_carries_on(&app, e, row.is_active());
            }
        });
    });
    // Why closing the window stops the music all the same, until it's been allowed.
    if !outside::can_carry_on(engine) {
        row.set_subtitle(tr!(settings_background_refused));
        let (weak, engine) = (row.downgrade(), engine.clone());
        glib::spawn_future_local(async move {
            if outside::ask_again(&engine).await
                && let Some(row) = weak.upgrade()
            {
                row.set_subtitle(tr!(settings_plays_in_background_hint));
            }
        });
    }
    row
}
