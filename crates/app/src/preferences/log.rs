//! Share a log: what it says, with what's private taken out, shown in full before it goes anywhere.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::{links, log_export::FILE_NAME};
use seidr_engine::{background, logbook};
use seidr_i18n::tr;

use super::Preferences;
use crate::{backend, config};

/// What this app and computer are. Also in the About window, to copy into a report.
pub fn heading() -> String {
    let profile = if cfg!(debug_assertions) { "debug" } else { "release" };
    let var = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
    let display = gtk::gdk::Display::default().map_or("none", |d| match d.type_().name() {
        "GdkWaylandDisplay" => "Wayland",
        "GdkX11Display" => "X11",
        other => other,
    });
    let app = gio::Application::default().and_downcast::<gtk::Application>();
    let windows = app.map(|app| app.windows()).unwrap_or_default();
    let renderer = windows.iter().find_map(|w| w.renderer()).map_or("not drawing", |r| r.type_().name());
    [
        format!(
            "{} {} ({profile}{})",
            config::NAME,
            config::VERSION,
            config::build().map(|b| format!(", {b}")).unwrap_or_default()
        ),
        format!("{}, {}", distribution(), if background::is_sandboxed() { "Flatpak" } else { "not a Flatpak" }),
        format!("{}, {display}", var("XDG_CURRENT_DESKTOP").unwrap_or_else(|| "unknown desktop".into())),
        format!(
            "GTK {}.{}.{}, libadwaita {}.{}.{}, GStreamer {}",
            gtk::major_version(),
            gtk::minor_version(),
            gtk::micro_version(),
            adw::major_version(),
            adw::minor_version(),
            adw::micro_version(),
            logbook::gstreamer()
        ),
        format!("Graphics: {renderer}{}\n", cards().map(|c| format!(", {c}")).unwrap_or_default()),
    ]
    .join("\n")
}

/// The computer's own, not the Flatpak runtime's.
fn distribution() -> String {
    let read = |path| std::fs::read_to_string(path).ok();
    let about = read("/run/host/os-release").or_else(|| read("/etc/os-release")).unwrap_or_default();
    let name = about.lines().find_map(|line| line.strip_prefix("PRETTY_NAME="));
    name.map_or_else(|| "Linux".into(), |n| n.trim_matches('"').to_owned())
}

/// Each graphics card's driver and which card it is.
fn cards() -> Option<String> {
    let mut found: Vec<_> = std::fs::read_dir("/sys/class/drm")
        .ok()?
        .flatten()
        .filter(|f| f.file_name().to_string_lossy().starts_with("renderD"))
        .filter_map(|f| {
            let about = std::fs::read_to_string(f.path().join("device/uevent")).ok()?;
            let get = |name| about.lines().find_map(|l| l.strip_prefix(name)).unwrap_or_default();
            Some(format!("{} {}", get("DRIVER="), get("PCI_ID=")).trim().to_owned())
        })
        .collect();
    found.sort();
    Some(found.join(", ")).filter(|c| !c.is_empty())
}

/// This computer's own names, which the engine doesn't know.
fn known() -> Vec<(String, &'static str)> {
    let name = |s: std::ffi::OsString| s.to_string_lossy().into_owned();
    let home = glib::home_dir();
    let mut all = vec![(home.to_string_lossy().into_owned(), "<home>")];
    all.extend(home.canonicalize().ok().map(|h| (h.to_string_lossy().into_owned(), "<home>")));
    all.push((name(glib::user_name()), "<user>"));
    let host = glib::host_name().to_string();
    // One that was never named goes by its distribution, which the heading says anyway.
    let given = host != "localhost" && !distribution().to_lowercase().contains(&host.to_lowercase());
    all.extend(given.then_some((host, "<device>")));
    all
}

pub fn page(preferences: &Rc<Preferences>) -> adw::NavigationPage {
    let text = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .left_margin(12)
        .right_margin(12)
        .top_margin(12)
        .bottom_margin(12)
        .build();
    text.update_property(&[gtk::accessible::Property::Label(tr!(log_title))]);
    text.add_css_class("log");
    let scroller = gtk::ScrolledWindow::builder().child(&text).vexpand(true).build();
    let waits = adw::Spinner::builder().width_request(32).height_request(32).valign(gtk::Align::Center).build();
    let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).vexpand(true).build();
    stack.add_child(&waits);
    stack.add_child(&scroller);

    let button = |label: &str, icon: &str| {
        let content = adw::ButtonContent::builder().label(label).icon_name(icon).build();
        gtk::Button::builder().child(&content).sensitive(false).build()
    };
    let save = button(tr!(playlist_save), "document-save-symbolic");
    save.add_css_class("suggested-action");
    let copy = button(tr!(log_copy), "edit-copy-symbolic");
    let buttons = adw::WrapBox::builder().child_spacing(12).line_spacing(12).build();
    let report = gtk::Button::with_label(tr!(log_report));
    report.set_tooltip_text(Some(links::ISSUES));
    [&save, &copy, &report].into_iter().for_each(crate::widgets::let_wrap);
    buttons.append(&save);
    buttons.append(&copy);
    buttons.append(&report);
    let intro = gtk::Label::builder()
        .label(format!("{} {}", tr!(log_intro), tr!(log_names_stay)))
        .wrap(true)
        .xalign(0.0)
        .build();
    let top = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    for edge in ["margin-top", "margin-bottom", "margin-start", "margin-end"] {
        top.set_property(edge, 12);
    }
    top.append(&intro);
    top.append(&buttons);
    let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    all.append(&top);
    all.append(&stack);
    let view = adw::ToolbarView::builder().content(&all).build();
    view.add_top_bar(&adw::HeaderBar::new());

    let shown = |text: &gtk::TextView| {
        let b = text.buffer();
        b.text(&b.start_iter(), &b.end_iter(), false)
    };
    let toast = glib::clone!(
        #[weak(rename_to = dialog)]
        preferences.dialog,
        move |said: &str| dialog.add_toast(adw::Toast::new(said))
    );
    copy.connect_clicked(glib::clone!(
        #[weak]
        text,
        #[strong]
        toast,
        move |button| {
            button.clipboard().set_text(&shown(&text));
            toast(tr!(log_copied));
        }
    ));
    // The log stays here: whoever reports attaches it once they've read it.
    report.connect_clicked(glib::clone!(
        #[strong]
        toast,
        move |button| {
            let window = button.root().and_downcast::<gtk::Window>();
            let toast = toast.clone();
            gtk::UriLauncher::new(links::ISSUES).launch(window.as_ref(), gio::Cancellable::NONE, move |done| {
                if let Err(e) = done
                    && !e.matches(gtk::DialogError::Dismissed)
                {
                    glib::g_warning!("seidr", "the issues page can't be opened: {e}");
                    toast(links::ISSUES);
                }
            });
        }
    ));
    save.connect_clicked(glib::clone!(
        #[weak]
        text,
        #[strong]
        toast,
        move |button| {
            let files = gtk::FileDialog::builder().title(tr!(log_title)).initial_name(FILE_NAME).modal(true).build();
            let window = button.root().and_downcast::<gtk::Window>();
            let (said, toast) = (shown(&text), toast.clone());
            glib::spawn_future_local(async move {
                let to = match files.save_future(window.as_ref()).await {
                    Ok(file) => file,
                    Err(e) if e.matches(gtk::DialogError::Dismissed) || e.matches(gtk::DialogError::Cancelled) => {
                        return;
                    }
                    Err(e) => {
                        glib::g_warning!("seidr", "can't choose where to save: {e}");
                        return toast(tr!(log_save_failed));
                    }
                };
                let flags = gio::FileCreateFlags::REPLACE_DESTINATION;
                match to.replace_contents_future(said.as_bytes().to_vec(), None, false, flags).await {
                    Ok(_) => toast(tr!(log_saved)),
                    Err((_, e)) => {
                        glib::g_warning!("seidr", "the log can't be saved: {e}");
                        toast(tr!(log_save_failed));
                    }
                }
            });
        }
    ));

    if let Ok(engine) = backend::engine() {
        glib::spawn_future_local(glib::clone!(
            #[weak]
            text,
            #[weak]
            stack,
            async move {
                let known = known().into_iter().chain(engine.connect.names()).collect();
                let said = engine.shared_log(heading(), known).await;
                text.buffer().set_text(said.trim_end());
                stack.set_visible_child(&scroller);
                save.set_sensitive(true);
                copy.set_sensitive(true);
            }
        ));
    }
    adw::NavigationPage::new(&view, tr!(log_title))
}
