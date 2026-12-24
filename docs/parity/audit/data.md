# data audit

## Covered

Every main source in scope, read in full: `data` (except Wrapped*, Listening*, HiddenLists and LiveEvents), `sync`, `update`, `ui/accounts`, Graph, MainActivity and SeidrApp, plus playback/KidGate.kt. Their tests too, KidGateTest and MigrationTest included.

Compared with every SYN, ACC and SET row and all LIB and SMT rows (feature, behaviour and verdict). Other areas were searched by keyword for rules that live in these sources.

The kids' rules (ACC-100 to 122, SYN-050 to 054, KidGate) and the deletion rules (SYN trust, not-found, empty-list and file-pass rows) were checked condition by condition against the code. No row was found that would let a kid see or play something unapproved, or delete a file Android would keep.

## Not covered

- The linux, source and check columns, except on rows corrected here and some others in passing.
- WRP, VIS, CON, SHR and PLY rows, except where a search led there.
- LIB rows on layout, navigation, focus and cover colours, and SET rows on translations: read, not checked against their sources, which are other audits'.
- ArtPalette, Theme and the player's own code.
- Nothing was run: no build, tests or server. The comparison is by reading.

## Contradictions between rows

- SET-096 (30 s read timeout) and LIB-013 (60 s for strict calls, streams and downloads). LIB-013 is right.
- ACC-003 (a playlist with no owner is mine) and the settings lists, which need an owner. ACC-137 now says so. ACC-102 already does for the kids' lists.
- ACC-033 lists what signing out deletes and leaves playlist history out, rightly; SMT-053 and SMT.notes.md line 51 say it's cleared. The code to clear it exists but nothing calls it.

## Decisions this leaves

- Edits and plays still waiting at sign-out (new SYN row, `ask`).
- If history is deleted at sign-out as SMT-053's linux column says, ACC-033 should list it.

## Duplicates worth merging

Same rule in two areas: build once, and keep one row as the owner.

- LIB-007, SET-104; LIB-009, SET-099; LIB-014 and LIB-013, SET-096; LIB-022, SET-074; LIB-199, SET-098
- LIB-017, SET-088, SET-089, SET-090; LIB-038, SET-103; LIB-042, SET-102; LIB-092, SET-091; LIB-093, SET-093
- LIB-064, SMT-078; LIB-072, SMT-077; LIB-028, SMT-109, SMT-110; LIB-032, SMT-120; LIB-056, SMT-054
- LIB-070, SET-137; LIB-077, SET-062; LIB-122, ACC-116; LIB-145, SET-063; LIB-194, SYN-135; LIB-197, SYN-122, SYN-123
- ACC-108, SYN-050 to 054; ACC-073, SET-072; ACC-071, SET-007; ACC-084, SET-042; ACC-085, SET-043; ACC-151, SET-014; ACC-098, SET-106
- ACC-150 to 159, and the SET rows for the same settings
- SMT-093, SET-053; SMT-106, SET-055; SMT-107, SET-054; SMT-126, SET-128
- PLY-001, SYN-118; PLY-128, LIB-023
