# Seiðr for Linux: build plan

A native GNOME player for Navidrome that does everything the Android app does, except what makes no sense on a
desktop. Its own repo, no shared code. Rust, GTK4/libadwaita, GStreamer, SQLite, Flatpak.

## The feature list

`docs/parity/areas/*.tsv` has 1,670 rows: what each feature does, how it's done here, and a check that proves it.
1,638 are to build or hand to GNOME (27 of them wait on `DECISIONS.md`), 31 are dropped. It was made from Android commit
`docs/parity/android-commit` by ten agents, then corrected by five more working back from the source.

Known limits: it comes from reading, not running. GTK, Flatpak and BlueZ advice in the `linux` column is untested.
Each year's Wrapped! look was checked by running Android's code on a desktop, not on a phone; the numbers can match exactly,
letters and edges can't (WRP-124). The tvOS comparison in `audit/` doesn't cover rows from WRP-111 on, or later changes.

| Script | What it does |
| --- | --- |
| `scripts/check-parity.py docs/parity/source` | Every Android source file and string has a row |
| `scripts/jobs.py` | Every row has exactly one job (writes `jobs.tsv`) |
| `scripts/check-done.py JOB` | Every row of a job was built, then checked by somebody else |
| `scripts/android-drift.sh` | What Android has changed since the list was made |

## Rules, each learned from what tvOS lost

1. **Nothing is dropped quietly.** Only Luke's yes turns a row into `drop`. An agent that can't do a row marks it `blocked`,
   with the reason, and the job stays open.
2. **Ruling something out doesn't rule out its neighbours.** Go through each row near it separately.
3. **A screen isn't done** until its loading, empty, failed and offline states are, and every menu item and press works.
4. **Whoever builds a row doesn't check it.** A fresh agent runs the row's check in the running app.
5. **Passing unit tests isn't enough.** The check starts from the screen. Look for rules that nothing calls.
6. **Write down what makes each thing refresh.** A desktop window can stay open for days, so "when the app comes to the
   front" always needs a second trigger.
7. **Test the joins:** switching person, restarting, suspending, and losing the network, with each feature on.
8. **Fail safe.** A locked keyring isn't a signed-out person. No build that kids or guests can sign in to goes to anyone until B6 is checked.
9. **Don't copy known Android bugs.** Read `docs/parity/audit/android-bugs.md` for the job's area first.
10. Time limits that must count sleep use CLOCK_BOOTTIME: Rust's `Instant` stops while the computer is suspended.

## Shape

- `core`: rules, models, protocols and note formats. No GTK, no network, no clock of its own. Android's tests are ported here.
- `engine`: server client, database, sync, playback, Connect, sharing. No GTK, so it can be tested without a window.
- `app`: GTK screens. No rules of its own.
- `vectors/`: inputs and expected answers as JSON, for rules several apps must agree on (Connect keys and frames, shared
  queue notes, settings sync, kids' rules, Wrapped!). Recorded from Android's own code, so the three apps can't drift apart.
- One "being looked at" state, defined once. The list defines "on screen" several ways; see `DECISIONS.md`.

## Jobs

Sizes are rows to build. A job over 60 rows is split between agents, by screen or by file.

**Phase 0: find out what could sink it**

| Job | Rows | What |
| --- | --- | --- |
| S0 | - | Prototypes, thrown away afterwards. (1) Gapless FLAC, with a seek just before the join and an audio tap: GStreamer's newer player has open bugs here. (2) projectM drawing inside GTK. (3) Bluetooth L2CAP and adverts from inside a Flatpak. (4) mDNS and a listening port in a Flatpak. (5) Closing the window with music on. (6) Driving the app from a test: click, type, screenshot. (7) Real Android messages recorded as `vectors/`. |
| F1 | 14 | Project skeleton, translations (25 languages from Android's), Flatpak, tests and lint on every change, a throwaway Navidrome with made-up music |

**Phase A: a good online player**

| Job | Rows | What | Needs |
| --- | --- | --- | --- |
| A1 | 86 | Server client, library, live events | F1 |
| A2 | 108 | Accounts, picker, locks, keyring, certificates | A1 |
| A3 | 99 | Playback, queue, fades, volume levelling, MPRIS | A1, S0 |
| A4 | 71 | Window, navigation, colours | F1 |
| A5 | 113 | Home, Library, Search, album, artist and playlist pages | A1, A4 |
| A6 | 77 | Now Playing, lyrics, queue | A3, A4 |

**Phase B: offline, editing and family**

| Job | Rows | What | Needs |
| --- | --- | --- | --- |
| B1 | 91 | Sync rules. Every Android sync test is ported before any file can be deleted | A1, A2 |
| B2 | 74 | Downloads and their page | B1 |
| B3 | 30 | Playlist editing, on and offline | B1, A5 |
| B4 | 44 | Loved, Anthems, Hot, Rediscover, playlist pictures | A5, B1 |
| B5 | 84 | Smart playlists, playlist folders, earlier versions, recently deleted | B3 |
| B6 | 77 | Kids, guest account, clean mode, reports | A2, A3, B1 |
| B7 | 55 | Settings sync and the rest of Preferences | A2 |

**Phase C: other devices and people**

| Job | Rows | What | Needs |
| --- | --- | --- | --- |
| C1 | 90 | Connect: be played on, sign in a device | A3, B6 |
| C2 | 44 | Connect: play on another device | C1 |
| C3 | 61 | Listening now, private listening | A5, B6 |
| C4 | 30 | One queue per person | C2 |
| C5 | 78 | Shared queues, over the server and Wi-Fi | C4 |

**Phase D: the rest**

| Job | Rows | What | Needs |
| --- | --- | --- | --- |
| D1 | 34 | Google Cast | C2 |
| D2 | 130 | Visualiser | A6, S0 |
| D3 | 129 | Wrapped! and shared pictures | A5, A3 |
| D4 | 19 | Shared queues over Bluetooth | C5, S0 |

**Phase E: finish.** Every row checked again in the installed Flatpak; animation, keyboard, screen reader and narrow-window
passes; a fresh comparison with whatever Android is by then; a week of real use.

**Last of all, asked for by Luke on 24 and 25 December 2026:** have the Android bugs found here fixed: `docs/parity/audit/android-bugs.md`,
"To add on Android" included. First take out any that Android has fixed since, and say which were only read and which were seen
happening. Give it to a new agent on Luke's work subscription (`claude-work`), not to the Claude session already working on Android: his
personal one runs out. It works on a branch in a git worktree of its own, never in `../seidr` itself, where that session may be busy, and doesn't
push, release or merge. It confirms each bug before fixing it, the ones that lose plays, edits or downloads first.
Also for it, asked for by Luke on 25 December 2026, and new rather than a bug: when the phone connects to Android Auto while it's in somebody
else's shared queue, it leaves that queue, as pressing Leave does.

## How a job runs

1. **Before:** run `android-drift.sh`, and update any rows it touches. Read the job's rows, its area's `notes.md`, the Android
   source they name, and the matching parts of `audit/`.
2. **Build:** one agent, in its own git worktree. Rules and their tests first, then the screens. Each row gets a `built` line in
   `status.tsv` with its evidence.
3. **Check:** a fresh agent given only the rows and the running app. It runs each row's check and tries to break it. It adds
   `checked`, or sends the row back.
4. **Review:** another reads the code for bugs, then the job is merged once `check-done.py JOB` passes.
5. **Luke:** at the end of each phase, a build to try and a short list of what needs human eyes or ears.

Two jobs run at once at most, on parts that don't touch. Risky rows are checked job by job, the rest once at the end of each
phase (docs/BRIEF.md, "Spend effort where it counts"). Next: whatever gets a usable app soonest (A2, A3, A5, A6). Work is committed and `status.tsv` updated row by row, so a
usage limit costs minutes, not a job.

**Never test against Luke's real server.** Tests that write use the throwaway one. Real phones, speakers and the TV are only
used with Luke's say.
