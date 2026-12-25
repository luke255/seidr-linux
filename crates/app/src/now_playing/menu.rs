//! Now Playing's ⋮ menu: the song's own, the sleep timer and private listening.

use std::{cell::RefCell, rc::Rc};

use gtk::{gio, glib, prelude::*};
use seidr_core::{queue, server::model::Song};
use seidr_engine::sleep::{Sleep, SleepTimer};
use seidr_i18n::tr;

use crate::{backend, browse::songs, clock, listening::private, reports, window::Window};

/// `within` is what the button's in.
pub fn button(window: &Window, within: &impl IsA<gtk::Widget>) -> gtk::MenuButton {
    // The song it was opened for: another may start while it's open.
    let of = Rc::new(RefCell::new(None::<Song>));
    songs::answer_menu(
        within,
        window,
        glib::clone!(
            #[strong]
            of,
            move |_| of.borrow().clone()
        ),
    );
    let actions = gio::SimpleActionGroup::new();
    let set = gio::SimpleAction::new("in", Some(glib::VariantTy::UINT32));
    let weak = window.downgrade();
    set.connect_activate(move |_, minutes| {
        let minutes = minutes.and_then(|m| m.get::<u32>());
        if let (Some(minutes), Ok(engine), Some(window)) = (minutes, backend::engine(), weak.upgrade())
            && let Sleep::At { clock, .. } = engine.sleep.stop_in(minutes)
        {
            window.toasts().say(&tr!(sleep_set_until, time = clock::time(clock)));
        }
    });
    actions.add_action(&set);
    let plain = |name: &str, f: fn(&SleepTimer), said: &'static str| {
        let action = gio::SimpleAction::new(name, None);
        let weak = window.downgrade();
        action.connect_activate(move |_, _| {
            if let (Ok(engine), Some(window)) = (backend::engine(), weak.upgrade()) {
                f(&engine.sleep);
                window.toasts().say(said);
            }
        });
        actions.add_action(&action);
    };
    plain("end", SleepTimer::stop_at_end_of_song, tr!(sleep_set_end_of_song));
    plain("off", SleepTimer::cancel, tr!(sleep_off_toast));
    within.insert_action_group("sleep", Some(&actions));

    let button = gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text(tr!(common_more)).build();
    let weak = window.downgrade();
    button.set_create_popup_func(move |button| {
        of.replace(backend::engine().ok().and_then(|e| Some(queue::song(e.queue.shown().queue.current()?))));
        button.set_menu_model(weak.upgrade().and_then(|w| make(&w, of.borrow().as_ref()?)).as_ref());
    });
    // Nobody's signed in: it's somebody else's music.
    let whose = glib::clone!(
        #[weak]
        button,
        move |state: &crate::state::State| button.set_visible(state.kind().is_some())
    );
    whose(&window.state());
    window.state().connect_account_notify(whose);
    button
}

fn make(window: &Window, song: &Song) -> Option<gio::Menu> {
    let engine = backend::engine().ok()?;
    let menu = gio::Menu::new();
    menu.append_section(Some(&song.title), &songs::entries(window, song, ""));

    let now = *engine.sleep.watch().borrow();
    let title = match now {
        None => tr!(sleep_timer).to_owned(),
        Some(Sleep::At { clock, .. }) => tr!(sleep_timer_until, time = clock::time(clock)),
        Some(Sleep::EndOfSong) => tr!(sleep_timer_end_of_song).to_owned(),
    };
    let when = gio::Menu::new();
    for minutes in SleepTimer::CHOICES {
        let entry = gio::MenuItem::new(Some(&tr!(sleep_minutes, minutes)), None);
        entry.set_action_and_target_value(Some("sleep.in"), Some(&minutes.to_variant()));
        when.append_item(&entry);
    }
    when.append(Some(tr!(sleep_end_of_song)), Some("sleep.end"));
    let sleep = gio::Menu::new();
    sleep.append_section(None, &when);
    if now.is_some() {
        let off = gio::Menu::new();
        off.append(Some(tr!(sleep_turn_off)), Some("sleep.off"));
        sleep.append_section(None, &off);
    }
    let part = gio::Menu::new();
    part.append_submenu(Some(&title), &sleep);
    if let Some(words) = private::entry() {
        part.append(Some(words), Some("win.private-listening"));
    }
    menu.append_section(None, &part);
    reports::end(&menu, &song.id, "");
    Some(menu)
}
