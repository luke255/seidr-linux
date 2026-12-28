//! The icon in the desktop's menu bar or system tray, and its menu: the song with its cover and how far it's got, play, skip
//! and love (StatusNotifierItem, with a `com.canonical.dbusmenu`: rows of text with a small picture each, and nothing else). GNOME shows it with an extension, most other desktops by themselves. Without anything that
//! would, nobody asks for it, and nothing else is different. Its buttons are the media controls' (`mpris`), locks and all.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk_pixbuf::Pixbuf, gio, glib};
use seidr_core::format::duration;
use seidr_engine::Engine;
use seidr_engine::db::Store;
use seidr_i18n::tr;

use super::{current, mpris::Controls};
use crate::{backend, browse::songs, config, together};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const ITEM: &str = "org.kde.StatusNotifierItem";
const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";
const MENU_PATH: &str = "/StatusNotifierItem/Menu";
/// On unless it's been switched off, for this computer.
const KEY: &str = "tray_icon";
const XML: &str = r#"<node><interface name="org.kde.StatusNotifierItem">
<property name="Category" type="s" access="read"/><property name="Id" type="s" access="read"/>
<property name="Title" type="s" access="read"/><property name="Status" type="s" access="read"/>
<property name="WindowId" type="i" access="read"/><property name="IconName" type="s" access="read"/>
<property name="IconThemePath" type="s" access="read"/><property name="ToolTip" type="(sa(iiay)ss)" access="read"/>
<property name="ItemIsMenu" type="b" access="read"/><property name="Menu" type="o" access="read"/>
<method name="Activate"><arg name="x" type="i" direction="in"/><arg name="y" type="i" direction="in"/></method>
<method name="SecondaryActivate"><arg name="x" type="i" direction="in"/><arg name="y" type="i" direction="in"/></method>
<method name="ContextMenu"><arg name="x" type="i" direction="in"/><arg name="y" type="i" direction="in"/></method>
<method name="Scroll"><arg name="delta" type="i" direction="in"/><arg name="orientation" type="s" direction="in"/></method>
<method name="ProvideXdgActivationToken"><arg name="token" type="s" direction="in"/></method>
<signal name="NewTitle"/><signal name="NewToolTip"/>
</interface><interface name="com.canonical.dbusmenu">
<property name="Version" type="u" access="read"/><property name="TextDirection" type="s" access="read"/>
<property name="Status" type="s" access="read"/><property name="IconThemePath" type="as" access="read"/>
<method name="GetLayout"><arg name="parentId" type="i" direction="in"/><arg name="recursionDepth" type="i" direction="in"/>
<arg name="propertyNames" type="as" direction="in"/><arg name="revision" type="u" direction="out"/>
<arg name="layout" type="(ia{sv}av)" direction="out"/></method>
<method name="GetGroupProperties"><arg name="ids" type="ai" direction="in"/><arg name="propertyNames" type="as" direction="in"/>
<arg name="properties" type="a(ia{sv})" direction="out"/></method>
<method name="GetProperty"><arg name="id" type="i" direction="in"/><arg name="name" type="s" direction="in"/>
<arg name="value" type="v" direction="out"/></method>
<method name="Event"><arg name="id" type="i" direction="in"/><arg name="eventId" type="s" direction="in"/>
<arg name="data" type="v" direction="in"/><arg name="timestamp" type="u" direction="in"/></method>
<method name="EventGroup"><arg name="events" type="a(isvu)" direction="in"/><arg name="idErrors" type="ai" direction="out"/></method>
<method name="AboutToShow"><arg name="id" type="i" direction="in"/><arg name="needUpdate" type="b" direction="out"/></method>
<method name="AboutToShowGroup"><arg name="ids" type="ai" direction="in"/><arg name="updatesNeeded" type="ai" direction="out"/>
<arg name="idErrors" type="ai" direction="out"/></method>
<signal name="ItemsPropertiesUpdated"><arg type="a(ia{sv})"/><arg type="a(ias)"/></signal>
<signal name="LayoutUpdated"><arg type="u"/><arg type="i"/></signal>
</interface></node>"#;

thread_local! {
    static TRAY: RefCell<Option<Rc<Tray>>> = const { RefCell::new(None) };
}

/// A line of the menu.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Line {
    /// Says something, and can't be pressed.
    Says(String, Picture),
    /// What it's called, its picture, what it presses, and whether it can be now.
    Does(&'static str, Picture, Press, bool),
    Rule,
}

type Png = Rc<Vec<u8>>;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Picture {
    None,
    /// One of the desktop's own icons.
    Icon(&'static str),
    Png(Png),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Press {
    /// One of the media controls'.
    Control(&'static str),
    Love,
    Open,
}

/// What's playing, as far as it may be shown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Now {
    title: String,
    artist: String,
    playing: bool,
    /// False for a kid in somebody's queue, who only adds to it.
    drives: bool,
    next: bool,
    /// None if they can't.
    loved: Option<bool>,
    cover: Option<Png>,
}

/// How many steps the line showing how far a song's got has.
const STEPS: usize = 14;
/// The lines' ids. `lines` says why they never change.
const PROGRESS: i32 = 3;
/// How big a picture is sent. Desktops show it a third of this, or this on a screen with many pixels.
const COVER: i32 = 64;

/// "1:07 ━━━━●────── 3:18".
fn progress(at: f64, length: f64) -> String {
    let done = if length > 0.0 { (at / length).clamp(0.0, 1.0) } else { 0.0 };
    let before = (done * (STEPS - 1) as f64).round() as usize;
    let time = |secs: f64| duration(secs as i64);
    // The times are left to right in every language, and so is the line between them.
    let line = format!("{}●{}", "━".repeat(before), "─".repeat(STEPS - 1 - before));
    format!("\u{2066}{}  {line}  {}\u{2069}", time(at.min(length)), time(length))
}

/// Where the song's got to and its length, if it's known.
fn spot(engine: &Engine) -> Option<String> {
    let length = engine.queue.shown().length.filter(|l| *l > 0.0)?;
    Some(progress(engine.queue.spot()?.at, length))
}

/// Each has an id that's always the same thing's: GNOME's extension keeps an item for as long as its id's there, and one
/// that was a rule stays one.
fn lines(now: Option<&Now>, spot: Option<String>) -> Vec<(i32, Line)> {
    let mut all = vec![];
    if let Some(n) = now {
        let cover = n.cover.clone().map_or(Picture::Icon("audio-x-generic-symbolic"), Picture::Png);
        all.push((1, Line::Says(n.title.clone(), cover)));
        if !n.artist.is_empty() {
            all.push((2, Line::Says(n.artist.clone(), Picture::None)));
        }
        all.extend(spot.map(|spot| (PROGRESS, Line::Says(spot, Picture::None))));
        let (play, icon) = if n.playing {
            (tr!(player_pause), Picture::Icon("media-playback-pause-symbolic"))
        } else {
            (tr!(player_play), Picture::Icon("media-playback-start-symbolic"))
        };
        let next = n.drives && n.next;
        all.extend([
            (4, Line::Rule),
            (5, Line::Does(play, icon, Press::Control("PlayPause"), n.drives)),
            (
                6,
                Line::Does(
                    tr!(player_next),
                    Picture::Icon("media-skip-forward-symbolic"),
                    Press::Control("Next"),
                    next,
                ),
            ),
            (
                7,
                Line::Does(
                    tr!(player_previous),
                    Picture::Icon("media-skip-backward-symbolic"),
                    Press::Control("Previous"),
                    n.drives,
                ),
            ),
        ]);
        if let Some(loved) = n.loved {
            let name = if loved { tr!(menu_unlove) } else { tr!(menu_love) };
            all.push((8, Line::Does(name, heart(loved), Press::Love, true)));
        }
    } else {
        let nothing = tr!(player_nothing_playing).to_owned();
        all.push((9, Line::Says(nothing, Picture::Icon("audio-x-generic-symbolic"))));
    }
    all.extend([
        (10, Line::Rule),
        (11, Line::Does(tr!(tray_open), Picture::Icon("focus-windows-symbolic"), Press::Open, true)),
        (12, Line::Does(tr!(shortcuts_quit), Picture::Icon("application-exit-symbolic"), Press::Control("Quit"), true)),
    ]);
    all
}

/// Our own, as desktops' are in all sorts of colours: red once it's loved, and before that an outline in a grey that shows on
/// a light menu and a dark one.
fn heart(loved: bool) -> Picture {
    thread_local! {
        static HEARTS: [Picture; 2] = [("heart-outline", "#8c8c8c"), ("heart", "#e5484d")].map(|(name, colour)| {
            let path = format!("{}/icons/scalable/actions/seidr-{name}-symbolic.svg", config::RESOURCES);
            let drawn = gio::resources_lookup_data(&path, gio::ResourceLookupFlags::NONE).ok().and_then(|svg| {
                let svg = String::from_utf8_lossy(&svg).replace("#2e3436", colour);
                let svg = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(svg.into_bytes()));
                let small = Pixbuf::from_stream_at_scale(&svg, COVER, COVER, true, gio::Cancellable::NONE).ok()?;
                small.save_to_bufferv("png", &[]).ok()
            });
            drawn.map_or(Picture::None, |png| Picture::Png(Rc::new(png)))
        });
    }
    HEARTS.with(|h| h[usize::from(loved)].clone())
}

/// A name as a menu wants it: an underscore by itself would underline the letter after it.
fn label(name: &str) -> String {
    name.replace('_', "__")
}

impl Picture {
    fn goes_in(&self, all: &glib::VariantDict) {
        match self {
            Picture::None => {}
            Picture::Icon(name) => all.insert("icon-name", *name),
            Picture::Png(png) => {
                all.insert_value("icon-data", &glib::Variant::array_from_fixed_array(png.as_slice()));
            }
        }
    }
}

impl Line {
    fn properties(&self) -> glib::Variant {
        let all = glib::VariantDict::new(None);
        match self {
            Line::Says(text, picture) => {
                all.insert("label", label(text));
                all.insert("enabled", false);
                picture.goes_in(&all);
            }
            Line::Does(name, picture, _, can) => {
                all.insert("label", label(name));
                all.insert("enabled", *can);
                picture.goes_in(&all);
            }
            Line::Rule => all.insert("type", "separator"),
        }
        all.end()
    }
}

fn node(id: i32, properties: glib::Variant, children: Vec<glib::Variant>) -> glib::Variant {
    let children = children.iter().map(glib::Variant::from_variant);
    let children = glib::Variant::array_from_iter_with_type(glib::VariantTy::VARIANT, children);
    glib::Variant::tuple_from_iter([id.to_variant(), properties, children])
}

fn root() -> glib::Variant {
    let all = glib::VariantDict::new(None);
    all.insert("children-display", "submenu");
    all.end()
}

fn layout(lines: &[(i32, Line)], parent: i32, depth: i32) -> glib::Variant {
    if parent != 0 {
        let line = lines.iter().find(|(id, _)| *id == parent);
        return node(parent, line.map_or_else(|| glib::VariantDict::new(None).end(), |(_, l)| l.properties()), vec![]);
    }
    let children = lines.iter().filter(|_| depth != 0).map(|(id, l)| node(*id, l.properties(), vec![])).collect();
    node(0, root(), children)
}

/// Those with these ids, or all of them for none.
fn properties(lines: &[(i32, Line)], ids: &[i32]) -> glib::Variant {
    let all = std::iter::once((0, root())).chain(lines.iter().map(|(id, l)| (*id, l.properties())));
    let wanted = all.filter(|(id, _)| ids.is_empty() || ids.contains(id));
    let wanted = wanted.map(|(id, of)| glib::Variant::tuple_from_iter([id.to_variant(), of]));
    let kind = glib::VariantTy::new("(ia{sv})").expect("a type");
    glib::Variant::tuple_from_iter([glib::Variant::array_from_iter_with_type(kind, wanted)])
}

struct Tray {
    app: glib::WeakRef<adw::Application>,
    bus: gio::DBusConnection,
    controls: Weak<Controls>,
    now: RefCell<Option<Now>>,
    /// The cover's file, and it made small.
    cover: RefCell<(Option<String>, Option<Png>)>,
    /// Counts the seconds while the menu's open.
    ticks: RefCell<Option<glib::SourceId>>,
    lines: RefCell<Vec<(i32, Line)>>,
    revision: Cell<u32>,
    /// What lets a window come to the front, from whoever pressed the icon.
    token: RefCell<Option<String>>,
    registered: RefCell<Vec<gio::RegistrationId>>,
    watching: RefCell<Option<gio::WatcherId>>,
}

impl Drop for Tray {
    fn drop(&mut self) {
        if let Some(ticks) = self.ticks.take() {
            ticks.remove();
        }
        if let Some(watching) = self.watching.take() {
            gio::bus_unwatch_name(watching);
        }
        for id in self.registered.take() {
            let _ = self.bus.unregister_object(id);
        }
    }
}

pub fn wanted(engine: &Engine) -> bool {
    engine.prefs.get(Store::Device, KEY).as_deref() != Some("false")
}

pub(super) fn set_wanted(app: &adw::Application, engine: &Engine, controls: Option<&Rc<Controls>>, on: bool) {
    engine.prefs.set(Store::Device, KEY, (!on).then_some("false"));
    // Taking it away is all there is to it going: whoever shows it sees the name go, so that's a connection of its own.
    stop();
    if let Some(controls) = controls {
        start(app, engine, controls);
    }
}

pub(super) fn start(app: &adw::Application, engine: &Engine, controls: &Rc<Controls>) {
    if !wanted(engine) {
        return;
    }
    let (app, controls) = (app.downgrade(), Rc::downgrade(controls));
    let (turn, loved) = (TURN.get(), engine.library.loved());
    glib::spawn_future_local(async move {
        let bus = match connection().await {
            Ok(bus) => bus,
            Err(e) => return glib::g_warning!("seidr", "no icon in the menu bar: {e}"),
        };
        // Switched off meanwhile, or the app's gone.
        if TURN.get() != turn || app.upgrade().is_none() {
            return;
        }
        let tray = Rc::new(Tray {
            app,
            bus,
            controls,
            now: RefCell::default(),
            cover: RefCell::default(),
            ticks: RefCell::default(),
            lines: RefCell::new(lines(None, None)),
            revision: Cell::new(1),
            token: RefCell::default(),
            registered: RefCell::default(),
            watching: RefCell::default(),
        });
        if let Err(e) = tray.register() {
            return glib::g_warning!("seidr", "no icon in the menu bar: {e}");
        }
        tray.refresh();
        tray.watch();
        let (weak, mut loved) = (Rc::downgrade(&tray), loved);
        glib::spawn_future_local(async move {
            while loved.changed().await.is_ok() {
                let Some(tray) = weak.upgrade() else { return };
                tray.refresh();
            }
        });
        TRAY.replace(Some(tray));
    });
}

thread_local! {
    static TURN: Cell<u32> = const { Cell::new(0) };
}

pub(super) fn stop() {
    TURN.set(TURN.get().wrapping_add(1));
    if let Some(tray) = TRAY.take() {
        // Its name goes with it, which is how the desktop knows to take the icon away.
        tray.bus.close(gio::Cancellable::NONE, |_| {});
    }
}

pub(super) fn refresh() {
    if let Some(tray) = TRAY.with_borrow(Clone::clone) {
        tray.refresh();
    }
}

/// A line to the session bus that nothing else uses.
async fn connection() -> Result<gio::DBusConnection, glib::Error> {
    let address = gio::dbus_address_get_for_bus_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
    let flags = gio::DBusConnectionFlags::AUTHENTICATION_CLIENT | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION;
    let bus = gio::DBusConnection::for_address_future(&address, flags, None).await?;
    bus.set_exit_on_close(false);
    Ok(bus)
}

impl Tray {
    fn register(self: &Rc<Self>) -> Result<(), glib::Error> {
        let xml = gio::DBusNodeInfo::for_xml(XML)?;
        for (path, name) in [(ITEM_PATH, ITEM), (MENU_PATH, MENU)] {
            let interface = xml.lookup_interface(name).expect("it's in there");
            let (call, get) = (Rc::downgrade(self), Rc::downgrade(self));
            let id = self
                .bus
                .register_object(path, &interface)
                .method_call(move |_, _, _, _, method, args, back| {
                    back.return_value(call.upgrade().and_then(|t| t.asked(method, &args)).as_ref());
                })
                .property(move |_, _, _, _, name| {
                    get.upgrade().and_then(|t| t.property(name)).unwrap_or_else(|| "".to_variant())
                })
                .build()?;
            self.registered.borrow_mut().push(id);
        }
        Ok(())
    }

    /// Asks for the icon to be shown, each time there's somebody to ask.
    fn watch(self: &Rc<Self>) {
        let there = |bus: gio::DBusConnection, _: &str, _: &str| {
            glib::spawn_future_local(async move {
                let ours = (ITEM_PATH,).to_variant();
                let (path, none) = ("/StatusNotifierWatcher", gio::DBusCallFlags::NONE);
                let asked = bus.call_future(
                    Some(WATCHER),
                    path,
                    WATCHER,
                    "RegisterStatusNotifierItem",
                    Some(&ours),
                    None,
                    none,
                    5000,
                );
                if let Err(e) = asked.await {
                    glib::g_warning!("seidr", "the desktop won't have the icon: {e}");
                }
            });
        };
        let flags = gio::BusNameWatcherFlags::NONE;
        let id = gio::bus_watch_name_on_connection(&self.bus, WATCHER, flags, there, |_, _| {});
        self.watching.replace(Some(id));
    }

    fn property(&self, name: &str) -> Option<glib::Variant> {
        let now = self.now.borrow();
        let about = now.as_ref().map(|n| [n.title.as_str(), n.artist.as_str()].join("\n").trim().to_owned());
        Some(match name {
            "Category" => "ApplicationStatus".to_variant(),
            "Id" => config::APP_ID.to_variant(),
            "Title" => config::NAME.to_variant(),
            "Status" => if self.registered.borrow().is_empty() { "Passive" } else { "Active" }.to_variant(),
            "WindowId" => 0i32.to_variant(),
            "IconName" => format!("{}-symbolic", config::APP_ID).to_variant(),
            "ToolTip" => {
                let pictures = glib::Variant::parse(glib::VariantTy::new("a(iiay)").ok(), "[]").ok()?;
                let (title, text) = (config::NAME.to_variant(), about.unwrap_or_default().to_variant());
                glib::Variant::tuple_from_iter(["".to_variant(), pictures, title, text])
            }
            "ItemIsMenu" => false.to_variant(),
            "Menu" => glib::variant::ObjectPath::try_from(MENU_PATH.to_owned()).ok()?.to_variant(),
            "Version" => 3u32.to_variant(),
            "TextDirection" => {
                let rtl = gtk::Widget::default_direction() == gtk::TextDirection::Rtl;
                if rtl { "rtl" } else { "ltr" }.to_variant()
            }
            _ => return None,
        })
    }

    fn asked(self: &Rc<Self>, method: &str, args: &glib::Variant) -> Option<glib::Variant> {
        let lines = self.lines.borrow().clone();
        let first = || args.child_value(0).get::<i32>();
        match method {
            "Activate" => self.press(Press::Open),
            "SecondaryActivate" => self.press(Press::Control("PlayPause")),
            "ProvideXdgActivationToken" => _ = self.token.replace(args.child_value(0).get()),
            "GetLayout" => {
                let depth = args.child_value(1).get::<i32>().unwrap_or(-1);
                let shown = layout(&lines, first()?, depth);
                return Some(glib::Variant::tuple_from_iter([self.revision.get().to_variant(), shown]));
            }
            "GetGroupProperties" => {
                return Some(properties(&lines, &args.child_value(0).get::<Vec<i32>>().unwrap_or_default()));
            }
            "GetProperty" => {
                let (id, name) = (first()?, args.child_value(1).get::<String>()?);
                let of = lines.iter().find(|(n, _)| *n == id).map(|(_, l)| l.properties());
                let value = of.and_then(|of| glib::VariantDict::new(Some(&of)).lookup_value(&name, None));
                return Some((value.unwrap_or_else(|| "".to_variant()),).to_variant());
            }
            "Event" => self.pressed(&lines, first()?, args.child_value(1).str()?),
            "EventGroup" => {
                for event in args.child_value(0).iter() {
                    if let (Some(id), Some(what)) = (event.child_value(0).get(), event.child_value(1).str()) {
                        self.pressed(&lines, id, what);
                    }
                }
                return Some((Vec::<i32>::new(),).to_variant());
            }
            "AboutToShow" => {
                self.tell_time();
                return Some((false,).to_variant());
            }
            "AboutToShowGroup" => return Some((Vec::<i32>::new(), Vec::<i32>::new()).to_variant()),
            _ => {}
        }
        None
    }

    fn pressed(self: &Rc<Self>, lines: &[(i32, Line)], id: i32, event: &str) {
        match event {
            "opened" if id == 0 => self.opened(),
            "closed" if id == 0 => self.closed(),
            _ => {}
        }
        let line = lines.iter().find(|(n, _)| *n == id).map(|(_, l)| l);
        if let ("clicked", Some(Line::Does(_, _, press, true))) = (event, line) {
            self.press(*press);
        }
    }

    fn press(&self, what: Press) {
        // It answers whoever asked before anything goes.
        let (app, controls, token) = (self.app.clone(), self.controls.clone(), self.token.take());
        glib::idle_add_local_once(move || match what {
            Press::Control(name) => {
                if let Some(controls) = controls.upgrade() {
                    controls.press(name, &().to_variant());
                }
            }
            Press::Love => love(&app),
            Press::Open => {
                let Some(app) = app.upgrade() else { return };
                if let (Some(window), Some(token)) = (app.active_window(), token) {
                    window.set_startup_id(&token);
                }
                app.activate();
            }
        });
    }

    fn opened(self: &Rc<Self>) {
        self.closed();
        self.tell_time();
        let weak = Rc::downgrade(self);
        let ticks = glib::timeout_add_local(Duration::from_secs(1), move || {
            let Some(tray) = weak.upgrade() else { return glib::ControlFlow::Break };
            tray.tell_time();
            glib::ControlFlow::Continue
        });
        self.ticks.replace(Some(ticks));
    }

    fn closed(&self) {
        if let Some(ticks) = self.ticks.take() {
            ticks.remove();
        }
    }

    /// How far the song's got: only that line, so nothing else is drawn again.
    fn tell_time(&self) {
        let spot = self.now.borrow().as_ref().and_then(|_| spot(&*backend::engine().ok()?));
        let Some(spot) = spot else { return };
        let line = Line::Says(spot, Picture::None);
        let mut lines = self.lines.borrow_mut();
        let Some(old) = lines.iter_mut().find(|(id, old)| *id == PROGRESS && *old != line) else { return };
        old.1 = line.clone();
        let new = glib::VariantDict::new(None);
        if let Line::Says(text, _) = &line {
            new.insert("label", label(text));
        }
        let new = glib::Variant::tuple_from_iter([PROGRESS.to_variant(), new.end()]);
        let kind = glib::VariantTy::new("(ias)").expect("a type");
        let none = glib::Variant::array_from_iter_with_type(kind, std::iter::empty::<glib::Variant>());
        let says =
            glib::Variant::tuple_from_iter([glib::Variant::array_from_iter::<(i32, glib::VariantDict)>([new]), none]);
        self.emit(MENU_PATH, MENU, "ItemsPropertiesUpdated", Some(&says));
    }

    /// The song's cover, small, once the media controls have its file.
    fn small_cover(&self) -> Option<Png> {
        let file = self.controls.upgrade()?.cover_file();
        if self.cover.borrow().0 != file {
            let path = file.as_deref().and_then(|f| gio::File::for_uri(f).path());
            let small = path.and_then(|p| Pixbuf::from_file_at_scale(p, COVER, COVER, true).ok());
            let png = small.and_then(|p| p.save_to_bufferv("png", &[]).ok()).map(Rc::new);
            self.cover.replace((file, png));
        }
        self.cover.borrow().1.clone()
    }

    fn refresh(&self) {
        let (Ok(engine), Some(app)) = (backend::engine(), self.app.upgrade()) else { return };
        let now = current(&app, &engine).map(|song| {
            let shown = engine.queue.shown();
            Now {
                title: song.title.clone(),
                artist: song.artist.clone(),
                playing: shown.playing,
                drives: !together::only_adds(),
                next: shown.queue.has_next(),
                loved: can_love(&engine).then(|| songs::is_loved(&song.song_id)),
                cover: self.small_cover(),
            }
        });
        if *self.now.borrow() == now {
            return;
        }
        self.lines.replace(lines(now.as_ref(), spot(&engine)));
        self.now.replace(now);
        self.revision.set(self.revision.get().wrapping_add(1));
        self.emit(MENU_PATH, MENU, "LayoutUpdated", Some(&(self.revision.get(), 0i32).to_variant()));
        self.emit(ITEM_PATH, ITEM, "NewToolTip", None);
    }

    fn emit(&self, path: &str, interface: &str, signal: &str, says: Option<&glib::Variant>) {
        if let Err(e) = self.bus.emit_signal(None, path, interface, signal, says) {
            glib::g_warning!("seidr", "the menu bar wasn't told: {e}");
        }
    }
}

/// The guest account keeps nothing, and somebody whose music is only here for now isn't signed in.
fn can_love(engine: &Engine) -> bool {
    engine.in_use().borrow().now().is_some_and(|w| w.id().is_some() && !w.login.guest)
}

fn love(app: &glib::WeakRef<adw::Application>) {
    let (Ok(engine), Some(app)) = (backend::engine(), app.upgrade()) else { return };
    // Nor past a lock: the menu may be older than it.
    let Some(song) = current(&app, &engine).filter(|_| can_love(&engine)) else { return };
    let (library, id, on) = (engine.library.clone(), song.song_id.clone(), !songs::is_loved(&song.song_id));
    engine.spawn(async move { library.set_loved(&id, on).await }).detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(drives: bool, next: bool) -> Now {
        Now { title: "A_B".into(), artist: "Åsa".into(), playing: true, drives, next, loved: None, cover: None }
    }

    #[test]
    fn the_menu_is_what_desktops_expect() {
        let all = lines(Some(&song(true, false)), Some(progress(67.0, 198.0)));
        let shown = layout(&all, 0, -1);
        assert_eq!(shown.type_().as_str(), "(ia{sv}av)");
        assert_eq!(shown.child_value(2).n_children(), all.len());
        assert_eq!(layout(&all, 0, 0).child_value(2).n_children(), 0);
        assert_eq!(layout(&all, 99, -1).type_().as_str(), "(ia{sv}av)");
        assert_eq!(properties(&all, &[]).type_().as_str(), "(a(ia{sv}))");
        assert_eq!(properties(&all, &[1, 99]).child_value(0).n_children(), 1);
        assert_eq!(properties(&[], &[5]).type_().as_str(), "(a(ia{sv}))");
        let title = glib::VariantDict::new(Some(&all[0].1.properties()));
        assert_eq!(title.lookup::<String>("label").unwrap().as_deref(), Some("A__B"));
    }

    #[test]
    fn what_can_be_pressed() {
        let can = |now: Option<&Now>| -> Vec<Press> {
            let does = |(_, l)| if let Line::Does(_, _, p, true) = l { Some(p) } else { None };
            lines(now, None).into_iter().filter_map(does).collect()
        };
        let [play, next, back, quit] = ["PlayPause", "Next", "Previous", "Quit"].map(Press::Control);
        assert_eq!(can(None), [Press::Open, quit]);
        assert_eq!(can(Some(&song(true, true))), [play, next, back, Press::Open, quit]);
        assert_eq!(can(Some(&song(true, false))), [play, back, Press::Open, quit]);
        assert_eq!(can(Some(&song(false, true))), [Press::Open, quit]);
        let hers = Now { loved: Some(false), ..song(false, true) };
        assert_eq!(can(Some(&hers)), [Press::Love, Press::Open, quit]);
    }

    #[test]
    fn how_far_it_has_got() {
        let line = |at, length| progress(at, length).matches('━').count();
        assert_eq!((line(0.0, 200.0), line(100.0, 200.0), line(200.0, 200.0)), (0, 7, STEPS - 1));
        assert_eq!((line(300.0, 200.0), line(5.0, 0.0)), (STEPS - 1, 0));
        assert!(progress(67.0, 198.0).contains("1:07") && progress(67.0, 198.0).contains("3:18"));
    }
}
