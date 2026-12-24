# LIB notes: server, library, browsing, theme

## Must match other devices or the server exactly

- Subsonic auth: `u`, `t` = md5(password + salt) lowercase hex, `s`, `v=1.16.1`, `c=seidr`, `f=json`, in the query even on POSTs. Paths `/rest/<endpoint>.view` under the server address's own path.
- Navidrome native: `POST /auth/login`, then `x-nd-authorization: Bearer <token>`. JSON bodies typed `application/json` with no charset (with one, a playlist POST becomes an M3U import). `/api/events?jwt=<token>` is SSE.
- Hidden playlists between devices (`Seidr: Listening`, `Profile`, `Settings`, `Queue`), `Seidr: Kids …`, `Bad: …` and `Seidr: Wrapped! <year> (<user>)`: the names are the protocol. Hide them from day one, or a half-built Linux app shows them to the user, who may delete them.
- Colour sent in Connect: a theme key, `neutral`, or `hue:%.1f` with a point whatever the locale.
- Song order strings `title:asc` and so on; theme keys are the lowercase names.
- Playlist play times are epoch milliseconds, merged by settings sync, newest wins. Built-in playlists go by their key.
- Private to the app, free to change: the last-seen store's file names, the cover cache, the per-install cover salt.

## State, and what it needs from other areas

- Reachability drives greyed-out songs, the Offline pill, sync on reconnect, cover retries and the player's stall handling (SET holds the probe loop, SYN the sync, PLY streams).
- "Music changed", "kid rules changed" and "annotations changed" are broadcasts from live events; pages debounce them separately.
- Library filters everything by kid rules (ACC) before any view sees it. Keep it there.
- Playlist writes, undo and conflicts are SYN's editor; this area only shows results. History (SMT) is fed by every full fetch here.
- Built-in playlist rules, smart rules editor and picture framing: SMT. Shared card and story: WRP. Listening cards, strip and badges: SHR. Queue model: PLY.
- Download badges read SYN's index. "Downloaded" means the songs are here; the switch means "I asked for this". They differ on purpose.
- An account switch clears all of it. Every late reply must check who it was for.

## Traps, mostly from comments

- Never let a cached reply reach sync or an edit. Two client types, checked by the compiler.
- A cancelled request is neither a failure nor a success. Counting it made the offline state flash.
- 502 to 504 are "unreachable"; 500 and 404 are answers.
- Keep only bodies saying `"status":"ok"`, and replace files atomically: an empty file once stood in for a playlist.
- Smart playlists bump `changed` on every read: comparing it for them reloads for ever.
- Navidrome sends no event for a playlist made or deleted: hence the 60 s look.
- Navidrome restamps cover ids (`_<hex>`) whenever something changes; comparing raw ids makes covers blink on every edit.
- `readonly` is true for other people's ordinary playlists too, so smart = readonly and mine, or known from the native list.
- `getTopSongs` takes the artist's name, not id, and needs the server's Last.fm agent.
- Older Navidrome ignores `starred=true` and returns everything: check each row's own flag.
- Setting a user's password sends the whole user back, or Navidrome clears the rest.
- Loves and plays send the same events: sync Loved only if the set changed.
- A playlist can hold a song twice. Never key rows, removes or drags by song id alone.
- Collation must not go by code point (accents, Chinese), nor by exact case.
- Usernames: trimmed, any case.
- Dates for stars come in two formats. Compare instants.
- Theme changes repaint everything: 12 steps, with the wash animated apart. CSS reloads in GTK cost the same way.
- The palette thresholds were tuned on about 1,100 real covers at 112px. Copy every constant and the order of the rules; change none to suit one cover. The ledger rows summarise: `ArtPalette.kt` is the reference.
- libprojectM draws to the default framebuffer, which GtkGLArea doesn't use. Check early (VIS).

## Tests to turn into shared vectors

- `ArtPaletteTest` (synthetic covers; each rule has one) and `PaletteTest` (contrast, LCh round trips). Better still: dump the chosen hues for a folder of covers from Android and compare.
- `TrackSortTest`, `LibrarySortTest`, `NameOrderTest`, `StarTest`, `PlaylistChangesTest`, `ServerStatusTest`, `ArtPagesTest`, `TopSongsTest`: all pure, port one for one.
- No Android tests exist for: search's top result, playlist rights, the fallback rules (502 to 504, cancelled, known offline), the store's keys, SSE parsing and back-off, `NavidromeApi.page`. Write them for Linux.

## Likely Android bugs, or disagreements (found by reading; none reproduced)

1. `SearchVm.onQuery` catches every exception, cancellation included. Typing while a search is in flight can show an error until the next result; clearing the box then can leave one behind. On a real failure the last query's results stay under the error.
2. `Library.setSongStarred` catches cancellation the same way, so leaving at the wrong moment puts the heart back although the server may have taken it.
3. Library's Albums: badge and Downloaded filter only count albums switched to download. Playlists, artist pages and the album page itself count songs already here, so one album can be "downloaded" on its page and not in the list.
4. Library's Artists with Downloaded on includes artists whose songs are only queued or failed, and goes by the song's artist id, so an artist who is only an album artist can be missed.
5. A multi-disc album with a song lacking a disc number gets a heading reading "Disc null".
6. The Delete playlist text says "removed from the phone" on tablets and TVs too.
7. Home's Artists adds up plays only from the 500 most played albums, Library's Most played from all: order can differ slightly far down.
8. Opening Library from a Home arrow doesn't close full-screen art or a story. Harmless today, as neither has an arrow.
9. A comment on the Recent order says "on this device"; play times have since been synced.
10. CLAUDE.md puts only Settings at the rail's foot; the account button is there too.

## Smaller choices for whoever designs the Linux screens

- One click plays a row on Android. GNOME lists also activate on one click, so the ledger assumes that; multi-select would be new.
- Rows of cards need scroll buttons for mice.
- Search offline could still match playlists and downloaded songs; Android just fails.
- "Play opens Now Playing" makes less sense if the desktop gets a player bar.
