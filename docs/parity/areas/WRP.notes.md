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

## Backdrop ribbons (the same places every year; colour names are the year's five accents. Units from a corner; `corner: from -> to, width, colours, delay s`; "flat" = no notched tail)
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
- Backdrop waveform: WRP-122's, unit 0.92, tall 70 x how far the ribbons have come in; y at 70% (intro), 76% (minutes) or 86% (wide).

## A year's look (WRP-111 to 123): what a port must reproduce
Checked 2026-12-24 by running Android's own `WrappedYear.kt` on a desktop JVM for 1900 to 2199, and by a separate port in Python: every
number the same to the last bit, once hypot was right. Not run on a phone, nor in Rust yet.
- **Arithmetic**: f64 throughout, rounded to f32 only when stored (ribbon ends, width, phase, pitch, pieces). Keep the order of operations: no
  `mul_add`, no tidying. Radians = degrees x pi / 180. Dice are u32, wrapping, with logical shifts.
- **Kotlin against Rust**: `n.mod(k)`, `floorDiv` are rem_euclid, div_euclid; `%` is the same in both; `maxBy` keeps the first of equals, Rust's
  `max_by` the last (no ties found for 1900 to 2299, but don't lean on it); `toInt()` cuts towards 0.
- **hypot is the one fragile call** (WRP-120). fdlibm's and the `libm` crate's agree with the JVM for all 300 years; glibc's (Rust's std) moves the third
  ribbon of 2105 and 2147. An error of one last bit in sin or cos can move it in many other fan years. Colours aren't fragile: none changed.
- **wrapped-years.txt** (2000 to 2099): year | ground | five accents | two lettering colours | confetti | wave | phase | pitch | ribbons `ax ay bx by width;…`,
  to 1 decimal. Two colours in it are 1 off Android's code (WRP-115). It has nothing on card, ink, words, blends, notches, a ribbon's
  accents or the 28 pieces, so record a second, exact vector from Android's code before building: WrappedYear.kt and the colour maths of Palette.kt compile
  by themselves with stand-ins for Compose's Color and Offset. Floats as raw bits.
- **Draws taken by the ribbons**: layout 0: 0, 1: 49, 2: 19, 3: 1, 4: 141, 5: 36, 6: 2. Then phase, pitch, and 28 x 6 for the pieces (x, y, size, turn, fall, spin).
- **Lettering pairs** (n mod 11; C cream, else a tint of P O Y S B): CC YY CP SS OC BB YS PP CY OO SC.

### Layouts (n mod 7; d = the next draw; `>` a blend; every line has a notch unless "flat"; accents P O Y S B)
Even or odd, `floor(n / 7) mod 2 = 1` mirrors x. Lines are drawn, and take their draws, in the order given.
- **0 scattered**: (112,505)->(112,222) 40 B flat; (410,222)->(566,350) 38 B; (-30,425)->(272,232) 46 B>S; (-30,535)->(112,394) 46 Y>O flat;
  (352,212)->(508,428) 44 P>O flat; (34,440)->(398,250) 48 P>O; (630,164)->(440,240) 44 O>Y; (284,612)->(630,467) 46 O>Y; (542,388)->(458,630) 46 S>B;
  (470,-10)->(296,46) 36 O; (600,-28)->(520,58) 38 S>B. Not cut clear of the words.
- **1 slanted**: angle = -26 - 14d degrees, (dx, dy) its cos and sin. For i 0..11: k = i - 5.5; along = (d - 0.5) 220; half = 100 + 170d; width = 36 + 12d;
  s = half if d < 0.5, else -half; centre = (300 - dy k 67 + dx along, 300 + dx k 67 + dy along); from centre - s(dx, dy) to centre + s(dx, dy).
  Accents: entry (i - 5) floor mod 3 of P>O, B>S, O>Y.
- **2 fanned**: y = 290 + 50d. Six from (-50, y), k 0..5: angle -65 + 26k + (d - 0.5) 6; length 300 + 170d, but 440 with no draw for k = 2; 44 wide;
  B>S, P>O, O>Y, S>B, P>P, Y>O. Three from (640, 640), k 0..2: angle 196 + 32k, length 170 + 110d, 40 wide, entries k + 1 of the same list.
  Then (640,250)->(470 + 30d, 215 + 20d) 38 O>Y; (640,390)->(470 + 30d, 330 + 20d) 38 P>O.
- **3 folded**: folds = 5 + floor(2d). zigzag(x, high, low, count, step, width, first): line i from (x + i step, low if i is even else high) to
  (x + (i + 1) step, the other), entry (i + first) mod 3 of P>O, B>S, O>Y, a notch only on the last. Four: (-40, 218, 392, folds, 680 / folds, 46, 0);
  (-30, 530, 620, 2, 80, 38, 1); (530, 530, 620, 1, 100, 38, 2); (-20, -20, 44, 4, 160, 28, 1).
- **4 woven**: tilt = 40 + 10d. Rows -20 to 640 by 106, in each columns -10 to 640 by 150: angle -tilt if (column + 10) / 150 is even, else tilt; half = 74 + 46d;
  x = column + (d - 0.5) 36, + 20 if row mod 4 isn't 0; y = row + (d - 0.5) 24; entry floor(4d) of P>O, B>S, O>Y, S>B; from centre - half to centre + half; 38 wide.
- **5 upright**: for i 0..8, x = 20 + 70i, 38 wide, entries of B>S, P>O, O>Y: up = d < 0.5, then l = 95 + 105d. (1) entry i mod 3: 404 -> 404 - l if up, else
  196 -> 196 + l; (2) entry i + 1: 640 -> 440 + 110d if x < 140 or x > 450, else 536 + 20d; (3) entry i + 2: -30 -> 18 + 36d.
- **6 chevrons**: first = floor(4d), arm = 88 + 18d, all flat, entries of B>S, P>O, O>Y, S>B. For i 0..5, x = 10 + 122i, entry (i + first) mod 4, 40 wide:
  (x - arm, 302 - arm)->(x + 10, 312), then (x - arm, 302 + arm)->(x + 10, 292). Then for i 0..4, x = 20 + 140i, entry (i + first + 2) mod 4, 34 wide:
  (x - 50, 640)->(x + 30, 560), then (x - 50, -46)->(x + 30, 34).

### Drawing the cover
- Sway of ribbon i (its place after any were dropped): rate s = .55 + .12 (i mod 4); start 5 sin(t s + 1.9i), end 7 sin(1.2 t s + 2.6i + 1), across it. Notch 40% of the width deep.
- Piece at time t: y = (y0 + 30 + t fall) mod 660 - 30, angle turn + t spin, alpha min(y, 600 - y) / 40 clamped.
- "Wrapped!" and the year: each measured at 100, scaled to its width (the advance, not the ink), its line box centred on y.

## Assets
- `wordmark`: "Seiðr" as outlines (Fraunces, opsz 9, wght 800), viewBox 340.3 x 100, one colour. Copy the path from Android's drawable to SVG.
  Yellow #FFC93C on the Wrapped! card (the same every year, not the year's own yellow), the text colour on other cards.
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
- WrappedYearTest with wrapped-years.txt, and the exact vector to be recorded (above).
- WrappedRulesTest: all 12 cases. WrappedMakerTest: the sums, season, extras, and the fake-server runs (as recorded request/response pairs).
- TopSongsTest (under `ui/`, not on this list): the five cases for My top songs.

## Likely Android bugs and disagreements
- CLAUDE.md, the docs and a comment in WrappedBanner.kt say the story opens itself once per device. Since 1.20 seen years are synced, so it is
  once per person (CHANGELOG 1.20 says so). Rows here follow the code.
- Closing: the story's overlay is gone after 300 ms and its disposal calls `hold(true)`, pausing the music part-way through its 500 ms fade, so
  the tail is cut. Linux: let the player outlive the view. (Read from the code, not heard.)
- A Wrapped! deleted on one device can be made again by another that never looked (the README and docs admit it). A new Linux install in
  December is just such a device.
- 1.22.0-beta.1 (a look for every year, covers uploaded): see "Found in 3714b632" in `audit/android-bugs.md`.
- `make` can write a topDay over 1440 minutes (skipped songs count in full) or of 0, which its own reader drops with the "biggest day".
- 403 from the play log is taken as "no log" for good, though it could be a passing proxy refusal.
- `WrappedShow.picture` is set and never used. The progress bar for the summary never fills (its length is infinite).
- `wrapped_hours` only shows from 2 hours, so its "one" form is unused in English but needed by other languages (21, 31 in Russian).

## Decisions made here, worth a glance
- No share sheet on GNOME: Share offers Copy picture and Save picture.
- Losing focus pauses neither the story nor its music on a desktop; minimising or suspending does.
