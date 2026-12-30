//! What to do about this computer's firewall: which one it is, what lets other devices in, and how to undo that. The engine's
//! `firewall` does the asking. It comes up by itself once a speaker couldn't get in; it's in Settings too, and behind "What to do".

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use adw::prelude::*;
use gtk::glib;
use seidr_core::{connect::Peer, firewall::Kind};
use seidr_engine::{
    connect::{Blocked, Moved},
    firewall::{Firewall, MDNS_PORT, No},
};
use seidr_i18n::tr;

use super::named;
use crate::{
    backend,
    browse::{Held, follow, go},
    preferences, widgets,
    widgets::tall,
    window::Window,
};

/// In the order they're listed.
const KINDS: [Kind; 4] = [Kind::Firewalld, Kind::Ufw, Kind::NixOs, Kind::Other];
/// Longer than devices take to be found.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(10);

thread_local! {
    /// Whether "another device couldn't reach this computer" has been said. Anyone near can bring it about.
    static SAID: Cell<bool> = const { Cell::new(false) };
}

/// Why it's open.
#[derive(Clone)]
pub enum Why {
    Speaker(Peer),
    Caller,
    Asked,
}

/// Something typed or pasted elsewhere, with Copy.
struct Command {
    row: adw::PreferencesRow,
    text: gtk::Label,
}

struct Guide {
    fits: Rc<dyn Fn()>,
    found: RefCell<Option<Firewall>>,
    /// What it says before there's good news.
    head: gtk::Box,
    looking: adw::Spinner,
    rest: gtk::Box,
    /// The button and what's under it: only for one that can be asked.
    asks: gtk::Box,
    allow: gtk::Button,
    /// What came of it, or what it'll ask for.
    said: gtk::Label,
    done: gtk::Box,
    /// It has the close button.
    bar: adw::HeaderBar,
    by_hand: adw::PreferencesGroup,
    which: adw::ComboRow,
    steps: Command,
    opens: adw::ActionRow,
    mdns: adw::ActionRow,
    undo: adw::ExpanderRow,
    /// The same where it's nothing to type.
    undo_words: adw::ActionRow,
    undo_steps: Command,
    going: RefCell<Vec<Held>>,
}

fn words(text: &str, classes: &[&str]) -> gtk::Label {
    let label = gtk::Label::builder().label(text).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).build();
    label.set_justify(gtk::Justification::Center);
    label.set_css_classes(classes);
    label
}

fn command() -> Command {
    let text = gtk::Label::builder().selectable(true).wrap(true).xalign(0.0).hexpand(true).build();
    text.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    text.set_css_classes(&["monospace"]);
    let copy = gtk::Button::builder().icon_name("edit-copy-symbolic").tooltip_text(tr!(log_copy)).build();
    copy.set_css_classes(&["flat"]);
    copy.set_valign(gtk::Align::Center);
    copy.connect_clicked(glib::clone!(
        #[weak]
        text,
        move |copy| {
            copy.clipboard().set_text(&text.label());
            copy.set_icon_name("object-select-symbolic");
            copy.set_tooltip_text(Some(tr!(firewall_copied)));
            copy.announce(tr!(firewall_copied), gtk::AccessibleAnnouncementPriority::Medium);
        }
    ));
    // It's something else that would be copied now.
    text.connect_label_notify(glib::clone!(
        #[weak]
        copy,
        move |_| {
            copy.set_icon_name("edit-copy-symbolic");
            copy.set_tooltip_text(Some(tr!(log_copy)));
        }
    ));
    let both = gtk::Box::builder().spacing(6).build();
    for edge in ["margin-top", "margin-bottom", "margin-start", "margin-end"] {
        both.set_property(edge, 12);
    }
    both.append(&text);
    both.append(&copy);
    let row = adw::PreferencesRow::builder().child(&both).activatable(false).focusable(false).build();
    Command { row, text }
}

/// Over `parent`, or over the window it's in.
pub fn open(parent: &impl IsA<gtk::Widget>, why: Why) {
    let Ok(engine) = backend::engine() else { return };
    let (title, body) = match &why {
        Why::Speaker(peer) => {
            let device = named(&peer.name);
            (tr!(firewall_speaker, device = device), tr!(firewall_speaker_why, device = device))
        }
        Why::Caller => (tr!(firewall_caller).into(), tr!(firewall_why).into()),
        Why::Asked => (tr!(firewall_asked).into(), tr!(firewall_why).into()),
    };
    let head = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    head.append(&words(&title, &["title-2"]));
    head.append(&words(&body, &[]));

    let pill = |words: &str| {
        let button = gtk::Button::builder().label(words).halign(gtk::Align::Center).build();
        button.set_css_classes(&["pill", "suggested-action"]);
        widgets::let_wrap(&button);
        button
    };
    let allow = pill(tr!(firewall_allow));
    let said = words(tr!(firewall_allow_hint), &["dimmed"]);
    let done = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).visible(false).build();
    done.append(&words(tr!(firewall_done), &["title-2"]));

    let by_hand = adw::PreferencesGroup::new();
    let names = gtk::StringList::new(&["firewalld", "ufw", "NixOS", tr!(firewall_another)]);
    let which = adw::ComboRow::builder().title(tr!(firewall_which)).model(&names).build();
    which.set_subtitle(tr!(firewall_guess));
    let steps = command();
    by_hand.add(&which);
    by_hand.add(&steps.row);

    let what = adw::PreferencesGroup::builder().title(tr!(firewall_opens)).build();
    let opens = adw::ActionRow::builder().subtitle(tr!(firewall_opens_ours)).build();
    let mdns = adw::ActionRow::builder().title(format!("UDP {MDNS_PORT}")).build();
    mdns.set_subtitle(tr!(firewall_opens_mdns));
    let undo = adw::ExpanderRow::builder().title(tr!(firewall_undo)).build();
    let undo_steps = command();
    undo.add_row(&undo_steps.row);
    what.add(&opens);
    what.add(&mdns);
    let undo_words = adw::ActionRow::builder().title(tr!(firewall_undo)).subtitle(tr!(firewall_undo_nixos)).build();
    what.add(&undo);
    what.add(&undo_words);

    let rest = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(24).visible(false).build();
    let button = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
    button.append(&allow);
    button.append(&said);
    rest.append(&button);
    rest.append(&by_hand);
    rest.append(&what);

    let looking = adw::Spinner::builder().height_request(32).build();
    let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(24).build();
    for edge in ["margin-bottom", "margin-start", "margin-end"] {
        all.set_property(edge, 18);
    }
    all.append(&head);
    all.append(&looking);
    all.append(&done);
    all.append(&rest);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .child(&all)
        .build();
    let view = adw::ToolbarView::builder().content(&scroller).build();
    let bar = adw::HeaderBar::new();
    bar.set_show_title(false);
    view.add_top_bar(&bar);
    let dialog = adw::Dialog::builder().title(tr!(firewall_title)).content_width(500).child(&view).build();

    let guide = Rc::new(Guide {
        fits: tall::fits(&dialog, &scroller, &all),
        found: RefCell::default(),
        head,
        looking,
        rest,
        asks: button.clone(),
        allow: allow.clone(),
        said,
        done: done.clone(),
        bar,
        by_hand,
        which: which.clone(),
        steps,
        opens,
        mdns,
        undo: undo.clone(),
        undo_words,
        undo_steps,
        going: RefCell::default(),
    });
    // Once it can get in, or they say it can.
    if let Why::Speaker(peer) = why {
        let again = pill(tr!(common_try_again));
        done.append(&again);
        let by_hand = gtk::Button::builder().label(tr!(common_try_again)).halign(gtk::Align::Center).build();
        by_hand.set_css_classes(&["pill"]);
        widgets::let_wrap(&by_hand);
        guide.rest.append(&by_hand);
        for button in [again, by_hand] {
            let (dialog, peer) = (dialog.downgrade(), peer.clone());
            let parent = parent.clone().upcast::<gtk::Widget>().downgrade();
            button.connect_clicked(move |_| {
                if let Some(dialog) = dialog.upgrade() {
                    dialog.close();
                }
                play_there(peer.clone(), parent.clone());
            });
        }
    }
    let weak = Rc::downgrade(&guide);
    which.connect_selected_notify(move |_| {
        if let Some(guide) = weak.upgrade() {
            guide.look();
        }
    });
    let weak = Rc::downgrade(&guide);
    undo.connect_expanded_notify(move |_| {
        if let Some(guide) = weak.upgrade() {
            (guide.fits)();
        }
    });
    let weak = Rc::downgrade(&guide);
    allow.connect_clicked(move |_| {
        if let Some(guide) = weak.upgrade() {
            guide.allow();
        }
    });
    let weak = Rc::downgrade(&guide);
    guide.going.borrow_mut().push(go(async move {
        let found = engine.connect.firewall().await;
        if let Some(guide) = weak.upgrade() {
            guide.show(found);
        }
    }));
    let kept = RefCell::new(Some(guide));
    dialog.connect_closed(move |_| drop(kept.take()));
    dialog.present(Some(parent));
}

impl Guide {
    fn show(&self, found: Firewall) {
        self.looking.set_visible(false);
        self.rest.set_visible(true);
        self.asks.set_visible(found.sure);
        // One that's been asked is known, and does it at a press.
        self.which.set_visible(!found.sure);
        self.opens.set_title(&format!("TCP {}", found.ports()));
        let at = KINDS.iter().position(|k| *k == found.kind).unwrap_or(KINDS.len() - 1);
        self.found.replace(Some(found));
        self.which.set_selected(at as u32);
        self.look();
        if self.asks.is_visible() {
            self.allow.grab_focus();
        }
    }

    fn look(&self) {
        let found = self.found.borrow();
        let Some(found) = found.as_ref() else { return };
        let kind = KINDS.get(self.which.selected() as usize).copied().unwrap_or(Kind::Other);
        let steps = found.steps(kind);
        self.by_hand.set_title(if found.sure { tr!(firewall_by_hand) } else { "" });
        self.by_hand.set_description(Some(match kind {
            Kind::Firewalld | Kind::Ufw => tr!(firewall_terminal),
            Kind::NixOs => tr!(firewall_nixos),
            Kind::Other => tr!(firewall_other),
        }));
        self.steps.row.set_visible(steps.is_some());
        // ufw lets that in by itself, and nothing here changes it.
        self.mdns.set_visible(kind != Kind::Ufw);
        let undo = steps.as_ref().and_then(|s| s.undo.as_deref());
        self.undo.set_visible(undo.is_some());
        self.undo_words.set_visible(steps.is_some() && undo.is_none());
        self.undo_steps.text.set_label(undo.unwrap_or_default());
        self.steps.text.set_label(steps.as_ref().map_or("", |s| &s.allow));
        (self.fits)();
    }

    fn allow(self: &Rc<Self>) {
        let (Ok(engine), Some(found)) = (backend::engine(), self.found.borrow().clone()) else { return };
        self.allow.set_sensitive(false);
        self.said.set_label(tr!(firewall_allow_hint));
        let weak = Rc::downgrade(self);
        // Closing this takes nothing back: the system may be asking for the password already.
        go(async move {
            let done = engine.connect.let_in(found).await;
            let Some(guide) = weak.upgrade() else { return };
            guide.allow.set_sensitive(true);
            guide.allow.grab_focus();
            match done {
                Ok(()) => {
                    guide.head.set_visible(false);
                    guide.rest.set_visible(false);
                    guide.done.set_visible(true);
                    guide.done.announce(tr!(firewall_done), gtk::AccessibleAnnouncementPriority::Medium);
                    // What had the focus is gone, and with nothing in its place Esc wouldn't close this.
                    if !guide.done.child_focus(gtk::DirectionType::TabForward) {
                        guide.bar.child_focus(gtk::DirectionType::TabForward);
                    }
                }
                Err(No::Refused) => guide.said.set_label(tr!(firewall_refused)),
                Err(No::Partly) => guide.said.set_label(tr!(firewall_partly)),
                Err(No::Failed(why)) => guide.said.set_label(&tr!(firewall_failed, error = why)),
            }
            (guide.fits)();
        })
        .for_good();
    }
}

/// Once more, and playing: they'd pressed Play on, and it came back paused.
fn play_there(peer: Peer, from: glib::WeakRef<gtk::Widget>) {
    let Ok(engine) = backend::engine() else { return };
    go(async move {
        match engine.connect.play_on(Some(peer)).await {
            Moved::Done => engine.queue.play(),
            Moved::Not(Some(why)) => {
                let window = from.upgrade().and_then(|w| w.root()).and_downcast::<Window>();
                if let Some(window) = window {
                    window.toasts().say(&why);
                }
            }
            Moved::Not(None) => {}
        }
    })
    .for_good();
}

/// For as long as there's this window: whatever couldn't get in is told of, once the window can be seen.
pub fn attend(window: &Window) {
    let Ok(engine) = backend::engine() else { return };
    let weak = window.downgrade();
    follow(engine.connect.blocked(), move |_| {
        if let Some(window) = weak.upgrade() {
            tell(&window);
        }
    })
    .for_good();
    window.connect_map(|window| {
        glib::idle_add_local_once(glib::clone!(
            #[weak]
            window,
            move || tell(&window)
        ));
    });
}

fn tell(window: &Window) {
    let Ok(engine) = backend::engine() else { return };
    if !window.is_mapped() {
        return;
    }
    let blocked = engine.connect.blocked().borrow().clone();
    match blocked {
        None => return,
        Some(Blocked::Speaker(peer)) => open(window, Why::Speaker(peer)),
        Some(Blocked::Caller) if SAID.replace(true) => {}
        Some(Blocked::Caller) => {
            let weak = window.downgrade();
            window.toasts().say_with(tr!(firewall_caller), tr!(firewall_how), move || {
                if let Some(window) = weak.upgrade() {
                    open(&window, Why::Caller);
                }
            });
        }
    }
    engine.connect.blocked_shown();
}

/// The way here from Settings.
pub fn row() -> adw::ActionRow {
    let row = preferences::link(tr!(firewall_title), tr!(firewall_title_hint), "security-high-symbolic");
    row.connect_activated(|row| open(row, Why::Asked));
    row
}

/// The way here from where devices are looked for: it's there once `nobody` has been seen for a while.
pub fn nobody_found(looking: &impl IsA<gtk::Widget>) -> gtk::Button {
    let button = gtk::Button::builder().label(tr!(firewall_nothing_found)).halign(gtk::Align::Center).build();
    button.set_css_classes(&["flat"]);
    button.set_visible(false);
    widgets::let_wrap(&button);
    button.connect_clicked(|button| open(button, Why::Asked));
    let turn = Rc::new(Cell::new(0u32));
    let look = glib::clone!(
        #[weak]
        button,
        move |looking: &gtk::Widget| {
            turn.set(turn.get().wrapping_add(1));
            button.set_visible(false);
            let (now, turn, button) = (turn.get(), turn.clone(), button.downgrade());
            if looking.is_mapped() {
                glib::timeout_add_local_once(PATIENCE, move || {
                    if let Some(button) = button.upgrade().filter(|_| turn.get() == now) {
                        button.set_visible(true);
                    }
                });
            }
        }
    );
    let looking = looking.upcast_ref::<gtk::Widget>();
    looking.connect_map(look.clone());
    looking.connect_unmap(look);
    button
}
