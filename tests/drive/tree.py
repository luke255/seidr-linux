"""What's on screen, from the accessibility bus. Read fresh every time: nothing here is cached."""
import fnmatch
from dataclasses import dataclass, field

A, C, T, V = (f"org.a11y.atspi.{x}" for x in ("Accessible", "Component", "Text", "Value"))
PROPS = "org.freedesktop.DBus.Properties"
STATES = {1: "active", 3: "busy", 4: "checked", 5: "collapsed", 10: "expanded", 12: "focused", 16: "modal", 20: "pressed",
          23: "selected", 24: "sensitive", 25: "showing", 41: "checkable"}
# What someone presses. A label inside one of these stands for it.
PRESS = {"button", "push button", "toggle button", "check box", "radio button", "switch", "link", "list item", "menu item",
         "check menu item", "radio menu item", "tab", "page tab", "tree item", "row", "table row", "grid cell", "combo box"}
WRITE = {"text", "entry", "text box", "search box", "password text", "spin button"}
VALUE = {"slider", "progress bar", "level bar", "scroll bar", "spin button"}


@dataclass(eq=False)
class Node:
    ref: tuple
    role: str = ""
    name: str = ""
    about: str = ""
    states: set = field(default_factory=set)
    rect: tuple = None          # on the whole screen: x, y, width, height
    seen: tuple = None          # the part of it that isn't scrolled away or cut off
    raw: tuple = None
    text: str = None
    parent: "Node" = None
    kids: list = field(default_factory=list)

    def up(self):
        n = self.parent
        while n:
            yield n
            n = n.parent

    def walk(self):
        yield self
        for k in self.kids:
            yield from k.walk()

    def line(self):
        s = [x for x in ("focused", "checked", "selected", "expanded", "pressed", "busy", "active") if x in self.states]
        if "sensitive" not in self.states and self.role != "application":
            s.append("disabled")
        if self.rect and not self.seen:
            s.append("out of sight")
        out = f'{self.role} "{self.name}"' if self.name else self.role
        if self.about and self.about != self.name:
            out += f" ({self.about})"
        if self.text is not None:
            out += f" = {self.text!r}"
        if s:
            out += f" [{', '.join(s)}]"
        return out


def cut(a, b):
    x, y = max(a[0], b[0]), max(a[1], b[1])
    w, h = min(a[0] + a[2], b[0] + b[2]) - x, min(a[1] + a[3], b[1] + b[3]) - y
    return (x, y, w, h) if w > 0 and h > 0 else None


class Reader:
    def __init__(self, address):
        from gi.repository import Gio, GLib
        self.Gio, self.GLib = Gio, GLib
        F = Gio.DBusConnectionFlags
        self.ctx = GLib.MainContext()
        self.ctx.push_thread_default()
        self.bus = Gio.DBusConnection.new_for_address_sync(address, F.AUTHENTICATION_CLIENT | F.MESSAGE_BUS_CONNECTION, None, None)
        self.ctx.pop_thread_default()

    def batch(self, asks):
        """Many calls at once; the answers in order, None for any that failed (things come and go while we look)."""
        out, left = [None] * len(asks), [len(asks)]
        self.ctx.push_thread_default()
        try:
            for i, (ref, iface, method, args) in enumerate(asks):
                def done(c, r, i=i):
                    left[0] -= 1
                    try:
                        out[i] = c.call_finish(r).unpack()[0]
                    except (self.GLib.Error, IndexError):
                        pass
                self.bus.call(ref[0], ref[1], iface, method, args, None, 0, 3000, None, done)
            while left[0]:
                self.ctx.iteration(True)
        finally:
            self.ctx.pop_thread_default()
        return out

    def apps(self):
        """Every app with something to show, each read whole. The shell itself is one."""
        root = ("org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root")
        return [self.read(r) for r in self.batch([(root, A, "GetChildren", None)])[0] or []]

    def read(self, ref):
        V_ = self.GLib.Variant
        top = Node(tuple(ref))
        level = [top]
        while level:
            asks = []
            for n in level:
                asks += [(n.ref, A, "GetRoleName", None), (n.ref, PROPS, "Get", V_("(ss)", (A, "Name"))),
                         (n.ref, PROPS, "Get", V_("(ss)", (A, "Description"))), (n.ref, A, "GetState", None),
                         (n.ref, C, "GetExtents", V_("(u)", (1,))), (n.ref, A, "GetChildren", None)]
            got = self.batch(asks)
            below = []
            for i, n in enumerate(level):
                role, name, about, state, n.raw, kids = got[i * 6:i * 6 + 6]
                n.role, n.name, n.about = role or "", name or "", about or ""
                bits = (state[0] | state[1] << 32) if state else 0
                n.states = {s for b, s in STATES.items() if bits >> b & 1}
                if n is not top and "showing" not in n.states:
                    n.parent.kids.remove(n)
                    continue
                for k in kids or []:
                    if not k[1].endswith("/null"):
                        n.kids.append(Node(tuple(k), parent=n))
                below += n.kids
            level = below
        special = [n for n in top.walk() if n.role in WRITE | VALUE]
        for n, t in zip(special, self.batch([
                (n.ref, T, "GetText", V_("(ii)", (0, -1))) if n.role in WRITE else (n.ref, PROPS, "Get", V_("(ss)", (V, "CurrentValue")))
                for n in special])):
            n.text = None if t is None else t if isinstance(t, str) else f"{t:g}"
        return top


def place(app, windows, shell=False):
    """Works out where everything really is. GTK gives places within the window, and leaves out every parent's padding.

    That padding is worked out again by assuming it's even: what's left over on the right of a parent's children, less what's
    left over on their left, is twice what GTK forgot. Popups are windows of their own, found by their size.
    """
    if shell:
        for n in app.walk():
            n.rect = n.seen = n.raw if n.raw and n.raw[2] > 0 and n.raw[3] > 0 else None
        return
    plain = [w for w in windows if w["plain"]]
    popups = [w for w in windows if not w["plain"]]
    for top in app.kids:
        same = [w for w in plain if w["title"] == top.name] or plain
        size = (top.raw or (0, 0, 0, 0))[2:]
        w = min(same, key=lambda w: abs(w["frame"][2] - size[0]) + abs(w["frame"][3] - size[1]), default=None)
        if not w or w["minimized"]:
            continue
        mine = [p for p in popups if p["parent"] in ([w["id"]] + [q["id"] for q in popups])]
        _place(top, w["frame"][0], w["frame"][1], tuple(w["frame"]), mine)


def _place(n, dx, dy, clip, popups):
    if n.raw is None:
        for k in n.kids:
            _place(k, dx, dy, clip, popups)
        return
    x, y, w, h = n.raw
    if n.role in ("menu", "popover", "dialog", "tooltip", "list box", "panel", "generic", "group", "alert"):
        fits = [p for p in popups if tuple(p["buffer"][2:]) == (w, h)]
        if fits:
            p = min(fits, key=lambda p: abs(p["buffer"][0] - x - dx) + abs(p["buffer"][1] - y - dy))
            dx, dy, clip = p["buffer"][0] - x, p["buffer"][1] - y, tuple(p["buffer"])
            popups = [q for q in popups if q is not p]
    n.rect = (x + dx, y + dy, w, h) if w > 0 and h > 0 else None
    n.seen = cut(n.rect, clip) if n.rect else None
    kids = [k.raw for k in n.kids if k.raw and k.raw[2] > 0 and k.raw[3] > 0]
    if kids and n.rect:
        clip = n.seen or (0, 0, 0, 0)

        def forgot(axis):
            left = min(k[axis] for k in kids) - n.raw[axis]
            right = n.raw[axis] + n.raw[axis + 2] - max(k[axis] + k[axis + 2] for k in kids)
            p = (right - left) / 2
            return p if left >= 0 and 0 < p <= 24 else 0
        dx, dy = dx + forgot(0), dy + forgot(1)
    for k in n.kids:
        _place(k, dx, dy, clip, popups)


def match(nodes, want, contains=False):
    """`Play`, `button:Play`, `Song *`, `More#2`. A thing and what's inside it count once."""
    role, name, nth = None, want, None
    if ":" in want and (r := want.split(":", 1)[0]) and r.replace(" ", "").isalpha() and any(n.role == r for n in nodes):
        role, name = r, want.split(":", 1)[1]
    if "#" in name and name.rsplit("#", 1)[1].isdigit():
        name, nth = name.rsplit("#", 1)[0], int(name.rsplit("#", 1)[1])

    def fits(text):
        a, b = text.casefold(), name.casefold()
        if contains:
            return b in a
        return fnmatch.fnmatchcase(a, b.replace("[", "[[]").replace("?", "[?]")) if "*" in b else a == b
    hits = [n for n in nodes if (n.role == role if role else n.role not in ("window", "frame", "application"))
            and (fits(n.name) or (role and not name) or (n.role in WRITE and n.about and fits(n.about)))]
    inside = set(hits)
    hits = [n for n in hits if not any(u in inside for u in n.up())]
    # A grid's cell takes its button's name: it's the button that's pressed.
    for i, n in enumerate(hits):
        if n.role in ("grid cell", "generic", "group") and not role:
            better = next((k for k in n.walk() if k is not n and k in inside and k.role in PRESS), None)
            hits[i] = better or n
    if nth:
        hits = hits[nth - 1:nth]
    return hits
