//! Every keyboard shortcut, once: they're set from this table and Keyboard shortcuts lists it. One whose action isn't there
//! isn't listed.

use adw::prelude::*;
use gtk::gio;
use seidr_i18n::{Msg, msg};

use crate::window::Window;

struct Shortcut {
    title: Msg,
    keys: &'static [&'static str],
    does: Does,
}

enum Does {
    /// Whatever has the keyboard, except in a dialog.
    Action(&'static str),
    /// Told of here, done elsewhere: by GTK, or once nothing nearer wants the key (`Window::listen`).
    Elsewhere,
}

use Does::{Action, Elsewhere};

const SECTIONS: &[(Msg, &[Shortcut])] = &[
    (
        msg::shortcuts_general,
        &[
            Shortcut { title: msg::nav_search, keys: &["<Control>f"], does: Action("win.search") },
            Shortcut { title: msg::menu_new_playlist, keys: &["<Control>n"], does: Action("win.new-playlist") },
            Shortcut { title: msg::common_refresh, keys: &["<Control>r", "F5"], does: Action("win.refresh") },
            Shortcut { title: msg::playlist_rename, keys: &["F2"], does: Elsewhere },
            Shortcut { title: msg::shortcuts_item_menu, keys: &["<Shift>F10", "Menu"], does: Elsewhere },
            Shortcut { title: msg::common_main_menu, keys: &["F10"], does: Elsewhere },
            Shortcut { title: msg::vis_full_screen, keys: &["F11"], does: Action("win.full-screen") },
            Shortcut { title: msg::settings_title, keys: &["<Control>comma"], does: Action("win.settings") },
            Shortcut { title: msg::shortcuts_title, keys: &["<Control>question"], does: Action("win.shortcuts") },
            Shortcut { title: msg::shortcuts_close_window, keys: &["<Control>w"], does: Action("window.close") },
            Shortcut { title: msg::shortcuts_quit, keys: &["<Control>q"], does: Action("app.quit") },
        ],
    ),
    (
        msg::shortcuts_playback,
        &[
            Shortcut { title: msg::shortcuts_play_pause, keys: &["space"], does: Elsewhere },
            Shortcut { title: msg::player_previous, keys: &["<Control>Left"], does: Elsewhere },
            Shortcut { title: msg::player_next, keys: &["<Control>Right"], does: Elsewhere },
            Shortcut { title: msg::player_louder, keys: &["<Control>Up"], does: Action("win.volume-up") },
            Shortcut { title: msg::player_quieter, keys: &["<Control>Down"], does: Action("win.volume-down") },
            Shortcut { title: msg::player_play_on_another_device, keys: &["<Control>d"], does: Action("win.play-on") },
            Shortcut { title: msg::clean_pill, keys: &["<Control><Shift>k"], does: Action("win.clean-mode") },
            Shortcut { title: msg::menu_love, keys: &["<Control>l"], does: Action("win.love") },
            Shortcut { title: msg::lyrics_earlier, keys: &["<Alt>Up"], does: Elsewhere },
            Shortcut { title: msg::lyrics_later, keys: &["<Alt>Down"], does: Elsewhere },
            Shortcut { title: msg::queue_remove, keys: &["Delete"], does: Elsewhere },
            Shortcut { title: msg::edit_move_up, keys: &["<Alt>Up"], does: Elsewhere },
            Shortcut { title: msg::edit_move_down, keys: &["<Alt>Down"], does: Elsewhere },
        ],
    ),
    (
        msg::shortcuts_go_to,
        &[
            Shortcut { title: msg::nav_home, keys: &["<Alt>1"], does: Action("win.tab::home") },
            Shortcut { title: msg::nav_search, keys: &["<Alt>2"], does: Action("win.tab::search") },
            Shortcut { title: msg::nav_library, keys: &["<Alt>3"], does: Action("win.tab::library") },
            Shortcut { title: msg::common_back, keys: &["Escape", "<Alt>Left"], does: Elsewhere },
        ],
    ),
    // Told of here, done by `visualiser::view`.
    (
        msg::player_visualiser,
        &[
            Shortcut { title: msg::vis_next_preset, keys: &["n"], does: Elsewhere },
            Shortcut { title: msg::vis_previous_preset, keys: &["p"], does: Elsewhere },
            Shortcut { title: msg::shortcuts_vis_next_page, keys: &["Up"], does: Elsewhere },
            Shortcut { title: msg::shortcuts_vis_previous_page, keys: &["Down"], does: Elsewhere },
            Shortcut { title: msg::player_previous, keys: &["Left"], does: Elsewhere },
            Shortcut { title: msg::player_next, keys: &["Right"], does: Elsewhere },
        ],
    ),
];

pub fn set(app: &adw::Application) {
    for shortcut in SECTIONS.iter().flat_map(|(_, shortcuts)| *shortcuts) {
        if let Action(name) = shortcut.does {
            app.set_accels_for_action(name, shortcut.keys);
        }
    }
}

pub fn dialog(window: &Window) -> adw::ShortcutsDialog {
    let dialog = adw::ShortcutsDialog::new();
    for (title, shortcuts) in SECTIONS {
        let section = adw::ShortcutsSection::new(Some(title.text()));
        let mut any = false;
        for shortcut in *shortcuts {
            if there(window, shortcut) {
                section.add(adw::ShortcutsItem::new(shortcut.title.text(), &shortcut.keys.join(" ")));
                any = true;
            }
        }
        if any {
            dialog.add(section);
        }
    }
    dialog
}

fn there(window: &Window, shortcut: &Shortcut) -> bool {
    let name = match shortcut.does {
        Action(name) => name,
        Elsewhere if shortcut.keys == ["space"] => "win.play-pause",
        Elsewhere if shortcut.keys == ["<Control>Left"] => "win.previous",
        Elsewhere if shortcut.keys == ["<Control>Right"] => "win.next",
        Elsewhere => return true,
    };
    match name.split("::").next().and_then(|name| name.split_once('.')) {
        Some(("win", name)) => window.own_action(name).is_some(),
        Some(("app", name)) => {
            window.application().is_some_and(|app| gio::prelude::ActionGroupExt::has_action(&app, name))
        }
        // GTK's own, such as window.close.
        _ => true,
    }
}
