#!/usr/bin/python3
"""Films part of the hidden session's screen: recorder.py X Y WIDTH HEIGHT OUT.mkv HZ. Started and ended by verbs.py's `film`.

GNOME Shell only sends a frame when something changed, so OUT.mkv has the frames as they came and OUT.mkv.json when each did,
on the clock time.monotonic() reads.
"""
import json, queue, signal, subprocess, sys, threading, time

import gi
gi.require_version("Gst", "1.0")
gi.require_version("GstApp", "1.0")
from gi.repository import Gio, GLib, Gst, GstApp  # noqa: F401 (GstApp gives the sink its methods)

x, y, w, h = map(int, sys.argv[1:5])
out = sys.argv[5]
Gst.init(None)
bus, loop = Gio.bus_get_sync(Gio.BusType.SESSION), GLib.MainLoop()
MUTTER = "org.gnome.Mutter.ScreenCast"


def call(path, iface, method, args=None):
    return bus.call_sync(MUTTER, path, f"{MUTTER}{iface}", method, args, None, 0, 10000, None).unpack()


ffmpeg = subprocess.Popen(["ffmpeg", "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "bgr0", "-s", f"{w}x{h}", "-r", "120", "-i", "-",
                           "-c:v", "libx264rgb", "-preset", "ultrafast", "-qp", "0", out], stdin=subprocess.PIPE, start_new_session=True)
frames, times = queue.Queue(), []


def write():
    while (data := frames.get()) is not None:
        ffmpeg.stdin.write(data)
    ffmpeg.stdin.close()


writer = threading.Thread(target=write)
writer.start()


def frame(sink):
    now = time.monotonic()
    sample = sink.emit("pull-sample")
    data = sample.get_buffer()
    if data.get_size() < w * h * 4:  # only the pointer's news
        return Gst.FlowReturn.OK
    # Steadier than when it got here.
    clock = pipe.get_clock()
    late = clock.get_time() - pipe.get_base_time() - data.pts if clock and data.pts != Gst.CLOCK_TIME_NONE else 0
    times.append(now - late / 1e9)
    frames.put(data.extract_dup(0, w * h * 4))
    return Gst.FlowReturn.OK


pipe = None


def sized(pad, info):
    event = info.get_event()
    if event.type == Gst.EventType.CAPS:
        caps, crop = event.parse_caps().get_structure(0), pipe.get_by_name("crop")
        for side, by in (("left", x), ("top", y), ("right", caps.get_value("width") - x - w), ("bottom", caps.get_value("height") - y - h)):
            crop.set_property(side, by)
    return Gst.PadProbeReturn.OK


def ready(_bus, _from, _path, _iface, _signal, args):
    global pipe
    pipe = Gst.parse_launch(f"pipewiresrc path={args.unpack()[0]} do-timestamp=true ! video/x-raw,max-framerate={sys.argv[6]}/1 "
                            f"! videoconvert ! video/x-raw,format=BGRx ! videocrop name=crop ! appsink name=sink emit-signals=true sync=false")
    # All of the screen, cut down here: Mutter never sends just a part of it more than 60 times a second.
    pipe.get_by_name("crop").get_static_pad("sink").add_probe(Gst.PadProbeType.EVENT_DOWNSTREAM, sized)
    pipe.get_by_name("sink").connect("new-sample", frame)
    pipe.set_state(Gst.State.PLAYING)


def finish(*_):
    pipe.set_state(Gst.State.NULL)
    loop.quit()
    return False


session, = call("/org/gnome/Mutter/ScreenCast", "", "CreateSession", GLib.Variant("(a{sv})", ({},)))
stream, = call(session, ".Session", "RecordMonitor", GLib.Variant("(sa{sv})", ("Meta-0", {"cursor-mode": GLib.Variant("u", 1)})))
bus.signal_subscribe(MUTTER, f"{MUTTER}.Stream", "PipeWireStreamAdded", stream, None, 0, ready)
call(session, ".Session", "Start")
GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signal.SIGTERM, finish)
loop.run()
frames.put(None)
writer.join()
if ffmpeg.wait():
    sys.exit("ffmpeg failed")
json.dump(times, open(out + ".json", "w"))
