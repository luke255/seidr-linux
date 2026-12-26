# Suspected Android bugs, checked

Every bug or disagreement listed in `areas/*.notes.md`, traced through the frozen Android copy (1.21.0 plus the
uncommitted work it held). **All by reading: nothing was run, built or reproduced.** Paths are under
`app/src/main/java/eu/bradshaw/seidr/`. An id such as SYN-n1 is item 1 of the bug list in `SYN.notes.md`; it isn't a feature row.

Of 77 items: **48 confirmed by reading** (47 distinct: ACC-n7 and SET-n6 are the same), **24 ruled out** (by design, can't
happen today, or only a comment or document), **5 uncertain**. Four more turned up on the way (at the end), and three while Cast was ported (marked D1).

"Confirmed" means the code does it. How often it happens is a judgement, given where it matters.

## The first claim: a proxy's 502-504

**True, and wider than the claim.** Retrofit 3.0.0's `HttpException` is a `RuntimeException` (checked in the cached jar), not an
`IOException`. The strict client lets a 502-504 through (`data/api/SubsonicClient.kt:66-80`): it marks the server
unreachable, but converts nothing. So everything that catches `IOException` to mean "out of reach" misses it. HTTP 500, 429, 403
and a web page sent with a 200 (a captive portal over http) take the same path.

- **Plays now: lost.** `playback/NowPlaying.kt:20-24` logs "rejected". See SYN-n1.
- **Queued plays: lost, all of them in one pass.** `sync/Logins.kt:86-98` deletes each in turn. **Unless an edit is waiting too:**
  the edit's replay throws first, the pass gives up, and the plays survive it.
- **New playlist edits: neither saved nor reported, and probably an app crash.** See SYN-n2.
- **Queued playlist edits: safe.** That part of the claim is wrong: `sync/PlaylistEditor.kt:193-215` lets the exception out before
  its delete, so they wait for the next pass.
- **Downloads and claims: safe.** `sync/SyncEngine.kt:130,149,173` catches every exception and keeps what it had.

One fix covers all of it: have the strict client turn 502-504 into an `IOException`, and in `catchUp` delete a play only when
the server itself answered with a refusal (a `SubsonicException` outside 40..50), never on an unknown exception.

**For Linux, from the Android session:** LMS answers calls it doesn't have with its web page and a 200, and `Listening.announce`
relies on that to stop calling `reportPlayback`. So "not Subsonic" needs an error of its own there, told apart from "out of reach".

## Confirmed by reading

### High

**[Fixed on Android 24 December 2026, uncommitted then] SYN-n1. A proxy's 502-504 loses plays, queued ones included** (data loss)
- Where: `playback/NowPlaying.kt:17-25`, `sync/Logins.kt:86-98`; reached from `sync/SyncCoordinator.kt:68` (own account) and `:98` (others).
  Cast (`cast/CastPlayer.kt:374`) and shared-queue plays (`share/ShareSession.kt:788`, already marked as logged) go the same way.
- Seen: plays missing from the play log, so from Hot, Rediscover and Wrapped!. No message.
- When: a sync while Navidrome restarts behind its proxy. Opening the app asks for one without waiting to see if the server is
  there, as does the 45-minute worker. The sync that follows a successful ping is safe.
- Fix: as above.

**[Fixed on Android 24 December 2026, uncommitted then] SYN-n2. The same answer to a playlist edit escapes to the screen** (edit lost)
- Where: `sync/PlaylistEditor.kt:61-72, 81-90, 100-106`; callers `ui/AppActions.kt:127-146`, `ui/screens/PlaylistScreen.kt:322,346,422,444,467`,
  `data/BadReports.kt:110`. No `CoroutineExceptionHandler` or uncaught-exception handler anywhere in the app.
- Seen: the change isn't kept and there's no message; most likely the app closes. Adding one song throws even earlier, checking
  whether it's already there (`AppActions.kt:132`). Create and Copy catch everything, so only say they failed.
- Not proved: the crash itself. It follows from how coroutines treat an uncaught exception, but nobody has seen it.
- Fix: the same `IOException` mapping; add a last-resort `catch` in `attempt`.

**VIS-n2. A loved preset that's no longer in the pack crashes the visualiser** (no data loss)
- Where: `vis/VisEngine.kt:200, 211-218` picks loved ones without checking the pack; `vis/PresetPack.kt:77` throws `IOException` on the GL thread.
- Seen: the app closes at random while visualising, or on preview. Can't happen until a manifest update drops a preset someone loves.
- Fix: choose loved presets only from the pack's list, and skip one that can't be read.

### Medium

**SYN-n3. A write that times out after the server did it is done again** (duplicate, or a wrong removal)
- Where: `sync/PlaylistEditor.kt:67-70, 87-89, 193-215`; `sync/EditResolver.kt:15-20`.
- Seen: a song twice in a playlist. For a song that was in it twice, removing one copy can remove both. Renames are safe.
- Fix: keep the count seen before the edit, and compare it with a fresh fetch before replaying.

**CON-n1. Casting with repeat one logs only the first play** (plays lost)
- Where: `cast/CastPlayer.kt:358-364` stops at "same key", so `scrobbled` stays true. Local playback counts each (`playback/PlaybackService.kt:334-343`).
- Seen: an hour of one song on a speaker counts once. The same with repeat all and a one-song queue.
- Fix: treat a new item id or a jump back to the start as a new round.

**SMT-n5. Undoing the delete of a smart playlist can bring it back as an ordinary one** (rules lost from it)
- Where: `ui/screens/PlaylistScreen.kt:466-473`: a failed rules fetch becomes null and the delete goes ahead.
- Seen: it stops updating itself, with no word why. Its rules are usually still in Recently deleted.
- Fix: if the rules can't be fetched, use the last ones in history, or don't delete.

**ACC-n6. The plain-http warning comes after the login has been sent** (security)
- Where: `ui/screens/LoginScreen.kt:98-101`: the probe goes first, with a token and salt that can be used again.
- Seen: "Go back" looks safe but isn't. Only for an http address on the internet.
- Fix: check `PlainHttp.exposed` before the probe.

**ACC-n1. The same username on two servers shares settings**
- Where: `data/Settings.kt:66-69` keys by name alone; `data/SettingsSync.kt:122-127,140` sends them per account.
- Seen: one account's colour, stars and playlist order appear in the other; one server is sent the other's playlist ids. Needs two
  servers with the same name on both.
- Fix: key by `Profile.id`, copying the old values across once.

**SYN-n8. A song whose size never matches is downloaded for ever**
- Where: `sync/Workers.kt:201-206` deletes the finished file; `sync/SyncEngine.kt:206` queues it again on every pass.
- Seen: "Failed" in Downloads, and the whole file fetched every 45 minutes (battery, and data if Wi-Fi only is off). With Navidrome,
  until a rescan puts the size right.
- Fix: stop after a few tries at the same size, or believe `Content-Length`.

**SHR-n2. A request to join isn't notified if the app is left after it arrives**
- Where: `share/ShareSession.kt:614-622`; the comment at `ui/components/JoinRequests.kt:35` says otherwise.
- Seen: the friend waits; the question is still there on coming back to the app.
- Fix: notify for anything still waiting when the app goes to the background.

### Low

| Item | Where | What the user would see | Fix |
| --- | --- | --- | --- |
| WRP-n5 | `data/WrappedMaker.kt:164-169` | One 403 (say, from a proxy) or a web page in place of the login: no Wrapped! made on that device for that year, ever | Retry a few days running before writing `NEVER` |
| ACC-n2 | `ui/accounts/WhoScreen.kt:252-263`, `data/Account.kt:26` | Forgot your code, with no signal: "wrong password", and a try used up | Tell a refusal from no answer |
| ACC-n3 | `data/Account.kt:87` | A kid with a made-up password has none to type for a forgotten code. An admin can set a new one on the server, or remove and re-add them | Let the grown-up's password in too |
| ACC-n8 | `ui/screens/KidAccounts.kt:203-212` | Check fails after the account is made: trying again says it exists. Taking it over resets the password, so it can be recovered | Keep the password for the retry (Linux does) |
| ACC-n7, SET-n6 | `data/Settings.kt:624-629` | `HTTPS://host` can't connect (it becomes `http://HTTPS://host`) | Ignore case |
| CON-n6 | `connect/ConnectProtocol.kt:648-659`, `connect/Connect.kt:389`, `connect/ConnectSession.kt:720` | A device that has since signed in or out: "couldn't reach" and retries, never the message written for it | Send a refusal before closing |
| CON-n2 | `cast/CastPlayer.kt:124-126`, `connect/ConnectSession.kt:202,291,521` | Moving from Cast to another Seiðr: the shuffle button may be wrong | Send `shuffle` |
| D1 | `cast/CastPlayer.kt:320-322, 452, 462` | A pause pressed, or the queue emptied, while a song loads on a speaker goes to the session that's ending: it plays anyway | Send it once the load has answered (Linux does) |
| D1 | `cast/CastPlayer.kt:168-169, 566-570` | Skipping and then seeking before it has loaded: the first load's report is taken for the second's, so the bar shows the start for a moment | Count a report only once the earlier loads are answered (Linux does) |
| D1 | `cast/CastPlayer.kt:554-560` | A jump the speaker refuses leaves the song loading: nobody looks at the answer | Load it afresh (Linux does) |
| CON-n3 | `connect/Connect.kt:456,475-485,583` | A TV playing for a guest, with Let anyone play here off, vanishes from its owner's Play on list until it ends | Advertise something while there's a session |
| VIS-n5 | `ui/screens/VisualiserSettingsScreen.kt:55`; the warning is only at `NowPlayingScreen.kt:427-438` | Preview flashes with no warning first. Needs loved or hidden presets on a device where the visualiser was never opened | Ask in the activity, whoever opens it |
| VIS-n1 | `vis/VisEngine.kt:213-219` | A loved preset too heavy for the device keeps coming back and stuttering | Leave hidden ones out of `loved` |
| VIS-n4 | `vis/VisEngine.kt:87,173-191` | Back stops at a preset that won't load | Drop it from the history |
| SMT-n1 | `ui/screens/HistoryScreens.kt:57-59,193`, `data/SmartPlaylists.kt:80` | Restoring a version that differs by name only says "Rules restored" and changes nothing | Pass the name |
| SMT-n2 | `data/SmartPlaylists.kt:126-128`, `ui/screens/SmartRulesScreen.kt:167,185`, `strings_library.xml:49` | Rules the server refuses: "Couldn't create the playlist (needs the server)" | Return the reason |
| SMT-n4 | `ui/screens/SmartRulesScreen.kt:509`, `data/SmartRules.kt:296` | "1,000" is saved as 1; "NaN" fails with an unhelpful message | Stricter parsing |
| SMT-n6 | `ui/components/PictureCrop.kt:100-120` | A see-through PNG gets black where it was clear | Always paint the background first |
| SMT-n7 | `data/Library.kt:192-202`, `data/PlaylistHistory.kt:63-72` | A playlist may show in Recently deleted for a moment after an old listing is served; rights itself | Ignore cached listings |
| LIB-n3 | `ui/screens/LibraryScreen.kt:256-261` against `:379,384` | An album whose songs are all here has no badge in Library, though its own page says downloaded | The playlists' rule |
| LIB-n4 | `ui/screens/LibraryScreen.kt:368-369` | Downloaded artists include queued and failed ones, and miss album-only artists | Only `DONE`; go by album artist too |
| LIB-n1 | `ui/screens/SearchScreen.kt:87-101` | Typing fast can flash "Search failed"; old results stay under a real error | Rethrow cancellation |
| LIB-n2 | `data/Library.kt:496-506` | A heart can go back though the server took it. Narrow: its two callers outlive the screen (`AppActions.kt:83`, `PlaybackService.kt:695`) | Rethrow cancellation |
| LIB-n7 | `ui/screens/HomeScreen.kt:123,129` | Home's Artists order can differ from Library's far down | Leave it |
| LIB-n6 | `strings_library.xml:120` | "Removed from the phone" on tablets and TVs | "This device" |
| SHR-n3 | `ui/screens/HomeScreen.kt:174`, `ui/player/TogetherDialog.kt:102-105` | A people button that opens on nobody to join | The same test in both |
| SHR-n4 | `share/ShareSession.kt:940` | A kid's song that breaks the limit in a race disappears with no reason | Set `no` |
| SHR-n5 | `strings_share.xml:27`, `share/ShareSession.kt:1066` | "'s phone has no signal" for a TV | "Device" |
| SET-n1 | `update/Updater.kt:94,177` | A failed check, or one held back on mobile data, waits 30 minutes | Set `lastCheck` on success only |
| SET-n2 | `update/Updater.kt:132-160`, `ui/screens/SettingsScreen.kt:327-329` | A failed install says "You have the latest version", and the offer goes for a while | A message of its own |
| SET-n4 | `data/Settings.kt:93-151` | A new phone inherits the old one's Wi-Fi only, save data and updates choices | Move them to `device` |
| SET-n5 | `data/Settings.kt:470-473` | Even out volume can't go back to automatic | A third choice |
| SET-n8 | `data/LogExport.kt:59-68`, `strings_settings.xml:204-206` | The text lists what's taken out, and that isn't song or playlist names. It does say to read it first | One more sentence |
| SET-n9 | `data/LogExport.kt:64` | An address at the end of a sentence (`… to 192.168.1.20.`) stays in a shared log: the full stop after it stops the match (read; Linux's test has it) | Only a digit after the stop counts |
| SYN-n6 | `sync/DownloadIndex.kt:61`, `ui/screens/DownloadsScreen.kt:128-168` | An empty Queue card while another account's songs download | Count only mine |
| SYN-n7 | `sync/Workers.kt:59,97,121` | A row stuck on "downloading" until Wi-Fi's back | Reset on cancel |
| WRP-n2 | `ui/wrapped/WrappedStory.kt:206-211`, `playback/StoryMusic.kt:152-172`, `ui/MainScreen.kt:661` | The story's music is cut at 300 ms of a 500 ms fade. The queue does still come back: `close()` runs before `hold(true)` | Fade in 300 ms |
| WRP-n4 | `data/WrappedMaker.kt:90,111`, `data/Wrapped.kt:141` | No "biggest day" page if it works out at 0 or over 1440 minutes | Cap it when writing |
| PLY-n3 | `playback/PlayerConnection.kt:182-191`, `ui/screens/SearchScreen.kt:253,262` | Offline, another song starts. Rows can't do it (`TrackRow.kt:114,130`), but Search's Top result isn't disabled | Disable that card too |
| PLY-n2 | `playback/PlaybackService.kt:385-399` | One more failed song before skipping to a downloaded one; harmless | Read the new state directly |
| PLY-n4 | `playback/PlaybackService.kt:351-364` | Up to a second of listening lost per pause | Count milliseconds |

## Uncertain

| Item | Where | Why it isn't settled | What would settle it |
| --- | --- | --- | --- |
| SYN-n4: deleting track `a` also deletes `a.b.flac` (data loss if so) | `sync/MusicFiles.kt:18,70-76` | True of the code, but needs ids with dots or odd characters; Navidrome's have none | List real song ids from gonic and LMS |
| SYN-n5: a resume can join two versions of a file (medium: a corrupt download) | `sync/Workers.kt:151-159,177-206` | Needs a server that sends neither ETag nor Last-Modified. I believe Navidrome sends one, but that's from memory | `curl -I` on `stream.view?format=raw`, per server |
| VIS-n3: a still picture on 176.4/192 kHz files (low) | `vis/VisAudio.kt:22` | The ring holds 0.34 s; Media3's buffer may hold 0.25 to 0.75 s, depending on the device | Play a 192 kHz file with the visualiser's stats on, and see if the audio delay passes about 340 ms |
| SMT-n3: a limit of 0 blocks saving; odd limit or sort values overwrite the user's (low) | `data/SmartRules.kt:153-158,166-183,246` | True of the code, but Navidrome rewrites rules itself and may never send those | Create rules with `"limit":0` through its API and read them back |
| LIB-n5: a heading reading "Disc null" (low) | `ui/screens/AlbumScreen.kt:87,118-122` | Only if the song with no disc number follows a numbered one. Navidrome probably sorts it first, which hides it | Open an album with one untagged song |

## Ruled out

**Can't happen today** (but don't copy them)
- ACC-n4 (`data/SettingsSync.kt:199`), ACC-n5 (`:81`): need a newer format version, and there's only version 1. Fix both before a version 2.
- SHR-n1 (`share/ShareRules.kt:168,183,198`, `share/OwnRules.kt:82,96,111`, `data/ListeningRules.kt:50,106`): `v` is left out, harmless while it's 1. Always write it on Linux.
- PLY-n1, "Added N songs" for songs a kid can't have: both callers pass one song (`TrackMenu.kt:85`, `TrackRow.kt:173`), and a locked row has neither menu nor swipe (`TrackRow.kt:145-154,166`).
- LIB-n8: nothing that covers the screen has an arrow to Library.

**By design**
- ACC-n9: Change and Remove a lock without the old code; whoever's there is already past it.
- PLY-n5: replaying with Previous isn't a new play. A choice, not a slip.
- VIS-n6: the 30 fps fallback is meant "for good" (`vis/VisPrefs.kt:166-192`), though a reset would be kind.
- WRP-n3: a deleted Wrapped! made again by another device; the README says so.

**Only a comment, a document or dead code:** ACC-n10, CON-n4, CON-n5, LIB-n9, LIB-n10, PLY-n6, PLY-n7, PLY-n8, SET-n3, SET-n7, SHR-n6, SMT-n8, WRP-n1, WRP-n6, WRP-n7.
The code behaves; follow it, not the comment.

## Found on the way (not in the notes)

1. **Confirmed by reading, medium (edits lost):** `sync/PlaylistEditor.kt:205-210` keeps waiting edits only for error 40, while plays keep for 40 to 50
   (`sync/Logins.kt:92`). If an LMS API key is refused with another code (44 is OpenSubsonic's "invalid API key"), every waiting edit is deleted. Fix: use 40..50 in both.
   (50, "not allowed", may deserve dropping for edits.)
2. **Confirmed by reading:** a captive portal's web page answering an http server's address loses plays just as a 502 does, even with no proxy (SYN-n1's path).
3. **Uncertain:** after the Wi-Fi switch cancels a run, the old one may still be in a blocking read while the new one writes the same `.part`
   (`sync/Workers.kt:177-206`). Settle by toggling Wi-Fi only mid-download on a slow link and comparing the file's hash.
4. **Uncertain:** disc headings are keyed `disc:N` (`ui/screens/AlbumScreen.kt:122`). An album whose discs aren't sent in order would repeat a key, which a lazy list
   treats as a crash. Settle with an album sorted that way.

## Found in 3714b632 (1.22.0-beta.1: a look for every year's Wrapped!, covers uploaded)

By reading the change against 4fd3204b, except W5 and W6, for which `WrappedYear.kt` itself was run on a desktop JVM. Nothing was run on a phone or a server.

| Item | Where | What the user would see | Fix |
| --- | --- | --- | --- |
| W1, confirmed, low | `Graph.kt:175-176` | If uploading a cover fails, the exception skips the refresh, so a Wrapped! made a moment before (or a cover already given) doesn't show until something else reloads the lists | Refresh for `made` whatever `picture` does |
| W2, confirmed, low | `data/WrappedMaker.kt:204-212` | One upload that keeps failing stops every one after it, and is drawn and sent again each hour for ever: a 4xx isn't told from no answer | Catch per playlist; remember a refusal |
| W3, confirmed, low | `data/WrappedMaker.kt:185-187`, `Graph.kt:165-167` | "One taken off stays off" holds per device: take the picture off, and the next phone, or a reinstall, puts it back | Say so, or note it where all devices can see |
| W4, confirmed, low (narrow) | `data/WrappedMaker.kt:195-209` | A picture chosen between the listing and the upload is replaced by the drawn cover. The gap grows with each earlier upload | Ask again about that playlist just before |
| W5, uncertain, low | `ui/wrapped/WrappedYear.kt:167, 242-255` | The third ribbon of a fan year (it matters in 2000, 2014, 2021, 2035, 2056, 2063, 2091, 2098, and others outside the century) is 440 long, a multiple of the step of 4, to within a rounding error. If a phone's sin, cos or hypot rounds the last bit differently, its tip is 4 units of 600 shorter there. glibc's hypot does so for 2105 and 2147 | `s <= length + 0.001`, checking no year moves. To settle: run `WrappedYearTest` on a phone |
| W6, confirmed, no effect today | `app/src/test/resources/wrapped-years.txt`, `WrappedYearTest.kt` | The file is 1 off the code in two colours (2009's fifth accent, 2028's third), which the test lets through. It doesn't cover card, ink, words, notches, ribbons' accents or the 28 pieces, so a change to those would pass | Record it again from the code, with those added |
| W7, confirmed, cost only | `data/WrappedMaker.kt:193` | Each account signs in to Navidrome afresh and lists every playlist once an hour, all year, even with nothing to do | Use the shared client |

### Found while recording `vectors/` (run on a desktop JVM, not a phone)

| Bug | Where | What | Linux |
| --- | --- | --- | --- |
| V1, confirmed on a JVM, low | `connect/ConnectKeys.code`, `data/LyricsOffsets.format` | Both format with the phone's locale: in Arabic (Egypt) or Persian the six-digit code and the lyrics comment come out in those digits. A JVM can't read that comment back; a phone's might | Always write ASCII digits; accept the others when reading |
| V2, confirmed on a JVM, uncertain it matters | `stableCoverId` | `dc-4gH2:12_65a1b2c3` gives `dc-4gH2:12`, not the album's `al-4gH2`. Only matters if Navidrome puts a stamp on disc cover ids | Check what Navidrome sends |

### Found while porting sync (from reading; not run on Android)

| Bug | What | Linux |
| --- | --- | --- |
| Y1 | A playlist just switched to Download that wrongly comes back empty is noted as up to date, so nothing downloads for up to a day (the random test found it) | Fixed, tested |
| Y2 | If the app is killed mid-pass, playlists already fetched count as up to date though their downloads were never queued: up to a day's wait | Fixed, tested |
| Y3 | A kid's approved list that changes during a pass where something fails, then changes back: the songs taken away don't return for up to a day | Fixed, tested |
| Y4 | One listing without the kids' approved playlist empties the list and deletes all that kid's downloads | Two empty answers needed |
| Y5 | An edit replayed against a cut-short playlist can be dropped as "already gone", or an undo take away the wrong copy | A short list is refused |
| Y6 | A fetch dated in the future (a wrong clock) stops the daily re-check until the clock catches up | Fixed, tested |
| Y7 | A server whose music is partly unmounted, or reinstalled empty, answers the same twice, so the downloads go | Asks first: SYN-190 |

**Possible, not tried on Android:** with Save mobile data on, Navidrome ignores `timeOffset` for songs that are already small MP3s, so a
seek there probably lands in the wrong place.

## Found while building

| Where | What the user would see | Fix |
| --- | --- | --- |
| `data/BadReports.kt` with `HiddenQueue.restore` | Report the first song of a queue, then the next. Once only the first is put right, it never comes back into that queue: its neighbour is hidden too | Go by the hidden neighbour's own neighbours |
| `ui/MainScreen.kt:447`, `NowPlayingItem` (only read) | Clean mode on with nothing approved in the queue, or a kid in somebody's queue with nothing approved in it: once Now Playing is closed it can't be opened again, so neither Turn off nor Leave can be reached | Leave a way in while clean mode's on or they're in somebody's queue. Here both show at the bottom of the window then |
| `data/Kids.kt`, `setClean` | Switch account while clean mode fetches its list the first time, and it comes on for the other person | Take the key before the fetch |
| `sync/SyncCoordinator.kt`, `setOffline` (only read) | Switch Download off, then on again, while a sync is waiting for a slow server: it ends up off, and the songs are deleted. Off waits for the sync's lock and on doesn't, so off is done last | Take the source away at once, and only sweep the files once the lock's free |
| `sync/Logins.kt`, `catchUp` (only read) | A waiting play whose answer is lost (a timeout after the server has it) is sent again next time, and counts twice | Before sending one again, ask the server whether it has that play |
| `data/Listening.kt`, `withdraw` (only read) | Go private mid-song: Seiðr's own list goes, but the server is never told the song stopped, so its now playing can still name them, to every app, until the song would have ended | `reportPlayback` with `stopped` too, as here |
| The same (only read) | Go private while the server can't be reached: the entry stays on the server, as taking it out isn't tried again (`withdraw` forgets `wanted`), nor at the next start if the app's closed first | Keep that it's owed, by account, and try again once the server's back or at the next start, as here |
| `data/Folders.kt`, `placeOf` with `putBack` (only read) | Delete the only playlist in a folder, just after another device added one there, and undo it: the folder rightly stayed, but undo makes a second one of the same name | Make only those folders again that `forget` really took away |
| `share/ShareSession.kt`, `carry` (only read) | Anyone signed in on the server and on the same Wi-Fi can read a session's name in its list, and dial with it: that takes the place of the real guest's line before anything shows whose key they have. They hear and can do nothing, but the guest is back on the server's slower way until it dials again | Keep the line that's there until the new one's first message has been read, as here |
| `share/ShareSession.kt`, `knocked` (only read) | The same over Bluetooth, and there a knock needs no list read: one with a session name that's already in takes that guest's line | Only from the key that session came in with, as here |

## To add on Android (Luke's asked for these)

| What | Why | Where it's described |
| --- | --- | --- |
| **Security: a login can go to an impostor.** After a line drops, the sender calls the device back with the guest handshake (`SLG1`) and sends the server, username and password again (`resume`). An own device was first reached with the account's handshake, which doesn't say its key, so none is stored and any key is trusted, then kept: the real one is refused afterwards. **Fix, as on Linux:** right after an own device has answered the account's handshake, while that line's up, make a guest handshake to the same address, keep the key it gives and hang up. Then, when calling back, send nothing to a key that isn't the one kept, or with none kept; with none kept yet, call it with the account's handshake. One that's picked by hand stays as it is: trusted the first time, the code for a changed key. **And leave the login out of a `resume`** (empty `url`, `username` and `password`): Android and tvOS don't read it there. No message changes its form | Its id is in its advert, for anyone near to copy. Seen on Linux before the fix: a pretend device with that id got the password. **On Android only read** | `Connect.kt` (`dial`), `ConnectSession.kt` (`openLink`, about 712-745). Linux: `connect/mod.rs` (`known_key`, `learn_key`), `away.rs` (`whereabouts`), c741fd5, 18a3725 and 51d2901. **What's left on both:** something that passes the first call on to the real device and answers the second itself has its key kept. It gets no login by a `resume`, only if somebody then picks it while it says it's signed out. Closing that needs the key, or a proof of it, in a message |
| **Privacy: private listening can leave them shown.** Going private while their music plays on another of their devices, `withdraw` runs on both at once: each reads `Seidr: Listening`, takes itself off and writes it back, and the last to write puts the other's old entry back. **Fix, as on Linux:** going private is for all of their devices, so delete the whole list instead of writing it, looked up afresh, with "not found" as good as done. What's gone can't be written to, so whoever's last it stays gone, with nothing read back. No message or format changes | Others go on seeing what they play until that song would have ended. Seen on Linux before the fix, 5 of 7 times; **on Android only read** | `data/Listening.kt` (`withdraw`, `write`, about 185-215). Linux: `listening.rs` (`take_down`), f59044a |
| **A pause where the music was sent only pauses.** A device that plays for somebody takes no notice of a hold chosen before its own (`chosen`), and looks at the listing once when `wanted` comes on | The sender's last note says it's playing. The news that it let go is dropped, as `wanted` is only set by the tick, every 3 s. Then a pause makes that old note the better one: the visit ends, and the music goes back to the sender. Seen on Linux before the fix, 6 of 7 times; **on Android only read** | `OwnSession.kt` (`nudged` 234, `evaluate` 297-320, `tick` 676-690). Linux: `own.rs` (`rivals`, `look_again`), 1f274e7 |
| Leave alone a list that says nothing when sweeping up; delete it a minute later if it still says nothing and hasn't changed | A list is made first and its note written second, so a device of theirs that's starting can delete the one another is just making. That queue then shows nowhere else until something changes. On Linux in the traces of its tests, never caught in the app; **on Android only read** | `ShareBox.kt:61-67` (`sweep`). Linux: `sharing.rs` (`sweep_up`, `sweep_blank`), 8f08b95 |
| A device that plays for somebody and hasn't been sent its queue yet doesn't give way to another device's note | The last device's note is still the later one for a moment, so it ends the visit and the music comes straight back. On Linux in the traces of its tests, and in one that sends the queue late, not in the app; **on Android only read** | `OwnSession.kt:297-340` (`evaluate`, `giveWay`). Linux: `own.rs` (`stand_back`), d8aa965 |
| Clean mode (or a Bad: list) forgets what it hid once another queue is started | With clean mode on, start a queue with nothing approved in it: it's hidden whole. Off again, it comes back, and so do the songs of an older queue that was hidden whole too: neither has a neighbour left, and such an entry returns to any empty queue. Seen on Linux in the final check; **on Android only read** | `playback/HiddenQueue.kt:110` (`restore`), `PlaybackService.kt` (`hidden`, emptied only in `park`). Linux does the same and is left alike: `core/src/queue/hidden.rs`, to be put right with Android's |
| Ask before a sync deletes more than half of someone's downloads, and at least 50 songs (counted over 24 hours). Not for what they did on this device; a kid's account waits a day instead of asking | Music not mounted, or a server reinstalled empty, gives the same wrong answer twice, and the downloads go (Y7) | Row SYN-190 in `areas/SYN.tsv`, word for word the same behaviour. In Android's code: before `SyncEngine.filePass` and the claims it follows |

## What Linux should take from this

- One error type for "out of reach" covering 502-504, web pages and timeouts; drop a play or an edit only on the server's own refusal.
- Never replay an add blindly after a timeout.
- Key everything per account by server and name, and always write `v`.
- **recheck2, read in Android, seen on Linux:** `data/Listening.kt:193` reads the "Seidr: Listening" list, changes it and writes it back without looking
  again. Two of a person's devices doing that at once (private listening turned on while the music plays on the other) undo each other, and they stay shown.
- **recheck2, read in Android, seen on Linux:** `share/OwnSession.kt:682` sets `wanted` only at each tick, so a device that has just begun to play for
  somebody can miss that the sender's note went. When it's then paused, the old "playing" note wins and it gives the music up.
