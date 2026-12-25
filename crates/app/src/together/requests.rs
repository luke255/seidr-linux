//! Somebody wants to join the queue here. It's asked over everything, whoever's in or nobody, and only an answer sends it
//! away. While nobody can see that, notifications ask.

use std::{cell::RefCell, collections::HashSet, time::Duration};

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::connect::message::Request;
use seidr_i18n::tr;

use super::face;
use crate::{backend, browse::follow, connect::DIALOG, listening::People, window::Window};

/// Moving between windows takes a moment in which none is in front.
const SETTLES: Duration = Duration::from_millis(500);

#[derive(Default)]
struct Up {
    dialog: Option<adw::Dialog>,
    shown: Vec<Request>,
    faces: Vec<People>,
    /// The sessions there's a notification for.
    told: HashSet<String>,
}

thread_local!(static UP: RefCell<Up> = RefCell::default());

fn id(session: &str) -> String {
    format!("join-{session}")
}

fn answer(session: &str, let_in: bool) {
    if let Ok(engine) = backend::engine() {
        engine.sharing.answer(session, let_in);
    }
}

pub fn start(app: &adw::Application) {
    let Ok(engine) = backend::engine() else { return };
    UP.take();
    for (name, let_in) in [("let-in", true), ("not-now", false)] {
        let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
        action.connect_activate(move |_, session| {
            if let Some(session) = session.and_then(|s| s.str()) {
                answer(session, let_in);
            }
        });
        app.add_action(&action);
    }
    let weak = app.downgrade();
    follow(engine.sharing.requests(), move |_| {
        if let Some(app) = weak.upgrade() {
            look(&app);
        }
    })
    .for_good();
    app.connect_window_removed(|app, _| look(app));
}

/// A new window has what's still to be answered, and one that isn't in front any more leaves it to the notifications.
pub fn attend(window: &Window) {
    let again = |window: &Window| {
        if let Some(app) = window.application().and_downcast::<adw::Application>() {
            glib::timeout_add_local_once(SETTLES, move || look(&app));
        }
    };
    window.connect_map(again);
    window.connect_is_active_notify(again);
}

fn look(app: &adw::Application) {
    let Ok(engine) = backend::engine() else { return };
    let now = engine.sharing.requests().borrow().to_vec();
    tell(app, &now);
    let window = app.windows().into_iter().find_map(|w| w.downcast::<Window>().ok()).filter(|w| w.is_mapped());
    let old = UP.with_borrow_mut(|up| {
        // One whose window was closed goes up again in the next.
        if up.dialog.as_ref().is_some_and(|d| d.root().is_none()) {
            up.dialog = None;
        }
        if up.shown != now || window.is_none() || up.dialog.is_none() {
            up.shown.clear();
        }
        if now.is_empty() || window.is_none() { up.dialog.take() } else { None }
    });
    if let Some(old) = old {
        old.force_close();
    }
    let Some(window) = window.filter(|_| !now.is_empty() && UP.with_borrow(|up| up.shown.is_empty())) else { return };
    let (body, faces) = all(&now);
    let dialog = UP.with_borrow_mut(|up| {
        (up.shown, up.faces) = (now, faces);
        if let Some(dialog) = &up.dialog {
            dialog.set_child(Some(&body));
            return None;
        }
        let dialog =
            adw::Dialog::builder().title(tr!(share_channel)).content_width(400).can_close(false).child(&body).build();
        dialog.set_widget_name(DIALOG);
        up.dialog = Some(dialog.clone());
        Some(dialog)
    });
    if let Some(dialog) = dialog {
        dialog.present(Some(&window));
    }
}

/// One notification for each request, unless somebody's looking, until it's answered.
fn tell(app: &adw::Application, now: &[Request]) {
    let in_front = app.windows().iter().any(|w| w.is_active() && !w.is_suspended());
    let (new, gone) = UP.with_borrow_mut(|up| {
        let gone: Vec<String> = up.told.iter().filter(|s| now.iter().all(|r| r.session != **s)).cloned().collect();
        up.told.retain(|s| !gone.contains(s));
        let new: Vec<&Request> = now.iter().filter(|r| !in_front && up.told.insert(r.session.clone())).collect();
        (new, gone)
    });
    gone.iter().for_each(|session| app.withdraw_notification(&id(session)));
    for r in new {
        let n = gio::Notification::new(&tr!(share_request, user = r.user.as_str()));
        n.set_body(Some(means(r)));
        n.set_priority(gio::NotificationPriority::Urgent);
        n.set_default_action("app.now-playing");
        let target = r.session.to_variant();
        n.add_button_with_target_value(tr!(share_not_now), "app.not-now", Some(&target));
        n.add_button_with_target_value(tr!(share_let_in), "app.let-in", Some(&target));
        app.send_notification(Some(&id(&r.session)), &n);
    }
}

fn means(r: &Request) -> &'static str {
    if r.kid { tr!(share_request_kid) } else { tr!(share_request_all) }
}

fn all(requests: &[Request]) -> (adw::ToolbarView, Vec<People>) {
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["join-requests"]).build();
    let mut faces = vec![];
    for (i, r) in requests.iter().enumerate() {
        if i > 0 {
            body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        }
        let picture = People::new(64, 1);
        picture.show(std::slice::from_ref(&r.user), &face);
        picture.widget.set_halign(gtk::Align::Center);
        let line = |text: &str, class: &str| {
            gtk::Label::builder()
                .label(text)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .justify(gtk::Justification::Center)
                .css_classes([class])
                .build()
        };
        let who = line(&tr!(share_request, user = r.user.as_str()), "title-3");
        let buttons = gtk::Box::builder().spacing(12).homogeneous(true).margin_top(6).build();
        for (words, let_in) in [(tr!(share_not_now), false), (tr!(share_let_in), true)] {
            let button = gtk::Button::builder().label(words).css_classes(["pill"]).build();
            if let_in {
                button.add_css_class("suggested-action");
            }
            // Whose, where there's more than one.
            button.update_relation(&[gtk::accessible::Relation::DescribedBy(&[who.upcast_ref()])]);
            let session = r.session.clone();
            button.connect_clicked(move |_| answer(&session, let_in));
            buttons.append(&button);
        }
        let one = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
        one.append(&picture.widget);
        one.append(&who);
        one.append(&line(means(r), "dimmed"));
        one.append(&buttons);
        body.append(&one);
        faces.push(picture);
    }
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .child(&body)
        .build();
    let whole = adw::ToolbarView::builder().content(&scroller).build();
    // Nothing on it closes it.
    let top = adw::HeaderBar::builder().show_end_title_buttons(false).show_start_title_buttons(false).build();
    whole.add_top_bar(&top);
    (whole, faces)
}
