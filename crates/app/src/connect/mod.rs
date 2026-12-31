//! What other devices bring to the screen here: a code to compare, somebody wanting to sign this one in, and music. The
//! engine's `connect` does the work. All of these can come over anything, and with the window closed.

pub mod firewall;
pub mod play_on;
pub mod sign_in;
pub mod where_to;

use std::{cell::RefCell, sync::Arc};

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_engine::{
    accounts::NotIn,
    connect::{Check, Request, Say, ShownCode, Visit},
};
use seidr_i18n::tr;

use crate::{
    accounts::why_not,
    backend,
    browse::{follow, go},
    preferences::{Part, Preferences, Shown, switch},
    state::Kind,
    together, widgets,
    window::Window,
};

/// Its dialogs' name: the window leaves these up whoever comes or goes.
pub const DIALOG: &str = "from-another-device";
/// Their notifications.
const ASKS: &str = "connect-asks";
const MUSIC: &str = "connect-music";

/// A device's name, or something for one that has none.
pub fn named(device: &str) -> &str {
    if device.is_empty() { tr!(connect_device_fallback) } else { device }
}

/// The engine's words to people. Some go to other devices, in this one's language.
pub fn words(say: &Say) -> String {
    match say {
        Say::NotSignedIn => tr!(connect_not_signed_in).into(),
        Say::UpdateForKids { device } => tr!(connect_update_for_kids, device = named(device)),
        Say::NoAnswer { device } => tr!(connect_no_answer, device = named(device)),
        Say::Lost { device, why } => tr!(connect_lost_why, device = named(device), error = why),
        Say::OtherAccount { device } => tr!(connect_peer_other_account, device = named(device)),
        Say::HasChanged { device } => tr!(connect_peer_changed, device = named(device)),
        Say::UpdateFirst { device } => tr!(connect_update_first, device = named(device)),
        Say::LostConnection { device } => tr!(connect_lost_connection, device = named(device)),
        Say::Unreachable { device } => tr!(connect_peer_unreachable, device = named(device)),
        Say::Firewalled { device } => tr!(connect_firewalled, device = named(device)),
        Say::CantCast { device } => tr!(cast_unreachable, device = named(device)),
        Say::CastTaken { device } => tr!(cast_taken, device = named(device)),
        Say::CantPlay { device, song } => tr!(cast_load_failed, device = named(device), song = song),
        Say::Disconnected { device } => tr!(connect_peer_disconnected, device = named(device)),
        Say::SignedIn { device } => tr!(connect_peer_signed_in, device = named(device)),
        Say::NobodyAnswered { device } => tr!(connect_nobody_answered, device = named(device)),
        Say::NotAllowed { device } => tr!(connect_not_allowed, device = named(device)),
        Say::LockUnknown { device } => tr!(connect_lock_unknown, device = named(device)),
        Say::LockNotTheirs { device } => tr!(connect_lock_not_theirs, device = named(device)),
        Say::LockClosed { device } => tr!(connect_lock_closed, device = named(device)),
        Say::TakenOver { device, here } => tr!(connect_taken_over, device = named(device), here = named(here)),
        Say::NotIn(NotIn::Failed { url, error, api_key }) => why_not(url, error, *api_key),
        Say::OwnNoAnswer { device } => tr!(own_no_answer, device = named(device)),
        Say::Share(what, user) => together::words(what, user),
        // It goes on without asking, and what was chosen here instead is said as that.
        Say::NotIn(NotIn::Exposed | NotIn::Lists | NotIn::Left) => String::new(),
    }
}

/// For as long as the engine runs, window or none.
pub fn start(app: &adw::Application) {
    let Ok(engine) = backend::engine() else { return };
    UP.take();
    let looks = || {
        let app = app.downgrade();
        move || {
            if let Some(app) = app.upgrade() {
                look(&app);
            }
        }
    };
    let [code, request, check] = [looks(), looks(), looks()];
    follow(engine.connect.shown_code(), move |_| code()).for_good();
    follow(engine.connect.request(), move |_| request()).for_good();
    follow(engine.connect.check(), move |_| check()).for_good();
    let (weak, last) = (app.downgrade(), RefCell::new(None::<Visit>));
    follow(engine.connect.visit(), move |visit| {
        let before = last.replace(visit.clone());
        if let Some(app) = backend::still(&weak) {
            music(&app, before.as_ref(), visit.as_ref());
        }
    })
    .for_good();
}

/// For as long as there's this window.
pub fn attend(window: &Window) {
    let Ok(engine) = backend::engine() else { return };
    let sign_in = |window: &Window, _: &gio::SimpleAction, _: Option<&glib::Variant>| sign_in::open(window);
    window.add_action_entries([gio::ActionEntry::builder("sign-in-device").activate(sign_in).build()]);
    play_on::add(window);
    firewall::attend(window);
    let state = window.state().downgrade();
    follow(engine.connect.welcomes_as(), move |name| {
        if let Some(state) = state.upgrade() {
            state.set_welcomes_as(name);
        }
    })
    .for_good();
    let mut messages = engine.connect.messages();
    let weak = window.downgrade();
    go(async move {
        messages.mark_unchanged();
        while messages.changed().await.is_ok() {
            let said = messages.borrow_and_update().clone();
            // Now Playing may be on its way up with it, and this is to be over that.
            glib::timeout_future(std::time::Duration::from_millis(50)).await;
            let Some(window) = weak.upgrade() else { return };
            window.toasts().say(&said);
        }
    })
    .for_good();
    // In a new window, once it can hold a dialog.
    window.connect_map(|window| {
        if let Some(app) = window.application().and_downcast::<adw::Application>() {
            glib::idle_add_local_once(move || look(&app));
            withdraw(MUSIC);
        }
    });
}

fn withdraw(id: &str) {
    if let Some(app) = gio::Application::default() {
        app.withdraw_notification(id);
    }
}

fn notify(app: &adw::Application, id: &str, title: &str, body: Option<&str>) {
    let n = gio::Notification::new(title);
    if body.is_some() {
        n.set_body(body);
    }
    // It opens the window, whoever's in or nobody.
    n.set_default_action("app.now-playing");
    app.send_notification(Some(id), &n);
}

/// It has arrived. The window shows it if it's there, which is all if somebody can see it.
fn music(app: &adw::Application, before: Option<&Visit>, now: Option<&Visit>) {
    let Some(now) = now else { return withdraw(MUSIC) };
    let first = now.queues == 1 && before.is_none_or(|b| b.queues == 0);
    if first && !app.windows().iter().any(|w| w.is_mapped() && !w.is_suspended()) {
        let device = named(&now.from);
        notify(app, MUSIC, &tr!(player_playing_for, user = now.user.as_str(), device = device), None);
    }
}

// -- its dialogs

#[derive(Clone)]
enum Ask {
    Code(ShownCode),
    Request(Arc<Request>),
    Check(Arc<Check>),
}

impl Ask {
    fn is(&self, other: &Ask) -> bool {
        match (self, other) {
            (Ask::Code(a), Ask::Code(b)) => a == b,
            (Ask::Request(a), Ask::Request(b)) => Arc::ptr_eq(a, b),
            (Ask::Check(a), Ask::Check(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

thread_local!(static UP: RefCell<Vec<(Ask, adw::AlertDialog)>> = RefCell::default());

/// Puts up what's asked, and takes away what isn't any more.
fn look(app: &adw::Application) {
    let Ok(engine) = backend::engine() else { return };
    let connect = &engine.connect;
    let wanted: Vec<Ask> = [
        connect.shown_code().borrow().clone().map(Ask::Code),
        connect.request().borrow().clone().map(Ask::Request),
        connect.check().borrow().clone().map(Ask::Check),
    ]
    .into_iter()
    .flatten()
    .collect();
    let gone = UP.with_borrow_mut(|up| {
        // One whose window was closed goes up again in the next.
        let (stay, gone) = up.drain(..).partition(|(a, d)| d.root().is_some() && wanted.iter().any(|w| w.is(a)));
        *up = stay;
        gone
    });
    for (_, dialog) in gone {
        dialog.force_close();
    }
    let new: Vec<_> = UP.with_borrow(|up| wanted.into_iter().filter(|w| !up.iter().any(|(a, _)| a.is(w))).collect());
    let window = app.windows().into_iter().find_map(|w| w.downcast::<Window>().ok());
    let Some(window) = window else {
        match new.first() {
            Some(Ask::Code(c)) => {
                let same = tr!(login_check_same_code, device = named(&c.from));
                notify(app, ASKS, tr!(login_pairing_code), Some(&format!("{}\n{same}", spaced(&c.code))));
            }
            Some(Ask::Request(r)) => notify(app, ASKS, tr!(login_sign_in_this_device), Some(&wants(r))),
            // Asked for in the window, so it was there a moment ago.
            Some(Ask::Check(_)) => {}
            None => withdraw(ASKS),
        }
        return;
    };
    withdraw(ASKS);
    if new.is_empty() {
        return;
    }
    for ask in new {
        let dialog = match &ask {
            Ask::Code(c) => code_dialog(c),
            Ask::Request(r) => request_dialog(r),
            Ask::Check(c) => check_dialog(c),
        };
        dialog.set_widget_name(DIALOG);
        dialog.present(Some(&window));
        UP.with_borrow_mut(|up| up.push((ask, dialog)));
    }
    if window.is_suspended() || !window.is_active() {
        window.present();
    }
}

/// "123 456"
fn spaced(code: &str) -> String {
    let (a, b) = code.split_at_checked(3).unwrap_or((code, ""));
    format!("{a} {b}")
}

fn big(code: &str) -> gtk::Label {
    let label = gtk::Label::builder().label(spaced(code)).css_classes(["pairing-code"]).build();
    // Digit by digit, not as a number.
    let digits: Vec<_> = code.chars().map(String::from).collect();
    label.update_property(&[gtk::accessible::Property::Label(&digits.join(" "))]);
    label
}

/// Nobody here can send it away: it goes once the other device's owner has answered.
fn code_dialog(code: &ShownCode) -> adw::AlertDialog {
    adw::AlertDialog::builder()
        .heading(tr!(login_pairing_code))
        .body(tr!(login_check_same_code, device = named(&code.from)))
        .extra_child(&big(&code.code))
        .can_close(false)
        .build()
}

fn wants(r: &Request) -> String {
    let device = named(&r.from);
    if r.kid {
        tr!(login_sign_in_request_kid, device = device, user = r.username.as_str(), server = r.server.as_str())
    } else {
        tr!(login_sign_in_request, device = device, user = r.username.as_str(), server = r.server.as_str())
    }
}

fn request_dialog(r: &Arc<Request>) -> adw::AlertDialog {
    let dialog = question(tr!(login_sign_in_this_device), &wants(r), tr!(login_dont_allow), tr!(login_allow));
    let r = r.clone();
    dialog.connect_response(None, move |_, said| r.answer.give(said == "yes"));
    dialog
}

fn check_dialog(c: &Arc<Check>) -> adw::AlertDialog {
    let device = named(&c.peer.name);
    let (heading, means) = match &c.signs_in {
        None => (tr!(login_play_on_peer, device = device), tr!(login_will_play).to_owned()),
        Some(user) if c.kid => (tr!(login_sign_in_peer, device = device), tr!(login_will_sign_in_kid, user = user)),
        Some(user) => (tr!(login_sign_in_peer, device = device), tr!(login_will_sign_in, user = user)),
    };
    let same = tr!(login_check_this_code, device = device);
    let dialog = question(&heading, &same, tr!(login_cancel), tr!(login_it_matches));
    let under = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    under.append(&big(&c.code));
    under.append(&gtk::Label::builder().label(means).wrap(true).justify(gtk::Justification::Center).build());
    dialog.set_extra_child(Some(&under));
    let c = c.clone();
    dialog.connect_response(None, move |_, said| c.answer.give(said == "yes"));
    dialog
}

pub fn question(heading: &str, body: &str, no: &str, yes: &str) -> adw::AlertDialog {
    let dialog =
        adw::AlertDialog::builder().heading(heading).body(body).default_response("no").close_response("no").build();
    dialog.add_responses(&[("no", no), ("yes", yes)]);
    dialog.set_response_appearance("yes", adw::ResponseAppearance::Suggested);
    dialog
}

// -- Settings, Your devices

pub fn fill(preferences: &Preferences) {
    let Ok(engine) = backend::engine() else { return };
    // The guest account is whoever's visiting.
    if !engine.in_use().borrow().account.as_ref().is_some_and(|w| w.login.guest) {
        let one = switch(tr!(settings_one_queue), tr!(settings_one_queue_hint), "seidr-queue-symbolic");
        one.set_active(engine.own.is_on());
        one.connect_active_notify(|row| {
            if let Ok(engine) = backend::engine() {
                engine.own.set_on(row.is_active());
            }
        });
        preferences.add(Part::Devices, &one, Shown::Advanced);
    }
    crate::preferences::near_row(preferences);
    // Whose device it is isn't a kid's to say, nor a visitor's.
    if preferences.kind() != Some(Kind::GrownUp) {
        return;
    }
    let anyone = switch(tr!(settings_anyone_plays), tr!(settings_anyone_plays_hint), "network-wireless-symbolic");
    anyone.set_active(engine.connect.anyone_plays());
    anyone.connect_active_notify(|row| {
        if let Ok(engine) = backend::engine() {
            engine.connect.let_anyone_play(row.is_active());
        }
    });
    preferences.add(Part::Devices, &anyone, Shown::Advanced);

    let port = widgets::number_row(f64::from(u16::MAX));
    port.set_title(tr!(settings_connect_port));
    port.set_subtitle(tr!(settings_connect_port_hint));
    port.add_prefix(&gtk::Image::from_icon_name("network-wired-symbolic"));
    port.set_value(engine.connect.fixed_port().unwrap_or(0).into());
    port.connect_value_notify(|row| {
        if let Ok(engine) = backend::engine() {
            let port = row.value() as u16;
            engine.connect.fix_port((port > 0).then_some(port));
        }
    });
    preferences.add(Part::Devices, &port, Shown::Advanced);
    // Always there: another device's message may send them to it.
    preferences.add(Part::Devices, &firewall::row(), Shown::Always);
}
