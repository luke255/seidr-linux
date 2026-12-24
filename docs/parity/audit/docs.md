# Audit "docs": CHANGELOG, README, website, showcase, pictures, CLAUDE.md

## Covered
Read in full from the frozen copy: CHANGELOG.md (every bullet, 1.21.0 to 1.0.0), README.md, the text and
metadata of docs/index.html, docs/showcase.tsv, docs/pictures.tsv, CLAUDE.md. Also docs/wrapped-playlists.md,
SECURITY.md, CONTRIBUTING.md and the first two thirds of scripts/release.sh. All ten areas were read: id, feature, behaviour and verdict of
every row, and the linux column where it was over 60 characters or the verdict wasn't port. Each claim was then
matched to a row from that reading. Result: 7 new rows, 13 corrections (10 rows).

## Not covered
- The source and check columns were read only for the rows corrected here, so wrong file names or weak checks elsewhere
  are not found. The *.files.tsv and *.strings.tsv files were not read; of the notes, only the parts about bugs.
- Numbers in rows (timeouts, thresholds, colours) were compared with the documents, not re-checked in the code. Code was
  opened only to confirm the findings below.
- Pictures and clips were not looked at, only their descriptions. Nothing was run.
- Superseded changelog behaviour (View as a kid, Saved albums, Recently saved, QR pairing, codes for playing,
  "wherever each of you is") was checked to be absent, not given rows.

## Documents that disagree with the code (follow the code unless said)
- Playlist history on sign-out: CLAUDE.md says cleared, PlaylistHistory.clear is never called. An Android bug; do what the document says.
- CLAUDE.md, Avatars: "kept on the device otherwise". The picture is only offered where the server takes one (ACC-064 is right).
- README: kids' devices pick up approvals "straight away". Up to 60 s (ACC-119).

## Contradictions between rows (each needs one answer)
- What counts as away or off screen: SET-086 says minimised counts as on screen; LIB-034 and WRP-093 stop when suspended, and
  VIS-069 and WRP-093 when minimised. ACC-028, ACC-029, SHR-168, SYN-070, SET-085, CON-009, CON-056 and CON-057 depend on it too.
  Suggest one shared "being looked at" state, defined once.
- Per-person keys: ACC-013 says key by account id on Linux; SET-010 and the other SET setting rows, VIS-118, WRP-041 and ACC-131
  say by username alone. For local storage ACC-013 is safer; synced names stay as they are.
- Closing the window: PLY-020 is an open question, while SET-029, SET-036, ACC-030 and SYN-110 already assume its suggested answer.
- Always dark: LIB-202 and SET-015 ask it, while PLY-100, LIB-205 and WRP-043 are written as if dark is settled.
- Presets in a Flatpak extension: SET-022 against VIS-023 (corrected in docs.fix.tsv).
- Sizes in 1024s or 1000s: LIB-227 against SYN-172 (corrected). SYN-108's "free up N MB" divides by 1,000,000 on Android; use the same format.

## Same thing in more than one row (merge, or name one as the owner)
- Questions: LIB-202 = SET-015 (dark); PLY-088 = SET-095 (play by name); PLY-020, SYN-082, CON-094 and ACC-029 are one decision
  about living without a window, with SHR-168 close to it.
- Private listening: PLY-119, PLY-120, PLY-160 = SHR-057, SHR-059, SHR-060.
- Clean mode: PLY-118, PLY-158, PLY-159 = ACC-128, ACC-129, ACC-130; SHR-132, SHR-133 = ACC-133.
- Last queue: PLY-161 = SHR-175. Where to play: PLY-041 = CON-119 = SHR-173.
- Bad: Songs in the queue: PLY-061, PLY-062 = SMT-103, SMT-104.
- Playlist edits: LIB-105, LIB-170 to LIB-177, LIB-192 to LIB-194 = SYN-132 to SYN-152. Rename: SMT-043.
- Share as picture: LIB-151, LIB-152 = WRP-098, WRP-106 to WRP-108.
- Reachability: LIB-017 = SYN-077 = SET-088 to SET-090. Address tidying: ACC-038 = CON-118 = SET-073. Plain http: ACC-041 = SET-097.
- https to http, and the certificate's own client: LIB-014, ACC-077, SET-096.
- Synced settings: ACC-150 to ACC-167 = SET-011, SET-047 to SET-066. Recently deleted: SMT-062 = SET-051. Reporting: SMT-093, SMT-107 = SET-053, SET-054.
- Visualiser settings: VIS-021, VIS-060, VIS-111 to VIS-114 = SET-018 to SET-022. Certificates: ACC-079, ACC-082 to ACC-086 = SET-039 to SET-043.

## Not rows, but worth keeping in the Linux project's own notes
- "Not planned" (README): several servers in one library, servers without the Subsonic API, music kept only on the device.
- Ask before adding a library beyond the agreed core (CLAUDE.md).
