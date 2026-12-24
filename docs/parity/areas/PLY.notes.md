# PLY notes: playback, queue, Now Playing, lyrics

## Formats other devices read (match exactly)
- **Queue entry** (`QueueEntry`, kotlinx JSON): also what Connect, shared queues and one-queue send.
  `key`, `songId`, `title`, `artist` and `album` (always sent, even empty), then only when not the default:
  `albumId`, `artistId`, `coverArt`, `duration` (whole seconds, 0), `user` (false), `ctxIndex` (-1), `ctxName`,
  `ctxPlaylist`, `ctxArt`, `trackGain`, `albumGain` (dB), `by` (username). Ignore unknown fields.
- **Slot key**: `<songId>|<base-36 counter>`, the counter starting at the clock in ms at launch and going up by
  one. The song id is everything before the first `|`. Keys must be unique per slot; ops name entries by key.
- **Repeat numbers**: 0 off, 1 one, 2 all (Media3's). The button's order is off, all, one.
- **Lyrics nudge**: `createBookmark` with position 0 and comment `Seidr lyrics offset: +650ms`. Read with
  `^Seidr lyrics offset: ([+-]?\d+)ms$` after trimming. ASCII "Seidr", sign always written.
- **Plays**: `scrobble.view` as a POST form: `id`, `time` (ms), `submission`.
- **Streams**: `stream.view?id&format=raw`, or `format=mp3&maxBitRate&estimateContentLength=true[&timeOffset]`.
- Local only (free to differ): the saved queue (`entries, index, positionMs, shuffle, repeat, hidden[]` with
  `entry, prevKey, nextKey`), the position file (`index\nkey\nposition`), the lrclib cache (its name is the first
  16 bytes of SHA-256 over title, artist, album and seconds, NUL-joined, lower case).

## Numbers in one place
Fades: play 250 ms, pause 250, skip 150 out and 200 in, sleep 20 s. Preload 10 s. Stall 10 s. Error run 5.
Position saved every 10 s. Hidden songs kept 1000. Stream cache 512 MB or a tenth of free space, none under
100 MB, freshness check every 10 min (2 s limit). Untagged songs -8 dB; auto-on at 80% of 500 songs, daily or
10 min after a scan. Lyrics: hold 3 s, mark at a third, blur 2500/500 ms, band 48 dp, intro 5 s, blank 4 s,
break 6 s. Cover and colour change 1320 ms. Rest after 2 min, move every 1 min, swap every 5.

## State and what it leans on elsewhere
- Song source: downloads (SYN), kids' and clean-mode rules (ACC), server status and HTTP client (LIB, SET).
- Queue owner: accounts (ACC). Switching must save, detach the store, clear, then load, in that order, or
  emptying the player empties the saved queue.
- The player behind the UI and MPRIS is swappable: local (fading), remote Seiðr, Cast, a joined shared queue,
  own other device (CON, SHR). Design the player as a trait with these behind it from day one.
- Current song id: read by sync (don't delete), Listening now (SHR) and the visualiser (VIS).
- Settings: `replay_gain` (unset until chosen), `save_mobile_data` (off), `lyrics_lookup` (per person, off),
  `share_listening` (per person, on), `keep_awake` (per device, on for TVs), `plays_in_background` (per device,
  on), `one_queue` (per device, on).
- The visualiser needs a tap on decoded PCM with timestamps: put it in the first pipeline, before fade volume.

## Traps the comments warn about
- Never use the player's own shuffle; the list itself is reordered, or the queue screen and gapless break.
- Publish the requested state during a fade, or controllers flick back to the old one.
- Don't load a restored queue at start: offline it would skip through tracks by way of the error handler.
- Do restoring of hidden songs only when the lists change. A shuffle toggle rebuilds the queue in steps, and a
  half-built queue looks like a replaced one.
- Don't edit the queue from inside a queue-changed callback: post it.
- One edit per song on a long queue froze the app for seconds; hence the three range edits.
- Metadata-only changes to the current entry aren't a new play: compare the slot key.
- A buffering stream with bytes trickling in never times out, hence the stall timer.
- Tick lyrics and the bar from the frame clock, not by reading the position each frame (judder).
- Capture the account when a play is logged, not when the server answers.
- lrclib.net goes through the public HTTP client, never the one with the client certificate.
- Cover colour thresholds were tuned at 112/224 px on a real library: other sample sizes change results.
- GStreamer only: volume changed on an element before the sink's buffer is heard late, so at a gapless join
  ReplayGain must be applied to each song's own samples, not set when the "new song" message arrives.
- GStreamer only: with about-to-finish the next URI is chosen early. Re-choose on any queue edit, sleep-at-end,
  repeat change or clean-mode change after that.

## Android tests to turn into shared vectors
HiddenQueueTest (hide, restore, three edits), LyricsTest (picking, offset, notes, quiet), LyricsPathTest,
OnlineLyricsTest (LRC parsing and matching), LyricsOffsetsTest, LoudnessTest, StreamQualityTest, CoverCacheTest,
WidgetRulesTest (as the lock rule for MPRIS). KidGateTest is in ACC.
**Not tested on Android, worth writing first here**: shuffle on/off/restore, playing a context with songs
already queued, FadingPlayer's state machine, scrobble timing, next downloaded song after an error, the cover
pager's page building (ArtPages).

## Likely Android bugs or disagreements
- Adding only unapproved songs as a kid does nothing, yet says "Added N songs to queue"; a part-approved add
  counts them all (`PlayerConnection.addToQueue` returns true; `AppActions.queue` counts what was asked).
- Possible race: `onPlayerError` calls `reportFailure()` and reads `status.online` straight after, but that flow
  updates asynchronously, so the first skip may try one more undownloaded song. Harmless, but don't copy it.
- Clicking an undownloaded song offline starts the first (or a random) downloaded one instead. Rows are greyed
  out, so rarely seen; Linux could ignore the click.
- Played time is counted in whole seconds and restarts on each pause, so up to a second is lost per pause.
- Tapping Previous or seeking back to replay a song never counts a second play, though repeat one does.
- `PlayerConnection.stopAndClear` and `currentMediaItem` have no callers outside their file: dead code.
- CLAUDE.md calls FadingPlayer a `ForwardingPlayer`; it is a `ForwardingSimpleBasePlayer`. NowPlayingScreen's
  comment mentions a heart beside the title; there isn't one (it's in the menu).
- `Demo` hooks (position, wave, random) are for filming only: nothing to port.
