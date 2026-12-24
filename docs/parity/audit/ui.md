# UI audit (everything in `ui/` except player, wrapped and accounts)

12 corrections in `ui.fix.tsv`, 2 new rows in `ui.new.tsv`. Read from the source only: nothing was run or seen on a device.

## Covered

- Source, in full: shell and navigation, theme and palettes, Home, Library, Search, Playlist, Album, Artist, built-in playlists, Downloads, Settings, sign-in, signed-out, sign in a device, kids, smart rules, history, log, licences, What's new, visualiser settings, and all of `ui/components`.
- Lists, in full (id to linux columns): LIB, SET, SMT, ACC. In WRP, the share card rows (095-110); in VIS, the settings rows.

## Not covered

- PLY, SYN, CON, SHR and the rest of WRP and VIS were only searched for what these screens touch.
- The colour constants in Palette.kt and ArtPalette.kt were compared with LIB-203 to LIB-224 by eye, not one by one.
- Only the rows' behaviour was checked throughout; the `source` and `check` columns were not checked systematically.
- Layout sizes were compared only where a row states them. Translations were not looked at.

## Contradictions

- LIB-227 (1024-based sizes, "don't mix" with g_format_size) against SYN-172 and SYN-181 (use g_format_size). Corrected towards LIB-227.
- LIB-168 against LIB-150 and WRP-098: the rights row left out Download, star and Share as picture. Corrected.

## Same thing in more than one area: give each one owner

Merge or cross-reference; the first id is the fuller or more natural home.

- Always dark, one question asked twice: LIB-202, SET-015
- Play by name: PLY-088, SET-095
- Where should it play?: SHR-173, CON-119
- Server check: LIB-017, SET-088
- Account change resets pages: LIB-092, SET-091, ACC-011
- Opening from a notification: LIB-093, SET-093
- Held arrow keys: LIB-100 (replace), SET-108 (adapt). The verdicts differ.
- Cover cache: LIB-199, SET-098
- Fixed cover address: LIB-022, SET-074
- Replies per account: LIB-009, SET-099
- No https to http: LIB-014, SET-096
- Create a smart playlist: SMT-002, LIB-137
- Unencrypted server warning: ACC-041, SET-097
- Address tidying: ACC-038, SET-073
- Playlist menu and rights: LIB-168, LIB-169, SMT-004, SMT-045, SMT-055, LIB-179
