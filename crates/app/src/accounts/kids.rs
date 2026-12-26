//! Kids' logins and the guest account in Settings, for the grown-up they're under: adding one, removing one, and how it works.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use adw::prelude::*;
use gtk::glib;
use seidr_core::{accounts::Account, kids, server::Secret};
use seidr_engine::kids::{How, NotAdded};
use seidr_i18n::tr;

use super::{centred, words};
use crate::{
    backend,
    browse::{follow, go},
    preferences::{Part, Preferences, Shown, link},
};

const WIDTH: i32 = 440;

fn theirs() -> Vec<Account> {
    let Ok(engine) = backend::engine() else { return vec![] };
    let me = engine.accounts.watch().borrow().in_use.clone();
    me.map(|me| engine.accounts.with(&me)).unwrap_or_default()
}

fn plain(title: &str, hint: &str, icon: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).subtitle(hint).activatable(true).build();
    row.add_prefix(&gtk::Image::from_icon_name(icon));
    row
}

pub fn fill(preferences: &Rc<Preferences>) {
    let Ok(engine) = backend::engine() else { return };
    // Whether an account can be made for them, which the server says in a moment.
    let admin = Rc::new(Cell::new(false));
    let kids = engine.kids.clone();
    let asked = engine.spawn(async move { kids.is_admin().await });
    preferences.keep(go(glib::clone!(
        #[strong]
        admin,
        async move { admin.set(asked.await == Some(true)) }
    )));

    let add = plain(tr!(kids_add), "", "list-add-symbolic");
    let guest = plain(tr!(accounts_add_guest), tr!(accounts_add_guest_hint), "contact-new-symbolic");
    for (row, is_guest) in [(&add, false), (&guest, true)] {
        let (weak, admin) = (Rc::downgrade(preferences), admin.clone());
        row.connect_activated(move |_| {
            if let Some(preferences) = weak.upgrade() {
                Adding::ask(&preferences.dialog, is_guest, admin.get());
            }
        });
        preferences.add(Part::KidsAndGuests, row, Shown::Always);
    }
    let how = link(tr!(kids_how), "", "help-about-symbolic");
    let weak = Rc::downgrade(preferences);
    how.connect_activated(move |_| {
        if let Some(preferences) = weak.upgrade() {
            explain(&preferences.dialog);
        }
    });
    preferences.add(Part::KidsAndGuests, &how, Shown::Always);

    // Theirs go first, as they come and go.
    let rows = RefCell::new(Vec::<(Account, adw::ActionRow)>::new());
    let (add, guest) = (add.downgrade(), guest.downgrade());
    preferences.keep(follow(engine.accounts.watch(), move |_| {
        let (Some(add), Some(guest)) = (add.upgrade(), guest.upgrade()) else { return };
        let Some(list) = add.parent().and_downcast::<gtk::ListBox>() else { return };
        let all = theirs();
        guest.set_visible(!all.iter().any(|a| a.guest));
        let mut rows = rows.borrow_mut();
        let same = |a: &Account, b: &Account| (&a.id, a.name(), a.guest) == (&b.id, b.name(), b.guest);
        if rows.len() == all.len() && rows.iter().zip(&all).all(|((a, _), b)| same(a, b)) {
            return;
        }
        let had_keyboard = rows.iter().any(|(_, row)| row.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN));
        rows.drain(..).for_each(|(_, row)| list.remove(&row));
        for (i, account) in all.into_iter().enumerate() {
            let row = row(&account);
            list.insert(&row, i32::try_from(i).unwrap_or(-1));
            rows.push((account, row));
        }
        if had_keyboard {
            add.grab_focus();
        }
    }));
}

fn row(account: &Account) -> adw::ActionRow {
    let row = adw::ActionRow::builder().use_markup(false).title(account.name()).build();
    if account.guest {
        row.set_subtitle(tr!(accounts_guest_summary));
    }
    row.add_prefix(&gtk::Image::from_icon_name(if account.guest {
        "contact-new-symbolic"
    } else {
        "avatar-default-symbolic"
    }));
    let remove = gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .tooltip_text(tr!(kids_remove_description, user = account.name()))
        .valign(gtk::Align::Center)
        .css_classes(["flat", "circular"])
        .build();
    let account = account.clone();
    remove.connect_clicked(move |button| ask_to_remove(button, &account));
    row.add_suffix(&remove);
    row
}

fn ask_to_remove(over: &gtk::Button, account: &Account) {
    let dialog = adw::AlertDialog::builder()
        .heading(tr!(kids_remove_title, user = account.name()))
        .body(tr!(kids_remove_message, user = account.name()))
        .default_response("cancel")
        .close_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", tr!(kids_cancel)), ("remove", tr!(kids_remove))]);
    dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
    let id = account.id.clone();
    dialog.connect_response(Some("remove"), move |_, _| {
        if let Ok(engine) = backend::engine() {
            let accounts = engine.accounts.clone();
            let id = id.clone();
            glib::spawn_future_local(async move { accounts.sign_out(&id).await });
        }
    });
    dialog.present(Some(over));
}

/// Kid mode is Seiðr's own: the login itself sees everything anywhere else.
fn warning() -> String {
    tr!(kids_filter_warning, button = tr!(settings_sign_in_device))
}

fn text(words: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .label(words)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .css_classes(classes.to_vec())
        .build()
}

fn column() -> gtk::Box {
    gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).css_classes(["asking"]).build()
}

/// As tall as what's in it: what scrolls doesn't count its lines as they wrap.
fn fit(dialog: &adw::Dialog, all: &gtk::Box) {
    dialog.set_content_height(all.measure(gtk::Orientation::Vertical, WIDTH).1);
}

fn in_a_dialog(title: &str, all: &gtk::Box) -> adw::Dialog {
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .child(all)
        .build();
    adw::Dialog::builder().title(title).content_width(WIDTH).child(&scroller).build()
}

fn explain(over: &impl IsA<gtk::Widget>) {
    let all = column();
    all.append(&centred(tr!(kids_help_title), &["title-2"]));
    for step in [tr!(kids_help_step1), tr!(kids_help_step2), tr!(kids_help_step3)] {
        all.append(&text(step, &[]));
    }
    let lists = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).margin_start(12).build();
    for (name, what) in [
        (kids::APPROVED, tr!(kids_help_approved)),
        (kids::SAFE_TITLES, tr!(kids_help_safe_titles)),
        (kids::SAFE_ART, tr!(kids_help_safe_art)),
    ] {
        let line = text("", &[]);
        let what = format!(" – {what}");
        line.set_markup(&format!("<b>{}</b>{}", glib::markup_escape_text(name), glib::markup_escape_text(&what)));
        lists.append(&line);
    }
    all.append(&lists);
    all.append(&text(tr!(kids_help_hidden), &["dimmed"]));
    all.append(&text(&warning(), &["warning"]));
    let done = gtk::Button::builder()
        .label(tr!(kids_got_it))
        .halign(gtk::Align::Center)
        .css_classes(["suggested-action", "pill"])
        .build();
    crate::widgets::let_wrap(&done);
    all.append(&done);
    let dialog = in_a_dialog(tr!(kids_help_title), &all);
    dialog.set_focus(Some(&done));
    done.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        move |_| _ = dialog.close()
    ));
    all.connect_map(glib::clone!(
        #[weak]
        dialog,
        move |all| fit(&dialog, all)
    ));
    dialog.present(Some(over));
}

/// The dialog that adds one, which stays up while something's wrong.
struct Adding {
    dialog: adw::Dialog,
    over: glib::WeakRef<adw::PreferencesDialog>,
    all: gtk::Box,
    guest: bool,
    /// New account or Existing account, for an admin.
    kinds: Option<adw::ToggleGroup>,
    about: gtk::Label,
    warning: gtk::Label,
    name: adw::EntryRow,
    password: adw::PasswordEntryRow,
    /// Somebody has that name: whether to take them over.
    exists: gtk::Label,
    error: gtk::Label,
    go: gtk::Button,
    face: gtk::Stack,
    words: gtk::Label,
    /// One was made, or given a new password, and what came after failed: the name and password, for the next try.
    made: RefCell<Option<(String, Secret)>>,
    trying: RefCell<Option<glib::JoinHandle<()>>>,
}

impl Adding {
    fn ask(over: &adw::PreferencesDialog, guest: bool, admin: bool) {
        let title = if guest { tr!(accounts_add_guest) } else { tr!(kids_add) };
        let all = column();
        all.append(&centred(title, &["title-2"]));
        if guest {
            all.append(&text(tr!(accounts_guest_message), &[]));
        }
        let kinds = admin.then(|| {
            let kinds = adw::ToggleGroup::builder().css_classes(["round"]).homogeneous(true).build();
            for (name, label) in [("new", tr!(accounts_create_new)), ("existing", tr!(accounts_existing))] {
                kinds.add(adw::Toggle::builder().name(name).label(label).build());
            }
            kinds.set_active_name(Some("new"));
            all.append(&kinds);
            kinds
        });
        let (about, warned) = (text("", &["dimmed"]), text(&warning(), &["warning"]));
        all.append(&about);
        all.append(&warned);
        let group = adw::PreferencesGroup::new();
        let name = adw::EntryRow::builder().title(tr!(kids_username)).build();
        name.set_input_hints(gtk::InputHints::NO_SPELLCHECK | gtk::InputHints::LOWERCASE);
        if guest {
            name.set_text(tr!(accounts_guest));
        }
        let password = adw::PasswordEntryRow::builder().title(tr!(kids_password)).build();
        group.add(&name);
        group.add(&password);
        all.append(&group);
        let (exists, error) = (text("", &["warning"]), text("", &["error"]));
        all.append(&exists);
        all.append(&error);
        let (face, words) = (gtk::Stack::new(), gtk::Label::new(None));
        face.add_named(&words, Some("label"));
        face.add_named(&adw::Spinner::new(), Some("busy"));
        let go = gtk::Button::builder().child(&face).css_classes(["suggested-action", "pill"]).build();
        let cancel = gtk::Button::builder().label(tr!(kids_cancel)).css_classes(["pill"]).build();
        let buttons = gtk::Box::builder().spacing(12).homogeneous(true).build();
        buttons.append(&cancel);
        buttons.append(&go);
        all.append(&buttons);
        let dialog = in_a_dialog(title, &all);
        dialog.set_focus(Some(&name));

        let me = Rc::new(Self {
            dialog,
            over: over.downgrade(),
            all,
            guest,
            kinds,
            about,
            warning: warned,
            name,
            password,
            exists,
            error,
            go,
            face,
            words,
            made: RefCell::default(),
            trying: RefCell::default(),
        });
        let with = |f: fn(&Rc<Self>)| {
            let me = Rc::downgrade(&me);
            move || {
                if let Some(me) = me.upgrade() {
                    f(&me);
                }
            }
        };
        let (typed, enter, press, again) =
            (with(Self::changed), with(Self::enter), with(Self::press), with(Self::enter));
        me.name.connect_changed(move |_| typed());
        me.name.connect_entry_activated(move |_| enter());
        me.password.connect_entry_activated(move |_| again());
        me.go.connect_clicked(move |_| press());
        let (typed, chosen) = (with(Self::changed), with(Self::changed));
        me.password.connect_changed(move |_| typed());
        if let Some(kinds) = &me.kinds {
            kinds.connect_active_name_notify(move |_| chosen());
        }
        let close = with(|me| _ = me.dialog.close());
        cancel.connect_clicked(move |_| close());
        // The dialog holds it, until it's closed.
        let held = RefCell::new(Some(me.clone()));
        me.dialog.connect_closed(move |_| drop(held.take()));
        let fits = with(|me| fit(&me.dialog, &me.all));
        me.all.connect_map(move |_| fits());
        me.changed();
        me.dialog.present(Some(over));
    }

    fn makes(&self) -> bool {
        self.kinds.as_ref().is_some_and(|k| k.active_name().as_deref() == Some("new"))
    }

    /// Something else has been typed or chosen, so what was said of the last try is over.
    fn changed(self: &Rc<Self>) {
        self.exists.set_label("");
        self.error.set_label("");
        self.look();
    }

    fn say(self: &Rc<Self>, label: &gtk::Label, what: &str) {
        label.set_label(what);
        label.announce(what, gtk::AccessibleAnnouncementPriority::High);
        self.look();
    }

    fn look(self: &Rc<Self>) {
        let (makes, busy) = (self.makes(), self.trying.borrow().is_some());
        let server = backend::engine().ok().and_then(|e| {
            let login = e.in_use().borrow().account.as_ref()?.login.url.clone();
            Some(login.split_once("://").map_or(login.clone(), |(_, host)| host.to_owned()))
        });
        let server = server.unwrap_or_default();
        self.about.set_label(&if makes {
            tr!(accounts_create_message, server = server)
        } else {
            tr!(kids_add_message, server = server)
        });
        // A made-up password is one nobody knows.
        self.warning.set_visible(!makes);
        self.password.set_visible(!makes);
        for label in [&self.exists, &self.error] {
            label.set_visible(!label.label().is_empty());
        }
        self.words.set_label(if self.exists.is_visible() { tr!(accounts_take_over) } else { tr!(kids_add_button) });
        self.go.update_property(&[gtk::accessible::Property::Label(&self.words.label())]);
        self.go
            .set_sensitive(!busy && !self.name.text().trim().is_empty() && (makes || !self.password.text().is_empty()));
        self.face.set_visible_child_name(if busy { "busy" } else { "label" });
        if let Some(kinds) = &self.kinds {
            kinds.set_sensitive(!busy);
        }
        // Closing it halfway would leave one made that nobody has the password of.
        self.dialog.set_can_close(!busy);
        fit(&self.dialog, &self.all);
    }

    /// A new password for somebody isn't given by pressing Enter once too often.
    fn enter(self: &Rc<Self>) {
        if !self.exists.is_visible() {
            self.press();
        }
    }

    fn press(self: &Rc<Self>) {
        let Ok(engine) = backend::engine() else { return };
        if !self.go.is_sensitive() || self.trying.borrow().is_some() {
            return;
        }
        let (name, take_over) = (self.name.text().trim().to_owned(), self.exists.is_visible());
        let made = self.made.borrow().clone().filter(|(of, _)| *of == name && self.makes());
        let how = match made {
            Some((_, password)) => How::Has(password),
            None if self.makes() => How::Make { take_over },
            None => How::Has(Secret::new(self.password.text().as_str())),
        };
        self.changed();
        let (kids, guest, of) = (engine.kids.clone(), self.guest, name.clone());
        let work = engine.spawn(async move { kids.add(&of, guest, how).await });
        let me = Rc::downgrade(self);
        let trying = glib::spawn_future_local(async move {
            let added = work.await;
            let Some(me) = me.upgrade() else { return };
            me.trying.take();
            let why = match added {
                Ok(added) => {
                    let over = me.over.upgrade();
                    me.dialog.set_can_close(true);
                    me.dialog.close();
                    let Some(over) = over else { return };
                    let say = |said: &str| over.add_toast(adw::Toast::builder().title(said).use_markup(false).build());
                    // They can open this computer's Seiðr now, and this account with it.
                    if added.unlocked {
                        say(tr!(accounts_protect_yours));
                    }
                    if let Err(e) = added.lists {
                        say(&tr!(kids_setup_failed, error = words(&e)));
                    }
                    return;
                }
                Err(NotAdded::Left) => {
                    me.dialog.set_can_close(true);
                    me.dialog.close();
                    return;
                }
                Err(NotAdded::Exists) => {
                    me.say(&me.exists, &tr!(accounts_exists, user = name));
                    me.name.grab_focus();
                    return;
                }
                Err(why) => why,
            };
            let said = match why {
                NotAdded::Admin(user) => tr!(account_kid_is_admin, user = user),
                NotAdded::NotMade(e) => words(&e),
                NotAdded::Refused { error, made } => {
                    me.keep(&name, made);
                    words(&error)
                }
                NotAdded::Unchecked { error, made } => {
                    me.keep(&name, made);
                    tr!(account_check_failed_why, user = name, error = words(&error))
                }
                _ => tr!(kids_own_account).to_owned(),
            };
            me.say(&me.error, &said);
            me.name.grab_focus();
        });
        self.trying.replace(Some(trying));
        self.look();
    }

    fn keep(&self, name: &str, made: Option<Secret>) {
        if let Some(password) = made {
            self.made.replace(Some((name.to_owned(), password)));
        }
    }
}
