# Test vectors

`vectors/` holds inputs and the answers Android's own code gave for them, so the Rust port can be proved to agree.
Nobody wrote an answer by hand: if one looks wrong, it's what Android does (check `parity/audit/android-bugs.md`).
All data is made up. Recorded from Android's 3714b632, on a desktop JVM.

| Folder | What |
| --- | --- |
| `connect/` | account key and tag, handshakes (own, guest, share, meeting), codes, frames, every message, what's refused, mDNS text, the Bluetooth advert's bytes, places |
| `notes/` | the comments kept on the server: shared queue, own queue, Listening, Profile and Settings, lyrics offsets |
| `sharing/` | OwnRules, ShareRules, ListeningRules |
| `library/` | kids, synced settings, smart rules, stock playlists, sync planning, edits, cover ids, sorting, PINs |
| `media/` | loudness, streaming quality, volume and its steps, Cast (bytes, messages, queue), lyrics, versions, changelog |
| `vis/` | Autotune and the logo, as sequences |
| `wrapped/` | each year's look (never to change), the stats, making one |

The palette's are on `job/a4-colours` (`vectors/palette/`), with a generator of their own.

## Reading them

Each file: `about` (what the cases are, and how to feed them), `from` (Android's source files), `commit`, any shared
values, then `cases`. A case has what goes in and `out`; most have `fn` (Android's function) and `name`. Loop over
`cases`, match on `fn`, and fail on one you don't know, so new cases can't be skipped unseen.

- Bytes are hex. `{"f32": "3f800000", "is": 1.0}` is a float's raw bits (`f64` likewise): compare the bits; `is` is for
  people. Several in one string are separated by spaces.
- `{"ok": …}` or `{"refused": "IOException", "why": …}`: only that it's refused matters, not the class or the words.
- JSON inside text (comments, frames): compare it parsed, as key order isn't a rule. Parse numbers in smart rules with
  serde_json's `arbitrary_precision`, as they're written back spelled as they were.

## Traps

- **hypot**: use the `libm` crate's, and its sin, cos, exp and pow, never `f64::hypot`. glibc's differs in the last bit,
  enough to change a colour for 2105 and 2147. Work in f64 and round to f32 where Android does.
- **Compressed bytes** (frames, gzipped notes) depend on the zlib. Read Android's; for ours, compress, read back and
  compare. A gzipped note may have several members, and rubbish after the last is ignored.
- **Reading JSON** follows kotlinx.serialization: a quoted number or boolean counts, `6e0` is 6 and `6.0` isn't a whole
  number, the last of two equal keys wins, an unknown op or message is refused, null for a field that can't be is refused.
- **Kotlin's `toDoubleOrNull`** takes " 5 ", "5d", "0x10p0" and "NaN" (smart rules, Wrapped's counts), and a double is
  written Java's way (`1.0E15`).
- **Text is UTF-16 on Android**: lengths and cuts count units, and half a pair becomes "?". `trim` also takes U+001C to
  U+001F but not U+0085. Usernames compare as `equalsIgnoreCase` does (ß isn't SS).
- **Name order**: only names where Java's collation and ICU's agree are recorded. Spaces, punctuation, ø and other
  scripts still need recording on a device.
- **Random bytes** are fixed while recording: a nonce or key in a file is an input. Never reuse one.

## Recording again

    vectors/recorders/record.sh ANDROID_SOURCE        # needs the androidbuild distrobox; about two minutes
    git diff vectors                                  # what Android now does differently
    vectors/recorders/prove.py                        # Connect, its secret, proofs and locks, worked out afresh in Python
    node vectors/recorders/icu.mjs                    # names sort as ICU has them

The source is only read: the script builds a temporary copy without Android's own tests (some edit a real server), in
a network namespace with nothing in it. Give it `COMMIT=…` if the source isn't a git checkout. Recorders are
`vectors/recorders/src/*Recorder.kt`; a new case goes there, never in the JSON. Same source, same files, byte for byte.

## Not here, and what would do it

- An Android device or emulator: ICU's full name order, the whole Bluetooth advert as sent (only our bytes in it are
  here), the mDNS packet, and the name a device with none advertises.
- `SyncEngine` itself: what it does with a server and a store is in Android's `SyncEngineTest`, to be ported as tests.
