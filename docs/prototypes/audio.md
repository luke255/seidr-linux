# S0 item 1: audio playback

**Recommendation: our own mixer. Not playbin3, and not `concat`.** One GStreamer pipeline per song decodes into an
appsink; one Rust thread joins the songs, applies volume per sample, and feeds a single output pipeline (`pulsesink`)
that never seeks, flushes or changes format at a join. The final code passed all 43 cases. playbin3 loses music in
ordinary use: seek back in the last seconds of a song and it jumps past the rest of that song.

Measured with GStreamer 1.28.6 in the GNOME 51 SDK, gstreamer-rs 0.25. Code: `prototypes/audio` (thrown away, but keep the test harness).

## The pipeline

```
one per song: the current one and the next two (a "deck")
  uridecodebin3 ! audioconvert ! appsink  F32 stereo at the song's own rate, sync=false, max-time=10 s
      | we trim to the segment by rounding to frames, and count frames to know the position
      v
feeder thread, 10 ms blocks: current deck; at its end, the next deck in the same block
      |-> tap: (output time, rate, samples before volume), 1.5 s kept
      |-> marks: (output time, song, position)
      x volume per sample: fade level squared x that song's ReplayGain
      v
one output, always running: silence when there's nothing to play
  appsrc(block, max-time=10 ms) ! audioconvert ! audioresample ! capsfilter(rate) ! pulsesink(buffer-time=100 ms)

"What is heard now" = the output's position looked up in the marks (song, position) or the tap (samples).
```

- Commands (pause, skip, seek) set a fade and an action; the feeder carries it out on the frame where the level is 0.
- The output opens at the first song's rate and takes a new rate only when a song starts from silence, after writing
  one buffer of silence (reopening the device drops what it holds). A join at another rate is resampled.
- Not enough decoded: write silence and say so. Start with 0.3 s decoded; after running out, wait for 2 s.
- Paused: once the silence has pushed the fade out of the sink, the output goes to PAUSED so the device can sleep.

## Results

Every sample of a made-up signal carries its own frame number, so "exact" means no frame lost, repeated, silent or
changed. The pretend sound card is a real `GstAudioSink`, so its ring buffer and timing are GStreamer's own.
playbin3 and `concat` also lose 1 frame at the start, and 1 at a join after a seek; the table ignores that.

| Case | Own mixer | playbin3 + about-to-finish | uridecodebin3 into `concat` |
| --- | --- | --- | --- |
| FLAC joins at 44.1/16, 48/16, 96/24; songs of 0.7 to 12 s | exact | exact, but see short songs | exact |
| Seek to 1, 3, 10 s before a join, file or HTTP | exact; heard in 105-155 ms | exact; 17 ms | exact; 17 ms |
| Seek back when 1 s from the end | exact | **rest of the song lost**, lands in a later one | exact |
| Pause 1 s before, or across, a join | exact; largest step 0.0003 | steps of 0.6 (1) | steps of 0.6 (1) |
| Pause, seek back, resume near a join | exact | **rest of the song lost** | right place, steps (1) |
| Next song changed 2 s / 0.5 s / 0.15 s before the end | exact / exact / exact | exact / **old song** / **old song** | exact / exact / old song |
| Several short songs (0.7 s) | exact | **0.2 s lost twice** | exact |
| HTTP; slow; no Range; hangs up part way | exact | exact | exact |
| Paused until the server hangs up, then resumed | exact | steps (1) | steps (1) |
| Stall of 6 or 14 s | nothing lost, 5 ms fades | nothing lost, cut dead | **1.5 or 9.5 s lost** |
| Stall noticed | 110-130 ms before the sound stops | from buffering messages; must be paused by hand | never |
| Move on from a stalled song | next in 0.1 s | next in 0.1 s | 10 s late |
| Next song is a 404 | skipped, no gap | **stops for good** unless restarted | the same |
| 48 to 44.1 to 96 kHz to mono to 5.1 | gapless, within 1 frame | 190 ms cut, then 200 ms silent (2) | the same (2) |
| 44.1 kHz songs, card fixed at 48 kHz | no mark at the join | click at each join (0.26) | the same |
| Skip to a song at another rate; slow first song | nothing lost, card reopened at its rate | nothing lost | nothing lost |
| MP3: tagged by LAME / by ffmpeg | exact / exact (3) | exact / 1,494-1,836 frames of padding | the same |
| Opus / M4A / Ogg Vorbis | exact / exact (3) / exact | exact / 0-2 frames extra / 0-1 extra | the same |
| Skip: next song starts after the press | 290 ms, clean fades | 160 ms, old song cut at full volume | 420 ms, steps (1) |
| ReplayGain changes at the join | on the exact frame | exact, if set at STREAM_START in a pad probe | the same |
| "Song changed" against its first sound | -8 to +4 ms | 200 ms early | 200 ms early |
| Position error | 0 to +10 ms | up to 200 ms after a join | the same |
| Tap: written ahead of the ear | 130 ms; the tap's reader is right to 10 ms | 200-285 ms | 200-285 ms |
| Decoded ahead | 10 s per song (15 MB at 192 kHz) | the same 200-285 ms | its queue is set to 10 s (not measured) |
| Transcode reopened at an offset | 170 ms; position +9 ms; join exact (4) | 34 ms out; 731 frames gap | the same |
| Our thread held up for 500 ms | 380 ms silence, nothing lost | not tried | not tried |

1. They fade with `volume`'s property, which changes once per decoded buffer (85 ms for FLAC). A GstController might be
   smoother; not tried. 2. The device is closed and opened, and what it held is dropped. 3. With the fixes under Traps.
4. Only if the song's exact length is known; Subsonic gives whole seconds, so don't trim with
   those. Without a length: 731 frames (17 ms) of padding at the end.

**Through real PipeWire** (a private server with only null sinks, recorded from the monitor): with `pulsesink` joins,
seek, seek back, skip, pause, ReplayGain, short songs, mixed rates, a stall and the 500 ms hold-up all gave the same
results; position +1 to +12 ms, song change within 6 ms, 81 ms written ahead. (Only joins, skip, position and
output removal were run again on the final code.) A skip to a 44.1 kHz song played its whole length, but the null sink
stays at 48 kHz, so PipeWire resampled it and the samples couldn't be checked.
**`pipewiresink` left holes**: 256 silent frames now and then, and the first 480 frames lost. Use `pulsesink`.

**Output removed:** no error and no stop. The stream moved within 30 ms to another output, or to PipeWire's dummy one,
and played on, position and all. When the output came back it returned from the dummy by itself, 0.6 s later, but stayed
on a real one. `notify::current-device` on `pulsesink` fires at the move: that's the signal to pause (PLY-018).

## Traps

- **appsink's `current-level-time` is wrong above 4.29 s**: 20.0 s queued reads as 2.82. The getter keeps the 64-bit time
  in a `guint` ([1.28](https://github.com/GStreamer/gstreamer/blob/1.28/subprojects/gst-plugins-base/gst-libs/gst/app/gstappsink.c),
  `GST_APP_SINK_GET_PROPERTY`; the same on main today). `max-time` itself works. Use `current-level-bytes`.
- **MP3 padding is trimmed only if the tag says `LAME`.** ffmpeg writes the same tag as `Lavc` or `Lavf`. A probe on
  `mpegaudioparse`'s sink pad that rewrites those 4 bytes fixes it.
- A piped ffmpeg MP3 (Navidrome's transcode) has no tag: drop the first 1,105 frames ourselves.
- An appsink doesn't clip to the segment, and `audio_buffer_clip` rounds down, leaving 1 frame too many. AAC also starts
  with one stray 1-frame buffer: drop it.
- Resample after the join, never per song: a resampler that restarts at each song clicks.
- The basesink position stops at the last sample written, so it can't tell you the output ran dry. Use the pipeline's
  running time, and move on from now when behind; otherwise late samples are dropped silently.
- Never stop feeding the output. `concat` shows why: after a stall, everything late is thrown away.
- Don't set the sink PAUSED straight after a fade: its tail is still inside, and plays on resume.
- Know that a song is fully decoded from EOS at the appsink's pad; `is_eos()` is only true once it's emptied.
- Removing a song from `concat`: release its pad before stopping it, or it deadlocks.
- Seek and close songs off the feeder's thread: over HTTP either may take long.
- STREAM_START reaches the bus a whole sink buffer before the song is heard. Take "current song" from the marks.

## Still unproven

- Our own HTTP client as the source (client certificate, stream cache, kids' rules): these tests used `souphttpsrc`.
- Bluetooth and real cards: that the position includes their delay, and headphones pulled from a jack that stays the
  same output (`current-device` may not change; that needs PulseAudio's port events).
- Starting new music over a playing song: the prototype cuts; it should fade like a skip.
- Queues edited fast, repeat one, days of playing, CPU use, and FLACs of an hour or with no seek table.
- 5.1 is mixed down to stereo before the join. Deliberate and simple, but a surround owner loses it.
- Known bugs: GitLab refused automated reading, so I link none. Apart from the appsink line, which I read
  in the source, all the above is from my own runs.

## The harness, for A3

`signal.rs` (the signal and files), `capsink.rs` (the pretend card), `pwcard.rs` (a null sink), `server.rs` (HTTP that is
slow, stalls, hangs up, converts) and `analyse.rs` (reads a capture back; has its own tests) know nothing of the player.
Implement the `Player` trait and the cases in `main.rs` run on it. From `prototypes/audio`:

- `../../tools/sdk.sh cargo run -- all [part of a name]`, or `-- own seek1` for one. About 7 minutes for all.
- `./private-pipewire.sh &`, then `./pw-run.sh pulsesink own seek1`. It has no hardware and its own runtime folder.
- It plays in real time, so a badly overloaded machine fails it: one run did when this laptop ran out of memory. On the
  own mixer that prints "output ran dry". For CI, retry those.
