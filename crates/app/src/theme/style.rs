use std::cell::{Cell, OnceCell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib};
use seidr_core::palette::{Argb, Choice, Look, Mode, look_for_key};

use super::css;
use crate::widgets::avatar;

/// What's fixed: how the theme's own widgets are laid out.
const LAYOUT: &str = "
.colour-swatch { padding: 0; border-radius: 9999px; }
.colour-swatch > check, .colour-swatch > radio {
  min-width: 20px; min-height: 20px; margin: 3px; padding: 11px; border: none; border-radius: 9999px; box-shadow: none;
  -gtk-icon-size: 20px; transition: none; }
.colour-swatch > radio:checked { outline: 2px solid var(--window-fg-color); outline-offset: 2px; }
.colour-swatch.neutral > radio { box-shadow: inset 0 0 0 1px var(--outline-color); }
";

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Theme {
        pub key: RefCell<String>,
        pub provider: OnceCell<gtk::CssProvider>,
        pub look: Cell<Option<Look>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Theme {
        const NAME: &'static str = "SeidrTheme";
        type Type = super::Theme;
    }

    impl ObjectImpl for Theme {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: std::sync::OnceLock<Vec<glib::subclass::Signal>> = std::sync::OnceLock::new();
            SIGNALS.get_or_init(|| vec![glib::subclass::Signal::builder("changed").build()])
        }
    }
}

glib::wrapper! {
    /// The app's own colours.
    pub struct Theme(ObjectSubclass<imp::Theme>);
}

thread_local! {
    static THEME: Theme = glib::Object::new();
}

/// Call once, when the app starts: before that everything is plain libadwaita.
pub fn install(display: &gdk::Display) {
    let theme = Theme::get();
    let layout = gtk::CssProvider::new();
    layout.load_from_string(LAYOUT);
    gtk::style_context_add_provider_for_display(display, &layout, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    let provider = theme.imp().provider.get_or_init(gtk::CssProvider::new);
    gtk::style_context_add_provider_for_display(display, provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);

    // Light, dark or neither said: GNOME's setting decides (docs/DECISIONS.md #3).
    let desktop = adw::StyleManager::for_display(display);
    desktop.set_color_scheme(adw::ColorScheme::Default);
    let again = |_: &adw::StyleManager| Theme::get().refresh();
    desktop.connect_dark_notify(again);
    desktop.connect_high_contrast_notify(again);
    desktop.connect_accent_color_rgba_notify(again);
    desktop.connect_system_supports_accent_colors_notify(again);
    theme.refresh();
}

impl Theme {
    pub fn get() -> Self {
        THEME.with(Self::clone)
    }

    /// The stored key, as it was given: an unknown one shows as System but isn't replaced.
    pub fn key(&self) -> String {
        self.imp().key.borrow().clone()
    }

    pub fn set_key(&self, key: &str) {
        if *self.imp().key.borrow() != key {
            self.imp().key.replace(key.to_owned());
            self.refresh();
        }
    }

    pub fn look(&self) -> Look {
        self.imp().look.get().unwrap_or_else(|| self.of(&self.key()))
    }

    /// What another key would look like here and now.
    pub fn of(&self, key: &str) -> Look {
        look_for_key(key, Self::accent(), Self::mode())
    }

    pub fn mode() -> Mode {
        let desktop = adw::StyleManager::default();
        Mode { dark: desktop.is_dark(), high_contrast: desktop.is_high_contrast() }
    }

    /// The desktop's accent colour, if it has one.
    pub fn accent() -> Option<Argb> {
        let desktop = adw::StyleManager::default();
        desktop.is_system_supports_accent_colors().then(|| {
            let c = desktop.accent_color_rgba();
            let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            Argb(u32::from_be_bytes([0xFF, byte(c.red()), byte(c.green()), byte(c.blue())]))
        })
    }

    /// The choice to show as picked: System is Red where the desktop has no accent, though `system` stays stored.
    pub fn choice(&self) -> Choice {
        match Choice::from_key(&self.key()) {
            Choice::System if Self::accent().is_none() => Choice::FALLBACK,
            c => c,
        }
    }

    /// After the theme, light or dark, contrast or the accent changed. Goes when `watcher` does.
    pub fn connect_changed<W: IsA<glib::Object>>(&self, watcher: &W, f: impl Fn(&W) + 'static) {
        let weak = watcher.downgrade();
        let id = self.connect_local("changed", false, move |_| {
            if let Some(w) = weak.upgrade() {
                f(&w);
            }
            None
        });
        let (theme, id) = (self.downgrade(), Cell::new(Some(id)));
        watcher.add_weak_ref_notify_local(move || {
            if let (Some(theme), Some(id)) = (theme.upgrade(), id.take()) {
                theme.disconnect(id);
            }
        });
    }

    fn refresh(&self) {
        let look = self.of(&self.key());
        if self.imp().look.replace(Some(look)) == Some(look) {
            return;
        }
        if let Some(provider) = self.imp().provider.get() {
            provider.load_from_string(&(css::rule(":root", &look) + &avatar::styles(look.mode)));
        }
        self.emit_by_name::<()>("changed", &[]);
    }
}
