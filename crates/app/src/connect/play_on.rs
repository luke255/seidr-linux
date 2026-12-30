//! Play on: where the music plays, chosen from the devices nearby, and the volume of the one it's on.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
};

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::{connect::Peer, palette::portable_key};
use seidr_engine::{connect::Moved, sound::Steps};
use seidr_i18n::tr;

use super::{named, sign_in::icon};
use crate::{
    backend,
    browse::{Held, follow, go},
    theme::Theme,
    together::{self, only_adds},
    window::Window,
};

/// Where it's playing, if not here.
fn active() -> Option<Peer> {
    backend::engine().ok()?.connect.plays_on().borrow().clone()
}

/// `win.play-on`, and the volume's keys.
pub fn add(window: &Window) {
    let press = |up: bool| {
        move |_: &Window, _: &gio::SimpleAction, _: Option<&glib::Variant>| {
            if let Ok(engine) = backend::engine() {
                engine.queue.player().press_volume(up);
            }
        }
    };
    let open = |window: &Window, _: &gio::SimpleAction, _: Option<&glib::Variant>| {
        // Where somebody else's queue plays is theirs to say.
        if window.state().in_anothers() { together::open(window) } else { open(window) }
    };
    window.add_action_entries([
        gio::ActionEntry::builder("play-on").activate(open).build(),
        gio::ActionEntry::builder("volume-up").activate(press(true)).build(),
        gio::ActionEntry::builder("volume-down").activate(press(false)).build(),
    ]);
    if let Some(action) = window.own_action("play-on") {
        window.state().playing().bind_property("queued", &action, "enabled").sync_create().build();
    }
    let Ok(engine) = backend::engine() else { return };
    let weak = window.downgrade();
    follow(engine.queue.watch(), move |shown| {
        let Some(window) = weak.upgrade() else { return };
        for name in ["volume-up", "volume-down"] {
            if let Some(action) = window.own_action(name) {
                action.set_enabled(shown.steps.is_some() && !window.state().only_adds());
            }
        }
    })
    .for_good();
    let say = |_: &Window| {
        if let Ok(engine) = backend::engine() {
            engine.connect.set_colour(&portable_key(&Theme::get().key(), Theme::accent()));
        }
    };
    say(window);
    Theme::get().connect_changed(window, say);
}

/// Lit while the music's on another device.
pub fn button() -> gtk::Button {
    let button = gtk::Button::builder()
        .icon_name("seidr-play-on-symbolic")
        .tooltip_text(tr!(player_play_on_another_device))
        .action_name("win.play-on")
        .css_classes(["flat", "circular"])
        .valign(gtk::Align::Center)
        .build();
    if let Ok(engine) = backend::engine() {
        let weak = button.downgrade();
        follow(engine.connect.plays_on(), move |on| {
            let Some(button) = weak.upgrade() else { return };
            if on.is_some() { button.add_css_class("on") } else { button.remove_css_class("on") }
        })
        .for_good();
        let weak = button.downgrade();
        follow(engine.sharing.joined(), move |joined| {
            let Some(button) = weak.upgrade() else { return };
            // Not here's to say. An action of its own would switch it on again.
            button.set_action_name(joined.is_none().then_some("win.play-on"));
            if joined.is_some() {
                button.set_sensitive(false);
            }
        })
        .for_good();
    }
    button
}

/// Which device it's on. It opens the choice.
pub fn pill() -> gtk::Button {
    let (image, words) = (gtk::Image::new(), gtk::Label::builder().ellipsize(gtk::pango::EllipsizeMode::End).build());
    let face = gtk::Box::builder().spacing(6).build();
    face.append(&image);
    face.append(&words);
    let pill = gtk::Button::builder()
        .child(&face)
        .action_name("win.play-on")
        .halign(gtk::Align::Center)
        .css_classes(["sign-pill", "quiet"])
        .visible(false)
        .build();
    if let Ok(engine) = backend::engine() {
        let weak = pill.downgrade();
        follow(engine.connect.plays_on(), move |on| {
            let Some(pill) = weak.upgrade() else { return };
            if let Some(peer) = &on {
                image.set_icon_name(Some(icon(&peer.kind)));
                words.set_label(&tr!(player_playing_on, device = named(&peer.name)));
            }
            pill.set_visible(on.is_some());
        })
        .for_good();
    }
    pill
}

/// The other device's volume: a slider, or only minus and plus where that's all it takes.
pub fn volume() -> adw::Clamp {
    let scale = gtk::Scale::builder().hexpand(true).draw_value(false).round_digits(0).build();
    scale.update_property(&[gtk::accessible::Property::Label(tr!(player_volume))]);
    scale.set_tooltip_text(Some(tr!(player_volume)));
    let press = |icon: &str, words: &str, action: &str| {
        gtk::Button::builder()
            .icon_name(icon)
            .tooltip_text(words)
            .action_name(action)
            .css_classes(["flat", "circular"])
            .build()
    };
    let less = press("audio-volume-low-symbolic", tr!(player_quieter), "win.volume-down");
    let more = press("audio-volume-high-symbolic", tr!(player_louder), "win.volume-up");
    let all = gtk::Box::builder().spacing(6).build();
    all.append(&less);
    all.append(&scale);
    all.append(&more);
    let all = adw::Clamp::builder().maximum_size(320).child(&all).css_classes(["volume"]).visible(false).build();

    let max = Rc::new(Cell::new(1));
    scale.connect_change_value({
        let max = max.clone();
        move |_, _, to| {
            if let Ok(engine) = backend::engine() {
                engine.queue.player().set_volume(to / f64::from(max.get()));
            }
            glib::Propagation::Proceed
        }
    });
    // In the device's own steps, wherever the wheel's turned over it.
    let wheel = gtk::EventControllerScroll::new(
        gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::DISCRETE,
    );
    wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
    wheel.connect_scroll(|_, _, by| {
        if let Ok(engine) = backend::engine() {
            engine.queue.player().press_volume(by < 0.0);
        }
        glib::Propagation::Stop
    });
    all.add_controller(wheel);
    if let Ok(engine) = backend::engine() {
        let weak = all.downgrade();
        let last = Cell::new((None::<Steps>, false));
        follow(engine.queue.watch(), move |shown| {
            let Some(all) = weak.upgrade() else { return };
            let shows = shown.steps.is_some() && !only_adds();
            if last.replace((shown.steps, shows)) == (shown.steps, shows) {
                return;
            }
            all.set_visible(shows);
            let Some(steps) = shown.steps else { return };
            max.set(steps.max);
            scale.set_visible(!steps.only);
            scale.set_range(0.0, steps.max.into());
            scale.set_increments(1.0, (f64::from(steps.max) / 10.0).max(1.0));
            scale.set_value(steps.level.into());
        })
        .for_good();
    }
    all
}

// -- the choice

struct Row {
    /// None: this device.
    peer: Option<Peer>,
    row: adw::ActionRow,
    image: gtk::Image,
    busy: adw::Spinner,
    tick: gtk::Image,
}

struct PlayOn {
    dialog: glib::WeakRef<adw::Dialog>,
    window: glib::WeakRef<Window>,
    list: gtk::ListBox,
    /// Speakers and TVs, which only play what they're given: apart from the Seiðrs.
    cast: gtk::ListBox,
    /// That this computer has to stay on for those.
    stays: gtk::Label,
    rows: RefCell<Vec<Row>>,
    /// Why it didn't go, by device.
    failed: RefCell<HashMap<String, String>>,
    looking: gtk::Box,
    bar: gtk::ProgressBar,
    hint: gtk::Label,
    following: RefCell<Vec<Held>>,
}

fn id(peer: Option<&Peer>) -> Option<&str> {
    peer.map(|p| p.id.as_str())
}

pub fn open(window: &Window) {
    let Ok(engine) = backend::engine() else { return };
    let [list, cast] = [(); 2]
        .map(|()| gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build());
    let stays = gtk::Label::builder().label(tr!(cast_stays_on)).wrap(true).xalign(0.0).build();
    stays.set_css_classes(&["dimmed", "caption"]);
    let bar = gtk::ProgressBar::builder().accessible_role(gtk::AccessibleRole::Presentation).build();
    let hint = gtk::Label::builder().wrap(true).xalign(0.0).css_classes(["dimmed"]).build();
    let looking = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    looking.append(&bar);
    looking.append(&hint);
    looking.append(&super::firewall::nobody_found(&bar));
    let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18).build();
    all.set_margin_top(6);
    all.set_margin_bottom(18);
    all.set_margin_start(12);
    all.set_margin_end(12);
    all.append(&list);
    all.append(&cast);
    all.append(&stays);
    all.append(&looking);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .child(&all)
        .build();
    let view = adw::ToolbarView::builder().content(&scroller).build();
    view.add_top_bar(&adw::HeaderBar::new());
    let dialog = adw::Dialog::builder().title(tr!(devices_title)).content_width(400).child(&view).build();

    let this = Rc::new(PlayOn {
        dialog: dialog.downgrade(),
        window: window.downgrade(),
        list,
        cast,
        stays,
        rows: RefCell::default(),
        failed: RefCell::default(),
        looking,
        bar,
        hint,
        following: RefCell::default(),
    });
    this.look();
    let again = |this: &Rc<PlayOn>| {
        let weak = Rc::downgrade(this);
        move || {
            if let Some(this) = weak.upgrade() {
                this.look();
            }
        }
    };
    let [devices, on, connecting, deaf, name] = std::array::from_fn(|_| again(&this));
    this.following.replace(vec![
        follow(engine.connect.devices(), move |_| devices()),
        follow(engine.connect.plays_on(), move |_| on()),
        follow(engine.connect.connecting(), move |_| connecting()),
        follow(engine.connect.cant_look(), move |_| deaf()),
        follow(engine.connect.name(), move |_| name()),
        go(pulse(Rc::downgrade(&this))),
    ]);
    // Nothing left to play, or it's somebody else's now.
    window.state().playing().connect_queued_notify(glib::clone!(
        #[weak]
        dialog,
        move |playing| {
            if !playing.queued() {
                dialog.close();
            }
        }
    ));
    let kept = RefCell::new(Some(this));
    dialog.connect_closed(move |_| drop(kept.take()));
    dialog.present(Some(window));
}

/// Only while it's looked for, and where things may move.
async fn pulse(this: Weak<PlayOn>) {
    loop {
        glib::timeout_future(std::time::Duration::from_millis(100)).await;
        let Some(this) = this.upgrade() else { return };
        if this.bar.is_mapped() && adw::is_animations_enabled(&this.bar) {
            this.bar.pulse();
        }
    }
}

#[cfg(not(feature = "demo"))]
fn this_name(engine: &seidr_engine::Engine) -> String {
    engine.connect.name().borrow().clone()
}

#[cfg(feature = "demo")]
fn this_name(_: &seidr_engine::Engine) -> String {
    crate::demo::NAME.to_owned()
}

impl PlayOn {
    fn look(self: &Rc<Self>) {
        let Ok(engine) = backend::engine() else { return };
        let on = active();
        #[cfg(not(feature = "demo"))]
        let mut others: Vec<Peer> = engine.connect.devices().borrow().to_vec();
        #[cfg(feature = "demo")]
        let mut others = crate::demo::devices();
        // One that it plays on is there, whatever the network says.
        if let Some(on) = on.clone().filter(|on| !others.iter().any(|p| p.id == on.id)) {
            others.push(on);
        }
        let by_name = |p: &Peer| glib::FilenameCollationKey::from(named(&p.name).to_lowercase());
        others.sort_by_cached_key(|p| (p.cast, by_name(p), p.id.clone()));
        let any_cast = others.iter().any(|p| p.cast);
        self.cast.set_visible(any_cast);
        self.stays.set_visible(any_cast);
        let all: Vec<Option<Peer>> = std::iter::once(None).chain(others.into_iter().map(Some)).collect();
        let same = self.rows.borrow().iter().map(|r| id(r.peer.as_ref())).eq(all.iter().map(|p| id(p.as_ref())));
        if same {
            for (row, peer) in self.rows.borrow_mut().iter_mut().zip(all) {
                row.peer = peer;
            }
        } else {
            self.make(all);
        }

        let connecting = engine.connect.connecting().borrow().clone();
        let failed = self.failed.borrow();
        for Row { peer, row, image, busy, tick } in self.rows.borrow().iter() {
            let (is_on, kind, name) = match peer {
                None => (on.is_none(), "computer", this_name(&engine)),
                Some(p) => (id(on.as_ref()) == Some(&p.id), p.kind.as_str(), named(&p.name).to_owned()),
            };
            let goes = peer.is_some() && connecting.as_deref() == id(peer.as_ref());
            let why = id(peer.as_ref()).and_then(|id| failed.get(id)).filter(|_| !goes);
            row.set_title(&name);
            row.set_subtitle(match (peer, why) {
                _ if goes => tr!(devices_connecting),
                (None, _) => tr!(devices_this_device),
                (_, Some(why)) => why,
                _ if is_on => tr!(devices_connected),
                // Somebody else's could have any name: one never met says so. Playing there makes it known.
                (Some(p), _) if engine.connect.is_new(p) => tr!(devices_new),
                // Whether anyone's signed in on it makes no difference to playing there.
                _ => "",
            });
            image.set_icon_name(Some(icon(kind)));
            image.set_visible(!goes);
            busy.set_visible(goes);
            tick.set_visible(is_on);
            for (class, has) in [("chosen", is_on), ("failed", why.is_some())] {
                if has { row.add_css_class(class) } else { row.remove_css_class(class) }
            }
            row.update_state(&[gtk::accessible::State::Selected(Some(is_on))]);
        }
        let deaf = *engine.connect.cant_look().borrow();
        self.looking.set_visible(self.rows.borrow().len() == 1);
        self.bar.set_visible(!deaf);
        self.hint.set_label(if deaf { tr!(devices_cant_look) } else { tr!(devices_looking) });
    }

    fn make(self: &Rc<Self>, all: Vec<Option<Peer>>) {
        let had = self.rows.borrow().iter().find(|r| r.row.has_focus()).map(|r| id(r.peer.as_ref()).map(str::to_owned));
        self.list.remove_all();
        self.cast.remove_all();
        let new = |peer: Option<Peer>| {
            let row = adw::ActionRow::builder().use_markup(false).activatable(true).build();
            let (image, busy) = (gtk::Image::new(), adw::Spinner::new());
            let tick = gtk::Image::from_icon_name("object-select-symbolic");
            row.add_prefix(&image);
            row.add_prefix(&busy);
            row.add_suffix(&tick);
            let (weak, which) = (Rc::downgrade(self), id(peer.as_ref()).map(str::to_owned));
            row.connect_activated(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.pick(which.as_deref());
                }
            });
            if peer.as_ref().is_some_and(|p| p.cast) {
                self.cast.append(&row)
            } else {
                self.list.append(&row)
            }
            if had.as_ref().is_some_and(|had| had.as_deref() == id(peer.as_ref())) {
                row.grab_focus();
            }
            Row { peer, row, image, busy, tick }
        };
        let rows = all.into_iter().map(new).collect();
        self.rows.replace(rows);
    }

    fn pick(self: &Rc<Self>, which: Option<&str>) {
        let Ok(engine) = backend::engine() else { return };
        if engine.connect.connecting().borrow().is_some() {
            return;
        }
        // As it's listed now, which has its newest address.
        let Some(peer) = self.rows.borrow().iter().find(|r| id(r.peer.as_ref()) == which).map(|r| r.peer.clone())
        else {
            return;
        };
        if active().as_ref().map(|p| p.id.as_str()) == which {
            if let Some(dialog) = self.dialog.upgrade() {
                dialog.close();
            }
            return;
        }
        self.failed.borrow_mut().clear();
        self.look();
        let (connect, weak, window) = (engine.connect.clone(), Rc::downgrade(self), self.window.clone());
        // Whether or not the dialog's still there.
        go(async move {
            let device = peer.as_ref().map(|p| p.id.clone());
            let moved = connect.play_on(peer).await;
            let this = weak.upgrade();
            match (moved, this, device) {
                (Moved::Done, Some(this), _) => {
                    if let Some(dialog) = this.dialog.upgrade() {
                        dialog.close();
                    }
                }
                (Moved::Not(Some(why)), Some(this), Some(device)) => {
                    this.failed.borrow_mut().insert(device, why);
                    this.look();
                }
                (Moved::Not(Some(why)), ..) => {
                    if let Some(window) = window.upgrade() {
                        window.toasts().say(&why);
                    }
                }
                _ => {}
            }
        })
        .for_good();
    }
}
