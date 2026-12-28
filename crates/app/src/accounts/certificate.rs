//! A client certificate for a server that asks for one: choosing the file, its password, and links that offer one.

use std::{rc::Rc, time::Duration};

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_engine::{
    Engine,
    accounts::{Now, Stage},
    client_cert::{MOST, Unusable},
};
use seidr_i18n::tr;

use super::password::{Password, Words};
use crate::{
    backend,
    preferences::{Part, Preferences, Shown, link},
    window::Window,
};

/// The action a `seidr-cert:` link goes to. It holds a key and its password: never log it.
pub const LINK: &str = "certificate-link";

/// Settings, Connection.
pub fn fill(preferences: &Rc<Preferences>) {
    let Ok(engine) = backend::engine() else { return };
    let mut chosen = engine.client_cert.chosen();
    let row = adw::ActionRow::builder().title(tr!(settings_client_cert)).use_markup(false).build();
    row.add_prefix(&gtk::Image::from_icon_name("application-certificate-symbolic"));
    let import =
        link(tr!(settings_client_cert_import), tr!(settings_client_cert_import_hint), "document-open-symbolic");
    let stop = adw::ButtonRow::builder().title(tr!(settings_client_cert_remove)).build();
    stop.add_css_class("destructive-action");
    import.connect_activated(glib::clone!(
        #[weak(rename_to = dialog)]
        preferences.dialog,
        move |row| {
            let say = move |said: &str| dialog.add_toast(adw::Toast::builder().title(said).use_markup(false).build());
            choose(row, say);
        }
    ));
    stop.connect_activated(glib::clone!(
        #[weak]
        import,
        move |_| {
            // This one's about to go, and the keyboard with it.
            import.grab_focus();
            if let Ok(engine) = backend::engine() {
                let cert = engine.client_cert.clone();
                glib::spawn_future_local(async move { cert.clear().await });
            }
        }
    ));
    preferences.add(Part::Connection, &row, Shown::Advanced);
    preferences.add(Part::Connection, &import, Shown::Advanced);
    preferences.add(Part::Connection, &stop, Shown::Advanced);
    let (row, stop, show) = (row.downgrade(), stop.downgrade(), preferences.hider());
    glib::spawn_future_local(async move {
        loop {
            let name = chosen.borrow_and_update().clone();
            let (Some(row), Some(stop)) = (row.upgrade(), stop.upgrade()) else { return };
            row.set_subtitle(name.as_deref().unwrap_or(tr!(settings_client_cert_hint)));
            show(stop.upcast_ref(), name.is_some());
            drop((row, stop));
            if chosen.changed().await.is_err() {
                return;
            }
        }
    });
}

/// The file, then its password. `say` tells what came of it.
fn choose(over: &impl IsA<gtk::Widget>, say: impl Fn(&str) + 'static) {
    // Browsers give a .p12 any type they like, so everything can be shown too.
    let (likely, all) = (gtk::FileFilter::new(), gtk::FileFilter::new());
    for end in ["p12", "pfx"] {
        likely.add_suffix(end);
    }
    likely.set_name(Some(".p12, .pfx"));
    all.add_pattern("*");
    all.set_name(Some("*"));
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.extend_from_slice(&[likely, all]);
    let files =
        gtk::FileDialog::builder().title(tr!(settings_client_cert_import)).modal(true).filters(&filters).build();
    let over = over.clone().upcast::<gtk::Widget>();
    glib::spawn_future_local(async move {
        let window = over.root().and_downcast::<gtk::Window>();
        let file = match files.open_future(window.as_ref()).await {
            Ok(file) => file,
            Err(e) => {
                if !e.matches(gtk::DialogError::Dismissed) && !e.matches(gtk::DialogError::Cancelled) {
                    glib::g_warning!("seidr", "can't choose a file: {e}");
                    say(tr!(cert_error_unreadable));
                }
                return;
            }
        };
        match read(&file).await {
            Some(bytes) => ask_password(&over, bytes, file.basename().map(|n| n.display().to_string()), say),
            None => say(tr!(cert_error_unreadable)),
        }
    });
}

/// All of it, unless it's too big to be one.
async fn read(file: &gio::File) -> Option<Vec<u8>> {
    let stream = file.read_future(glib::Priority::DEFAULT).await.ok()?;
    let (mut bytes, read, failed) = stream.read_all_future(vec![0; MOST + 1], glib::Priority::DEFAULT).await.ok()?;
    bytes.truncate(read);
    (failed.is_none() && read <= MOST).then_some(bytes)
}

fn ask_password(over: &gtk::Widget, bytes: Vec<u8>, file: Option<String>, say: impl Fn(&str) + 'static) {
    let body = tr!(cert_password_message, file = file.as_deref().unwrap_or(".p12"));
    let words = Words {
        title: tr!(cert_password_title),
        body: &body,
        after: None,
        label: tr!(cert_password),
        go: tr!(cert_import),
    };
    let say = Rc::new(say);
    let asking = Password::new(&words, true, move |asking, password| {
        let Ok(engine) = backend::engine() else { return };
        let (cert, bytes, file, say) = (engine.client_cert.clone(), bytes.clone(), file.clone(), say.clone());
        let me = Rc::downgrade(asking);
        asking.busy(async move {
            let done = cert.import(bytes, password, file).await;
            let Some(me) = me.upgrade() else { return };
            match done {
                Ok(name) => {
                    me.dialog.close();
                    say(&tr!(cert_imported, name = name));
                }
                Err(Unusable::Password) => me.wrong(tr!(cert_error_password)),
                Err(Unusable::NoKey) => me.wrong(tr!(cert_error_no_key)),
                Err(Unusable::Unreadable) => me.wrong(tr!(cert_error_unreadable)),
            }
        });
    });
    asking.dialog.present(Some(over));
}

/// Nothing's asked over a code, or while it isn't clear yet who's here. Whether there's anybody to ask.
/// One question at a time, too.
async fn settled(engine: &std::rc::Weak<Engine>, window: &glib::WeakRef<Window>) -> bool {
    let Some(mut now) = engine.upgrade().map(|e| e.accounts.watch()) else { return false };
    loop {
        let ready = |n: &Now| matches!(n.stage, Stage::LogIn(_) | Stage::Picker { .. } | Stage::App);
        if now.wait_for(ready).await.is_err() {
            return false;
        }
        match window.upgrade().map(|w| w.visible_dialog().is_some_and(|d| d.is::<adw::AlertDialog>())) {
            None => return false,
            Some(false) => return true,
            Some(true) => glib::timeout_future(Duration::from_millis(500)).await,
        }
    }
}

/// Once a run, if a server wants a certificate and there's none: offers to choose one.
pub fn offer(window: &Window) {
    let Ok(engine) = backend::engine() else { return };
    let mut wanted = engine.client_cert.wanted();
    let engine = Rc::downgrade(&engine);
    let window = window.downgrade();
    glib::spawn_future_local(async move {
        // Another window may have offered it.
        while wanted.wait_for(|w| *w).await.is_ok() && settled(&engine, &window).await {
            // Only to somebody who's there to see it.
            let Some(there) = window.upgrade() else { return };
            if !there.is_mapped() {
                drop(there);
                glib::timeout_future_seconds(1).await;
                continue;
            }
            if !engine.upgrade().is_some_and(|e| e.client_cert.may_offer()) {
                return;
            }
            let ask = adw::AlertDialog::builder()
                .heading(tr!(cert_offer_title))
                .body(tr!(cert_offer_text))
                .default_response("choose")
                .close_response("later")
                .build();
            ask.add_responses(&[("later", tr!(vis_not_now)), ("choose", tr!(cert_offer_choose))]);
            ask.set_response_appearance("choose", adw::ResponseAppearance::Suggested);
            ask.connect_response(
                Some("choose"),
                glib::clone!(
                    #[weak]
                    there,
                    move |_, _| {
                        let window = there.downgrade();
                        choose(&there, move |said| {
                            if let Some(window) = window.upgrade() {
                                window.toasts().say(said);
                            }
                        });
                    }
                ),
            );
            return ask.present(Some(&there));
        }
    });
}

/// Any web page can open a link, so it's nothing until somebody agrees to it. `show` brings the window up.
pub fn take_links(app: &adw::Application, show: fn(&adw::Application) -> Window) {
    let action = gio::ActionEntry::builder(LINK)
        .parameter_type(Some(glib::VariantTy::STRING))
        .activate(move |app: &adw::Application, _, link| {
            let Some(link) = link.and_then(|l| l.get::<String>()) else { return };
            let window = show(app);
            // A file or something else altogether.
            if link.starts_with("seidr-cert:") {
                glib::spawn_future_local(async move { take(&window, link).await });
            }
        })
        .build();
    app.add_action_entries([action]);
}

async fn take(window: &Window, link: String) {
    let Ok(engine) = backend::engine() else { return };
    let cert = engine.client_cert.clone();
    let read = cert.read_link(link).await;
    let weak = Rc::downgrade(&engine);
    drop(engine);
    if !settled(&weak, &window.downgrade()).await {
        return;
    }
    let Ok(offered) = read else { return window.toasts().say(tr!(cert_link_unreadable)) };
    let server = weak.upgrade().and_then(|e| {
        let now = e.accounts.watch().borrow().clone();
        now.account_in_use().and_then(|a| glib::Uri::parse(&a.url, glib::UriFlags::NONE).ok()?.host())
    });
    let body = match server {
        Some(server) => tr!(cert_link_text, name = offered.name.as_str(), server = server),
        None => tr!(cert_link_text_signed_out, name = offered.name.as_str()),
    };
    let ask = adw::AlertDialog::builder()
        .heading(tr!(cert_link_title))
        .body(body)
        .default_response("cancel")
        .close_response("cancel")
        .build();
    ask.add_responses(&[("cancel", tr!(common_cancel)), ("use", tr!(cert_link_use))]);
    if ask.choose_future(Some(window)).await == "use" {
        window.toasts().say(&match cert.accept(offered).await {
            Ok(name) => tr!(cert_imported, name = name),
            Err(_) => tr!(cert_error_unreadable).into(),
        });
    }
}
