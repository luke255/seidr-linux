//! Server, username and password, tried before they're kept.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use adw::prelude::*;
use gtk::glib;
use seidr_core::server::{Error, Login, Tls, Why};
use seidr_engine::{
    Engine,
    accounts::{Accounts, Form, NotIn, Told},
};
use seidr_i18n::tr;

use super::{Start, centred, page as bare, ready};
use crate::{banner, window::Window};

/// Never translated.
const EXAMPLE: &str = "https://music.example.com";

/// The server's own words where it has some.
pub fn words(why: &Error) -> String {
    match why {
        Error::OutOfReach { why: Why::Connect | Why::Timeout, .. } => tr!(login_no_answer).to_owned(),
        Error::OutOfReach { why: Why::WebPage | Why::Garbled, .. } => tr!(login_web_page).to_owned(),
        Error::OutOfReach { why: Why::BadAddress, .. } => tr!(login_bad_address).to_owned(),
        Error::OutOfReach { why: Why::Tls(about, _), .. } => match about {
            Tls::Ours => tr!(login_wants_certificate),
            Tls::Theirs => tr!(login_not_trusted),
            Tls::Other => tr!(login_not_secure),
        }
        .to_owned(),
        why => why.to_string(),
    }
}

/// Why a login wasn't taken, in whole sentences.
pub fn why_not(url: &str, error: &Error, api_key: bool) -> String {
    let said = tr!(account_connect_failed, server = url, error = words(error));
    if api_key { format!("{said}\n\n{}", tr!(account_api_key)) } else { said }
}

struct LogIn {
    accounts: std::sync::Weak<Accounts>,
    window: glib::WeakRef<Window>,
    url: adw::EntryRow,
    name: adw::EntryRow,
    password: adw::PasswordEntryRow,
    error: gtk::Label,
    button: gtk::Button,
    /// The button's label, or a spinner while it's trying.
    face: gtk::Stack,
    /// Under way. Leaving the form drops it.
    trying: RefCell<Option<glib::JoinHandle<()>>>,
}

impl Drop for LogIn {
    fn drop(&mut self) {
        if let Some(trying) = self.trying.take() {
            trying.abort();
        }
    }
}

impl LogIn {
    fn is_ready(&self) -> bool {
        self.trying.borrow().is_none()
            && !self.password.text().is_empty()
            && [&self.url, &self.name].iter().all(|e| !e.text().trim().is_empty())
    }

    fn look(&self) {
        self.button.set_sensitive(self.is_ready());
        self.face.set_visible_child_name(if self.trying.borrow().is_some() { "busy" } else { "label" });
    }

    fn say(&self, error: &str) {
        self.error.set_visible(!error.is_empty());
        self.error.set_label(error);
        if !error.is_empty() {
            self.error.announce(error, gtk::AccessibleAnnouncementPriority::High);
        }
    }

    fn go(self: &Rc<Self>, told: Told) {
        let Some(accounts) = self.accounts.upgrade().filter(|_| self.is_ready()) else { return };
        self.say("");
        let login = Login::new(self.url.text(), self.name.text(), self.password.text());
        let me = Rc::downgrade(self);
        let trying = glib::spawn_future_local(async move {
            let done = accounts.sign_in_told(login, told).await;
            let Some(me) = me.upgrade() else { return };
            me.trying.take();
            me.look();
            match done {
                Ok(()) | Err(NotIn::Left) => {}
                Err(NotIn::Exposed) => me.ask_anyway(told),
                Err(NotIn::Lists) => me.tell_of_lists(told),
                Err(NotIn::Failed { url, error, api_key }) => {
                    me.say(&why_not(&url, &error, api_key));
                    if error.login_refused() {
                        me.password.grab_focus();
                    }
                }
            }
        });
        self.trying.replace(Some(trying));
        self.look();
    }

    fn ask_anyway(self: &Rc<Self>, told: Told) {
        let dialog = adw::AlertDialog::builder()
            .heading(tr!(login_unencrypted_title))
            .body(tr!(login_unencrypted_message))
            .default_response("back")
            .close_response("back")
            .build();
        dialog.add_responses(&[("back", tr!(login_go_back)), ("anyway", tr!(login_connect_anyway))]);
        dialog.set_response_appearance("anyway", adw::ResponseAppearance::Destructive);
        let me = Rc::downgrade(self);
        dialog.connect_response(Some("anyway"), move |_, _| {
            if let Some(me) = me.upgrade() {
                me.go(Told { exposed: true, ..told });
            }
        });
        dialog.present(self.window.upgrade().as_ref());
    }

    /// Nobody on this account has used Seiðr yet: what it keeps on the server, before it does.
    fn tell_of_lists(self: &Rc<Self>, told: Told) {
        let dialog = adw::AlertDialog::builder()
            .heading(tr!(login_lists_title))
            .body(tr!(login_lists_message))
            .default_response("go")
            .close_response("cancel")
            .build();
        dialog.add_responses(&[("cancel", tr!(login_cancel)), ("go", tr!(vis_continue))]);
        dialog.set_response_appearance("go", adw::ResponseAppearance::Suggested);
        let me = Rc::downgrade(self);
        dialog.connect_response(Some("go"), move |_, _| {
            if let Some(me) = me.upgrade() {
                me.go(Told { lists: true, ..told });
            }
        });
        dialog.present(self.window.upgrade().as_ref());
    }
}

/// Changing the layout hides the page for a frame, and the keyboard goes elsewhere. So `entry` gets it back, with the cursor
/// where it was and nothing selected: the next key would replace what's been typed.
fn keep_cursor(entry: &impl IsA<gtk::Editable>) {
    let Some(text) = entry.delegate().and_downcast::<gtk::Text>() else { return };
    let left = Rc::new(std::cell::Cell::new(None::<(Instant, i32)>));
    text.connect_has_focus_notify(glib::clone!(
        #[strong]
        left,
        move |text| left.set((!text.has_focus()).then(|| (Instant::now(), text.position())))
    ));
    text.connect_map(move |text| {
        let Some((_, at)) = left.take().filter(|(when, _)| when.elapsed() < Duration::from_millis(300)) else { return };
        let text = text.downgrade();
        // Whatever got the focus meanwhile has it by then.
        glib::idle_add_local_once(move || {
            if let Some(text) = text.upgrade() {
                text.grab_focus_without_selecting();
                text.set_position(at);
            }
        });
    });
}

/// Which goes where: heading and help on the left and the form on the right, or one under the other. The same widgets
/// either way, so what's being typed stays.
fn lay_out(grid: &gtk::Grid, [heading, form, help]: [&gtk::Widget; 3], wide: bool) {
    let places = if wide { [(0, 0, 1), (1, 0, 2), (0, 1, 1)] } else { [(0, 0, 1), (0, 1, 1), (0, 2, 1)] };
    let layout = grid.layout_manager().and_downcast::<gtk::GridLayout>();
    for (widget, (column, row, tall)) in [heading, form, help].into_iter().zip(places) {
        if let Some(at) = layout.as_ref().and_then(|l| l.layout_child(widget).downcast::<gtk::GridLayoutChild>().ok()) {
            at.set_column(column);
            at.set_row(row);
            at.set_row_span(tall);
        }
    }
    heading.set_valign(if wide { gtk::Align::End } else { gtk::Align::Fill });
    help.set_valign(if wide { gtk::Align::Start } else { gtk::Align::Fill });
    grid.set_column_homogeneous(wide);
    grid.queue_resize();
}

pub fn page(window: &Window, engine: &Engine, form: &Form) -> Start {
    let upright = |spacing| gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(spacing).build();
    let heading = upright(18);
    let logo = banner::new();
    // Words that need more room than there is make the page scroll, not the logo vanish.
    logo.set_height_request(64);
    heading.append(&logo);
    let why = if form.lost { tr!(keyring_replaced) } else { tr!(login_heading) };
    heading.append(&centred(why, if form.lost { &[] } else { &["dimmed"] }));

    let url = adw::EntryRow::builder()
        .title(tr!(login_server_url))
        .text(&form.url)
        .input_purpose(gtk::InputPurpose::Url)
        .input_hints(gtk::InputHints::NO_SPELLCHECK | gtk::InputHints::LOWERCASE)
        .build();
    let name = adw::EntryRow::builder()
        .title(tr!(login_username))
        .text(&form.username)
        .input_hints(gtk::InputHints::NO_SPELLCHECK | gtk::InputHints::LOWERCASE)
        .build();
    let password = adw::PasswordEntryRow::builder().title(tr!(login_password)).build();
    let fields = adw::PreferencesGroup::new();
    fields.add(&url);
    fields.add(&name);
    fields.add(&password);
    let error = gtk::Label::builder()
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .xalign(0.0)
        .selectable(true)
        .focusable(false)
        .visible(false)
        .css_classes(["error"])
        .build();
    let face = gtk::Stack::new();
    face.add_named(&gtk::Label::new(Some(tr!(login_log_in))), Some("label"));
    face.add_named(&adw::Spinner::new(), Some("busy"));
    let button = gtk::Button::builder()
        .child(&face)
        .halign(gtk::Align::Center)
        .css_classes(["pill", "suggested-action"])
        .build();
    crate::widgets::let_wrap(&button);
    button.update_property(&[gtk::accessible::Property::Label(tr!(login_log_in))]);
    let boxed = upright(18);
    boxed.set_valign(gtk::Align::Center);
    boxed.append(&fields);
    // Not a placeholder, which an entry row draws over its title.
    let example = gtk::Label::builder()
        .label(EXAMPLE)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .css_classes(["caption", "dimmed"])
        .build();
    url.bind_property("text", &example, "visible")
        .transform_to(|_, t: String| Some(t.is_empty()))
        .sync_create()
        .build();
    boxed.append(&example);
    boxed.append(&error);
    boxed.append(&button);

    let help = upright(6);
    let state = window.state();
    let steps = centred("", &["dimmed"]);
    help.append(&centred(tr!(login_other_device_title), &["heading"]));
    help.append(&steps);
    help.append(&ready(&state));
    // Only while another device can find this one.
    state
        .bind_property("welcomes-as", &steps, "label")
        .transform_to(|_, name: Option<String>| {
            Some(name.map(|n| tr!(login_other_device_steps, device = n)).unwrap_or_default())
        })
        .sync_create()
        .build();
    state
        .bind_property("welcomes-as", &help, "visible")
        .transform_to(|_, name: Option<String>| Some(name.is_some()))
        .sync_create()
        .build();

    let log_in = Rc::new(LogIn {
        accounts: Arc::downgrade(&engine.accounts),
        window: window.downgrade(),
        url: url.clone(),
        name: name.clone(),
        password: password.clone(),
        error,
        button: button.clone(),
        face,
        trying: RefCell::default(),
    });
    log_in.look();
    let changed = {
        let me = Rc::downgrade(&log_in);
        move || {
            if let Some(me) = me.upgrade() {
                me.look();
            }
        }
    };
    for entry in [url.upcast_ref::<gtk::Editable>(), name.upcast_ref(), password.upcast_ref()] {
        let changed = changed.clone();
        entry.connect_changed(move |_| changed());
        keep_cursor(entry);
    }
    // Return goes to the next one, and logs in from the last.
    for (from, to) in [(&url, name.upcast_ref::<gtk::Widget>()), (&name, password.upcast_ref())] {
        let to = to.downgrade();
        from.connect_entry_activated(move |_| {
            if let Some(to) = to.upgrade() {
                to.grab_focus();
            }
        });
    }
    // The page holds it, so it goes when the page does.
    button.connect_clicked(glib::clone!(
        #[strong]
        log_in,
        move |_| log_in.go(Told::default())
    ));
    let me = Rc::downgrade(&log_in);
    password.connect_entry_activated(move |_| {
        if let Some(me) = me.upgrade() {
            me.go(Told::default());
        }
    });

    let grid = gtk::Grid::builder()
        .row_spacing(24)
        .column_spacing(48)
        .valign(gtk::Align::Center)
        .css_classes(["start-page"])
        .build();
    let parts: [gtk::Widget; 3] = [heading.upcast(), boxed.upcast(), help.upcast()];
    for (i, part) in (0..).zip(&parts) {
        part.set_hexpand(true);
        grid.attach(part, 0, i, 1, 1);
    }
    lay_out(&grid, parts.each_ref(), false);
    let clamp = adw::Clamp::builder().maximum_size(480).child(&grid).build();
    let back = form.back.then(|| {
        let accounts = Arc::downgrade(&engine.accounts);
        Rc::new(move || {
            if let Some(accounts) = accounts.upgrade() {
                accounts.someone_else();
            }
        }) as Rc<dyn Fn()>
    });
    let view = bare(window, &clamp, back.as_ref());
    let bin = adw::BreakpointBin::builder().child(&view).width_request(300).height_request(200).build();
    if let Ok(condition) = adw::BreakpointCondition::parse("min-width: 700sp and min-aspect-ratio: 1/1") {
        let wide = adw::Breakpoint::new(condition);
        wide.add_setter(&clamp, "maximum-size", Some(&960.to_value()));
        for (on, apply) in [(true, true), (false, false)] {
            let (grid, parts) = (grid.downgrade(), parts.each_ref().map(|p| p.downgrade()));
            let change = move |_: &adw::Breakpoint| {
                if let (Some(grid), [Some(a), Some(b), Some(c)]) =
                    (grid.upgrade(), parts.each_ref().map(glib::WeakRef::upgrade))
                {
                    lay_out(&grid, [&a, &b, &c], on);
                }
            };
            if apply {
                wide.connect_apply(change)
            } else {
                wide.connect_unapply(change)
            };
        }
        bin.add_breakpoint(wide);
    }
    let first: gtk::Widget = match (form.url.is_empty(), form.username.is_empty()) {
        (true, _) => url.upcast(),
        (_, true) => name.upcast(),
        _ => password.upcast(),
    };
    Start { page: bin.upcast(), focus: Some(first), back: back.map(super::always) }
}
