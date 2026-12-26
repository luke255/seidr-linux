//! The visualiser's settings: what shows over it, quality or frame rate, its presets, and the ones that are loved or
//! hidden, each of which can be looked at.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use seidr_core::vis;
use seidr_engine::vis::pack::{SIZE_MB, State};
use seidr_i18n::tr;

use super::{Part, Preferences, Shown, link, switch};
use crate::{backend, browse::follow, visualiser, window::Window};

pub fn fill(preferences: &Rc<Preferences>, window: &Window) {
    if backend::engine().is_err() {
        return;
    }
    let row = link(tr!(settings_vis_item), tr!(settings_vis_item_hint), "seidr-visualiser-symbolic");
    row.connect_activated(glib::clone!(
        #[weak]
        preferences,
        #[weak]
        window,
        move |_| open(&preferences, &window, None)
    ));
    preferences.add(Part::Visualiser, &row, Shown::Advanced);
}

/// Settings with this page open and the keyboard on `preset`'s row: where a preview goes back to.
pub fn show(window: &Window, preset: &str) {
    let (dialog, preferences) = super::make(window);
    open(&preferences, window, Some(preset));
    dialog.present(Some(window));
}

fn open(preferences: &Rc<Preferences>, window: &Window, back_to: Option<&str>) {
    let Ok(engine) = backend::engine() else { return };
    let now = engine.vis.now();
    let page = adw::PreferencesPage::new();

    let first = adw::PreferencesGroup::new();
    let info = switch(tr!(vissettings_track_info), tr!(vissettings_track_info_hint), "help-about-symbolic");
    let quality =
        switch(tr!(vissettings_quality_first), tr!(vissettings_quality_first_hint), "seidr-visualiser-symbolic");
    let stats =
        switch(tr!(vissettings_performance), tr!(vissettings_performance_hint), "power-profile-performance-symbolic");
    for (row, on, set) in [
        (&info, now.info, (|v, on| v.set_info(on)) as fn(&seidr_engine::vis::Visualiser, bool)),
        (&quality, now.quality_first, |v, on| v.set_quality_first(on)),
        (&stats, now.stats, |v, on| v.set_stats(on)),
    ] {
        row.set_active(on);
        row.connect_active_notify(move |row| {
            if let Ok(engine) = backend::engine() {
                set(&engine.vis, row.is_active());
            }
        });
        first.add(row);
    }
    let delete = adw::ButtonRow::builder()
        .title(tr!(vissettings_delete_presets))
        .tooltip_text(tr!(vissettings_delete_presets_hint, megabytes = SIZE_MB))
        .start_icon_name("user-trash-symbolic")
        .build();
    delete.add_css_class("destructive-action");
    delete.connect_activated(|_| {
        if let Ok(engine) = backend::engine() {
            engine.vis.pack.delete();
        }
    });
    let presets =
        adw::PreferencesGroup::builder().description(tr!(vissettings_delete_presets_hint, megabytes = SIZE_MB)).build();
    presets.add(&delete);
    let loved = lists(tr!(vissettings_loved), tr!(vissettings_loved_hint));
    let hidden = lists(tr!(vissettings_hidden), tr!(vissettings_hidden_hint));
    for list in [&loved, &hidden] {
        list.back_to.replace(back_to.map(str::to_owned));
    }
    for group in [&first, &loved.group, &hidden.group, &presets] {
        page.add(group);
    }

    let weak = presets.downgrade();
    preferences.keep(follow(engine.vis.pack.state(), move |state| {
        if let Some(group) = weak.upgrade() {
            group.set_visible(state == State::Ready);
        }
    }));
    let alls = [&loved, &hidden].map(|list| (list.all.clone(), list.most.clone()));
    let look = glib::clone!(
        #[weak]
        preferences,
        #[weak]
        window,
        move |now: std::sync::Arc<seidr_engine::vis::Chosen>| {
            loved.show(
                &preferences,
                &window,
                &now.loved,
                |_| String::new(),
                tr!(vissettings_unlove),
                |v, p| {
                    v.love(p, false);
                },
            );
            let by = |preset: &str| {
                let own = now.hidden.contains(preset);
                if own { tr!(vissettings_hidden_by_you) } else { tr!(vissettings_too_heavy) }.to_owned()
            };
            hidden.show(&preferences, &window, &now.all_hidden(), by, tr!(vissettings_unhide), |v, p| v.unhide(p));
        }
    );
    let look = Rc::new(look);
    for (all, most) in alls {
        let look = Rc::downgrade(&look);
        all.connect_activated(move |_| {
            most.set(usize::MAX);
            if let (Some(look), Ok(engine)) = (look.upgrade(), backend::engine()) {
                look(engine.vis.now());
            }
        });
    }
    preferences.keep(follow(engine.vis.watch(), move |now| look(now)));
    let view = adw::ToolbarView::builder().content(&page).build();
    view.add_top_bar(&adw::HeaderBar::new());
    preferences.open(&adw::NavigationPage::new(&view, tr!(vissettings_title)));
}

/// More than this only for whoever asks: a slow computer can have hundreds that are too heavy.
const FIRST: usize = 50;

struct List {
    group: adw::PreferencesGroup,
    all: adw::ButtonRow,
    /// How many show.
    most: Rc<Cell<usize>>,
    rows: RefCell<Vec<(String, adw::ActionRow)>>,
    /// The one that gets the keyboard, once it's here.
    back_to: RefCell<Option<String>>,
}

fn lists(title: &str, hint: &str) -> List {
    let group = adw::PreferencesGroup::builder().title(title).description(hint).build();
    let all = adw::ButtonRow::builder().title(tr!(home_see_all)).build();
    List { group, all, most: Rc::new(Cell::new(FIRST)), rows: RefCell::default(), back_to: RefCell::default() }
}

impl List {
    fn show(
        &self,
        preferences: &Rc<Preferences>,
        window: &Window,
        presets: &BTreeSet<String>,
        why: impl Fn(&str) -> String,
        undo: &str,
        undoes: fn(&seidr_engine::vis::Visualiser, &str),
    ) {
        let mut rows = self.rows.borrow_mut();
        let mut presets: Vec<&String> = presets.iter().collect();
        seidr_i18n::sort_by_name(&mut presets, |preset| vis::name(preset));
        let back_to = self.back_to.take().and_then(|back| presets.iter().position(|preset| **preset == back));
        if back_to.is_some_and(|at| at >= self.most.get()) {
            self.most.set(usize::MAX);
        }
        let more = presets.len() > self.most.get();
        presets.truncate(self.most.get());
        if self.all.parent().is_some() {
            self.group.remove(&self.all);
        }
        if rows.iter().map(|(preset, _)| preset).eq(presets.iter().copied()) {
            if more {
                self.group.add(&self.all);
            }
            return;
        }
        // One that goes mustn't take the keyboard with it.
        let had = rows.iter().position(|(_, row)| row.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN));
        rows.drain(..).for_each(|(_, row)| self.group.remove(&row));
        for preset in presets {
            let preset = preset.clone();
            let hints = [why(&preset), vis::folder(&preset)];
            let hint = hints.iter().filter(|h| !h.is_empty()).map(String::as_str).collect::<Vec<_>>().join(" · ");
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(vis::name(&preset)))
                .subtitle(glib::markup_escape_text(&hint))
                .activatable(true)
                .title_lines(2)
                .subtitle_lines(1)
                .build();
            let button = gtk::Button::builder().label(undo).valign(gtk::Align::Center).css_classes(["flat"]).build();
            button.connect_clicked(glib::clone!(
                #[strong]
                preset,
                move |_| {
                    if let Ok(engine) = backend::engine() {
                        undoes(&engine.vis, &preset);
                    }
                }
            ));
            row.add_suffix(&button);
            row.connect_activated(glib::clone!(
                #[weak]
                preferences,
                #[weak]
                window,
                #[strong]
                preset,
                move |_| {
                    preferences.dialog.force_close();
                    visualiser::preview(&window, &preset);
                }
            ));
            self.group.add(&row);
            rows.push((preset, row));
        }
        if more {
            self.group.add(&self.all);
        }
        if let Some((_, row)) = back_to.or(had).and_then(|at| rows.get(at).or(rows.last())) {
            row.grab_focus();
        }
    }
}
