//! A scene behind something: a Wrapped!'s page, or Home's banner.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use gtk::{glib, graphene, gsk, prelude::*, subclass::prelude::*};
use seidr_core::wrapped::{scene::Scene, year::look};

use super::{Moving, paint};
use crate::theme::rgba;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct SceneView {
        pub backdrop: RefCell<Option<paint::Backdrop>>,
        /// A veil of the ground over it all, from the top to the foot.
        pub veil: Cell<Option<([f32; 2], i32)>>,
        pub seconds: Cell<f32>,
        pub moving: OnceCell<Rc<Moving>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SceneView {
        const NAME: &'static str = "SeidrSceneView";
        type Type = super::SceneView;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_accessible_role(gtk::AccessibleRole::Presentation);
        }
    }

    impl ObjectImpl for SceneView {}

    impl WidgetImpl for SceneView {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let (w, h) = (self.obj().width() as f32, self.obj().height() as f32);
            let backdrop = self.backdrop.borrow();
            let Some(backdrop) = &*backdrop else { return };
            backdrop.draw(snapshot, w, h, 1.0, self.seconds.get());
            if let Some((veil, year)) = self.veil.get() {
                let ground = look(year).ground;
                let stops =
                    [gsk::ColorStop::new(0.0, rgba(ground, veil[0])), gsk::ColorStop::new(1.0, rgba(ground, veil[1]))];
                let foot = graphene::Point::new(0.0, h);
                snapshot.append_linear_gradient(
                    &graphene::Rect::new(0.0, 0.0, w, h),
                    &graphene::Point::zero(),
                    &foot,
                    &stops,
                );
            }
        }
    }
}

glib::wrapper! {
    pub struct SceneView(ObjectSubclass<imp::SceneView>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl SceneView {
    pub fn new(scene: Scene, year: i32, confetti: usize) -> Self {
        let view: Self = glib::Object::builder().property("can-target", false).build();
        view.imp().backdrop.replace(Some(paint::Backdrop::new(scene, year, confetti)));
        let weak = view.downgrade();
        let moving = Moving::new(&view, move |seconds| {
            if let Some(view) = weak.upgrade() {
                view.imp().seconds.set(view.imp().seconds.get() + seconds);
                view.queue_draw();
            }
        });
        view.imp().moving.set(moving).ok();
        view
    }

    /// Behind a playlist's page: faint enough to read its songs over.
    pub fn for_page(year: i32) -> Self {
        let view = Self::new(Scene::Crossed, year, 24);
        view.imp().veil.set(Some(([0.68, 0.76], year)));
        view
    }
}
