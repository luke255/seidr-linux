# Checking a row in the running app

Two tools: a throwaway Navidrome (`tests/server/nd.py`) and a hidden GNOME session to run the app in
(`tests/drive/drive.py`). Nothing shows on Luke's screen or comes out of his speakers. How it works, and what it can't do:
`docs/prototypes/driving.md`. Every command: `drive.py --help`, `nd.py --help`.

**Give both a name of your own** (your job and what you're checking: `a5-home`), so agents don't step on each other.

```sh
cd /path/to/seidr-linux                     # or your worktree
D="tests/drive/drive.py a5-home"  N="tests/server/nd.py a5-home"

tools/sdk.sh cargo build                    # build first: inside the session there's no internet
$N start                                    # about 5 s (half a minute the very first time). Prints its addresses
$D start --app-id eu.bradshaw.Seidr -- target/debug/seidr
$D list                                     # what's on screen: role, name, state, place
$D click "Log in"                           # the form comes over the first page
$D shot /tmp/x.png                          # then look at it
$D stop; $N stop                            # always, both
```

In the app, the server's address is `http://10.77.0.1:PORT` (`url_in_drive` in `$N info`), **not** 127.0.0.1: that's how the
session reaches this computer. Everyone's password is `seidr`.

**Never delete a session's folders yourself.** `stop` does it, with checks. If it refuses, say so and leave them.

## Pressing things

Real mouse, touch and key events, so a press that works here works for a person. It refuses anything that's scrolled out of
sight, covered by a dialog, or that two things answer to.

```sh
$D click "Play"                 $D click button:Play          $D click "More#2"        $D click "Song *#3"
$D right-click "Dimma"          $D long-press "Dimma"         $D double-click "Dimma"  $D hover "Dimma"
$D click "Seek@25%"             $D drag "Seek@2%" "Seek@50%"  $D drag "Dimma" "Källan" # by name, or 120,300 in the window
$D scroll "Dimma" 5             $D scroll "Dimma" -5          $D scroll "Dimma" 3 --touchpad
$D scroll-to "Näcken"           $D tap "Dimma"                $D tap "Dimma" --hold 0.9   $D swipe "300,500" "300,200"
$D click "Search"; $D type "Åsa 🎵"
$D key Tab Tab space            $D key ctrl+f                 $D key Escape shift+F10 alt+Left
$D wait "Pause"                 $D wait "Loading" --gone      $D has "Offline"         # exit code 1 for no
$D shot /tmp/x.png --aim "More" # rings where the click would land, if one seems to miss
```

## Everything round the app

```sh
$D phone                        $D resize 1000 700            $D window minimize|show|maximize|fullscreen|close
$D look --scheme dark           $D look --text 1.5            $D look --contrast on    # high contrast
$D mpris                        $D mpris PlayPause            $D mpris Volume 0.5      $D mpris Seek 5000000
$D notifications                $D notification "New music" --button Listen            $D clipboard
$D hear --seconds 3             # how loud, which note, and the longest gap
$D offline; $D online           $D metered                    $D sleep; $D wake        $D keyring --no-on
$D end; $D run --app-id eu.bradshaw.Seidr -- target/debug/seidr     # a restart: its files stay. end --kill is a crash
$D log                          $D state                      # what it printed; where its files are
```

A session has no Secret portal, so the app says the keyring isn't working. For a real one: start with `-- sleep 100000`,
`$D keyring`, `$D run --name portal -- /usr/libexec/oo7-portal`, `$D end`, and only then run the app. `keyring --no-on` then shuts it.

A minimised window is told so about 3 s later. `shot` shows what a person would see, notifications on top included
(`--screen` for all of it).

**Two devices** (Connect, shared queues): two sessions on one network, which find each other and nothing else.

```sh
tests/drive/drive.py c1-a start --app-id eu.bradshaw.Seidr -- target/debug/seidr
tests/drive/drive.py c1-b start --share-net c1-a --app-id eu.bradshaw.Seidr -- target/debug/seidr
```

**An old version against this one:** the same, with another build's `target/debug/seidr` in one of them (its own devices say "Update Seiðr on it first").
What an attacker can send is in `connect/attack_tests.rs`: each was seen to work on the code before it.

**Near by Bluetooth, and by nothing else:** two sessions without `--share-net`, a build with `--features pretend-bluetooth`, and in each, before the
app, a pretend BlueZ. Those with the same folder are near each other; `touch FOLDER/AA0000000001.off` turns one off, `.on` on (remove the other file first).
Never on the real system bus: Luke's Bluetooth is in use.

```sh
$D run --name bluez -- target/debug/examples/pretend_bluez "$PWD/target/ether" AA:00:00:00:00:01     # cargo build -p seidr-engine --features testing --example pretend_bluez
$D run --app-id eu.bradshaw.Seidr --env "SEIDR_PRETEND_BLUETOOTH=$PWD/target/ether AA:00:00:00:00:01" -- target/debug/seidr
```

It can't show what a real BlueZ and kernel make of it. For that, a VM with this computer's kernel, its `bluetoothd` and two adapters of BlueZ's own
`btvirt` was used once, by hand; the scripts are in `~/.cache/seidr-linux/d4/vm`, outside the repo.

To play on one as a phone would, without a second app: `target/debug/examples/connect_sender 127.0.0.1:PORT < messages`
inside its session (`$D run --name send -- sh -c "…"`; `$D run --name ss -- ss -ltnp` has the port). What goes in is at its top.

**A Cast speaker or TV**, a pretend one, in the same session: `tools/sdk.sh cargo build -p seidr-engine --example cast_receiver --features testing`, then
`$D run --name tv -- sh -c "tail -n +1 -f tv.in | $PWD/target/debug/examples/cast_receiver 'Living room TV' Chromecast 4101 > tv.out"` (full
paths). What's written to `tv.in` (`pause`, `taken`, `cut`, `refuse`…) happens on it; the list is at its top.

**The installed Flatpak:** `$D run -- flatpak run --no-documents-portal eu.bradshaw.Seidr.Devel`. Always with that option.

**The visualiser's presets** (35 MB) come by themselves in a session started with `--internet`. Keep them in `~/.cache/seidr-linux/milkdrop`,
and give them to one without it before the app runs:

```sh
$D start --app-id eu.bradshaw.Seidr -- sleep 100000
H=$($D state | sed -n 's/.*"home": "\(.*\)".*/\1/p')/.local/share/eu.bradshaw.Seidr.Devel
mkdir -p "$H"; cp -r ~/.cache/seidr-linux/milkdrop "$H/"      # and the other way, after `--internet`, to keep them
$D end; $D run --app-id eu.bradshaw.Seidr -- target/debug/seidr
```

**Another country's numbers and dates**, with the words still in English: `$D run --env LC_ALL=de_DE.UTF-8 --env LANGUAGE=en …`.

**Films**: `$D film /full/path/x.mkv` … `$D film` records the window, pointer and all; `glide`, `press` and `flow` move as a hand would.
`scripts/film.py` makes the README's pictures and the website's clips with them, from the Android clips' music. It refuses a clip whose end
doesn't run into its start. What each shows: `docs/pictures.tsv`.

**From Python**, for a check worth keeping: `sys.path.insert(0, "tests/drive")`, then

```python
from drive import Drive
with Drive("a5-home") as d:                 # stops it at the end, whatever happens
    d.start(["target/debug/seidr"], app_id="eu.bradshaw.Seidr")
    d.click("Play"); d.wait("Pause"); assert d.mpris()["PlaybackStatus"] == "Playing"
```

## The Flatpak repository

`scripts/publish-flatpak.sh --try URL` makes the whole thing for a web server of your own, from any commit. With a throwaway key, never the real one:

```sh
T=$(mktemp -d); mkdir -m 700 -p $T/keys/gnupg
GNUPGHOME=$T/keys/gnupg gpg --batch --passphrase '' --quick-gen-key "Test <test@invalid>" rsa3072 sign never
GNUPGHOME=$T/keys/gnupg gpg --list-keys --with-colons | awk -F: '/^fpr/{print $10; exit}' > $T/keys/fingerprint
SEIDR_FLATPAK_KEYS=$T/keys SEIDR_FLATPAK_PAGES=$T/pages scripts/publish-flatpak.sh --try http://127.0.0.1:8643
python3 -m http.server 8643 --bind 127.0.0.1 --directory $T/pages &
flatpak install --user $T/pages/seidr.flatpakref
$D start --app-id eu.bradshaw.Seidr -- flatpak run --no-documents-portal eu.bradshaw.Seidr      # only ever in a hidden session
flatpak uninstall --user eu.bradshaw.Seidr; flatpak remote-delete --user seidr                  # at the end
```

Again with a higher version and the same folders publishes an update over it. If Luke has the real one installed, don't.

## The server

| Who | What they're for |
| --- | --- |
| `alice` | The usual one. Two years of plays, loves, ratings, smart playlists, `Bad:` lists. Never used Seiðr's synced settings. In December and January she's due a Wrapped!, with nothing made yet (she has last time's) |
| `Björn` | A name with an accent; sign in as `björn` too. Joined this year. Has synced settings (green), a profile picture, a Wrapped! from a tool, a lyrics offset and a resume point |
| `kid` | Alice's kid: her `Seidr: Kids …` lists are the real ones. Björn has a decoy with the same name, which must never count |
| `guest` | For the guest account. No plays |
| `admin` | The administrator. Sees everyone's private playlists |

200 songs on 28 albums. **Each song is one steady note** (except the four parts of *Seam*, which are one unbroken 330 Hz), so
`hear` says what's really playing: `$N song "Dimma"` gives its `hz`. Songs and plays are the same every time (plays count back
from today), but the server makes up new ids, so go by title.

| To check | Use |
| --- | --- |
| Gapless | *Seam* (FLAC, cut to the sample): `hear` across a join should give 330 Hz and a longest gap near 0 |
| Long songs, seeking, stalls | *Long Haul*: 8, 20 and 45 minutes |
| Lyrics | *Första ljuset* timed, *Älvdans* plain, *Afterimage* some of each and none, *Tin Roof* none |
| Volume levelling | *Loud and Quiet* (-30 to -3 dB, tagged), *Night Drive*, *Älvdans*, *Collected Works* |
| Formats | *Mixed Bag* has FLAC, MP3, Opus and M4A; *Hi-Res* is 24-bit 96 kHz |
| Covers | None: *No Picture*, *Demo Tape*. Nearly black: *Long Haul*. Nearly white: *Greatest Hits* (Juniper Vale). Grey: *The Quiet Room*. 3000 px: *Hi-Res*. 90 px: *שלום עולם*. Not square: *Greatest Hits* (The Tin Men) |
| Names | 夜の散歩, 城市之光, שלום עולם, one very long album, `…And Then Some`, an artist called 1999, two *Greatest Hits* |
| Discs, compilations | *Collected Works* (3), *Summer Sampler* |
| Missing tags | *Demo Tape*: no year, genre or track numbers |
| Playlists | *Everything* (200), *Empty*, *Twice Over* (repeats), *Morning Mix* (shared, with a picture), *Björn's Party* (someone else's) |

## Making it misbehave

```sh
$N fault delay 2000                 $N fault status 503                $N fault refuse        # as if switched off
$N fault stall 200000 --match stream     # a song stops part-way, still connected, until `fault ok`
$N fault cut 200000 --match download     $N fault truncate 0.5 --match getPlaylist --times 1
$N fault hang --match getAlbumList       $N fault slow 64              $N fault ok            # all well again
$N requests --match getPlaylist          # what the app asked for, and what it got. --clear to start afresh
$N remove "Dimma"; $N put-back "Dimma"   # the file goes from the library
$N listen Björn "Dimma"                  # he starts listening; `listen Björn stop`
$N call alice getPlaylists               # what the server really holds
```

`$D offline` is the computer losing its network. `$N fault refuse` is the server being down while the network's fine. Rows about
being offline usually need both.

## Before you say it works

- Look at the picture yourself. `list` says what the app claims is there, not that it can be read.
- Check the other side too: `requests`, `call`, `mpris`, `hear`.
- `tests/drive/sample/prove.py` checks the tools themselves (about half a minute). Run it if something here seems wrong.
- `drive.py list` and `nd.py list` should show nothing of yours when you finish. A session nobody's used for 2 hours ends by
  itself; a server doesn't.

## Tests that pass on any computer

The engine's tests use real timers and sockets. GitHub's computers are several times slower than a laptop, so a test that counts on
being quick passes here and fails there, now and then. `scripts/squeeze.sh` finds those: `scripts/squeeze.sh 5 near_tests` runs some
of them five times over. After changing a wait, or a test that has one, do that.

- **Wait for the thing itself**, with `until("what", || …)`, and never for a time and then look. Something having happened doesn't
  mean the next thing has: the line's up before the server has heard, and the queue's back before the message shows. Wait for each.
- A sleep is only for seeing that something does *not* happen.
- **`Pace::limit` or `Pace::of`?** Tests run the engine's waits 50 times as fast. How long until it looks again, or gathers what
  comes together, is `of`. How long before it gives up on somebody, or on work, is `limit`, which leaves at least 5 s: with `of`, a
  slow computer gives up on what was on its way. A test of giving up makes the other side slower than that.
- No limit on how long something took unless that's what it's about, and then the quickest of a few.
- Never have a failure tried again until it passes. It may be the app that's wrong.
