# VIS notes: the visualiser

Read from the frozen Android copy (1.21.0). Nothing here was built or run; items marked "unverified" need checking.

## Must match other devices
Little crosses the network. The visualiser's own settings are never synced.
- `manifest.txt`: keep byte for byte (header commits, `<git blob sha1> <path>`), with
  `scripts/milkdrop-manifest.py`. Loved and hidden presets are stored by path without the `presets/` prefix,
  e.g. `Dancer/Aurora/Jc - Flower.milk`.
- Pack id: first 12 hex of sha1 over `<hash> <path>` lines in manifest order, joined by `\n`, no trailing newline.
- Archive entries sit under `<repo name>-<commit>/`; texture paths keep their `textures/` prefix.
- `ctxPlaylist` and `ctxArt` on queue entries (Connect and shared queues) feed VIS-085: read and send both,
  or the playlist page never shows on a guest's device.

## Decide first: getting projectM's picture into GTK (VIS-042)
- Vendored projectM 4.1.8 does `glBindFramebuffer(GL_DRAW_FRAMEBUFFER, 0)` in `ProjectM::RenderFrame`, with a
  "ToDo: allow a custom target framebuffer". Its public header offers only `projectm_opengl_render_frame`.
  GtkGLArea renders to an FBO of its own, so the picture would go to the wrong place.
- Many internal calls also bind framebuffer 0 afterwards, so save and restore GTK's binding whatever is chosen.
- Routes:
  1. Our own EGL context on a render thread with a pbuffer as framebuffer 0, `glCopyTexSubImage2D` into a texture
     shared with GDK's context (or exported as a dmabuf), shown through GdkGLTexture/GdkDmabufTexture. `xr_jni.cpp`
     is a working example of the pbuffer and copy. Library stays unmodified, and a slow preset cannot block the UI.
     A surfaceless context will not do: framebuffer 0 is incomplete there.
  2. A newer libprojectM with a render-to-FBO call. I recall one upstream after 4.1, unverified (no network).
  3. A small patch: legal under the LGPL if published, but Android's rule is to keep the library unmodified.
- With `USE_GLES` projectM also calls `glDrawBuffers(GL_BACK)` after binding 0. That is an error on a real FBO, so
  a patch must use `GL_COLOR_ATTACHMENT0` there.
- projectM builds for desktop GL by default and for GLES with `ENABLE_GLES`. GDK may give either kind of context; the
  library, our shaders (`#version 300 es` in LogoSprite) and the context must agree. Textures cannot be shared between
  a GL and a GLES context on every driver.
- The headset converts sRGB to linear for its swapchain. That is for OpenXR only: GTK wants the bytes as they are.
- The Y axis: projectM draws bottom-up; check orientation, and the logo's `uv` flip, after the copy.
- Flatpak needs `--device=dri`. Test the NVIDIA GL extension and llvmpipe.

## State, and what it needs from elsewhere
- Per device: `warned`, `quality_first`, `target_fps` (60), `level`/`q_level`, `level:<path>`/`q_level:<path>`,
  `too_heavy`, and the pack's `presets_deleted`. Per user: `show_info` (true), `show_stats` (false), `banned`, `loved`.
- User key: signed-in username, else the Connect guest's, trimmed and lower-cased, without the server. So the same
  username on two servers shares loved presets.
- Player: current entry, queue and index, `showPause`, position, duration, context name, play/skip.
- Library and kids: playlist list, playlist pictures and whether lookups work, `KidRules.coverAllowed`.
- Shared widgets: artwork pager, lyrics view (with its "not interactive" mode), art colours, `ART_CHANGE_MS` = 1320.
- Settings: the Advanced switch. Accounts/Connect: the guest session's end.

## Traps the code warns about
- Presets step once per frame, so running faster than 60 makes them wrong, not smoother (VIS-046).
- Pace by deadlines, not by time since the last frame (VIS-047).
- Timing frames with `glFinish` misled the tuner: it runs CPU and GPU back to back.
- `projectm_set_fps(60)` stays at 60 even when paced at 30.
- After a failed load projectM never asks for another preset by itself (VIS-036).
- Resizing must not recreate the context: every shader would recompile.
- The tap must be before volume and gain, and never compressed passthrough (VIS-070, VIS-071).
- Copy each decoded buffer once: Android's sink could be offered the same buffer again.
- Filters use the real sample rate; a fixed coefficient made hi-res files pulse to more than bass (fixed in 1.19.2).
- `LogoMotion` eases light with size so it does not strobe; keep that for photosensitive people.
- `HALVES_FROM` is 31, not 30, so a panel reporting 30.x Hz is not halved to 15.
- A cover's 24 dp shadow needs 48 dp of room or a faint box shows round it (a past TV bug).
- Slow presets can take long to load and compile. On GTK's main thread that freezes the whole app, which Android
  never risked as it had a GL thread. A strong reason for route 1.

## Android tests to make shared vectors
- `AutotuneTest`: all 18, with the simulated GPU/CPU cost model.
- `LogoMotionTest`: all 9 (generated tones; tolerance as in the test).
- `VisPageTest` (3), `PlaylistPictureTest` (5), `MilkdropAssetsTest` (manifest shape, blob hash).
- Not tested on Android and worth adding: preset picker and history (VIS-030, VIS-031, VIS-037), pacer (VIS-047),
  audible-position reader (VIS-064, VIS-066, VIS-068), 30 fps fallback (VIS-058).

## Likely Android bugs (from reading, not reproduced)
1. `VisEngine.pick` chooses among loved presets without leaving out hidden ones. A loved preset marked too heavy keeps
   coming back at 25 times the rate, runs badly for seconds, and adds "too heavy" verdicts towards the 30 fps fallback.
2. The same line does not check that a loved preset is still in the pack. After a manifest drops one,
   `PresetPack.read` throws on the GL thread, which would crash the app. A preview of it would too.
3. `VisAudio`'s ring is 65,536 frames: 0.34 s at 192 kHz. If the sink buffers more, `readAudible` finds no timestamp
   and returns nothing, so the picture may not react to 176.4/192 kHz files.
4. Back onto a preset that fails to load bounces forward again, so earlier history cannot be reached.
5. Previews skip the flashing-lights warning (VIS-117).
6. The 30 fps fallback cannot be undone in the app (VIS-059).

## CLAUDE.md, comments and strings against the code
- KDoc in `VisPrefs` and `VisualiserActivity` says loved presets come up "about one time in ten"; the code, string and
  changelog say 25 times as often. Follow the code.
- `VisualiserSettingsScreen`'s KDoc calls loved and hidden "this device's"; they are per user on the device (too-heavy
  ones are the device's).
- The delete hint says presets "download again when you next open the visualiser"; it shows the offer, and downloads
  only when Download is pressed (VIS-022).
- KDoc in `NowPlayingScreen` mentions a "visualiser's transport page"; no such page exists now.
- `docs/pictures.tsv` lists the pages without Playlist, as that one only shows with a picture.
