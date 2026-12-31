#!/usr/bin/python3
"""A throwaway Navidrome with made-up music, and a proxy in front that can misbehave. How to use it: docs/TESTING.md.

nd.py NAME start [--port N]         a fresh one; prints its address
nd.py NAME stop                     ends it and wipes everything it had
nd.py NAME info                     addresses, accounts, folders
nd.py NAME fault                    what's wrong with it now
nd.py NAME fault ok                 nothing any more
nd.py NAME fault delay 2000         every reply 2 s late
nd.py NAME fault status 503         that instead of a reply (502, 504, 500, 401…)
nd.py NAME fault refuse             nothing's listening, and open connections drop
nd.py NAME fault hang               it takes the request and never answers
nd.py NAME fault stall 200000       a stream stops after so many bytes, still connected, until `fault ok`
nd.py NAME fault cut 200000         the connection breaks after so many bytes
nd.py NAME fault truncate 0.5       half a reply that claims to be all of it
nd.py NAME fault slow 64            64 kbit/s
nd.py NAME fault sounds             not a fault: it can say which songs sound alike, for song radio and journeys
      --match REGEX                 only requests whose path or fields fit, such as getPlaylist or 'stream.*id=abc'
      --times N                     only the next N of them
      --also                        as well as what's wrong already
nd.py NAME requests [--match REGEX] [--clear]     what's been asked of it, newest last
nd.py NAME song "Title"             its id, file, note and the rest
nd.py NAME remove "Title"           takes the song's file out of the library, and scans
nd.py NAME put-back "Title"         and back in
nd.py NAME listen USER "Title"      someone else starts listening (Listening now); `listen USER stop` ends it
nd.py NAME call USER METHOD [k=v…]  a Subsonic call as that person, answer in JSON
nd.py list
"""
import json, os, re, shutil, socket, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path[:0] = [HERE, os.path.join(os.path.dirname(HERE), "drive")]
IMAGE = "docker.io/deluan/navidrome@sha256:3df0fca81d2b81d3ccff31ab654dff091f87925aaf88ff1724fc4a6baed2e04f"      # 0.66.0
ROOT = os.path.expanduser("~/.cache/seidr-linux/test-server")


def podman(*a, check=True):
    r = subprocess.run(["podman", *a], capture_output=True, text=True)
    if check and r.returncode:
        raise SystemExit(f"podman {a[0]}: {r.stderr.strip()}")
    return r.stdout.strip()


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Server:
    def __init__(self, name):
        if not re.fullmatch(r"[a-z0-9][a-z0-9-]{0,30}", name):
            raise SystemExit("a server's name is lowercase letters, digits and dashes, such as a5-check")
        self.name, self.dir, self.box = name, f"{ROOT}/{name}", f"seidr-test-nd-{name}"
        self.unit = f"seidr-test-proxy-{name}"

    @property
    def info(self):
        try:
            return json.load(open(f"{self.dir}/info.json"))
        except OSError:
            raise SystemExit(f"there's no server called {self.name}: nd.py {self.name} start")

    def start(self, port=None):
        import fill, music
        if os.path.exists(f"{self.dir}/info.json"):
            raise SystemExit(f"{self.name} is already there: `nd.py {self.name} stop` first, or use a name of your own")
        self.stop()
        made = music.build()
        os.makedirs(self.dir)
        # Its own copy, so songs can be taken away. On btrfs it takes no room.
        subprocess.run(["cp", "-a", "--reflink=auto", f"{made}/music", f"{self.dir}/music"], check=True)
        songs = json.load(open(f"{made}/catalog.json"))
        behind, port = free_port(), port or free_port()
        self.write("faults.json", [])
        try:
            podman("run", "-d", "--name", self.box, "--label", "seidr-test=1", "--security-opt", "label=disable", "--memory", "1g",
                   "-p", f"127.0.0.1:{behind}:4533", "-v", f"{self.box}:/data", "-v", f"{self.dir}/music:/music:ro",
                   "-e", "ND_ENABLEINSIGHTSCOLLECTOR=false", "-e", "ND_ENABLEEXTERNALSERVICES=false", "-e", "ND_LOGLEVEL=info",
                   "-e", "ND_RECENTLYADDEDBYMODTIME=true", "-e", "ND_AUTHREQUESTLIMIT=200", "-e", "ND_SCANNER_SCHEDULE=0", "-e", "ND_SCANNER_WATCHERWAIT=0", IMAGE)
            subprocess.run(["systemd-run", "--user", "--quiet", "--collect", f"--unit={self.unit}", sys.executable, f"{HERE}/proxy.py",
                            self.dir, str(port), str(behind)], check=True)
            base = f"http://127.0.0.1:{behind}"
            for _ in range(200):
                try:
                    fill.Api(base, "admin").http("/ping")
                    break
                except OSError:
                    time.sleep(0.1)
            else:
                raise RuntimeError("Navidrome never answered:\n" + podman("logs", "--tail", "20", self.box, check=False))
            filled = fill.fill(base, songs)
        except BaseException:
            self.stop()
            raise
        self.write("songs.json", songs)
        self.write("info.json", {"url": f"http://127.0.0.1:{port}", "url_in_drive": f"http://10.77.0.1:{port}", "behind": base,
                                 "password": fill.PASSWORD, "users": [u[0] for u in fill.USERS], "folder": self.dir, **filled})
        return self.info

    def write(self, file, what):
        with open(f"{self.dir}/{file}.new", "w") as f:
            json.dump(what, f, ensure_ascii=False, indent=1)
        os.replace(f"{self.dir}/{file}.new", f"{self.dir}/{file}")

    def stop(self):
        subprocess.run(["systemctl", "--user", "stop", self.unit], capture_output=True)
        podman("rm", "-f", "-t", "2", "-i", self.box, check=False)
        podman("volume", "rm", "-f", self.box, check=False)
        import clean
        for leaf in ("music", "away"):
            clean.delete(f"{self.dir}/{leaf}", ROOT, leaf)
        for f in ("info.json", "songs.json", "faults.json", "requests.log", "info.json.new", "songs.json.new", "faults.json.new"):
            if os.path.exists(f"{self.dir}/{f}"):
                os.unlink(f"{self.dir}/{f}")
        if os.path.isdir(self.dir):
            os.rmdir(self.dir)

    def fault(self, what="", value=None, match=None, times=None, also=False):
        now = json.load(open(f"{self.dir}/faults.json")) if self.info else []
        if not what:
            return now
        field = {"delay": ("ms", int), "status": ("code", int), "stall": ("after", int), "cut": ("after", int), "truncate": ("part", float),
                 "slow": ("kbps", float), "refuse": None, "hang": None, "sounds": None}
        if what != "ok":
            if what not in field:
                raise SystemExit(f"it can't {what}. It can: {', '.join(field)}, ok")
            f = {"what": what}
            if field[what] and value is not None:
                f[field[what][0]] = field[what][1](value)
            elif what in ("delay", "status", "slow"):
                raise SystemExit(f"{what} needs a number")
            f |= {k: v for k, v in (("match", match), ("times", times)) if v is not None}
        self.write("faults.json", [] if what == "ok" else (now if also else []) + [f])
        time.sleep(0.15)

    def requests(self, match="", clear=False):
        path = f"{self.dir}/requests.log"
        out = []
        for l in open(path) if os.path.exists(path) else []:
            r = json.loads(l)
            ask = " ".join(f"{k}={v}" for k, v in r["ask"] if k not in ("v", "f", "c", "t", "s", "p"))
            text = (f"{time.strftime('%H:%M:%S', time.localtime(r['at']))} {r['method']} {r['path']} {ask}" + (f" [{r['range']}]" if r["range"] else "") +
                    f" -> {r['status']} {r['bytes']} B in {r['ms']} ms" + (f" ({', '.join(r['fault'])})" if r["fault"] else ""))
            if re.search(match, text):
                out.append(text)
        if clear:
            os.truncate(path, 0)
        return out

    def songs(self):
        self.info
        return json.load(open(f"{self.dir}/songs.json"))

    def song(self, title):
        hits = [s for s in self.songs() if s["title"].casefold() == title.casefold() or s["id"] == title]
        if not hits:
            raise SystemExit(f'no song is called "{title}"')
        return hits[0]

    def api(self, user):
        import fill
        return fill.Api(self.info["behind"], user)

    def scan(self):
        a = self.api("admin")
        a.sub("startScan", fullScan="true")
        time.sleep(0.3)
        a.scanned(0)

    def remove(self, title, back=False):
        s = self.song(title)
        a, b = f"{self.dir}/music/{s['path']}", f"{self.dir}/away/{s['path']}"
        if back:
            a, b = b, a
        os.makedirs(os.path.dirname(b), exist_ok=True)
        os.rename(a, b)
        self.scan()

    def listen(self, user, title):
        a, now = self.api(user), int(time.time() * 1000)
        mine = next((p for p in a.sub("getPlaylists")["playlists"].get("playlist", []) if p["name"] == "Seidr: Listening" and p["owner"] == user), None)
        id = mine["id"] if mine else a.playlist("Seidr: Listening", public=True)
        d = {"n": f"{user}'s phone", "k": "phone", "st": "stop", "at": now, "u": now}
        if title != "stop":
            s = self.song(title)
            d |= {"s": s["id"], "st": "play", "pos": 0, "u": now + s["seconds"] * 1000 + 60000}
        a.sub("updatePlaylist", playlistId=id, comment=json.dumps({"v": 1, "devices": {"0b1d6a52-0000-4000-8000-00000000b001": d}}, ensure_ascii=False))
        a.sub("setRating", id=id, rating=0)      # which makes the server tell every open app


def main(w):
    if not w or w[0] in ("-h", "--help", "help"):
        return print(__doc__)
    if w[0] == "list":
        for n in sorted(os.listdir(ROOT)) if os.path.isdir(ROOT) else []:
            print(n, Server(n).info["url"] if os.path.exists(f"{ROOT}/{n}/info.json") else "left over: stop it")
        return
    opt = {}
    rest = []
    w = list(w)
    while w:
        x = w.pop(0)
        if x in ("--also", "--clear"):
            opt[x[2:]] = True
        elif x in ("--match", "--times", "--port"):
            v = w.pop(0)
            opt[x[2:]] = v if x == "--match" else int(v)
        else:
            rest.append(x)
    s, verb, args = Server(rest[0]), (rest[1:] or ["info"])[0], rest[2:]
    if verb in ("fault", "requests", "song", "remove", "put-back", "listen", "call"):
        s.info
    out = {"start": lambda: s.start(**opt), "stop": s.stop, "info": lambda: s.info, "fault": lambda: s.fault(*args, **opt),
           "requests": lambda: s.requests(**opt), "song": lambda: s.song(*args), "remove": lambda: s.remove(*args),
           "put-back": lambda: s.remove(*args, back=True), "listen": lambda: s.listen(*args),
           "call": lambda: s.api(args[0]).sub(args[1], **dict(a.split("=", 1) for a in args[2:]))}.get(verb, lambda: sys.exit(__doc__))()
    if verb in ("start", "info"):
        out = {k: v for k, v in out.items() if k not in ("hot", "rediscover")}
    if isinstance(out, list) and verb == "requests":
        print("\n".join(out))
    elif out is not None:
        print(json.dumps(out, ensure_ascii=False, indent=1))


if __name__ == "__main__":
    main(sys.argv[1:])
