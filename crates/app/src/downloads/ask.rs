//! What's said and asked wherever somebody is: that there's no room left, and whether to delete a lot of songs the server
//! has lost (the rule's in `seidr_core::sync`). In the window if there is one, or as a notification.

use std::cell::RefCell;
use std::collections::BTreeSet;

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::sync::{Answer, Held};
use seidr_core::wrapped;
use seidr_engine::Engine;
use seidr_engine::accounts::Stage;
use seidr_engine::downloads::{Shown, Stuck};
use seidr_i18n::tr;

use crate::{backend, window::Window};

const STORAGE: &str = "storage";
const QUESTION: &str = "downloads-question";

thread_local! {
    /// The songs last asked about, here or in a notification. Closing the question isn't an answer, but it isn't put
    /// again until a window opens or they've changed.
    static ASKED: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
}

/// For as long as the app runs, window or not.
pub fn start(app: &adw::Application, engine: &Engine) {
    let mut news = engine.downloads.watch();
    let app = app.downgrade();
    glib::spawn_future_local(async move {
        // Not known at first: one may be left from the last time it ran.
        let mut full = None;
        loop {
            let now = news.borrow_and_update().clone();
            let Some(app) = backend::still(&app) else { return };
            let need = if let Some(Stuck::Full(need)) = now.stuck { Some(need) } else { None };
            if let Some(need) = need.filter(|_| full != Some(true)) {
                let n = gio::Notification::new(tr!(notif_storage_title));
                n.set_body(Some(&tr!(notif_storage_text, megabytes = need / 1_000_000)));
                n.set_default_action("app.open-downloads");
                app.send_notification(Some(STORAGE), &n);
            } else if need.is_none() && full != Some(false) {
                app.withdraw_notification(STORAGE);
            }
            full = Some(need.is_some());
            look(&app, &now);
            drop(app);
            if news.changed().await.is_err() {
                return;
            }
        }
    });
}

/// There's a window: a question that was put in a notification, or closed, is asked in it.
pub fn attend(window: &Window) {
    let Ok(engine) = backend::engine() else { return };
    ASKED.take();
    let mut stage = engine.accounts.watch();
    drop(engine);
    let window = window.downgrade();
    glib::spawn_future_local(async move {
        // Now, as somebody may be in already; then whenever that changes: not over the picker, or a code.
        loop {
            let app = window.upgrade().and_then(|w| w.application()).and_downcast::<adw::Application>();
            let (Some(app), Ok(engine)) = (app, backend::engine()) else { return };
            look(&app, &engine.downloads.shown());
            drop((app, engine));
            if stage.changed().await.is_err() {
                return;
            }
        }
    });
}

/// What there is to ask, if anybody here can answer.
fn question(now: &Shown) -> Option<&Held> {
    now.held.as_ref().filter(|h| h.answer.is_none() && !h.songs.is_empty())
}

fn look(app: &adw::Application, now: &Shown) {
    let Some(held) = question(now) else {
        app.withdraw_notification(QUESTION);
        ASKED.take();
        return;
    };
    if ASKED.with_borrow(|a| *a == held.songs) {
        return;
    }
    let Ok(engine) = backend::engine() else { return };
    let (stage, login) = {
        let accounts = engine.accounts.watch();
        let now = accounts.borrow();
        (now.stage.clone(), engine.in_use().borrow().now().map(|w| w.login.clone()))
    };
    // A kid or a guest isn't asked: it waits a day instead.
    if login.is_none_or(|l| l.is_limited()) {
        return;
    }
    let Some(window) = app.windows().into_iter().find_map(|w| w.downcast::<Window>().ok()) else {
        let n = gio::Notification::new(&tr!(downloads_ask_title, count = held.songs.len()));
        n.set_body(Some(&words(held)));
        n.set_default_action("app.open-downloads");
        app.send_notification(Some(QUESTION), &n);
        ASKED.set(held.songs.clone());
        return;
    };
    if stage != Stage::App {
        return;
    }
    if let Some(open) = window.visible_dialog() {
        // One at a time.
        let app = app.downgrade();
        open.connect_closed(move |_| {
            let app = app.clone();
            glib::idle_add_local_once(move || {
                if let (Some(app), Ok(engine)) = (app.upgrade(), backend::engine()) {
                    look(&app, &engine.downloads.shown());
                }
            });
        });
        return;
    }
    app.withdraw_notification(QUESTION);
    ASKED.set(held.songs.clone());
    put(&window, held);
}

fn words(held: &Held) -> String {
    let names: Vec<_> = held.from.iter().map(|n| wrapped::display_name(n)).collect();
    let from = (!held.from.is_empty()).then(|| tr!(downloads_ask_from, names = names.join(", ")));
    [Some(tr!(downloads_ask_text).to_owned()), from].into_iter().flatten().collect::<Vec<_>>().join("\n\n")
}

fn put(window: &Window, held: &Held) {
    let dialog = adw::AlertDialog::builder()
        .heading(tr!(downloads_ask_title, count = held.songs.len()))
        .body(words(held))
        .default_response("keep")
        .close_response("later")
        .build();
    dialog.add_responses(&[("keep", tr!(downloads_ask_keep)), ("delete", tr!(playlist_delete_confirm))]);
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    let held = held.clone();
    dialog.connect_response(None, move |_, said| {
        let answer = match said {
            "keep" => Answer::Keep,
            "delete" => Answer::Delete,
            _ => return,
        };
        if let Ok(engine) = backend::engine() {
            engine.downloads.answer(&held, answer);
        }
    });
    dialog.present(Some(window));
}
