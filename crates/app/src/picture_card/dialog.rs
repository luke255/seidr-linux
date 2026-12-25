//! Share as picture.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use seidr_core::picture_card::Card;
use seidr_i18n::tr;

use super::{CardView, face, share_button};
use crate::{
    browse::{go, pictures},
    theme::{self, ArtLook, Mode, READ_AT, Theme, Tint},
    window::Window,
};

/// What came of a cover: asked for once, since a card without it is better than none.
async fn cover(id: &str) -> Option<(gdk::Texture, glib::Bytes)> {
    let file = pictures::file(id, READ_AT).await.ok()?;
    let bytes = file.clone();
    let texture = gio::spawn_blocking(move || gdk::Texture::from_bytes(&bytes)).await.ok()?.ok()?;
    Some((texture, file))
}

/// The picture, and the colours it gives: only one cover has any, by the app's one rule.
async fn art(card: &Card) -> (Option<gdk::Paintable>, ArtLook) {
    match card.covers.as_slice() {
        _ if card.loved => (None, ArtLook::GREY),
        [] => (None, ArtLook::GREY),
        [one] => match cover(one).await {
            Some((texture, file)) => {
                let look = theme::read_cover(one, file).await.unwrap_or(ArtLook::GREY);
                (Some(texture.upcast()), look)
            }
            None => (None, ArtLook::GREY),
        },
        several => {
            let mut tiles = vec![];
            for id in several {
                tiles.push(cover(id).await.map(|(texture, _)| texture));
            }
            (face::mosaic(&tiles), ArtLook::GREY)
        }
    }
}

pub fn share(window: &Window, card: Card) {
    let view = CardView::new();
    let spinner = adw::Spinner::builder().width_request(32).height_request(32).build();
    let place = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).vexpand(true).build();
    place.add_child(&spinner);
    place.add_child(&view);
    let lists = adw::SwitchRow::builder().title(tr!(share_top_songs)).sensitive(false).build();
    let switch = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .visible(!card.top.is_empty())
        .build();
    switch.append(&lists);

    let dialog = adw::Dialog::builder()
        .title(tr!(menu_share_picture))
        .content_width(400)
        .content_height(760)
        .css_classes(["share-dialog"])
        .build();
    let (toasts, weak) = (window.downgrade(), dialog.downgrade());
    let share = share_button(
        &view,
        move |said| {
            if let Some(window) = toasts.upgrade() {
                window.toasts().say(said);
            }
        },
        move || {
            if let Some(dialog) = weak.upgrade() {
                dialog.close();
            }
        },
    );
    share.add_css_class("pill");
    share.set_halign(gtk::Align::Center);
    share.set_sensitive(false);
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    for (side, room) in [("margin-start", 18), ("margin-end", 18), ("margin-bottom", 18), ("margin-top", 6)] {
        body.set_property(side, room);
    }
    body.append(&place);
    body.append(&switch);
    body.append(&share);
    let whole = adw::ToolbarView::builder().content(&body).build();
    whole.add_top_bar(&adw::HeaderBar::new());
    // What's said shows over the dialog, which is over the window's own place for it.
    dialog.set_child(Some(&window.toasts().over(&whole)));

    let tint = Rc::new(Cell::new(None::<Tint>));
    let coming = go(glib::clone!(
        #[weak]
        dialog,
        #[strong]
        tint,
        async move {
            let (picture, look) = art(&card).await;
            // The card's always dark; what's under it is in the dialog's own light.
            let own = Tint::new(&look.look(Theme::mode()));
            let look = look.look(Mode::DARK);
            own.add(&share);
            own.add(&lists);
            own.set(Some(1.0));
            tint.set(Some(own));
            let draw = move |list: bool| {
                let picture = picture.clone();
                face::draw(&card, list, Rc::new(move || picture.clone()), look)
            };
            view.set_card(draw(false));
            place.set_visible_child(&view);
            share.set_sensitive(true);
            lists.set_sensitive(true);
            lists.connect_active_notify(glib::clone!(
                #[weak]
                view,
                move |lists| view.set_card(draw(lists.is_active()))
            ));
            if dialog.focus().is_none_or(|f| !f.is_ancestor(&place)) {
                share.grab_focus();
            }
        }
    ));
    let coming = Cell::new(Some(coming));
    dialog.connect_closed(move |_| {
        coming.take();
        tint.take();
    });
    dialog.present(Some(window));
}
