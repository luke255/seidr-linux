# Records the headless monitor through mutter's ScreenCast, two pictures a second: what the compositor really shows.
import sys, gi, signal
gi.require_version('Gst', '1.0')
from gi.repository import Gst, Gio, GLib
Gst.init(None)
b = Gio.bus_get_sync(Gio.BusType.SESSION)
def call(path, iface, m, a, r=None):
    return b.call_sync('org.gnome.Mutter.ScreenCast', path, iface, m, a, None, 0, 5000, None)
I = 'org.gnome.Mutter.ScreenCast'
s = call('/org/gnome/Mutter/ScreenCast', I, 'CreateSession', GLib.Variant('(a{sv})', ({},)))[0]
st = call(s, I + '.Session', 'RecordMonitor', GLib.Variant('(sa{sv})', ('', {'cursor-mode': GLib.Variant('u', 0)})))[0]
loop = GLib.MainLoop(); pipe = None
def added(c, snd, p, i, sig, par):
    global pipe
    pipe = Gst.parse_launch(f'pipewiresrc path={par[0]} do-timestamp=true ! videorate ! video/x-raw,framerate=2/1 ! videoconvert ! pngenc compression-level=1 ! multifilesink location={sys.argv[1]}/%03d.png')
    bus = pipe.get_bus(); bus.add_signal_watch(); bus.connect('message::error', lambda b, m: print('cap', m.parse_error()))
    pipe.set_state(Gst.State.PLAYING)
b.signal_subscribe('org.gnome.Mutter.ScreenCast', I + '.Stream', 'PipeWireStreamAdded', st, None, 0, added)
call(s, I + '.Session', 'Start', None)
GLib.unix_signal_add(0, signal.SIGINT, loop.quit)
loop.run()
if pipe: pipe.set_state(Gst.State.NULL)
