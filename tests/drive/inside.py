"""Runs inside a session's own namespaces (started by drive.py, never by hand).

It's pid 1 there: when it goes, however it goes, the kernel ends everything it started. It brings up two
private D-Buses, PipeWire with a silent speaker, a keyring, GNOME Shell without a screen, and the app, then
answers drive.py's requests on a socket.
"""
import json, os, shutil, signal, socket, struct, subprocess, sys, threading, time, traceback

HERE = os.path.dirname(os.path.abspath(__file__))
REAL_RUN = f"/run/user/{os.getuid()}"
RUN = None                  # this session's own runtime folder, never the real one (set in main)
HOSTIP = "10.77.0.1"        # this computer's 127.0.0.1, as the session sees it


def sh(*a, check=True, **k):
    return subprocess.run(a, check=check, capture_output=True, text=True, **k)


def become_init():
    """Pid 1 has to collect every orphan. A small parent does only that, and leaves with the real work's exit code."""
    child = os.fork()
    if child == 0:
        return
    signal.signal(signal.SIGTERM, lambda *_: os._exit(143))
    while True:
        pid, status = os.wait()
        if pid == child:
            os._exit(os.waitstatus_to_exitcode(status) & 0xFF)


def hide_the_host(dirs):
    """Nothing in here can reach Luke's desktop, speakers, system services or real login, even by asking for it by path."""
    sh("mount", "--make-rprivate", "/")
    sh("mount", "--bind", dirs["sysbus"], "/run/dbus")
    for p in ("/dev/snd", "/tmp/.X11-unix", os.path.join(dirs["realhome"], ".config/seidr"), "/run/udev"):
        if os.path.isdir(p):
            sh("mount", "-t", "tmpfs", "tmpfs", p)
    if os.path.exists("/run/systemd/resolve/stub-resolv.conf"):
        r = write(os.path.join(dirs["sysbus"], "resolv.conf"), "nameserver 10.77.0.3\noptions timeout:2 attempts:1\n")
        sh("mount", "--bind", r, os.path.realpath("/etc/resolv.conf"))
    # The real runtime folder is covered with an empty one in memory, and this session's own made in it.
    sh("mount", "-t", "tmpfs", "-o", "mode=700", "tmpfs", REAL_RUN)
    os.makedirs(RUN, mode=0o700)


class Net:
    """The session's own network: this computer's 127.0.0.1 as 10.77.0.1, and nothing else unless it was asked for."""
    def __init__(self, cfg):
        self.shared = cfg.get("with_pid")
        self.on = True
        if self.shared:
            return
        sh("ip", "link", "set", "lo", "up")
        end = time.time() + 10
        while "net0" not in sh("ip", "-br", "addr").stdout or HOSTIP[:6] not in sh("ip", "-br", "addr").stdout:
            if time.time() > end:
                raise RuntimeError("the network never came up (pasta)")
            time.sleep(0.02)
        # Never the LAN or the tailnet, where Luke's server, speakers and phones are.
        outside = "" if cfg.get("internet") else "ip daddr != 127.0.0.0/8 reject\n"
        sh("nft", "-f", "-", input=f"""table inet drive {{ chain out {{ type filter hook output priority 0;
            oifname "lo" accept
            ip daddr {{ 10.77.0.1, 10.77.0.2, 10.77.0.3 }} accept
            ip daddr 224.0.0.0/4 accept
            ip daddr {{ 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, 100.64.0.0/10, 169.254.0.0/16 }} reject
            {outside}
            }}
            }}""")
        sh("ip", "route", "replace", "224.0.0.0/4", "dev", "lo")

    def set(self, on):
        if self.shared:
            raise RuntimeError("this session shares another's network: do it there")
        if on:
            sh("ip", "link", "set", "lo", "up")
            sh("ip", "link", "set", "net0", "up")
            sh("ip", "route", "replace", "default", "via", HOSTIP, "dev", "net0")
            sh("ip", "route", "replace", "224.0.0.0/4", "dev", "lo")
        else:
            sh("ip", "link", "set", "net0", "down")
            sh("ip", "link", "set", "lo", "down")
        self.on = on


BUS = """<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>{type}</type><keep_umask/><listen>unix:path={path}</listen>{services}
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>"""

# Only these start by themselves on the session's bus: no file indexer, calendar, or anything else of the desktop's.
# (Nautilus is what the file chooser is.) Never org.freedesktop.portal.Documents: it mounts a filesystem, and a second one has unmounted Luke's before.
SERVICES = ["ca.desrt.dconf", "org.freedesktop.portal.Desktop", "org.freedesktop.impl.portal.desktop.gnome",
            "org.freedesktop.impl.portal.desktop.gtk", "org.freedesktop.impl.portal.PermissionStore",
            "org.freedesktop.portal.Flatpak", "org.gnome.Nautilus", "org.gnome.Shell.Notifications"]

PIPEWIRE = """context.objects = [ { factory = adapter args = { factory.name = support.null-audio-sink node.name = "silent"
  node.description = "Silent speaker" media.class = Audio/Sink audio.position = [ FL FR ] monitor.channel-volumes = true
  object.linger = true priority.session = 2000 } } ]"""
WIREPLUMBER = """wireplumber.profiles = { main = { hardware.audio = disabled hardware.bluetooth = disabled
  hardware.video-capture = disabled monitor.alsa = disabled monitor.alsa-midi = disabled monitor.bluez = disabled
  monitor.bluez-midi = disabled monitor.v4l2 = disabled monitor.libcamera = disabled support.logind = disabled } }"""


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        f.write(text)
    return path


class Session:
    def __init__(self, cfg):
        self.cfg, self.d = cfg, cfg["dirs"]
        self.apps = {}                      # name -> Popen
        self.logs = self.d["logs"]
        self.last = time.time()
        hide_the_host(self.d)
        self.net = Net(cfg)
        self.env = self.environment()
        os.environ.clear()
        os.environ.update(self.env)
        os.chdir(cfg["cwd"])

    def environment(self):
        real, h = self.d["realhome"], self.d["home"]
        keep = {k: v for k, v in os.environ.items() if k in ("PATH", "USER", "LOGNAME", "SHELL", "TERM")}
        keep["PATH"] = ":".join(p for p in keep["PATH"].split(":") if "rm-guard" not in p)
        datadirs = f"{real}/.local/share/flatpak/exports/share:/var/lib/flatpak/exports/share:/usr/local/share:/usr/share"
        return keep | {
            "HOME": h, "XDG_RUNTIME_DIR": RUN, "XDG_DATA_HOME": f"{h}/.local/share", "XDG_CONFIG_HOME": f"{h}/.config",
            "XDG_CACHE_HOME": f"{h}/.cache", "XDG_STATE_HOME": f"{h}/.local/state", "XDG_DATA_DIRS": datadirs,
            "FLATPAK_USER_DIR": f"{real}/.local/share/flatpak",
            "DBUS_SESSION_BUS_ADDRESS": f"unix:path={RUN}/bus", "DBUS_SYSTEM_BUS_ADDRESS": "unix:path=/run/dbus/system_bus_socket",
            "XDG_CURRENT_DESKTOP": "GNOME", "XDG_SESSION_TYPE": "wayland", "XDG_SESSION_DESKTOP": "gnome",
            "LANG": self.cfg["lang"], "GIO_USE_VFS": "local", "GSM_SKIP_SSH_AGENT_WORKAROUND": "1", "NO_AT_BRIDGE": "0",
            "SEIDR_DRIVE": self.cfg["name"],
        }

    def spawn(self, name, *argv, env=None, cwd=None, **k):
        log = open(os.path.join(self.logs, name + ".log"), "ab")
        # Nothing it starts keeps our powers over the network, and flatpak refuses to run with them.
        drop = ["setpriv", "--ambient-caps=-all", "--inh-caps=-all", "--"]
        return subprocess.Popen(drop + list(argv), stdout=log, stderr=log, stdin=k.pop("stdin", subprocess.DEVNULL),
                                env=env or self.env, cwd=cwd, start_new_session=True, **k)

    def bring_up(self):
        r, h = self.d["run"], self.d["home"]
        sdir = os.path.join(r, "services")
        os.makedirs(sdir)
        for s in SERVICES:
            src = f"/usr/share/dbus-1/services/{s}.service"
            if os.path.exists(src):
                # Without systemd here, only the Exec line works.
                write(f"{sdir}/{s}.service", "".join(l for l in open(src) if not l.startswith("SystemdService")))
        conf = write(f"{r}/session.conf", BUS.format(type="session", path=f"{RUN}/bus", services=f"<servicedir>{sdir}</servicedir>"))
        sysconf = write(f"{r}/system.conf", BUS.format(type="system", path="/run/dbus/system_bus_socket", services=""))
        self.spawn("system-bus", "dbus-daemon", "--nofork", f"--config-file={sysconf}")
        self.spawn("session-bus", "dbus-daemon", "--nofork", f"--config-file={conf}")
        self.until(lambda: os.path.exists(f"{RUN}/bus") and os.path.exists("/run/dbus/system_bus_socket"), 5, "D-Bus")

        write(f"{h}/.config/pipewire/pipewire.conf.d/50-silent.conf", PIPEWIRE)
        write(f"{h}/.config/wireplumber/wireplumber.conf.d/50-no-hardware.conf", WIREPLUMBER)
        self.spawn("pipewire", "pipewire")
        self.until(lambda: os.path.exists(f"{RUN}/pipewire-0"), 5, "PipeWire")
        self.spawn("wireplumber", "wireplumber")
        self.spawn("pipewire-pulse", "pipewire-pulse")

        ext = f"{h}/.local/share/gnome-shell/extensions"
        os.makedirs(ext)
        shutil.copytree(f"{HERE}/shell/seidr-drive@tests", f"{ext}/seidr-drive@tests")
        for s, k, v in (("org.gnome.shell", "enabled-extensions", "['seidr-drive@tests']"),
                        ("org.gnome.shell", "disable-extension-version-validation", "true"),
                        ("org.gnome.shell", "welcome-dialog-last-shown-version", "'999'"),
                        ("org.gnome.desktop.session", "idle-delay", "0"),
                        ("org.gnome.desktop.screensaver", "lock-enabled", "false"),
                        ("org.gnome.desktop.interface", "enable-animations", "true" if self.cfg["animations"] else "false"),
                        ("org.gnome.desktop.background", "picture-uri", "''"),
                        ("org.gnome.desktop.background", "picture-uri-dark", "''")):
            subprocess.run(["gsettings", "set", s, k, v], env=self.env, capture_output=True)

        # Both by hand: without systemd, and with SELinux in the way, no bus of ours can start them.
        self.spawn("accessibility", "/usr/libexec/at-spi-bus-launcher", "--launch-immediately")
        def bus():
            try:
                return self.call("org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus", "GetAddress").unpack()[0]
            except Exception:
                return None
        self.a11y = self.until(bus, 5, "the accessibility bus")
        self.spawn("accessibility-registry", "/usr/libexec/at-spi2-registryd")
        import fakes
        self.fakes = fakes.start()
        self.keyring(True)
        self.start_shell()

    def start_shell(self):
        w, h = self.cfg["size"]
        self.shell = self.spawn("shell", "gnome-shell", "--headless", "--no-x11", "--wayland-display", "wayland-drive",
                                "--virtual-monitor", f"{w}x{h}@{self.cfg['hz']}")
        self.env["WAYLAND_DISPLAY"] = "wayland-drive"
        def ready():
            if self.shell.poll() is not None:
                raise RuntimeError("GNOME Shell didn't start: see shell.log")
            try:
                return self.ask("ping")
            except Exception:
                return False
        self.until(ready, 40, "GNOME Shell")
        self.ask("overview", on=False)
        # The shell's own grumbles about where it finds itself.
        self.ask("quiet")

    # -- talking to things

    def until(self, f, seconds, what):
        end = time.time() + seconds
        while True:
            if v := f():
                return v
            if time.time() > end:
                raise RuntimeError(f"{what}: nothing after {seconds} s")
            time.sleep(0.05)

    def bus(self):
        from gi.repository import Gio
        return Gio.bus_get_sync(Gio.BusType.SESSION)

    def call(self, name, path, iface, method, args=None, timeout=10000):
        return self.bus().call_sync(name, path, iface, method, args, None, 0, timeout, None)

    def ask(self, do, **k):
        from gi.repository import GLib
        r = json.loads(self.call("eu.bradshaw.SeidrDrive", "/eu/bradshaw/SeidrDrive", "eu.bradshaw.SeidrDrive", "Do",
                                 GLib.Variant("(s)", (json.dumps({"do": do} | k),)), 20000).unpack()[0])
        if "error" in r:
            raise RuntimeError(r["error"])
        return r["ok"]

    def keyring(self, on):
        if on:
            p = self.spawn("keyring", "/usr/libexec/oo7-daemon", "--login", "--replace", stdin=subprocess.PIPE)
            p.stdin.write(b"seidr")
            p.stdin.close()
            self.keys = p
        elif getattr(self, "keys", None):
            self.keys.terminate()
            self.keys.wait()

    # -- the app

    def run(self, name, argv, appid=None, env=None, cwd=None, home=None):
        if (p := self.apps.get(name)) and p.poll() is None:
            raise RuntimeError(f"{name} is already running")
        e = self.env | (env or {})
        if home:                # a second copy of the app, as if on another computer
            h = os.path.join(self.d["home"], "homes", home)
            e |= {"HOME": h, "XDG_DATA_HOME": f"{h}/.local/share", "XDG_CONFIG_HOME": f"{h}/.config",
                  "XDG_CACHE_HOME": f"{h}/.cache", "XDG_STATE_HOME": f"{h}/.local/state"}
            os.makedirs(h, exist_ok=True)
        if appid:
            # GNOME only shows notifications from apps it knows.
            f = f"{self.d['home']}/.local/share/applications/{appid}.desktop"
            if not os.path.exists(f):
                write(f, f"[Desktop Entry]\nType=Application\nName={appid.split('.')[-1]}\nExec={argv[0]}\nIcon={appid}\nDBusActivatable=false\n")
                time.sleep(0.5)
        self.apps[name] = self.spawn(name, *argv, env=e, cwd=cwd)
        return self.apps[name].pid

    def app_state(self):
        return {n: ("running" if p.poll() is None else f"ended ({p.returncode})") for n, p in self.apps.items()}

    def end_app(self, name, sig=signal.SIGTERM):
        p = self.apps[name]
        if p.poll() is None:
            os.killpg(p.pid, sig)
            try:
                p.wait(5)
            except subprocess.TimeoutExpired:
                os.killpg(p.pid, signal.SIGKILL)
                p.wait()
        return p.returncode


def serve(session, sock):
    import verbs
    from gi.repository import GLib
    loop = GLib.MainLoop()
    v = verbs.Verbs(session, loop)
    lock = threading.Lock()

    def client(conn):
        with conn, conn.makefile("rwb") as f:
            for line in f:
                ask = json.loads(line)
                session.last = time.time()
                try:
                    with lock:
                        out = {"ok": v.do(ask["verb"], ask.get("args", {}))}
                except verbs.No as e:
                    out = {"error": str(e)}
                except Exception as e:
                    traceback.print_exc()
                    out = {"error": f"{type(e).__name__}: {e}"}
                session.last = time.time()
                try:
                    f.write(json.dumps(out).encode() + b"\n")
                    f.flush()
                except OSError:
                    return
                if ask["verb"] == "quit":
                    os._exit(0)

    def accept():
        while True:
            conn, _ = sock.accept()
            threading.Thread(target=client, args=(conn,), daemon=True).start()

    def idle():
        if time.time() - session.last > session.cfg["idle"]:
            print("nobody has asked for anything in a while: stopping", flush=True)
            os._exit(0)
        if session.shell.poll() is not None:
            print("GNOME Shell ended: stopping", flush=True)
            os._exit(1)
        return True

    threading.Thread(target=accept, daemon=True).start()
    GLib.timeout_add_seconds(5, idle)
    loop.run()


def main():
    become_init()
    global RUN
    cfg = json.load(open(sys.argv[1]))
    RUN = cfg["dirs"]["run"]
    sys.path.insert(0, HERE)
    ready = os.path.join(cfg["dirs"]["logs"], "ready")
    # Opened before the host is hidden, so drive.py can reach it from outside.
    sock = socket.socket(socket.AF_UNIX)
    sock.bind(cfg["socket"])
    sock.listen(16)
    try:
        s = Session(cfg)
        s.bring_up()
        write(ready + ".tmp", json.dumps({"ok": True}))
    except Exception as e:
        traceback.print_exc()
        write(ready + ".tmp", json.dumps({"error": f"{type(e).__name__}: {e} {getattr(e, 'stderr', '') or ''}"}))
        os.rename(ready + ".tmp", ready)
        os._exit(1)
    os.rename(ready + ".tmp", ready)
    serve(s, sock)


if __name__ == "__main__":
    main()
