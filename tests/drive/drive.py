#!/usr/bin/python3
"""Drives a GNOME app in a session of its own that nobody sees or hears. How to use it: docs/TESTING.md.

    drive.py NAME start [options] -- COMMAND…      drive.py NAME click "Play"      drive.py NAME stop

or from Python:

    from drive import Drive           # with tests/drive on sys.path
    with Drive("a5").start(["target/debug/seidr"], app_id="…") as d:
        d.click("Play"); d.wait("Pause"); d.shot("/tmp/x.png")
"""
import glob, json, os, re, socket, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
UID = os.getuid()
RUNS = f"/run/user/{UID}/seidr-drive"
KEPT = os.path.expanduser("~/.cache/seidr-linux/drive")


class DriveError(Exception):
    pass


def documents():
    """Luke's document portal mount. Without it his Flatpak apps don't start, so every session checks it left it alone."""
    return any(f" /run/user/{UID}/doc " in l for l in open("/proc/self/mountinfo"))


class Drive:
    def __init__(self, name):
        if not re.fullmatch(r"[a-z0-9][a-z0-9-]{0,30}", name):
            raise DriveError("a session's name is lowercase letters, digits and dashes, such as a5-check")
        self.name, self.base, self.kept = name, f"{RUNS}/{name}", f"{KEPT}/{name}"
        self.unit = f"seidr-drive-{name}"

    # -- starting and stopping

    def start(self, argv=None, app_id=None, size=(1280, 800), internet=False, animations=False, idle=7200, lang="en_GB.UTF-8",
              env=None, share_net=None, cwd=None, hz=60):
        if self.running():
            raise DriveError(f"{self.name} is already running: `drive.py {self.name} stop` first, or use a name of your own")
        self._sweep()
        there = documents()
        run, sysbus = f"{self.base}/run", f"{self.base}/sys"
        for d in (sysbus, f"{self.kept}/home", f"{self.kept}/logs"):
            os.makedirs(d, mode=0o700, exist_ok=True)
        if there:
            open(f"{self.kept}/logs/documents-mounted", "w").close()
        cfg = {"name": self.name, "socket": f"{self.base}/ctl", "size": size, "hz": hz, "internet": internet, "animations": animations,
               "idle": idle, "lang": lang, "cwd": cwd or os.getcwd(),
               "dirs": {"base": self.base, "run": run, "sysbus": sysbus, "home": f"{self.kept}/home", "logs": f"{self.kept}/logs",
                        "realhome": os.path.expanduser("~")}}
        if share_net:
            other = Drive(share_net)
            if not other.running():
                raise DriveError(f"{share_net} isn't running")
            cfg["with_pid"] = int(open(f"{other.base}/pid").read())
        with open(f"{self.base}/config.json", "w") as f:
            json.dump(cfg, f)
        # A unit of its own, so systemd ends every process and clears up even if this, or all of it, is killed.
        subprocess.run(["systemd-run", "--user", "--quiet", "--collect", f"--unit={self.unit}", "-p", "KillMode=control-group",
                        "-p", "TimeoutStopSec=3", "-p", "MemoryMax=4G", "-p", "OOMPolicy=kill", "-p", "OOMScoreAdjust=900",
                        "-p", f"StandardOutput=append:{self.kept}/logs/driver.log", "-p", f"StandardError=append:{self.kept}/logs/driver.log",
                        "-p", f"ExecStopPost=/usr/bin/python3 {HERE}/clean.py {self.name}", "--setenv=PATH=" + os.environ["PATH"],
                        sys.executable if sys.executable == "/usr/bin/python3" else "/usr/bin/python3",
                        os.path.abspath(__file__), "__outer", self.base], check=True)
        end = time.time() + 60
        while not os.path.exists(f"{self.kept}/logs/ready"):
            if time.time() > end or not self.running():
                self.stop()
                raise DriveError(f"it didn't start. {self.kept}/logs/driver.log ends:\n" + self._tail("driver"))
            time.sleep(0.05)
        if err := json.load(open(f"{self.kept}/logs/ready")).get("error"):
            self.stop()
            raise DriveError(f"{err}\nLogs: {self.kept}/logs")
        self._check_documents()
        if argv:
            self.run(argv, app_id=app_id, env=env, cwd=cwd)
        return self

    def _check_documents(self):
        if os.path.exists(f"{self.kept}/logs/documents-mounted") and not documents():
            raise DriveError(f"/run/user/{UID}/doc was mounted when this session began and isn't now. Luke's Flatpak "
                             "apps may not start: stop, and tell him or whoever started you. Don't mount or restart anything.")

    def _tail(self, log, n=15):
        try:
            return "".join(open(f"{self.kept}/logs/{log}.log", errors="replace").readlines()[-n:])
        except OSError:
            return "(no log)"

    def _sweep(self):
        """What an earlier session of this name left: its home if it couldn't be cleared, and its logs."""
        import clean
        try:
            clean.clean(self.name)
        except RuntimeError as e:
            raise DriveError(str(e))
        for f in glob.glob(f"{glob.escape(self.kept)}/logs/*"):
            os.unlink(f)

    def running(self):
        r = subprocess.run(["systemctl", "--user", "show", "-P", "ActiveState", self.unit], capture_output=True, text=True)
        return r.stdout.strip() in ("active", "activating", "deactivating")

    def stop(self):
        subprocess.run(["systemctl", "--user", "stop", self.unit], capture_output=True)
        self._check_documents()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.stop()

    # -- asking it for things

    def do(self, verb, timeout=120, **args):
        s = socket.socket(socket.AF_UNIX)
        s.settimeout(timeout)
        try:
            s.connect(f"{self.base}/ctl")
        except OSError:
            raise DriveError(f"there's no session called {self.name}: `drive.py {self.name} start -- COMMAND`")
        with s, s.makefile("rwb") as f:
            f.write(json.dumps({"verb": verb, "args": args}).encode() + b"\n")
            f.flush()
            line = f.readline()
        if not line:
            raise DriveError(f"the session ended. {self.kept}/logs/driver.log ends:\n" + self._tail("driver"))
        out = json.loads(line)
        if "error" in out:
            raise DriveError(out["error"])
        return out["ok"]

    def run(self, argv, app_id=None, env=None, cwd=None, name="app", home=None):
        return self.do("run", argv=list(argv), app_id=app_id, env=env or {}, cwd=cwd or os.getcwd(), name=name, home=home)

    def __getattr__(self, verb):
        """Every verb in verbs.py is a method here: d.click("Play"), d.wait("Pause", seconds=5)."""
        if verb.startswith("_"):
            raise AttributeError(verb)

        def call(*args, **kw):
            import cli
            return self.do(verb, **cli.bind(verb, args, kw))
        return call


def outer(base):
    """The unit's own process, outside the namespaces: makes them, then gives them a network."""
    cfg = json.load(open(f"{base}/config.json"))
    share = cfg.get("with_pid")
    inside = ["/usr/bin/python3", f"{HERE}/inside.py", f"{base}/config.json"]
    enter = ["nsenter", "-t", str(share), "-U", "-n", "--preserve-credentials"] if share else []
    un = subprocess.Popen(enter + ["unshare", "--user", "--map-current-user", "--keep-caps", *([] if share else ["--net"]), "--pid",
                                   "--ipc", "--mount", "--fork", "--kill-child", "--mount-proc", *inside])
    pid = None
    while pid is None and un.poll() is None:
        kids = open(f"/proc/{un.pid}/task/{un.pid}/children").read().split()
        pid = int(kids[0]) if kids else time.sleep(0.01)
    if pid is None:
        sys.exit(1)
    with open(f"{base}/pid", "w") as f:
        f.write(str(pid))
    if not share:
        # 10.77.0.1 in there is 127.0.0.1 out here. No ports are opened back the other way.
        subprocess.Popen(["pasta", "--config-net", "--foreground", "--quiet", "--no-netns-quit", "-4", "-I", "net0", "-a", "10.77.0.2", "-n", "24",
                          "-g", "10.77.0.1", "--map-host-loopback", "10.77.0.1", "--dns-forward", "10.77.0.3",
                          "-t", "none", "-u", "none", "-T", "none", "-U", "none", str(pid)])
    sys.exit(un.wait())


if __name__ == "__main__":
    if sys.argv[1:2] == ["__outer"]:
        outer(sys.argv[2])
    import cli
    cli.main(sys.argv[1:])
