# Audit: playback, visualiser, widget, Now Playing, Wrapped!

Sources: the frozen copy (1.21.0). 18 cells corrected across 14 rows in `play.fix.tsv`. `play.new.tsv` is empty on
purpose: everything found missing was a detail of an existing row, so it is a correction there.

## Covered
- Read in full: `playback`, `vis` (with `vis/xr`), `widget`, `ui/player`, `ui/wrapped`, `data/Wrapped.kt`, `data/WrappedMaker.kt`.
- Also `data/Lyrics.kt`, and the parts of `SeidrApp`, `Graph`, `SubsonicClient` and `MainScreen` these rely on.
- Compared with every PLY, VIS and WRP row, numbers and conditions included. By grep: the CON and SHR rows
  that name `DevicesDialog`, `TogetherDialog` and `ListeningReporter`, and SET/ACC rows on volume, sleep and clean mode.

## Not covered
- Native code (`milkdrop_jni.cpp`, `xr_jni.cpp`, projectM) and the Android tests.
- Numbers in my areas that come from screens outside my folders, apart from Now Playing's swipe (PLY-091)
  and the Wrapped! cover's sizes (WRP-048), which are right.
- The `.files.tsv` and `.strings.tsv` lists. Rows in LIB, SYN and SMT were only searched for terms.
- Nothing was run: this is all from reading.

## Contradictions
- PLY-035 said the ReplayGain sample is at app start; SET-027 and SET-085 say each time the app comes to the front.
  SET is right; PLY-035 is corrected.

## Same thing in two rows
Keep the first; the second could just point to it.
- VIS-001 and VIS-002: PLY-114 (the visualiser button)
- VIS-070 and VIS-071: PLY-116 (the audio tap)
- VIS-092 and VIS-093: PLY-166 (lyrics on the visualiser)
- SHR-126: PLY-162 (a kid in someone's queue; keep PLY-162's list-click rules)
- CON-029: PLY-111 (Play on button)
- SET-025 to SET-027: PLY-035 (volume turning itself on)
- PLY-033 and WRP-094 overlap but differ: the story uses the track gain first and never album mode. Keep both.

## For the port to decide
- Android samples ReplayGain and refreshes several things only on coming to the front. A desktop window can stay in
  front for days, so every "when the app comes to the front" rule (SET-085) needs a timer or another trigger too.
