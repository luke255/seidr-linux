"""Stand-ins for the system services a player listens to, on the session's private system bus.

NetworkManager (online, metered), logind (going to sleep and waking) and nothing else: there's no Avahi
here, and Bluetooth only if a test brings a pretend one (docs/TESTING.md), so nothing can be advertised from a test.
"""
import os
from gi.repository import Gio, GLib

NM = """<node><interface name="org.freedesktop.NetworkManager">
<property name="State" type="u" access="read"/><property name="Connectivity" type="u" access="read"/>
<property name="Metered" type="u" access="read"/><property name="NetworkingEnabled" type="b" access="read"/>
<property name="PrimaryConnectionType" type="s" access="read"/><property name="Version" type="s" access="read"/>
<method name="CheckConnectivity"><arg type="u" direction="out"/></method>
<signal name="StateChanged"><arg type="u"/></signal>
<signal name="PropertiesChanged"><arg type="a{sv}"/></signal>
</interface></node>"""

LOGIN = """<node><interface name="org.freedesktop.login1.Manager">
<property name="PreparingForSleep" type="b" access="read"/>
<method name="Inhibit"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="h" direction="out"/></method>
<method name="CanSuspend"><arg type="s" direction="out"/></method>
<method name="ListInhibitors"><arg type="a(ssssuu)" direction="out"/></method>
<signal name="PrepareForSleep"><arg type="b"/></signal>
</interface></node>"""


class Fakes:
    def __init__(self):
        self.bus = Gio.bus_get_sync(Gio.BusType.SYSTEM)
        self.nm = {"State": ("u", 70), "Connectivity": ("u", 4), "Metered": ("u", 4), "NetworkingEnabled": ("b", True),
                   "PrimaryConnectionType": ("s", "802-11-wireless"), "Version": ("s", "1.54.0")}
        self.sleeping = False
        self.inhibitors = []            # what, who, why, mode, and our end of the pipe
        self.export(NM, "/org/freedesktop/NetworkManager", "org.freedesktop.NetworkManager", self.nm_call,
                    lambda p: GLib.Variant(*self.nm[p]))
        self.export(LOGIN, "/org/freedesktop/login1", "org.freedesktop.login1", self.login_call,
                    lambda p: GLib.Variant("b", self.sleeping))

    def export(self, xml, path, name, call, get):
        info = Gio.DBusNodeInfo.new_for_xml(xml).interfaces[0]
        self.bus.register_object(path, info, call, lambda c, s, p, i, prop: get(prop), None)
        Gio.bus_own_name_on_connection(self.bus, name, 0, None, None)

    def nm_call(self, c, sender, path, iface, method, args, inv):
        inv.return_value(GLib.Variant("(u)", (self.nm["Connectivity"][1],)))

    def login_call(self, c, sender, path, iface, method, args, inv):
        if method == "Inhibit":
            r, w = os.pipe()
            fds = Gio.UnixFDList.new()
            i = fds.append(w)
            os.close(w)
            self.inhibitors.append((*args.unpack(), r))
            inv.return_value_with_unix_fd_list(GLib.Variant("(h)", (i,)), fds)
        elif method == "CanSuspend":
            inv.return_value(GLib.Variant("(s)", ("yes",)))
        else:
            inv.return_value(GLib.Variant("(a(ssssuu))", ([(*i, 0, 0) for i in self.held()],)))

    def held(self):
        """Who's holding off sleep. Our end reads end-of-file once they let go."""
        import select
        live = []
        for i in self.inhibitors:
            if select.select([i[4]], [], [], 0)[0]:
                os.close(i[4])
            else:
                live.append(i)
        self.inhibitors = live
        return [i[:4] for i in live]

    def network(self, **to):
        for k, v in to.items():
            self.nm[k] = (self.nm[k][0], v)
        changed = {k: GLib.Variant(*self.nm[k]) for k in to}
        p = "/org/freedesktop/NetworkManager"
        self.bus.emit_signal(None, p, "org.freedesktop.DBus.Properties", "PropertiesChanged",
                             GLib.Variant("(sa{sv}as)", ("org.freedesktop.NetworkManager", changed, [])))
        self.bus.emit_signal(None, p, "org.freedesktop.NetworkManager", "PropertiesChanged", GLib.Variant("(a{sv})", (changed,)))
        if "State" in to:
            self.bus.emit_signal(None, p, "org.freedesktop.NetworkManager", "StateChanged", GLib.Variant("(u)", (to["State"],)))

    def online(self, on):
        self.network(State=70 if on else 20, Connectivity=4 if on else 1)

    def metered(self, on):
        self.network(Metered=1 if on else 2)

    def sleep(self, on):
        self.sleeping = on
        self.bus.emit_signal(None, "/org/freedesktop/login1", "org.freedesktop.login1.Manager", "PrepareForSleep", GLib.Variant("(b)", (on,)))


def start():
    """Served from its own thread's loop, so it answers while the driver is busy."""
    import threading
    box, up = {}, threading.Event()

    def serve():
        ctx = GLib.MainContext()
        ctx.push_thread_default()
        box["fakes"] = Fakes()
        up.set()
        GLib.MainLoop.new(ctx, False).run()
    threading.Thread(target=serve, daemon=True).start()
    if not up.wait(5):
        raise RuntimeError("the stand-in system services didn't start")
    return box["fakes"]
