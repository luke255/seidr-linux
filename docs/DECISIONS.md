# Decisions

Settled (Luke, 24 December 2026):
- Separate repo; Rust, GTK4/libadwaita, GStreamer.
- #1: a public GitHub repo, and our own signed Flatpak repo on GitHub Pages, updated by each release. Betas are a second
  branch with an install link of its own (`scripts/publish-flatpak.sh`). No AppImage, and not on Flathub (Luke, 27 December 2026).
  **Nothing is created, pushed or published until Luke says it's ready.**
- Connect's security changes come out in one release of all three apps, and old versions needn't work with them: no new questions for anybody.
  Somebody who's just signed in can't join over Bluetooth until both devices have been online once (Luke, 27 December 2026).
- A forgotten code can be taken off from another device of that person's, or of the grown-up who added them, with one question and no six digits.
  Where a device asks who's listening, or has been told whether to, anyone may be at it, so that question takes the password. A shared device
  that was never told either way doesn't ask for it, as on Android, and there's no more hardening than this in this release (Luke, 27 December 2026).
- Ask before one sync deletes more than half of someone's downloads, and at least 50 (SYN-190). Android is to have it too.
- Don't ask "Is this a kid's login?" when an account is added. A kid is never told their password: only a grown-up signs them in, as a kid
  (Settings, Kids and guests, or over Connect), and their profile keeps the kid flag. That's all there is to it: the app remembers the
  signed-in profile is a kid's, as on Android. Build and check no more than that.
- He's seen the window and likes it. Playlists stay in Library, not the side bar. Now Playing covers the whole window. The player
  bar hides when nothing's queued: "a good call on a bigger screen", so show him the narrow one again when there's music in it.

## Going ahead with these picks

Luke was asked about them on 24 December 2026 and said to go, without answering one by one. Build the picks, keep each
easy to change, and show him the ones he'd notice at the end of the phase. #1 is settled above.

| # | Question | Pick | Rows |
| --- | --- | --- | --- |
| 1 | Public or local-only? Where is it published? | Settled: public on GitHub, with our own Flatpak repo | SET-110 |
| 2 | Closing the window | Keeps playing if music is on, otherwise quits. A "Run in background" switch, off at first, keeps syncing and stays in Play on, starting at login | PLY-020, SYN-082, CON-094 |
| 3 | Light mode | Follow GNOME, with light versions of the 18 colours and the cover-colour rules | LIB-202, SET-015 |
| 4 | Player controls | A bar along the bottom that opens Now Playing | LIB-084 |
| 5 | Volume from a phone | Only Seiðr's own | CON-078 |
| 6 | Where music is kept | The app's folder, or one the user chooses | SYN-116 |
| 7 | What counts as looking at Seiðr | Its window is open: not closed, minimised or suspended. Focus doesn't matter | SHR-168, ACC-029 |
| 8 | A locked account asks for its code again | After 5 minutes with the window closed or minimised | ACC-029 |
| 9 | Another app starts playing | Mix, as Linux apps do; an option to pause | PLY-017 |
| 10 | Music arrives from a phone | A notification; Now Playing if the window's already open | CON-087 |
| 11 | "Play X" from GNOME's search, and `seidr --play` | Yes to both | PLY-088, SET-095 |
| 12 | Love from outside the app | A heart and a shortcut in the app. No notification on every song | PLY-082 |
| 13 | Recently played albums on Home | Leave out: Android doesn't show it either | LIB-069 |
| 14 | Visualiser window | Fills the window; F11 for full screen, as everywhere (LIB-235). Closing it gives the window back as it was | VIS-003 |
| 15 | Double click in the visualiser | Full screen. N, or a double tap by touch, for the next preset | VIS-073 |
| 16 | Visualiser's 30 fps fallback | Forgotten when the graphics card or driver changes | VIS-059 |
| 17 | Smart playlist changed elsewhere while editing | Keep the draft, and offer Overwrite or Load theirs | SMT-037 |
| 18 | Text rule with nothing in it | Refuse it, but leave existing ones alone | SMT-046 |
| 19 | Restore a smart playlist's old name too | Yes | SMT-061 |
| 20 | Signing out with unsent changes | Say how many are waiting, then delete them | SYN-189 |
| 21 | Bluetooth adverts while playing | Ask once, then remember | SHR-159 |
| 22 | Fixed port for firewalls | Optional, in Advanced settings | CON-005 |
| 23 | Language | Follow the system | SET-130 |
