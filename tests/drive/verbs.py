"""Everything a session can be asked to do. Each method of Verbs is a command: `drive.py NAME click "Play"`.

A TARGET is a name on screen (`Play`, any case), `role:name` (`button:Play`), `Song *`, `More#2` for the second one, any of
those with `@90%` or `@90%,50%` for a place across it, or `120,300` in the window. `shell:NAME` is something of GNOME Shell's.
"""
import os, re, signal, subprocess, time


class No(Exception):
    """An answer rather than a fault: what was asked for isn't there."""


class Verbs:
    def __init__(self, session, loop):
        self.s = session
        self.reader = None
        self.at = None

    def do(self, verb, args):
        f = getattr(self, verb, None)
        if verb.startswith("_") or verb == "do" or not callable(f):
            raise No(f"there's no command called {verb}")
        if verb == "key":
            return f(*args.pop("keys"), **args)
        return f(**args)

    # -- looking

    def _read(self, shell=False):
        import tree
        if not self.reader:
            self.reader = tree.Reader(self.s.a11y)
        windows = self.s.ask("windows")
        apps = [a for a in self.reader.apps() if (a.name == "gnome-shell") == shell and a.kids]
        for a in apps:
            tree.place(a, windows, shell)
        nodes = [n for a in apps for n in a.walk()]
        # What's behind a dialog can't be pressed.
        for d in reversed(nodes):
            if not shell and "modal" in d.states and d.role in ("dialog", "alert", "alert dialog"):
                return list(d.walk()), windows
        return nodes, windows

    def _find(self, target, contains=False):
        import tree
        shell = target.startswith("shell:")
        nodes, _ = self._read(shell)
        return tree.match(nodes, target.removeprefix("shell:"), contains)

    def _one(self, target, contains=False):
        hits = self._find(target, contains)
        if not hits:
            raise No(f'nothing on screen is called "{target}". Try: list')
        seen = [n for n in hits if n.seen]
        if not seen:
            raise No(f'"{target}" is out of sight ({hits[0].line()}): `scroll-to` it first')
        if len(seen) > 1:
            raise No(f'{len(seen)} things are called "{target}"; say which with role:name or #n:\n' +
                     "\n".join(f"  #{hits.index(n) + 1} {n.line()} at {self._where(n)}" for n in seen))
        return seen[0]

    def _where(self, n):
        w = self._window()["frame"]
        return ",".join(str(round(v)) for v in (n.seen[0] - w[0], n.seen[1] - w[1]))

    def _window(self, title=None):
        wins = [w for w in self.s.ask("windows") if w["plain"] and (title is None or w["title"] == title)]
        if not wins:
            raise No("the app has no window open" if title is None else f'there\'s no window called "{title}"')
        return next((w for w in wins if w["focused"]), wins[-1])

    def _spot(self, target):
        """Where on the screen to press."""
        if m := re.fullmatch(r"(-?\d+),(-?\d+)", target):
            w = self._window()["frame"]
            return w[0] + int(m[1]), w[1] + int(m[2])
        across, down = 50.0, 50.0
        if m := re.fullmatch(r"(.*)@([\d.]+)%(?:,([\d.]+)%)?", target):
            target, across, down = m[1], float(m[2]), float(m[3] or 50)
        x, y, w, h = self._one(target).seen
        return x + min(w - 1, w * across / 100), y + min(h - 1, h * down / 100)

    def list(self, text: str = "", all: bool = False, shell: bool = False):
        """What's on screen: role, name, state, and place in the window. `text` keeps only lines with it; `--all` adds nameless things."""
        import tree
        nodes, _ = self._read(shell)
        out, w = [], (0, 0) if shell else self._window()["frame"]
        for n in nodes:
            if not all and not (n.name or n.text) and n.role not in tree.PRESS | tree.WRITE | tree.VALUE:
                continue
            if not all and n.role in ("label", "grid cell") and n.parent and any(u.name == n.name for u in n.up()):
                continue
            depth = sum(1 for _ in n.up()) if all else 0
            place = f"  {n.rect[0] - w[0]:.0f},{n.rect[1] - w[1]:.0f} {n.rect[2]}x{n.rect[3]}" if n.rect else ""
            line = "  " * depth + n.line() + place
            if text.casefold() in line.casefold():
                out.append(line)
        return "\n".join(out)

    def has(self, target: str, contains: bool = False):
        """Whether it's on screen and in sight."""
        return any(n.seen for n in self._find(target, contains))

    def wait(self, target: str, seconds: float = 10, gone: bool = False, contains: bool = False):
        """Until it's in sight, or with `--gone` until it isn't."""
        end = time.time() + seconds
        while True:
            if self.has(target, contains) != gone:
                return True
            if time.time() > end:
                raise No(f'"{target}" was {"still there" if gone else "not there"} after {seconds:g} s')
            time.sleep(0.1)

    def shot(self, path: str, screen: bool = False, aim: str = "", window: str = ""):
        """A PNG of the window (`--screen`: of everything). `--aim TARGET` rings where a click on it would land."""
        from PIL import Image, ImageDraw
        if not os.path.isabs(path):
            raise No("give the picture's whole path")
        spot = self._spot(aim) if aim else None
        self.s.ask("shot", path=path)
        im = Image.open(path).convert("RGB")
        if spot:
            x, y = spot
            ImageDraw.Draw(im).ellipse((x - 9, y - 9, x + 9, y + 9), outline=(255, 0, 90), width=3)
        if not screen:
            x, y, w, h = self._window(window or None)["frame"]
            im = im.crop((x, y, x + w, y + h))
        im.save(path)
        return f"{path} {im.width}x{im.height}"

    # -- pointer

    def _move(self, x, y):
        if self.at is None:
            self.at = (x - 30, y - 30)
        (x0, y0), n = self.at, 6
        for i in range(1, n + 1):
            self.s.ask("motion", x=x0 + (x - x0) * i / n, y=y0 + (y - y0) * i / n)
            time.sleep(0.01)
        self.at = (x, y)

    def _press(self, target, button=1, times=1, hold=0.05):
        self._move(*self._spot(target))
        time.sleep(0.05)
        for i in range(times):
            self.s.ask("button", button=button, down=True)
            time.sleep(hold)
            self.s.ask("button", button=button, down=False)
            time.sleep(0.06)
        time.sleep(0.15)

    def click(self, target: str):
        """Clicks it with the mouse."""
        self._press(target)

    def right_click(self, target: str):
        """Clicks it with the right button."""
        self._press(target, button=3)

    def middle_click(self, target: str):
        """Clicks it with the middle button."""
        self._press(target, button=2)

    def double_click(self, target: str):
        """Clicks it twice."""
        self._press(target, times=2)

    def long_press(self, target: str, seconds: float = 0.9):
        """Holds the mouse button down on it."""
        self._press(target, hold=seconds)

    def hover(self, target: str, seconds: float = 0.8):
        """Rests the pointer on it."""
        self._move(*self._spot(target))
        time.sleep(seconds)

    def glide(self, target: str, seconds: float = 0.5, held: bool = False):
        """Takes the pointer to it as a hand would, slowing at both ends: for films. `--held` has the button down all the way."""
        (ax, ay), (bx, by) = self.at or self._spot(target), self._spot(target)
        if held:
            self.s.ask("button", button=1, down=True)
            time.sleep(0.15)
        began = time.monotonic()
        while (t := (time.monotonic() - began) / seconds) < 1:
            k = t * t * t * (t * (6 * t - 15) + 10)
            self.s.ask("motion", x=ax + (bx - ax) * k, y=ay + (by - ay) * k)
            time.sleep(0.006)
        self.s.ask("motion", x=bx, y=by)
        self.at = (bx, by)
        if held:
            time.sleep(0.15)
            self.s.ask("button", button=1, down=False)

    def press(self):
        """Clicks where the pointer is."""
        self.s.ask("button", button=1, down=True)
        time.sleep(0.07)
        self.s.ask("button", button=1, down=False)

    def flow(self, amount: float, seconds: float = 0.8):
        """Scrolls what's under the pointer as two fingers would, slowing at both ends: for films. In pixels, up for less than 0."""
        began, done = time.monotonic(), 0.0
        while True:
            t = min(1, (time.monotonic() - began) / seconds)
            now = amount * t * t * t * (t * (6 * t - 15) + 10)
            self.s.ask("glide", dx=0, dy=now - done, end=False)
            done = now
            if t == 1:
                break
            time.sleep(0.008)
        # A moment's rest, or it would carry on by itself.
        time.sleep(0.12)
        self.s.ask("glide", dx=0, dy=0, end=True)

    def film(self, path: str = ""):
        """Films the window, pointer and all, into PATH.mkv (recorder.py says what's beside it). Without a path, stops."""
        if path:
            if not os.path.isabs(path):
                raise No("give the film's whole path")
            here = os.path.dirname(os.path.abspath(__file__))
            frame = [str(v) for v in self._window()["frame"]]
            self.s.run("film", ["/usr/bin/python3", f"{here}/recorder.py", *frame, path, str(self.s.cfg["hz"])], None, {}, None, None)
            time.sleep(1.5)
            return time.monotonic()
        return self.s.end_app("film", signal.SIGTERM)

    def drag(self, target: str, to: str, seconds: float = 0.6, hold: float = 0.1):
        """Drags it onto another target with the mouse."""
        a, b = self._spot(target), self._spot(to)
        self._move(*a)
        self.s.ask("button", button=1, down=True)
        time.sleep(hold)
        n = max(10, int(seconds * 60))
        for i in range(1, n + 1):
            self.s.ask("motion", x=a[0] + (b[0] - a[0]) * i / n, y=a[1] + (b[1] - a[1]) * i / n)
            time.sleep(seconds / n)
        self.at = b
        time.sleep(0.15)
        self.s.ask("button", button=1, down=False)
        time.sleep(0.25)

    def scroll(self, target: str, clicks: int = 3, sideways: bool = False, touchpad: bool = False):
        """Turns the wheel over it: down, or up (left) for a negative number. `--touchpad` glides instead."""
        self._move(*self._spot(target))
        for _ in range(abs(clicks)):
            if touchpad:
                step = 5 if clicks > 0 else -5
                for _ in range(6):
                    self.s.ask("glide", dx=step if sideways else 0, dy=0 if sideways else step, end=False)
                    time.sleep(0.012)
            else:
                self.s.ask("wheel", direction=("RIGHT" if clicks > 0 else "LEFT") if sideways else ("DOWN" if clicks > 0 else "UP"))
                time.sleep(0.04)
        if touchpad:
            self.s.ask("glide", dx=0, dy=0, end=True)
        time.sleep(0.4)

    def scroll_to(self, target: str, over: str = "", most: int = 80):
        """Turns the wheel, over `--over` or the middle of the window, until it's properly in sight."""
        import tree
        for i in range(most):
            hits = self._find(target)
            n = next((n for n in hits if n.seen and n.seen[3] >= min(n.rect[3], 24)), None)
            if n:
                return i
            spot = self._spot(over) if over else None
            if not spot:
                f = self._window()["frame"]
                spot = (f[0] + f[2] / 2, f[1] + f[3] * 0.6)
            up = bool(hits and hits[0].rect and hits[0].rect[1] < spot[1])
            self._move(*spot)
            self.s.ask("wheel", direction="UP" if up else "DOWN")
            time.sleep(0.12)
        raise No(f'"{target}" never came into sight')

    # -- touch

    def tap(self, target: str, times: int = 1, hold: float = 0.05):
        """Taps it with a finger; `--hold 0.9` for a long press."""
        x, y = self._spot(target)
        for _ in range(times):
            self.s.ask("touch", what="down", slot=0, x=x, y=y)
            time.sleep(hold)
            self.s.ask("touch", what="up", slot=0)
            time.sleep(0.08)
        time.sleep(0.15)

    def swipe(self, target: str, to: str, seconds: float = 0.3, hold: float = 0.0):
        """Drags a finger from it to another target; `--hold` waits first, as picking something up does."""
        a, b = self._spot(target), self._spot(to)
        self.s.ask("touch", what="down", slot=0, x=a[0], y=a[1])
        time.sleep(hold)
        n = max(8, int(seconds * 60))
        for i in range(1, n + 1):
            self.s.ask("touch", what="move", slot=0, x=a[0] + (b[0] - a[0]) * i / n, y=a[1] + (b[1] - a[1]) * i / n)
            time.sleep(seconds / n)
        self.s.ask("touch", what="up", slot=0)
        time.sleep(0.4)

    # -- keyboard

    def type(self, text: str, delay: float = 0.012):
        """Types where the keyboard is. Anything not on a US keyboard (é, 你, emoji) goes in as an on-screen keyboard would send it."""
        for part in re.findall(r"[\n\t -~]+|[^\n\t -~]+", text):
            if ord(part[0]) < 127:
                for c in part:
                    self._key({"\n": 0xFF0D, "\t": 0xFF09}.get(c, ord(c)))
                    time.sleep(delay)
            else:
                time.sleep(0.05)
                self.s.ask("commit", text=part)
            time.sleep(0.05)
        time.sleep(0.1)

    def _key(self, keyval, hold=0.0):
        self.s.ask("key", keyval=keyval, down=True)
        time.sleep(hold)
        self.s.ask("key", keyval=keyval, down=False)

    def key(self, *keys, hold: float = 0.08):
        """Presses keys one after another: `Tab Tab space`, `ctrl+f`, `shift+F10`, `Escape`, `alt+Left`."""
        import gi
        gi.require_version("Gdk", "4.0")
        from gi.repository import Gdk
        mods = {"ctrl": "Control_L", "control": "Control_L", "shift": "Shift_L", "alt": "Alt_L", "super": "Super_L"}
        same = {"enter": "Return", "esc": "Escape", "backspace": "BackSpace", "pageup": "Page_Up", "pagedown": "Page_Down"}
        for combo in keys:
            *held, last = combo.split("+") if combo != "+" else ["plus"]
            vals = []
            for k in [*(mods.get(m.lower(), m) for m in held), same.get(last.lower(), last)]:
                v = Gdk.keyval_from_name(k)
                if v in (0, 0xFFFFFF):
                    raise No(f"there's no key called {k}")
                vals.append(v)
            for v in vals[:-1]:
                self.s.ask("key", keyval=v, down=True)
            self._key(vals[-1], hold)
            for v in reversed(vals[:-1]):
                self.s.ask("key", keyval=v, down=False)
            time.sleep(0.06)
        time.sleep(0.15)

    # -- the window and the desktop round it

    def windows(self):
        """Every window: title, size, and whether it's minimised, maximised, full screen or has the keyboard."""
        return self.s.ask("windows")

    def _settle(self, still=0.25, most=3):
        last, since, end = None, time.time(), time.time() + most
        while time.time() < end:
            w = [x["frame"] for x in self.s.ask("windows")]
            if w != last:
                last, since = w, time.time()
            elif time.time() - since > still:
                return
            time.sleep(0.05)

    def resize(self, width: int, height: int, window: str = ""):
        """Makes the window this big, and says how big it really got. The app may refuse to be so small."""
        self.s.ask("resize", id=self._window(window or None)["id"], w=width, h=height)
        self._settle()
        f = self._window(window or None)["frame"]
        return f"{f[2]}x{f[3]}"

    def phone(self):
        """The size of a phone: 360 x 720."""
        return self.resize(360, 720)

    def window(self, what: str):
        """`minimize`, `show`, `maximize`, `unmaximize`, `fullscreen`, `unfullscreen` or `close`."""
        id = self._window()["id"]
        ask = {"minimize": ("minimize", {}), "show": ("show", {}), "close": ("close", {}), "maximize": ("maximize", {"on": True}),
               "unmaximize": ("maximize", {"on": False}), "fullscreen": ("fullscreen", {"on": True}),
               "unfullscreen": ("fullscreen", {"on": False})}.get(what)
        if not ask:
            raise No(f"a window can't {what}")
        self.s.ask(ask[0], id=id, **ask[1])
        self._settle()

    def overview(self, on: bool = True, search: str = ""):
        """GNOME's overview; `--search TEXT` types into it. `--no-on` closes it."""
        self.s.ask("overview", on=on)
        time.sleep(0.5)
        if search:
            self.type(search)
            time.sleep(1)

    def look(self, scheme: str = "", text: float = 0, contrast: str = "", animations: str = "", accent: str = ""):
        """`--scheme dark|light`, `--text 1.5`, `--contrast on|off`, `--animations on|off`, `--accent green`."""
        i = "org.gnome.desktop.interface"
        for value, key, v in ((scheme, "color-scheme", {"dark": "prefer-dark", "light": "prefer-light"}.get(scheme)),
                              (text, "text-scaling-factor", str(text)), (accent, "accent-color", accent),
                              (animations, "enable-animations", str(animations == "on").lower())):
            if value:
                self._gsetting(i, key, v)
        if contrast:
            self._gsetting("org.gnome.desktop.a11y.interface", "high-contrast", str(contrast == "on").lower())
        time.sleep(0.6)

    def _gsetting(self, schema, key, value):
        r = subprocess.run(["gsettings", "set", schema, key, value], env=self.s.env, capture_output=True, text=True)
        if r.returncode:
            raise No(r.stderr.strip())

    # -- outside the window

    def clipboard(self, text: str = ""):
        """What's been copied: its text, and the kinds it's offered as (a picture is `image/png`). With words, copies those."""
        return self.s.ask("clipboard", **({"text": text} if text else {}))

    def notifications(self):
        """What's in GNOME's notification list, with each one's buttons."""
        return self.s.ask("notifications")

    def notification(self, title: str, button: str = "", dismiss: bool = False):
        """Presses a notification, one of its buttons, or puts it away."""
        self.s.ask("notification", title=title, button=button, dismiss=dismiss)
        time.sleep(0.3)

    def _players(self):
        names = self.s.call("org.freedesktop.DBus", "/", "org.freedesktop.DBus", "ListNames").unpack()[0]
        return [n for n in names if n.startswith("org.mpris.MediaPlayer2.")]

    def _player(self, player):
        names = [n for n in self._players() if player.casefold() in n.casefold()]
        if not names:
            raise No("no player is on the bus (MPRIS)")
        return names[0]

    def mpris(self, call: str = "", value: str = "", player: str = ""):
        """What the player says to the desktop. With a word, asks it: `PlayPause`, `Next`, `Raise`, `Seek 5000000`, `Volume 0.5`, `Shuffle true`."""
        from gi.repository import GLib
        n, path = self._player(player), "/org/mpris/MediaPlayer2"
        P, props = "org.mpris.MediaPlayer2.Player", "org.freedesktop.DBus.Properties"
        if not call:
            get = lambda i: self.s.call(n, path, props, "GetAll", GLib.Variant("(s)", (i,))).unpack()[0]
            return {"name": n, **get("org.mpris.MediaPlayer2"), **get(P)}
        settable = {"Volume": ("d", float), "Rate": ("d", float), "LoopStatus": ("s", str), "Shuffle": ("b", lambda v: v == "true")}
        if call in settable:
            t, f = settable[call]
            self.s.call(n, path, props, "Set", GLib.Variant("(ssv)", (P, call, GLib.Variant(t, f(value)))))
        else:
            args = {"Seek": lambda: GLib.Variant("(x)", (int(value),)), "OpenUri": lambda: GLib.Variant("(s)", (value,)),
                    "SetPosition": lambda: GLib.Variant("(ox)", (value.split()[0], int(value.split()[1])))}.get(call, lambda: None)()
            self.s.call(n, path, "org.mpris.MediaPlayer2" if call in ("Raise", "Quit") else P, call, args)
        time.sleep(0.3)

    def offline(self):
        """Cuts the network off: every connection, and what the system says about it."""
        self.s.net.set(False)
        self.s.fakes.online(False)

    def online(self):
        """Puts it back."""
        self.s.net.set(True)
        self.s.fakes.online(True)

    def metered(self, on: bool = True):
        """Whether the network counts as mobile data."""
        self.s.fakes.metered(on)

    def sleep(self):
        """Tells apps the computer's about to suspend. It doesn't, and no clock stops. Lists who's holding it off."""
        self.s.fakes.sleep(True)
        time.sleep(0.5)
        return self.s.fakes.held()

    def wake(self):
        """Tells them it's back."""
        self.s.fakes.sleep(False)

    def inhibitors(self):
        """Who's stopping the computer from suspending."""
        return self.s.fakes.held()

    def keyring(self, on: bool = True):
        """`--no-on` takes the secret service away; plain `keyring` brings it back unlocked."""
        self.s.keyring(on)
        time.sleep(0.3)

    def hear(self, seconds: float = 2, path: str = ""):
        """Listens to what would have come out of the speakers: how loud (dB below full), and its main note (Hz)."""
        import array, wave
        out = path or os.path.join(self.s.d["home"], "heard.wav")
        p = subprocess.Popen(["pw-record", "--target", "silent", "-P", "{ stream.capture.sink = true }", "--rate", "48000",
                              "--channels", "1", "--format", "s16", out], env=self.s.env, stderr=subprocess.DEVNULL)
        time.sleep(seconds + 0.4)
        p.send_signal(signal.SIGINT)
        p.wait()
        with wave.open(out) as w:
            a = array.array("h", w.readframes(w.getnframes()))
        import sound
        return sound.describe(a, 48000)

    # -- the app itself

    def run(self, argv: list, app_id: str = None, env: dict = None, cwd: str = None, name: str = "app", home: str = None):
        """Starts a program here. `name` for a second one; `home` gives it a home folder of its own."""
        return self.s.run(name, argv, app_id, env, cwd, home)

    def state(self):
        """What's running, and the session's folders."""
        return {"apps": self.s.app_state(), "online": self.s.net.on, "home": self.s.d["home"], "logs": self.s.logs,
                "server": "10.77.0.1 is this computer's 127.0.0.1"}

    def end(self, name: str = "app", kill: bool = False):
        """Ends the app (`--kill`: at once, as a crash would). Its files stay, so `run` again is a restart."""
        if name not in self.s.apps:
            raise No(f"nothing called {name} was started")
        return self.s.end_app(name, signal.SIGKILL if kill else signal.SIGTERM)

    def run_log(self, name: str = "app"):
        """All the app has printed, both streams."""
        with open(f"{self.s.logs}/{name}.log", errors="replace") as f:
            return f.read()

    def eval(self, js: str):
        """Runs JavaScript in the session's GNOME Shell and gives back what it returns."""
        return self.s.ask("eval", js=js)

    def quit(self):
        """Ends the session from inside. `stop` is the usual way."""
