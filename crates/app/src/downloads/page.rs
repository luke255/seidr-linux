//! The Downloads page: how much there is and room for, what's coming, its settings, and what's switched on.

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::{
    route::Route,
    stock::Stock,
    sync::{Source, SourceType},
    wrapped,
};
use seidr_engine::downloads::{Shown, Stuck, Syncing};
use seidr_i18n::tr;

use super::size;
use crate::{
    backend,
    browse::{Going, Held, a_to_z, follow, go, line, pictures},
    page::Page,
    preferences,
    state::Kind,
    widgets::{cover::Cover, end_buttons},
    window::Window,
};

struct SourceRow {
    source: Source,
    row: adw::ActionRow,
    _picture: Option<Held>,
}

struct Downloads {
    window: glib::WeakRef<Window>,
    going: Going,
    total: gtk::Label,
    used: gtk::ProgressBar,
    free: gtk::Label,
    /// Bytes there's room for, as last looked at.
    room: Cell<Option<u64>>,
    all_done: adw::ActionRow,
    coming: adw::PreferencesRow,
    coming_title: gtk::Label,
    coming_artist: gtk::Label,
    progress: gtk::ProgressBar,
    waiting: adw::ActionRow,
    failed: adw::ActionRow,
    stuck: adw::ActionRow,
    edits: adw::ActionRow,
    unmetered: adw::SwitchRow,
    folder: adw::ActionRow,
    back: gtk::Button,
    choose: gtk::Button,
    sync: adw::ActionRow,
    sync_now: gtk::Button,
    kept: adw::PreferencesGroup,
    nothing: adw::ActionRow,
    sources: RefCell<Vec<SourceRow>>,
    others: adw::PreferencesGroup,
    other_rows: RefCell<Vec<adw::ActionRow>>,
}

fn row(icon: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder().use_markup(false).build();
    row.add_prefix(&gtk::Image::from_icon_name(icon));
    row
}

fn button(label: &str) -> gtk::Button {
    gtk::Button::builder().label(label).valign(gtk::Align::Center).build()
}

pub fn page(window: &Window) -> Page {
    let page = Page::new(window, tr!(downloads_title));
    let Ok(engine) = backend::engine() else { return page };
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(24).css_classes(["note"]).build();
    let label = |class: &str| gtk::Label::builder().xalign(0.0).wrap(true).css_classes([class]).build();
    let bar = || gtk::ProgressBar::builder().hexpand(true).build();
    let (coming_title, coming_artist) = (label("body"), label("caption"));
    for l in [&coming_title, &coming_artist] {
        l.set_wrap(false);
        l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    }
    coming_artist.add_css_class("dimmed");
    let unmetered =
        preferences::switch(tr!(downloads_wifi_only), tr!(downloads_wifi_only_hint), "network-wireless-symbolic");
    unmetered.set_active(engine.downloads.only_unmetered());
    let this = Rc::new(Downloads {
        window: window.downgrade(),
        going: Going::default(),
        total: label("title-2"),
        used: bar(),
        free: label("dimmed"),
        room: Cell::default(),
        all_done: row("object-select-symbolic"),
        coming: adw::PreferencesRow::builder().activatable(false).focusable(false).build(),
        coming_title,
        coming_artist,
        progress: bar(),
        waiting: row("content-loading-symbolic"),
        failed: row("dialog-error-symbolic"),
        stuck: row("dialog-warning-symbolic"),
        edits: row("document-edit-symbolic"),
        unmetered,
        folder: row("folder-music-symbolic"),
        back: gtk::Button::builder()
            .icon_name("edit-undo-symbolic")
            .tooltip_text(tr!(downloads_where_back))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build(),
        choose: button(tr!(accounts_change)),
        sync: row("view-refresh-symbolic"),
        sync_now: button(tr!(downloads_sync_now)),
        kept: adw::PreferencesGroup::builder().title(tr!(downloads_downloaded)).build(),
        nothing: adw::ActionRow::builder().title(tr!(downloads_nothing)).subtitle(tr!(downloads_nothing_hint)).build(),
        sources: RefCell::default(),
        others: adw::PreferencesGroup::builder().title(tr!(accounts_other_downloads)).visible(false).build(),
        other_rows: RefCell::default(),
    });
    this.build(window, &body);
    let clamp = adw::Clamp::builder().maximum_size(700).tightening_threshold(600).child(&body).build();
    page.set_body(&clamp);
    page.loader().ready();
    page.set_main(&this.sync_now);
    page.on_refresh(|| {
        if let Ok(engine) = backend::engine() {
            engine.downloads.sync_now();
        }
    });

    let on = |f: fn(&Rc<Downloads>)| {
        let weak = Rc::downgrade(&this);
        move || {
            if let Some(this) = weak.upgrade() {
                f(&this);
            }
        }
    };
    let (a, b, c) = (on(Downloads::show), on(|this| this.show_sync()), on(Downloads::show));
    this.going.keep(follow(engine.downloads.watch(), move |_: Arc<Shown>| a()));
    this.going.keep(follow(engine.downloads.syncing(), move |_: Syncing| b()));
    // Whose the others are.
    this.going.keep(follow(engine.accounts.watch(), move |_| c()));
    let weak = Rc::downgrade(&this);
    this.going.keep(go(async move {
        loop {
            let Ok(engine) = backend::engine() else { return };
            let downloads = engine.downloads.clone();
            let room = engine.spawn(async move { downloads.look_for_room().await }).await;
            drop(engine);
            let Some(this) = weak.upgrade() else { return };
            this.room.set(room);
            this.show_total();
            this.show_sync();
            drop(this);
            glib::timeout_future(Duration::from_secs(5)).await;
        }
    }));
    // The page holds it all.
    page.on_show(move |_| _ = &this);
    page
}

impl Downloads {
    fn build(self: &Rc<Self>, window: &Window, body: &gtk::Box) {
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(9)
            .css_classes(["card", "account-card"])
            .build();
        card.append(&self.total);
        card.append(&self.used);
        card.append(&self.free);
        body.append(&card);

        let queue = adw::PreferencesGroup::builder().title(tr!(downloads_queue)).build();
        self.all_done.set_title(tr!(downloads_all_done));
        let coming = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(3)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .build();
        self.progress.set_margin_top(6);
        coming.append(&self.coming_title);
        coming.append(&self.coming_artist);
        coming.append(&self.progress);
        self.coming.set_child(Some(&coming));
        let retry = button(tr!(downloads_retry));
        retry.connect_clicked(|_| {
            if let Ok(engine) = backend::engine() {
                engine.downloads.retry_failed();
            }
        });
        self.edits.set_subtitle(tr!(downloads_edits_note));
        for row in [
            self.all_done.upcast_ref::<gtk::Widget>(),
            self.stuck.upcast_ref(),
            self.coming.upcast_ref(),
            self.waiting.upcast_ref(),
            self.failed.upcast_ref(),
        ] {
            queue.add(row);
        }
        end_buttons(window, &queue, &self.failed, &[&retry]);
        queue.add(&self.edits);
        body.append(&queue);

        let settings = adw::PreferencesGroup::builder().title(tr!(downloads_settings)).build();
        self.unmetered.connect_active_notify(|row| {
            if let Ok(engine) = backend::engine() {
                engine.downloads.set_only_unmetered(row.is_active());
            }
        });
        self.folder.set_title(tr!(downloads_where));
        let weak = Rc::downgrade(self);
        self.choose.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.pick();
            }
        });
        let weak = Rc::downgrade(self);
        self.back.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.put_in(None);
            }
        });
        self.sync_now.connect_clicked(|_| {
            if let Ok(engine) = backend::engine() {
                engine.downloads.sync_now();
            }
        });
        settings.add(&self.unmetered);
        settings.add(&self.folder);
        end_buttons(window, &settings, &self.folder, &[&self.back, &self.choose]);
        settings.add(&self.sync);
        end_buttons(window, &settings, &self.sync, &[&self.sync_now]);
        body.append(&settings);

        self.kept.add(&self.nothing);
        body.append(&self.kept);
        body.append(&self.others);
    }

    /// Kids and guests don't look after the computer.
    fn is_theirs(&self) -> bool {
        let kind = self.window.upgrade().and_then(|w| w.state().kind());
        matches!(kind, Some(Kind::GrownUp))
    }

    fn show(self: &Rc<Self>) {
        let Ok(engine) = backend::engine() else { return };
        let now = engine.downloads.shown();
        self.show_total();
        self.all_done.set_visible(now.batch.is_none() && now.failed == 0 && now.stuck.is_none());
        let coming = now.batch.as_ref().and(now.coming.as_ref()).filter(|_| now.stuck.is_none());
        self.coming.set_visible(coming.is_some());
        if let Some(((title, artist), batch)) = coming.zip(now.batch) {
            self.coming_title.set_label(title);
            self.coming_artist.set_label(artist);
            self.progress.set_fraction(batch.done);
        }
        self.waiting.set_visible(now.queued > 0);
        self.waiting.set_title(&tr!(downloads_waiting, count = now.queued));
        let only = engine.downloads.only_unmetered();
        self.waiting.set_subtitle(if only { tr!(downloads_wifi_only_note) } else { "" });
        self.failed.set_visible(now.failed > 0);
        self.failed.set_title(&tr!(downloads_failed, count = now.failed));
        self.failed.set_subtitle(&now.reasons.join("; "));
        self.edits.set_visible(now.edits > 0);
        self.edits.set_title(&tr!(downloads_edits_waiting, count = now.edits));
        let stuck = match now.stuck {
            Some(Stuck::Full(need)) => {
                Some((tr!(notif_storage_title), tr!(notif_storage_text, megabytes = need / 1_000_000)))
            }
            Some(Stuck::NoFolder) => Some((tr!(downloads_no_folder), tr!(downloads_no_folder_hint).to_owned())),
            _ => None,
        };
        self.stuck.set_visible(stuck.is_some());
        if let Some((title, hint)) = stuck {
            self.stuck.set_title(title);
            self.stuck.set_subtitle(&hint);
        }
        self.show_folder();
        self.show_sources(&now);
        self.show_others(&now);
    }

    fn show_total(&self) {
        let Ok(engine) = backend::engine() else { return };
        let now = engine.downloads.shown();
        self.total.set_label(&line::dotted([line::songs(now.done).as_str(), &size(now.bytes)]));
        let free = self.room.get();
        self.free.set_visible(free.is_some());
        if let Some(free) = free {
            self.free.set_label(&tr!(downloads_free, size = size(free)));
            let share = if now.bytes + free > 0 { now.bytes as f64 / (now.bytes + free) as f64 } else { 0.0 };
            self.used.set_fraction(share.clamp(0.01, 1.0));
        }
    }

    fn show_sync(&self) {
        let Ok(engine) = backend::engine() else { return };
        let now = *engine.downloads.syncing().borrow();
        let title = match now.last {
            _ if now.running => tr!(downloads_syncing).to_owned(),
            None => tr!(downloads_not_synced).to_owned(),
            Some(at) => tr!(downloads_last_synced, when = ago(at)),
        };
        self.sync.set_title(&title);
        let unchecked = tr!(downloads_unchecked, count = now.failed);
        self.sync.set_subtitle(if now.failed > 0 { &unchecked } else { "" });
        self.sync_now.set_sensitive(!now.running);
    }

    fn show_folder(&self) {
        let Ok(engine) = backend::engine() else { return };
        self.folder.set_visible(self.is_theirs());
        let (at, now) = (engine.downloads.folder(), engine.downloads.shown());
        self.back.set_visible(at.is_some());
        let said = match &at {
            _ if now.moving && matches!(now.stuck, Some(Stuck::Full(_))) => tr!(notif_storage_title).to_owned(),
            _ if now.moving => tr!(downloads_moving).to_owned(),
            Some(at) => shown_path(at),
            None => tr!(downloads_where_usual).to_owned(),
        };
        self.folder.set_subtitle(&said);
    }

    fn show_sources(self: &Rc<Self>, now: &Shown) {
        let title = |s: &Source| {
            let built = Stock::ALL.into_iter().find(|b| b.source_id() == s.id);
            built.map_or_else(|| wrapped::display_name(&s.name), |b| line::stock_title(b).to_owned())
        };
        let mut lines: Vec<_> = now.sources.iter().map(|l| (title(&l.source), l)).collect();
        lines.sort_by(|a, b| a_to_z::playlists(&a.0, &b.0));
        self.nothing.set_visible(lines.is_empty());
        let same = {
            let rows = self.sources.borrow();
            let is = |(row, (_, line)): (&SourceRow, &(String, &seidr_engine::downloads::Line))| {
                (&row.source.id, &row.source.name, &row.source.cover_art)
                    == (&line.source.id, &line.source.name, &line.source.cover_art)
            };
            rows.len() == lines.len() && rows.iter().zip(&lines).all(is)
        };
        if !same {
            for old in self.sources.take() {
                self.kept.remove(&old.row);
            }
            let rows: Vec<_> = lines.iter().map(|(title, l)| self.source_row(title, &l.source)).collect();
            rows.iter().for_each(|r| self.kept.add(&r.row));
            self.sources.replace(rows);
        }
        for (row, (_, l)) in self.sources.borrow().iter().zip(&lines) {
            let far = if l.songs == 0 {
                tr!(downloads_waiting_short).to_owned()
            } else {
                tr!(downloads_progress, count = l.songs, done = l.done, size = size(l.bytes))
            };
            let kind = if l.source.kind == SourceType::Album {
                tr!(downloads_kind_album)
            } else {
                tr!(downloads_kind_playlist)
            };
            row.row.set_subtitle(&line::dotted([kind, &far]));
        }
    }

    fn source_row(&self, title: &str, source: &Source) -> SourceRow {
        let row = adw::ActionRow::builder().use_markup(false).title(title).title_lines(1).activatable(true).build();
        let cover = Cover::new(48);
        let built = Stock::ALL.into_iter().find(|b| b.source_id() == source.id);
        cover.set_icon(built.map_or("audio-x-generic-symbolic", line::stock_icon));
        let drawn = crate::wrapped::cover::id(&source.server_id);
        // One in a folder may show the folder's.
        let folders = backend::engine().ok().and_then(|e| e.library.folders().borrow().picture(&source.server_id));
        let picture = (drawn.or(folders).or_else(|| source.cover_art.clone()))
            .map(|id| pictures::fill(&cover, &[id], pictures::Size::Row));
        row.add_prefix(&cover);
        let on =
            gtk::Switch::builder().active(true).valign(gtk::Align::Center).tooltip_text(tr!(common_download)).build();
        let off = source.clone();
        on.connect_active_notify(move |on| {
            if let (false, Ok(engine)) = (on.is_active(), backend::engine()) {
                engine.downloads.switch(&off, false);
            }
        });
        row.add_suffix(&on);
        let route = match (built, &source.kind) {
            (Some(b), _) => Route::Stock(b.key().to_owned()),
            (_, SourceType::Album) => Route::Album(source.server_id.clone()),
            _ => Route::Playlist(source.server_id.clone()),
        };
        row.set_action_target_value(Some(&route.to_string().to_variant()));
        row.set_action_name(Some("nav.open"));
        SourceRow { source: source.clone(), row, _picture: picture }
    }

    fn show_others(&self, now: &Shown) {
        for old in self.other_rows.take() {
            self.others.remove(&old);
        }
        let Ok(engine) = backend::engine() else { return };
        let accounts = engine.accounts.watch().borrow().accounts.clone();
        let theirs = if self.is_theirs() { now.others.as_slice() } else { &[] };
        for other in theirs {
            let known = accounts.iter().find(|a| a.id.id() == other.owner).map(|a| a.name().to_owned());
            let name = known.unwrap_or_else(|| other.owner.split_once('|').map_or("", |o| o.1).to_owned());
            let row = row("avatar-default-symbolic");
            row.set_title(&name);
            row.set_subtitle(&line::dotted([line::songs(other.songs).as_str(), &size(other.bytes)]));
            self.others.add(&row);
            self.other_rows.borrow_mut().push(row);
        }
        self.others.set_visible(!theirs.is_empty());
    }

    // -- another folder

    fn pick(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder().title(tr!(downloads_where_choose)).modal(true).build();
        let (this, window) = (Rc::downgrade(self), self.window.upgrade());
        glib::spawn_future_local(async move {
            let picked = dialog.select_folder_future(window.as_ref()).await;
            if let Some((this, folder)) = this.upgrade().zip(picked.ok().and_then(|f| f.path())) {
                this.put_in(Some(folder));
            }
        });
    }

    fn put_in(self: &Rc<Self>, folder: Option<PathBuf>) {
        let Ok(engine) = backend::engine() else { return };
        let downloads = engine.downloads.clone();
        let done = engine.spawn(async move { downloads.choose_folder(folder).await });
        let this = Rc::downgrade(self);
        self.choose.set_sensitive(false);
        self.back.set_sensitive(false);
        glib::spawn_future_local(async move {
            let done = done.await;
            let Some(this) = this.upgrade() else { return };
            this.choose.set_sensitive(true);
            this.back.set_sensitive(true);
            this.show_folder();
            if let (Err(e), Some(window)) = (done, this.window.upgrade()) {
                window.toasts().say(&tr!(downloads_where_failed, error = e));
            }
        });
    }
}

/// "5 minutes ago". After a week, the day.
fn ago(at: i64) -> String {
    let now = glib::DateTime::now_local().map_or(at, |now| now.to_unix() * 1000);
    match since(now - at) {
        Since::Minutes(n) => tr!(ago_minutes, count = n),
        Since::Hours(n) => tr!(ago_hours, count = n),
        Since::Days(n) => tr!(ago_days, count = n),
        Since::Long => {
            let day = glib::DateTime::from_unix_local(at / 1000).and_then(|t| t.format("%x"));
            day.map(String::from).unwrap_or_default()
        }
    }
}

#[derive(Debug, PartialEq)]
enum Since {
    Minutes(i64),
    Hours(i64),
    Days(i64),
    Long,
}

/// As Android says it.
fn since(ms: i64) -> Since {
    let minutes = ms.max(0) / 60_000;
    match minutes {
        0..60 => Since::Minutes(minutes),
        60..1440 => Since::Hours(minutes / 60),
        1440..10_080 => Since::Days(minutes / 1440),
        _ => Since::Long,
    }
}

/// In a Flatpak a chosen folder has another path inside: the user's own is what they know it by.
fn shown_path(at: &Path) -> String {
    const HOST: &str = "xattr::document-portal.host-path";
    let info = gio::File::for_path(at).query_info(HOST, gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE);
    let host = info.ok().and_then(|i| i.attribute_string(HOST)).filter(|h| !h.is_empty());
    host.map_or_else(|| at.display().to_string(), Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    // SYN-178
    #[test]
    fn how_long_since() {
        const MINUTE: i64 = 60_000;
        for (ms, is) in [
            (-5, Since::Minutes(0)),
            (MINUTE - 1, Since::Minutes(0)),
            (59 * MINUTE, Since::Minutes(59)),
            (60 * MINUTE, Since::Hours(1)),
            (24 * 60 * MINUTE - 1, Since::Hours(23)),
            (24 * 60 * MINUTE, Since::Days(1)),
            (7 * 24 * 60 * MINUTE, Since::Long),
        ] {
            assert_eq!(since(ms), is, "{ms}");
        }
    }
}
