# S0 (2): projectM inside GTK4 (LIB-229)

## Recommendation
**Render on a thread of our own, in our own EGL context, into a pbuffer; blit each finished frame (flipped) into a texture
shared with GDK; show it as a `GdkGLTexture` in a `GtkPicture`, with ordinary widgets over it in a `GtkOverlay`.**
Not `GtkGLArea`: it runs on the main thread, and the vendored projectM can't draw into it.

- Build the vendored 4.1.8 unmodified, as its own shared library, for **desktop GL** (`ENABLE_GLES=OFF`, the default).
- The thread fixes CPU-heavy presets and preset loading. **It does not fix GPU-heavy ones**: this GPU does one graphics job at a
  time, so a slow draw stalls GTK and the compositor too, even from another process. Only making less work helps, so D2's tuner must
  act on measured frame cost within a frame or two (below), not on Android's slower frame-rate windows.
- When projectM 4.2 is out (its `projectm_opengl_render_frame_fbo` is in upstream's main branch, not in a release as of
  2026-12-24), draw straight into our own texture and drop the pbuffer. The rest stays the same.

## What was run
GNOME 51 SDK, GTK 4.24.2, gtk4-rs 0.11.5, Rust 1.100. GPU: **AMD Radeon 860M, radeonsi, Mesa 26.2.8**, real hardware, not
software. Mutter 51.1 headless, 1920x1080, own bus and runtime folder; window 1000x600 unless said. The laptop was
in use (load about 5), so single maximums are noisy. Pictures were checked by eye, from GTK and from mutter's screen cast.

**Ways to draw** (a test picture with coloured corners and the words TOP and BOTTOM; "hook" is explained under Traps)

| Way | Picture | Main thread |
| --- | --- | --- |
| `GtkGLArea`, as is | **Nothing drawn**, GL error 0x506: projectM binds framebuffer 0, which isn't there | blocked by rendering |
| `GtkGLArea` + hook | Right | blocked by rendering |
| Thread, pbuffer, `GdkGLTexture` | Right, with GTK's Vulkan and GL renderers | free |
| Thread, hook, `GdkGLTexture` | Right | free |
| Thread, separate EGL display, `GdkDmabufTexture` | Right, both renderers | free |

Desktop GL and GLES builds both work; a desktop GL 4.6 context shared with GDK's GLES 3.2 one on Mesa. The dmabuf way was no faster
and needs `EGL_MESA_image_dma_buf_export`: keep it as the fallback if sharing fails.

**Does the window stay alive?** Gap between GTK frames in ms, 60 Hz (16.7 is perfect)

| Load | `GtkGLArea` + hook: median / p99 / max | Thread: median / p99 / max |
| --- | --- | --- |
| CPU-heavy (mesh 400x300, 8.5 to 12 ms a frame) | 16.7 / 24.7 / 30.0 | 16.7 / 17.0 / 17.1 |
| GPU-heavy (made-up shader, 67 ms a frame) | 68 / 76 / 80 | **79 / 85 / 87** |
| Light window, 67 ms shader in **another process** | - | **134 / 144 / 146** |

Low EGL context priority, dmabuf instead of sharing, passing GTK a fence instead of waiting, and GTK's GL renderer all left the
67 ms case at 65 to 79 ms. A crude brake (two frames over 25 ms halve the scale) cut that preset from 67 to 20 ms after its first slow frames.

**Running by itself for 68 s** (LIB-229's check, with made-up sound): 33 switches asked for by beats, 60.0 frames/s, GTK gap p99
17.7 and max 21.1 ms while presets loaded on the thread (longest frame 45 ms). Open files stayed at 32; memory didn't grow.

**Real presets**, off screen, waiting for the GPU each frame, mesh 64

| Size | Presets | Frame median / p95 / max | Average over 16.7 ms |
| --- | --- | --- | --- |
| 1280x720 | 240 from all 183 folders | 2.7 / 5.5 / 8.4 ms | 0 |
| 1920x1080 | 120 | 4.1 / 7.9 / 9.5 ms | 0 |
| 3840x2160 | 60 | 8.8 / 17.5 / 31.3 ms | 4 |

**The whole pack** (all 9,791, hashes checked against the manifest; 12 frames each at 192x108): no crash and no `glGetError` with
either build. 67 presets fail to load, the same ones in both. 62 (GL) and 72 (GLES) have a shader Mesa won't compile, and
**projectM doesn't report those** (only GL debug output showed them). Loading: median 8 ms, p99 27 to 30, max 81.
About 500 were still one flat colour after 12 frames; not looked into.

**Pacing** (deadlines 16.67 ms apart): 60.0 a second at 120 Hz, 59.9 at 144 Hz, 60.0 at 60 Hz. At 144 Hz frames land 2 or 3
refreshes apart, as they must.

**Text over it**, 1080p full screen: right in every way tried. A label and bar changing every frame raised GTK's paint from about 3 to 6 ms
(Vulkan) and total CPU from about 46% to 62% of a core; still text cost little. GTK's GL renderer painted in 1.1 ms, Vulkan in 5.8.

**Also worked live**: mesh 16 to 400, scale 0.25 to 1, resizing, full screen and back, soft and hard switches
from outside and by itself, a broken preset (event raised, the next one loaded), the texture folder.
Software rendering (llvmpipe) held 60 fps at 1000x600 with one ordinary preset, using 5 cores.

## Outline
```rust
// Flatpak module: cmake-ninja, -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=ON -DENABLE_PLAYLIST=OFF -DENABLE_GLES=OFF
//   -DENABLE_SYSTEM_PROJECTM_EVAL=OFF -DENABLE_SYSTEM_GLM=OFF -DBUILD_TESTING=OFF -DCMAKE_DISABLE_FIND_PACKAGE_FLEX=TRUE
//   -DCMAKE_DISABLE_FIND_PACKAGE_BISON=TRUE. Installs projectM-4.pc. Needs --device=dri. Stripped: 1.1 MB.
// FFI: the ~18 calls milkdrop_jni.cpp uses, by hand (src/pm.rs). ProjectM is !Send; callbacks only set flags in a
//   Box<UnsafeCell<Events>>, read after render(). Preset text goes in as bytes (not all UTF-8), with NULs removed.
// Main thread, once:
let ctx = display.create_gl_context()?; ctx.realize()?; ctx.make_current();
let (dpy, share) = (eglGetCurrentDisplay(), eglGetCurrentContext()); GLContext::clear_current();
// Thread: eglBindAPI(GL); config with EGL_PBUFFER_BIT, RGBA8; eglCreateContext(dpy, cfg, share, 3.3 core); pbuffer; projectm_create
loop {
    wait_for_deadline();           // condvar rung by a tick callback with frame_time(); Android's rule:
                                   // due if t >= next - 1.7 ms; more than a frame late: next = t + step, else next += step
    apply_commands();              // load, size, scale, mesh, timing: all on this thread
    projectm_pcm_add_float(..); projectm_opengl_render_frame(pm);
    if events.switch || events.failed.is_some() { load_next(smooth = !events.hard) }
    let tex = pool.free_one(size); // up to 6
    blit(framebuffer 0 -> tex, upside down); set alpha to 1;
    glClientWaitSync(glFenceSync(), FLUSH);    // only finished frames leave; start-to-here is the tuner's cost
    *latest.lock() = Some(frame); wake_main(); // one wake-up at a time, newest frame wins
}
// Main thread: GLTextureBuilder{context: ctx, id, size, R8g8b8a8Premultiplied}.build_with_release_func(give tex back)
//   -> picture.set_paintable(). Render size = picture size x surface.scale() x tuner scale; GTK stretches it.
```
The tuner should read cost per frame and jump straight to the level that fits (cost falls roughly with area), not step down.

## Traps
- **Framebuffer 0.** 4.1.8 always binds it. The hook: our program exports its own `glBindFramebuffer` (linker flag
  `--export-dynamic-symbol`), which libprojectM finds first, turning 0 into our framebuffer. It works, needs no pbuffer and leaves the library unmodified, but
  it's obscure. Keep it only for a driver with no pbuffers. With the GLES build it raises a harmless 0x502 every frame.
- The SDK has flex and bison, and with them cmake rewrites projectM's `Scanner.c/.h` **in the source tree**; the two DISABLE flags stop it, as
  Android does. Most runs above were on a build without the flags; the 240 presets and the window were run again on the clean one, with the same results.
- GDK textures start at the top, GL's at the bottom: hence the flipped blit.
- No state saving is needed: our context shares only objects with GTK's, not state. Never call projectM in GDK's own context.
- projectM shows its own logo until a preset is loaded: load the first with a hard cut before showing any frame.
- Closing: GTK keeps the last texture after the picture has gone (seen every time), and textures in a shared group outlive our context. Clear
  the picture, let GTK draw once more, then delete the textures ourselves. The prototype doesn't, so it leaks one per close.
- With GTK's Vulkan renderer a `GdkGLTexture` becomes a dmabuf by itself; GTK's source ignores the builder's fence there,
  another reason to wait for the GPU first. If export isn't available, that path copies through memory.
- Tests: use a bus that can't start services (`prototypes/projectm/bus.conf`). Otherwise a document portal starts and mounts in the
  runtime folder, and deleting that folder could reach real files.

## Unproven
- NVIDIA and Intel, X11, and more than one GPU. The desktop GL and GLES sharing is the riskiest part there: try the GLES build, then dmabuf.
- A real screen, fractional scaling, HDR, and a real 120 or 144 Hz panel (all monitors here were virtual).
- Real sound: only a made-up beat was fed, so nothing about sync with what's heard. Hiding the window wasn't tried.
- `GtkGraphicsOffload` showed the right picture with text over it, but whether it really bypassed GTK's drawing wasn't confirmed.
- The module inside flatpak-builder: the same cmake commands ran in the SDK instead (18 s for each build at 4 jobs).
