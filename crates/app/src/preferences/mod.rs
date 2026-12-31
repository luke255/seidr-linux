//! Settings: one page, its parts always in this order, with what few people change behind Advanced settings.
//!
//! A job adds its rows in `fill` with [`Preferences::add`], saying which part and whether they're advanced: that only hides
//! them, and never resets what they set. Every new one has to be put on one side or the other.

mod account_card;
pub mod allowed;
mod backup;
mod licences;
mod lists;
pub mod log;
mod playback;
pub mod visualiser;

use std::cell::RefCell;

use adw::prelude::*;
use gtk::glib;
use seidr_engine::bluetooth::Radio;
use seidr_i18n::tr;

use crate::{
    about, accounts, backend,
    browse::{self, Held},
    config,
    state::{Kind, State},
    theme::ColourPicker,
    window::Window,
};

/// In the order they show, after the account card and before the Advanced settings switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Accounts,
    /// Under Accounts, with no heading of its own.
    KidsAndGuests,
    /// The colour picker, "Only on this device", how playlists are ordered and the visualiser.
    Appearance,
    Playback,
    Downloads,
    /// One queue on them all, and who and what may reach this one.
    Devices,
    Library,
    /// A file of settings, and the client certificate.
    Backup,
    About,
}

impl Part {
    const ALL: [Self; 9] = [
        Self::Accounts,
        Self::KidsAndGuests,
        Self::Appearance,
        Self::Playback,
        Self::Downloads,
        Self::Devices,
        Self::Library,
        Self::Backup,
        Self::About,
    ];

    fn title(self, kind: Option<Kind>) -> &'static str {
        match self {
            Self::Accounts => tr!(accounts_title),
            Self::KidsAndGuests => "",
            Self::Appearance => tr!(settings_appearance),
            Self::Playback => tr!(settings_playback),
            Self::Downloads => tr!(settings_downloads_data),
            Self::Devices => tr!(settings_your_devices),
            Self::Library => tr!(settings_library),
            // Only a grown-up's are backed up.
            Self::Backup if kind == Some(Kind::GrownUp) => tr!(settings_backup_connection),
            Self::Backup => tr!(settings_connection),
            Self::About => tr!(settings_about),
        }
    }

    /// Kids and the guest don't keep others' logins.
    fn is_for(self, kind: Option<Kind>) -> bool {
        !kind.is_some_and(Kind::is_limited) || self != Self::KidsAndGuests
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    Always,
    /// Only with Advanced settings on.
    Advanced,
}

pub struct Preferences {
    pub dialog: adw::PreferencesDialog,
    state: State,
    groups: [adw::PreferencesGroup; 9],
    advanced: RefCell<Vec<gtk::Widget>>,
    /// What its rows keep going.
    going: RefCell<Vec<Held>>,
}

impl Preferences {
    /// Adds a row (`AdwActionRow`, `AdwSwitchRow` and the like) to the end of a part.
    pub fn add(&self, part: Part, row: &impl IsA<gtk::Widget>, shown: Shown) {
        self.groups[part as usize].add(row);
        if shown == Shown::Advanced {
            self.advanced.borrow_mut().push(row.clone().upcast());
        }
    }

    /// Whose they are.
    pub fn kind(&self) -> Option<Kind> {
        self.state.kind()
    }

    /// Goes on until the dialog's closed.
    pub fn keep(&self, held: Held) {
        self.going.borrow_mut().push(held);
    }

    /// Shows a page over this one, with a Back of its own.
    pub fn open(&self, page: &adw::NavigationPage) {
        self.dialog.push_subpage(page);
    }

    /// For an advanced row that only sometimes has something to do: hides it, or shows it if they're shown.
    pub fn hider(&self) -> impl Fn(&adw::PreferencesRow, bool) + 'static {
        let state = self.state.clone();
        move |row, there| {
            row.set_sensitive(there);
            row.set_visible(there && state.advanced());
        }
    }

    /// Hides what's advanced, and any part left with nothing in it.
    fn arrange(advanced: &[gtk::Widget], groups: &[(adw::PreferencesGroup, bool, bool)], on: bool) {
        for row in advanced {
            row.set_visible(on && row.get_sensitive());
        }
        for (group, always, any) in groups {
            group.set_visible(*always || (on && *any));
        }
    }
}

/// A row that opens another page.
pub fn link(title: &str, hint: &str, icon: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).subtitle(hint).activatable(true).build();
    row.add_prefix(&gtk::Image::from_icon_name(icon));
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    row
}

/// A switch, pressed anywhere on its row.
pub fn switch(title: &str, hint: &str, icon: &str) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder().title(title).subtitle(hint).build();
    row.add_prefix(&gtk::Image::from_icon_name(icon));
    row
}

/// Every job's rows.
fn fill(preferences: &std::rc::Rc<Preferences>, window: &Window) {
    accounts::fill(preferences, preferences.state.kind());
    let picker = ColourPicker::default();
    picker.connect_chosen(accounts::keep_theme);
    for edge in ["margin-top", "margin-bottom", "margin-start", "margin-end"] {
        picker.set_property(edge, 12);
    }
    let colour = adw::PreferencesRow::builder().title(tr!(settings_colour)).child(&picker).activatable(false).build();
    // Tab goes to the colours themselves.
    colour.set_focusable(false);
    preferences.add(Part::Appearance, &colour, Shown::Always);
    // The guest's goes nowhere else anyway.
    if preferences.state.kind() != Some(Kind::Guest)
        && let Some(here) = accounts::theme_here_row()
    {
        preferences.add(Part::Appearance, &here, Shown::Advanced);
    }
    preferences.add(Part::Appearance, &browse::usual_order_row(), Shown::Advanced);
    if preferences.state.kind() == Some(Kind::GrownUp) {
        lists::hide_kids(preferences);
    }
    lists::fill(preferences);
    playback::fill(preferences);
    visualiser::fill(preferences, window);
    if preferences.state.kind() == Some(Kind::GrownUp) {
        backup::fill(preferences, window);
    }
    accounts::certificate::fill(preferences);
    // What's new, the version and Say hello are in there. The rest of this part isn't.
    let about = link(&tr!(about_app, app = "Seiðr"), config::VERSION, "help-about-symbolic");
    about.connect_activated(glib::clone!(
        #[weak]
        window,
        move |_| about::present(&window)
    ));
    preferences.add(Part::About, &about, Shown::Always);
    let licences = link(tr!(settings_licences), tr!(settings_licences_hint), "x-office-document-symbolic");
    licences.connect_activated(glib::clone!(
        #[weak]
        preferences,
        move |_| preferences.open(&licences::page(&preferences))
    ));
    preferences.add(Part::About, &licences, Shown::Always);
    let share = link(tr!(settings_share_log), tr!(settings_share_log_hint), "text-x-generic-symbolic");
    share.connect_activated(glib::clone!(
        #[weak]
        preferences,
        move |_| preferences.open(&log::page(&preferences))
    ));
    preferences.add(Part::About, &share, Shown::Advanced);
}

/// Lyrics from elsewhere when the server has none, which isn't a kid's to choose, nor the guest's.
fn lyrics_row(preferences: &Preferences) {
    if preferences.state.kind().is_some_and(Kind::is_limited) {
        return;
    }
    let Ok(engine) = backend::engine() else { return };
    let hint = tr!(settings_lyrics_lookup_hint);
    let look_up = switch(tr!(settings_lyrics_lookup), hint, "seidr-lyrics-symbolic");
    look_up.set_active(engine.choices.now().look_up_lyrics);
    look_up.connect_active_notify(|row| {
        if let Ok(engine) = backend::engine() {
            engine.choices.set_look_up_lyrics(row.is_active());
        }
    });
    preferences.add(Part::Playback, &look_up, Shown::Advanced);
    // It may be switched on another device.
    let weak = look_up.downgrade();
    preferences.keep(browse::follow(engine.choices.watch(), move |now| {
        if let Some(row) = weak.upgrade() {
            row.set_active(now.look_up_lyrics);
        }
    }));
}

/// Whether people near are looked for, and can find this computer, over Bluetooth. Only on a computer that has it, and not for
/// the guest, who has no queue to share.
pub fn near_row(preferences: &Preferences) {
    let Ok(engine) = backend::engine() else { return };
    if preferences.state.kind() == Some(Kind::Guest) || *engine.sharing.bluetooth().borrow() == Radio::None {
        return;
    }
    let row = switch(tr!(settings_near), tr!(share_near_ask), "bluetooth-symbolic");
    row.set_active(*engine.sharing.lets_near().borrow() == Some(true));
    row.connect_active_notify(|row| {
        if let Ok(engine) = backend::engine()
            && *engine.sharing.lets_near().borrow() != Some(row.is_active())
        {
            engine.sharing.let_near(row.is_active());
        }
    });
    preferences.add(Part::Devices, &row, Shown::Always);
    let weak = row.downgrade();
    preferences.keep(browse::follow(engine.sharing.lets_near(), move |lets| {
        if let Some(row) = weak.upgrade() {
            row.set_active(lets == Some(true));
        }
    }));
}

pub fn dialog(window: &Window) -> adw::PreferencesDialog {
    make(window).0
}

fn make(window: &Window) -> (adw::PreferencesDialog, std::rc::Rc<Preferences>) {
    let state = window.state();
    let dialog = adw::PreferencesDialog::builder()
        .title(tr!(settings_title))
        .search_enabled(true)
        .content_width(640)
        .content_height(720)
        .build();
    let page = adw::PreferencesPage::new();
    dialog.add(&page);

    let card = adw::PreferencesGroup::new();
    card.add(&account_card::new(window));
    page.add(&card);

    let kind = state.kind();
    let groups = Part::ALL.map(|part| adw::PreferencesGroup::builder().title(part.title(kind)).build());
    let preferences = std::rc::Rc::new(Preferences {
        dialog: dialog.clone(),
        state: state.clone(),
        groups,
        advanced: RefCell::default(),
        going: RefCell::default(),
    });
    fill(&preferences, window);
    #[cfg(feature = "gallery")]
    if window.is_gallery() {
        crate::gallery::fill_preferences(&preferences);
    }

    let advanced = preferences.advanced.borrow().clone();
    let groups: Vec<_> = Part::ALL
        .into_iter()
        .zip(&preferences.groups)
        .map(|(part, group)| {
            let rows: Vec<_> = (0..).map_while(|i| group.row(i)).collect();
            let here = part.is_for(kind) && !rows.is_empty();
            let always = here && rows.iter().any(|row| !advanced.contains(row));
            page.add(group);
            (group.clone(), always, here)
        })
        .collect();
    Preferences::arrange(&advanced, &groups, state.advanced());

    let last = adw::PreferencesGroup::new();
    let all = switch(tr!(settings_advanced), tr!(settings_advanced_hint), "preferences-other-symbolic");
    preferences.state.bind_property("advanced", &all, "active").sync_create().bidirectional().build();
    last.add(&all);
    page.add(&last);

    // What it shows goes in above it, so stay with the switch rather than lose it off the bottom.
    let to_the_end = glib::clone!(
        #[weak]
        page,
        move || {
            page.add_tick_callback({
                let frames = std::cell::Cell::new(0);
                move |page, _| {
                    if let Some(a) = scroller(page.upcast_ref()).map(|s| s.vadjustment()) {
                        a.set_value(a.upper() - a.page_size());
                    }
                    frames.set(frames.get() + 1);
                    if frames.get() < 3 { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
                }
            });
        }
    );
    let focus = gtk::EventControllerFocus::new();
    focus.connect_enter({
        let to_the_end = to_the_end.clone();
        move |_| to_the_end()
    });
    all.add_controller(focus);
    show_what_search_finds(&dialog, &state, advanced.clone());
    let handler = state.connect_advanced_notify(move |state| {
        Preferences::arrange(&advanced, &groups, state.advanced());
        accounts::keep_advanced(state.advanced());
        // Not when it's the search that needed them.
        if state.advanced() && all.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN) {
            to_the_end();
        }
    });
    // They were somebody else's.
    let whose = state.account().map(|a| a.id);
    let left = state.connect_account_notify(glib::clone!(
        #[weak]
        dialog,
        move |state| {
            if state.account().map(|a| a.id) != whose {
                dialog.force_close();
            }
        }
    ));
    let handlers = RefCell::new(Some([handler, left]));
    let whole = preferences.clone();
    dialog.connect_closed(move |_| {
        preferences.going.take();
        for handler in handlers.take().into_iter().flatten() {
            state.disconnect(handler);
        }
    });
    (dialog, whole)
}

/// The dialog's search finds what's behind Advanced settings, but pressing it there leaves it hidden.
fn show_what_search_finds(dialog: &adw::PreferencesDialog, state: &State, advanced: Vec<gtk::Widget>) {
    fn lists(widget: &gtk::Widget, found: &mut Vec<gtk::ListBox>) {
        if let Some(list) = widget.downcast_ref::<gtk::ListBox>() {
            return found.push(list.clone());
        }
        let mut child = widget.first_child();
        while let Some(c) = child {
            lists(&c, found);
            child = c.next_sibling();
        }
    }
    let mut found = vec![];
    // It's in the dialog itself only once that's on screen.
    if let Some(inside) = dialog.child() {
        lists(&inside, &mut found);
    }
    for list in found {
        let (state, advanced) = (state.downgrade(), advanced.clone());
        list.connect_row_activated(move |_, pressed| {
            // One of the results, which only has the name of the row it's for.
            let Some(name) = pressed.downcast_ref::<adw::PreferencesRow>().map(|row| row.title()) else { return };
            let named = |row: &&gtk::Widget| {
                row.downcast_ref::<adw::PreferencesRow>().is_some_and(|row| row.title() == name) && !row.is_visible()
            };
            if let (Some(row), Some(state)) = (advanced.iter().find(named).cloned(), state.upgrade()) {
                state.set_advanced(true);
                // Once it has its place, to scroll to.
                let frames = std::cell::Cell::new(0);
                row.add_tick_callback(move |row, _| {
                    frames.set(frames.get() + 1);
                    if frames.get() < 3 {
                        return glib::ControlFlow::Continue;
                    }
                    row.grab_focus();
                    glib::ControlFlow::Break
                });
            }
        });
    }
}

fn scroller(widget: &gtk::Widget) -> Option<gtk::ScrolledWindow> {
    widget.downcast_ref::<gtk::ScrolledWindow>().cloned().or_else(|| {
        let mut child = widget.first_child();
        while let Some(c) = child {
            if let found @ Some(_) = scroller(&c) {
                return found;
            }
            child = c.next_sibling();
        }
        None
    })
}
