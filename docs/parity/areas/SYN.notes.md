# SYN: offline sync, downloads, database, playlist editing

## Formats and numbers that must match
Nothing in this area is a protocol between devices: the database and files are private to one install.
What the server sees must behave the same:
- Error 70 = not found. Error 40 = wrong login (waiting edits kept); 40 to 50 = waiting plays kept.
- `getPlaylists`, `getPlaylist`, `getAlbum`, `getStarred2` feed sync. `updatePlaylist` with `songIdToAdd`,
  `songIndexToRemove`, `name`, `public`. `createPlaylist` with `playlistId` + every `songId` replaces a list
  (reorder and undo-remove only). `deletePlaylist`. `scrobble` with `time` (ms) and `submission=true`.
  Writes are POST forms (OpenSubsonic `formPost`).
- `download.view?id=` for files; `getCoverArt.view?id=&size=600` for kept covers.
- Source ids: `playlist:<id>`, `album:<id>`, `stock:<key>`, `starred:starred`. Owner id: `<pool>|<username>`.
- Cover id patterns: stamp `_[0-9a-f]{8,}$`; disc `dc-([A-Za-z0-9]+)[:_][0-9]+` to `al-<id>`; `mf-` means the
  song's own art, so its album's is `al-<albumId>`.
- Numbers: full re-check 24 h; periodic 45 min; retry after 1 min; downloads back-off 30 s doubling; network
  settle 1.5 s; unreachable probe 30 s; burst wait 1 s; reserve 300 MiB; progress 400 ms; covers re-checked
  30 days; lyrics 1000 a run; keep-openable at most every 15 min; read timeout 60 s, connect 8 s;
  "already added" check 3 s; Undo 5 s.

## State, and what it leans on
- Accounts: profiles, pools, active account, signed-out versus unreadable logins.
- Kids: the approved list, fetched fresh and strictly for each pass, or an error (never an empty stand-in).
- Built-in playlists: the Stock source, which must throw rather than return empty.
- Player: the current song id (protected from deletion), and a call to sweep on each song change. When music
  plays elsewhere from this device's files (Cast relay), that song must be protected too.
- Library: playlist-changed events, the response cache (lyrics and lists offline), reachability.
- Hidden lists: ringing one after a listing change.
- `pending_edit` is also read by problem reports, and `playlist_version` belongs to playlist history; both
  live in this database.

## Traps the code warns about
- Never let the lenient (cached) client feed sync. Use separate types.
- Hold one lock for a whole pass, the Download-off write, sign-out and the downloader's commit.
- Re-check that the source still exists when writing results: it may have been switched off meanwhile.
- Judge trust on the full list, then apply the kids' filter. The other way round, counts never match.
- A new approved list counts as applied only after a pass with no failures.
- Navidrome smart playlists change on every read: a full fetch each pass is right.
- Listing counts can differ from the full fetch (missing files). Only the full fetch's own count is compared,
  except that an empty playlist needs the listing to say 0 too.
- Cancellation must pass through every catch-all; it isn't a failed source.
- fsync before rename, for songs and covers, or a power cut leaves empty files.
- If-Range or a resume can join two versions of a file.
- Rename over a file that's being played is fine on Linux; so is deleting one that's open.
- SQLite caps bound parameters (chunks of 500).
- Desktop focus changes constantly: rate-limit the "came to the front" trigger.

## Tests to make into shared vectors
All pure or against the fake server in Fakes.kt; carry over every case, with the same names:
SyncEngineTest (41), SyncPlannerTest (5), SharedPoolTest (4), EditResolverTest (10), DownloadRulesTest (5),
BatchTrackerTest (5), StableCoverIdTest (3). MigrationTest's idea (old schema in, everything still there)
applies from Linux schema 2.
Worth adding, untested on Android: source switched off mid-fetch; claims gone mid-download; gate lists
unreadable; replay stopping half way; code 40 against other codes; HTTP 502 for edits and plays.

## Likely Android bugs (read from the code, not reproduced)
1. A proxy's HTTP 502-504 loses plays. CLAUDE.md and the client treat those as "out of reach", but Retrofit
   throws HttpException, which isn't an IOException: `NowPlaying.scrobble` logs "rejected" and drops the
   play, and `Logins.catchUp` deletes waiting ones. Linux: map 502-504 to "unreachable".
2. The same for edits: `PlaylistEditor.attempt` and `add` catch only SubsonicException and IOException, so a
   502 neither queues the edit nor shows a message, and escapes to the caller (probably a crash).
3. A write that times out after the server did it is queued and replayed, so an add can go in twice. Linux
   could compare with a fresh fetch before replaying an add.
4. `MusicFiles.delete` removes everything starting `<id>.`, so deleting `a` would also delete `a.b.flac`. Ids
   that differ only in odd characters also share a file name. Harmless with Navidrome's ids, maybe not others'.
5. A `.part` isn't cleared when a row's size or suffix changes. If the server sends no ETag or Last-Modified
   there's no If-Range, so a resume could join two versions; only the length is checked.
6. Downloads page: "Everything is downloaded" depends on the batch, which covers every account on the server,
   but the rows below are only mine. While another account's songs download, the Queue card can be empty.
7. A run cancelled by the Wi-Fi switch leaves its row "downloading" until the next run starts.
8. A song whose real size never matches the listing's is downloaded in full, fails, and is tried again on
   every pass, for ever.

## Where CLAUDE.md and the code differ
- 502-504 (above).
- "Files are deleted only in `SyncEngine.filePass`": DownloadWorker also deletes, for songs unclaimed before or
  during download, and the old version after a re-download.
- `EditResolver.move`, `MusicFiles.usedBytes` and `OfflineSource.enabled = false` are never used by the app.
- "Not-found must be confirmed" can't tell a deleted playlist from one its owner stopped sharing: both go.
