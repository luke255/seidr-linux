//! What the desktop's media controls, media keys and headset buttons see and press (MPRIS). They go through the queue, as
//! the window's own buttons do, so whatever plays it is what they drive.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::load::Change;
use seidr_core::queue::{Entry, Queue};
use seidr_engine::sound::{News, Repeat};
use seidr_engine::{Engine, broadcast};

use super::current;
use crate::{backend, config, together};

const PATH: &str = "/org/mpris/MediaPlayer2";
const ROOT: &str = "org.mpris.MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const XML: &str = r#"<node><interface name="org.mpris.MediaPlayer2">
<method name="Raise"/><method name="Quit"/>
<property name="CanQuit" type="b" access="read"/><property name="CanRaise" type="b" access="read"/>
<property name="HasTrackList" type="b" access="read"/><property name="Identity" type="s" access="read"/>
<property name="DesktopEntry" type="s" access="read"/><property name="SupportedUriSchemes" type="as" access="read"/>
<property name="SupportedMimeTypes" type="as" access="read"/>
</interface><interface name="org.mpris.MediaPlayer2.Player">
<method name="Next"/><method name="Previous"/><method name="Pause"/><method name="PlayPause"/><method name="Stop"/>
<method name="Play"/><method name="Seek"><arg name="Offset" type="x" direction="in"/></method>
<method name="SetPosition"><arg name="TrackId" type="o" direction="in"/><arg name="Position" type="x" direction="in"/></method>
<method name="OpenUri"><arg name="Uri" type="s" direction="in"/></method>
<signal name="Seeked"><arg name="Position" type="x"/></signal>
<property name="PlaybackStatus" type="s" access="read"/><property name="LoopStatus" type="s" access="readwrite"/>
<property name="Rate" type="d" access="readwrite"/><property name="Shuffle" type="b" access="readwrite"/>
<property name="Metadata" type="a{sv}" access="read"/><property name="Volume" type="d" access="readwrite"/>
<property name="Position" type="x" access="read"><annotation name="org.freedesktop.DBus.Property.EmitsChangedSignal" value="false"/></property>
<property name="MinimumRate" type="d" access="read"/><property name="MaximumRate" type="d" access="read"/>
<property name="CanGoNext" type="b" access="read"/><property name="CanGoPrevious" type="b" access="read"/>
<property name="CanPlay" type="b" access="read"/><property name="CanPause" type="b" access="read"/>
<property name="CanSeek" type="b" access="read"/><property name="CanControl" type="b" access="read"/>
</interface></node>"#;

type Told = BTreeMap<&'static str, glib::Variant>;

pub struct Controls {
    app: glib::WeakRef<adw::Application>,
    bus: gio::DBusConnection,
    /// What was last said, to say only what's changed.
    told: RefCell<Told>,
    /// The cover's id, and its file once there is one.
    cover: RefCell<(Option<String>, Option<String>)>,
    fetching: Cell<u32>,
    registered: RefCell<Vec<gio::RegistrationId>>,
    name: RefCell<Option<gio::OwnerId>>,
}

impl Drop for Controls {
    fn drop(&mut self) {
        for id in self.registered.take() {
            let _ = self.bus.unregister_object(id);
        }
        if let Some(name) = self.name.take() {
            gio::bus_unown_name(name);
        }
    }
}

fn micros(secs: f64) -> i64 {
    (secs * 1e6) as i64
}

/// A song's place in the queue, as an object's path may be written.
fn track(e: &Entry) -> String {
    format!("{}/track/{}", config::RESOURCES.trim_end_matches('/'), seidr_core::server::hex(&e.key))
}

fn metadata(e: &Entry, length: Option<f64>, cover: Option<&str>) -> glib::Variant {
    let all = glib::VariantDict::new(None);
    let id = glib::variant::ObjectPath::try_from(track(e)).expect("letters and digits");
    all.insert("mpris:trackid", id);
    if let Some(length) = length {
        all.insert("mpris:length", micros(length));
    }
    if let Some(cover) = cover {
        all.insert("mpris:artUrl", cover);
    }
    all.insert("xesam:title", &e.title);
    all.insert("xesam:artist", vec![&e.artist]);
    all.insert("xesam:album", &e.album);
    all.end()
}

fn loops(r: Repeat) -> &'static str {
    match r {
        Repeat::Off => "None",
        Repeat::One => "Track",
        Repeat::All => "Playlist",
    }
}

pub fn start(app: &adw::Application, engine: &Rc<Engine>) -> Option<Rc<Controls>> {
    let bus = app.dbus_connection()?;
    let controls = Rc::new(Controls {
        app: app.downgrade(),
        bus: bus.clone(),
        told: RefCell::default(),
        cover: RefCell::default(),
        fetching: Cell::default(),
        registered: RefCell::default(),
        name: RefCell::default(),
    });
    if let Err(e) = controls.register() {
        glib::g_warning!("seidr", "no media controls: {e}");
        return None;
    }
    controls.told.replace(controls.all());
    let name = format!("{ROOT}.{}", config::APP_ID);
    let owned = gio::bus_own_name_on_connection(&bus, &name, gio::BusNameOwnerFlags::NONE, |_, _| {}, |_, _| {});
    controls.name.replace(Some(owned));

    // The queue is followed for all of `outside`. Who it is, and what a kid may see, changes what may be shown.
    let mut accounts = engine.accounts.watch();
    let weak = Rc::downgrade(&controls);
    glib::spawn_future_local(async move {
        while accounts.changed().await.is_ok() {
            let Some(controls) = weak.upgrade() else { return };
            controls.refresh();
        }
    });
    let mut changes = engine.bus.changes();
    let weak = Rc::downgrade(&controls);
    glib::spawn_future_local(async move {
        while let Some(change) = changes.next().await {
            let Some(controls) = weak.upgrade() else { return };
            if change == Change::Kids {
                controls.cover.take();
                controls.refresh();
            }
        }
    });
    let mut news = engine.queue.news();
    let weak = Rc::downgrade(&controls);
    glib::spawn_future_local(async move {
        let mut last = None;
        // One that falls behind misses a jump, and hears of the next.
        while let Some(news) = next(&mut news).await {
            let Some(controls) = weak.upgrade() else { return };
            match news {
                News::Seeked { at, .. } => controls.jumped(at),
                News::Started { key, .. } => {
                    // Round again, for repeat one.
                    if last.as_ref() == Some(&key) {
                        controls.jumped(controls.position());
                    }
                    last = Some(key);
                }
                _ => {}
            }
        }
    });
    Some(controls)
}

impl Controls {
    fn register(self: &Rc<Self>) -> Result<(), glib::Error> {
        let node = gio::DBusNodeInfo::for_xml(XML)?;
        for name in [ROOT, PLAYER] {
            let interface = node.lookup_interface(name).expect("it's in there");
            let (call, get, set) = (Rc::downgrade(self), Rc::downgrade(self), Rc::downgrade(self));
            let id = self
                .bus
                .register_object(PATH, &interface)
                .method_call(move |_, _, _, _, method, args, back| {
                    if let Some(c) = call.upgrade() {
                        c.press(method, &args);
                    }
                    back.return_value(None);
                })
                .property(move |_, _, _, _, name| {
                    get.upgrade().and_then(|c| c.property(name)).unwrap_or_else(|| "".to_variant())
                })
                .set_property(move |_, _, _, _, name, value| set.upgrade().is_some_and(|c| c.set(name, &value)))
                .build()?;
            self.registered.borrow_mut().push(id);
        }
        Ok(())
    }

    fn property(&self, name: &str) -> Option<glib::Variant> {
        Some(match name {
            "CanQuit" | "CanRaise" => true.to_variant(),
            "HasTrackList" => false.to_variant(),
            "Identity" => config::NAME.to_variant(),
            "DesktopEntry" => config::APP_ID.to_variant(),
            "SupportedUriSchemes" | "SupportedMimeTypes" => Vec::<String>::new().to_variant(),
            "Position" => micros(self.position()).to_variant(),
            _ => self.all().remove(name)?,
        })
    }

    /// Everything that's told of as it changes.
    fn all(&self) -> Told {
        let (engine, app) = (backend::engine().ok(), self.app.upgrade());
        let there = engine.zip(app).and_then(|(e, app)| Some((current(&app, &e)?, e.queue.shown(), e)));
        // A kid in somebody's queue only adds to it.
        let drives = there.is_some() && !together::only_adds();
        let queue = there.as_ref().map_or_else(Queue::default, |(_, s, _)| (*s.queue).clone());
        let length = there.as_ref().and_then(|(_, s, _)| s.length);
        let status = match &there {
            Some((_, s, _)) if s.playing => "Playing",
            Some(_) => "Paused",
            None => "Stopped",
        };
        let cover = self.cover.borrow().1.clone();
        let song = there.as_ref().map(|(e, ..)| metadata(e, length, cover.as_deref()));
        let volume = there.as_ref().and_then(|(_, _, e)| e.queue.player().volume()).unwrap_or(1.0);
        BTreeMap::from([
            ("PlaybackStatus", status.to_variant()),
            ("LoopStatus", loops(queue.repeat).to_variant()),
            ("Shuffle", queue.shuffle.to_variant()),
            ("Metadata", song.unwrap_or_else(|| glib::VariantDict::new(None).end())),
            ("Volume", volume.to_variant()),
            ("Rate", 1f64.to_variant()),
            ("MinimumRate", 1f64.to_variant()),
            ("MaximumRate", 1f64.to_variant()),
            ("CanGoNext", (drives && queue.has_next()).to_variant()),
            ("CanGoPrevious", drives.to_variant()),
            ("CanPlay", drives.to_variant()),
            ("CanPause", drives.to_variant()),
            ("CanSeek", (drives && length.is_some()).to_variant()),
            ("CanControl", true.to_variant()),
        ])
    }

    /// Something may have changed: says what has.
    pub fn refresh(self: &Rc<Self>) {
        self.look_for_cover();
        let now = self.all();
        let changed = glib::VariantDict::new(None);
        let mut any = false;
        for (name, value) in now.iter().filter(|(name, value)| self.told.borrow().get(*name) != Some(*value)) {
            changed.insert_value(name, value);
            any = true;
        }
        self.told.replace(now);
        super::tray::refresh();
        if any {
            let says = (PLAYER, changed.end(), Vec::<String>::new());
            let says = glib::Variant::tuple_from_iter([says.0.to_variant(), says.1, says.2.to_variant()]);
            self.emit("org.freedesktop.DBus.Properties", "PropertiesChanged", &says);
        }
    }

    fn emit(&self, interface: &str, signal: &str, says: &glib::Variant) {
        if let Err(e) = self.bus.emit_signal(None, PATH, interface, signal, Some(says)) {
            glib::g_warning!("seidr", "the media controls weren't told: {e}");
        }
    }

    fn jumped(&self, to: f64) {
        self.emit(PLAYER, "Seeked", &(micros(to),).to_variant());
    }

    /// The address of [`Self::look_for_cover`]'s, once it's there.
    pub(super) fn cover_file(&self) -> Option<String> {
        self.cover.borrow().1.clone()
    }

    /// The song's cover as a file, said once it's whole. Never an address on the server: there's a login in those.
    fn look_for_cover(self: &Rc<Self>) {
        let (Ok(engine), Some(app)) = (backend::engine(), self.app.upgrade()) else { return };
        let id = current(&app, &engine).and_then(|e| e.cover_art.clone());
        if self.cover.borrow().0 == id {
            return;
        }
        self.cover.replace((id.clone(), None));
        let turn = self.fetching.get().wrapping_add(1);
        self.fetching.set(turn);
        let (Some(id), Some(who)) = (id, engine.in_use().borrow().now().cloned()) else { return };
        let (files, weak) = (engine.cover_files.clone(), Rc::downgrade(self));
        let file = engine.spawn(async move { files.get(&who, &id).await });
        glib::spawn_future_local(async move {
            let file = file.await;
            if let (Some(c), Some(file)) = (weak.upgrade().filter(|c| c.fetching.get() == turn), file) {
                c.cover.borrow_mut().1 = Some(gio::File::for_path(file).uri().into());
                c.refresh();
            }
        });
    }

    fn position(&self) -> f64 {
        let (Ok(engine), Some(app)) = (backend::engine(), self.app.upgrade()) else { return 0.0 };
        current(&app, &engine).and_then(|_| engine.queue.spot()).map_or(0.0, |s| s.at)
    }

    pub(super) fn press(&self, button: &str, args: &glib::Variant) {
        let (Ok(engine), Some(app)) = (backend::engine(), self.app.upgrade()) else { return };
        match button {
            "Raise" => return app.activate_action("now-playing", None),
            "Quit" => return app.quit(),
            _ => {}
        }
        // What the desktop shows may be out of date, and mustn't get past a lock.
        let Some(song) = current(&app, &engine) else { return };
        let queue = &engine.queue;
        let shown = queue.shown();
        match button {
            "Play" => queue.play(),
            "Pause" | "Stop" => queue.pause(),
            "PlayPause" => queue.play_pause(),
            "Next" => queue.next(),
            "Previous" => queue.previous(),
            "Seek" => {
                let Some(by) = args.child_value(0).get::<i64>() else { return };
                let to = self.position() + by as f64 / 1e6;
                // Past the end is the next song.
                if shown.length.is_some_and(|l| to > l) { queue.next() } else { queue.seek(to.max(0.0)) }
            }
            "SetPosition" => {
                let to = args.child_value(1).get::<i64>().map(|to| to as f64 / 1e6);
                let same = args.child_value(0).str() == Some(&track(&song));
                if let Some(to) = to.filter(|to| same && *to >= 0.0 && shown.length.is_none_or(|l| *to <= l)) {
                    queue.seek(to);
                }
            }
            _ => {}
        }
    }

    fn set(self: &Rc<Self>, name: &str, to: &glib::Variant) -> bool {
        let (Ok(engine), Some(app)) = (backend::engine(), self.app.upgrade()) else { return false };
        if current(&app, &engine).is_none() {
            return false;
        }
        match (name, to.str(), to.get::<bool>(), to.get::<f64>()) {
            ("LoopStatus", Some("None"), ..) => engine.queue.set_repeat(Repeat::Off),
            ("LoopStatus", Some("Track"), ..) => engine.queue.set_repeat(Repeat::One),
            ("LoopStatus", Some("Playlist"), ..) => engine.queue.set_repeat(Repeat::All),
            ("Shuffle", _, Some(on), _) if on != engine.queue.shown().queue.shuffle => engine.queue.set_shuffle(on),
            ("Volume", .., Some(v)) => {
                engine.queue.player().set_volume(v.clamp(0.0, 1.0));
                self.refresh();
            }
            ("Shuffle", _, Some(_), _) | ("Rate", ..) => {}
            _ => return false,
        }
        true
    }
}

/// None once the engine's gone.
async fn next(news: &mut broadcast::Receiver<News>) -> Option<News> {
    loop {
        match news.recv().await {
            Ok(n) => return Some(n),
            Err(broadcast::error::RecvError::Lagged(_)) => {}
            Err(broadcast::error::RecvError::Closed) => return None,
        }
    }
}
