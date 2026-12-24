# Driving the app from a test

**It works**, and was kept as `tests/drive`. How to use it: `docs/TESTING.md`. Tried on Bluefin with GNOME Shell 51.1, GTK 4.24.2,
libadwaita 1.10 and Navidrome 0.66.0, on 24 December 2026.

## How

A session is a systemd user unit holding its own user, process, mount, IPC and network namespaces. In it: two private D-Buses,
PipeWire with one silent speaker, a keyring (`oo7-daemon`), the accessibility bus, and a real `gnome-shell --headless`. It's up in
about 2 s and takes 350 to 600 MB with a small app.

| Part | Choice | Why |
| --- | --- | --- |
| Compositor | GNOME Shell, not bare mutter | Notifications, minimising, sizes and the overview are the shell's |
| Input | mutter's virtual devices, from a small extension in the hidden shell | The same devices its remote desktop uses, without a screencast to keep open. libei adds nothing here |
| Letters beyond a US keyboard | The text input protocol, as an on-screen keyboard | mutter can only send keys its layout has |
| Finding things | AT-SPI, read directly over D-Bus, never cached | libatspi's cache goes stale |
| Pictures | The shell's own screenshot | Never an old frame |
| Offline | The session's own network (`pasta`) unplugged, and a stand-in NetworkManager says so | Real connections break, and GNetworkMonitor agrees |
| Suspend | A stand-in logind sends `PrepareForSleep` | |

What it can't reach: Luke's runtime folder, D-Buses, sound card and `~/.config/seidr` are covered over. The LAN, the tailnet and
(without `--internet`) the internet are refused. There's no Avahi or BlueZ, so nothing can be advertised.

## Proof

`tests/drive/sample/prove.py FOLDER` presses everything in a small app that says what happened to it, and leaves before and after
pictures. All 36 checks passed, also in two sessions at once. I looked at the pictures for: click, double click, right click and
its menu, long press by mouse and by finger, drag and drop, dragging a slider, wheel, touchpad, finger swipe, typing
`Smörgås é 你好 🎵 (it's "50%") A_b`, keys, dialog, notification and its button, phone width, dark, larger text.

Also run, each once:

- Two sessions at once with the same app id: pressing Play in one left the other alone.
- `kill -9` on a session's first process, and on all of it: no processes, no folders in `/run`, home cleared.
- The app as it is so far: run directly, through `tools/sdk.sh`, and as the installed Flatpak. Files and Blanket (a Flatpak) too.
- `hear` gave 440.0 Hz for a 440 Hz tone, and silence when paused.
- Offline: requests every 0.4 s went 200, then failed, then 200. GNetworkMonitor followed, on the host and in a Flatpak.
- 1.1.1.1, a LAN address and a tailnet address were all refused; the server wasn't.
- Two sessions sharing a network: one fetched from the other, and got its multicast.
- File chooser, clipboard (text and a picture), keyring there, gone and back.

## What can't be driven

- **Media keys.** The key reaches the focused app, but nothing turns it into Play/Pause for the player: that's
  gnome-settings-daemon, which isn't run. Use `mpris`.
- **A real suspend.** Apps are told, but no clock stops, so CLOCK_BOOTTIME rules need a unit test.
- **Bluetooth, real mDNS, real speakers**, and anything another device does.
- **The lock screen**: it needs GDM. Logging out, too.
- **Smoothness, and how it sounds.** Real graphics card, but nobody's looking at a screen. `hear` tells note, level and gaps, no more.
- **Files a Flatpak is handed through the document portal**: it's never started here, on purpose (below).
- **A screen reader.** You see what one would be told, not whether it makes sense aloud.

## Traps

- **GTK's places are wrong by every parent's padding** (AT-SPI, GTK 4.24.2): a button in a padded box is reported up and to the left. `tree.py`
  works the padding out again by assuming it's even on both sides; it was exact for the sample's buttons, and can be some pixels
  out for lopsided padding. `shot --aim` shows where a press would land.
- A menu is a window of its own, reported with its shadow. It's matched to the shell's window by size.
- Rows in a `GtkListView` that aren't made yet aren't listed at all. `scroll-to` finds them by scrolling down.
- Names on screen come from accessible labels. An icon button with neither label nor tooltip can't be pressed by name: that's a bug in the
  app, not here.
- In a Flatpak, GNetworkMonitor said there was no network for a moment at the start, then that there was. Don't show Offline at once.
- `tools/sdk.sh target/debug/seidr` needs `SDK_ARGS="--socket=wayland --socket=session-bus --socket=pulseaudio --device=dri"`, or it can't take its
  name on the bus. Running the binary directly is simpler, and worked.
- **The document portal is never started, and nothing recursive is deleted in `/run`.** A second portal on the real runtime folder unmounts
  Luke's, and deleting a folder with one mounted would go through to real files. The runtime folder is in memory and goes with the
  session. `clean.py` deletes only a session's home, and refuses if any process of ours has a mount in it, if it's reached through a link, or
  if it crosses into another filesystem (the first two tried; the last not). `drive.py` says so if Luke's own mount goes while a session is up.
