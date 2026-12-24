use std::cell::{Cell, RefCell};

use gtk::glib;
use gtk::prelude::*;
use seidr_core::palette::{FADE_STEPS, Look};

use super::css;

/// Colours for some widgets and all that's in them, or a way from one set of colours to another.
///
/// Every step on the way is loaded in one go, as a class each, so moving along it only changes a class: GTK then restyles
/// what's in the widgets. Changing a stylesheet instead would restyle every window, each time.
pub struct Tint {
    provider: gtk::CssProvider,
    /// The class of a step is this and its number.
    name: String,
    looks: Vec<Look>,
    at: Cell<Option<usize>>,
    on: RefCell<Vec<glib::WeakRef<gtk::Widget>>>,
}

impl Tint {
    pub fn new(look: &Look) -> Self {
        Self::load(vec![*look])
    }

    pub fn between(from: &Look, to: &Look) -> Self {
        Self::load((0..=FADE_STEPS).map(|i| from.lerp(to, i as f32 / FADE_STEPS as f32)).collect())
    }

    fn load(looks: Vec<Look>) -> Self {
        thread_local!(static COUNT: Cell<u64> = const { Cell::new(0) });
        let name = format!("seidr-tint-{}-", COUNT.replace(COUNT.get() + 1));
        let provider = gtk::CssProvider::new();
        provider.load_from_string(
            &looks.iter().enumerate().map(|(i, l)| css::rule(&format!(".{name}{i}"), l)).collect::<String>(),
        );
        if let Some(display) = gtk::gdk::Display::default() {
            // Over the app's own theme.
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
            );
        }
        Self { provider, name, looks, at: Cell::new(None), on: RefCell::default() }
    }

    /// Colours `widget` too, from now until this is dropped.
    pub fn add(&self, widget: &impl IsA<gtk::Widget>) {
        if let Some(i) = self.at.get() {
            widget.add_css_class(&self.class(i));
        }
        self.on.borrow_mut().push(widget.upcast_ref().downgrade());
    }

    pub fn remove(&self, widget: &impl IsA<gtk::Widget>) {
        if let Some(i) = self.at.get() {
            widget.remove_css_class(&self.class(i));
        }
        self.on.borrow_mut().retain(|w| w.upgrade().is_some_and(|w| w != *widget.upcast_ref()));
    }

    /// `t` of the way from the first colours to the last, to the nearest step below. None: no colours of its own.
    pub fn set(&self, t: Option<f32>) {
        let last = self.looks.len() - 1;
        let step = t.map(|t| if t >= 1.0 { last } else { (t.max(0.0) * last as f32) as usize });
        let old = self.at.replace(step);
        if old == step {
            return;
        }
        for w in self.on.borrow().iter().filter_map(glib::WeakRef::upgrade) {
            if let Some(i) = old {
                w.remove_css_class(&self.class(i));
            }
            if let Some(i) = step {
                w.add_css_class(&self.class(i));
            }
        }
    }

    /// The colours showing now.
    pub fn look(&self) -> Option<Look> {
        self.at.get().map(|i| self.looks[i])
    }

    fn class(&self, step: usize) -> String {
        format!("{}{step}", self.name)
    }
}

impl Drop for Tint {
    fn drop(&mut self) {
        self.set(None);
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_remove_provider_for_display(&display, &self.provider);
        }
    }
}
