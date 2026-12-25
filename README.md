<p align="center"><img src="crates/app/resources/banner.svg" alt="Seiðr" width="576"></p>

A music player for your own [Navidrome](https://www.navidrome.org/) server, for the GNOME desktop. It's the Linux
sibling of [Seiðr for Android](https://github.com/luke255/seidr).

Every December there's Wrapped!, your year in music, worked out from your own server. Any song, album or playlist can be
shared as a picture too.

*Seiðr* (Old Norse, a kind of sorcery) is said "SAY-ther": like "safer", with the *th* of "weather" in place of the *f*.
ASCII spelling: Seidr.

**It isn't finished, and you can't use it yet.** So far there's a window, What's New and About. It can't sign in or play
music. The plan is everything the Android app does that makes sense on a desktop: `docs/PLAN.md` has the steps, and
`docs/parity/` every feature and how far each has got. The rest of this page says how it will behave once it's built.

## Privacy

Seiðr has no analytics, tracking, ads or accounts of its own, and no crash reporter. It doesn't check for updates either:
that's Flatpak's job. The only places it will talk to:

- **your server**, for everything to do with your music;
- **GitHub**, once, to download the visualiser's presets from projectM's repositories;
- **[lrclib.net](https://lrclib.net)**, only if you ask it to look for lyrics your server doesn't have: it gets the song's
  title, artist, album and length;
- **other devices running Seiðr**, on your local network to share your queue, play on one or sign one in, and over
  Bluetooth to share a queue with someone nearby;
- **Google Cast speakers and TVs** on your local network, to list them and when you play on one. They get the music from
  your computer, never your login.

Today's version talks to nothing at all: there's nowhere to sign in yet.

Your password will stay on your computer, in the system keyring. It will go only to your server and, encrypted with a key
the two agree, to a device you choose to sign in or play on. Signing a device in has you check a code on both screens. A
device you only play on keeps it in memory, until you disconnect.

### What Seiðr keeps on your server

Subsonic servers have nowhere for an app to keep things, so Seiðr uses playlists: mostly empty ones, with a short note in
the description. The Android app makes these now, and the Linux one will share them. Seiðr hides them, but **other apps
and Navidrome's own web player show them**. A public one can be read by everyone on your server, and an admin can read
private ones too.

Deleting one is safe: Seiðr makes it again when it next needs it. Some things go with it, though. The kids' lists hold what
you've approved, and `Seidr: Profile` your picture.

| Playlist | What it's for | Who can see it | How to stop it |
| --- | --- | --- | --- |
| `Seidr: Listening` | What each of your devices is playing, for Listening now: the song, which playlist, the device's name | Public | Private listening |
| `Seidr: Profile` | Your profile picture and colour | Public | No switch |
| `Seidr: Settings` | Your settings, the order of your playlists and when you last played each, on all your devices | Private | No switch |
| `Seidr: Queue` | Your queue, so your other devices can show it | Private | One queue on all your devices, in Advanced settings, on each device |
| `Seidr: Queue` | A queue you're sharing, or have asked to join; removed afterwards | Public | Only there while you share |
| `Seidr: Kids Approved`, `Seidr: Kids Safe Titles`, `Seidr: Kids Safe Art` | What your kids and guests may hear and see | Public | Only made when you add a kid or guest |
| `Seidr: Wrapped! <year> (<name>)` | Your year in music, with its numbers | Private | No switch: delete it, and that device won't make it again |
| `Bad: Songs`, `Bad: Art`, `Bad: Lyrics` | Problems you've reported, for whoever looks after the server | As your server makes them | Off unless you turn on Reporting, in Advanced settings |

Timing you've nudged for a song's lyrics is kept as a bookmark on that song. A guest account writes none of these.

## How it's made

Seiðr is written entirely by Claude Opus (Anthropic's AI model), working in Claude Code. It's designed, directed and tested
by Luke Bradshaw. Its feature list was made by Claude reading the Android app's code, and the rules that matter most, like
never deleting downloads on the strength of a bad response, are to be ported with their unit tests.

## Building

You need `flatpak`, `flatpak-builder`, and from Flathub `org.gnome.Platform//51`, `org.gnome.Sdk//51` and
`org.freedesktop.Sdk.Extension.rust-stable//26.08`. Nothing else is installed.

```sh
# The development app, which installs beside the real one with its own data
flatpak-builder --user --install --force-clean build/devel build-aux/eu.bradshaw.Seidr.Devel.yml
flatpak run eu.bradshaw.Seidr.Devel

tools/sdk.sh cargo test     # any cargo command, inside the SDK
scripts/check.sh            # everything that must pass before a push
```

`git config core.hooksPath scripts/hooks` runs that check before every push.

## Licence

Seiðr is free software under the [GNU GPL 3.0](LICENSE). It includes projectM (GNU LGPL 2.1), and Settings → Open-source
licences lists everything else in it.

## Credits

The name on shared pictures is set in [Fraunces](https://github.com/undercasetype/Fraunces), by the Fraunces Project Authors,
under the SIL Open Font License 1.1.

The visualiser stands on two decades of other people's work. Thank you to all of them.

- **MilkDrop**, created by **Ryan Geiss** for Winamp (Nullsoft). Every preset is written for it.
- **[projectM](https://github.com/projectM-visualizer/projectm)**, the open-source, MilkDrop-compatible engine that draws it,
  by the projectM team and contributors. It ships unmodified as its own shared library (version 4.1.8), under the GNU LGPL
  2.1. `build-aux/projectm-module.yml` says where its full source is and how it's built, so you can swap in your own build.
- **Presets**: the ["Cream of the Crop" pack](https://github.com/projectM-visualizer/presets-cream-of-the-crop), about 9,800
  of them, curated and sorted by **Jason Fletcher (ISOSCELES)**. Seiðr doesn't ship them: the first time you open the
  visualiser, or sooner on a connection that isn't metered, it downloads the pack from projectM's own repository, about
  36 MB, and checks every file. Each is the work of its author, named in its file name. Few were ever released under a
  licence. Like projectM, we treat them as freely shared, and **any author who would rather their work wasn't included can
  ask, and Seiðr will stop using it**.
- **Textures**: the [MilkDrop texture pack](https://github.com/projectM-visualizer/presets-milkdrop-texture-pack) collected
  by projectM, downloaded the same way. The same offer applies.

Seiðr's smart playlist editor follows the one in [Feishin](https://github.com/jeffvli/feishin), by jeffvli and contributors.
Thank you for showing how it should work. No Feishin code is used.

How the Google Cast protocol behaves was learned from
[pychromecast](https://github.com/home-assistant-libs/pychromecast), by Paulus Schoutsen and contributors. Thank you for
documenting it in working code. No pychromecast code is used.
