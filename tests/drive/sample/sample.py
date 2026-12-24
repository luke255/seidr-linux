#!/usr/bin/python3
"""A small GTK4/libadwaita app with one of everything tests/drive has to press. It says what happened in "Last: …"."""
import os, sys
import gi
gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, Gdk, Gio, GLib, GObject, Gtk

ID = "eu.bradshaw.SeidrDriveSample"
MPRIS = """<node><interface name="org.mpris.MediaPlayer2"><property name="Identity" type="s" access="read"/><property name="DesktopEntry" type="s" access="read"/>
<property name="CanRaise" type="b" access="read"/><property name="CanQuit" type="b" access="read"/><property name="HasTrackList" type="b" access="read"/>
<property name="SupportedUriSchemes" type="as" access="read"/><property name="SupportedMimeTypes" type="as" access="read"/><method name="Raise"/><method name="Quit"/></interface>
<interface name="org.mpris.MediaPlayer2.Player"><property name="PlaybackStatus" type="s" access="read"/><property name="Metadata" type="a{sv}" access="read"/>
<property name="CanPlay" type="b" access="read"/><property name="CanPause" type="b" access="read"/><property name="CanControl" type="b" access="read"/>
<property name="CanGoNext" type="b" access="read"/><property name="CanGoPrevious" type="b" access="read"/><property name="CanSeek" type="b" access="read"/>
<property name="Volume" type="d" access="readwrite"/><property name="Position" type="x" access="read"/><property name="Rate" type="d" access="read"/>
<method name="PlayPause"/><method name="Play"/><method name="Pause"/><method name="Next"/><method name="Previous"/><method name="Stop"/></interface></node>"""


class Window(Adw.ApplicationWindow):
    def __init__(self, app):
        super().__init__(application=app, title="Drive sample", default_width=900, default_height=650)
        self.last = Gtk.Label(label="Last: nothing", wrap=True)
        self.playing = False
        self.play = Gtk.Button(label="Play")
        self.play.connect("clicked", lambda *_: self.toggle())
        entry = Gtk.Entry(placeholder_text="Type here", hexpand=True)
        entry.update_property([Gtk.AccessibleProperty.LABEL], ["Search box"])
        entry.connect("changed", lambda e: self.say("typed " + e.get_text()))
        entry.connect("activate", lambda e: self.say("entered " + e.get_text()))
        menu = Gio.Menu()
        for t in ("Add to queue", "Go to album"):
            menu.append(t, f"win.pick::{t}")
        act = Gio.SimpleAction.new("pick", GLib.VariantType("s"))
        act.connect("activate", lambda a, p: self.say("menu " + p.get_string()))
        self.add_action(act)
        more = Gtk.MenuButton(icon_name="view-more-symbolic", menu_model=menu, tooltip_text="More")
        notify = Gtk.Button(label="Notify")
        notify.connect("clicked", lambda *_: self.notify_user())
        dialog = Gtk.Button(label="Ask")
        dialog.connect("clicked", lambda *_: self.dialog())
        switch = Gtk.Switch(valign=Gtk.Align.CENTER)
        switch.update_property([Gtk.AccessibleProperty.LABEL], ["Shuffle"])
        switch.connect("notify::active", lambda s, _: self.say(f"shuffle {s.get_active()}"))
        slider = Gtk.Scale.new_with_range(Gtk.Orientation.HORIZONTAL, 0, 100, 1)
        slider.set_hexpand(True)
        slider.update_property([Gtk.AccessibleProperty.LABEL], ["Seek"])
        slider.connect("value-changed", lambda s: self.say(f"seek {s.get_value():.0f}"))

        self.rows = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE, css_classes=["boxed-list"])
        self.rows.connect("row-activated", lambda l, r: self.say("opened " + r.title))
        for i in range(1, 41):
            self.rows.append(self.row(f"Song {i}", menu))
        scroll = Gtk.ScrolledWindow(vexpand=True, child=Adw.Clamp(child=self.rows, margin_top=6, margin_bottom=6))
        top = Gtk.FlowBox(selection_mode=Gtk.SelectionMode.NONE, max_children_per_line=8)
        for w in (self.play, notify, dialog, switch, more):
            top.append(w)
        self.net = Gtk.Label()
        mon = Gio.NetworkMonitor.get_default()
        mon.connect("network-changed", lambda *_: self.network(mon))
        mon.connect("notify::network-metered", lambda *_: self.network(mon))
        self.network(mon)
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6, margin_start=12, margin_end=12, margin_bottom=12)
        for w in (top, entry, slider, self.last, self.net, scroll):
            box.append(w)
        self.wide = Gtk.Label(label="Wide layout")
        header = Adw.HeaderBar()
        header.pack_start(self.wide)
        view = Adw.ToolbarView(content=box)
        view.add_top_bar(header)
        self.toasts = Adw.ToastOverlay(child=view)
        self.set_content(self.toasts)
        self.set_size_request(320, 300)
        bp = Adw.Breakpoint.new(Adw.BreakpointCondition.parse("max-width: 500sp"))
        bp.add_setter(self.wide, "label", "Narrow layout")
        self.add_breakpoint(bp)
        self.connect("notify::suspended", lambda *_: print("suspended", self.is_suspended(), flush=True))

    def network(self, mon):
        self.net.set_label(f"Network {'on' if mon.get_network_available() else 'off'}{', metered' if mon.get_network_metered() else ''}")

    def row(self, title, menu):
        row = Adw.ActionRow(title=title, activatable=True)
        row.title = title
        pop = Gtk.PopoverMenu(menu_model=menu, has_arrow=False, halign=Gtk.Align.START)
        pop.set_parent(row)
        def show(g, x, y, how):
            self.say(f"{how} on {title}")
            r = Gdk.Rectangle()
            r.x, r.y = int(x), int(y)
            pop.set_pointing_to(r)
            pop.popup()
        right = Gtk.GestureClick(button=3)
        right.connect("pressed", lambda g, n, x, y: show(g, x, y, "right click"))
        hold = Gtk.GestureLongPress(touch_only=False)
        hold.connect("pressed", lambda g, x, y: show(g, x, y, "long press"))
        twice = Gtk.GestureClick(button=1)
        twice.connect("pressed", lambda g, n, x, y: self.say("double click on " + title) if n == 2 else None)
        drag = Gtk.DragSource(actions=Gdk.DragAction.MOVE)
        drag.connect("prepare", lambda *_: Gdk.ContentProvider.new_for_value(title))
        drop = Gtk.DropTarget.new(GObject.TYPE_STRING, Gdk.DragAction.MOVE)
        drop.connect("drop", lambda t, v, x, y: self.say(f"dropped {v} on {title}") or True)
        for g in (right, hold, twice, drag, drop):
            row.add_controller(g)
        return row

    def say(self, what):
        print(what, flush=True)
        self.last.set_label("Last: " + what)

    def toggle(self):
        self.playing = not self.playing
        self.play.set_label("Pause" if self.playing else "Play")
        self.say("playing" if self.playing else "paused")
        self.get_application().player(self.playing)

    def notify_user(self):
        n = Gio.Notification.new("New music")
        n.set_body("Åsa added a song")
        n.set_default_action("app.pressed::itself")
        n.add_button("Listen", "app.pressed::Listen")
        self.get_application().send_notification("music", n)
        self.say("notified")

    def dialog(self):
        d = Adw.AlertDialog(heading="Delete playlist?", body="It can't be undone.")
        d.add_response("cancel", "Cancel")
        d.add_response("delete", "Delete")
        d.connect("response", lambda _, r: self.say("answered " + r))
        d.present(self)


class App(Adw.Application):
    def __init__(self):
        super().__init__(application_id=ID)
        a = Gio.SimpleAction.new("pressed", GLib.VariantType("s"))
        a.connect("activate", lambda _, p: self.window.say("notification " + p.get_string()))
        self.add_action(a)
        self.sound = None

    def do_activate(self):
        if not self.props.active_window:
            self.window = Window(self)
            self.mpris()
        self.window.present()

    def mpris(self):
        info = Gio.DBusNodeInfo.new_for_xml(MPRIS)
        self.vol = 1.0
        get = {"Identity": lambda: GLib.Variant("s", "Drive sample"), "DesktopEntry": lambda: GLib.Variant("s", ID),
               "SupportedUriSchemes": lambda: GLib.Variant("as", []), "SupportedMimeTypes": lambda: GLib.Variant("as", []),
               "HasTrackList": lambda: GLib.Variant("b", False), "Rate": lambda: GLib.Variant("d", 1.0), "Position": lambda: GLib.Variant("x", 0),
               "PlaybackStatus": lambda: GLib.Variant("s", "Playing" if self.window.playing else "Paused"),
               "Volume": lambda: GLib.Variant("d", self.vol),
               "Metadata": lambda: GLib.Variant("a{sv}", {"mpris:trackid": GLib.Variant("o", "/song/1"), "xesam:title": GLib.Variant("s", "Smörgåsbord 🎵"),
                                                          "xesam:artist": GLib.Variant("as", ["Åsa"])})}
        def call(c, s, p, i, m, a, inv):
            if m in ("PlayPause", "Play", "Pause"):
                self.window.toggle()
            else:
                self.window.say("mpris " + m)
            inv.return_value(None)
        def put(c, s, p, i, prop, v):
            self.vol = v.get_double()
            self.window.say(f"volume {self.vol:.2f}")
            return True
        for i in info.interfaces:
            self.get_dbus_connection().register_object("/org/mpris/MediaPlayer2", i, call,
                lambda c, s, p, i, prop: get.get(prop, lambda: GLib.Variant("b", True))(), put)
        Gio.bus_own_name_on_connection(self.get_dbus_connection(), "org.mpris.MediaPlayer2.DriveSample", 0, None, None)

    def player(self, on):
        self.get_dbus_connection().emit_signal(None, "/org/mpris/MediaPlayer2", "org.freedesktop.DBus.Properties", "PropertiesChanged",
            GLib.Variant("(sa{sv}as)", ("org.mpris.MediaPlayer2.Player", {"PlaybackStatus": GLib.Variant("s", "Playing" if on else "Paused")}, [])))
        gi.require_version("Gst", "1.0")
        from gi.repository import Gst
        if not self.sound:
            Gst.init(None)
            self.sound = Gst.parse_launch("audiotestsrc freq=440 volume=0.3 ! audioconvert ! autoaudiosink")
        self.sound.set_state(Gst.State.PLAYING if on else Gst.State.PAUSED)


GLib.set_prgname(ID)
sys.exit(App().run(sys.argv))
