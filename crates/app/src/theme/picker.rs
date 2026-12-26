use std::cell::OnceCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;
use seidr_core::palette::{Choice, Mode};
use seidr_i18n::{Msg, msg};

use super::Theme;

/// The 18 colours as round radio buttons, for Preferences. Choosing one changes the app at once and emits `chosen`: keep
/// `Theme::get().key()` then.
mod imp {
    use super::*;

    #[derive(Default)]
    pub struct ColourPicker {
        pub name: OnceCell<gtk::Label>,
        pub buttons: OnceCell<Vec<(Choice, gtk::CheckButton)>>,
        pub paint: OnceCell<gtk::CssProvider>,
        /// Set while the buttons are being made to agree with the theme, so that isn't taken for a choice.
        pub showing: std::cell::Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ColourPicker {
        const NAME: &'static str = "SeidrColourPicker";
        type Type = super::ColourPicker;
        type ParentType = gtk::Box;
    }

    impl ObjectImpl for ColourPicker {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: std::sync::OnceLock<Vec<glib::subclass::Signal>> = std::sync::OnceLock::new();
            SIGNALS.get_or_init(|| vec![glib::subclass::Signal::builder("chosen").build()])
        }

        fn constructed(&self) {
            self.parent_constructed();
            self.obj().build();
        }

        fn dispose(&self) {
            if let Some(paint) = self.paint.get() {
                gtk::style_context_remove_provider_for_display(&self.obj().display(), paint);
            }
        }
    }

    impl WidgetImpl for ColourPicker {}
    impl BoxImpl for ColourPicker {}
}

glib::wrapper! {
    pub struct ColourPicker(ObjectSubclass<imp::ColourPicker>)
        @extends gtk::Box, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

impl Default for ColourPicker {
    fn default() -> Self {
        glib::Object::builder().property("orientation", gtk::Orientation::Vertical).property("spacing", 12).build()
    }
}

/// The colour's name; the long one of System says where it comes from.
pub fn name(choice: Choice) -> &'static str {
    let m: Msg = match choice {
        Choice::System => msg::settings_theme_system,
        Choice::Neutral => msg::settings_theme_neutral,
        Choice::Red => msg::theme_red,
        Choice::Orange => msg::theme_orange,
        Choice::Amber => msg::theme_amber,
        Choice::Yellow => msg::theme_yellow,
        Choice::Lime => msg::theme_lime,
        Choice::Green => msg::theme_green,
        Choice::Emerald => msg::theme_emerald,
        Choice::Teal => msg::theme_teal,
        Choice::Cyan => msg::theme_cyan,
        Choice::Sky => msg::theme_sky,
        Choice::Blue => msg::theme_blue,
        Choice::Indigo => msg::theme_indigo,
        Choice::Violet => msg::theme_violet,
        Choice::Purple => msg::theme_purple,
        Choice::Magenta => msg::theme_magenta,
        Choice::Pink => msg::theme_pink,
    };
    m.text()
}

impl ColourPicker {
    fn build(&self) {
        let imp = self.imp();
        let title =
            gtk::Label::builder().label(msg::settings_colour.text()).xalign(0.0).hexpand(true).wrap(true).build();
        // System's is long, and with big text on a narrow window there isn't room for both on one line.
        let chosen = gtk::Label::builder()
            .css_classes(["dimmed"])
            .xalign(1.0)
            .justify(gtk::Justification::Right)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .build();
        let heading = gtk::Box::builder().spacing(12).build();
        heading.append(&title);
        heading.append(&chosen);
        self.append(&heading);

        let swatches = adw::WrapBox::builder().child_spacing(6).line_spacing(6).build();
        swatches.set_accessible_role(gtk::AccessibleRole::RadioGroup);
        swatches.update_property(&[gtk::accessible::Property::Label(msg::settings_colour.text())]);
        let mut first: Option<gtk::CheckButton> = None;
        let mut buttons = Vec::new();
        for choice in Choice::ALL {
            let button = gtk::CheckButton::builder()
                .tooltip_text(name(choice))
                .css_classes(["colour-swatch", choice.key()])
                .build();
            button.update_property(&[gtk::accessible::Property::Label(name(choice))]);
            button.set_group(first.as_ref());
            first.get_or_insert_with(|| button.clone());
            let weak = self.downgrade();
            button.connect_active_notify(move |b| {
                let Some(picker) = weak.upgrade() else { return };
                if b.is_active() && !picker.imp().showing.get() {
                    Theme::get().set_key(choice.key());
                    picker.emit_by_name::<()>("chosen", &[]);
                }
            });
            swatches.append(&button);
            buttons.push((choice, button));
        }
        self.append(&swatches);

        let paint = gtk::CssProvider::new();
        gtk::style_context_add_provider_for_display(
            &self.display(),
            &paint,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
        );
        // Set once each, here.
        let _ = (imp.name.set(chosen), imp.buttons.set(buttons), imp.paint.set(paint));
        Theme::get().connect_changed(self, Self::show);
        self.show();
    }

    /// Makes it agree with the theme.
    fn show(&self) {
        let imp = self.imp();
        let (Some(label), Some(buttons), Some(paint)) = (imp.name.get(), imp.buttons.get(), imp.paint.get()) else {
            return;
        };
        let theme = Theme::get();
        let chosen = theme.choice();
        label.set_label(name(chosen));
        imp.showing.set(true);
        for (choice, button) in buttons {
            button.set_active(*choice == chosen);
            button.set_visible(*choice != Choice::System || Theme::accent().is_some());
        }
        imp.showing.set(false);

        let mode = Theme::mode();
        let css: String = Choice::ALL
            .iter()
            .map(|c| {
                let s = theme.of(c.key()).scheme;
                let hex = |a: seidr_core::palette::Argb| format!("#{:06x}", a.0 & 0xFF_FFFF);
                let (fill, ink) = match (c, mode) {
                    (Choice::Neutral, Mode { dark: true, .. }) => ("#2c2c2c".to_owned(), "#ffffff".to_owned()),
                    (Choice::Neutral, _) => ("#e6e6e6".to_owned(), "#000000".to_owned()),
                    _ => (hex(s.primary), hex(s.on_primary)),
                };
                format!(
                    ".colour-swatch.{0} > radio {{ background: {fill}; color: {ink}; -gtk-icon-source: none; }}\n\
                     .colour-swatch.{0} > radio:checked {{ -gtk-icon-source: -gtk-icontheme('object-select-symbolic'); }}\n",
                    c.key()
                )
            })
            .collect();
        paint.load_from_string(&(css + ".colour-swatch.system > radio:not(:checked) { -gtk-icon-source: -gtk-icontheme('starred-symbolic'); }\n"));
    }

    pub fn connect_chosen(&self, f: impl Fn(&str) + 'static) {
        self.connect_local("chosen", false, move |_| {
            f(&Theme::get().key());
            None
        });
    }
}
