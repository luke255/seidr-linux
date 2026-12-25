//! A button's words, or its icon where they don't fit: two buttons and a window's own three share a phone's width.

use gtk::{glib, prelude::*, subclass::prelude::*};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Fit {
        pub words: gtk::Label,
        pub icon: gtk::Image,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Fit {
        const NAME: &'static str = "SeidrFit";
        type Type = super::Fit;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Fit {
        fn constructed(&self) {
            self.parent_constructed();
            self.words.set_parent(&*self.obj());
            self.icon.set_parent(&*self.obj());
        }

        fn dispose(&self) {
            self.words.unparent();
            self.icon.unparent();
        }
    }

    impl WidgetImpl for Fit {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let (words, icon) = (self.words.measure(orientation, -1), self.icon.measure(orientation, -1));
            if orientation == gtk::Orientation::Horizontal {
                return (icon.0, words.1.max(icon.1), -1, -1);
            }
            (words.0.max(icon.0), words.1.max(icon.1), -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let fits = width >= self.words.measure(gtk::Orientation::Horizontal, -1).1;
            self.words.set_child_visible(fits);
            self.icon.set_child_visible(!fits);
            if fits {
                self.words.allocate(width, height, baseline, None);
            } else {
                self.icon.allocate(width, height, baseline, None);
            }
        }
    }
}

glib::wrapper! {
    pub struct Fit(ObjectSubclass<imp::Fit>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// A button that says `words`, or shows `icon`.
pub fn button(words: &str, icon: &str) -> gtk::Button {
    let fit: Fit = glib::Object::new();
    fit.imp().words.set_label(words);
    fit.imp().icon.set_icon_name(Some(icon));
    let button = gtk::Button::builder().child(&fit).tooltip_text(words).css_classes(["text-button"]).build();
    button.update_property(&[gtk::accessible::Property::Label(words)]);
    button
}
