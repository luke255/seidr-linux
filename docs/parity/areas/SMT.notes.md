# SMT notes: smart playlists, history, built-in playlists, reports, pictures

## Smart rules: every field, test and value type
Order is the picker's. The key is what goes in the JSON; it's read in any case, and an untouched key keeps its spelling.

| Type | Fields: key (label) |
| --- | --- |
| Text | title, artist, albumartist (Album artist), album, genre, releasetype (Release type), recordlabel (Record label), composer, mood, comment, lyrics, filetype (File type), filepath (File path) |
| Number | year, originalyear (Original year), playcount (Play count), rating, duration (Length (seconds)), tracknumber (Track number), discnumber (Disc number), bpm, bitrate (Bitrate (kbps)) |
| Date | releasedate (Release date), dateadded (Date added), lastplayed (Last played), dateloved (Date loved) |
| Yes/no | loved, compilation, hascoverart (Has cover art) |
| Playlist | id (Playlist) |

Picker order: title, artist, albumartist, album, genre, year, originalyear, releasedate, dateadded, lastplayed, playcount, loved, dateloved, rating, id, duration, tracknumber, discnumber, compilation, releasetype, recordlabel, composer, mood, bpm, comment, lyrics, hascoverart, filetype, bitrate, filepath.

| Test key (case-sensitive) | Label | Types | Value |
| --- | --- | --- | --- |
| is, isNot | is, is not | text, number, date, yes/no | one |
| contains, notContains, startsWith, endsWith | contains, doesn't contain, starts with, ends with | text | one string (may be empty) |
| gt, lt | is more than, is less than | number | one |
| before, after | is before, is after | date | one |
| inTheLast, notInTheLast | is in the last, isn't in the last | date | days: whole number >= 0; reads 7 or "7", writes 7 |
| inTheRange | is between | number, date | array of exactly two |
| inPlaylist, notInPlaylist | has the song, doesn't have the song | playlist | playlist id, not empty |

- Read: text must be a JSON string. Numbers may be quoted. Yes/no may be true or "true". Dates use the first 10 characters.
- Written: whole numbers without a decimal part, dates yyyy-mm-dd, real booleans.
- Shape: `{"all"|"any":[node…], "sort":"-a,+b", "limit":50, …kept keys}`; node is `{test:{field:value}}` or `{"all"|"any":[…]}`; anything else is kept raw.
- Sort: 29 fields (all but id) plus `random`; `artists` and `albumartists` are read and labelled too. `order: desc` flips every key.
- Compare rules as JSON values (key order ignored), never as text.

## Navidrome's own API used here
- `POST /auth/login` {username,password} gives `token`. Send `x-nd-authorization: Bearer <token>`. A 401 signs in again once. 404 or an HTML reply means not Navidrome. Any other 4xx is a refusal, and retrying won't help.
- One login at a time, however many callers ask: Navidrome limits how often.
- JSON bodies must be typed exactly `application/json`. With a charset, Navidrome takes a playlist POST for an M3U import.
- `GET /api/playlist`, `GET|PUT|DELETE /api/playlist/{id}`, `POST /api/playlist`; fields id, name, ownerName, public, rules, uploadedImage, externalImageUrl. PUT keeps the fields left out.
- `POST /api/playlist/{id}/image` multipart `image`; `DELETE` the same address.
- `GET /api/song?_sort=play_count&_order=DESC&_start=&_end=`; fields id, playCount, playDate, missing. Total in `X-Total-Count`.
- `GET /api/scrobble?_sort=submissionTime&_order=DESC&_start=&_end=`; id, mediaFileId, submissionTime (seconds). Needs 0.59.
- Versions: pictures need 0.61. Field names were checked against 0.64.

## Must match other devices exactly
- Playlist names `Bad: Songs`, `Bad: Art`, `Bad: Lyrics` (English always; matched trimmed, any case). Hidden prefix: `Bad:` after leading spaces, any case.
- Built-in keys `loved`, `anthems`, `hot`, `rediscover`. Synced as `star.<key>` with an ISO 8601 time, or null, in `Seidr: Settings`. Unknown keys are kept. Plays of a built-in list use the same key in the synced last-played map.
- `hide_bad_playlists` is a synced setting. The Reporting switch is not: it's per device, server and login.
- Pictures: 1200 x 1200 JPEG, quality 90.

Not shared, but keep the values: download ids `starred:starred`, `stock:<key>`; history 30 versions, 90 days; built-in lists 50 songs, refreshed at most every 30 min; Hot 90 days and 2 plays; Rediscover 182 days and 5 plays; Anthems 2 plays; pages of 200 songs and 1000 plays; 1000 hidden queue entries; Undo for 5 s.

## State, and what it needs from other areas
- History: a `playlist_version` table (id, playlistId, name, songIds joined by newline, savedAt, deletedAt, rules, owner). Fed by the library's fetches and listings, the native listing and the smart editor; cleared by sign-out.
- Smart ids: memory only, from the native listing, cleared on account switch. "Navidrome here" is a per-device flag.
- The native listing is fetched by the pictures code whenever the Subsonic listing's ids or covers change; smart playlists live off the same reply. Don't port one without the other.
- Reports need the playlist editor, the pending edit queue, live events and the queue's hide/restore.
- Built-in lists need the response cache (offline), kid rules (filter), the sync engine (claims) and settings sync (stars).
- Framing is shared with profile pictures. The gap's colours need the cover-colour code.

## Traps
- An unknown field name is accepted by Navidrome and matches nothing. Never offer a free-text field.
- Smart playlists bump `changed` on every read, so it can't be used to spot a change.
- Subsonic `readonly` also marks other people's ordinary playlists. Smart means readonly and mine, or in the ids set.
- Never decide a Bad: playlist is missing from a cached list, or duplicates appear.
- Empty built-in lists never delete downloads. Short or unordered replies must be errors.
- Restoring fixed songs only runs when the block list changes, not on queue edits: a shuffle rebuilds the queue in steps, and a half-built one would drop entries.
- Hiding the playing song: remove everything else first, the current one last.
- Android's image decoder applies EXIF orientation by itself. Most Linux ones need telling.

## Tests to turn into shared vectors
SmartRulesTest (seven real rule sets that must round-trip), PlaylistHistoryTest, StockRulesTest, StockSourceTest (needs a stub server), PictureFrameTest, BadReportsTest, and HiddenQueueTest (playback area).

## Likely Android bugs (from reading; none were reproduced)
1. Restore on a smart version that differs only by name does nothing but says "Rules restored". `restore` takes a name and the screen never passes one (SMT-061).
2. A refused new smart playlist (4xx) says "needs the server"; the real reason is only logged.
3. A server-side limit of 0 blocks saving any other edit. A kept non-integer `limit` or non-string `sort` overwrites one the user then sets.
4. The number parser takes NaN and Infinity, which aren't valid JSON. "1,000" reads as 1.
5. Undoing the delete of a smart playlist whose rules couldn't be fetched makes an ordinary playlist without saying so.
6. A transparent PNG that fills the frame gets black where it was clear.
7. History's "missing means deleted" is fed by the lenient client, so a stale cached listing can briefly mark a new playlist deleted. The next live listing corrects it.
8. The test `starterIsEditableButNotYetSaveableAsIs` doesn't match the code, which saves it (SMT-046).

## CLAUDE.md or comments against the code
- `StockStars` calls the stars this device's own ("kept here"), and so did the changelog at first; settings sync now shares them.
- "Report conflict" text exists, but adding and removing never return a conflict.
