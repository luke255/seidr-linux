//! Private listening: nobody else on the server sees what's played, though it still counts. A grown-up's: a kid always shares,
//! and the guest never does. It's switched in Now Playing's menu, and shown there and in the queue while it's on.

use std::rc::Rc;

use adw::prelude::*;
use gtk::gio;
use seidr_i18n::tr;

use crate::{
    backend,
    browse::follow,
    clean,
    state::{Kind, State},
    window::Window,
};

const ACTION: &str = "private-listening";

fn is_on() -> Option<bool> {
    let engine = backend::engine().ok()?;
    let who = engine.in_use().borrow().account.clone()?;
    Some(!engine.scrobbles.shares(&who))
}

fn set(on: bool) {
    if let Ok(engine) = backend::engine()
        && let Some(who) = engine.in_use().borrow().account.clone()
    {
        engine.scrobbles.share(&who, !on);
    }
}

/// Calls `show` with whether it's on, or none for whoever hasn't the choice, for as long as `of` is there.
fn watch<W: IsA<gtk::Widget>>(window: &Window, of: &W, show: impl Fn(&W, Option<bool>) + 'static) {
    let Ok(engine) = backend::engine() else { return };
    let state = window.state();
    let weak = of.downgrade();
    let look = Rc::new(move |state: &State| {
        if let Some(of) = weak.upgrade() {
            show(&of, is_on().filter(|_| state.kind() == Some(Kind::GrownUp)));
        }
    });
    state.connect_account_notify({
        let look = look.clone();
        move |state| look(state)
    });
    let state = state.downgrade();
    // Another of their devices can switch it too.
    follow(engine.prefs.touched(), move |_| {
        if let Some(state) = state.upgrade() {
            look(&state);
        }
    })
    .for_good();
}

/// `win.private-listening`, there only for whoever has the choice.
pub fn add(window: &Window) {
    watch(window, window, |window, on| {
        if on.is_none() {
            return window.drop_action(ACTION);
        }
        if window.own_action(ACTION).is_none() {
            let toggle =
                |_: &Window, _: &gio::SimpleAction, _: Option<&gtk::glib::Variant>| set(is_on() == Some(false));
            window.add_action_entries([gio::ActionEntry::builder(ACTION).activate(toggle).build()]);
        }
    });
}

/// Its entry in Now Playing's menu, for who has it.
pub fn entry(window: &Window, menu: &gio::Menu) {
    if let Some(on) = is_on().filter(|_| window.own_action(ACTION).is_some()) {
        let words = if on { tr!(private_turn_off) } else { tr!(private_turn_on) };
        menu.append(Some(words), Some("win.private-listening"));
    }
}

/// Under the queue's header while it's on.
pub fn banner(window: &Window) -> gtk::Revealer {
    let (banner, body) = clean::sign("view-conceal-symbolic", tr!(private_on_title), "quiet", || set(false));
    body.set_label(tr!(private_on_body));
    watch(window, &banner, |banner, on| {
        banner.set_reveal_child(on == Some(true));
        banner.set_visible(on == Some(true));
    });
    banner
}

/// On Now Playing while it's on. It opens the queue, where it's switched off.
pub fn pill(window: &Window) -> gtk::Button {
    let pill = clean::sign_pill("view-conceal-symbolic", tr!(private_pill), "quiet");
    watch(window, &pill, |pill, on| pill.set_visible(on == Some(true)));
    pill
}
