#!/usr/bin/python3
"""Presses everything in the sample app and checks what it says happened. With a folder named, leaves before and after pictures.

    tests/drive/sample/prove.py [FOLDER]
"""
import os, sys, tempfile, time
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))
from drive import Drive, DriveError
from PIL import Image

out = os.path.abspath(sys.argv[1]) if len(sys.argv) > 1 else tempfile.mkdtemp(prefix="prove-")
os.makedirs(out, exist_ok=True)
d = Drive(f"prove-{os.getpid()}")
bad = []


def check(name, act, want, there=None):
    """Picture, act, picture; then `want` has to be on screen (or `there()` true)."""
    d.shot(f"{out}/before.png")
    try:
        act()
        ok = there() if there else d.wait(want, seconds=3)
    except DriveError as e:
        ok, want = False, str(e).splitlines()[0]
    d.shot(f"{out}/after.png")
    a, b = Image.open(f"{out}/before.png"), Image.open(f"{out}/after.png")
    both = Image.new("RGB", (a.width + b.width + 10, max(a.height, b.height)), "magenta")
    both.paste(a, (0, 0)), both.paste(b, (a.width + 10, 0))
    both.save(f"{out}/{name}.png")
    print("ok  " if ok else "FAIL", name, "" if ok else f": {want}; {d.list('Last:')}", flush=True)
    if not ok:
        bad.append(name)


def soon(true, seconds=8):
    end = time.time() + seconds
    while not (ok := true()) and time.time() < end:
        time.sleep(0.1)
    return ok


with d:
    d.start([f"{HERE}/sample.py"], app_id="eu.bradshaw.SeidrDriveSample")
    d.wait("Play")
    check("click", lambda: d.click("Play"), "Last: playing")
    check("sound", lambda: None, "", lambda: (h := d.hear(1))["hz"] == 440 and h["longest_silence_ms"] < 5)
    check("mpris", lambda: d.mpris("PlayPause"), "Last: paused", lambda: d.mpris()["PlaybackStatus"] == "Paused" and d.has("Last: paused"))
    check("mpris-volume", lambda: d.mpris("Volume", "0.5"), "Last: volume 0.50")
    check("double-click", lambda: d.double_click("Song 2"), "Last: double click on Song 2", lambda: "double click on Song 2" in d.do("run_log"))
    check("right-click", lambda: d.right_click("Song 3"), "Go to album")
    check("menu", lambda: d.click("Go to album"), "Last: menu Go to album")
    check("long-press", lambda: d.long_press("Song 4"), "Last: long press on Song 4")
    check("escape", lambda: d.key("Escape"), "", lambda: not d.has("Go to album"))
    check("touch-tap", lambda: d.tap("Song 5"), "Last: opened Song 5")
    check("touch-hold", lambda: d.tap("Song 6", hold=0.9), "Last: long press on Song 6")
    d.key("Escape")
    check("wheel", lambda: d.scroll("Song 4", 3), "Song 11")
    check("wheel-back", lambda: d.scroll("Song 6", -9), "Song 1")
    check("touchpad", lambda: d.scroll("Song 4", 5, touchpad=True), "", lambda: not d.has("Song 1"))
    check("touch-swipe", lambda: d.swipe("300,300", "300,600"), "Song 7")
    check("scroll-to", lambda: d.scroll_to("Song 30"), "Song 30")
    d.scroll_to("Song 1")
    d.scroll("Song 1", -5)
    check("drag-drop", lambda: d.drag("Song 1", "Song 4"), "Last: dropped Song 1 on Song 4")
    check("slider", lambda: d.drag("Seek@2%", "Seek@50%"), "Last: seek *", lambda: 45 < float(d.list("slider").split("'")[1]) < 55)
    d.click("Search box")
    check("type", lambda: d.type("Smörgås é 你好 🎵 (it's \"50%\") A_b"), "Last: typed Smörgås é 你好 🎵 (it's \"50%\") A_b")
    check("keys", lambda: d.key("ctrl+a", "BackSpace", "o", "k", "Return"), "Last: entered ok")
    before = d.list("slider")
    check("tab-arrows", lambda: d.key("Tab", "Right", "Right"), "", lambda: d.list("slider").split("'")[1] == f"{float(before.split(chr(39))[1]) + 2:g}")
    check("ask", lambda: d.click("Ask"), "Delete playlist?")
    check("dialog", lambda: d.click("Delete"), "Last: answered delete")
    check("notify", lambda: d.click("Notify"), "", lambda: soon(lambda: any(n["title"] == "New music" and n["body"] == "Åsa added a song" for n in d.notifications())))
    d.shot(f"{out}/notification-screen.png", screen=True)
    check("notify-button", lambda: d.notification("New music", button="Listen"), "Last: notification Listen")
    d.click("Notify")
    check("notify-press", lambda: d.click("shell:New music"), "Last: notification itself")
    check("phone", lambda: d.phone(), "Narrow layout")
    check("wide", lambda: d.resize(1000, 600), "Wide layout")
    check("dark", lambda: d.look(scheme="dark"), "", lambda: sum(Image.open(f"{d.shot(f'{out}/x.png').split(' ')[0]}").getpixel((5, 300))) < 200)
    check("light", lambda: d.look(scheme="light"), "", lambda: sum(Image.open(f"{d.shot(f'{out}/x.png').split(' ')[0]}").getpixel((5, 300))) > 600)
    check("big-text", lambda: d.look(text=1.5), "", lambda: d.has("Play"))
    d.look(text=1)
    check("offline", d.offline, "Network off")
    check("online", d.online, "Network on")
    check("metered", d.metered, "Network on, metered")
    d.window("minimize")
    ok = soon(lambda: "suspended True" in d.do("run_log"))       # GNOME waits about 3 s before it says so
    print("ok  " if ok else "FAIL", "minimise suspends the window")
    bad += [] if ok else ["minimize"]
    d.window("show")
    check("maximise", lambda: d.window("maximize"), "", lambda: d.windows()[0]["maximized"])
if not bad:
    for f in os.listdir(f"{d.kept}/logs"):
        os.unlink(f"{d.kept}/logs/{f}")
    os.rmdir(f"{d.kept}/logs")
    os.rmdir(d.kept)
print(f"{len(bad)} failed: {bad}" if bad else "all passed", "- pictures in", out)
sys.exit(bool(bad))
