//! Who's listening: everyone signed in on this computer, and + for somebody new.

use std::{rc::Rc, sync::Arc};

use adw::prelude::*;
use seidr_core::{accounts, palette::Choice, server::AccountId};
use seidr_engine::{
    Engine,
    accounts::{Accounts, Now},
};
use seidr_i18n::tr;

use super::{Start, colour, page as bare, picture, ready};
use crate::{widgets::avatar, window::Window};

const BIG: i32 = 128;
const SMALL: i32 = 104;
const NARROW: f64 = 600.0;

/// What it draws, so it's only drawn again when that changes.
#[derive(Clone, PartialEq)]
pub struct Faces {
    can_cancel: bool,
    /// Who the keyboard starts on.
    first: Option<AccountId>,
    who: Vec<Face>,
}

#[derive(Clone, PartialEq)]
struct Face {
    id: AccountId,
    name: String,
    locked: bool,
    picture: Option<gtk::gdk::Paintable>,
    colour: Choice,
}

impl Faces {
    pub fn of(engine: &Engine, now: &Now, can_cancel: bool) -> Self {
        let face = |a: &accounts::Account| Face {
            id: a.id.clone(),
            name: a.name().to_owned(),
            locked: a.locked,
            picture: picture::of(engine, a),
            colour: colour(engine, now, a),
        };
        Self {
            can_cancel,
            first: accounts::first_face(&now.accounts, now.in_use.as_ref()).map(|a| a.id.clone()),
            who: accounts::shown(&now.accounts).into_iter().map(face).collect(),
        }
    }
}

/// The name of the face with the keyboard, for when they're drawn again.
pub fn focused(window: &Window) -> Option<String> {
    let focus = gtk::prelude::GtkWindowExt::focus(window)?;
    focus.has_css_class("face").then(|| focus.widget_name().to_string())
}

type Press = Box<dyn Fn(&Arc<Accounts>)>;

const ADD: &str = "add";

fn face(name: &str, avatar: &adw::Avatar, locked: bool) -> gtk::Button {
    let words = gtk::Box::builder().spacing(4).halign(gtk::Align::Center).build();
    if locked {
        let lock = gtk::Image::builder()
            .icon_name("system-lock-screen-symbolic")
            .accessible_role(gtk::AccessibleRole::Img)
            .build();
        lock.update_property(&[gtk::accessible::Property::Label(tr!(accounts_locked))]);
        words.append(&lock);
    }
    let label = gtk::Label::builder()
        .label(name)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(12)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .lines(2)
        .justify(gtk::Justification::Center)
        .build();
    words.append(&label);
    avatar.set_halign(gtk::Align::Center);
    avatar.add_css_class("face-picture");
    let whole = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
    whole.append(avatar);
    whole.append(&words);
    let button = gtk::Button::builder().child(&whole).css_classes(["flat", "face"]).tooltip_text(name).build();
    let said = if locked { format!("{name}, {}", tr!(accounts_locked)) } else { name.to_owned() };
    button.update_property(&[gtk::accessible::Property::Label(&said)]);
    button
}

/// `on`: the face that had the keyboard before it was drawn again.
pub fn page(window: &Window, engine: &Engine, faces: &Faces, on: Option<String>) -> Start {
    let press = |f: Press| {
        let accounts = Arc::downgrade(&engine.accounts);
        move || {
            if let Some(accounts) = accounts.upgrade() {
                f(&accounts);
            }
        }
    };
    let row = adw::WrapBox::builder().align(0.5).child_spacing(20).line_spacing(20).build();
    let mut avatars = vec![];
    let mut focus: Option<gtk::Widget> = None;
    for who in &faces.who {
        let avatar = avatar::new(BIG);
        avatar::show(&avatar, &who.name, who.colour, who.picture.as_ref());
        let button = face(&who.name, &avatar, who.locked);
        let id = who.id.clone();
        button.set_widget_name(&id.key());
        let pick = press(Box::new(move |accounts| accounts.pick(&id)));
        button.connect_clicked(move |_| pick());
        let wanted = on.as_ref().map_or_else(|| faces.first.as_ref() == Some(&who.id), |on| *on == who.id.key());
        if wanted {
            focus = Some(button.clone().upcast());
        }
        row.append(&button);
        avatars.push(avatar);
    }
    let plus = adw::Avatar::builder().size(BIG).icon_name("list-add-symbolic").build();
    plus.add_css_class("plus");
    let add = face(tr!(accounts_add), &plus, false);
    add.set_widget_name(ADD);
    let new = press(Box::new(Accounts::add));
    add.connect_clicked(move |_| new());
    row.append(&add);
    avatars.push(plus);

    let title = super::centred(tr!(accounts_who), &["title-1"]);
    let all = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(32)
        .valign(gtk::Align::Center)
        .css_classes(["start-page"])
        .build();
    all.append(&title);
    all.append(&row);
    all.append(&ready(&window.state()));

    let back = faces.can_cancel.then(|| Rc::new(press(Box::new(|a| a.cancel_asking()))) as Rc<dyn Fn()>);
    let view = bare(window, &all, back.as_ref());
    view.add_css_class("start-ground");
    // Its own, as the window's are for the app's layout.
    let bin = adw::BreakpointBin::builder().child(&view).width_request(300).height_request(200).build();
    let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        NARROW - 1.0,
        adw::LengthUnit::Px,
    ));
    for avatar in &avatars {
        narrow.add_setter(avatar, "size", Some(&SMALL.to_value()));
    }
    narrow.add_setter(&row, "child-spacing", Some(&6.to_value()));
    bin.add_breakpoint(narrow);
    let focus = focus.or_else(|| Some(add.upcast()));
    Start { page: bin.upcast(), focus, back: back.map(super::always) }
}
