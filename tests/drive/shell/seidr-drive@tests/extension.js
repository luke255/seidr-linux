// The shell's half of tests/drive: real input through mutter's virtual devices, screenshots, and what the
// shell knows about windows and notifications. Only ever loaded in the driver's own headless shell.
import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';
import St from 'gi://St';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const IFACE = `<node><interface name="eu.bradshaw.SeidrDrive">
  <method name="Do"><arg type="s" direction="in"/><arg type="s" direction="out"/></method>
</interface></node>`;

const now = () => GLib.get_monotonic_time();
const wins = () => global.get_window_actors().map(a => a.meta_window);
const find = id => {
    const w = wins().find(x => x.get_id() === id);
    if (!w)
        throw new Error(`no window ${id}`);
    return w;
};
const rect = r => [r.x, r.y, r.width, r.height];
const PLAIN = [Meta.WindowType.NORMAL, Meta.WindowType.DIALOG, Meta.WindowType.MODAL_DIALOG, Meta.WindowType.UTILITY];

// Everything the driver can ask for. Each takes the request and returns something JSON can hold.
const DO = {
    ping: () => 'pong',
    windows: () => wins().map(w => ({
        id: w.get_id(), title: w.get_title(), app: w.get_gtk_application_id() ?? w.get_wm_class(), pid: w.get_pid(),
        frame: rect(w.get_frame_rect()), buffer: rect(w.get_buffer_rect()),
        plain: PLAIN.includes(w.get_window_type()), parent: w.get_transient_for()?.get_id() ?? null,
        minimized: w.minimized, maximized: w.is_maximized(), fullscreen: w.is_fullscreen(), focused: w.has_focus(),
    })),
    resize: ({id, w, h}) => {
        const win = find(id);
        if (win.is_fullscreen())
            win.unmake_fullscreen();
        if (win.is_maximized())
            win.unmaximize();
        // All of it in sight, if there's room under the top bar.
        const f = win.get_frame_rect(), room = win.get_work_area_current_monitor();
        const into = (at, size, start, space) => Math.max(start, Math.min(at, start + space - size));
        win.move_resize_frame(true, into(f.x, w, room.x, room.width), into(f.y, h, room.y, room.height), w, h);
    },
    move: ({id, x, y}) => find(id).move_frame(true, x, y),
    minimize: ({id}) => find(id).minimize(),
    maximize: ({id, on}) => on ? find(id).maximize() : find(id).unmaximize(),
    fullscreen: ({id, on}) => on ? find(id).make_fullscreen() : find(id).unmake_fullscreen(),
    show: ({id}) => Main.activateWindow(find(id)),
    close: ({id}) => find(id).delete(global.get_current_time()),
    overview: ({on}) => on ? Main.overview.show() : Main.overview.hide(),
    lock: ({on}) => on ? Main.screenShield?.lock(false) : Main.screenShield?.deactivate(false),

    motion: ({x, y}) => dev.pointer.notify_absolute_motion(now(), x, y),
    button: ({button, down}) => dev.pointer.notify_button(now(), button,
        down ? Clutter.ButtonState.PRESSED : Clutter.ButtonState.RELEASED),
    // A mouse wheel's clicks, or a touchpad's glide.
    wheel: ({direction}) => dev.pointer.notify_discrete_scroll(now(), Clutter.ScrollDirection[direction], Clutter.ScrollSource.WHEEL),
    glide: ({dx, dy, end}) => dev.pointer.notify_scroll_continuous(now(), dx, dy, Clutter.ScrollSource.FINGER,
        end ? Clutter.ScrollFinishFlags.HORIZONTAL | Clutter.ScrollFinishFlags.VERTICAL : Clutter.ScrollFinishFlags.NONE),
    key: ({keyval, down}) => dev.keyboard.notify_keyval(now(), keyval, down ? Clutter.KeyState.PRESSED : Clutter.KeyState.RELEASED),
    touch: ({what, slot, x, y}) => {
        if (what === 'down')
            dev.touch.notify_touch_down(now(), slot, x, y);
        else if (what === 'move')
            dev.touch.notify_touch_motion(now(), slot, x, y);
        else
            dev.touch.notify_touch_up(now(), slot);
    },
    // As an on-screen keyboard or the emoji picker does it: through the text input protocol.
    commit: ({text}) => {
        if (!Main.inputMethod.currentFocus)
            throw new Error('no text field has the keyboard');
        Main.inputMethod.commit(text);
    },

    shot: async ({path}) => {
        const file = Gio.File.new_for_path(path);
        const stream = file.replace(null, false, Gio.FileCreateFlags.NONE, null);
        await new Shell.Screenshot().screenshot(false, stream);
        stream.close(null);
    },
    notifications: () => Main.messageTray.getSources().flatMap(s => s.notifications.map(n => ({
        source: s.title, title: n.title, body: n.body, urgency: n.urgency, resident: n.resident,
        buttons: n.actions.map(a => a.label), at: n.datetime?.to_unix() ?? null,
    }))),
    // Presses a notification itself (no button given), one of its buttons, or puts it away.
    notification: ({title, button, dismiss}) => {
        const n = Main.messageTray.getSources().flatMap(s => s.notifications).find(x => x.title === title);
        if (!n)
            throw new Error(`no notification "${title}"`);
        if (dismiss)
            n.destroy();
        else if (button) {
            const a = n.actions.find(x => x.label === button);
            if (!a)
                throw new Error(`no button "${button}"`);
            a.activate();
        } else
            n.activate();
    },
    clipboard: ({text}) => {
        const c = St.Clipboard.get_default(), type = St.ClipboardType.CLIPBOARD;
        if (text !== undefined) {
            c.set_text(type, text);
            return null;
        }
        return new Promise(done => c.get_text(type, (_, t) => done({types: c.get_mimetypes(type), text: t})));
    },
    quiet: () => Main.messageTray.getSources().forEach(s => s.destroy()),
    eval: async ({js}) => {
        const F = Object.getPrototypeOf(async function () {}).constructor;
        return await new F('Main', 'Meta', 'Shell', 'Clutter', 'Gio', 'GLib', js)(Main, Meta, Shell, Clutter, Gio, GLib) ?? null;
    },
};

let dev = null;

export default class SeidrDrive extends Extension {
    enable() {
        const seat = global.stage.context.get_backend().get_default_seat();
        dev = {
            pointer: seat.create_virtual_device(Clutter.InputDeviceType.POINTER_DEVICE),
            keyboard: seat.create_virtual_device(Clutter.InputDeviceType.KEYBOARD_DEVICE),
            touch: seat.create_virtual_device(Clutter.InputDeviceType.TOUCHSCREEN_DEVICE),
        };
        this._object = Gio.DBusExportedObject.wrapJSObject(IFACE, {
            DoAsync: async ([text], call) => {
                let out;
                try {
                    const ask = JSON.parse(text);
                    out = {ok: await DO[ask.do](ask) ?? null};
                } catch (e) {
                    out = {error: `${e.message ?? e}`};
                }
                call.return_value(new GLib.Variant('(s)', [JSON.stringify(out)]));
            },
        });
        this._object.export(Gio.DBus.session, '/eu/bradshaw/SeidrDrive');
        this._name = Gio.bus_own_name(Gio.BusType.SESSION, 'eu.bradshaw.SeidrDrive', Gio.BusNameOwnerFlags.NONE, null, null, null);
    }

    disable() {
        Gio.bus_unown_name(this._name);
        this._object.unexport();
        dev = null;
    }
}
