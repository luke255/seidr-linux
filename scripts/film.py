#!/usr/bin/python3
"""Makes the README's pictures and the website's looping clips of the app: film.py [NAME…]

    film.py                 all of them: pictures into docs/screenshots, clips into build/film
    film.py --draft home    without encoding it, which is most of the time it takes

Needs the Android app's repo beside this one, whose music and made-up library these share (scripts/showcase there), podman,
and ffmpeg. Build first: SDK_ARGS=--env=SEIDR_PROFILE=release tools/sdk.sh cargo build -p seidr --features demo
"""
import argparse, json, os, re, shutil, socket, subprocess, sys, time, urllib.request
from datetime import date, timedelta
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tests/drive"))
from drive import Drive  # noqa: E402

ANDROID = Path(os.environ.get("SEIDR_ANDROID", Path.home() / "Documents/GitHub/seidr")) / "scripts/showcase/library.py"
MUSIC = Path(os.environ.get("SEIDR_SHOWCASE_MUSIC", Path.home() / ".local/share/seidr-clips/music.tar.xz"))
IMAGE = "docker.io/deluan/navidrome:latest"
OUT = ROOT / "build/film"
W, H = 1280, 760


def run(*cmd, **kw):
    r = subprocess.run([str(c) for c in cmd], capture_output=True, text=True, **kw)
    if r.returncode:
        sys.exit(f"film: {cmd[0]} failed: {r.stderr[-1500:]}")
    return r.stdout


class Server:
    """A Navidrome with the Android clips' music: silent files with real covers and names, all Creative Commons. Each film has one of
    its own, as it was when it was filled: what's played and opened is kept on the server, and would show in the next."""

    def __init__(self, name, data):
        self.box = f"seidr-film-{name}"
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            self.port = s.getsockname()[1]
        self.url = f"http://127.0.0.1:{self.port}"
        self.stop()
        run("podman", "run", "-d", "--rm", "--pull=never", "--name", self.box, "--security-opt", "label=disable",
            "-p", f"127.0.0.1:{self.port}:4533", "-v", f"{data}:/data", "-v", f"{OUT}/music:/music:ro", "-e", "ND_DEVAUTOCREATEADMINPASSWORD=demo",
            "-e", "ND_ENABLEEXTERNALSERVICES=false", "-e", "ND_ENABLEINSIGHTSCOLLECTOR=false", IMAGE)
        end = time.time() + 90
        while time.time() < end:
            time.sleep(0.3)
            try:
                r = json.load(urllib.request.urlopen(f"{self.url}/rest/getScanStatus.view?u=admin&p=demo&v=1.16.1&c=film&f=json", timeout=5))
            except OSError:
                continue
            s = r["subsonic-response"].get("scanStatus", {})
            if s.get("count", 0) and not s.get("scanning"):
                return
        self.stop()
        sys.exit("film: Navidrome found no music")

    def stop(self):
        subprocess.run(["podman", "rm", "-f", "-t", "3", self.box], capture_output=True)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.stop()


def fill():
    """The library they all begin with. A day old at most: Hot goes by when songs were played."""
    made = OUT / "clean/made"
    if made.is_file() and time.time() - made.stat().st_mtime < 86400:
        return
    for need in (ANDROID, MUSIC):
        if not need.is_file():
            sys.exit(f"film: {need} isn't there")
    if not (OUT / "music").is_dir():
        OUT.mkdir(parents=True, exist_ok=True)
        run("tar", "xJf", MUSIC, "-C", OUT)
    shutil.rmtree(OUT / "clean", ignore_errors=True)
    (OUT / "clean").mkdir()
    with Server("fill", OUT / "clean") as s:
        # Wrapped!'s year, as the Android ones work it out.
        run(sys.executable, ANDROID, s.url, OUT / "playlists.json", (date.today() - timedelta(days=31)).year, cwd=OUT)
    made.touch()


def signed_in(d, server, plays):
    d.start(["target/debug/seidr"], app_id="eu.bradshaw.Seidr.Devel", size=(1400, 900), animations=True, cwd=str(ROOT),
            hz=120,  # twice what's kept, or some of the frames come late
            **({"env": {"SEIDR_DEMO_PLAYS": "1"}} if plays else {}))
    d.look(scheme="dark")
    # Black behind the window's round corners, which the website rounds off.
    d.eval("const s = new Gio.Settings({schema_id: 'org.gnome.desktop.background'}); s.set_string('picture-uri', ''); "
           "s.set_string('picture-uri-dark', ''); s.set_string('primary-color', '#000000'); s.set_string('color-shading-type', 'solid')")
    d.wait("Log in", 20)
    d.click("Log in")
    d.wait("text box:Server URL")
    time.sleep(0.6)
    for box, text in (("Server URL", f"http://10.77.0.1:{server.port}"), ("Username", "demo"), ("Password", "demo")):
        d.click(f"text box:{box}")
        d.type(text)
    d.key("Return")
    d.wait("Library", 20)
    d.resize(W, H)
    time.sleep(2)


REST = "120,420"  # where the pointer waits: nothing there lights up under it


class Take:
    """One film being made. `at` waits for a moment of it; what's between two moments has to fit."""

    def __init__(self, d, name):
        self.d, self.path = d, OUT / f"{name}.raw.mkv"
        d.film(str(self.path))
        self.began = time.monotonic()

    def at(self, seconds):
        late = time.monotonic() - self.began - seconds
        if late > 0.02:
            print(f"  {self.path.stem}: {late:.2f} s late for {seconds}: give what's before it longer")
        time.sleep(max(0, -late))

    def end(self):
        self.d.film()
        return self


def play(d, playlist, song):
    d.click("Library")
    d.wait("tab:Playlists")
    d.click("tab:Playlists")
    time.sleep(0.8)
    d.scroll_to(f"list item:{playlist}", over="450,400")
    d.click(f"list item:{playlist}")
    time.sleep(1.2)
    d.scroll_to(song, over="960,500")
    d.double_click(song)
    d.wait("Pause")
    time.sleep(1)


def home(d):
    """A row of playlists turned and back, then down the page and up again."""
    d.click("Let's go")  # the year's invitation goes once it's been opened
    time.sleep(1.5)
    d.key("Escape")
    time.sleep(0.8)
    d.click("Back")
    time.sleep(0.8)
    play(d, "Focus Mix", "Fantasía")
    d.click("Home")
    time.sleep(1.5)
    d.glide(REST, 0.3)
    time.sleep(1.5)
    t = Take(d, "home")
    t.at(0.5); d.glide("Scroll forward#1", 0.8)
    t.at(1.5); d.press()
    t.at(3.0); d.glide("Scroll back#1", 0.3)
    t.at(3.5); d.press()
    t.at(4.7); d.glide("760,400", 0.6)
    t.at(5.5); d.flow(700, 1.2)
    t.at(7.6); d.flow(-700, 1.2)
    t.at(9.2); d.glide(REST, 0.8)
    t.at(11)
    return t.end(), 0.3, 10.8, 12


def album(d):
    """From one album to the next, each in its cover's colours."""
    play(d, "Focus Mix", "Fantasía")
    d.click("tab:Albums")
    time.sleep(1)
    d.scroll("450,400", 1)
    d.click("list item:Chillhop Essentials - Fall 2016#1")
    time.sleep(1.5)
    d.glide(REST, 0.3)
    time.sleep(1.5)
    t = Take(d, "album")
    t.at(0.5); d.glide("list item:Between two worlds#1@55%", 0.8)
    t.at(1.5); d.press()
    t.at(3.1); d.glide("960,450", 0.5)
    t.at(3.8); d.flow(420, 0.9)
    t.at(5.5); d.glide("list item:Chillhop Essentials - Spring 2016#1@55%", 0.6)
    t.at(6.3); d.press()
    t.at(8.1); d.glide("list item:Chillhop Essentials - Fall 2016#1@55%", 0.4)
    t.at(8.7); d.press()
    t.at(9.6); d.glide(REST, 0.8)
    t.at(12)
    return t.end(), 0.3, 11.7, 12


def lyrics(d):
    """A countdown, the lines that follow, and a click back to the countdown: a whole number of the wave's lengths long."""
    play(d, "Rock Favorites", "Balrog Boogie*")
    d.click("Now Playing: *")
    time.sleep(1.2)
    d.click("Lyrics")
    time.sleep(1)
    d.mpris("Seek", "66000000")
    d.glide("1000,620", 0.3)
    time.sleep(3)

    def note():
        """The last ♪ that's been: the ones above the middle."""
        return f"47,{max(y for y in map(int, re.findall(r'  38,(\d+) ', d.list('♪'))) if y < 270) + 23}"

    d.glide(note(), 0.7)
    d.press()
    clicked = time.monotonic()
    time.sleep(0.4)
    d.glide("1000,620", 0.7)
    time.sleep(LYRICS - 4.5 - (time.monotonic() - clicked))
    t = Take(d, "lyrics")
    first = clicked + LYRICS - t.began
    for click in (first + LYRICS * n for n in range(ROUNDS + 1)):
        t.at(click - 0.9); d.glide(note(), 0.7)
        t.at(click); d.press()
        t.at(click + 0.4); d.glide("1000,620", 0.7)
    t.at(first + LYRICS * ROUNDS + 12.5)
    return t.end(), first + 12, None, 0


def queue(d):
    """A song dragged up and back, then shuffled and put back in order."""
    play(d, "Focus Mix", "Point Pleasant")
    d.click("list item:Roadtrip")
    time.sleep(1.2)
    for n in (1, 3):
        d.right_click(f"960,{306 + 64 * n}")
        d.wait("menu item:Add to queue")
        d.click("menu item:Add to queue")
        time.sleep(0.8)
    d.click("Queue")
    time.sleep(1.5)
    d.glide("120,420", 0.3)
    time.sleep(3)
    t = Take(d, "queue")
    t.at(0.5); d.glide("Drag to reorder#6", 0.9)
    t.at(1.6); d.glide("Drag to reorder#3", 0.9, held=True)
    t.at(3.8); d.glide("Drag to reorder#6@50%,95%", 0.9, held=True)
    t.at(5.8); d.glide("Shuffle", 0.8)
    t.at(6.8); d.press()
    t.at(8.6); d.press()
    t.at(9.3); d.glide("120,420", 0.8)
    t.at(11.5)
    return t.end(), 0.3, 11.3, 12


def album_playing(d, album, song):
    d.click("Library")
    d.wait("tab:Albums")
    d.click("tab:Albums")
    time.sleep(1)
    d.scroll_to(f"list item:{album}#1", over="450,400")
    d.click(f"list item:{album}#1")
    time.sleep(1.5)
    d.double_click(song)
    d.wait("Pause")
    time.sleep(1)


def now_playing(d):
    album_playing(d, "Chillhop Essentials - Fall 2016", "Seasons")
    d.mpris("Seek", "100000000")
    d.click("Now Playing: *")
    d.glide("1000,620", 0.3)


def narrow(d):
    album_playing(d, "Chillhop Essentials - Spring 2016", "So In Love")
    d.resize(360, 720)
    d.glide("180,560", 0.3)
    d.flow(-700, 0.3)
    d.glide("80,30", 0.3)


def wrapped(d):
    """The year's top artists."""
    d.click("Let's go")
    time.sleep(1)
    for _ in range(4):
        d.key("Right")
        time.sleep(0.3)
    time.sleep(1.5)


LYRICS, ROUNDS = 16.0, 3  # seconds from click to click, and how often
SEAM = 8  # a loop jumps if its ends differ by this much more than the frames beside them
FILMS = {f.__name__: f for f in (home, album, lyrics, queue)}
STILLS = {f.__name__.replace("_", "-"): f for f in (now_playing, narrow, wrapped)}  # only pictures


def small(frame):
    from PIL import Image
    return Image.frombytes("RGB", (W, H), frame).resize((W // 4, H // 4), Image.BOX)


def change(a, b):
    from PIL import ImageChops
    return max(m for _, m in ImageChops.difference(a, b).getextrema())


def fit(path, began):
    """Where to cut something that never stands still. A click takes hold sooner or later, so of all the rounds, and a few frames either
    side of each, the start and end that are most alike: no fade needed."""
    times = json.loads(Path(f"{path}.json").read_text())
    src = subprocess.Popen(["ffmpeg", "-v", "error", "-i", path, "-f", "rawvideo", "-pix_fmt", "rgb24", "-"], stdout=subprocess.PIPE)
    starts = [began + LYRICS * n for n in range(ROUNDS + 1)]
    seen = {}
    for t in times:
        frame = src.stdout.read(W * H * 3)
        if frame and any(abs(t - s) < 0.25 for s in starts):
            seen[t] = small(frame)
    src.wait()
    def at(want):
        return seen[max(t for t in seen if t <= want)]
    best = min((change(at(a), at(b + k / 60)), abs(k), a, b + k / 60) for a, b in zip(starts, starts[1:]) for k in range(-12, 13))
    print(f"  {path.stem}: what would come after its end differs from its start by {best[0]} of 255")
    if best[0] > SEAM:
        sys.exit("film: it doesn't loop: try again")
    return best[2], best[3]


def loop(name, path, first, last, fade):
    """The frames from `first` to `last`, 60 a second, with the end faded into what came before the start."""
    times, n = json.loads(Path(f"{path}.json").read_text()), round((last - first) * 60)
    size = W * H * 3
    src = subprocess.Popen(["ffmpeg", "-v", "error", "-i", path, "-f", "rawvideo", "-pix_fmt", "rgb24", "-"], stdout=subprocess.PIPE,
                           stderr=subprocess.DEVNULL)
    out = OUT / f"{name}.mkv"
    dst = subprocess.Popen(["ffmpeg", "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{W}x{H}", "-r", "60", "-i", "-",
                            "-c:v", "ffv1", out], stdin=subprocess.PIPE)
    from PIL import Image
    at, now, lead, ends = -1, None, [], []
    for k in range(-fade, n):
        want = first + k / 60
        while at + 1 < len(times) and times[at + 1] <= want:
            now, at = src.stdout.read(size), at + 1
        frame = now
        if k < 0:
            lead.append(frame)
            continue
        if k >= n - fade:  # it runs into what led up to the first frame
            share = (k - (n - fade) + 1) / (fade + 1)
            a, b = (Image.frombytes("RGB", (W, H), f) for f in (frame, lead[k - (n - fade)]))
            frame = Image.blend(a, b, share).tobytes()
        if k < 4 or k >= n - 4:
            ends.append(frame)
        dst.stdin.write(frame)
    src.kill()
    dst.stdin.close()
    dst.wait()
    gaps = [b - a for a, b in zip(times, times[1:]) if first < a < last]
    jumps = sum(0.026 < g < 0.08 for g in gaps)
    tiny = [small(f) for f in ends]
    moves = [change(a, b) for a, b in zip(tiny, tiny[1:])]
    seam = change(tiny[-1], tiny[0])
    usual = max(moves[:3] + moves[4:])
    print(f"  {name}: {n} frames, {jumps} late; from the end to the start changes {seam} of 255, where one frame to the next does {usual}")
    # What `fit` cut is right already: its text moves a whole pixel now and then, and may at the join.
    if fade and seam > usual + SEAM:
        for side, f in (("start", ends[0]), ("end", ends[-1])):
            Image.frombytes("RGB", (W, H), f).save(OUT / f"{name}-{side}.png")
        sys.exit(f"film: {name} doesn't loop: see {name}-start.png and {name}-end.png")
    return out


def encode(name, src):
    """As the Android clips are: AV1, H.264 for what can't play that, and the first frame as a picture."""
    colour = ["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-color_range", "tv"]
    vf = "scale=out_color_matrix=bt709:out_range=tv,format="
    ff, to = ["ffmpeg", "-v", "error", "-y", "-i", str(src)], f"{OUT}/linux-{name}"
    jobs = [subprocess.Popen(c) for c in (
        [*ff, "-vf", vf + "yuv420p", *colour, "-c:v", "libx264", "-preset", "veryslow", "-crf", "20", "-movflags", "+faststart", f"{to}.mp4"],
        [*ff, "-vf", vf + "yuv420p10le", *colour, "-c:v", "libsvtav1", "-preset", "3", "-crf", "30", "-g", "600", "-movflags", "+faststart",
         f"{to}.av1.mp4"],
        [*ff, "-frames:v", "1", "-c:v", "libwebp", "-quality", "85", f"{to}.webp"])]
    if any([j.wait() for j in jobs]):
        sys.exit(f"film: {name} couldn't be encoded")


def still(d, name):
    """The README's picture, with nothing behind the window's round corners."""
    from PIL import Image, ImageDraw
    d.shot(str(OUT / f"{name}.png"))
    im = Image.open(OUT / f"{name}.png").convert("RGB")
    mask = Image.new("L", (im.width * 4, im.height * 4), 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, mask.width - 1, mask.height - 1), 15 * 4, 255)
    im.putalpha(mask.resize(im.size, Image.LANCZOS))
    im.save(ROOT / f"docs/screenshots/{name}.webp", quality=85, method=6)


def make(name, draft):
    data = OUT / f"{name}.data"
    shutil.rmtree(data, ignore_errors=True)
    shutil.copytree(OUT / "clean", data)
    with Server(name, data) as server, Drive(f"film-{name}") as d:
        signed_in(d, server, name == "lyrics")
        try:
            if name in STILLS:
                STILLS[name](d)
                time.sleep(2.5)
                return still(d, name)
            take, first, last, fade = FILMS[name](d)
            if name != "lyrics":  # which moves on
                time.sleep(2)
            still(d, name)
        except Exception:
            print(f"  {name}: how it looked: {d.shot(str(OUT / f'{name}-failed.png'))}")
            raise
    # The film's own clock starts when the recorder does.
    first, last = (take.began + first, take.began + last) if last else fit(take.path, take.began + first)
    src = loop(name, take.path, first, last, fade)
    if not draft:
        encode(name, src)


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("names", nargs="*")
    ap.add_argument("--draft", action="store_true", help="don't encode it")
    a = ap.parse_args()
    fill()
    for name in a.names or [*FILMS, *STILLS]:
        make(name, a.draft)
