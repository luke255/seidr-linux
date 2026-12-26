//! Your own picture: from a photo in Settings, or a cover from a menu, framed as it'll show. The engine's `avatars` keeps it.

use std::{cell::RefCell, collections::HashMap, rc::Rc, time::SystemTime};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use seidr_core::accounts::Account;
use seidr_engine::Engine;
use seidr_i18n::tr;

use super::avatar_of;
use crate::{
    backend,
    browse::pictures,
    framing::{self, Picked},
    preferences::{Part, Preferences, Shown, link},
    state::Kind,
    theme::READ_AT,
    window::Window,
};

/// Uses a cover, given its id.
const FROM_COVER: &str = "profile-picture";

type Say = Rc<dyn Fn(&str)>;

thread_local!(static READ: RefCell<HashMap<String, (SystemTime, gdk::Paintable)>> = RefCell::default());

/// `a`'s own picture, if there's one here. Read once, so what shows it can tell whether it's another.
pub fn of(engine: &Engine, a: &Account) -> Option<gdk::Paintable> {
    let key = a.id.key();
    let there = engine.avatars.file(&a.id).and_then(|f| Some((f.metadata().ok()?.modified().ok()?, f)));
    READ.with_borrow_mut(|read| {
        let Some((when, file)) = there else {
            read.remove(&key);
            return None;
        };
        if let Some((_, picture)) = read.get(&key).filter(|(w, _)| *w == when) {
            return Some(picture.clone());
        }
        let picture: gdk::Paintable = gdk::Texture::from_filename(file).ok()?.upcast();
        read.insert(key, (when, picture.clone()));
        Some(picture)
    })
}

/// Whether whoever's in use can have one: their server keeps them, and the guest is nobody.
fn may_set(kind: Option<Kind>) -> bool {
    kind.is_some_and(|k| k != Kind::Guest) && backend::engine().is_ok_and(|e| e.library.pictures().borrow().taken)
}

/// Settings, Accounts.
pub fn fill(preferences: &Rc<Preferences>, kind: Option<Kind>) {
    if !may_set(kind) {
        return;
    }
    let row = link(tr!(accounts_picture), tr!(accounts_picture_hint), "avatar-default-symbolic");
    let dialog = preferences.dialog.downgrade();
    let say: Say = Rc::new(move |said| {
        if let Some(dialog) = dialog.upgrade() {
            dialog.add_toast(adw::Toast::builder().title(said).use_markup(false).build());
        }
    });
    row.connect_activated(glib::clone!(
        #[strong]
        say,
        move |row| {
            let Ok(engine) = backend::engine() else { return };
            let who = engine.accounts.watch().borrow().account_in_use().cloned();
            match who.filter(|a| engine.avatars.file(&a.id).is_some()) {
                Some(who) => view(row, &engine, &who, &say),
                None => from_a_file(row, &say),
            }
        }
    ));
    let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    drop.connect_drop(glib::clone!(
        #[weak]
        row,
        #[upgrade_or]
        false,
        move |_, files, _, _| {
            let Some(file) = files.get::<gdk::FileList>().ok().and_then(|f| f.files().into_iter().next()) else {
                return false;
            };
            let say = say.clone();
            glib::spawn_future_local(async move {
                match Picked::from_file(&file).await {
                    Some(picked) => frame(&row, picked, say),
                    None => say(tr!(playlist_picture_unreadable)),
                }
            });
            true
        }
    ));
    row.add_controller(drop);
    preferences.add(Part::Accounts, &row, Shown::Always);
}

/// The one there is, to change or take away.
fn view(over: &impl IsA<gtk::Widget>, engine: &Engine, who: &Account, say: &Say) {
    let picture = avatar_of(engine, who, 160);
    // There's no name beside it here.
    picture.set_accessible_role(gtk::AccessibleRole::Img);
    picture.update_property(&[gtk::accessible::Property::Label(tr!(accounts_picture))]);
    picture.set_halign(gtk::Align::Center);
    let change = gtk::Button::builder().label(tr!(accounts_change)).css_classes(["pill", "suggested-action"]).build();
    let remove =
        gtk::Button::builder().label(tr!(accounts_picture_remove)).css_classes(["pill", "destructive-action"]).build();
    [&change, &remove].into_iter().for_each(crate::widgets::let_wrap);
    let all = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(12)
        .margin_bottom(24)
        .margin_start(24)
        .margin_end(24)
        .build();
    all.append(&picture);
    picture.set_margin_bottom(12);
    all.append(&change);
    all.append(&remove);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .child(&all)
        .build();
    let bar = adw::ToolbarView::builder().content(&scroller).build();
    bar.add_top_bar(&adw::HeaderBar::new());
    let dialog = adw::Dialog::builder()
        .title(tr!(accounts_picture))
        .content_width(320)
        .child(&bar)
        .focus_widget(&change)
        .build();
    let over = over.clone().upcast::<gtk::Widget>();
    change.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        over,
        #[strong]
        say,
        move |_| {
            dialog.close();
            from_a_file(&over, &say);
        }
    ));
    remove.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        #[strong]
        say,
        move |_| {
            dialog.close();
            let Ok(engine) = backend::engine() else { return };
            let (gone, say) = (engine.avatars.remove(), say.clone());
            glib::spawn_future_local(async move {
                match gone.await {
                    Ok(()) => say(tr!(accounts_picture_removed)),
                    Err(e) => say(&tr!(common_edit_failed, error = e.to_string())),
                }
            });
        }
    ));
    dialog.present(Some(&over));
}

fn from_a_file(over: &impl IsA<gtk::Widget>, say: &Say) {
    let (over, say) = (over.clone(), say.clone());
    glib::spawn_future_local(async move {
        if let Some(picked) = framing::choose(&over, tr!(accounts_picture), &*say).await {
            frame(&over, picked, say);
        }
    });
}

fn frame(over: &impl IsA<gtk::Widget>, picked: Picked, say: Say) {
    let mine = picked.clone();
    framing::ask(over, picked, tr!(accounts_picture), true, move |frame| {
        let (picked, say) = (mine.clone(), say.clone());
        glib::spawn_future_local(async move {
            let done = match framing::render(picked, frame).await {
                Ok(jpeg) => {
                    let Ok(engine) = backend::engine() else { return };
                    let going = engine.avatars.set(jpeg);
                    drop(engine);
                    going.await.map_err(|e| e.to_string())
                }
                Err(e) => Err(e),
            };
            match done {
                Ok(()) => say(tr!(accounts_picture_changed)),
                Err(why) => say(&tr!(common_edit_failed, error = why)),
            }
        });
    });
}

/// "Use as profile picture", for the menu of something whose own cover this is.
pub fn entry(window: &Window, cover: Option<&str>) -> Option<gio::MenuItem> {
    let cover = cover.filter(|_| may_set(window.state().kind()))?;
    let entry = gio::MenuItem::new(Some(tr!(accounts_use_as_picture)), None);
    entry.set_action_and_target_value(Some(&format!("win.{FROM_COVER}")), Some(&cover.to_variant()));
    Some(entry)
}

pub fn attend(window: &Window) {
    let use_it = gio::ActionEntry::builder(FROM_COVER)
        .parameter_type(Some(glib::VariantTy::STRING))
        .activate(|window: &Window, _, cover| {
            let Some(cover) = cover.and_then(|c| c.get::<String>()) else { return };
            let weak = window.downgrade();
            glib::spawn_future_local(async move {
                let picked = match pictures::file(&cover, READ_AT).await {
                    Ok(file) => Picked::from_cover(file).await,
                    Err(_) => None,
                };
                let Some(window) = weak.upgrade() else { return };
                match picked {
                    Some(picked) => {
                        let say: Say = Rc::new(move |said| {
                            if let Some(window) = weak.upgrade() {
                                window.toasts().say(said);
                            }
                        });
                        frame(&window, picked, say);
                    }
                    None => window.toasts().say(tr!(accounts_picture_unloadable)),
                }
            });
        })
        .build();
    window.add_action_entries([use_it]);
}
