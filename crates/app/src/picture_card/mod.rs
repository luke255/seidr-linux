//! Pictures to share: a card drawn at a size of its own ([`Drawn`]), shown scaled to fit ([`CardView`]), and copied, saved or
//! dragged out from there ([`share_button`]). A Wrapped!'s last page uses these as they are; [`share`] is Share as picture
//! for songs, albums and playlists. Whatever else is to be shared as a picture goes through here too.

mod dialog;
mod face;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::{gdk, gio, glib, graphene, gsk, prelude::*, subclass::prelude::*};
use seidr_core::{
    picture_card::{Top, file_name},
    server::model::Song,
};
use seidr_i18n::tr;

pub use dialog::share;

use crate::{backend, wrapped::paint::render};

/// The songs a card can list, by the rules of whoever's looking.
pub fn top(songs: &[Song], by: Option<&str>) -> Vec<Top> {
    let kid = backend::engine().ok().and_then(|e| e.kids.own());
    seidr_core::picture_card::top(songs, by, |id| kid.as_ref().is_none_or(|kid| kid.shows_title(id)))
}

/// Pixels to each of a card's own units.
const SCALE: i32 = 3;

/// A card, ready: it looks the same however big it's shown.
#[derive(Clone)]
pub struct Drawn {
    pub node: gsk::RenderNode,
    pub size: (f32, f32),
    pub radius: f32,
    /// The file's, without its ending.
    pub name: String,
    /// What's on it, to a screen reader.
    pub about: String,
}

impl Drawn {
    /// What's shared: always as many pixels, whatever the window or the text size.
    pub fn picture(&self) -> Option<gdk::Texture> {
        render(&self.node, self.size.0 as i32, self.size.1 as i32, SCALE)
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct CardView {
        pub card: RefCell<Option<Drawn>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for CardView {
        const NAME: &'static str = "SeidrCardView";
        type Type = super::CardView;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("picture-card");
            class.set_accessible_role(gtk::AccessibleRole::Img);
        }
    }

    impl ObjectImpl for CardView {}

    impl WidgetImpl for CardView {
        fn measure(&self, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            let size = self.card.borrow().as_ref().map_or((360.0, 560.0), |c| c.size);
            let along = if orientation == gtk::Orientation::Horizontal { size.0 } else { size.1 };
            (100, along as i32, -1, -1)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let card = self.card.borrow();
            let Some(card) = &*card else { return };
            let (x, y, scale) = self.obj().place(card);
            snapshot.save();
            snapshot.translate(&graphene::Point::new(x, y));
            snapshot.scale(scale, scale);
            let all = graphene::Rect::new(0.0, 0.0, card.size.0, card.size.1);
            snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(all, card.radius));
            snapshot.append_node(&card.node);
            snapshot.pop();
            snapshot.restore();
        }
    }
}

glib::wrapper! {
    /// A card as big as fits, which can be dragged out as a picture.
    pub struct CardView(ObjectSubclass<imp::CardView>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl CardView {
    pub fn new() -> Self {
        let view: Self = glib::Object::builder().property("hexpand", true).property("vexpand", true).build();
        let drag = gtk::DragSource::builder().actions(gdk::DragAction::COPY).build();
        drag.connect_prepare(glib::clone!(
            #[weak]
            view,
            #[upgrade_or]
            None,
            move |drag, x, y| {
                let card = view.card()?;
                let (left, top, scale) = view.place(&card);
                let (x, y) = ((x as f32 - left) / scale, (y as f32 - top) / scale);
                if !(0.0..card.size.0).contains(&x) || !(0.0..card.size.1).contains(&y) {
                    return None;
                }
                let picture = card.picture()?;
                drag.set_icon(Some(&small(&picture)), 0, 0);
                Some(gdk::ContentProvider::for_value(&picture.to_value()))
            }
        ));
        view.add_controller(drag);
        view
    }

    pub fn set_card(&self, card: Option<Drawn>) {
        if let Some(card) = &card {
            self.update_property(&[gtk::accessible::Property::Label(&card.about)]);
        }
        self.imp().card.replace(card);
        self.queue_resize();
        self.queue_draw();
    }

    pub fn card(&self) -> Option<Drawn> {
        self.imp().card.borrow().clone()
    }

    fn place(&self, card: &Drawn) -> (f32, f32, f32) {
        let (w, h) = (self.width() as f32, self.height() as f32);
        let scale = (w / card.size.0).min(h / card.size.1);
        ((w - card.size.0 * scale) / 2.0, (h - card.size.1 * scale) / 2.0, scale)
    }
}

/// To go along with the pointer.
fn small(picture: &gdk::Texture) -> gdk::Paintable {
    let ratio = picture.width() as f32 / picture.height().max(1) as f32;
    let (w, h) = (160.0 * ratio.min(1.0), 160.0 / ratio.max(1.0));
    let snapshot = gtk::Snapshot::new();
    snapshot.append_scaled_texture(picture, gsk::ScalingFilter::Trilinear, &graphene::Rect::new(0.0, 0.0, w, h));
    snapshot.to_paintable(None).unwrap_or_else(|| picture.clone().upcast())
}

/// Share, for the card in `view`: copy it, or save it. `say` tells how it went, and `done` that it's been shared.
pub fn share_button(view: &CardView, say: impl Fn(&str) + 'static, done: impl Fn() + 'static) -> gtk::MenuButton {
    let menu = gio::Menu::new();
    menu.append(Some(tr!(picture_copy)), Some("picture.copy"));
    menu.append(Some(tr!(picture_save)), Some("picture.save"));
    let content = adw::ButtonContent::builder().icon_name("seidr-share-symbolic").label(tr!(common_share)).build();
    let button = gtk::MenuButton::builder()
        .child(&content)
        .menu_model(&menu)
        .direction(gtk::ArrowType::Up)
        .css_classes(["share-picture"])
        .build();
    let (say, done): (Rc<dyn Fn(&str)>, Rc<dyn Fn()>) = (Rc::new(say), Rc::new(done));
    let busy = Rc::new(Cell::new(false));
    let actions = gio::SimpleActionGroup::new();
    for (name, saves) in [("copy", false), ("save", true)] {
        let action = gio::SimpleAction::new(name, None);
        let (view, button, say, done, busy) =
            (view.downgrade(), button.downgrade(), say.clone(), done.clone(), busy.clone());
        action.connect_activate(move |_, _| {
            let (Some(button), Some(view)) = (button.upgrade(), view.upgrade()) else { return };
            let Some(card) = view.card().filter(|_| !busy.replace(true)) else { return };
            button.set_sensitive(false);
            let (say, done, busy) = (say.clone(), done.clone(), busy.clone());
            glib::spawn_future_local(async move {
                let went = if saves { save(&button, &card).await } else { copy(&button, &card).await };
                busy.set(false);
                button.set_sensitive(true);
                match went {
                    Ok(true) => {
                        // First: what's said shows over whatever's in front then.
                        done();
                        say(if saves { tr!(picture_saved) } else { tr!(picture_copied) });
                    }
                    Ok(false) => {}
                    Err(why) => {
                        glib::g_warning!("seidr", "the picture can't be shared: {why}");
                        say(tr!(common_share_failed));
                    }
                }
            });
        });
        actions.add_action(&action);
    }
    button.insert_action_group("picture", Some(&actions));
    button
}

async fn png(card: &Drawn) -> Result<glib::Bytes, String> {
    let picture = card.picture().ok_or("it can't be drawn")?;
    gio::spawn_blocking(move || picture.save_to_png_bytes()).await.map_err(|_| "it can't be packed".to_owned())
}

async fn copy(from: &impl IsA<gtk::Widget>, card: &Drawn) -> Result<bool, String> {
    let (clipboard, bytes) = (from.clipboard(), png(card).await?);
    // As a file's bytes and as a picture: some apps only take the one.
    let texture = gdk::Texture::from_bytes(&bytes).map_err(|e| e.to_string())?;
    let both = gdk::ContentProvider::new_union(&[
        gdk::ContentProvider::for_bytes("image/png", &bytes),
        gdk::ContentProvider::for_value(&texture.to_value()),
    ]);
    clipboard.set_content(Some(&both)).map_err(|e| e.to_string())?;
    Ok(true)
}

/// False: they thought better of it.
async fn save(from: &impl IsA<gtk::Widget>, card: &Drawn) -> Result<bool, String> {
    let files = gtk::FileDialog::builder().title(tr!(picture_save)).initial_name(file_name(&card.name)).modal(true);
    let files = match glib::user_special_dir(glib::UserDirectory::Pictures) {
        Some(pictures) => files.initial_folder(&gio::File::for_path(pictures)),
        None => files,
    };
    let window = from.root().and_downcast::<gtk::Window>();
    let to = match files.build().save_future(window.as_ref()).await {
        Ok(file) => file,
        Err(e) if e.matches(gtk::DialogError::Dismissed) || e.matches(gtk::DialogError::Cancelled) => return Ok(false),
        Err(e) => return Err(e.to_string()),
    };
    let (bytes, flags) = (png(card).await?, gio::FileCreateFlags::REPLACE_DESTINATION);
    to.replace_contents_future(bytes, None, false, flags).await.map_err(|(_, e)| e.to_string())?;
    Ok(true)
}
