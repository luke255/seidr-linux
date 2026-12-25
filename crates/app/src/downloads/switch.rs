//! Download, in the menu of a playlist's or an album's page. It says how far it's got.

use std::{cell::RefCell, rc::Rc};

use gtk::{gio, prelude::*};
use seidr_core::sync::Source;
use seidr_engine::downloads::Line;
use seidr_i18n::tr;

use crate::{
    accounts::picture,
    backend,
    browse::{Held, follow},
    window::Window,
};

pub struct DownloadSwitch {
    /// The page's ⋮.
    pub button: gtk::MenuButton,
    menu: gio::Menu,
    /// "Use as profile picture", if it has a cover of its own.
    picture: gio::Menu,
    action: gio::SimpleAction,
    source: RefCell<Source>,
    said: RefCell<String>,
    held: RefCell<Option<Held>>,
}

impl DownloadSwitch {
    pub fn new(window: &Window, source: Source) -> Option<Rc<Self>> {
        let engine = backend::engine().ok()?;
        let (menu, own, picture) = (gio::Menu::new(), gio::Menu::new(), gio::Menu::new());
        own.append_section(None, &menu);
        own.append_section(None, &picture);
        let action = gio::SimpleAction::new_stateful("switch", None, &false.to_variant());
        let actions = gio::SimpleActionGroup::new();
        actions.add_action(&action);
        let button = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text(tr!(common_more))
            .menu_model(&own)
            .build();
        button.insert_action_group("download", Some(&actions));
        let this = Rc::new(Self {
            button,
            menu,
            picture,
            action,
            source: RefCell::new(source),
            said: RefCell::default(),
            held: RefCell::default(),
        });
        let (weak, window) = (Rc::downgrade(&this), window.downgrade());
        this.action.connect_activate(move |_, _| {
            if let Some((this, window)) = weak.upgrade().zip(window.upgrade()) {
                this.turn(&window);
            }
        });
        let weak = Rc::downgrade(&this);
        this.held.replace(Some(follow(engine.downloads.watch(), move |now| {
            if let Some(this) = weak.upgrade() {
                let id = this.source.borrow().id.clone();
                this.say(now.source(&id));
            }
        })));
        Some(this)
    }

    /// Another name or picture for the same thing.
    pub fn is_now(&self, source: Source) {
        self.source.replace(source);
    }

    /// The cover that can be somebody's own picture too.
    pub fn has_cover(&self, window: &Window, cover: Option<&str>) {
        self.picture.remove_all();
        if let Some(entry) = picture::entry(window, cover) {
            self.picture.append_item(&entry);
        }
    }

    fn say(&self, line: Option<&Line>) {
        self.action.set_state(&line.is_some().to_variant());
        let label = match line {
            None => tr!(common_download).to_owned(),
            Some(l) if l.songs == 0 => tr!(common_waiting_to_download).to_owned(),
            Some(l) if l.done < l.songs => tr!(common_downloading_progress, done = l.done, total = l.songs),
            Some(_) => tr!(common_downloaded).to_owned(),
        };
        if *self.said.borrow() != label {
            self.menu.remove_all();
            self.menu.append(Some(&label), Some("download.switch"));
            self.said.replace(label);
        }
    }

    fn turn(&self, window: &Window) {
        let Ok(engine) = backend::engine() else { return };
        let source = self.source.borrow().clone();
        let on = engine.downloads.shown().source(&source.id).is_none();
        if !engine.downloads.switch(&source, on) {
            return;
        }
        if !on {
            window.toasts().say(&tr!(common_downloads_removed, name = source.name));
        } else if !engine.status.online() {
            window.toasts().say(tr!(common_download_when_reachable));
        }
    }
}
