<p align="center"><img src="crates/app/resources/banner.svg" alt="Seiðr" width="576"></p>

<p align="center"><a href="https://github.com/luke255/seidr-linux/actions/workflows/check.yml"><img src="https://github.com/luke255/seidr-linux/actions/workflows/check.yml/badge.svg?branch=main" alt="Checks"></a></p>

A music player for your own [Navidrome](https://www.navidrome.org/) server, for the GNOME desktop. It's the Linux
sibling of [Seiðr for Android](https://github.com/luke255/seidr).

<p align="center"><img src="docs/screenshots/home.webp" alt="Home: playlists, starred albums and what's playing" width="800"></p>

*Seiðr* (Old Norse, a kind of sorcery) is said "SAY-ther": like "safer", with the *th* of "weather" in place of the *f*.
ASCII spelling: Seidr.

It does everything the Android app does that makes sense on a desktop. `docs/parity/` lists every feature and how far each
has got.

## Install

It's a Flatpak, from Seiðr's own signed repository. In a terminal, saying yes to what it asks:

```sh
flatpak install --user https://flatpak.seidr.bradshaw.eu/seidr.flatpakref
```

Or press **Install** on [seidr.bradshaw.eu](https://seidr.bradshaw.eu/) and open the file with your software app.
Bazaar, the one on Bluefin and Bazzite, can't open that file: give it [this one](https://flatpak.seidr.bradshaw.eu/seidr.flatpak) instead.

That adds the repository too, so updates come with your other Flatpaks', or with `flatpak update`. The GNOME parts it needs
come from Flathub. There's no AppImage, .deb or .rpm, and it isn't on Flathub.

**Requirements:** [Flatpak](https://flatpak.org/setup/), a 64-bit Intel or AMD computer (not ARM), and a Navidrome server. It's
been tried on Bluefin (built on Fedora) with GNOME; other distributions with Flatpak should be fine, but are untested. So are
other servers.

**Betas** come before some releases. Use `seidr-beta.flatpakref` from the same address as the file above, when there is one. A
beta installs beside the release, with the same music and settings, and only one of them opens from your apps:
`flatpak make-current --user eu.bradshaw.Seidr beta` (or `stable`) says which.

## Features

The music and people in the pictures are made up.

### Your library

- **Home, Library and Search**: your playlists, albums, artists and songs, what's new on your server, and what you play most.
- **Edit playlists**, with or without a connection. Changes made offline are sent when you're back, and changes made on
  another device show up straight away. Earlier versions, and playlists you've deleted, are kept on your computer for 90 days.
- **Smart playlists** fill themselves from rules you choose: groups that match all or any, with a sort and a limit. **Folders**
  keep playlists tidy, inside other folders too, and one can combine its playlists' songs and play as one.
- **Seasonal playlists**: say which days of the year a playlist is for, and it's featured on Home then, every year, for
  everyone you share it with. Whoever runs the server can feature one for a week.
- **Song radio**, on Navidrome with an audio similarity plugin such as AudioMuse-AI's: a song and others that sound like it, or a
  journey of songs that lead from one to another.
- **Anthems, Hot and Rediscover**: your most played songs, the last three months' favourites, and old ones you haven't
  played for a while.
- **Downloads** keep up with your server. Switch Download on for a playlist or album: new songs arrive, removed ones go, and
  a dropped connection never deletes anything. They're your original files. On a connection that costs by the megabyte, other
  songs can stream at a lower bitrate.

<p align="center"><img src="docs/screenshots/album.webp" alt="An album page, in the colours of its cover" width="800"></p>

### Now Playing

- **Colours from the cover**, so every album looks like itself.
- **Lyrics that follow the song**, with a countdown through instrumental breaks. Click a line to jump to it, or nudge the
  timing if it's off, and every device remembers. If your server has none, Seiðr
  can look online, if you say so.
- **A queue that makes sense.** Songs you add play before the rest of the album or playlist. Drag to reorder, and turn
  shuffle off to get the old order back.
- **No gaps** between songs, gentle fades when you pause or skip, even volume from your music's ReplayGain tags, and a
  sleep timer.
- **A visualiser** with thousands of MilkDrop presets that move with your music. It fills the window, and F11 the screen.

<p align="center">
  <img src="docs/screenshots/now-playing.webp" alt="Now Playing" width="49%">
  <img src="docs/screenshots/lyrics.webp" alt="Lyrics, with the line being sung picked out" width="49%">
</p>
<p align="center"><img src="docs/screenshots/queue.webp" alt="The queue: what's playing, what you've added, and the rest of the playlist" width="800"></p>

### On your desktop

- **Any size of window**, from two panes side by side down to as narrow as a phone, or full screen (F11).
- **Media keys and GNOME's media controls** work, and music can play on with the window closed. An **icon in the menu
  bar** has the song, play, skip and love in its menu, where your desktop supports one (GNOME needs an extension, such as AppIndicator).
- **Keyboard shortcuts** for what you do most, listed under Ctrl+?.
- **Light or dark** with your desktop, in its colour or one of 16 others, in 26 languages.

<p align="center"><img src="docs/screenshots/narrow.webp" alt="An album in a narrow window" width="300"></p>

### With other devices and people

- **Play on another device** running Seiðr on your network, or on a **Google Cast** speaker or TV. If this
  computer's firewall keeps them out, Seiðr shows you what to open.
- **One queue on all your devices**: carry on where you left off.
- **Listen together**: ask to join what somebody on your server is playing, and choose the songs between you.
- **Listening now** shows what others on your server have on. Private listening keeps yours to yourself.
- **Sign in from another device**, by checking a code on both screens.

### For the whole house

- **Several accounts** on one computer, each with their own queue, downloads and settings, a picture, and a PIN if they like.
  Accounts on the same server share downloads, so no file is kept twice.
- **Kids' accounts**: they see and play only what you've approved. It fails safe: until a kid's device has your lists, nothing
  plays. **Clean mode** does the same for your own queue.
- **A guest account** for visitors, who can listen but not change anything.

### Your year, and sharing

- **Wrapped!, your year in music**, every December: a story to watch, a playlist of the year's songs and a card to share. It's
  worked out from your own server's record of your plays, which Navidrome keeps from version 0.59.
- **Share as picture**: any song, album or playlist as a picture, in its cover's colours, to copy or save.

It can also show a **client certificate** to a server behind a proxy that asks for one.

<p align="center"><img src="docs/screenshots/wrapped.webp" alt="A page of Wrapped!: the year's top artists" width="800"></p>

## Say hello

Seiðr has no analytics, so the only way I'll know you use it is if you tell me. If you feel like it,
[say hello](https://github.com/luke255/seidr/discussions/7), in the Android app's discussions, which are for both: what you play
it on, and what you'd miss or change.

## Privacy

Seiðr has no analytics, tracking, ads or accounts of its own, and no crash reporter. It doesn't check for updates either:
that's Flatpak's job. The only places it talks to:

- **your server**, for everything to do with your music;
- **GitHub**, once, to download the visualiser's presets from projectM's repositories;
- **[lrclib.net](https://lrclib.net)**, only if you ask it to look for lyrics your server doesn't have: it gets the song's
  title, artist, album and length;
- **other devices running Seiðr**, on your local network to share your queue, play on one or sign one in, and over
  Bluetooth to share a queue with someone nearby;
- **Google Cast speakers and TVs** on your local network, to list them and when you play on one. They get the music from
  your computer, never your login.

Your password stays on your computer, in the system keyring. It goes only to your server and, encrypted with a key
the two agree, to a device you choose to sign in or play on. Signing a device in has you check a code on both screens. A
device you only play on keeps it in memory, until you disconnect.

### What Seiðr keeps on your server

Subsonic servers have nowhere for an app to keep things, so Seiðr uses playlists: mostly empty ones, with a short note in
the description. The Android and Linux apps share them. Seiðr hides them, but **other apps
and Navidrome's own web player show them**, so it tells you before the first login on an account makes any. A public one can be read by everyone on your server, and an admin can read
private ones too.

Deleting one is safe: Seiðr makes it again when it next needs it. Some things go with it, though. The kids' lists hold what
you've approved, and `Seidr: Profile` your picture.

| Playlist | What it's for | Who can see it | How to stop it |
| --- | --- | --- | --- |
| `Seidr: Listening` | What each of your devices is playing, for Listening now: the song, which playlist, the device's name | Public | Private listening |
| `Seidr: Profile` | Your profile picture and colour, and which of your playlists are seasonal or featured | Public | No switch |
| `Seidr: Settings` | Your settings, the order of your playlists, when you last played each and what you've hidden from Featured, on all your devices | Private | No switch |
| `Seidr: Queue` | Your queue, so your other devices can show it | Private | One queue on all your devices, in Advanced settings, on each device |
| `Seidr: Queue` | A queue you're sharing, or have asked to join; removed afterwards | Public | Only there while you share |
| `Seidr: Kids Approved`, `Seidr: Kids Safe Titles`, `Seidr: Kids Safe Art` | What your kids and guests may hear and see | Public | Only made when you add a kid or guest |
| `Seidr: Wrapped! <year> (<name>)` | Your year in music, with its numbers | Private | No switch: delete it, and that device won't make it again |
| `Bad: Songs`, `Bad: Art`, `Bad: Lyrics` | Problems you've reported, for whoever looks after the server | As your server makes them | Off unless you turn on Report problems, in Advanced settings |

Timing you've nudged for a song's lyrics is kept as a bookmark on that song. A guest account writes none of these.

## How it's made

Seiðr is written entirely by Claude Opus (Anthropic's AI model), working in Claude Code. It's designed, directed and tested
by Luke Bradshaw. Its feature list was made by Claude reading the Android app's code, and the rules that matter most, like
never deleting downloads on the strength of a bad response, were ported with their unit tests.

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
