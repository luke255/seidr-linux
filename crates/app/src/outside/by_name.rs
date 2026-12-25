//! `seidr --play`, and `seidr --play "a playlist, album, song or artist"`. The launcher's Play is the first. Without the
//! option, an argument is a link (`accounts::certificate`).

use std::ops::ControlFlow;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::server::model::Song;
use seidr_core::sort::SongOrder;
use seidr_core::stock::Stock;
use seidr_engine::accounts::Stage;
use seidr_engine::library::ToPlay;
use seidr_engine::{Engine, clock::boottime};
use seidr_i18n::{compare_names, tr};

use crate::{accounts::certificate, backend, browse::line::stock_title, connect::where_to, window::Window};

/// How long the lock gets to notice the window's back.
const SEEN: Duration = Duration::from_secs(3);

/// The option goes to whichever Seiðr is running, as an action.
pub fn handle(app: &adw::Application) {
    let option = |name: &str, kind, about, value| {
        app.add_main_option(name, glib::Char::from(0), glib::OptionFlags::NONE, kind, about, value);
    };
    option("play", glib::OptionArg::None, tr!(option_play), None);
    option("background", glib::OptionArg::None, tr!(settings_run_in_background), None);
    option("", glib::OptionArg::StringArray, "", Some("[…]"));
    app.connect_handle_local_options(|app, options| {
        let words = options.lookup::<Vec<String>>("").ok().flatten().unwrap_or_default();
        let play = options.contains("play");
        if play || !words.is_empty() {
            if let Err(e) = app.register(gio::Cancellable::NONE) {
                eprintln!("seidr: {e}");
                return ControlFlow::Break(glib::ExitCode::FAILURE);
            }
            let (name, about) = if play { ("play", words.join(" ")) } else { (certificate::LINK, words[0].clone()) };
            app.activate_action(name, Some(&about.to_variant()));
        }
        if options.contains("background") {
            // What the desktop starts when they log in. If there's a Seiðr already, or it isn't wanted any more, that's all.
            if let Err(e) = app.register(gio::Cancellable::NONE) {
                eprintln!("seidr: {e}");
                return ControlFlow::Break(glib::ExitCode::FAILURE);
            }
            if app.is_remote() || !backend::engine().is_ok_and(|e| super::runs(&e)) {
                return ControlFlow::Break(glib::ExitCode::SUCCESS);
            }
            super::background::QUIET.set(true);
        }
        ControlFlow::Continue(())
    });
}

pub fn start(app: &adw::Application) {
    let play = gio::ActionEntry::builder("play")
        .parameter_type(Some(glib::VariantTy::STRING))
        .activate(|app: &adw::Application, _, words| {
            let words = words.and_then(|w| w.get::<String>()).unwrap_or_default();
            let app = app.clone();
            glib::spawn_future_local(async move { play(&app, words.trim()).await });
        })
        .build();
    app.add_action_entries([play]);
}

/// With no words, goes on with the queue as it was left, or the playlist played last if there's none.
async fn play(app: &adw::Application, words: &str) {
    // The window comes up: it may have to ask who this is, and a Flatpak can't start in the background.
    app.activate();
    let Ok(engine) = backend::engine() else { return };
    if !let_in(&engine).await {
        return;
    }
    if words.is_empty() && !engine.queue.shown().queue.is_empty() {
        return engine.queue.play();
    }
    let (library, played, asked) = (engine.library.clone(), engine.plays.watch().borrow().clone(), words.to_owned());
    let stock = stock(&engine);
    let found = engine.spawn(async move { library.by_name(&asked, &stock, &played).await }).await;
    let started = found.is_some_and(|it| begin(&engine, it));
    if !started
        && !words.is_empty()
        && let Some(window) = app.active_window().and_downcast::<Window>()
    {
        window.toasts().say(&tr!(search_no_results, query = words));
    }
}

/// Whether whoever's at the computer may start things. Waits while Seiðr's still starting, but not for a code.
pub async fn let_in(engine: &Engine) -> bool {
    let mut accounts = engine.accounts.watch();
    let until = boottime() + SEEN;
    loop {
        let stage = accounts.borrow_and_update().stage.clone();
        match stage {
            Stage::App if !engine.accounts.would_ask() => return true,
            // The window's on its way back, and the lock hasn't seen it yet.
            Stage::App if boottime() < until => glib::timeout_future(Duration::from_millis(50)).await,
            Stage::Keyring { shut: false, .. } => {
                if accounts.changed().await.is_err() {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

/// The built-in playlists there are, by what they're called.
pub fn stock(engine: &Engine) -> Vec<(Stock, &'static str)> {
    if engine.in_use().borrow().now().is_none_or(|w| w.login.guest) {
        return vec![];
    }
    let there = engine.library.stock().borrow().clone();
    let shows = |s: &Stock| *s == Stock::Loved || there.contains_key(s);
    Stock::ALL.into_iter().filter(shows).map(|s| (s, stock_title(s))).collect()
}

/// Starts it, with a playlist's songs in the order its page has them.
pub fn begin(engine: &Engine, mut it: ToPlay) -> bool {
    if let Some(id) = &it.from.playlist {
        let chosen = engine.choices.now();
        let wrapped = engine.library.wrapped().borrow().iter().any(|w| w.playlist.id == *id);
        let order = chosen.of(id).unwrap_or(if wrapped { SongOrder::CUSTOM } else { chosen.songs });
        let places = order.sort(&it.songs, compare_names);
        it.songs = places.into_iter().map(|i| it.songs[i].clone()).collect::<Vec<Song>>();
    }
    // Asked about, it's as good as begun: what they answer is up to them.
    if engine.own.asks_about().is_none() {
        return engine.play(&it);
    }
    where_to::settle(engine, move || {
        if let Ok(engine) = backend::engine() {
            engine.play(&it);
        }
    });
    true
}
