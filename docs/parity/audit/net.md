# Audit: net (connect, cast, share, Listening, HiddenLists, LiveEvents)

## Covered
- Read in full: every file in connect, cast and share, data/Listening, ListeningRules, HiddenLists and LiveEvents, playback/ListeningReporter, and their tests; areas/CON.tsv, areas/SHR.tsv and both notes files.
- CON.notes.md and SHR.notes.md compared field by field with the code: no wrong name, type, default, null rule, version, size, timeout or key derivation found.
- The key derivation vectors in CON.notes.md were reproduced by a separate Python script written from the Kotlin. They have not been compared with output from an Android device.
- LiveEvents is covered by LIB-034 to 042, SYN-075/076 and ACC-119/132: no gaps.

## Left out of the notes (not wrong, but needed)
- Whole numbers must have no decimal point (fix on CON-027; the same goes for the share and own-queue notes). This follows from the Kotlin types and how kotlinx.serialization reads integers; I did not run it.
- Which handshake a reconnect uses (new row).
- The Cast QUEUE_LOAD and item JSON that CON-129 points to (fix on CON-129).
- What an own-queue hold says when nothing plays (new row), and that a new host's room rev starts again (fix on SHR-136).

## Contradictions
- "On screen" has several meanings: CON-056 a visible window, CON-057 window focus, SHR-005 a window is open, SHR-168 not minimised or closed (asked), SET-086 minimised still counts, LIB-034 open and not suspended. Decide once and refer to it.
- Clocks: CON-050 said monotonic. Android's elapsedRealtime counts sleep (CLOCK_BOOTTIME); its uptimeMillis does not (CLOCK_MONOTONIC, as SHR-094 rightly says). Worth a rule for every timeout in the port.
- CON-061 says switching account stops the music elsewhere. In the Android code that only holds while the line is up (leaveAccount does not redial, bringBack does). Likely an Android bug: found by reading, not reproduced.

## Duplicates worth merging or linking
LIB-035/SHR-005; LIB-040/SHR-004; LIB-041/SHR-003; LIB-036/SYN-076; SYN-075/ACC-119; CON-119/SHR-173; CON-148/ACC-110; CON-091/SHR-097; CON-063/SHR-062; CON-065/SHR-135; CON-062/SHR-087; CON-064/SHR-138; CON-048 and CON-052/SHR-090 and SHR-184; CON-162/SHR-181; CON-025/SHR-139; CON-023/SHR-140; CON-024/SHR-145.

## Not checked
- The screens for these features (devices picker, sign in a device, signed-out screen, Listening now views, queue, join requests) beyond parts of a few files.
- PlaybackService, PlayerConnection, Accounts and Kids beyond the parts these features touch.
- Whether BlueZ, Avahi and Flatpak can do what the linux columns say, and whether each check can be carried out.
- Nothing was run against a real Android device, speaker or server.
