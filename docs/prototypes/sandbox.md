# What a Flatpak lets us do (S0 items 3, 4 and 5)

Tried on 24 December 2026 on Luke's laptop: Bluefin (Fedora 45), GNOME 51.1, Flatpak 1.18.6, BlueZ 5.88, portal 1.22.1. The probe
(`prototypes/sandbox`) ran as an installed `--user` Flatpak, `eu.bradshaw.SeidrProbe`, on org.gnome.Platform//51.
**Nothing here sinks the plan.** Everything asked for works inside the sandbox except a real Bluetooth line to a phone, which needs one.

## Recommended permissions

| Permission | Why |
| --- | --- |
| `--share=network` | Server, Connect, mDNS, Cast relay. Bluetooth sockets need it too, and so does the metered flag |
| `--allow=bluetooth` | Without it `socket(AF_BLUETOOTH)` fails with EAFNOSUPPORT. It needs `--share=network` as well: either alone fails the same way |
| `--system-talk-name=org.bluez` | Adverts, scanning, adapter state. No portal does this |
| `--system-talk-name=org.freedesktop.login1` | `PrepareForSleep` and a delay lock, to say goodbye before suspend. Leave it out if we settle for noticing the clock jump on waking |
| `--socket=wayland`, `--socket=fallback-x11`, `--share=ipc`, `--device=dri` | The window. X11 wasn't tried |
| `--socket=pulseaudio` | Sound. Not tried here |

**Not needed:** Avahi, `org.freedesktop.secrets`, `--own-name` for MPRIS, NetworkManager, `hostname1` (the plain hostname is
readable; the "pretty" name wasn't looked at), GNOME's session manager. This exact list was installed as the app's own metadata and
the Bluetooth, sleep, network and mDNS probes run again with no extra flags.

## What was tried

"Real" is Luke's session or system bus. "Headless" is GNOME Shell 51 with its own runtime folder, buses, portals and keyring.
"VM" is Fedora 45 with this laptop's kernel, BlueZ 5.88 and two virtual adapters (`btvirt`); the probe ran there as a plain program.

| Thing | Works? | Permission | How proved |
| --- | --- | --- | --- |
| L2CAP socket: create, bind, listen, read the number | Yes | `--allow=bluetooth` + `--share=network` | Real, all four combinations. Number 0x80, so it fits Android's one byte; a second listener got 0x81 |
| Advert | Yes | `org.bluez` | Real: BlueZ went from 0 to 1 instance and back, with bluer and with zbus |
| Advert's shape | Matches Android's | - | VM, btmon: old-style ADV_IND, exactly 31 bytes: flags, 128-bit service data, our 10 bytes. BlueZ adds nothing |
| Scan | Yes | `org.bluez` | Real: 33 devices in 6 s with bluer, 11 new ones in 6 s with zbus; stopped again after |
| L2CAP client | Reaches the kernel | as the socket | Real: our own address gives EHOSTUNREACH, so nothing went on the air |
| Advert, scan, connect, 100 KB each way, no pairing | Yes | - | VM: security low, not paired, no pairing traffic, MTU 672 both ways |
| Connecting while still scanning | Yes | - | VM only. Real adapters may differ |
| mDNS with `mdns-sd` | Yes, beside Avahi | `--share=network` | Real: each saw the other's `_seidrprobe._tcp`, with Avahi holding 5353 throughout |
| mDNS through Avahi | Yes | `--system-talk-name=org.freedesktop.Avahi` | Real. Works even without `--share=network` |
| Network change (`mdns-sd`) | Yes | - | Sandbox in a private network: new address, link gone, new link, each noticed within 2 s here (it checks every 5 s) |
| Listening TCP port | Yes | `--share=network` | Real: reached from the laptop's own address and from a Docker container. See Firewall |
| Window closed, still running | Yes | none | Headless: `hold()`, window closed, MPRIS still there |
| Background portal, status line | Yes, no question asked | none | Headless |
| GNOME's Background Apps | Yes | none | Headless, screenshot: name, icon, our status line and a close button. Listed within about 5 s |
| Ended from there | Yes | none | Headless: it calls our `app.quit` action; with no such action it runs `flatpak kill`, with no clean-up |
| Start at login | File written | none | Headless: `flatpak run --command=… app --background`. Started by hand that way, no window. A real login wasn't tried |
| MPRIS and GNOME's media controls | Yes | none | Headless, screenshot: title, artist, cover, buttons |
| Inhibit suspend | Yes | none | Real: GNOME listed it with our reason; gone after closing, and after killing the app |
| `PrepareForSleep`, delay lock | Yes | `login1` | Real: lock taken and listed. The signal came from a pretend login1, through Flatpak's own proxy; the laptop wasn't suspended |
| Metered flag | Yes | `--share=network` | Real: false. Turning true: from a pretend NetworkManager |
| Keyring (Secret portal + oo7) | Yes | none | Headless: stored, read back, locked, cancelled, unlocked, keyring replaced |

## Library picks

- **Bluetooth: bluer for adverts, scanning and accepting; our own ~20-line connect.** `Socket::connect` in bluer 0.17.4 said ok after
  22 µs with nothing connected, and `send_mtu` then gave ENOTCONN. By reading, tokio still holds "writable" from before the
  connect. A blocking `connect` on a thread, with `SO_SNDTIMEO` as the time limit, handed to `l2cap::Stream::from_raw_fd`, worked
  every time (`src/bin/pair.rs`). zbus plus raw sockets works just as well: the price of bluer is libdbus and a second D-Bus
  library, the price of zbus is about 100 lines of ours. If we want one D-Bus library, zbus is a fair choice.
- **mDNS: `mdns-sd`.** No permission and no daemon to depend on, and it survived every network change. Avahi would cover odd network set-ups
  for free but costs a permission, and we'd have to register again whenever its daemon restarts.
- **D-Bus and portals: zbus 6 and ashpd 0.14**, with GIO for the metered flag. **Secrets: oo7 0.7, `Keyring::sandboxed()`.**

## Closing the window and MPRIS

- Export `app.quit`, or GNOME kills us and guests in a shared queue never hear goodbye.
- **`RequestBackground` with autostart false deletes the login file.** Always send the switch's real value, never a default.
- If the user has refused background running, the request returns `Cancelled` and the app was gone within 5 s, with no shutdown.
  So finish saving before asking, and never ask with unsaved work.
- The status line is refused over 96 characters: shorten it by characters.
- The MPRIS name must be `org.mpris.MediaPlayer2.eu.bradshaw.…`, our app id (a suffix is fine). `…MediaPlayer2.seidr` is refused.
- GNOME reads the cover itself: a `file://` path in `~/.var/app/<id>/` works.

## Keyring: locked is not signed out

Fedora 45 has no gnome-keyring: **oo7-daemon** is the keyring. Through the portal, the app sees:

| State | What the app gets |
| --- | --- |
| Unlocked | The secret; then our own file opens, empty or not |
| Locked | **No answer** until the user deals with GNOME's password box |
| User cancels | `Response(Other)`, the same as having no keyring at all |
| Asked again after a cancel | `Response(Other)` at once, with no box, until the daemon restarts (oo7-daemon 0.7.3: "Unknown object … prompt/p0") |
| Keyring reset or replaced | The secret comes, but our file gives `IncorrectSecret` |
| Portal still starting | "No such interface org.freedesktop.portal.Secret": try again. Likely when started at login |

- So keep the list of accounts, without passwords, in ordinary settings. **Accounts listed and no secret means locked, never signed
  out**: keep their downloads, say so and offer to try again. Only `IncorrectSecret` means asking for passwords again.
- Give the wait no short limit, and never block the window on it.
- Use `sandboxed()`, not `Keyring::new()`: `new()` can fall back to a different store when the portal is missing.
- With `--talk-name=org.freedesktop.secrets` `Locked` can be read directly, but a search of a locked keyring returns 0 items with no error.

## Firewall

- Bluefin's zone (FedoraWorkstation) allows incoming TCP and UDP 1025-65535. By its rules, Connect, the Cast relay and mDNS get through.
- **Not shown by a test.** The Docker container came in through the `docker` zone, which has its own rules. Rootless podman was refused, but
  its network has its own copy of the laptop's address, so that says nothing either way. Only another machine on the Wi-Fi can prove it.
- Stricter distributions will block a random port, so the optional fixed port (decision 22) stays worth having.

## Traps

- **Bluetooth advert interval:** BlueZ's default is 1.28 s. Set `MinInterval` and `MaxInterval`, or finding someone is slow.
- Closing a channel straight after writing gave the other end ECONNRESET: the 2 s goodbye (SHR-141) is needed here too.
- A write bigger than the MTU is split by the kernel on `SOCK_STREAM`; `SHR.notes.md` says we must split it, but we needn't.
- `mdns-sd` uses every interface: 18 on this laptop, mostly Docker's. Leave out `veth*`, `br-*`, `docker*`, `virbr*`. Its host name must be unique
  per device: use the device id.
- After a suspend `mdns-sd` only ages what it had heard (by reading). If the address hasn't changed it announces nothing, so on
  waking register and browse again ourselves. Suspend itself wasn't tried.
- login1: reading all properties at once fails on this laptop (`ELOOP`, outside the sandbox too), and zbus's cached properties do
  that. Turn its cache off for `PreparingForSleep`.
- `GNetworkMonitor` says "offline" until the main loop has run: wait for `network-changed` before believing it.
- zbus 6 merged zvariant: `Value` is now `Variant`, and most builder steps no longer return a `Result`.
- **Private test sessions:** own `XDG_RUNTIME_DIR`, and a bus config with no `servicedir`. Started plainly, a headless GNOME also ran
  Bluefin's GSConnect and the file indexer.

## Needs Luke or a second device

1. **Bluetooth with a real Android phone**, both ways: does it hear our advert, does each connect, does neither ask to pair, range,
   and Android's changing addresses. The biggest thing still open.
2. The same with headphones playing over Bluetooth, and connecting while scanning, on the laptop's real adapter.
3. Another machine on the Wi-Fi opening a port here (firewall), and seeing the mDNS name.
4. A real suspend: goodbye sent in time, then adverts, mDNS and Connect back after waking.
5. Turning on start at login, then logging out and in: no window, and the keyring readable that early.
6. A look at the Background Apps entry and media controls on his own desktop.
