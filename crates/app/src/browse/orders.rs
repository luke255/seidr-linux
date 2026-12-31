//! The button that says what order a list is in, and its menu.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::sort::{AlbumSort, ArtistSort, PlaylistSort, SongOrder, SongSort};
use seidr_i18n::tr;

use super::follow;
use crate::backend;

#[derive(Clone)]
pub struct Orders {
    pub button: gtk::MenuButton,
    content: adw::ButtonContent,
    action: gio::SimpleAction,
    menu: gio::Menu,
}

impl Orders {
    /// `choose` is told the key of the one that was picked, the one it's in already included.
    pub fn new(choose: impl Fn(&str) + 'static) -> Self {
        let content = adw::ButtonContent::builder().icon_name("view-sort-descending-symbolic").can_shrink(true).build();
        let menu = gio::Menu::new();
        let button = gtk::MenuButton::builder()
            .child(&content)
            .menu_model(&menu)
            .css_classes(["flat", "order"])
            .halign(gtk::Align::Start)
            .build();
        let nothing = "".to_variant();
        let action = gio::SimpleAction::new_stateful("by", Some(glib::VariantTy::STRING), &nothing);
        action.connect_activate(move |_, key| {
            if let Some(key) = key.and_then(|key| key.str()) {
                choose(key);
            }
        });
        let actions = gio::SimpleActionGroup::new();
        actions.add_action(&action);
        button.insert_action_group("order", Some(&actions));
        Self { button, content, action, menu }
    }

    /// Every order's key and name, and the one it's in, which can go either way or only one.
    pub fn show(&self, all: &[(&'static str, &'static str)], now: &str, descending: Option<bool>) {
        self.menu.remove_all();
        self.action.set_state(&now.to_variant());
        for (key, name) in all {
            let way = descending.filter(|_| *key == now);
            let label = match way {
                Some(true) => format!("{name} · {}", tr!(sort_descending)),
                Some(false) => format!("{name} · {}", tr!(sort_ascending)),
                None => (*name).to_owned(),
            };
            let entry = gio::MenuItem::new(Some(&label), None);
            entry.set_action_and_target_value(Some("order.by"), Some(&key.to_variant()));
            self.menu.append_item(&entry);
            if *key == now {
                self.content.set_label(name);
                let icon = if descending == Some(false) {
                    "view-sort-ascending-symbolic"
                } else {
                    "view-sort-descending-symbolic"
                };
                self.content.set_icon_name(icon);
                self.button.update_property(&[gtk::accessible::Property::Label(&label)]);
            }
        }
    }

    pub fn show_playlists(&self, now: PlaylistSort) {
        self.show(&PlaylistSort::ALL.map(|s| (s.key(), playlist_sort(s))), now.key(), None);
    }

    pub fn show_albums(&self, now: AlbumSort) {
        self.show(&AlbumSort::ALL.map(|s| (s.key(), album_sort(s))), now.key(), None);
    }

    pub fn show_artists(&self, now: ArtistSort) {
        self.show(&ArtistSort::ALL.map(|s| (s.key(), artist_sort(s))), now.key(), None);
    }

    pub fn show_songs(&self, now: SongOrder) {
        self.show(&SongSort::ALL.map(|s| (s.key(), song_sort(s))), now.sort.key(), Some(now.descending));
    }
}

fn playlist_sort(sort: PlaylistSort) -> &'static str {
    match sort {
        PlaylistSort::Recent => tr!(home_sort_recent),
        PlaylistSort::Name => tr!(library_sort_name),
        PlaylistSort::Updated => tr!(library_sort_updated),
        PlaylistSort::Custom => tr!(library_sort_custom),
    }
}

fn album_sort(sort: AlbumSort) -> &'static str {
    match sort {
        AlbumSort::Name => tr!(library_sort_name),
        AlbumSort::Artist => tr!(library_sort_artist),
        AlbumSort::Added => tr!(library_sort_added),
        AlbumSort::Year => tr!(library_sort_year),
        AlbumSort::Plays => tr!(library_sort_most_played),
    }
}

fn artist_sort(sort: ArtistSort) -> &'static str {
    match sort {
        ArtistSort::Name => tr!(library_sort_name),
        ArtistSort::Albums => tr!(library_sort_most_albums),
        ArtistSort::Plays => tr!(library_sort_most_played),
    }
}

fn song_sort(sort: SongSort) -> &'static str {
    match sort {
        SongSort::Custom => tr!(library_sort_custom),
        SongSort::Title => tr!(playlist_sort_title),
        SongSort::Artist => tr!(library_sort_artist),
        SongSort::Album => tr!(playlist_sort_album),
        SongSort::Year => tr!(library_sort_year),
        SongSort::Plays => tr!(playlist_sort_plays),
    }
}

/// Settings → Appearance → Playlist order: how a playlist lists its songs until one's chosen for it.
pub fn usual_order_row() -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(tr!(settings_playlist_order))
        .subtitle(tr!(settings_playlist_order_hint))
        .build();
    row.add_prefix(&gtk::Image::from_icon_name("view-sort-descending-symbolic"));
    let Ok(engine) = backend::engine() else { return row };
    let choices = engine.choices.clone();
    let orders = Orders::new(move |key| {
        if let Some(sort) = SongSort::of(key) {
            choices.set_songs(choices.now().songs.pick(sort));
        }
    });
    orders.button.set_valign(gtk::Align::Center);
    row.add_suffix(&orders.button);
    row.set_activatable_widget(Some(&orders.button));
    let held = Rc::new(follow(engine.choices.watch(), move |now| orders.show_songs(now.songs)));
    row.connect_destroy(move |_| {
        let _ = &held;
    });
    row
}
