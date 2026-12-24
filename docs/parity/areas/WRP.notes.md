# WRP: Wrapped!, story music and shared cards

## Data that must match other devices
- Name: `Seidr: Wrapped! <year> (<username>)`, username as `Profile.name` (the server's spelling). Format: `docs/wrapped-playlists.md`.
- Comment: one JSON object, version `"wrapped":1`. Readers ignore unknown keys, so Linux may read more, never write more.
- Keys Seiðr writes, in this order: `wrapped`, `by` ("seidr"), `from`, `to`, `final`, `minutes`, `genres`, `topSongs` [{id,title,artist,plays}],
  `topArtists` [{id?,name,plays}], `topAlbums` [{id,name,artist,plays}], `topGenres` [{name,plays}], `months` (12 numbers), `topDay` {date,minutes}.
- Unfinished marker, exactly: `{"by":"seidr"}` (no `wrapped` key). It is what stops other devices showing or duplicating a half-made list.
- Seen years sync as `wrapped.<year>`: `true` in `Seidr: Settings` (the private list; see settings sync). Merge only, never remove.
- Per-device note (not synced): `<year> <trying|there|never> <epoch ms>`, keyed by account key.
- Timeouts: unfinished is abandoned after 1 h; look again after 1 h (trying) or 24 h (there); never means never for that year.
- An unparseable `created` on an unfinished list means it is never called abandoned (safe side).

## Server calls the maker uses
- `GET /api/scrobble?_sort=submissionTime&_order=DESC&_start=&_end=`: rows {id, mediaFileId, submissionTime in SECONDS}; total in `X-Total-Count`.
  First play: ask 0..1 for the total n, then n-1..n. 404/403 means no log (Navidrome before 0.59).
- `GET /api/song?_sort=play_count&_order=DESC&_start=&_end=`: {id, playCount}. `GET /api/song?_start=0&_end=N&id=..&id=..`: details; the
  performers are `participants.artist[]` {id,name}, else artistId+artist; `genres[].name`, else `genre`; `duration` in fractional seconds; `missing`.
- `POST /api/playlist` {name, comment, public:false}, body typed exactly `application/json`, then Subsonic `updatePlaylist` (songIdToAdd),
  `getPlaylist` to check, `updatePlaylist` (comment), `setRating` id=playlist rating=0 to ring. All strict: never the display cache.

## Backdrop ribbons (units from a corner; `corner: from -> to, width, colours, delay s`; "flat" = no notched tail)
Corners: BL bottom left, BR bottom right, TL top left, TR top right. y grows downward. Progress of each = easeOut(1.3*shown - delay).
- CROSSED (also INTRO): BL (-30,-40)->(120,-170) 44 blue flat; BL (-40,-190)->(150,-20) 40 sky>blue .15; BR (40,-150)->(-190,-30) 46
  pink>orange .3; TR (40,20)->(-120,110) 38 yellow>orange .2
- CORNERED (also MINUTES): TR (20,-30)->(-110,130) 44 sky>blue; TR (40,150)->(-170,70) 34 pink .2; BL (-30,-90)->(170,-24) 48
  yellow>orange .1; BL (20,40)->(70,-150) 36 blue>sky .3
- HUNG: TL (-40,130)->(130,64) 40 orange>pink; TL (60,-30)->(20,170) 34 yellow .2; BR (30,-50)->(-150,-130) 46 blue>sky .1;
  BR (-40,40)->(-90,-160) 36 pink>orange .3
- CARD (all TL): (262,-30)->(318,104) 34 yellow>orange; (-30,190)->(170,292) 34 blue>sky flat; (180,270)->(22,300) 30 yellow;
  (400,130)->(180,230) 38 pink>orange flat; (180,220)->(336,296) 34 blue>sky. Confetti in the top half.
- CARD_WIDE (all TL): (560,-30)->(632,70) 30 yellow>orange; (-30,130)->(110,220) 30 blue>sky flat; (110,190)->(238,128) 34 orange>pink;
  (110,220)->(234,276) 30 blue>sky. Confetti in the left 36% by the top 75%.
- Backdrop waveform bar i: height 70*(.35+.65|sin(.37i)cos(.13i+1)|)*(.65+.35 sin(3.1t+.9i)), at least 5.

## Cover ribbons (600-unit square, back to front; * = that end runs off the edge)
(112,505)->(112,222) 40 blue flat; *(0,187)->(118,305) 44 sky>blue; (410,222)->(566,350) 38 blue; *(0,406)->(272,232) 46 blue>sky;
*(0,505)->(112,394) 46 yellow>orange flat; (352,212)->(508,428) 44 pink>orange flat; (34,440)->(398,250) 48 pink>orange;
*(600,176)->(440,240) 44 orange>yellow; (88,508)->(177,600)* 44 pink; *(312,600)->(600,480)* 46 orange>yellow;
(542,388)->(468,600)* 46 sky>blue; *(440,0)->(296,46) 36 orange; *(480,0)->(508,58) 40 pink flat; *(574,0)->(520,58) 38 sky>blue.
An end that runs off has no tail. Sway of ribbon i: rate s=.55+.12(i mod 4); start ±5 sin(t s+1.9i), end ±7 sin(1.2 t s+2.6i+1), across it.

## Assets
- `wordmark`: "Seiðr" as outlines (Fraunces, opsz 9, wght 800), viewBox 340.3 x 100, one colour. Copy the path from Android's drawable to SVG.
  Yellow #FFC93C on the Wrapped! card (not Wrapped!'s own yellow), the text colour on other cards.
- Black weight (900) text throughout: check the font shipped in the Flatpak has it, or the big words look wrong.

## Depends on
Library listing and publish (short names, hiding), playlist page and Home, kids' rules (playable/artistPlayable/albumShows/showTitle), settings
sync, sync passes, main player's fade commands, SongSource (local file first, client certificate), loudness, colours from art, toasts.

## Traps the comments warn about
- Release rule: anything unsure stays an ordinary playlist, so nothing is hidden or locked by mistake.
- Note the attempt BEFORE working, or a failing server is asked for a year of plays on every sync.
- Read songs' counts before the log's total, so a play meanwhile can't look like a gap.
- The story's clock is the only source of animation; a page fading out must use a "finished" time, not the clock that has restarted.
- Moving covers must stop when covered or unseen; read the clock while drawing, never rebuild widgets per frame.
- Artwork must be loaded before an export, or the picture holds a placeholder (the share dialog waits; the Wrapped! card on Android doesn't).
- The queue is "owed" until it is really playing, so a story reopened during closing still brings it back.

## Shared test vectors
- WrappedRulesTest: all 12 cases. WrappedMakerTest: the sums, season, extras, and the fake-server runs (as recorded request/response pairs).
- TopSongsTest (under `ui/`, not on this list): the five cases for My top songs.

## Likely Android bugs and disagreements
- CLAUDE.md, the docs and a comment in WrappedBanner.kt say the story opens itself once per device. Since 1.20 seen years are synced, so it is
  once per person (CHANGELOG 1.20 says so). Rows here follow the code.
- Closing: the story's overlay is gone after 300 ms and its disposal calls `hold(true)`, pausing the music part-way through its 500 ms fade, so
  the tail is cut. Linux: let the player outlive the view. (Read from the code, not heard.)
- A Wrapped! deleted on one device can be made again by another that never looked (the README and docs admit it). A new Linux install in
  December is just such a device.
- `make` can write a topDay over 1440 minutes (skipped songs count in full) or of 0, which its own reader drops with the "biggest day".
- 403 from the play log is taken as "no log" for good, though it could be a passing proxy refusal.
- `WrappedShow.picture` is set and never used. The progress bar for the summary never fills (its length is infinite).
- `wrapped_hours` only shows from 2 hours, so its "one" form is unused in English but needed by other languages (21, 31 in Russian).

## Decisions made here, worth a glance
- No share sheet on GNOME: Share offers Copy picture and Save picture.
- Losing focus pauses neither the story nor its music on a desktop; minimising or suspending does.
